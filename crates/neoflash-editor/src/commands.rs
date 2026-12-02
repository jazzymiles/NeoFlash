//! Editor command and keyboard shortcut registry (spec E-25 / W3.7 / DL-01 Shortcuts).
//!
//! Centralises command identifiers, menu/category titles, default NF2 key bindings, effective
//! overrides from [`ShortcutPrefs`], conflict detection, key-event matching and HTML export.

use crate::app::{Editor, Tool};
use crate::timeline_edit::FrameCommand;
use crate::workspace::{PanelId, ShortcutPrefs};
use eframe::egui::{self, Event, Key, Modifiers};
use std::collections::BTreeMap;

/// Command grouping used by the category filter in `Preferences ▸ Shortcuts` and HTML export.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CommandCategory {
    File,
    Edit,
    View,
    Insert,
    Modify,
    Control,
    Document,
    Window,
    Help,
    Tools,
}

impl CommandCategory {
    pub const ALL: [Self; 10] = [
        Self::File,
        Self::Edit,
        Self::View,
        Self::Insert,
        Self::Modify,
        Self::Control,
        Self::Document,
        Self::Window,
        Self::Help,
        Self::Tools,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::View => "View",
            Self::Insert => "Insert",
            Self::Modify => "Modify",
            Self::Control => "Control",
            Self::Document => "Document",
            Self::Window => "Window",
            Self::Help => "Help",
            Self::Tools => "Tools",
        }
    }
}

/// Normalized keyboard chord (`Modifiers` + `Key`).
///
/// Equality and hashing ignore `shift_before_alt` so `"⇧⌥F12"` and `"⌥⇧F12"` represent the exact
/// same chord for dispatch and conflict detection while preserving NF2's `"⇧⌥F12"` display order
/// on `File ▸ Publish`.
#[derive(Clone, Copy, Debug)]
pub struct Shortcut {
    pub modifiers: Modifiers,
    pub key: Key,
    pub shift_before_alt: bool,
}

impl PartialEq for Shortcut {
    fn eq(&self, other: &Self) -> bool {
        self.canonical_tuple() == other.canonical_tuple()
    }
}

impl Eq for Shortcut {}

impl PartialOrd for Shortcut {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Shortcut {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.canonical_tuple().cmp(&other.canonical_tuple())
    }
}

impl std::hash::Hash for Shortcut {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.canonical_tuple().hash(state);
    }
}

impl Shortcut {
    pub const fn new(modifiers: Modifiers, key: Key) -> Self {
        Self {
            modifiers,
            key,
            shift_before_alt: false,
        }
    }

    pub const fn shift_alt(key: Key) -> Self {
        Self {
            modifiers: Modifiers {
                alt: true,
                ctrl: false,
                shift: true,
                mac_cmd: false,
                command: false,
            },
            key,
            shift_before_alt: true,
        }
    }

    pub const fn none(key: Key) -> Self {
        Self::new(Modifiers::NONE, key)
    }

    pub const fn cmd(key: Key) -> Self {
        Self::new(
            Modifiers {
                alt: false,
                ctrl: false,
                shift: false,
                mac_cmd: false,
                command: true,
            },
            key,
        )
    }

    #[allow(dead_code)]
    pub const fn ctrl_cmd(key: Key) -> Self {
        Self::new(
            Modifiers {
                alt: false,
                ctrl: true,
                shift: false,
                mac_cmd: true,
                command: true,
            },
            key,
        )
    }

    pub const fn shift(key: Key) -> Self {
        Self::new(Modifiers::SHIFT, key)
    }

    pub const fn alt(key: Key) -> Self {
        Self::new(Modifiers::ALT, key)
    }

    pub const fn shift_cmd(key: Key) -> Self {
        Self::new(
            Modifiers {
                alt: false,
                ctrl: false,
                shift: true,
                mac_cmd: false,
                command: true,
            },
            key,
        )
    }

    pub const fn alt_cmd(key: Key) -> Self {
        Self::new(
            Modifiers {
                alt: true,
                ctrl: false,
                shift: false,
                mac_cmd: false,
                command: true,
            },
            key,
        )
    }

    pub const fn alt_shift(key: Key) -> Self {
        Self::new(
            Modifiers {
                alt: true,
                ctrl: false,
                shift: true,
                mac_cmd: false,
                command: false,
            },
            key,
        )
    }

    pub const fn alt_shift_cmd(key: Key) -> Self {
        Self::new(
            Modifiers {
                alt: true,
                ctrl: false,
                shift: true,
                mac_cmd: false,
                command: true,
            },
            key,
        )
    }

    pub const fn norm_cmd(&self) -> bool {
        self.modifiers.command || self.modifiers.mac_cmd
    }

    pub const fn norm_ctrl(&self) -> bool {
        if cfg!(target_os = "macos") || self.modifiers.mac_cmd {
            self.modifiers.ctrl
        } else {
            self.modifiers.ctrl && !self.modifiers.command
        }
    }

    fn canonical_tuple(&self) -> (bool, bool, bool, bool, Key) {
        (
            self.norm_ctrl(),
            self.modifiers.alt,
            self.modifiers.shift,
            self.norm_cmd(),
            canonical_key(self.key),
        )
    }

    fn dispatch_conflict_key(&self) -> (bool, bool, bool, bool, Key) {
        let base_key = match canonical_key(self.key) {
            Key::Delete => Key::Backspace,
            other => other,
        };
        (
            self.norm_ctrl(),
            self.modifiers.alt,
            self.modifiers.shift,
            self.norm_cmd(),
            base_key,
        )
    }

    /// Compact NF2 shortcut string (e.g. `"⌘S"`, `"⇧⌘S"`, `"⌥⇧⌘K"`, `"⇧⌥F12"`, `"⌘−"`).
    pub fn format(&self) -> String {
        let mut out = String::new();
        for cap in self.key_caps() {
            out.push_str(&cap);
        }
        out
    }

    /// Individual NF2 key-cap tokens for `c::kbd` (e.g. `["⇧", "F6"]`, `["⌥", "⇧", "⌘", "K"]`).
    pub fn key_caps(&self) -> Vec<String> {
        let mut caps = Vec::with_capacity(5);
        if self.norm_ctrl() {
            caps.push("⌃".to_owned());
        }
        if self.shift_before_alt {
            if self.modifiers.shift {
                caps.push("⇧".to_owned());
            }
            if self.modifiers.alt {
                caps.push("⌥".to_owned());
            }
        } else {
            if self.modifiers.alt {
                caps.push("⌥".to_owned());
            }
            if self.modifiers.shift {
                caps.push("⇧".to_owned());
            }
        }
        if self.norm_cmd() {
            caps.push("⌘".to_owned());
        }
        caps.push(format_key(canonical_key(self.key)).to_owned());
        caps
    }

    /// Parse an NF2 or human-written shortcut label into a [`Shortcut`].
    pub fn parse(raw: &str) -> Option<Self> {
        let mut rest = raw.trim();
        if rest.is_empty() {
            return None;
        }
        let mut ctrl = false;
        let mut alt = false;
        let mut shift = false;
        let mut cmd = false;
        let mut shift_before_alt = false;

        loop {
            rest = rest.trim_start();
            if let Some(after) = rest.strip_prefix('⌃') {
                ctrl = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix('⌥') {
                alt = true;
                if shift {
                    shift_before_alt = true;
                }
                rest = after;
            } else if let Some(after) = rest.strip_prefix('⇧') {
                shift = true;
                rest = after;
            } else if let Some(after) = rest.strip_prefix('⌘') {
                cmd = true;
                rest = after;
            } else if let Some(after) = strip_ascii_prefix_ci(rest, "ctrl+")
                .or_else(|| strip_ascii_prefix_ci(rest, "control+"))
            {
                ctrl = true;
                rest = after;
            } else if let Some(after) = strip_ascii_prefix_ci(rest, "alt+")
                .or_else(|| strip_ascii_prefix_ci(rest, "opt+"))
                .or_else(|| strip_ascii_prefix_ci(rest, "option+"))
            {
                alt = true;
                if shift {
                    shift_before_alt = true;
                }
                rest = after;
            } else if let Some(after) = strip_ascii_prefix_ci(rest, "shift+") {
                shift = true;
                rest = after;
            } else if let Some(after) = strip_ascii_prefix_ci(rest, "cmd+")
                .or_else(|| strip_ascii_prefix_ci(rest, "command+"))
            {
                cmd = true;
                rest = after;
            } else {
                break;
            }
        }

        let key = parse_key(rest.trim())?;
        let modifiers = Modifiers {
            alt,
            ctrl,
            shift,
            mac_cmd: ctrl && cmd,
            command: cmd,
        };
        Some(Self {
            modifiers,
            key: canonical_key_with_shift(key, shift),
            shift_before_alt: shift_before_alt && shift && alt && !cmd && !ctrl,
        })
    }

    /// Construct a [`Shortcut`] from a recorded `Event::Key` press, preferring the physical base
    /// key when Option/Shift remaps punctuation on macOS (`⇧;` -> `;`, `⌥R` -> `R`).
    pub fn from_key_event(modifiers: Modifiers, key: Key, physical_key: Option<Key>) -> Self {
        let (ctrl, cmd) = event_norm_ctrl_cmd(modifiers);
        let base_key = physical_key.unwrap_or(key);
        let clean_key = canonical_key_with_shift(base_key, modifiers.shift);
        Self {
            modifiers: Modifiers {
                alt: modifiers.alt,
                ctrl,
                shift: modifiers.shift,
                mac_cmd: ctrl && cmd,
                command: cmd,
            },
            key: clean_key,
            shift_before_alt: false,
        }
    }

    /// Exact modifier + logical/physical key match against a pressed `Event::Key`.
    pub fn matches_key_event(
        &self,
        event_modifiers: Modifiers,
        key: Key,
        physical_key: Option<Key>,
    ) -> bool {
        if !modifiers_match(event_modifiers, self.modifiers) {
            return false;
        }
        let target = canonical_key(self.key);
        key_matches(target, key) || physical_key.is_some_and(|pk| key_matches(target, pk))
    }

    /// Whether this chord can safely fire while a text field has keyboard focus (`⌘`, `⌃`, `⌥` or
    /// function keys F1–F20; never plain typing characters or Enter/Backspace/Arrows).
    pub fn is_safe_while_typing(&self) -> bool {
        self.norm_cmd() || self.norm_ctrl() || self.modifiers.alt || is_function_key(self.key)
    }
}

fn event_norm_ctrl_cmd(modifiers: Modifiers) -> (bool, bool) {
    if cfg!(target_os = "macos") || modifiers.mac_cmd {
        (modifiers.ctrl, modifiers.command || modifiers.mac_cmd)
    } else {
        (modifiers.ctrl && !modifiers.command, modifiers.command)
    }
}

pub fn modifiers_is_none(actual: Modifiers) -> bool {
    !actual.alt && !actual.ctrl && !actual.shift && !actual.command && !actual.mac_cmd
}

pub fn modifiers_match(actual: Modifiers, expected: Modifiers) -> bool {
    let (actual_ctrl, actual_cmd) = event_norm_ctrl_cmd(actual);
    let (expected_ctrl, expected_cmd) = event_norm_ctrl_cmd(expected);
    actual.alt == expected.alt
        && actual.shift == expected.shift
        && actual_cmd == expected_cmd
        && actual_ctrl == expected_ctrl
}

fn canonical_key(key: Key) -> Key {
    match key {
        Key::Plus => Key::Equals,
        Key::Colon => Key::Semicolon,
        other => other,
    }
}

fn canonical_key_with_shift(key: Key, shift: bool) -> Key {
    if shift { canonical_key(key) } else { key }
}

fn key_matches(target: Key, candidate: Key) -> bool {
    target == candidate
        || (target == Key::Backspace && candidate == Key::Delete)
        || (target == Key::Equals && candidate == Key::Plus)
        || (target == Key::Semicolon && candidate == Key::Colon)
}

fn is_function_key(key: Key) -> bool {
    matches!(
        key,
        Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::F5
            | Key::F6
            | Key::F7
            | Key::F8
            | Key::F9
            | Key::F10
            | Key::F11
            | Key::F12
            | Key::F13
            | Key::F14
            | Key::F15
            | Key::F16
            | Key::F17
            | Key::F18
            | Key::F19
            | Key::F20
            | Key::F21
            | Key::F22
            | Key::F23
            | Key::F24
            | Key::F25
            | Key::F26
            | Key::F27
            | Key::F28
            | Key::F29
            | Key::F30
            | Key::F31
            | Key::F32
            | Key::F33
            | Key::F34
            | Key::F35
    )
}

fn strip_ascii_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) {
        let (head, tail) = s.split_at(prefix.len());
        if head.eq_ignore_ascii_case(prefix) {
            return Some(tail);
        }
    }
    None
}

fn format_key(key: Key) -> &'static str {
    match key {
        Key::A => "A",
        Key::B => "B",
        Key::C => "C",
        Key::D => "D",
        Key::E => "E",
        Key::F => "F",
        Key::G => "G",
        Key::H => "H",
        Key::I => "I",
        Key::J => "J",
        Key::K => "K",
        Key::L => "L",
        Key::M => "M",
        Key::N => "N",
        Key::O => "O",
        Key::P => "P",
        Key::Q => "Q",
        Key::R => "R",
        Key::S => "S",
        Key::T => "T",
        Key::U => "U",
        Key::V => "V",
        Key::W => "W",
        Key::X => "X",
        Key::Y => "Y",
        Key::Z => "Z",
        Key::Num0 => "0",
        Key::Num1 => "1",
        Key::Num2 => "2",
        Key::Num3 => "3",
        Key::Num4 => "4",
        Key::Num5 => "5",
        Key::Num6 => "6",
        Key::Num7 => "7",
        Key::Num8 => "8",
        Key::Num9 => "9",
        Key::F1 => "F1",
        Key::F2 => "F2",
        Key::F3 => "F3",
        Key::F4 => "F4",
        Key::F5 => "F5",
        Key::F6 => "F6",
        Key::F7 => "F7",
        Key::F8 => "F8",
        Key::F9 => "F9",
        Key::F10 => "F10",
        Key::F11 => "F11",
        Key::F12 => "F12",
        Key::F13 => "F13",
        Key::F14 => "F14",
        Key::F15 => "F15",
        Key::F16 => "F16",
        Key::F17 => "F17",
        Key::F18 => "F18",
        Key::F19 => "F19",
        Key::F20 => "F20",
        Key::Enter => "↵",
        Key::Backspace => "⌫",
        Key::Delete => "⌦",
        Key::Tab => "⇥",
        Key::Space => "Space",
        Key::Escape => "Esc",
        Key::ArrowLeft => "←",
        Key::ArrowRight => "→",
        Key::ArrowUp => "↑",
        Key::ArrowDown => "↓",
        Key::Home => "Home",
        Key::End => "End",
        Key::PageUp => "PgUp",
        Key::PageDown => "PgDn",
        Key::Insert => "Ins",
        Key::Minus => "−",
        Key::Equals | Key::Plus => "=",
        Key::Comma => ",",
        Key::Period => ".",
        Key::Semicolon | Key::Colon => ";",
        Key::Quote => "'",
        Key::Slash => "/",
        Key::Backslash => "\\",
        Key::OpenBracket => "[",
        Key::CloseBracket => "]",
        Key::Backtick => "`",
        _ => key.name(),
    }
}

fn parse_key(token: &str) -> Option<Key> {
    if token.len() == 1 {
        let ch = token.chars().next()?.to_ascii_uppercase();
        return match ch {
            'A' => Some(Key::A),
            'B' => Some(Key::B),
            'C' => Some(Key::C),
            'D' => Some(Key::D),
            'E' => Some(Key::E),
            'F' => Some(Key::F),
            'G' => Some(Key::G),
            'H' => Some(Key::H),
            'I' => Some(Key::I),
            'J' => Some(Key::J),
            'K' => Some(Key::K),
            'L' => Some(Key::L),
            'M' => Some(Key::M),
            'N' => Some(Key::N),
            'O' => Some(Key::O),
            'P' => Some(Key::P),
            'Q' => Some(Key::Q),
            'R' => Some(Key::R),
            'S' => Some(Key::S),
            'T' => Some(Key::T),
            'U' => Some(Key::U),
            'V' => Some(Key::V),
            'W' => Some(Key::W),
            'X' => Some(Key::X),
            'Y' => Some(Key::Y),
            'Z' => Some(Key::Z),
            '0' => Some(Key::Num0),
            '1' => Some(Key::Num1),
            '2' => Some(Key::Num2),
            '3' => Some(Key::Num3),
            '4' => Some(Key::Num4),
            '5' => Some(Key::Num5),
            '6' => Some(Key::Num6),
            '7' => Some(Key::Num7),
            '8' => Some(Key::Num8),
            '9' => Some(Key::Num9),
            '-' => Some(Key::Minus),
            '=' | '+' => Some(Key::Equals),
            ',' => Some(Key::Comma),
            '.' => Some(Key::Period),
            ';' | ':' => Some(Key::Semicolon),
            '\'' => Some(Key::Quote),
            '/' => Some(Key::Slash),
            '\\' => Some(Key::Backslash),
            '[' => Some(Key::OpenBracket),
            ']' => Some(Key::CloseBracket),
            '`' => Some(Key::Backtick),
            _ => None,
        };
    }
    match token {
        "↵" | "⌤" => return Some(Key::Enter),
        "⌫" => return Some(Key::Backspace),
        "⌦" => return Some(Key::Delete),
        "⇥" => return Some(Key::Tab),
        "␣" => return Some(Key::Space),
        "⎋" => return Some(Key::Escape),
        "←" => return Some(Key::ArrowLeft),
        "→" => return Some(Key::ArrowRight),
        "↑" => return Some(Key::ArrowUp),
        "↓" => return Some(Key::ArrowDown),
        "−" => return Some(Key::Minus),
        "↖" => return Some(Key::Home),
        "↘" => return Some(Key::End),
        "⇞" => return Some(Key::PageUp),
        "⇟" => return Some(Key::PageDown),
        _ => {}
    }
    match token.to_ascii_lowercase().as_str() {
        "f1" => Some(Key::F1),
        "f2" => Some(Key::F2),
        "f3" => Some(Key::F3),
        "f4" => Some(Key::F4),
        "f5" => Some(Key::F5),
        "f6" => Some(Key::F6),
        "f7" => Some(Key::F7),
        "f8" => Some(Key::F8),
        "f9" => Some(Key::F9),
        "f10" => Some(Key::F10),
        "f11" => Some(Key::F11),
        "f12" => Some(Key::F12),
        "f13" => Some(Key::F13),
        "f14" => Some(Key::F14),
        "f15" => Some(Key::F15),
        "f16" => Some(Key::F16),
        "f17" => Some(Key::F17),
        "f18" => Some(Key::F18),
        "f19" => Some(Key::F19),
        "f20" => Some(Key::F20),
        "enter" | "return" => Some(Key::Enter),
        "backspace" => Some(Key::Backspace),
        "delete" | "del" => Some(Key::Delete),
        "tab" => Some(Key::Tab),
        "space" => Some(Key::Space),
        "esc" | "escape" => Some(Key::Escape),
        "left" | "arrowleft" => Some(Key::ArrowLeft),
        "right" | "arrowright" => Some(Key::ArrowRight),
        "up" | "arrowup" => Some(Key::ArrowUp),
        "down" | "arrowdown" => Some(Key::ArrowDown),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pgup" | "pageup" => Some(Key::PageUp),
        "pgdn" | "pagedown" => Some(Key::PageDown),
        "ins" | "insert" => Some(Key::Insert),
        "minus" => Some(Key::Minus),
        "equals" | "plus" => Some(Key::Equals),
        "comma" => Some(Key::Comma),
        "period" => Some(Key::Period),
        "semicolon" | "colon" => Some(Key::Semicolon),
        "quote" => Some(Key::Quote),
        "slash" => Some(Key::Slash),
        "backslash" => Some(Key::Backslash),
        "openbracket" => Some(Key::OpenBracket),
        "closebracket" => Some(Key::CloseBracket),
        "backtick" => Some(Key::Backtick),
        _ => Key::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.name().eq_ignore_ascii_case(token)),
    }
}

/// Stable identifier of every bindable editor command.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CommandId {
    // File
    FileNew,
    FileNewXcodeSwiftScene,
    FileOpen,
    FileClose,
    FileSave,
    FileSaveAs,
    FileRevert,
    FileImportGraphics,
    FileImportLegacyFlash,
    FileExportVideo,
    FileExportAudio,
    FileExportLottie,
    FileExportAfterEffects,
    FileExportXcodeSwift,
    FileExportTextureAtlas,
    FileExportSwf,
    FileExportSwfFp8,
    FileExportSwfFp9,
    FileExportSwfFp10,
    FileExportSwfFp10Scriptless,
    FilePublishSettings,
    FilePublish,
    // Edit
    EditUndo,
    EditRedo,
    EditCut,
    EditCopy,
    EditPaste,
    EditPasteInPlace,
    EditClear,
    EditDuplicate,
    EditSelectAll,
    EditDeselect,
    EditFindAndReplace,
    EditTimelineCutFrames,
    EditTimelineCopyFrames,
    EditTimelinePasteFrames,
    EditTimelineClearFrames,
    EditTimelineRemoveFrames,
    EditTimelineSelectAllFrames,
    EditTimelineReverseFrames,
    EditTimelineSyncSymbols,
    EditTimelineCopyMotion,
    EditTimelinePasteMotion,
    EditSymbols,
    EditSendToAi,
    EditPreferences,
    EditKeyboardShortcuts,
    // View
    ViewZoomIn,
    ViewZoomOut,
    ViewZoom100,
    ViewFitInWindow,
    ViewRulers,
    ViewGridShow,
    ViewGridSnap,
    ViewGridEdit,
    ViewGuidesShow,
    ViewGuidesLock,
    ViewGuidesSnap,
    ViewShowShapeHints,
    CaptureStageA,
    CaptureStageB,
    ToggleStageAbSplit,
    // Insert
    InsertNewSymbol,
    InsertLayer,
    InsertLayerFolder,
    InsertMotionGuide,
    InsertFrame,
    InsertKeyframe,
    InsertBlankKeyframe,
    InsertClassicTween,
    InsertShapeTween,
    InsertMotionTween,
    InsertScene,
    AddTimelineMarker,
    // Modify
    ModifyDocument,
    ModifyConvertToSymbol,
    ModifyBreakApart,
    ModifyTraceBitmap,
    ModifyDistributeToLayers,
    ModifyTimelineLayerProperties,
    ModifyTimelineClearKeyframe,
    ModifyTimelineConvertToKeyframes,
    ModifyTimelineConvertToBlankKeyframes,
    ModifyTimelineSplitClip,
    ModifyTimelineLinkTracks,
    ModifyTimelineUnlinkTracks,
    ApplyMotionWiggler,
    ToggleMotionSketch,
    ExpandShapeAppearance,
    ModifyFreeTransform,
    ModifyDistort,
    ModifyEnvelope,
    ModifyScale,
    ModifyRotateAndSkew,
    ModifyScaleAndRotate,
    ModifyRotate90Cw,
    ModifyRotate90Ccw,
    ModifyFlipVertical,
    ModifyFlipHorizontal,
    ModifyRemoveTransform,
    ModifyDeleteEnvelope,
    ModifyArrangeFront,
    ModifyArrangeForward,
    ModifyArrangeBackward,
    ModifyArrangeBack,
    ModifyGroup,
    ModifyUngroup,
    ModifyAddShapeHint,
    ModifyRemoveAllShapeHints,
    // Control
    ControlPlay,
    ControlRewind,
    ControlGoToEnd,
    ControlStepForward,
    ControlStepBack,
    ControlTestMovie,
    ControlTestScene,
    ControlLoopPlayback,
    ControlPlayAllScenes,
    ControlEnableSimpleButtons,
    ControlMuteSounds,
    SetWorkAreaIn,
    SetWorkAreaOut,
    ClearWorkArea,
    NextTimelineMarker,
    PreviousTimelineMarker,
    // Window
    WindowTimeline,
    WindowTools,
    WindowProperties,
    WindowLibrary,
    WindowActions,
    WindowAlign,
    WindowColor,
    WindowSwatches,
    WindowFilters,
    WindowTransform,
    WindowInfo,
    WindowEase,
    WindowHistory,
    WindowScene,
    WindowCompilerErrors,
    WindowOutput,
    WindowCodeSnippets,
    WindowMovieExplorer,
    WindowAccessibility,
    WindowMotionEditor,
    WindowDebugger,
    WindowProject,
    WindowBrushes,
    WindowHidePanels,
    WindowInspectorPriority,
    WindowLibraryPriority,
    // Help
    HelpSearchFunctions,
    HelpManual,
    HelpScriptingReference,
    HelpOpenExample,
    HelpCheckForUpdates,
    HelpSendBetaFeedback,
    HelpAbout,
    // Tools
    ToolSelect,
    ToolSubselect,
    ToolTransform,
    ToolGradient,
    ToolLasso,
    ToolPen,
    ToolLine,
    ToolText,
    ToolRectangle,
    ToolOval,
    ToolPolyStar,
    ToolPencil,
    ToolBrush,
    ToolBucket,
    ToolInk,
    ToolEyedropper,
    ToolEraser,
    ToolRazor,
    ToolDeco,
    ToolSprayBrush,
    ToolBone,
    ToolBind,
    ToolAssetWarp,
    ToolTranslate3D,
    ToolRotate3D,
    ToolHand,
    ToolZoom,
    ToolObjectDrawing,
}

struct CommandMeta {
    id: &'static str,
    category: CommandCategory,
    title: &'static str,
    keywords: &'static str,
    defaults: &'static [Shortcut],
    allow_when_typing: bool,
}

const S_CMD_N: &[Shortcut] = &[Shortcut::cmd(Key::N)];
const S_CMD_O: &[Shortcut] = &[Shortcut::cmd(Key::O)];
const S_CMD_W: &[Shortcut] = &[Shortcut::cmd(Key::W)];
const S_CMD_S: &[Shortcut] = &[Shortcut::cmd(Key::S)];
const S_SHIFT_CMD_S: &[Shortcut] = &[Shortcut::shift_cmd(Key::S)];
const S_ALT_SHIFT_CMD_L: &[Shortcut] = &[Shortcut::alt_shift_cmd(Key::L)];
const S_ALT_SHIFT_CMD_A: &[Shortcut] = &[Shortcut::alt_shift_cmd(Key::A)];
const S_SHIFT_F12: &[Shortcut] = &[Shortcut::shift(Key::F12)];
const S_PUBLISH: &[Shortcut] = &[Shortcut::shift_alt(Key::F12)];

const S_CMD_Z: &[Shortcut] = &[Shortcut::cmd(Key::Z)];
const S_SHIFT_CMD_Z: &[Shortcut] = &[Shortcut::shift_cmd(Key::Z)];
const S_CMD_X: &[Shortcut] = &[Shortcut::cmd(Key::X)];
const S_CMD_C: &[Shortcut] = &[Shortcut::cmd(Key::C)];
const S_CMD_V: &[Shortcut] = &[Shortcut::cmd(Key::V)];
const S_SHIFT_CMD_V: &[Shortcut] = &[Shortcut::shift_cmd(Key::V)];
const S_BACKSPACE: &[Shortcut] = &[Shortcut::none(Key::Backspace)];
const S_CMD_D: &[Shortcut] = &[Shortcut::cmd(Key::D)];
const S_CMD_A: &[Shortcut] = &[Shortcut::cmd(Key::A)];
const S_SHIFT_CMD_A: &[Shortcut] = &[Shortcut::shift_cmd(Key::A)];
const S_CMD_F: &[Shortcut] = &[Shortcut::cmd(Key::F)];
const S_ALT_CMD_X: &[Shortcut] = &[Shortcut::alt_cmd(Key::X)];
const S_ALT_CMD_C: &[Shortcut] = &[Shortcut::alt_cmd(Key::C)];
const S_ALT_CMD_V: &[Shortcut] = &[Shortcut::alt_cmd(Key::V)];
const S_ALT_BACKSPACE: &[Shortcut] = &[Shortcut::alt(Key::Backspace)];
const S_SHIFT_F5: &[Shortcut] = &[Shortcut::shift(Key::F5)];
const S_ALT_CMD_A: &[Shortcut] = &[Shortcut::alt_cmd(Key::A)];
const S_CMD_E: &[Shortcut] = &[Shortcut::cmd(Key::E)];
const S_CMD_U: &[Shortcut] = &[Shortcut::cmd(Key::U)];
const S_ALT_SHIFT_CMD_K: &[Shortcut] = &[Shortcut::alt_shift_cmd(Key::K)];

const S_CMD_EQUALS: &[Shortcut] = &[Shortcut::cmd(Key::Equals)];
const S_CMD_MINUS: &[Shortcut] = &[Shortcut::cmd(Key::Minus)];
const S_CMD_1: &[Shortcut] = &[Shortcut::cmd(Key::Num1)];
const S_CMD_0: &[Shortcut] = &[Shortcut::cmd(Key::Num0)];
const S_ALT_SHIFT_CMD_R: &[Shortcut] = &[Shortcut::alt_shift_cmd(Key::R)];
const S_CMD_QUOTE: &[Shortcut] = &[Shortcut::cmd(Key::Quote)];
const S_SHIFT_CMD_QUOTE: &[Shortcut] = &[Shortcut::shift_cmd(Key::Quote)];
const S_ALT_CMD_G: &[Shortcut] = &[Shortcut::alt_cmd(Key::G)];
const S_CMD_SEMI: &[Shortcut] = &[Shortcut::cmd(Key::Semicolon)];
const S_ALT_CMD_SEMI: &[Shortcut] = &[Shortcut::alt_cmd(Key::Semicolon)];
const S_SHIFT_CMD_SEMI: &[Shortcut] = &[Shortcut::shift_cmd(Key::Semicolon)];
const S_ALT_CMD_H: &[Shortcut] = &[Shortcut::alt_cmd(Key::H)];
const S_SHIFT_CMD_H: &[Shortcut] = &[Shortcut::shift_cmd(Key::H)];

const S_CMD_F8: &[Shortcut] = &[Shortcut::cmd(Key::F8)];
const S_F5: &[Shortcut] = &[Shortcut::none(Key::F5)];
const S_F6: &[Shortcut] = &[Shortcut::none(Key::F6)];
const S_F7: &[Shortcut] = &[Shortcut::none(Key::F7)];

const S_CMD_J: &[Shortcut] = &[Shortcut::cmd(Key::J)];
const S_F8: &[Shortcut] = &[Shortcut::none(Key::F8)];
const S_CMD_B: &[Shortcut] = &[Shortcut::cmd(Key::B)];
const S_SHIFT_CMD_D: &[Shortcut] = &[Shortcut::shift_cmd(Key::D)];
const S_SHIFT_F6: &[Shortcut] = &[Shortcut::shift(Key::F6)];
const S_ARRANGE_FRONT: &[Shortcut] = &[
    Shortcut::shift_cmd(Key::ArrowUp),
    Shortcut::shift_cmd(Key::CloseBracket),
];
const S_ARRANGE_FWD: &[Shortcut] = &[
    Shortcut::cmd(Key::ArrowUp),
    Shortcut::cmd(Key::CloseBracket),
];
const S_ARRANGE_BWD: &[Shortcut] = &[
    Shortcut::cmd(Key::ArrowDown),
    Shortcut::cmd(Key::OpenBracket),
];
const S_ARRANGE_BACK: &[Shortcut] = &[
    Shortcut::shift_cmd(Key::ArrowDown),
    Shortcut::shift_cmd(Key::OpenBracket),
];
const S_CMD_G: &[Shortcut] = &[Shortcut::cmd(Key::G)];
const S_SHIFT_CMD_G: &[Shortcut] = &[Shortcut::shift_cmd(Key::G)];
const S_ALT_CMD_S: &[Shortcut] = &[Shortcut::alt_cmd(Key::S)];
const S_SHIFT_CMD_9: &[Shortcut] = &[Shortcut::shift_cmd(Key::Num9)];
const S_SHIFT_CMD_7: &[Shortcut] = &[Shortcut::shift_cmd(Key::Num7)];

const S_ENTER: &[Shortcut] = &[Shortcut::none(Key::Enter)];
const S_ALT_SHIFT_R: &[Shortcut] = &[Shortcut::alt_shift(Key::R)];
const S_ALT_SHIFT_PERIOD: &[Shortcut] = &[Shortcut::alt_shift(Key::Period)];
const S_STEP_FWD: &[Shortcut] = &[Shortcut::none(Key::Period), Shortcut::none(Key::ArrowRight)];
const S_STEP_BACK: &[Shortcut] = &[Shortcut::none(Key::Comma), Shortcut::none(Key::ArrowLeft)];
const S_CMD_ENTER: &[Shortcut] = &[Shortcut::cmd(Key::Enter)];
const S_ALT_CMD_ENTER: &[Shortcut] = &[Shortcut::alt_cmd(Key::Enter)];
const S_ALT_CMD_B: &[Shortcut] = &[Shortcut::alt_cmd(Key::B)];
const S_ALT_CMD_M: &[Shortcut] = &[Shortcut::alt_cmd(Key::M)];

const S_ALT_CMD_T: &[Shortcut] = &[Shortcut::alt_cmd(Key::T)];
const S_CMD_F2: &[Shortcut] = &[Shortcut::cmd(Key::F2)];
const S_CMD_F3: &[Shortcut] = &[Shortcut::cmd(Key::F3)];
const S_CMD_L: &[Shortcut] = &[Shortcut::cmd(Key::L)];
const S_ALT_CMD_L: &[Shortcut] = &[Shortcut::alt_cmd(Key::L)];
const S_ALT_CMD_F3: &[Shortcut] = &[Shortcut::alt_cmd(Key::F3)];
const S_F9: &[Shortcut] = &[Shortcut::none(Key::F9)];
const S_CMD_K: &[Shortcut] = &[Shortcut::cmd(Key::K)];
const S_SHIFT_CMD_F9: &[Shortcut] = &[Shortcut::shift_cmd(Key::F9)];
const S_CMD_F9: &[Shortcut] = &[Shortcut::cmd(Key::F9)];
const S_CMD_T: &[Shortcut] = &[Shortcut::cmd(Key::T)];
const S_CMD_I: &[Shortcut] = &[Shortcut::cmd(Key::I)];
const S_CMD_F10: &[Shortcut] = &[Shortcut::cmd(Key::F10)];
const S_SHIFT_F2: &[Shortcut] = &[Shortcut::shift(Key::F2)];
const S_ALT_F2: &[Shortcut] = &[Shortcut::alt(Key::F2)];
const S_F2: &[Shortcut] = &[Shortcut::none(Key::F2)];
const S_SHIFT_F11: &[Shortcut] = &[Shortcut::shift(Key::F11)];
const S_F4: &[Shortcut] = &[Shortcut::none(Key::F4)];
const S_F1: &[Shortcut] = &[Shortcut::none(Key::F1)];

const S_TOOL_V: &[Shortcut] = &[Shortcut::none(Key::V)];
const S_TOOL_A: &[Shortcut] = &[Shortcut::none(Key::A)];
const S_TOOL_Q: &[Shortcut] = &[Shortcut::none(Key::Q)];
const S_TOOL_F: &[Shortcut] = &[Shortcut::none(Key::F)];
const S_TOOL_L: &[Shortcut] = &[Shortcut::none(Key::L)];
const S_TOOL_P: &[Shortcut] = &[Shortcut::none(Key::P)];
const S_TOOL_N: &[Shortcut] = &[Shortcut::none(Key::N)];
const S_TOOL_T: &[Shortcut] = &[Shortcut::none(Key::T)];
const S_TOOL_R: &[Shortcut] = &[Shortcut::none(Key::R)];
const S_TOOL_O: &[Shortcut] = &[Shortcut::none(Key::O)];
const S_TOOL_Y: &[Shortcut] = &[Shortcut::none(Key::Y)];
const S_TOOL_B: &[Shortcut] = &[Shortcut::none(Key::B)];
const S_TOOL_K: &[Shortcut] = &[Shortcut::none(Key::K)];
const S_TOOL_S: &[Shortcut] = &[Shortcut::none(Key::S)];
const S_TOOL_I: &[Shortcut] = &[Shortcut::none(Key::I)];
const S_TOOL_E: &[Shortcut] = &[Shortcut::none(Key::E)];
const S_TOOL_H: &[Shortcut] = &[Shortcut::none(Key::H)];
const S_TOOL_ZM: &[Shortcut] = &[Shortcut::none(Key::Z), Shortcut::none(Key::M)];
const S_TOOL_J: &[Shortcut] = &[Shortcut::none(Key::J)];
const S_TOOL_C: &[Shortcut] = &[Shortcut::none(Key::C)];
const S_TOOL_U: &[Shortcut] = &[Shortcut::none(Key::U)];
const S_TOOL_SHIFT_B: &[Shortcut] = &[Shortcut::shift(Key::B)];
const S_TOOL_X: &[Shortcut] = &[Shortcut::none(Key::X)];
const S_TOOL_SHIFT_X: &[Shortcut] = &[Shortcut::shift(Key::X)];
const S_TOOL_SHIFT_W: &[Shortcut] = &[Shortcut::shift(Key::W)];
const S_TOOL_G: &[Shortcut] = &[Shortcut::none(Key::G)];
const S_TOOL_W: &[Shortcut] = &[Shortcut::none(Key::W)];
const S_SHIFT_CMD_K: &[Shortcut] = &[Shortcut::shift_cmd(Key::K)];

impl CommandId {
    pub const ALL: &'static [Self] = &[
        Self::FileNew,
        Self::FileNewXcodeSwiftScene,
        Self::FileOpen,
        Self::FileClose,
        Self::FileSave,
        Self::FileSaveAs,
        Self::FileRevert,
        Self::FileImportGraphics,
        Self::FileImportLegacyFlash,
        Self::FileExportVideo,
        Self::FileExportAudio,
        Self::FileExportLottie,
        Self::FileExportAfterEffects,
        Self::FileExportXcodeSwift,
        Self::FileExportTextureAtlas,
        Self::FileExportSwf,
        Self::FileExportSwfFp8,
        Self::FileExportSwfFp9,
        Self::FileExportSwfFp10,
        Self::FileExportSwfFp10Scriptless,
        Self::FilePublishSettings,
        Self::FilePublish,
        Self::EditUndo,
        Self::EditRedo,
        Self::EditCut,
        Self::EditCopy,
        Self::EditPaste,
        Self::EditPasteInPlace,
        Self::EditClear,
        Self::EditDuplicate,
        Self::EditSelectAll,
        Self::EditDeselect,
        Self::EditFindAndReplace,
        Self::EditTimelineCutFrames,
        Self::EditTimelineCopyFrames,
        Self::EditTimelinePasteFrames,
        Self::EditTimelineClearFrames,
        Self::EditTimelineRemoveFrames,
        Self::EditTimelineSelectAllFrames,
        Self::EditTimelineReverseFrames,
        Self::EditTimelineSyncSymbols,
        Self::EditTimelineCopyMotion,
        Self::EditTimelinePasteMotion,
        Self::EditSymbols,
        Self::EditSendToAi,
        Self::EditPreferences,
        Self::EditKeyboardShortcuts,
        Self::ViewZoomIn,
        Self::ViewZoomOut,
        Self::ViewZoom100,
        Self::ViewFitInWindow,
        Self::ViewRulers,
        Self::ViewGridShow,
        Self::ViewGridSnap,
        Self::ViewGridEdit,
        Self::ViewGuidesShow,
        Self::ViewGuidesLock,
        Self::ViewGuidesSnap,
        Self::ViewShowShapeHints,
        Self::CaptureStageA,
        Self::CaptureStageB,
        Self::ToggleStageAbSplit,
        Self::InsertNewSymbol,
        Self::InsertLayer,
        Self::InsertLayerFolder,
        Self::InsertMotionGuide,
        Self::InsertFrame,
        Self::InsertKeyframe,
        Self::InsertBlankKeyframe,
        Self::InsertClassicTween,
        Self::InsertShapeTween,
        Self::InsertMotionTween,
        Self::InsertScene,
        Self::AddTimelineMarker,
        Self::ModifyDocument,
        Self::ModifyConvertToSymbol,
        Self::ModifyBreakApart,
        Self::ModifyTraceBitmap,
        Self::ModifyDistributeToLayers,
        Self::ModifyTimelineLayerProperties,
        Self::ModifyTimelineClearKeyframe,
        Self::ModifyTimelineConvertToKeyframes,
        Self::ModifyTimelineConvertToBlankKeyframes,
        Self::ModifyTimelineSplitClip,
        Self::ModifyTimelineLinkTracks,
        Self::ModifyTimelineUnlinkTracks,
        Self::ApplyMotionWiggler,
        Self::ToggleMotionSketch,
        Self::ExpandShapeAppearance,
        Self::ModifyFreeTransform,
        Self::ModifyDistort,
        Self::ModifyEnvelope,
        Self::ModifyScale,
        Self::ModifyRotateAndSkew,
        Self::ModifyScaleAndRotate,
        Self::ModifyRotate90Cw,
        Self::ModifyRotate90Ccw,
        Self::ModifyFlipVertical,
        Self::ModifyFlipHorizontal,
        Self::ModifyRemoveTransform,
        Self::ModifyDeleteEnvelope,
        Self::ModifyArrangeFront,
        Self::ModifyArrangeForward,
        Self::ModifyArrangeBackward,
        Self::ModifyArrangeBack,
        Self::ModifyGroup,
        Self::ModifyUngroup,
        Self::ModifyAddShapeHint,
        Self::ModifyRemoveAllShapeHints,
        Self::ControlPlay,
        Self::ControlRewind,
        Self::ControlGoToEnd,
        Self::ControlStepForward,
        Self::ControlStepBack,
        Self::ControlTestMovie,
        Self::ControlTestScene,
        Self::ControlLoopPlayback,
        Self::ControlPlayAllScenes,
        Self::ControlEnableSimpleButtons,
        Self::ControlMuteSounds,
        Self::SetWorkAreaIn,
        Self::SetWorkAreaOut,
        Self::ClearWorkArea,
        Self::NextTimelineMarker,
        Self::PreviousTimelineMarker,
        Self::WindowTimeline,
        Self::WindowTools,
        Self::WindowProperties,
        Self::WindowLibrary,
        Self::WindowActions,
        Self::WindowAlign,
        Self::WindowColor,
        Self::WindowSwatches,
        Self::WindowFilters,
        Self::WindowTransform,
        Self::WindowInfo,
        Self::WindowEase,
        Self::WindowHistory,
        Self::WindowScene,
        Self::WindowCompilerErrors,
        Self::WindowOutput,
        Self::WindowCodeSnippets,
        Self::WindowMovieExplorer,
        Self::WindowAccessibility,
        Self::WindowMotionEditor,
        Self::WindowDebugger,
        Self::WindowProject,
        Self::WindowBrushes,
        Self::WindowHidePanels,
        Self::WindowInspectorPriority,
        Self::WindowLibraryPriority,
        Self::HelpSearchFunctions,
        Self::HelpManual,
        Self::HelpScriptingReference,
        Self::HelpOpenExample,
        Self::HelpCheckForUpdates,
        Self::HelpSendBetaFeedback,
        Self::HelpAbout,
        Self::ToolSelect,
        Self::ToolSubselect,
        Self::ToolTransform,
        Self::ToolGradient,
        Self::ToolLasso,
        Self::ToolPen,
        Self::ToolLine,
        Self::ToolText,
        Self::ToolRectangle,
        Self::ToolOval,
        Self::ToolPolyStar,
        Self::ToolPencil,
        Self::ToolBrush,
        Self::ToolBucket,
        Self::ToolInk,
        Self::ToolEyedropper,
        Self::ToolEraser,
        Self::ToolRazor,
        Self::ToolDeco,
        Self::ToolSprayBrush,
        Self::ToolBone,
        Self::ToolBind,
        Self::ToolAssetWarp,
        Self::ToolTranslate3D,
        Self::ToolRotate3D,
        Self::ToolHand,
        Self::ToolZoom,
        Self::ToolObjectDrawing,
    ];

    const fn meta(self) -> CommandMeta {
        use CommandCategory as C;
        match self {
            Self::FileNew => CommandMeta {
                id: "file.new",
                category: C::File,
                title: "File ▸ New",
                keywords: "",
                defaults: S_CMD_N,
                allow_when_typing: true,
            },
            Self::FileNewXcodeSwiftScene => CommandMeta {
                id: "file.new.xcode_swift_scene",
                category: C::File,
                title: "File ▸ New Xcode / Swift Scene (Experimental)",
                keywords: "xcode swift ios macos scene proxy swifthost liquid stage experimental",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileOpen => CommandMeta {
                id: "file.open",
                category: C::File,
                title: "File ▸ Open…",
                keywords: "",
                defaults: S_CMD_O,
                allow_when_typing: true,
            },
            Self::FileClose => CommandMeta {
                id: "file.close",
                category: C::File,
                title: "File ▸ Close",
                keywords: "",
                defaults: S_CMD_W,
                allow_when_typing: false,
            },
            Self::FileSave => CommandMeta {
                id: "file.save",
                category: C::File,
                title: "File ▸ Save",
                keywords: "",
                defaults: S_CMD_S,
                allow_when_typing: true,
            },
            Self::FileSaveAs => CommandMeta {
                id: "file.save_as",
                category: C::File,
                title: "File ▸ Save as…",
                keywords: "",
                defaults: S_SHIFT_CMD_S,
                allow_when_typing: true,
            },
            Self::FileRevert => CommandMeta {
                id: "file.revert",
                category: C::File,
                title: "File ▸ Revert",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileImportGraphics => CommandMeta {
                id: "file.import.graphics",
                category: C::File,
                title: "File ▸ Import ▸ Import graphics to Stage…",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileImportLegacyFlash => CommandMeta {
                id: "file.import.legacy_flash",
                category: C::File,
                title: "File ▸ Open… (Legacy FLA / XFL / SWF)",
                keywords: "fla xfl swf import legacy open",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportVideo => CommandMeta {
                id: "file.export.video",
                category: C::File,
                title: "File ▸ Export ▸ Export video…",
                keywords: "mp4 webm mov gif png sequence movie",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportAudio => CommandMeta {
                id: "file.export.audio",
                category: C::File,
                title: "File ▸ Export ▸ Export audio…",
                keywords: "wav mp3 ogg aac sound",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportLottie => CommandMeta {
                id: "file.export.lottie",
                category: C::File,
                title: "File ▸ Export ▸ Export Lottie…",
                keywords: "bodymovin json animation vector",
                defaults: S_ALT_SHIFT_CMD_L,
                allow_when_typing: false,
            },
            Self::FileExportAfterEffects => CommandMeta {
                id: "file.export.after_effects",
                category: C::File,
                title: "File ▸ Export ▸ Export After Effects (.aep)…",
                keywords: "aep aepx jsx adobe after effects composition expressions vector interchange",
                defaults: S_ALT_SHIFT_CMD_A,
                allow_when_typing: false,
            },
            Self::FileExportXcodeSwift => CommandMeta {
                id: "file.export.xcode_swift",
                category: C::File,
                title: "File ▸ Export ▸ Export Xcode Project (Swift, Experimental)…",
                keywords: "xcode swift xcodeproj ios macos apple coregraphics swifthost native app experimental",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportTextureAtlas => CommandMeta {
                id: "file.export.texture_atlas",
                category: C::File,
                title: "File ▸ Export ▸ Export Texture Atlas…",
                keywords: "sprite sheet spritesheet starling easeljs css json atlas pack",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportSwf => CommandMeta {
                id: "file.export.swf",
                category: C::File,
                title: "File ▸ Export ▸ Export Flash Movie (.swf)…",
                keywords: "swf flash player movie bytecode",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportSwfFp8 => CommandMeta {
                id: "file.export.swf_fp8",
                category: C::File,
                title: "File ▸ Export ▸ Export SWF Target ▸ Flash Player 8 (AVM1)…",
                keywords: "swf flash player 8 avm1 actionscript 1 2 bytecode",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportSwfFp9 => CommandMeta {
                id: "file.export.swf_fp9",
                category: C::File,
                title: "File ▸ Export ▸ Export SWF Target ▸ Flash Player 9 (AVM2)…",
                keywords: "swf flash player 9 avm2 actionscript 3 bytecode",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportSwfFp10 => CommandMeta {
                id: "file.export.swf_fp10",
                category: C::File,
                title: "File ▸ Export ▸ Export SWF Target ▸ Flash Player 10 (AVM2)…",
                keywords: "swf flash player 10 avm2 actionscript 3 bytecode",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FileExportSwfFp10Scriptless => CommandMeta {
                id: "file.export.swf_fp10_scriptless",
                category: C::File,
                title: "File ▸ Export ▸ Export SWF Target ▸ Flash Player 10 (Visuals Only)…",
                keywords: "swf flash player 10 visuals scriptless animation",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::FilePublishSettings => CommandMeta {
                id: "file.publish_settings",
                category: C::File,
                title: "File ▸ Publish settings…",
                keywords: "",
                defaults: S_SHIFT_F12,
                allow_when_typing: false,
            },
            Self::FilePublish => CommandMeta {
                id: "file.publish",
                category: C::File,
                title: "File ▸ Publish",
                keywords: "export html5",
                defaults: S_PUBLISH,
                allow_when_typing: false,
            },
            Self::EditUndo => CommandMeta {
                id: "edit.undo",
                category: C::Edit,
                title: "Edit ▸ Undo",
                keywords: "",
                defaults: S_CMD_Z,
                allow_when_typing: false,
            },
            Self::EditRedo => CommandMeta {
                id: "edit.redo",
                category: C::Edit,
                title: "Edit ▸ Redo",
                keywords: "",
                defaults: S_SHIFT_CMD_Z,
                allow_when_typing: false,
            },
            Self::EditCut => CommandMeta {
                id: "edit.cut",
                category: C::Edit,
                title: "Edit ▸ Cut",
                keywords: "",
                defaults: S_CMD_X,
                allow_when_typing: false,
            },
            Self::EditCopy => CommandMeta {
                id: "edit.copy",
                category: C::Edit,
                title: "Edit ▸ Copy",
                keywords: "",
                defaults: S_CMD_C,
                allow_when_typing: false,
            },
            Self::EditPaste => CommandMeta {
                id: "edit.paste",
                category: C::Edit,
                title: "Edit ▸ Paste in centre",
                keywords: "paste",
                defaults: S_CMD_V,
                allow_when_typing: false,
            },
            Self::EditPasteInPlace => CommandMeta {
                id: "edit.paste_in_place",
                category: C::Edit,
                title: "Edit ▸ Paste in place",
                keywords: "",
                defaults: S_SHIFT_CMD_V,
                allow_when_typing: false,
            },
            Self::EditClear => CommandMeta {
                id: "edit.clear",
                category: C::Edit,
                title: "Edit ▸ Clear",
                keywords: "delete",
                defaults: S_BACKSPACE,
                allow_when_typing: false,
            },
            Self::EditDuplicate => CommandMeta {
                id: "edit.duplicate",
                category: C::Edit,
                title: "Edit ▸ Duplicate",
                keywords: "",
                defaults: S_CMD_D,
                allow_when_typing: false,
            },
            Self::EditSelectAll => CommandMeta {
                id: "edit.select_all",
                category: C::Edit,
                title: "Edit ▸ Select all",
                keywords: "",
                defaults: S_CMD_A,
                allow_when_typing: false,
            },
            Self::EditDeselect => CommandMeta {
                id: "edit.deselect",
                category: C::Edit,
                title: "Edit ▸ Deselect",
                keywords: "",
                defaults: S_SHIFT_CMD_A,
                allow_when_typing: false,
            },
            Self::EditFindAndReplace => CommandMeta {
                id: "edit.find_and_replace",
                category: C::Edit,
                title: "Edit ▸ Find and replace",
                keywords: "",
                defaults: S_CMD_F,
                allow_when_typing: false,
            },
            Self::EditTimelineCutFrames => CommandMeta {
                id: "edit.timeline.cut_frames",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Cut frames",
                keywords: "",
                defaults: S_ALT_CMD_X,
                allow_when_typing: false,
            },
            Self::EditTimelineCopyFrames => CommandMeta {
                id: "edit.timeline.copy_frames",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Copy frames",
                keywords: "",
                defaults: S_ALT_CMD_C,
                allow_when_typing: false,
            },
            Self::EditTimelinePasteFrames => CommandMeta {
                id: "edit.timeline.paste_frames",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Paste frames",
                keywords: "",
                defaults: S_ALT_CMD_V,
                allow_when_typing: false,
            },
            Self::EditTimelineClearFrames => CommandMeta {
                id: "edit.timeline.clear_frames",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Clear frames",
                keywords: "",
                defaults: S_ALT_BACKSPACE,
                allow_when_typing: false,
            },
            Self::EditTimelineRemoveFrames => CommandMeta {
                id: "edit.timeline.remove_frames",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Remove frames",
                keywords: "keyframe",
                defaults: S_SHIFT_F5,
                allow_when_typing: false,
            },
            Self::EditTimelineSelectAllFrames => CommandMeta {
                id: "edit.timeline.select_all_frames",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Select all frames",
                keywords: "",
                defaults: S_ALT_CMD_A,
                allow_when_typing: false,
            },
            Self::EditTimelineReverseFrames => CommandMeta {
                id: "edit.timeline.reverse_frames",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Reverse frames",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::EditTimelineSyncSymbols => CommandMeta {
                id: "edit.timeline.sync_symbols",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Synchronise symbols",
                keywords: "synchronize",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::EditTimelineCopyMotion => CommandMeta {
                id: "edit.timeline.copy_motion",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Copy motion",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::EditTimelinePasteMotion => CommandMeta {
                id: "edit.timeline.paste_motion",
                category: C::Edit,
                title: "Edit ▸ Timeline ▸ Paste motion",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::EditSymbols => CommandMeta {
                id: "edit.edit_symbols",
                category: C::Edit,
                title: "Edit ▸ Edit symbols",
                keywords: "",
                defaults: S_CMD_E,
                allow_when_typing: false,
            },
            Self::EditSendToAi => CommandMeta {
                id: "edit.send_to_ai",
                category: C::Edit,
                title: "Edit ▸ Send to AI…",
                keywords: "ai assistant prompt llm openai anthropic gemini",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::EditPreferences => CommandMeta {
                id: "edit.preferences",
                category: C::Edit,
                title: "Edit ▸ Preferences…",
                keywords: "",
                defaults: S_CMD_U,
                allow_when_typing: false,
            },
            Self::EditKeyboardShortcuts => CommandMeta {
                id: "edit.keyboard_shortcuts",
                category: C::Edit,
                title: "Edit ▸ Keyboard shortcuts…",
                keywords: "",
                defaults: S_ALT_SHIFT_CMD_K,
                allow_when_typing: false,
            },
            Self::ViewZoomIn => CommandMeta {
                id: "view.zoom_in",
                category: C::View,
                title: "View ▸ Zoom in",
                keywords: "",
                defaults: S_CMD_EQUALS,
                allow_when_typing: false,
            },
            Self::ViewZoomOut => CommandMeta {
                id: "view.zoom_out",
                category: C::View,
                title: "View ▸ Zoom out",
                keywords: "",
                defaults: S_CMD_MINUS,
                allow_when_typing: false,
            },
            Self::ViewZoom100 => CommandMeta {
                id: "view.zoom_100",
                category: C::View,
                title: "View ▸ Magnification ▸ 100 %",
                keywords: "actual size",
                defaults: S_CMD_1,
                allow_when_typing: false,
            },
            Self::ViewFitInWindow => CommandMeta {
                id: "view.fit_in_window",
                category: C::View,
                title: "View ▸ Magnification ▸ Fit in window",
                keywords: "",
                defaults: S_CMD_0,
                allow_when_typing: false,
            },
            Self::ViewRulers => CommandMeta {
                id: "view.rulers",
                category: C::View,
                title: "View ▸ Rulers",
                keywords: "",
                defaults: S_ALT_SHIFT_CMD_R,
                allow_when_typing: false,
            },
            Self::ViewGridShow => CommandMeta {
                id: "view.grid.show",
                category: C::View,
                title: "View ▸ Grid ▸ Show grid",
                keywords: "",
                defaults: S_CMD_QUOTE,
                allow_when_typing: false,
            },
            Self::ViewGridSnap => CommandMeta {
                id: "view.grid.snap",
                category: C::View,
                title: "View ▸ Grid ▸ Snap to grid",
                keywords: "",
                defaults: S_SHIFT_CMD_QUOTE,
                allow_when_typing: false,
            },
            Self::ViewGridEdit => CommandMeta {
                id: "view.grid.edit",
                category: C::View,
                title: "View ▸ Grid ▸ Edit grid…",
                keywords: "view settings",
                defaults: S_ALT_CMD_G,
                allow_when_typing: false,
            },
            Self::ViewGuidesShow => CommandMeta {
                id: "view.guides.show",
                category: C::View,
                title: "View ▸ Guides ▸ Show guides",
                keywords: "",
                defaults: S_CMD_SEMI,
                allow_when_typing: false,
            },
            Self::ViewGuidesLock => CommandMeta {
                id: "view.guides.lock",
                category: C::View,
                title: "View ▸ Guides ▸ Lock guides",
                keywords: "",
                defaults: S_ALT_CMD_SEMI,
                allow_when_typing: false,
            },
            Self::ViewGuidesSnap => CommandMeta {
                id: "view.guides.snap",
                category: C::View,
                title: "View ▸ Guides ▸ Snap to guides",
                keywords: "",
                defaults: S_SHIFT_CMD_SEMI,
                allow_when_typing: false,
            },
            Self::ViewShowShapeHints => CommandMeta {
                id: "view.show_shape_hints",
                category: C::View,
                title: "View ▸ Show shape hints",
                keywords: "morph tween hints",
                defaults: S_ALT_CMD_H,
                allow_when_typing: false,
            },
            Self::CaptureStageA => CommandMeta {
                id: "view.stage_ab.capture_a",
                category: C::View,
                title: "View ▸ Stage A/B ▸ Capture Stage Snapshot A",
                keywords: "stage ab snapshot a reference compare",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::CaptureStageB => CommandMeta {
                id: "view.stage_ab.capture_b",
                category: C::View,
                title: "View ▸ Stage A/B ▸ Capture Stage Snapshot B",
                keywords: "stage ab snapshot b reference compare",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ToggleStageAbSplit => CommandMeta {
                id: "view.stage_ab.toggle_split",
                category: C::View,
                title: "View ▸ Stage A/B ▸ Toggle Stage A/B Split Comparison",
                keywords: "stage ab split comparison view reference",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::InsertNewSymbol => CommandMeta {
                id: "insert.new_symbol",
                category: C::Insert,
                title: "Insert ▸ New symbol…",
                keywords: "",
                defaults: S_CMD_F8,
                allow_when_typing: false,
            },
            Self::InsertLayer => CommandMeta {
                id: "insert.layer",
                category: C::Insert,
                title: "Insert ▸ Layer",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::InsertLayerFolder => CommandMeta {
                id: "insert.layer_folder",
                category: C::Insert,
                title: "Insert ▸ Layer folder",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::InsertMotionGuide => CommandMeta {
                id: "insert.motion_guide",
                category: C::Insert,
                title: "Insert ▸ Motion guide",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::InsertFrame => CommandMeta {
                id: "insert.frame",
                category: C::Insert,
                title: "Insert ▸ Frame",
                keywords: "keyframe",
                defaults: S_F5,
                allow_when_typing: false,
            },
            Self::InsertKeyframe => CommandMeta {
                id: "insert.keyframe",
                category: C::Insert,
                title: "Insert ▸ Keyframe",
                keywords: "",
                defaults: S_F6,
                allow_when_typing: false,
            },
            Self::InsertBlankKeyframe => CommandMeta {
                id: "insert.blank_keyframe",
                category: C::Insert,
                title: "Insert ▸ Blank keyframe",
                keywords: "",
                defaults: S_F7,
                allow_when_typing: false,
            },
            Self::InsertClassicTween => CommandMeta {
                id: "insert.classic_tween",
                category: C::Insert,
                title: "Insert ▸ Classic tween",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::InsertShapeTween => CommandMeta {
                id: "insert.shape_tween",
                category: C::Insert,
                title: "Insert ▸ Shape tween",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::InsertMotionTween => CommandMeta {
                id: "insert.motion_tween",
                category: C::Insert,
                title: "Insert ▸ Motion tween",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::InsertScene => CommandMeta {
                id: "insert.scene",
                category: C::Insert,
                title: "Insert ▸ Scene",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::AddTimelineMarker => CommandMeta {
                id: "insert.timeline_marker",
                category: C::Insert,
                title: "Insert ▸ Timeline Marker at Playhead",
                keywords: "marker cue point comment frame",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyDocument => CommandMeta {
                id: "modify.document",
                category: C::Document,
                title: "Document ▸ Document settings…",
                keywords: "",
                defaults: S_CMD_J,
                allow_when_typing: false,
            },
            Self::ModifyConvertToSymbol => CommandMeta {
                id: "modify.convert_to_symbol",
                category: C::Modify,
                title: "Modify ▸ Convert to symbol…",
                keywords: "",
                defaults: S_F8,
                allow_when_typing: false,
            },
            Self::ModifyBreakApart => CommandMeta {
                id: "modify.break_apart",
                category: C::Modify,
                title: "Modify ▸ Break apart",
                keywords: "",
                defaults: S_CMD_B,
                // Point/box text creation focuses the Properties text field. Flash's classic
                // ⌘B object command must still break the selected text apart from that state.
                allow_when_typing: true,
            },
            Self::ModifyTraceBitmap => CommandMeta {
                id: "modify.bitmap.trace_bitmap",
                category: C::Modify,
                title: "Modify ▸ Bitmap ▸ Trace bitmap…",
                keywords: "vectorize image raster",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyDistributeToLayers => CommandMeta {
                id: "modify.timeline.distribute_to_layers",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Distribute to layers",
                keywords: "",
                defaults: S_SHIFT_CMD_D,
                allow_when_typing: false,
            },
            Self::ModifyTimelineLayerProperties => CommandMeta {
                id: "modify.timeline.layer_properties",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Layer properties…",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyTimelineClearKeyframe => CommandMeta {
                id: "modify.timeline.clear_keyframe",
                category: C::Modify,
                title: "Clear keyframe",
                keywords: "modify timeline",
                defaults: S_SHIFT_F6,
                allow_when_typing: false,
            },
            Self::ModifyTimelineConvertToKeyframes => CommandMeta {
                id: "modify.timeline.convert_to_keyframes",
                category: C::Modify,
                title: "Convert to keyframes",
                keywords: "modify timeline",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyTimelineConvertToBlankKeyframes => CommandMeta {
                id: "modify.timeline.convert_to_blank_keyframes",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Convert to blank keyframes",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyTimelineSplitClip => CommandMeta {
                id: "modify.timeline.split_clip",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Split clip at playhead",
                keywords: "razor cut blade video audio montage",
                defaults: S_SHIFT_CMD_K,
                allow_when_typing: false,
            },
            Self::ModifyTimelineLinkTracks => CommandMeta {
                id: "modify.timeline.link_tracks",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Link video & audio",
                keywords: "montage sync premiere",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyTimelineUnlinkTracks => CommandMeta {
                id: "modify.timeline.unlink_tracks",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Unlink video & audio",
                keywords: "montage async j-cut l-cut premiere",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ApplyMotionWiggler => CommandMeta {
                id: "modify.timeline.apply_motion_wiggler",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Apply Motion Wiggler to Tween Span",
                keywords: "wiggler motion tween noise frequency magnitude",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ToggleMotionSketch => CommandMeta {
                id: "modify.timeline.toggle_motion_sketch",
                category: C::Modify,
                title: "Modify ▸ Timeline ▸ Toggle Motion Sketch Capture",
                keywords: "motion sketch capture freehand path",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ExpandShapeAppearance => CommandMeta {
                id: "modify.shape.expand_appearance",
                category: C::Modify,
                title: "Modify ▸ Shape ▸ Expand Shape Appearance to Editable Paths",
                keywords: "expand appearance graphic style modifiers effects vector paths",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyFreeTransform => CommandMeta {
                id: "modify.transform.free_transform",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Free Transform",
                keywords: "scale rotate skew distort envelope",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyDistort => CommandMeta {
                id: "modify.transform.distort",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Distort",
                keywords: "perspective taper corner quad",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyEnvelope => CommandMeta {
                id: "modify.transform.envelope",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Envelope",
                keywords: "warp mesh bezier cage",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyScale => CommandMeta {
                id: "modify.transform.scale",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Scale",
                keywords: "resize",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyRotateAndSkew => CommandMeta {
                id: "modify.transform.rotate_and_skew",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Rotate and Skew",
                keywords: "shear",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyScaleAndRotate => CommandMeta {
                id: "modify.transform.scale_and_rotate",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Scale and Rotate…",
                keywords: "numeric percent degrees",
                defaults: S_ALT_CMD_S,
                allow_when_typing: false,
            },
            Self::ModifyRotate90Cw => CommandMeta {
                id: "modify.transform.rotate_90_cw",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Rotate 90° CW",
                keywords: "clockwise",
                defaults: S_SHIFT_CMD_9,
                allow_when_typing: false,
            },
            Self::ModifyRotate90Ccw => CommandMeta {
                id: "modify.transform.rotate_90_ccw",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Rotate 90° CCW",
                keywords: "counterclockwise",
                defaults: S_SHIFT_CMD_7,
                allow_when_typing: false,
            },
            Self::ModifyFlipVertical => CommandMeta {
                id: "modify.transform.flip_vertical",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Flip Vertical",
                keywords: "mirror",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyFlipHorizontal => CommandMeta {
                id: "modify.transform.flip_horizontal",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Flip Horizontal",
                keywords: "mirror",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyRemoveTransform => CommandMeta {
                id: "modify.transform.remove_transform",
                category: C::Modify,
                title: "Modify ▸ Transform ▸ Remove Transform",
                keywords: "reset identity",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyDeleteEnvelope => CommandMeta {
                id: "modify.combine_objects.delete_envelope",
                category: C::Modify,
                title: "Modify ▸ Combine objects ▸ Delete Envelope",
                keywords: "envelope reset",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ModifyArrangeFront => CommandMeta {
                id: "modify.arrange.front",
                category: C::Modify,
                title: "Modify ▸ Arrange ▸ Bring to front",
                keywords: "depth z-order stack",
                defaults: S_ARRANGE_FRONT,
                allow_when_typing: false,
            },
            Self::ModifyArrangeForward => CommandMeta {
                id: "modify.arrange.forward",
                category: C::Modify,
                title: "Modify ▸ Arrange ▸ Bring forward",
                keywords: "depth z-order stack",
                defaults: S_ARRANGE_FWD,
                allow_when_typing: false,
            },
            Self::ModifyArrangeBackward => CommandMeta {
                id: "modify.arrange.backward",
                category: C::Modify,
                title: "Modify ▸ Arrange ▸ Send backward",
                keywords: "depth z-order stack",
                defaults: S_ARRANGE_BWD,
                allow_when_typing: false,
            },
            Self::ModifyArrangeBack => CommandMeta {
                id: "modify.arrange.back",
                category: C::Modify,
                title: "Modify ▸ Arrange ▸ Send to back",
                keywords: "depth z-order stack",
                defaults: S_ARRANGE_BACK,
                allow_when_typing: false,
            },
            Self::ModifyGroup => CommandMeta {
                id: "modify.group",
                category: C::Modify,
                title: "Modify ▸ Group",
                keywords: "",
                defaults: S_CMD_G,
                allow_when_typing: true,
            },
            Self::ModifyUngroup => CommandMeta {
                id: "modify.ungroup",
                category: C::Modify,
                title: "Modify ▸ Ungroup",
                keywords: "",
                defaults: S_SHIFT_CMD_G,
                allow_when_typing: true,
            },
            Self::ModifyAddShapeHint => CommandMeta {
                id: "modify.shape.add_shape_hint",
                category: C::Modify,
                title: "Modify ▸ Shape ▸ Add shape hint",
                keywords: "morph tween hint",
                defaults: S_SHIFT_CMD_H,
                allow_when_typing: false,
            },
            Self::ModifyRemoveAllShapeHints => CommandMeta {
                id: "modify.shape.remove_all_hints",
                category: C::Modify,
                title: "Modify ▸ Shape ▸ Remove all hints",
                keywords: "clear delete shape hints morph",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ControlPlay => CommandMeta {
                id: "control.play",
                category: C::Control,
                title: "Control ▸ Play",
                keywords: "stop pause preview",
                defaults: S_ENTER,
                allow_when_typing: false,
            },
            Self::ControlRewind => CommandMeta {
                id: "control.rewind",
                category: C::Control,
                title: "Control ▸ Rewind",
                keywords: "",
                defaults: S_ALT_SHIFT_R,
                allow_when_typing: false,
            },
            Self::ControlGoToEnd => CommandMeta {
                id: "control.go_to_end",
                category: C::Control,
                title: "Control ▸ Go to end",
                keywords: "",
                defaults: S_ALT_SHIFT_PERIOD,
                allow_when_typing: false,
            },
            Self::ControlStepForward => CommandMeta {
                id: "control.step_forward",
                category: C::Control,
                title: "Control ▸ Step forward one frame",
                keywords: "next frame",
                defaults: S_STEP_FWD,
                allow_when_typing: false,
            },
            Self::ControlStepBack => CommandMeta {
                id: "control.step_back",
                category: C::Control,
                title: "Control ▸ Step back one frame",
                keywords: "previous frame",
                defaults: S_STEP_BACK,
                allow_when_typing: false,
            },
            Self::ControlTestMovie => CommandMeta {
                id: "control.test_movie",
                category: C::Control,
                title: "Control ▸ Test movie",
                keywords: "",
                defaults: S_CMD_ENTER,
                allow_when_typing: true,
            },
            Self::ControlTestScene => CommandMeta {
                id: "control.test_scene",
                category: C::Control,
                title: "Control ▸ Test scene",
                keywords: "",
                defaults: S_ALT_CMD_ENTER,
                allow_when_typing: true,
            },
            Self::ControlLoopPlayback => CommandMeta {
                id: "control.loop_playback",
                category: C::Control,
                title: "Control ▸ Loop playback",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ControlPlayAllScenes => CommandMeta {
                id: "control.play_all_scenes",
                category: C::Control,
                title: "Control ▸ Play all scenes",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ControlEnableSimpleButtons => CommandMeta {
                id: "control.enable_simple_buttons",
                category: C::Control,
                title: "Control ▸ Enable simple buttons",
                keywords: "",
                defaults: S_ALT_CMD_B,
                allow_when_typing: false,
            },
            Self::ControlMuteSounds => CommandMeta {
                id: "control.mute_sounds",
                category: C::Control,
                title: "Control ▸ Mute sounds",
                keywords: "",
                defaults: S_ALT_CMD_M,
                allow_when_typing: false,
            },
            Self::SetWorkAreaIn => CommandMeta {
                id: "control.work_area_in",
                category: C::Control,
                title: "Control ▸ Set Work Area In at Playhead",
                keywords: "work area loop in bracket",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::SetWorkAreaOut => CommandMeta {
                id: "control.work_area_out",
                category: C::Control,
                title: "Control ▸ Set Work Area Out at Playhead",
                keywords: "work area loop out bracket",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ClearWorkArea => CommandMeta {
                id: "control.clear_work_area",
                category: C::Control,
                title: "Control ▸ Clear Work Area",
                keywords: "work area reset loop",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::NextTimelineMarker => CommandMeta {
                id: "control.next_timeline_marker",
                category: C::Control,
                title: "Control ▸ Go to Next Timeline Marker",
                keywords: "marker next cue point",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::PreviousTimelineMarker => CommandMeta {
                id: "control.previous_timeline_marker",
                category: C::Control,
                title: "Control ▸ Go to Previous Timeline Marker",
                keywords: "marker previous cue point",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowTimeline => CommandMeta {
                id: "window.timeline",
                category: C::Window,
                title: "Window ▸ Panels ▸ Timeline",
                keywords: "",
                defaults: S_ALT_CMD_T,
                allow_when_typing: false,
            },
            Self::WindowTools => CommandMeta {
                id: "window.tools",
                category: C::Window,
                title: "Window ▸ Panels ▸ Tools",
                keywords: "",
                defaults: S_CMD_F2,
                allow_when_typing: false,
            },
            Self::WindowProperties => CommandMeta {
                id: "window.properties",
                category: C::Window,
                title: "Window ▸ Panels ▸ Properties",
                keywords: "",
                defaults: S_CMD_F3,
                allow_when_typing: false,
            },
            Self::WindowLibrary => CommandMeta {
                id: "window.library",
                category: C::Window,
                title: "Window ▸ Panels ▸ Library",
                keywords: "",
                defaults: S_CMD_L,
                allow_when_typing: false,
            },
            Self::WindowActions => CommandMeta {
                id: "window.actions",
                category: C::Window,
                title: "Window ▸ Panels ▸ Actions",
                keywords: "script code",
                defaults: S_F9,
                allow_when_typing: true,
            },
            Self::WindowAlign => CommandMeta {
                id: "window.align",
                category: C::Window,
                title: "Window ▸ Panels ▸ Align",
                keywords: "",
                defaults: S_CMD_K,
                allow_when_typing: false,
            },
            Self::WindowColor => CommandMeta {
                id: "window.color",
                category: C::Window,
                title: "Window ▸ Panels ▸ Color",
                keywords: "",
                defaults: S_SHIFT_CMD_F9,
                allow_when_typing: false,
            },
            Self::WindowSwatches => CommandMeta {
                id: "window.swatches",
                category: C::Window,
                title: "Window ▸ Panels ▸ Swatches",
                keywords: "",
                defaults: S_CMD_F9,
                allow_when_typing: false,
            },
            Self::WindowFilters => CommandMeta {
                id: "window.filters",
                category: C::Window,
                title: "Window ▸ Panels ▸ Filters",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowTransform => CommandMeta {
                id: "window.transform",
                category: C::Window,
                title: "Window ▸ Panels ▸ Transform",
                keywords: "",
                defaults: S_CMD_T,
                allow_when_typing: false,
            },
            Self::WindowInfo => CommandMeta {
                id: "window.info",
                category: C::Window,
                title: "Window ▸ Panels ▸ Info",
                keywords: "",
                defaults: S_CMD_I,
                allow_when_typing: false,
            },
            Self::WindowEase => CommandMeta {
                id: "window.ease",
                category: C::Window,
                title: "Window ▸ Panels ▸ Ease",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowHistory => CommandMeta {
                id: "window.history",
                category: C::Window,
                title: "Window ▸ Panels ▸ History",
                keywords: "",
                defaults: S_CMD_F10,
                allow_when_typing: false,
            },
            Self::WindowScene => CommandMeta {
                id: "window.scene",
                category: C::Window,
                title: "Window ▸ Panels ▸ Scene",
                keywords: "",
                defaults: S_SHIFT_F2,
                allow_when_typing: false,
            },
            Self::WindowCompilerErrors => CommandMeta {
                id: "window.compiler_errors",
                category: C::Window,
                title: "Window ▸ Panels ▸ Compiler errors",
                keywords: "",
                defaults: S_ALT_F2,
                allow_when_typing: false,
            },
            Self::WindowOutput => CommandMeta {
                id: "window.output",
                category: C::Window,
                title: "Window ▸ Panels ▸ Output",
                keywords: "",
                defaults: S_F2,
                allow_when_typing: false,
            },
            Self::WindowCodeSnippets => CommandMeta {
                id: "window.code_snippets",
                category: C::Window,
                title: "Window ▸ Panels ▸ Code snippets",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowMovieExplorer => CommandMeta {
                id: "window.movie_explorer",
                category: C::Window,
                title: "Window ▸ Panels ▸ Movie Explorer",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowAccessibility => CommandMeta {
                id: "window.accessibility",
                category: C::Window,
                title: "Window ▸ Panels ▸ Accessibility",
                keywords: "",
                defaults: S_SHIFT_F11,
                allow_when_typing: false,
            },
            Self::WindowMotionEditor => CommandMeta {
                id: "window.motion_editor",
                category: C::Window,
                title: "Window ▸ Panels ▸ Motion editor",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowDebugger => CommandMeta {
                id: "window.debugger",
                category: C::Window,
                title: "Window ▸ Panels ▸ Debugger",
                keywords: "debug breakpoints call stack variables",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowBrushes => CommandMeta {
                id: "window.brushes",
                category: C::Window,
                title: "Window ▸ Panels ▸ Brushes",
                keywords: "brush presets",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowProject => CommandMeta {
                id: "window.project",
                category: C::Window,
                title: "Window ▸ Panels ▸ Project",
                keywords: "",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::WindowHidePanels => CommandMeta {
                id: "window.hide_panels",
                category: C::Window,
                title: "Window ▸ Hide panels",
                keywords: "",
                defaults: S_F4,
                allow_when_typing: false,
            },
            Self::WindowInspectorPriority => CommandMeta {
                id: "window.inspector_priority",
                category: C::Window,
                title: "Window ▸ Inspector priority",
                keywords: "properties dock expand focus",
                defaults: S_ALT_CMD_F3,
                allow_when_typing: false,
            },
            Self::WindowLibraryPriority => CommandMeta {
                id: "window.library_priority",
                category: C::Window,
                title: "Window ▸ Library priority",
                keywords: "library dock expand focus",
                defaults: S_ALT_CMD_L,
                allow_when_typing: false,
            },
            Self::HelpSearchFunctions => CommandMeta {
                id: "help.search_functions",
                category: C::Help,
                title: "Help ▸ Search functions…",
                keywords: "command palette quick open find menu action",
                defaults: S_F1,
                allow_when_typing: true,
            },
            Self::HelpManual => CommandMeta {
                id: "help.manual",
                category: C::Help,
                title: "Help ▸ NeoFlash Help",
                keywords: "documentation guide user manual chapters",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::HelpScriptingReference => CommandMeta {
                id: "help.scripting_reference",
                category: C::Help,
                title: "Help ▸ Scripting Reference…",
                keywords: "actionscript as1 as2 as3 javascript typescript api reference",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::HelpOpenExample => CommandMeta {
                id: "help.open_example",
                category: C::Help,
                title: "Help ▸ Open example",
                keywords: "demo sample project",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::HelpCheckForUpdates => CommandMeta {
                id: "help.check_for_updates",
                category: C::Help,
                title: "Help ▸ Check for Updates…",
                keywords: "updater release version download",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::HelpSendBetaFeedback => CommandMeta {
                id: "help.send_beta_feedback",
                category: C::Help,
                title: "Help ▸ Send Beta Feedback…",
                keywords: "bug report issue screenshot feedback",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::HelpAbout => CommandMeta {
                id: "help.about",
                category: C::Help,
                title: "Help ▸ About NeoFlash",
                keywords: "version commit license credits",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ToolSelect => CommandMeta {
                id: "tool.select",
                category: C::Tools,
                title: "Tools ▸ Selection",
                keywords: "",
                defaults: S_TOOL_V,
                allow_when_typing: false,
            },
            Self::ToolSubselect => CommandMeta {
                id: "tool.subselect",
                category: C::Tools,
                title: "Tools ▸ Subselection",
                keywords: "edit points",
                defaults: S_TOOL_A,
                allow_when_typing: false,
            },
            Self::ToolTransform => CommandMeta {
                id: "tool.transform",
                category: C::Tools,
                title: "Tools ▸ Free Transform",
                keywords: "",
                defaults: S_TOOL_Q,
                allow_when_typing: false,
            },
            Self::ToolGradient => CommandMeta {
                id: "tool.gradient",
                category: C::Tools,
                title: "Tools ▸ Gradient Transform",
                keywords: "",
                defaults: S_TOOL_F,
                allow_when_typing: false,
            },
            Self::ToolLasso => CommandMeta {
                id: "tool.lasso",
                category: C::Tools,
                title: "Tools ▸ Lasso",
                keywords: "",
                defaults: S_TOOL_L,
                allow_when_typing: false,
            },
            Self::ToolPen => CommandMeta {
                id: "tool.pen",
                category: C::Tools,
                title: "Tools ▸ Pen",
                keywords: "",
                defaults: S_TOOL_P,
                allow_when_typing: false,
            },
            Self::ToolLine => CommandMeta {
                id: "tool.line",
                category: C::Tools,
                title: "Tools ▸ Line",
                keywords: "",
                defaults: S_TOOL_N,
                allow_when_typing: false,
            },
            Self::ToolText => CommandMeta {
                id: "tool.text",
                category: C::Tools,
                title: "Tools ▸ Text",
                keywords: "",
                defaults: S_TOOL_T,
                allow_when_typing: false,
            },
            Self::ToolRectangle => CommandMeta {
                id: "tool.rectangle",
                category: C::Tools,
                title: "Tools ▸ Rectangle",
                keywords: "",
                defaults: S_TOOL_R,
                allow_when_typing: false,
            },
            Self::ToolOval => CommandMeta {
                id: "tool.oval",
                category: C::Tools,
                title: "Tools ▸ Oval",
                keywords: "ellipse",
                defaults: S_TOOL_O,
                allow_when_typing: false,
            },
            Self::ToolPolyStar => CommandMeta {
                id: "tool.polystar",
                category: C::Tools,
                title: "Tools ▸ PolyStar",
                keywords: "polygon star",
                defaults: &[],
                allow_when_typing: false,
            },
            Self::ToolPencil => CommandMeta {
                id: "tool.pencil",
                category: C::Tools,
                title: "Tools ▸ Pencil",
                keywords: "",
                defaults: S_TOOL_Y,
                allow_when_typing: false,
            },
            Self::ToolBrush => CommandMeta {
                id: "tool.brush",
                category: C::Tools,
                title: "Tools ▸ Brush",
                keywords: "",
                defaults: S_TOOL_B,
                allow_when_typing: false,
            },
            Self::ToolBucket => CommandMeta {
                id: "tool.bucket",
                category: C::Tools,
                title: "Tools ▸ Paint Bucket",
                keywords: "",
                defaults: S_TOOL_K,
                allow_when_typing: false,
            },
            Self::ToolInk => CommandMeta {
                id: "tool.ink",
                category: C::Tools,
                title: "Tools ▸ Ink Bottle",
                keywords: "",
                defaults: S_TOOL_S,
                allow_when_typing: false,
            },
            Self::ToolEyedropper => CommandMeta {
                id: "tool.eyedropper",
                category: C::Tools,
                title: "Tools ▸ Eyedropper",
                keywords: "",
                defaults: S_TOOL_I,
                allow_when_typing: false,
            },
            Self::ToolEraser => CommandMeta {
                id: "tool.eraser",
                category: C::Tools,
                title: "Tools ▸ Eraser",
                keywords: "",
                defaults: S_TOOL_E,
                allow_when_typing: false,
            },
            Self::ToolRazor => CommandMeta {
                id: "tool.razor",
                category: C::Tools,
                title: "Tools ▸ Razor",
                keywords: "blade cut split clip montage premiere",
                defaults: S_TOOL_C,
                allow_when_typing: false,
            },
            Self::ToolDeco => CommandMeta {
                id: "tool.deco",
                category: C::Tools,
                title: "Tools ▸ Deco",
                keywords: "vine symmetry flower lightning procedural pattern",
                defaults: S_TOOL_U,
                allow_when_typing: false,
            },
            Self::ToolSprayBrush => CommandMeta {
                id: "tool.spray_brush",
                category: C::Tools,
                title: "Tools ▸ Spray Brush",
                keywords: "scatter symbol particles dots",
                defaults: S_TOOL_SHIFT_B,
                allow_when_typing: false,
            },
            Self::ToolBone => CommandMeta {
                id: "tool.bone",
                category: C::Tools,
                title: "Tools ▸ Bone",
                keywords: "ik inverse kinematics armature rig joint",
                defaults: S_TOOL_X,
                allow_when_typing: false,
            },
            Self::ToolBind => CommandMeta {
                id: "tool.bind",
                category: C::Tools,
                title: "Tools ▸ Bind",
                keywords: "ik skin vertex weights bone",
                defaults: S_TOOL_SHIFT_X,
                allow_when_typing: false,
            },
            Self::ToolAssetWarp => CommandMeta {
                id: "tool.asset_warp",
                category: C::Tools,
                title: "Tools ▸ Asset Warp",
                keywords: "puppet pin mesh deform warp",
                defaults: S_TOOL_SHIFT_W,
                allow_when_typing: false,
            },
            Self::ToolTranslate3D => CommandMeta {
                id: "tool.translate_3d",
                category: C::Tools,
                title: "Tools ▸ 3D Translation",
                keywords: "3d z depth perspective move",
                defaults: S_TOOL_G,
                allow_when_typing: false,
            },
            Self::ToolRotate3D => CommandMeta {
                id: "tool.rotate_3d",
                category: C::Tools,
                title: "Tools ▸ 3D Rotation",
                keywords: "3d rotate perspective vanishing point",
                defaults: S_TOOL_W,
                allow_when_typing: false,
            },
            Self::ToolHand => CommandMeta {
                id: "tool.hand",
                category: C::Tools,
                title: "Tools ▸ Hand",
                keywords: "",
                defaults: S_TOOL_H,
                allow_when_typing: false,
            },
            Self::ToolZoom => CommandMeta {
                id: "tool.zoom",
                category: C::Tools,
                title: "Tools ▸ Zoom",
                keywords: "",
                defaults: S_TOOL_ZM,
                allow_when_typing: false,
            },
            Self::ToolObjectDrawing => CommandMeta {
                id: "tool.object_drawing",
                category: C::Tools,
                title: "Tools ▸ Object Drawing",
                keywords: "merge drawing",
                defaults: S_TOOL_J,
                allow_when_typing: false,
            },
        }
    }

    pub const fn as_str(self) -> &'static str {
        self.meta().id
    }

    pub const fn category(self) -> CommandCategory {
        self.meta().category
    }

    pub const fn title(self) -> &'static str {
        self.meta().title
    }

    /// Full `"<Menu> ▸ …"` path used by search, the recorder conflict strip and `"Go to <menu path>"`.
    pub const fn menu_path(self) -> &'static str {
        match self {
            Self::ModifyTimelineClearKeyframe => "Modify ▸ Timeline ▸ Clear keyframe",
            Self::ModifyTimelineConvertToKeyframes => "Modify ▸ Timeline ▸ Convert to keyframes",
            _ => self.meta().title,
        }
    }

    /// Command title inside its `<Menu>` group in `Preferences ▸ Shortcuts` (R-046).
    pub fn row_title(self) -> &'static str {
        let title = self.meta().title;
        if let Some((head, tail)) = title.split_once(" ▸ ")
            && head == self.category().label()
        {
            tail
        } else {
            title
        }
    }

    pub const fn search_keywords(self) -> &'static str {
        self.meta().keywords
    }

    pub const fn default_shortcuts(self) -> &'static [Shortcut] {
        self.meta().defaults
    }

    pub const fn allow_when_typing(self) -> bool {
        self.meta().allow_when_typing
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|cmd| cmd.as_str() == id)
    }

    pub const fn for_panel(panel: PanelId) -> Self {
        match panel {
            PanelId::Timeline => Self::WindowTimeline,
            PanelId::Tools => Self::WindowTools,
            PanelId::Properties => Self::WindowProperties,
            PanelId::Library => Self::WindowLibrary,
            PanelId::Actions => Self::WindowActions,
            PanelId::Align => Self::WindowAlign,
            PanelId::Color => Self::WindowColor,
            PanelId::Swatches => Self::WindowSwatches,
            PanelId::Filters => Self::WindowFilters,
            PanelId::Transform => Self::WindowTransform,
            PanelId::Info => Self::WindowInfo,
            PanelId::Ease => Self::WindowEase,
            PanelId::History => Self::WindowHistory,
            PanelId::Scene => Self::WindowScene,
            PanelId::CompilerErrors => Self::WindowCompilerErrors,
            PanelId::Output => Self::WindowOutput,
            PanelId::CodeSnippets => Self::WindowCodeSnippets,
            PanelId::MovieExplorer => Self::WindowMovieExplorer,
            PanelId::Accessibility => Self::WindowAccessibility,
            PanelId::MotionEditor => Self::WindowMotionEditor,
            PanelId::Debugger => Self::WindowDebugger,
            PanelId::Project => Self::WindowProject,
            PanelId::Brushes => Self::WindowBrushes,
        }
    }

    pub const fn for_tool(tool: Tool) -> Self {
        match tool {
            Tool::Select => Self::ToolSelect,
            Tool::Subselect => Self::ToolSubselect,
            Tool::Transform => Self::ToolTransform,
            Tool::Gradient => Self::ToolGradient,
            Tool::Lasso => Self::ToolLasso,
            Tool::Pen => Self::ToolPen,
            Tool::Line => Self::ToolLine,
            Tool::Text => Self::ToolText,
            Tool::Rectangle => Self::ToolRectangle,
            Tool::Ellipse => Self::ToolOval,
            Tool::PolyStar => Self::ToolPolyStar,
            Tool::Pencil => Self::ToolPencil,
            Tool::Brush => Self::ToolBrush,
            Tool::Bucket => Self::ToolBucket,
            Tool::Ink => Self::ToolInk,
            Tool::Eyedropper => Self::ToolEyedropper,
            Tool::Eraser => Self::ToolEraser,
            Tool::Razor => Self::ToolRazor,
            Tool::Deco => Self::ToolDeco,
            Tool::SprayBrush => Self::ToolSprayBrush,
            Tool::Bone => Self::ToolBone,
            Tool::Bind => Self::ToolBind,
            Tool::AssetWarp => Self::ToolAssetWarp,
            Tool::Translate3D => Self::ToolTranslate3D,
            Tool::Rotate3D => Self::ToolRotate3D,
            Tool::Hand => Self::ToolHand,
            Tool::Zoom => Self::ToolZoom,
        }
    }

    pub const fn panel(self) -> Option<PanelId> {
        match self {
            Self::WindowTimeline => Some(PanelId::Timeline),
            Self::WindowTools => Some(PanelId::Tools),
            Self::WindowProperties => Some(PanelId::Properties),
            Self::WindowLibrary => Some(PanelId::Library),
            Self::WindowActions => Some(PanelId::Actions),
            Self::WindowAlign => Some(PanelId::Align),
            Self::WindowColor => Some(PanelId::Color),
            Self::WindowSwatches => Some(PanelId::Swatches),
            Self::WindowFilters => Some(PanelId::Filters),
            Self::WindowTransform => Some(PanelId::Transform),
            Self::WindowInfo => Some(PanelId::Info),
            Self::WindowEase => Some(PanelId::Ease),
            Self::WindowHistory => Some(PanelId::History),
            Self::WindowScene => Some(PanelId::Scene),
            Self::WindowCompilerErrors => Some(PanelId::CompilerErrors),
            Self::WindowOutput => Some(PanelId::Output),
            Self::WindowCodeSnippets => Some(PanelId::CodeSnippets),
            Self::WindowMovieExplorer => Some(PanelId::MovieExplorer),
            Self::WindowAccessibility => Some(PanelId::Accessibility),
            Self::WindowMotionEditor => Some(PanelId::MotionEditor),
            Self::WindowDebugger => Some(PanelId::Debugger),
            Self::WindowProject => Some(PanelId::Project),
            Self::WindowBrushes => Some(PanelId::Brushes),
            _ => None,
        }
    }

    pub const fn tool(self) -> Option<Tool> {
        match self {
            Self::ToolSelect => Some(Tool::Select),
            Self::ToolSubselect => Some(Tool::Subselect),
            Self::ToolTransform => Some(Tool::Transform),
            Self::ToolGradient => Some(Tool::Gradient),
            Self::ToolLasso => Some(Tool::Lasso),
            Self::ToolPen => Some(Tool::Pen),
            Self::ToolLine => Some(Tool::Line),
            Self::ToolText => Some(Tool::Text),
            Self::ToolRectangle => Some(Tool::Rectangle),
            Self::ToolOval => Some(Tool::Ellipse),
            Self::ToolPolyStar => Some(Tool::PolyStar),
            Self::ToolPencil => Some(Tool::Pencil),
            Self::ToolBrush => Some(Tool::Brush),
            Self::ToolBucket => Some(Tool::Bucket),
            Self::ToolInk => Some(Tool::Ink),
            Self::ToolEyedropper => Some(Tool::Eyedropper),
            Self::ToolEraser => Some(Tool::Eraser),
            Self::ToolRazor => Some(Tool::Razor),
            Self::ToolDeco => Some(Tool::Deco),
            Self::ToolSprayBrush => Some(Tool::SprayBrush),
            Self::ToolBone => Some(Tool::Bone),
            Self::ToolBind => Some(Tool::Bind),
            Self::ToolAssetWarp => Some(Tool::AssetWarp),
            Self::ToolTranslate3D => Some(Tool::Translate3D),
            Self::ToolRotate3D => Some(Tool::Rotate3D),
            Self::ToolHand => Some(Tool::Hand),
            Self::ToolZoom => Some(Tool::Zoom),
            _ => None,
        }
    }

    pub const fn for_frame_command(command: FrameCommand) -> Self {
        match command {
            FrameCommand::Cut => Self::EditTimelineCutFrames,
            FrameCommand::Copy => Self::EditTimelineCopyFrames,
            FrameCommand::Paste => Self::EditTimelinePasteFrames,
            FrameCommand::Clear => Self::EditTimelineClearFrames,
            FrameCommand::Remove => Self::EditTimelineRemoveFrames,
            FrameCommand::SelectAll => Self::EditTimelineSelectAllFrames,
        }
    }
}

/// Effective shortcuts for `cmd`: active set's override if present (even empty = unbound),
/// otherwise [`CommandId::default_shortcuts`].
pub fn effective_shortcuts(prefs: &ShortcutPrefs, cmd: CommandId) -> Vec<Shortcut> {
    if let Some(raw_list) = prefs.overrides.get(cmd.as_str()) {
        raw_list.iter().filter_map(|s| Shortcut::parse(s)).collect()
    } else {
        cmd.default_shortcuts().to_vec()
    }
}

/// Whether `prefs` stores an explicit override differing from `cmd`'s default bindings.
pub fn has_override(prefs: &ShortcutPrefs, cmd: CommandId) -> bool {
    prefs.overrides.contains_key(cmd.as_str())
        && effective_shortcuts(prefs, cmd) != cmd.default_shortcuts()
}

/// Primary NF2 shortcut label for menu items, tooltips and status chips (`""` when unbound).
pub fn primary_shortcut_label(prefs: &ShortcutPrefs, cmd: CommandId) -> String {
    effective_shortcuts(prefs, cmd)
        .first()
        .map(Shortcut::format)
        .unwrap_or_default()
}

fn queued_commands_id() -> egui::Id {
    egui::Id::new("nf2-queued-editor-commands")
}

/// Queue a command selected from the Help search palette. The existing shortcut router consumes
/// it on the next update, so palette, menu and keyboard execution share all availability checks,
/// history boundaries and diagnostics.
pub(crate) fn queue_command(ctx: &egui::Context, command: CommandId) {
    ctx.data_mut(|data| {
        let mut commands = data
            .remove_temp::<Vec<CommandId>>(queued_commands_id())
            .unwrap_or_default();
        commands.push(command);
        data.insert_temp(queued_commands_id(), commands);
    });
}

fn take_queued_command(ctx: &egui::Context, command: CommandId) -> bool {
    ctx.data_mut(|data| {
        let mut commands = data
            .remove_temp::<Vec<CommandId>>(queued_commands_id())
            .unwrap_or_default();
        let matched = commands
            .iter()
            .position(|queued| *queued == command)
            .map(|index| commands.remove(index))
            .is_some();
        if !commands.is_empty() {
            data.insert_temp(queued_commands_id(), commands);
        }
        matched
    })
}

/// Drop command-palette requests left unmatched by the current editor state. Palette commands are
/// one-shot actions: an unavailable command must not run later after the selection changes.
pub(crate) fn clear_queued_commands(ctx: &egui::Context) {
    ctx.data_mut(|data| {
        data.remove_temp::<Vec<CommandId>>(queued_commands_id());
    });
}

/// Shortcut label for timeline transport `Previous frame` / `Next frame` buttons: uses the arrow
/// chord (`"←"` / `"→"`) when un-overridden, or the user's primary override when customized.
pub fn transport_step_label(prefs: &ShortcutPrefs, cmd: CommandId) -> String {
    if has_override(prefs, cmd) {
        primary_shortcut_label(prefs, cmd)
    } else {
        cmd.default_shortcuts()
            .get(1)
            .or_else(|| cmd.default_shortcuts().first())
            .map(Shortcut::format)
            .unwrap_or_default()
    }
}

/// Maps every command that shares an effective dispatch chord with at least one other command to
/// the first conflicting command in [`CommandId::ALL`] order.
pub fn conflicts(prefs: &ShortcutPrefs) -> BTreeMap<CommandId, CommandId> {
    let mut owners: BTreeMap<(bool, bool, bool, bool, Key), Vec<CommandId>> = BTreeMap::new();
    for &cmd in CommandId::ALL {
        for chord in effective_shortcuts(prefs, cmd) {
            let list = owners.entry(chord.dispatch_conflict_key()).or_default();
            if !list.contains(&cmd) {
                list.push(cmd);
            }
        }
    }
    let mut out = BTreeMap::new();
    for &cmd in CommandId::ALL {
        for chord in effective_shortcuts(prefs, cmd) {
            if let Some(list) = owners.get(&chord.dispatch_conflict_key())
                && let Some(&other) = list.iter().find(|&&other| other != cmd)
            {
                out.entry(cmd).or_insert(other);
                break;
            }
        }
    }
    out
}

/// First command other than `cmd` in [`CommandId::ALL`] order whose effective shortcuts in `prefs`
/// conflict at dispatch with `chord`.
pub fn first_conflict_for_chord(
    prefs: &ShortcutPrefs,
    cmd: CommandId,
    chord: Shortcut,
) -> Option<CommandId> {
    let target = chord.dispatch_conflict_key();
    CommandId::ALL.iter().copied().find(|&other| {
        other != cmd
            && effective_shortcuts(prefs, other)
                .into_iter()
                .any(|existing| existing.dispatch_conflict_key() == target)
    })
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Pure HTML reference sheet generator for `Preferences ▸ Shortcuts ▸ Export as HTML…`.
pub fn export_shortcuts_html(prefs: &ShortcutPrefs) -> String {
    let set_name = escape_html(prefs.active_set_label());
    let mut html = String::with_capacity(8192);
    html.push_str("<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n");
    html.push_str("<title>NeoFlash Keyboard Shortcuts — ");
    html.push_str(&set_name);
    html.push_str("</title>\n<style>\n");
    html.push_str(
        "body{font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',sans-serif;margin:32px;color:#18181b;background:#fafafa}\n\
         h1{font-size:20px;margin:0 0 24px}\n\
         h2{font-size:14px;text-transform:uppercase;letter-spacing:.04em;color:#52525b;margin:24px 0 8px}\n\
         table{width:100%;max-width:720px;border-collapse:collapse;background:#fff;border:1px solid #e4e4e7}\n\
         th,td{text-align:left;padding:8px 12px;border-bottom:1px solid #f4f4f5;font-size:13px}\n\
         th{background:#f4f4f5;font-weight:600}\n\
         td.sc{width:180px;font-family:ui-monospace,SFMono-Regular,Menlo,monospace;text-align:right}\n",
    );
    html.push_str("</style>\n</head>\n<body>\n<h1>NeoFlash Keyboard Shortcuts — ");
    html.push_str(&set_name);
    html.push_str("</h1>\n");

    for category in CommandCategory::ALL {
        html.push_str("<h2>");
        html.push_str(escape_html(category.label()).as_str());
        html.push_str("</h2>\n<table>\n<thead><tr><th>Command</th><th class=\"sc\">Shortcut</th></tr></thead>\n<tbody>\n");
        for &cmd in CommandId::ALL {
            if cmd.category() != category {
                continue;
            }
            if matches!(cmd, CommandId::HelpSendBetaFeedback)
                && !crate::panels::beta_feedback::beta_feedback_available()
            {
                continue;
            }
            let shortcuts = effective_shortcuts(prefs, cmd)
                .iter()
                .map(Shortcut::format)
                .collect::<Vec<_>>()
                .join(" / ");
            html.push_str("<tr><td>");
            html.push_str(&escape_html(cmd.title()));
            html.push_str("</td><td class=\"sc\">");
            html.push_str(&escape_html(&shortcuts));
            html.push_str("</td></tr>\n");
        }
        html.push_str("</tbody>\n</table>\n");
    }

    html.push_str("</body>\n</html>\n");
    html
}

impl Editor {
    /// Effective primary shortcut label for `cmd` (e.g. `"⌘S"`, `""` if unbound).
    pub(crate) fn sc(&self, cmd: CommandId) -> String {
        primary_shortcut_label(&self.workspace.shortcuts, cmd)
    }

    /// Shortcut string for button/tool hover tooltips, honouring `General ▸ Show tooltips with shortcuts`.
    pub(crate) fn tooltip_sc(&self, cmd: CommandId) -> Option<String> {
        if !self.workspace.general.tooltip_shortcuts {
            return None;
        }
        let s = self.sc(cmd);
        (!s.is_empty()).then_some(s)
    }

    /// Consume a matching pressed key event for `cmd` according to the active shortcut set and
    /// widget-focus / popup safety rules.
    pub(crate) fn take_command_shortcut(&self, ctx: &egui::Context, cmd: CommandId) -> bool {
        self.take_control_shortcut(ctx, cmd, false)
    }

    /// A focused non-text control owns its editing shortcuts. Holding its Undo/Redo binding
    /// must not undo further edits or pass the repeated press on to another handler.
    pub(crate) fn take_control_shortcut(
        &self,
        ctx: &egui::Context,
        cmd: CommandId,
        owns_keyboard: bool,
    ) -> bool {
        let queued = take_queued_command(ctx, cmd);
        if queued && !owns_keyboard {
            return true;
        }
        let blocked = !owns_keyboard && self.blocks_unmodified_shortcuts(ctx);
        if blocked && !cmd.allow_when_typing() {
            return false;
        }
        let chords = effective_shortcuts(&self.workspace.shortcuts, cmd);
        if chords.is_empty() {
            return queued;
        }
        ctx.input_mut(|i| {
            let mut found = queued;
            i.events.retain(|event| {
                let Event::Key {
                    key,
                    physical_key,
                    pressed: true,
                    repeat,
                    modifiers,
                } = event
                else {
                    return true;
                };
                if (found && !owns_keyboard)
                    || !chords.iter().any(|chord| {
                        (!blocked || chord.is_safe_while_typing())
                            && chord.matches_key_event(*modifiers, *key, *physical_key)
                    })
                {
                    return true;
                }
                found |= !owns_keyboard || !repeat;
                false
            });
            found
        })
    }

    /// Check without consuming whether `event` is a key press matching `cmd`.
    pub(crate) fn command_matches_event(&self, cmd: CommandId, event: &Event) -> bool {
        let Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } = event
        else {
            return false;
        };
        effective_shortcuts(&self.workspace.shortcuts, cmd)
            .iter()
            .any(|chord| chord.matches_key_event(*modifiers, *key, *physical_key))
    }

    /// Authoritative menu presentation state for `cmd` (label, effective shortcut, enabled and
    /// checked flags), shared between the NF2 command registry and native OS menu bar adapters.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn command_menu_state(
        &self,
        ctx: Option<&egui::Context>,
        cmd: CommandId,
    ) -> CommandMenuState {
        use crate::authoring_modify::Arrange;
        use crate::authoring_tools::FreeTransformMode;
        use crate::stage::StageAbComparisonMode;
        use neoflash_core::TweenKind;

        let shortcut = effective_shortcuts(&self.workspace.shortcuts, cmd)
            .into_iter()
            .next();
        let shortcut_label = shortcut.map(|sc| sc.format()).unwrap_or_default();
        let label = match cmd {
            CommandId::EditUndo => self.undo_menu_label(),
            CommandId::EditRedo => self.redo_menu_label(),
            CommandId::ControlPlay => {
                if self.playing {
                    "Stop".to_owned()
                } else {
                    "Play".to_owned()
                }
            }
            other => other
                .menu_path()
                .rsplit(" ▸ ")
                .next()
                .unwrap_or(other.title())
                .to_owned(),
        };

        let has_doc = self.has_document();
        let standalone_as = self.is_standalone_script_session();
        let modal_open =
            ctx.map_or_else(|| self.has_modal_dialog(), |c| self.has_modal_dialog_in(c));
        let label_selection = ctx.is_some_and(|c| self.has_prioritized_label_selection(c));
        let text_target = || {
            (!standalone_as && self.stage_text_edit.is_active(self))
                || ctx.is_some_and(|c| {
                    c.wants_keyboard_input() && c.memory(|memory| memory.focused().is_some())
                })
                || self
                    .clipboard
                    .menu_target
                    .as_ref()
                    .is_some_and(|target| target.is_text())
        };

        let enabled = match cmd {
            CommandId::FileNew
            | CommandId::FileNewXcodeSwiftScene
            | CommandId::FileOpen
            | CommandId::FileImportLegacyFlash
            | CommandId::EditPreferences
            | CommandId::EditKeyboardShortcuts
            | CommandId::HelpSearchFunctions
            | CommandId::HelpManual
            | CommandId::HelpScriptingReference
            | CommandId::HelpOpenExample
            | CommandId::HelpCheckForUpdates
            | CommandId::HelpAbout => true,
            CommandId::HelpSendBetaFeedback => {
                crate::panels::beta_feedback::beta_feedback_available()
            }
            _ if standalone_as => match cmd {
                CommandId::FileClose
                | CommandId::FileSave
                | CommandId::FileSaveAs
                | CommandId::EditFindAndReplace => true,
                CommandId::FileRevert => self.can_revert(),
                CommandId::EditUndo => self.history.can_undo(),
                CommandId::EditRedo => self.history.can_redo(),
                CommandId::EditCopy => text_target() || label_selection,
                CommandId::EditCut | CommandId::EditPaste | CommandId::EditSelectAll => {
                    text_target()
                }
                CommandId::EditSendToAi => self.has_ready_ai_connection(),
                _ => false,
            },
            CommandId::WindowTimeline
            | CommandId::WindowTools
            | CommandId::WindowProperties
            | CommandId::WindowLibrary
            | CommandId::WindowActions
            | CommandId::WindowAlign
            | CommandId::WindowColor
            | CommandId::WindowSwatches
            | CommandId::WindowFilters
            | CommandId::WindowTransform
            | CommandId::WindowInfo
            | CommandId::WindowEase
            | CommandId::WindowHistory
            | CommandId::WindowScene
            | CommandId::WindowCompilerErrors
            | CommandId::WindowOutput
            | CommandId::WindowCodeSnippets
            | CommandId::WindowMovieExplorer
            | CommandId::WindowAccessibility
            | CommandId::WindowMotionEditor
            | CommandId::WindowDebugger
            | CommandId::WindowProject
            | CommandId::WindowBrushes
            | CommandId::WindowHidePanels
            | CommandId::WindowInspectorPriority
            | CommandId::WindowLibraryPriority => true,
            CommandId::EditCopy if !has_doc => text_target() || label_selection,
            _ if !has_doc => false,
            CommandId::FileClose
            | CommandId::FileSave
            | CommandId::FileSaveAs
            | CommandId::FileImportGraphics
            | CommandId::FileExportVideo
            | CommandId::FileExportAudio
            | CommandId::FileExportLottie
            | CommandId::FileExportAfterEffects
            | CommandId::FileExportXcodeSwift
            | CommandId::FileExportTextureAtlas
            | CommandId::FileExportSwf
            | CommandId::FileExportSwfFp8
            | CommandId::FileExportSwfFp9
            | CommandId::FileExportSwfFp10
            | CommandId::FileExportSwfFp10Scriptless
            | CommandId::FilePublishSettings
            | CommandId::FilePublish
            | CommandId::EditSelectAll
            | CommandId::EditFindAndReplace
            | CommandId::ViewZoomIn
            | CommandId::ViewZoomOut
            | CommandId::ViewZoom100
            | CommandId::ViewFitInWindow
            | CommandId::ViewRulers
            | CommandId::ViewGridShow
            | CommandId::ViewGridSnap
            | CommandId::ViewGridEdit
            | CommandId::ViewGuidesShow
            | CommandId::ViewGuidesLock
            | CommandId::ViewGuidesSnap
            | CommandId::ViewShowShapeHints
            | CommandId::CaptureStageA
            | CommandId::CaptureStageB
            | CommandId::ToggleStageAbSplit
            | CommandId::InsertNewSymbol
            | CommandId::InsertLayer
            | CommandId::InsertLayerFolder
            | CommandId::InsertScene
            | CommandId::AddTimelineMarker
            | CommandId::ModifyDocument
            | CommandId::ModifyTimelineLayerProperties
            | CommandId::ToggleMotionSketch
            | CommandId::ControlPlay
            | CommandId::ControlRewind
            | CommandId::ControlGoToEnd
            | CommandId::ControlStepForward
            | CommandId::ControlStepBack
            | CommandId::ControlTestMovie
            | CommandId::ControlTestScene
            | CommandId::ControlLoopPlayback
            | CommandId::ControlPlayAllScenes
            | CommandId::ControlEnableSimpleButtons
            | CommandId::ControlMuteSounds
            | CommandId::SetWorkAreaIn
            | CommandId::SetWorkAreaOut
            | CommandId::ToolSelect
            | CommandId::ToolSubselect
            | CommandId::ToolTransform
            | CommandId::ToolGradient
            | CommandId::ToolLasso
            | CommandId::ToolPen
            | CommandId::ToolLine
            | CommandId::ToolText
            | CommandId::ToolRectangle
            | CommandId::ToolOval
            | CommandId::ToolPolyStar
            | CommandId::ToolPencil
            | CommandId::ToolBrush
            | CommandId::ToolBucket
            | CommandId::ToolInk
            | CommandId::ToolEyedropper
            | CommandId::ToolEraser
            | CommandId::ToolRazor
            | CommandId::ToolDeco
            | CommandId::ToolSprayBrush
            | CommandId::ToolBone
            | CommandId::ToolBind
            | CommandId::ToolAssetWarp
            | CommandId::ToolTranslate3D
            | CommandId::ToolRotate3D
            | CommandId::ToolHand
            | CommandId::ToolZoom
            | CommandId::ToolObjectDrawing => true,
            CommandId::FileRevert => self.can_revert(),
            CommandId::EditUndo => self.history.can_undo() || self.vector.draft.is_some(),
            CommandId::EditRedo => self.history.can_redo(),
            CommandId::EditCut => {
                (!modal_open && !standalone_as && !self.selection.is_empty()) || text_target()
            }
            CommandId::EditCopy => {
                (!modal_open && !standalone_as && !self.selection.is_empty())
                    || text_target()
                    || label_selection
            }
            CommandId::EditPaste => (!standalone_as && has_doc) || text_target(),
            CommandId::EditPasteInPlace => !standalone_as && has_doc && !text_target(),
            CommandId::EditClear | CommandId::EditDuplicate | CommandId::EditDeselect => {
                !self.selection.is_empty()
            }
            CommandId::EditTimelineCutFrames => self.frame_command_enabled(FrameCommand::Cut),
            CommandId::EditTimelineCopyFrames => self.frame_command_enabled(FrameCommand::Copy),
            CommandId::EditTimelinePasteFrames => self.frame_command_enabled(FrameCommand::Paste),
            CommandId::EditTimelineClearFrames => self.frame_command_enabled(FrameCommand::Clear),
            CommandId::EditTimelineRemoveFrames => self.frame_command_enabled(FrameCommand::Remove),
            CommandId::EditTimelineSelectAllFrames => {
                self.frame_command_enabled(FrameCommand::SelectAll)
            }
            CommandId::EditTimelineReverseFrames => self.can_reverse_frames(),
            CommandId::EditTimelineSyncSymbols => self.can_sync_symbols(),
            CommandId::EditTimelineCopyMotion => self.can_copy_motion(),
            CommandId::EditTimelinePasteMotion => self.can_paste_motion(),
            CommandId::EditSymbols => {
                self.selected_instance_symbol().is_some() || !self.editing_scene()
            }
            CommandId::InsertMotionGuide => self.can_add_motion_guide_to(self.layer),
            CommandId::InsertFrame | CommandId::InsertKeyframe | CommandId::InsertBlankKeyframe => {
                self.layer_editable()
            }
            CommandId::InsertClassicTween => {
                self.can_create_tween() && self.current_tween() != Some(TweenKind::Classic)
            }
            CommandId::InsertShapeTween => {
                self.can_create_tween() && self.current_tween() != Some(TweenKind::Shape)
            }
            CommandId::InsertMotionTween => {
                self.can_create_tween() && self.current_tween() != Some(TweenKind::Motion)
            }
            CommandId::ModifyConvertToSymbol => self.can_convert_selection(),
            CommandId::ModifyBreakApart => self.can_break_apart_selection(),
            CommandId::ModifyTraceBitmap => self.can_trace_bitmap(),
            CommandId::ModifyDistributeToLayers => self.can_distribute_to_layers(),
            CommandId::ModifyTimelineClearKeyframe
            | CommandId::ModifyTimelineConvertToKeyframes
            | CommandId::ModifyTimelineConvertToBlankKeyframes
            | CommandId::ApplyMotionWiggler => self.layer_editable(),
            CommandId::ModifyTimelineSplitClip => self.layer_editable() && self.frame > 0,
            CommandId::ModifyTimelineLinkTracks => self.can_link_av_layers(),
            CommandId::ModifyTimelineUnlinkTracks => self.can_unlink_av_layers(),
            CommandId::ExpandShapeAppearance => !self.editable_targets().is_empty(),
            CommandId::ModifyFreeTransform
            | CommandId::ModifyScale
            | CommandId::ModifyRotateAndSkew
            | CommandId::ModifyScaleAndRotate
            | CommandId::ModifyRotate90Cw
            | CommandId::ModifyRotate90Ccw
            | CommandId::ModifyFlipVertical
            | CommandId::ModifyFlipHorizontal
            | CommandId::ModifyRemoveTransform => !self.selection.is_empty(),
            CommandId::ModifyDistort | CommandId::ModifyEnvelope => {
                self.can_distort_or_envelope_selection()
            }
            CommandId::ModifyDeleteEnvelope => self.can_delete_envelope_selection(),
            CommandId::ModifyArrangeFront => self.can_arrange_selection(Some(Arrange::Front)),
            CommandId::ModifyArrangeForward => self.can_arrange_selection(Some(Arrange::Forward)),
            CommandId::ModifyArrangeBackward => self.can_arrange_selection(Some(Arrange::Backward)),
            CommandId::ModifyArrangeBack => self.can_arrange_selection(Some(Arrange::Back)),
            CommandId::ModifyGroup => self.can_group_selection(),
            CommandId::ModifyUngroup => self.can_ungroup_selection(),
            CommandId::ModifyAddShapeHint => self.can_add_shape_hint(),
            CommandId::ModifyRemoveAllShapeHints => self.can_remove_shape_hints(),
            CommandId::EditSendToAi => self.has_ready_ai_connection(),
            CommandId::ClearWorkArea => self.active_timeline_work_area().is_some(),
            CommandId::NextTimelineMarker | CommandId::PreviousTimelineMarker => {
                !self.active_timeline_markers().is_empty()
            }
        };

        let checked = if let Some(panel) = cmd.panel() {
            !self.panels_hidden && self.workspace.is_panel_active(panel)
        } else if let Some(tool) = cmd.tool() {
            has_doc && self.tool == tool
        } else {
            match cmd {
                CommandId::ViewZoom100 => has_doc && (self.zoom - 1.0).abs() < 0.005,
                CommandId::ViewRulers => has_doc && self.stage_view.prefs.rulers,
                CommandId::ViewGridShow => has_doc && self.stage_view.prefs.grid_show,
                CommandId::ViewGridSnap => has_doc && self.stage_view.prefs.grid_snap,
                CommandId::ViewGuidesShow => has_doc && self.stage_view.prefs.guides_show,
                CommandId::ViewGuidesLock => has_doc && self.stage_view.prefs.guides_lock,
                CommandId::ViewGuidesSnap => has_doc && self.stage_view.prefs.guides_snap,
                CommandId::ViewShowShapeHints => has_doc && self.timeline_shape_hints.show,
                CommandId::ToggleStageAbSplit => {
                    has_doc && self.stage_ab_mode() == StageAbComparisonMode::SplitVertical
                }
                CommandId::ModifyFreeTransform => {
                    has_doc
                        && self.tool == Tool::Transform
                        && self.active_free_transform_mode() == FreeTransformMode::FreeTransform
                }
                CommandId::ModifyDistort => {
                    has_doc
                        && self.tool == Tool::Transform
                        && self.active_free_transform_mode() == FreeTransformMode::Distort
                }
                CommandId::ModifyEnvelope => {
                    has_doc
                        && self.tool == Tool::Transform
                        && self.active_free_transform_mode() == FreeTransformMode::Envelope
                }
                CommandId::ModifyScale => {
                    has_doc
                        && self.tool == Tool::Transform
                        && self.active_free_transform_mode() == FreeTransformMode::Scale
                }
                CommandId::ModifyRotateAndSkew => {
                    has_doc
                        && self.tool == Tool::Transform
                        && self.active_free_transform_mode() == FreeTransformMode::RotateAndSkew
                }
                CommandId::ToggleMotionSketch => has_doc && self.is_motion_sketch_armed(),
                CommandId::ControlLoopPlayback => has_doc && self.workspace.timeline.loop_playback,
                CommandId::ControlPlayAllScenes => has_doc && self.timeline_edit.play_all_scenes,
                CommandId::ControlEnableSimpleButtons => has_doc && self.enable_simple_buttons,
                CommandId::ControlMuteSounds => has_doc && self.timeline_audio.muted,
                CommandId::WindowHidePanels => self.panels_hidden,
                CommandId::WindowInspectorPriority => {
                    self.workspace.dock.has_priority(PanelId::Properties)
                }
                CommandId::WindowLibraryPriority => {
                    self.workspace.dock.has_priority(PanelId::Library)
                }
                CommandId::ToolObjectDrawing => has_doc && self.workspace.drawing.object_drawing,
                _ => false,
            }
        };

        CommandMenuState {
            id: cmd,
            label,
            shortcut,
            shortcut_label,
            enabled,
            checked,
        }
    }

    /// Execute `cmd` from a menu click, sharing the exact availability rules and side effects of
    /// the NF2 menu bar without requiring keyboard focus to leave an active widget first.
    pub fn execute_menu_command(&mut self, ctx: &egui::Context, cmd: CommandId) -> bool {
        use crate::app::Pending;
        use crate::authoring_modify::Arrange;
        use crate::authoring_tools::FreeTransformMode;
        use crate::clipboard::ClipboardCommand;
        use neoflash_core::TweenKind;

        let state = self.command_menu_state(Some(ctx), cmd);
        if !state.enabled {
            return false;
        }
        match cmd {
            CommandId::FileNew => self.request(Pending::New, ctx),
            CommandId::FileNewXcodeSwiftScene => {
                let _ = self.new_xcode_swift_scene_session(ctx);
            }
            CommandId::FileOpen => self.request(Pending::Open, ctx),
            CommandId::FileClose => self.request(Pending::CloseDocument, ctx),
            CommandId::FileSave => {
                let _ = self.save_with_ctx(false, Some(ctx));
            }
            CommandId::FileSaveAs => {
                let _ = self.save_with_ctx(true, Some(ctx));
            }
            CommandId::FileRevert => self.request_revert(),
            CommandId::FileImportGraphics => self.import_graphics_dialog(),
            CommandId::FileImportLegacyFlash => self.request(Pending::Import, ctx),
            CommandId::FileExportVideo => self.open_export_video(None),
            CommandId::FileExportAudio => self.open_export_audio(ctx, None),
            CommandId::FileExportLottie => self.export_lottie_dialog(None),
            CommandId::FileExportAfterEffects => {
                let _ = self.export_aep_dialog(None, None);
            }
            CommandId::FileExportXcodeSwift => {
                let _ = self.export_xcode_dialog(None);
            }
            CommandId::FileExportTextureAtlas => {
                let _ = self.export_texture_atlas_dialog(None);
            }
            CommandId::FileExportSwf => {
                let _ = self.export_swf_dialog(None);
            }
            CommandId::FileExportSwfFp8 => {
                let _ = self.export_swf_profile_dialog(
                    neoflash_export::SwfPublishProfile::FlashPlayer8Avm1,
                    false,
                    None,
                );
            }
            CommandId::FileExportSwfFp9 => {
                let _ = self.export_swf_profile_dialog(
                    neoflash_export::SwfPublishProfile::FlashPlayer9Avm2,
                    false,
                    None,
                );
            }
            CommandId::FileExportSwfFp10 => {
                let _ = self.export_swf_profile_dialog(
                    neoflash_export::SwfPublishProfile::FlashPlayer10Avm2,
                    false,
                    None,
                );
            }
            CommandId::FileExportSwfFp10Scriptless => {
                let _ = self.export_swf_profile_dialog(
                    neoflash_export::SwfPublishProfile::FlashPlayer10Avm2,
                    true,
                    None,
                );
            }
            CommandId::FilePublishSettings => self.open_publish_settings(),
            CommandId::FilePublish => self.export(false),
            CommandId::EditUndo => self.undo(),
            CommandId::EditRedo => self.redo(),
            CommandId::EditCut => self.request_clipboard(ctx, ClipboardCommand::Cut),
            CommandId::EditCopy => self.request_clipboard(ctx, ClipboardCommand::Copy),
            CommandId::EditPaste => self.request_clipboard(ctx, ClipboardCommand::Paste),
            CommandId::EditPasteInPlace => {
                self.request_clipboard(ctx, ClipboardCommand::PasteInPlace);
            }
            CommandId::EditClear => self.delete_selected(),
            CommandId::EditDuplicate => self.duplicate(),
            CommandId::EditSelectAll => {
                if self.clipboard_target(ctx).is_text() {
                    ctx.input_mut(|input| {
                        input.events.push(Event::Key {
                            key: Key::A,
                            physical_key: Some(Key::A),
                            pressed: true,
                            repeat: false,
                            modifiers: Modifiers::COMMAND,
                        });
                    });
                    ctx.request_repaint();
                } else {
                    crate::clipboard::clear_egui_label_selection(ctx);
                    self.select_all();
                }
            }
            CommandId::EditDeselect => {
                self.finish_edits();
                self.clear_selection();
            }
            CommandId::EditFindAndReplace => self.open_find_replace(),
            CommandId::EditSendToAi => {
                let _ = self.open_send_to_ai();
            }
            CommandId::EditTimelineCutFrames => self.run_frame_command(ctx, FrameCommand::Cut),
            CommandId::EditTimelineCopyFrames => self.run_frame_command(ctx, FrameCommand::Copy),
            CommandId::EditTimelinePasteFrames => self.run_frame_command(ctx, FrameCommand::Paste),
            CommandId::EditTimelineClearFrames => self.run_frame_command(ctx, FrameCommand::Clear),
            CommandId::EditTimelineRemoveFrames => {
                self.run_frame_command(ctx, FrameCommand::Remove);
            }
            CommandId::EditTimelineSelectAllFrames => {
                self.run_frame_command(ctx, FrameCommand::SelectAll);
            }
            CommandId::EditTimelineReverseFrames => self.reverse_frames(),
            CommandId::EditTimelineSyncSymbols => self.sync_symbols(),
            CommandId::EditTimelineCopyMotion => self.copy_motion(),
            CommandId::EditTimelinePasteMotion => self.paste_motion(),
            CommandId::EditSymbols => self.toggle_edit_symbols(),
            CommandId::EditPreferences => {
                self.open_preferences(crate::panels::preferences::PAGE_GENERAL);
            }
            CommandId::EditKeyboardShortcuts => {
                self.open_preferences(crate::panels::preferences::PAGE_SHORTCUTS);
            }
            CommandId::ViewZoomIn => self.zoom_in(),
            CommandId::ViewZoomOut => self.zoom_out(),
            CommandId::ViewZoom100 => self.zoom_actual(),
            CommandId::ViewFitInWindow => self.fit_stage(),
            CommandId::ViewRulers => self.toggle_rulers(),
            CommandId::ViewGridShow => self.toggle_grid(),
            CommandId::ViewGridSnap => self.toggle_grid_snap(),
            CommandId::ViewGridEdit => self.open_view_settings(),
            CommandId::ViewGuidesShow => self.toggle_guides(),
            CommandId::ViewGuidesLock => self.toggle_guide_lock(),
            CommandId::ViewGuidesSnap => self.toggle_guide_snap(),
            CommandId::ViewShowShapeHints => self.toggle_shape_hints(),
            CommandId::CaptureStageA => {
                let label = format!("A (F{})", self.frame + 1);
                let _ = self.capture_stage_snapshot_a(label);
            }
            CommandId::CaptureStageB => {
                let label = format!("B (F{})", self.frame + 1);
                let _ = self.capture_stage_snapshot_b(label);
            }
            CommandId::ToggleStageAbSplit => {
                let _ = self.toggle_stage_ab_split();
            }
            CommandId::InsertNewSymbol => self.begin_new_symbol(),
            CommandId::InsertLayer => self.insert_timeline_layer(),
            CommandId::InsertLayerFolder => self.insert_layer_folder(self.layer),
            CommandId::InsertMotionGuide => self.add_motion_guide(),
            CommandId::InsertFrame => {
                self.finish_edits();
                self.insert_frame();
            }
            CommandId::InsertKeyframe => {
                self.finish_edits();
                self.make_key(false);
            }
            CommandId::InsertBlankKeyframe => {
                self.finish_edits();
                self.make_key(true);
            }
            CommandId::InsertClassicTween => self.create_tween(TweenKind::Classic),
            CommandId::InsertShapeTween => self.create_tween(TweenKind::Shape),
            CommandId::InsertMotionTween => self.create_tween(TweenKind::Motion),
            CommandId::InsertScene => self.new_scene(),
            CommandId::AddTimelineMarker => {
                let _ = self.add_timeline_marker_at_playhead();
            }
            CommandId::ModifyDocument => self.open_document_settings(),
            CommandId::ModifyConvertToSymbol => self.convert_to_symbol(),
            CommandId::ModifyBreakApart => self.break_apart_selection(),
            CommandId::ModifyTraceBitmap => self.open_trace_bitmap(ctx),
            CommandId::ModifyDistributeToLayers => {
                let _ = self.distribute_to_layers();
            }
            CommandId::ModifyTimelineLayerProperties => self.open_layer_properties(ctx, self.layer),
            CommandId::ModifyTimelineClearKeyframe => self.clear_keyframe(),
            CommandId::ModifyTimelineConvertToKeyframes => self.convert_to_keyframes(false),
            CommandId::ModifyTimelineConvertToBlankKeyframes => self.convert_to_keyframes(true),
            CommandId::ModifyTimelineSplitClip => {
                let _ = self.split_clip_at_playhead();
            }
            CommandId::ModifyTimelineLinkTracks => {
                let _ = self.link_selected_or_adjacent_av_layers();
            }
            CommandId::ModifyTimelineUnlinkTracks => {
                let _ = self.unlink_active_layers();
            }
            CommandId::ApplyMotionWiggler => {
                let cfg = self.timeline_motion.wiggler.clone();
                let _ = self.apply_motion_wiggler(cfg, None);
            }
            CommandId::ToggleMotionSketch => {
                self.set_motion_sketch_armed(!self.is_motion_sketch_armed());
            }
            CommandId::ExpandShapeAppearance => {
                let _ = self.expand_selected_shape_appearance();
            }
            CommandId::ModifyFreeTransform => {
                self.set_free_transform_mode(FreeTransformMode::FreeTransform);
            }
            CommandId::ModifyDistort => self.set_free_transform_mode(FreeTransformMode::Distort),
            CommandId::ModifyEnvelope => self.set_free_transform_mode(FreeTransformMode::Envelope),
            CommandId::ModifyScale => self.set_free_transform_mode(FreeTransformMode::Scale),
            CommandId::ModifyRotateAndSkew => {
                self.set_free_transform_mode(FreeTransformMode::RotateAndSkew);
            }
            CommandId::ModifyScaleAndRotate => self.open_scale_and_rotate_dialog(),
            CommandId::ModifyRotate90Cw => self.rotate_90_cw_selection(ctx),
            CommandId::ModifyRotate90Ccw => self.rotate_90_ccw_selection(ctx),
            CommandId::ModifyFlipVertical => self.flip_vertical_selection(ctx),
            CommandId::ModifyFlipHorizontal => self.flip_horizontal_selection(ctx),
            CommandId::ModifyRemoveTransform => self.reset_selection_transform(ctx),
            CommandId::ModifyDeleteEnvelope => {
                let _ = self.delete_envelope_selection();
            }
            CommandId::ModifyArrangeFront => self.arrange_selection(Arrange::Front),
            CommandId::ModifyArrangeForward => self.arrange_selection(Arrange::Forward),
            CommandId::ModifyArrangeBackward => self.arrange_selection(Arrange::Backward),
            CommandId::ModifyArrangeBack => self.arrange_selection(Arrange::Back),
            CommandId::ModifyGroup => self.group_selection(),
            CommandId::ModifyUngroup => self.ungroup_selection(),
            CommandId::ModifyAddShapeHint => {
                let _ = self.add_shape_hint();
            }
            CommandId::ModifyRemoveAllShapeHints => {
                let _ = self.remove_all_shape_hints();
            }
            CommandId::ControlPlay => self.set_playing(!self.playing),
            CommandId::ControlRewind => self.seek_frame(0),
            CommandId::ControlGoToEnd => {
                let last = self.symbol().timeline.frame_count.saturating_sub(1);
                self.seek_frame(last);
            }
            CommandId::ControlStepForward => {
                let last = self.symbol().timeline.frame_count.saturating_sub(1);
                self.seek_frame((self.frame + 1).min(last));
            }
            CommandId::ControlStepBack => self.seek_frame(self.frame.saturating_sub(1)),
            CommandId::ControlTestMovie => self.export(true),
            CommandId::ControlTestScene => self.test_scene(),
            CommandId::ControlLoopPlayback => {
                self.workspace.timeline.loop_playback = !self.workspace.timeline.loop_playback;
            }
            CommandId::ControlPlayAllScenes => {
                self.timeline_edit.play_all_scenes = !self.timeline_edit.play_all_scenes;
            }
            CommandId::ControlEnableSimpleButtons => {
                self.set_enable_simple_buttons(!self.enable_simple_buttons);
            }
            CommandId::ControlMuteSounds => self.toggle_mute_sounds(),
            CommandId::SetWorkAreaIn => {
                let _ = self.set_work_area_in_at_playhead();
            }
            CommandId::SetWorkAreaOut => {
                let _ = self.set_work_area_out_at_playhead();
            }
            CommandId::ClearWorkArea => {
                let _ = self.clear_timeline_work_area();
            }
            CommandId::NextTimelineMarker => {
                let _ = self.navigate_timeline_marker(true);
            }
            CommandId::PreviousTimelineMarker => {
                let _ = self.navigate_timeline_marker(false);
            }
            CommandId::WindowBrushes
            | CommandId::WindowTimeline
            | CommandId::WindowTools
            | CommandId::WindowProperties
            | CommandId::WindowLibrary
            | CommandId::WindowActions
            | CommandId::WindowAlign
            | CommandId::WindowColor
            | CommandId::WindowSwatches
            | CommandId::WindowFilters
            | CommandId::WindowTransform
            | CommandId::WindowInfo
            | CommandId::WindowEase
            | CommandId::WindowHistory
            | CommandId::WindowScene
            | CommandId::WindowCompilerErrors
            | CommandId::WindowOutput
            | CommandId::WindowCodeSnippets
            | CommandId::WindowMovieExplorer
            | CommandId::WindowAccessibility
            | CommandId::WindowMotionEditor
            | CommandId::WindowDebugger
            | CommandId::WindowProject => {
                let panel = cmd.panel().expect("window panel command");
                let visible = !self.panels_hidden && self.workspace.is_panel_active(panel);
                if panel == PanelId::Actions && !visible {
                    self.open_actions_for_current_context();
                } else {
                    self.set_panel_visible(panel, !visible);
                }
            }
            CommandId::WindowHidePanels => self.set_panels_hidden(!self.panels_hidden),
            CommandId::WindowInspectorPriority => self.give_dock_priority(PanelId::Properties),
            CommandId::WindowLibraryPriority => self.give_dock_priority(PanelId::Library),
            CommandId::ToolSelect
            | CommandId::ToolSubselect
            | CommandId::ToolTransform
            | CommandId::ToolGradient
            | CommandId::ToolLasso
            | CommandId::ToolPen
            | CommandId::ToolLine
            | CommandId::ToolText
            | CommandId::ToolRectangle
            | CommandId::ToolOval
            | CommandId::ToolPolyStar
            | CommandId::ToolPencil
            | CommandId::ToolBrush
            | CommandId::ToolBucket
            | CommandId::ToolInk
            | CommandId::ToolEyedropper
            | CommandId::ToolEraser
            | CommandId::ToolRazor
            | CommandId::ToolDeco
            | CommandId::ToolSprayBrush
            | CommandId::ToolBone
            | CommandId::ToolBind
            | CommandId::ToolAssetWarp
            | CommandId::ToolTranslate3D
            | CommandId::ToolRotate3D
            | CommandId::ToolHand
            | CommandId::ToolZoom => {
                let tool = cmd.tool().expect("tool command");
                self.finish_edits();
                if matches!(
                    tool,
                    Tool::Pen
                        | Tool::Line
                        | Tool::Rectangle
                        | Tool::Ellipse
                        | Tool::PolyStar
                        | Tool::Pencil
                        | Tool::Brush
                        | Tool::Eraser
                        | Tool::Razor
                        | Tool::Deco
                        | Tool::SprayBrush
                ) {
                    self.clear_selection();
                }
                self.set_tool(tool);
            }
            CommandId::ToolObjectDrawing => {
                self.workspace.drawing.object_drawing = !self.workspace.drawing.object_drawing;
            }
            CommandId::HelpSearchFunctions => {
                self.open_function_search(ctx);
            }
            CommandId::HelpManual => {
                self.open_help_manual(ctx);
            }
            CommandId::HelpScriptingReference => {
                self.open_scripting_reference(ctx);
            }
            CommandId::HelpOpenExample => {
                self.request(Pending::Demo, ctx);
            }
            CommandId::HelpCheckForUpdates => {
                let channel = self.workspace.updates.channel;
                self.open_preferences(crate::panels::preferences::PAGE_UPDATES);
                self.updater.start_check(channel, ctx);
            }
            CommandId::HelpSendBetaFeedback => {
                if crate::panels::beta_feedback::beta_feedback_available() {
                    self.open_beta_feedback();
                } else {
                    return false;
                }
            }
            CommandId::HelpAbout => {
                self.show_about = true;
            }
        }
        true
    }
}

/// Authoritative menu presentation state of a [`CommandId`] derived from live [`Editor`] state
/// and the active [`ShortcutPrefs`].
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandMenuState {
    pub id: CommandId,
    pub label: String,
    pub shortcut: Option<Shortcut>,
    pub shortcut_label: String,
    pub enabled: bool,
    pub checked: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_registry_has_unique_ids_and_no_default_conflicts() {
        let mut ids = std::collections::BTreeSet::new();
        for &cmd in CommandId::ALL {
            assert!(
                ids.insert(cmd.as_str()),
                "duplicate command id {}",
                cmd.as_str()
            );
            assert_eq!(CommandId::from_id(cmd.as_str()), Some(cmd));
            for chord in cmd.default_shortcuts() {
                let formatted = chord.format();
                let reparsed = Shortcut::parse(&formatted)
                    .unwrap_or_else(|| panic!("cannot reparse {formatted:?} for {cmd:?}"));
                assert_eq!(*chord, reparsed, "round-trip mismatch for {cmd:?}");
                assert_eq!(reparsed.format(), formatted, "format mismatch for {cmd:?}");
            }
        }
        let prefs = ShortcutPrefs::default();
        assert!(
            conflicts(&prefs).is_empty(),
            "built-in default shortcuts must not conflict: {:?}",
            conflicts(&prefs)
        );
    }

    #[test]
    fn queued_palette_commands_are_one_shot() {
        let ctx = egui::Context::default();
        queue_command(&ctx, CommandId::ModifyGroup);
        assert!(!take_queued_command(&ctx, CommandId::FileNew));
        assert!(take_queued_command(&ctx, CommandId::ModifyGroup));
        assert!(!take_queued_command(&ctx, CommandId::ModifyGroup));

        queue_command(&ctx, CommandId::ModifyGroup);
        clear_queued_commands(&ctx);
        assert!(!take_queued_command(&ctx, CommandId::ModifyGroup));
    }

    #[test]
    fn default_labels_match_nf2_menu_and_tool_strings() {
        let p = ShortcutPrefs::default();
        let cases = [
            (CommandId::FileNew, "⌘N"),
            (CommandId::FileOpen, "⌘O"),
            (CommandId::FileSave, "⌘S"),
            (CommandId::FileSaveAs, "⇧⌘S"),
            (CommandId::FilePublishSettings, "⇧F12"),
            (CommandId::FilePublish, "⇧⌥F12"),
            (CommandId::EditUndo, "⌘Z"),
            (CommandId::EditRedo, "⇧⌘Z"),
            (CommandId::EditPasteInPlace, "⇧⌘V"),
            (CommandId::EditClear, "⌫"),
            (CommandId::EditTimelineClearFrames, "⌥⌫"),
            (CommandId::EditTimelineRemoveFrames, "⇧F5"),
            (CommandId::EditPreferences, "⌘U"),
            (CommandId::EditKeyboardShortcuts, "⌥⇧⌘K"),
            (CommandId::ViewZoomIn, "⌘="),
            (CommandId::ViewZoomOut, "⌘−"),
            (CommandId::ViewRulers, "⌥⇧⌘R"),
            (CommandId::ViewGridShow, "⌘'"),
            (CommandId::ViewGridSnap, "⇧⌘'"),
            (CommandId::ViewGridEdit, "⌥⌘G"),
            (CommandId::ViewGuidesShow, "⌘;"),
            (CommandId::ViewGuidesLock, "⌥⌘;"),
            (CommandId::ViewGuidesSnap, "⇧⌘;"),
            (CommandId::InsertNewSymbol, "⌘F8"),
            (CommandId::InsertFrame, "F5"),
            (CommandId::InsertKeyframe, "F6"),
            (CommandId::InsertBlankKeyframe, "F7"),
            (CommandId::ModifyConvertToSymbol, "F8"),
            (CommandId::ModifyBreakApart, "⌘B"),
            (CommandId::ModifyTimelineClearKeyframe, "⇧F6"),
            (CommandId::ModifyTimelineConvertToKeyframes, ""),
            (CommandId::ModifyGroup, "⌘G"),
            (CommandId::ModifyUngroup, "⇧⌘G"),
            (CommandId::ControlPlay, "↵"),
            (CommandId::ControlRewind, "⌥⇧R"),
            (CommandId::ControlGoToEnd, "⌥⇧."),
            (CommandId::ControlStepForward, "."),
            (CommandId::ControlStepBack, ","),
            (CommandId::ControlTestMovie, "⌘↵"),
            (CommandId::ControlTestScene, "⌥⌘↵"),
            (CommandId::ControlMuteSounds, "⌥⌘M"),
            (CommandId::WindowTimeline, "⌥⌘T"),
            (CommandId::WindowActions, "F9"),
            (CommandId::WindowColor, "⇧⌘F9"),
            (CommandId::WindowSwatches, "⌘F9"),
            (CommandId::WindowCompilerErrors, "⌥F2"),
            (CommandId::ToolSelect, "V"),
            (CommandId::ToolPencil, "Y"),
            (CommandId::ToolZoom, "Z"),
        ];
        for (cmd, expected) in cases {
            assert_eq!(primary_shortcut_label(&p, cmd), expected, "{cmd:?}");
        }
        assert_eq!(transport_step_label(&p, CommandId::ControlStepBack), "←");
        assert_eq!(transport_step_label(&p, CommandId::ControlStepForward), "→");
    }

    #[test]
    fn conflict_detection_flags_both_commands_sharing_a_chord() {
        let mut prefs = ShortcutPrefs::default();
        prefs.set_shortcuts(
            CommandId::ModifyTimelineConvertToKeyframes,
            vec![Shortcut::none(Key::F6)],
        );
        let map = conflicts(&prefs);
        assert_eq!(
            map.get(&CommandId::ModifyTimelineConvertToKeyframes),
            Some(&CommandId::InsertKeyframe)
        );
        assert_eq!(
            map.get(&CommandId::InsertKeyframe),
            Some(&CommandId::ModifyTimelineConvertToKeyframes)
        );

        // Clearing InsertKeyframe resolves the conflict.
        prefs.set_shortcuts(CommandId::InsertKeyframe, vec![]);
        assert!(conflicts(&prefs).is_empty());
    }

    #[test]
    fn html_export_renders_escaped_table_with_overrides() {
        let mut prefs = ShortcutPrefs {
            set: "Studio <A&B>".to_owned(),
            ..Default::default()
        };
        prefs.set_shortcuts(CommandId::InsertKeyframe, vec![Shortcut::alt(Key::F6)]);
        let html = export_shortcuts_html(&prefs);
        assert!(html.starts_with("<!DOCTYPE html>"));
        assert!(html.contains("Studio &lt;A&amp;B&gt;"));
        assert!(html.contains("<td>Insert ▸ Keyframe</td><td class=\"sc\">⌥F6</td>"));
        assert!(html.contains("<h2>Tools</h2>"));
    }

    #[test]
    fn ed89_all_egui_keys_roundtrip_ctrl_cmd_is_distinct_and_delete_conflicts_match_dispatch() {
        for &key in Key::ALL {
            let chord = Shortcut::from_key_event(Modifiers::ALT, key, None);
            let formatted = chord.format();
            let reparsed = Shortcut::parse(&formatted)
                .unwrap_or_else(|| panic!("failed to reparse {formatted:?} for {key:?}"));
            assert_eq!(chord, reparsed, "key round-trip mismatch for {key:?}");
        }
        let f21 = Shortcut::from_key_event(Modifiers::NONE, Key::F21, None);
        assert_eq!(f21.format(), "F21");
        assert_eq!(Shortcut::parse("F21"), Some(f21));
        assert!(f21.is_safe_while_typing());

        // Control+Command+S preserves ⌃⌘ canonical ordering and never matches plain ⌘S.
        let ctrl_cmd_mods = Modifiers {
            alt: false,
            ctrl: true,
            shift: false,
            mac_cmd: true,
            command: true,
        };
        let captured_ctrl_cmd = Shortcut::from_key_event(ctrl_cmd_mods, Key::S, None);
        assert_eq!(captured_ctrl_cmd.format(), "⌃⌘S");
        assert_eq!(Shortcut::parse("⌘⌃S"), Some(captured_ctrl_cmd));
        assert_eq!(Shortcut::parse("Ctrl+Cmd+S"), Some(captured_ctrl_cmd));
        assert_ne!(captured_ctrl_cmd, Shortcut::cmd(Key::S));
        assert!(!Shortcut::cmd(Key::S).matches_key_event(ctrl_cmd_mods, Key::S, None));
        assert!(captured_ctrl_cmd.matches_key_event(ctrl_cmd_mods, Key::S, None));

        // Alt+Delete conflicts with Alt+Backspace (EditTimelineClearFrames), matching dispatch.
        let prefs = ShortcutPrefs::default();
        let alt_delete = Shortcut::alt(Key::Delete);
        assert!(
            Shortcut::alt(Key::Backspace).matches_key_event(Modifiers::ALT, Key::Delete, None,)
        );
        assert_eq!(
            first_conflict_for_chord(&prefs, CommandId::AddTimelineMarker, alt_delete),
            Some(CommandId::EditTimelineClearFrames)
        );
        let mut with_alt_del = ShortcutPrefs::default();
        with_alt_del.set_shortcuts(CommandId::AddTimelineMarker, vec![alt_delete]);
        let cmap = conflicts(&with_alt_del);
        assert_eq!(
            cmap.get(&CommandId::AddTimelineMarker),
            Some(&CommandId::EditTimelineClearFrames)
        );
        assert_eq!(
            cmap.get(&CommandId::EditTimelineClearFrames),
            Some(&CommandId::AddTimelineMarker)
        );
    }

    #[test]
    fn ed90_marker_ids_never_collide_after_deletion_and_panel_tool_maps_biject() {
        for &cmd in CommandId::ALL {
            if let Some(panel) = cmd.panel() {
                assert_eq!(CommandId::for_panel(panel), cmd);
            }
            if let Some(tool) = cmd.tool() {
                assert_eq!(CommandId::for_tool(tool), cmd);
            }
        }
        assert_eq!(
            CommandId::ALL
                .iter()
                .filter(|c| c.panel().is_some())
                .count(),
            23
        );
        assert_eq!(
            CommandId::ALL.iter().filter(|c| c.tool().is_some()).count(),
            27
        );

        let ctx = egui::Context::default();
        let mut editor = crate::app::Editor::from_project(&ctx, neoflash_core::Project::blank());
        assert!(editor.add_timeline_marker_at_playhead());
        let first_id = editor.active_timeline_markers()[0].id.clone();
        // Customise the second marker on the same frame so overwriting would clobber its fields.
        assert!(editor.add_timeline_marker_at_playhead());
        let mut second = editor
            .active_timeline_markers()
            .into_iter()
            .find(|m| m.id != first_id)
            .expect("second marker");
        second.name = "Surviving Cue".into();
        second.comment = "Keep me".into();
        second.duration_frames = 5;
        assert!(editor.upsert_timeline_marker(second.clone()));

        assert!(editor.remove_timeline_marker(&first_id));
        assert_eq!(editor.active_timeline_markers().len(), 1);

        // Adding a third marker on the same frame must NOT overwrite Surviving Cue.
        assert!(editor.add_timeline_marker_at_playhead());
        let markers = editor.active_timeline_markers();
        assert_eq!(markers.len(), 2);
        let preserved = markers
            .iter()
            .find(|m| m.id == second.id)
            .expect("surviving marker");
        assert_eq!(preserved.name, "Surviving Cue");
        assert_eq!(preserved.comment, "Keep me");
        assert_eq!(preserved.duration_frames, 5);
    }
}
