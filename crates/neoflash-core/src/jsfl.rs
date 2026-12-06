//! Sandboxed JSFL authoring automation host, phased Flash/Animate DOM bindings,
//! capability-gated `FLfile` access, and native built-in Smart Batch Rename (`T-187`).
//!
//! JSFL is authoring automation executed against a candidate `Project` inside the editor;
//! it is never embedded in published HTML5 output or confused with runtime frame/object scripts.

use crate::{
    AuthoringGroup, BlendMode, Color, Easing, Element, ElementKind, FillRule, FrameScript, Id,
    InstancePlayback, Keyframe, Layer, LayerRole, PathCommand, Project, Script, ScriptLanguage,
    Symbol, SymbolKind, Transform, TweenKind, new_id, valid_library_folder, validate,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt;
use std::path::{Component, Path, PathBuf};

/// Resource limits enforced deterministically by `JsflSandbox`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsflLimits {
    pub max_source_bytes: usize,
    pub max_steps: usize,
    pub max_call_depth: usize,
    pub max_heap_nodes: usize,
    pub max_mutations: usize,
    pub max_output_lines: usize,
    pub max_script_recursion: usize,
}

impl Default for JsflLimits {
    fn default() -> Self {
        Self {
            max_source_bytes: 256 * 1024,
            max_steps: 50_000,
            max_call_depth: 32,
            max_heap_nodes: 16_384,
            max_mutations: 8_192,
            max_output_lines: 1_000,
            max_script_recursion: 8,
        }
    }
}

/// Explicit filesystem capabilities for `FLfile` and `fl.runScript`.
///
/// By default, all filesystem operations are denied (`allowed_root: None`, all booleans `false`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlFileCapabilities {
    pub allowed_root: Option<PathBuf>,
    pub allow_read: bool,
    pub allow_write: bool,
    pub allow_delete: bool,
}

fn normalize_lexical_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(part) => out.push(part),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

/// Abstract filesystem interface for capability-gated JSFL `FLfile` and `fl.runScript` operations,
/// keeping `neoflash-core` free of direct host `std::fs` calls.
pub trait JsflFileSystem: Send + Sync + fmt::Debug {
    fn read_file(&self, path: &Path) -> Result<String, String>;
    fn write_file(&self, path: &Path, content: &str) -> Result<(), String>;
    fn append_file(&self, path: &Path, content: &str) -> Result<(), String>;
    fn create_folder(&self, path: &Path) -> Result<(), String>;
    fn remove(&self, path: &Path) -> Result<bool, String>;
    fn list_folder(&self, path: &Path, files_only: bool) -> Result<Vec<String>, String>;
    fn exists(&self, path: &Path) -> bool;
    fn is_folder(&self, path: &Path) -> bool;
    fn canonicalize(&self, path: &Path) -> Result<PathBuf, String> {
        Ok(normalize_lexical_path(path))
    }
}

#[derive(Clone, Debug, Default)]
struct MemoryFsState {
    files: BTreeMap<PathBuf, String>,
    folders: std::collections::BTreeSet<PathBuf>,
    symlinks: BTreeMap<PathBuf, PathBuf>,
}

/// Deterministic in-memory `JsflFileSystem` implementation used in `neoflash-core` when no host
/// filesystem adapter is attached.
#[derive(Clone, Debug)]
pub struct MemoryJsflFileSystem {
    state: std::sync::Arc<std::sync::RwLock<MemoryFsState>>,
}

/// Type alias preserving compatibility for callers referencing `StdJsflFileSystem` on `neoflash-core`.
pub type StdJsflFileSystem = MemoryJsflFileSystem;

impl Default for MemoryJsflFileSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryJsflFileSystem {
    pub fn new() -> Self {
        let mut state = MemoryFsState::default();
        state.folders.insert(PathBuf::from("/"));
        Self {
            state: std::sync::Arc::new(std::sync::RwLock::new(state)),
        }
    }

    pub fn insert_folder(&self, path: impl AsRef<Path>) {
        let norm = normalize_lexical_path(path.as_ref());
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        for ancestor in norm.ancestors() {
            if !ancestor.as_os_str().is_empty() {
                guard.folders.insert(ancestor.to_path_buf());
            }
        }
    }

    pub fn insert_file(&self, path: impl AsRef<Path>, content: impl Into<String>) {
        let norm = normalize_lexical_path(path.as_ref());
        if let Some(parent) = norm.parent() {
            self.insert_folder(parent);
        }
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.files.insert(norm, content.into());
    }

    pub fn insert_symlink(&self, link: impl AsRef<Path>, target: impl AsRef<Path>) {
        let norm_link = normalize_lexical_path(link.as_ref());
        let norm_target = normalize_lexical_path(target.as_ref());
        if let Some(parent) = norm_link.parent() {
            self.insert_folder(parent);
        }
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.symlinks.insert(norm_link, norm_target);
    }

    fn resolve_symlinks(&self, path: &Path) -> Result<PathBuf, String> {
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        let mut current = normalize_lexical_path(path);
        for _ in 0..16 {
            let comps: Vec<Component<'_>> = current.components().collect();
            let mut accum = PathBuf::new();
            let mut replaced = None;
            for (idx, comp) in comps.iter().enumerate() {
                accum.push(comp.as_os_str());
                if let Some(target) = guard.symlinks.get(&accum) {
                    let mut next = if target.is_absolute() {
                        target.clone()
                    } else {
                        accum
                            .parent()
                            .unwrap_or_else(|| Path::new("/"))
                            .join(target)
                    };
                    for rem in &comps[idx + 1..] {
                        next.push(rem.as_os_str());
                    }
                    replaced = Some(normalize_lexical_path(&next));
                    break;
                }
            }
            if let Some(next) = replaced {
                current = next;
            } else {
                return Ok(current);
            }
        }
        Err("Too many levels of symbolic links.".to_owned())
    }
}

impl JsflFileSystem for MemoryJsflFileSystem {
    fn read_file(&self, path: &Path) -> Result<String, String> {
        let p = self.canonicalize(path)?;
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard
            .files
            .get(&p)
            .cloned()
            .ok_or_else(|| format!("No such file: '{}'", p.display()))
    }

    fn write_file(&self, path: &Path, content: &str) -> Result<(), String> {
        let p = self.canonicalize(path)?;
        self.insert_file(&p, content.to_owned());
        Ok(())
    }

    fn append_file(&self, path: &Path, content: &str) -> Result<(), String> {
        let p = self.canonicalize(path)?;
        if let Some(parent) = p.parent() {
            self.insert_folder(parent);
        }
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        guard.files.entry(p).or_default().push_str(content);
        Ok(())
    }

    fn create_folder(&self, path: &Path) -> Result<(), String> {
        let p = self.canonicalize(path)?;
        self.insert_folder(&p);
        Ok(())
    }

    fn remove(&self, path: &Path) -> Result<bool, String> {
        let p = self.canonicalize(path)?;
        let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
        if guard.files.remove(&p).is_some() {
            return Ok(true);
        }
        if guard.folders.contains(&p) {
            guard.folders.retain(|f| f != &p && !f.starts_with(&p));
            guard.files.retain(|f, _| !f.starts_with(&p));
            guard.symlinks.retain(|l, _| l != &p && !l.starts_with(&p));
            return Ok(true);
        }
        if guard.symlinks.remove(&p).is_some() {
            return Ok(true);
        }
        Ok(false)
    }

    fn list_folder(&self, path: &Path, files_only: bool) -> Result<Vec<String>, String> {
        let p = self.canonicalize(path)?;
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        if !guard.folders.contains(&p) {
            return Err(format!("No such directory: '{}'", p.display()));
        }
        let mut names = std::collections::BTreeSet::new();
        for file_path in guard.files.keys() {
            if file_path.parent() == Some(p.as_path())
                && let Some(name) = file_path.file_name().and_then(|n| n.to_str())
            {
                names.insert(name.to_owned());
            }
        }
        if !files_only {
            for dir_path in &guard.folders {
                if dir_path != &p
                    && dir_path.parent() == Some(p.as_path())
                    && let Some(name) = dir_path.file_name().and_then(|n| n.to_str())
                {
                    names.insert(name.to_owned());
                }
            }
        }
        Ok(names.into_iter().collect())
    }

    fn exists(&self, path: &Path) -> bool {
        let Ok(p) = self.canonicalize(path) else {
            return false;
        };
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard.files.contains_key(&p) || guard.folders.contains(&p)
    }

    fn is_folder(&self, path: &Path) -> bool {
        let Ok(p) = self.canonicalize(path) else {
            return false;
        };
        let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
        guard.folders.contains(&p)
    }

    fn canonicalize(&self, path: &Path) -> Result<PathBuf, String> {
        self.resolve_symlinks(path)
    }
}

/// Located diagnostic reported when a JSFL script fails to parse, throws, exceeds limits,
/// touches a stale handle, violates capabilities, or produces an invalid project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsflDiagnostic {
    pub file: String,
    pub line: u32,
    pub column: u32,
    pub message: String,
}

impl JsflDiagnostic {
    pub fn new(
        file: impl Into<String>,
        line: u32,
        column: u32,
        message: impl Into<String>,
    ) -> Self {
        Self {
            file: file.into(),
            line: line.max(1),
            column: column.max(1),
            message: message.into(),
        }
    }
}

impl fmt::Display for JsflDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}:{}:{}: {}",
            self.file, self.line, self.column, self.message
        )
    }
}

impl std::error::Error for JsflDiagnostic {}

/// Opaque document handle exposed to JSFL scripts instead of raw references.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DocHandle(pub u64);

/// Opaque Library item handle (`Symbol`, logical folder, or imported media `ResourceUnit`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ItemHandle {
    pub doc: DocHandle,
    pub item_id: Id,
    pub is_folder: bool,
    #[serde(default)]
    pub is_resource: bool,
}

/// Opaque Timeline handle referencing a scene or symbol timeline.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TimelineHandle {
    pub doc: DocHandle,
    pub symbol_id: Id,
}

/// Opaque Layer handle referencing a layer by stable `Id`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LayerHandle {
    pub doc: DocHandle,
    pub symbol_id: Id,
    pub layer_id: Id,
}

/// Opaque Frame handle referencing a specific 0-based frame on a layer.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FrameHandle {
    pub doc: DocHandle,
    pub symbol_id: Id,
    pub layer_id: Id,
    pub frame: u32,
}

/// Opaque Element handle referencing an authored element on a keyframe by stable `Id`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ElementHandle {
    pub doc: DocHandle,
    pub symbol_id: Id,
    pub layer_id: Id,
    pub keyframe: u32,
    pub element_id: Id,
}

/// Editor selection, navigation, and dirty state snapshotted before a JSFL run and
/// updated only if the entire run succeeds and passes project validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct JsflAuthoringState {
    pub active_symbol: Id,
    pub current_layer: usize,
    pub current_frame: u32,
    pub selected_element_ids: Vec<Id>,
    pub selected_layers: Vec<usize>,
    /// Selected frame spans as `(layer_index, start_frame, end_frame_exclusive)`.
    pub selected_frames: Vec<(usize, u32, u32)>,
    pub selected_library_items: Vec<Id>,
    pub dirty: bool,
}

impl JsflAuthoringState {
    pub fn for_project(project: &Project) -> Self {
        Self {
            active_symbol: project.root.clone(),
            current_layer: 0,
            current_frame: 0,
            selected_element_ids: Vec::new(),
            selected_layers: vec![0],
            selected_frames: vec![(0, 0, 1)],
            selected_library_items: Vec::new(),
            dirty: false,
        }
    }
}

/// Runtime value inside the sandboxed JSFL interpreter.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum JsflValue {
    #[default]
    Undefined,
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<JsflValue>),
    Object(BTreeMap<String, JsflValue>),
    Doc(DocHandle),
    Library(DocHandle),
    Timeline(TimelineHandle),
    Layer(LayerHandle),
    /// Lazy zero-allocation `layer.frames` view (`O(1)` `.length` and `frames[i]`, `ED-114`).
    LayerFrames(LayerHandle),
    Frame(FrameHandle),
    Item(ItemHandle),
    Element(ElementHandle),
    FlGlobal,
    OutputPanel,
    FlFile,
}

impl JsflValue {
    pub fn is_truthy(&self) -> bool {
        match self {
            Self::Undefined | Self::Null => false,
            Self::Bool(b) => *b,
            Self::Number(n) => *n != 0.0 && !n.is_nan(),
            Self::String(s) => !s.is_empty(),
            _ => true,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            Self::Bool(true) => Some(1.0),
            Self::Bool(false) | Self::Null => Some(0.0),
            Self::String(s) => {
                let t = s.trim();
                if t.is_empty() {
                    Some(0.0)
                } else {
                    t.parse::<f64>().ok()
                }
            }
            _ => None,
        }
    }

    pub fn to_display_string(&self) -> String {
        match self {
            Self::Undefined => "undefined".to_owned(),
            Self::Null => "null".to_owned(),
            Self::Bool(b) => b.to_string(),
            Self::Number(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{:.0}", n)
                } else {
                    n.to_string()
                }
            }
            Self::String(s) => s.clone(),
            Self::Array(items) => {
                let parts: Vec<String> = items.iter().map(Self::to_display_string).collect();
                parts.join(",")
            }
            Self::Object(map) => {
                let parts: Vec<String> = map
                    .iter()
                    .map(|(k, v)| format!("{k}:{}", v.to_display_string()))
                    .collect();
                format!("{{{}}}", parts.join(", "))
            }
            Self::Doc(h) => format!("[object Document({})]", h.0),
            Self::Library(h) => format!("[object Library({})]", h.0),
            Self::Timeline(h) => format!("[object Timeline({})]", h.symbol_id),
            Self::Layer(h) => format!("[object Layer({})]", h.layer_id),
            Self::LayerFrames(h) => format!("[object LayerFrames({})]", h.layer_id),
            Self::Frame(h) => format!("[object Frame({}:{})]", h.layer_id, h.frame),
            Self::Item(h) => format!("[object Item({})]", h.item_id),
            Self::Element(h) => format!("[object Element({})]", h.element_id),
            Self::FlGlobal => "[object Flash]".to_owned(),
            Self::OutputPanel => "[object outputPanel]".to_owned(),
            Self::FlFile => "[object FLfile]".to_owned(),
        }
    }
}

/// Validated outcome of a sandboxed JSFL execution.
#[derive(Clone, Debug, PartialEq)]
pub struct JsflResult {
    pub project: Project,
    pub state: JsflAuthoringState,
    pub output_lines: Vec<String>,
    pub undo_label: String,
    pub mutations: usize,
    pub steps_executed: usize,
    pub return_value: JsflValue,
}

mod batch_color;
mod dom_elements;
mod dom_library;
mod dom_props;
mod dom_timeline;
mod flfile;
mod parser;
#[cfg(test)]
mod tests;

pub use batch_color::*;
use parser::*;

// ---------------------------------------------------------------------------
// JsflSandbox & Capability-Gated FLfile Helpers
// ---------------------------------------------------------------------------

/// Sandboxed, deterministic, interruptible JSFL executor (`T-187`).
#[derive(Clone, Debug)]
pub struct JsflSandbox {
    pub limits: JsflLimits,
    pub flfile_caps: FlFileCapabilities,
    pub fs: std::sync::Arc<dyn JsflFileSystem>,
    pub version: String,
    pub config_uri: String,
    pub script_uri: String,
    pub virtual_scripts: HashMap<String, String>,
}

impl Default for JsflSandbox {
    fn default() -> Self {
        Self::new()
    }
}

impl JsflSandbox {
    pub fn new() -> Self {
        Self {
            limits: JsflLimits::default(),
            flfile_caps: FlFileCapabilities::default(),
            fs: std::sync::Arc::new(MemoryJsflFileSystem::new()),
            version: "NF2 12,0,0,0".to_owned(),
            config_uri: "file:///NeoFlash/Configuration/".to_owned(),
            script_uri: "file:///NeoFlash/Commands/script.jsfl".to_owned(),
            virtual_scripts: HashMap::new(),
        }
    }

    pub fn with_limits(mut self, limits: JsflLimits) -> Self {
        self.limits = limits;
        self
    }

    pub fn with_flfile_capabilities(mut self, caps: FlFileCapabilities) -> Self {
        if let Some(root) = &caps.allowed_root {
            let _ = self.fs.create_folder(root);
        }
        self.flfile_caps = caps;
        self
    }

    pub fn with_file_system(mut self, fs: std::sync::Arc<dyn JsflFileSystem>) -> Self {
        if let Some(root) = &self.flfile_caps.allowed_root {
            let _ = fs.create_folder(root);
        }
        self.fs = fs;
        self
    }

    pub fn register_virtual_script(&mut self, uri: impl Into<String>, source: impl Into<String>) {
        self.virtual_scripts.insert(uri.into(), source.into());
    }

    /// Execute `source` against a cloned candidate `Project` and `JsflAuthoringState`,
    /// validating the candidate project before returning `JsflResult`.
    pub fn execute(
        &self,
        project: &Project,
        state: &JsflAuthoringState,
        script_name: &str,
        source: &str,
    ) -> Result<JsflResult, JsflDiagnostic> {
        if source.len() > self.limits.max_source_bytes {
            return Err(JsflDiagnostic::new(
                script_name,
                1,
                1,
                format!(
                    "JSFL script exceeds maximum source size ({} > {} bytes).",
                    source.len(),
                    self.limits.max_source_bytes
                ),
            ));
        }
        let tokens = tokenize(script_name, source)?;
        let mut parser = Parser::new(script_name, tokens);
        let stmts = parser.parse_program()?;

        let mut vm = JsflVm::new(self, project.clone(), state.clone(), script_name.to_owned());
        let return_value = vm.run_program(&stmts, Span { line: 1, column: 1 })?;

        // Normalize and validate candidate project before committing.
        for sym in &mut vm.project.symbols {
            for layer in &mut sym.timeline.layers {
                layer.normalize_motion_keys();
            }
        }
        vm.project.prune_authoring_groups();
        vm.project.prune_motion_guides();
        vm.project.upgrade_format_for_features();

        let issues = validate(&vm.project);
        if let Some(first) = issues.first() {
            return Err(JsflDiagnostic::new(
                script_name,
                vm.last_span.line,
                vm.last_span.column,
                format!(
                    "Candidate project failed validation after JSFL execution ({}): {}",
                    first.path, first.message
                ),
            ));
        }

        if vm.mutations > 0 {
            vm.state.dirty = true;
        }
        let clean_name = script_name
            .rsplit('/')
            .next()
            .unwrap_or(script_name)
            .trim_end_matches(".jsfl");
        let undo_label = if clean_name.is_empty() {
            "Run JSFL Command".to_owned()
        } else {
            format!("Run JSFL: {clean_name}")
        };

        Ok(JsflResult {
            project: vm.project,
            state: vm.state,
            output_lines: vm.output_lines,
            undo_label,
            mutations: vm.mutations,
            steps_executed: vm.steps,
            return_value,
        })
    }

    /// Execute `source` and commit `project` and `state` in place only if execution and
    /// `project.validate()` succeed; otherwise leave `project` and `state` untouched.
    pub fn execute_in_place(
        &self,
        project: &mut Project,
        state: &mut JsflAuthoringState,
        script_name: &str,
        source: &str,
    ) -> Result<JsflResult, JsflDiagnostic> {
        let res = self.execute(project, state, script_name, source)?;
        *project = res.project.clone();
        *state = res.state.clone();
        Ok(res)
    }
}

fn parse_color_value(val: &JsflValue) -> Option<Color> {
    match val {
        JsflValue::String(s) => {
            let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
            if hex.len() == 6 {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                Some([r, g, b, 255])
            } else if hex.len() == 8 {
                let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
                let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
                let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
                let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
                Some([r, g, b, a])
            } else {
                None
            }
        }
        JsflValue::Number(n) => {
            if !n.is_finite() || *n < 0.0 || *n > 0xFF_FFFF as f64 {
                return None;
            }
            let u = *n as u32;
            Some([
                ((u >> 16) & 0xFF) as u8,
                ((u >> 8) & 0xFF) as u8,
                (u & 0xFF) as u8,
                255,
            ])
        }
        _ => None,
    }
}

fn format_hex_color(c: Color) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

#[derive(Clone, Debug)]
struct UserFunction {
    params: Vec<String>,
    body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
enum Flow {
    None,
    Return(JsflValue),
    Break,
    Continue,
}

struct JsflVm<'a> {
    sandbox: &'a JsflSandbox,
    project: Project,
    state: JsflAuthoringState,
    current_file: String,
    last_span: Span,
    steps: usize,
    call_depth: usize,
    script_recursion: usize,
    heap_nodes: usize,
    mutations: usize,
    output_lines: Vec<String>,
    scopes: Vec<HashMap<String, JsflValue>>,
    functions: HashMap<String, UserFunction>,
}

impl<'a> JsflVm<'a> {
    fn new(
        sandbox: &'a JsflSandbox,
        project: Project,
        state: JsflAuthoringState,
        current_file: String,
    ) -> Self {
        let mut root_scope = HashMap::new();
        root_scope.insert("fl".to_owned(), JsflValue::FlGlobal);
        root_scope.insert("flash".to_owned(), JsflValue::FlGlobal);
        root_scope.insert("an".to_owned(), JsflValue::FlGlobal);
        root_scope.insert("FLfile".to_owned(), JsflValue::FlFile);
        Self {
            sandbox,
            project,
            state,
            current_file,
            last_span: Span { line: 1, column: 1 },
            steps: 0,
            call_depth: 0,
            script_recursion: 0,
            heap_nodes: 0,
            mutations: 0,
            output_lines: Vec::new(),
            scopes: vec![root_scope],
            functions: HashMap::new(),
        }
    }

    fn err(&self, span: Span, msg: impl Into<String>) -> JsflDiagnostic {
        JsflDiagnostic::new(&self.current_file, span.line, span.column, msg)
    }

    fn step(&mut self, span: Span) -> Result<(), JsflDiagnostic> {
        self.last_span = span;
        self.steps += 1;
        if self.steps > self.sandbox.limits.max_steps {
            return Err(self.err(
                span,
                format!(
                    "JSFL execution exceeded step limit ({}).",
                    self.sandbox.limits.max_steps
                ),
            ));
        }
        Ok(())
    }

    fn alloc_heap(&mut self, count: usize, span: Span) -> Result<(), JsflDiagnostic> {
        self.heap_nodes = self.heap_nodes.saturating_add(count);
        if self.heap_nodes > self.sandbox.limits.max_heap_nodes {
            return Err(self.err(
                span,
                format!(
                    "JSFL execution exceeded heap allocation limit ({}).",
                    self.sandbox.limits.max_heap_nodes
                ),
            ));
        }
        Ok(())
    }

    fn record_mutation(&mut self, span: Span) -> Result<(), JsflDiagnostic> {
        self.mutations += 1;
        if self.mutations > self.sandbox.limits.max_mutations {
            return Err(self.err(
                span,
                format!(
                    "JSFL execution exceeded mutation limit ({}).",
                    self.sandbox.limits.max_mutations
                ),
            ));
        }
        Ok(())
    }

    fn push_trace(&mut self, line: String, span: Span) -> Result<(), JsflDiagnostic> {
        if self.output_lines.len() >= self.sandbox.limits.max_output_lines {
            return Err(self.err(
                span,
                format!(
                    "JSFL output exceeded maximum trace lines ({}).",
                    self.sandbox.limits.max_output_lines
                ),
            ));
        }
        self.output_lines.push(line);
        Ok(())
    }

    fn get_var(&self, name: &str, span: Span) -> Result<JsflValue, JsflDiagnostic> {
        for scope in self.scopes.iter().rev() {
            if let Some(val) = scope.get(name) {
                return Ok(val.clone());
            }
        }
        match name {
            "XMLUI" | "SWFPanel" | "CEP" | "CSXS" | "MMExecute" => Err(self.err(
                span,
                format!(
                    "Unsupported JSFL host object '{name}': legacy panel/extension APIs are not available in the NF2 sandbox."
                ),
            )),
            _ => Err(self.err(span, format!("ReferenceError: '{name}' is not defined."))),
        }
    }

    fn has_var(&self, name: &str) -> bool {
        self.scopes.iter().any(|scope| scope.contains_key(name))
    }

    fn define_var(&mut self, name: String, val: JsflValue) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name, val);
        }
    }

    fn set_var(&mut self, name: &str, val: JsflValue) {
        for scope in self.scopes.iter_mut().rev() {
            if scope.contains_key(name) {
                scope.insert(name.to_owned(), val);
                return;
            }
        }
        self.define_var(name.to_owned(), val);
    }

    fn run_program(&mut self, stmts: &[Stmt], span: Span) -> Result<JsflValue, JsflDiagnostic> {
        self.step(span)?;
        for stmt in stmts {
            if let StmtKind::FuncDecl { name, params, body } = &stmt.kind {
                self.functions.insert(
                    name.clone(),
                    UserFunction {
                        params: params.clone(),
                        body: body.clone(),
                    },
                );
            }
        }
        let mut last = JsflValue::Undefined;
        for stmt in stmts {
            if matches!(stmt.kind, StmtKind::FuncDecl { .. }) {
                continue;
            }
            if let StmtKind::Expr(expr) = &stmt.kind {
                last = self.eval_expr(expr)?;
                continue;
            }
            match self.exec_stmt(stmt)? {
                Flow::None => {}
                Flow::Return(v) => return Ok(v),
                Flow::Break => return Err(self.err(stmt.span, "Illegal 'break' statement.")),
                Flow::Continue => return Err(self.err(stmt.span, "Illegal 'continue' statement.")),
            }
        }
        Ok(last)
    }

    fn exec_block(&mut self, stmts: &[Stmt]) -> Result<Flow, JsflDiagnostic> {
        for stmt in stmts {
            let flow = self.exec_stmt(stmt)?;
            if !matches!(flow, Flow::None) {
                return Ok(flow);
            }
        }
        Ok(Flow::None)
    }

    fn exec_stmt(&mut self, stmt: &Stmt) -> Result<Flow, JsflDiagnostic> {
        self.step(stmt.span)?;
        match &stmt.kind {
            StmtKind::Empty => Ok(Flow::None),
            StmtKind::Block(stmts) => self.exec_block(stmts),
            StmtKind::VarDecl(decls) => {
                for (name, init) in decls {
                    let val = match init {
                        Some(expr) => self.eval_expr(expr)?,
                        None => JsflValue::Undefined,
                    };
                    self.define_var(name.clone(), val);
                }
                Ok(Flow::None)
            }
            StmtKind::FuncDecl { name, params, body } => {
                self.functions.insert(
                    name.clone(),
                    UserFunction {
                        params: params.clone(),
                        body: body.clone(),
                    },
                );
                Ok(Flow::None)
            }
            StmtKind::If {
                cond,
                then_branch,
                else_branch,
            } => {
                let c = self.eval_expr(cond)?;
                if c.is_truthy() {
                    self.exec_stmt(then_branch)
                } else if let Some(eb) = else_branch {
                    self.exec_stmt(eb)
                } else {
                    Ok(Flow::None)
                }
            }
            StmtKind::While { cond, body } => {
                loop {
                    self.step(stmt.span)?;
                    let c = self.eval_expr(cond)?;
                    if !c.is_truthy() {
                        break;
                    }
                    match self.exec_stmt(body)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                }
                Ok(Flow::None)
            }
            StmtKind::For {
                init,
                cond,
                update,
                body,
            } => {
                if let Some(init_stmt) = init {
                    self.exec_stmt(init_stmt)?;
                }
                loop {
                    self.step(stmt.span)?;
                    if let Some(c_expr) = cond {
                        let c = self.eval_expr(c_expr)?;
                        if !c.is_truthy() {
                            break;
                        }
                    }
                    match self.exec_stmt(body)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                    if let Some(u_expr) = update {
                        self.eval_expr(u_expr)?;
                    }
                }
                Ok(Flow::None)
            }
            StmtKind::ForOf {
                var_name,
                declare,
                iterable,
                body,
            } => {
                if *declare && !self.has_var(var_name) {
                    self.define_var(var_name.clone(), JsflValue::Undefined);
                }
                let iter_val = self.eval_expr(iterable)?;
                if let JsflValue::LayerFrames(lh) = iter_val {
                    let _ = self.resolve_layer(&lh, stmt.span)?;
                    let fc = self
                        .symbol_ref(&lh.symbol_id, stmt.span)?
                        .timeline
                        .frame_count;
                    for f in 0..fc {
                        self.step(stmt.span)?;
                        self.set_var(
                            var_name,
                            JsflValue::Frame(FrameHandle {
                                doc: lh.doc,
                                symbol_id: lh.symbol_id.clone(),
                                layer_id: lh.layer_id.clone(),
                                frame: f,
                            }),
                        );
                        match self.exec_stmt(body)? {
                            Flow::None | Flow::Continue => {}
                            Flow::Break => break,
                            Flow::Return(v) => return Ok(Flow::Return(v)),
                        }
                    }
                    return Ok(Flow::None);
                }
                let items: Vec<JsflValue> = match iter_val {
                    JsflValue::Array(arr) => arr,
                    JsflValue::String(s) => s
                        .chars()
                        .map(|ch| JsflValue::String(ch.to_string()))
                        .collect(),
                    JsflValue::Object(map) => map.keys().cloned().map(JsflValue::String).collect(),
                    _ => Vec::new(),
                };
                for item in items {
                    self.step(stmt.span)?;
                    self.set_var(var_name, item);
                    match self.exec_stmt(body)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                }
                Ok(Flow::None)
            }
            StmtKind::ForIn {
                var_name,
                declare,
                iterable,
                body,
            } => {
                if *declare && !self.has_var(var_name) {
                    self.define_var(var_name.clone(), JsflValue::Undefined);
                }
                let iter_val = self.eval_expr(iterable)?;
                if let JsflValue::LayerFrames(lh) = iter_val {
                    let _ = self.resolve_layer(&lh, stmt.span)?;
                    let fc = self
                        .symbol_ref(&lh.symbol_id, stmt.span)?
                        .timeline
                        .frame_count;
                    for f in 0..fc {
                        self.step(stmt.span)?;
                        self.set_var(var_name, JsflValue::String(f.to_string()));
                        match self.exec_stmt(body)? {
                            Flow::None | Flow::Continue => {}
                            Flow::Break => break,
                            Flow::Return(v) => return Ok(Flow::Return(v)),
                        }
                    }
                    return Ok(Flow::None);
                }
                let keys: Vec<JsflValue> = match iter_val {
                    JsflValue::Array(arr) => (0..arr.len())
                        .map(|i| JsflValue::String(i.to_string()))
                        .collect(),
                    JsflValue::String(s) => (0..s.encode_utf16().count())
                        .map(|i| JsflValue::String(i.to_string()))
                        .collect(),
                    JsflValue::Object(map) => map.keys().cloned().map(JsflValue::String).collect(),
                    _ => Vec::new(),
                };
                for key in keys {
                    self.step(stmt.span)?;
                    self.set_var(var_name, key);
                    match self.exec_stmt(body)? {
                        Flow::None | Flow::Continue => {}
                        Flow::Break => break,
                        Flow::Return(v) => return Ok(Flow::Return(v)),
                    }
                }
                Ok(Flow::None)
            }
            StmtKind::Return(expr) => {
                let val = match expr {
                    Some(e) => self.eval_expr(e)?,
                    None => JsflValue::Undefined,
                };
                Ok(Flow::Return(val))
            }
            StmtKind::Break => Ok(Flow::Break),
            StmtKind::Continue => Ok(Flow::Continue),
            StmtKind::Throw(expr) => {
                let val = self.eval_expr(expr)?;
                Err(self.err(
                    stmt.span,
                    format!("Uncaught JSFL exception: {}", val.to_display_string()),
                ))
            }
            StmtKind::TryCatch {
                try_block,
                catch_param,
                catch_block,
            } => match self.exec_block(try_block) {
                Ok(flow) => Ok(flow),
                Err(diag) => {
                    // Fuel/step/heap/mutation limits are non-catchable sandbox traps!
                    if diag.message.contains("exceeded step limit")
                        || diag.message.contains("exceeded call depth limit")
                        || diag.message.contains("exceeded heap allocation limit")
                        || diag.message.contains("exceeded mutation limit")
                        || diag.message.contains("exceeded maximum trace lines")
                        || diag.message.contains("recursion limit")
                    {
                        return Err(diag);
                    }
                    if let Some(param) = catch_param {
                        self.define_var(param.clone(), JsflValue::String(diag.message));
                    }
                    self.exec_block(catch_block)
                }
            },
            StmtKind::Expr(expr) => {
                self.eval_expr(expr)?;
                Ok(Flow::None)
            }
        }
    }

    fn eval_expr(&mut self, expr: &Expr) -> Result<JsflValue, JsflDiagnostic> {
        self.step(expr.span)?;
        match &expr.kind {
            ExprKind::Undefined => Ok(JsflValue::Undefined),
            ExprKind::Null => Ok(JsflValue::Null),
            ExprKind::Bool(b) => Ok(JsflValue::Bool(*b)),
            ExprKind::Number(n) => Ok(JsflValue::Number(*n)),
            ExprKind::Str(s) => Ok(JsflValue::String(s.clone())),
            ExprKind::Ident(name) => self.get_var(name, expr.span),
            ExprKind::Array(items) => {
                self.alloc_heap(items.len() + 1, expr.span)?;
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    out.push(self.eval_expr(item)?);
                }
                Ok(JsflValue::Array(out))
            }
            ExprKind::Object(entries) => {
                self.alloc_heap(entries.len() + 1, expr.span)?;
                let mut map = BTreeMap::new();
                for (k, v) in entries {
                    map.insert(k.clone(), self.eval_expr(v)?);
                }
                Ok(JsflValue::Object(map))
            }
            ExprKind::Member { object, property } => {
                let obj = self.eval_expr(object)?;
                self.get_property(&obj, property, expr.span)
            }
            ExprKind::Index { object, index } => {
                let obj = self.eval_expr(object)?;
                let idx = self.eval_expr(index)?;
                self.get_index(&obj, &idx, expr.span)
            }
            ExprKind::Call { callee, args } => {
                let mut eval_args = Vec::with_capacity(args.len());
                for a in args {
                    eval_args.push(self.eval_expr(a)?);
                }
                match &callee.kind {
                    ExprKind::Member { object, property } => {
                        if matches!(property.as_str(), "push" | "pop")
                            && let ExprKind::Ident(var_name) = &object.kind
                            && let JsflValue::Array(mut items) =
                                self.get_var(var_name, expr.span)?
                        {
                            self.step(expr.span)?;
                            if property == "push" {
                                self.alloc_heap(eval_args.len(), expr.span)?;
                                items.extend(eval_args);
                                let new_len = items.len() as f64;
                                self.set_var(var_name, JsflValue::Array(items));
                                return Ok(JsflValue::Number(new_len));
                            }
                            let popped = items.pop().unwrap_or(JsflValue::Undefined);
                            self.set_var(var_name, JsflValue::Array(items));
                            return Ok(popped);
                        }
                        let recv = self.eval_expr(object)?;
                        self.call_method(&recv, property, &eval_args, expr.span)
                    }
                    ExprKind::Ident(func_name) => {
                        self.call_global_or_user(func_name, &eval_args, expr.span)
                    }
                    _ => Err(self.err(expr.span, "Expression is not callable.")),
                }
            }
            ExprKind::Unary { op, expr: inner } => {
                if matches!(op, UnaryOp::Typeof)
                    && let ExprKind::Ident(name) = &inner.kind
                {
                    let ty = match self.get_var(name, expr.span) {
                        Ok(v) => Self::typeof_str(&v),
                        Err(_) => "undefined",
                    };
                    return Ok(JsflValue::String(ty.to_owned()));
                }
                let val = self.eval_expr(inner)?;
                match op {
                    UnaryOp::Not => Ok(JsflValue::Bool(!val.is_truthy())),
                    UnaryOp::Neg => Ok(JsflValue::Number(-val.as_number().unwrap_or(f64::NAN))),
                    UnaryOp::Pos => Ok(JsflValue::Number(val.as_number().unwrap_or(f64::NAN))),
                    UnaryOp::Typeof => Ok(JsflValue::String(Self::typeof_str(&val).to_owned())),
                }
            }
            ExprKind::Update {
                target,
                increment,
                prefix,
            } => self.eval_update(target, *increment, *prefix, expr.span),
            ExprKind::Binary { op, left, right } => self.eval_binary(*op, left, right, expr.span),
            ExprKind::Assign { op, target, value } => {
                self.eval_assign(*op, target, value, expr.span)
            }
            ExprKind::Conditional {
                cond,
                then_expr,
                else_expr,
            } => {
                let c = self.eval_expr(cond)?;
                if c.is_truthy() {
                    self.eval_expr(then_expr)
                } else {
                    self.eval_expr(else_expr)
                }
            }
        }
    }

    fn typeof_str(val: &JsflValue) -> &'static str {
        match val {
            JsflValue::Undefined => "undefined",
            JsflValue::Bool(_) => "boolean",
            JsflValue::Number(_) => "number",
            JsflValue::String(_) => "string",
            _ => "object",
        }
    }

    fn eval_binary(
        &mut self,
        op: BinaryOp,
        left: &Expr,
        right: &Expr,
        _span: Span,
    ) -> Result<JsflValue, JsflDiagnostic> {
        if op == BinaryOp::And {
            let l = self.eval_expr(left)?;
            if !l.is_truthy() {
                return Ok(l);
            }
            return self.eval_expr(right);
        }
        if op == BinaryOp::Or {
            let l = self.eval_expr(left)?;
            if l.is_truthy() {
                return Ok(l);
            }
            return self.eval_expr(right);
        }
        let l = self.eval_expr(left)?;
        let r = self.eval_expr(right)?;
        match op {
            BinaryOp::Add => {
                if matches!(l, JsflValue::String(_)) || matches!(r, JsflValue::String(_)) {
                    Ok(JsflValue::String(format!(
                        "{}{}",
                        l.to_display_string(),
                        r.to_display_string()
                    )))
                } else {
                    Ok(JsflValue::Number(
                        l.as_number().unwrap_or(f64::NAN) + r.as_number().unwrap_or(f64::NAN),
                    ))
                }
            }
            BinaryOp::Sub => Ok(JsflValue::Number(
                l.as_number().unwrap_or(f64::NAN) - r.as_number().unwrap_or(f64::NAN),
            )),
            BinaryOp::Mul => Ok(JsflValue::Number(
                l.as_number().unwrap_or(f64::NAN) * r.as_number().unwrap_or(f64::NAN),
            )),
            BinaryOp::Div => Ok(JsflValue::Number(
                l.as_number().unwrap_or(f64::NAN) / r.as_number().unwrap_or(f64::NAN),
            )),
            BinaryOp::Rem => Ok(JsflValue::Number(
                l.as_number().unwrap_or(f64::NAN) % r.as_number().unwrap_or(f64::NAN),
            )),
            BinaryOp::Eq => Ok(JsflValue::Bool(Self::abstract_equal(&l, &r))),
            BinaryOp::StrictEq => Ok(JsflValue::Bool(Self::strict_equal(&l, &r))),
            BinaryOp::Ne => Ok(JsflValue::Bool(!Self::abstract_equal(&l, &r))),
            BinaryOp::StrictNe => Ok(JsflValue::Bool(!Self::strict_equal(&l, &r))),
            BinaryOp::Lt => Ok(JsflValue::Bool(match (&l, &r) {
                (JsflValue::String(ls), JsflValue::String(rs)) => {
                    ls.encode_utf16().lt(rs.encode_utf16())
                }
                _ => l.as_number().unwrap_or(f64::NAN) < r.as_number().unwrap_or(f64::NAN),
            })),
            BinaryOp::Le => Ok(JsflValue::Bool(match (&l, &r) {
                (JsflValue::String(ls), JsflValue::String(rs)) => {
                    ls.encode_utf16().le(rs.encode_utf16())
                }
                _ => l.as_number().unwrap_or(f64::NAN) <= r.as_number().unwrap_or(f64::NAN),
            })),
            BinaryOp::Gt => Ok(JsflValue::Bool(match (&l, &r) {
                (JsflValue::String(ls), JsflValue::String(rs)) => {
                    ls.encode_utf16().gt(rs.encode_utf16())
                }
                _ => l.as_number().unwrap_or(f64::NAN) > r.as_number().unwrap_or(f64::NAN),
            })),
            BinaryOp::Ge => Ok(JsflValue::Bool(match (&l, &r) {
                (JsflValue::String(ls), JsflValue::String(rs)) => {
                    ls.encode_utf16().ge(rs.encode_utf16())
                }
                _ => l.as_number().unwrap_or(f64::NAN) >= r.as_number().unwrap_or(f64::NAN),
            })),
            BinaryOp::And | BinaryOp::Or => unreachable!(),
        }
    }

    fn strict_equal(a: &JsflValue, b: &JsflValue) -> bool {
        match (a, b) {
            (JsflValue::Undefined, JsflValue::Undefined) | (JsflValue::Null, JsflValue::Null) => {
                true
            }
            (JsflValue::Bool(x), JsflValue::Bool(y)) => x == y,
            (JsflValue::Number(x), JsflValue::Number(y)) => x == y,
            (JsflValue::String(x), JsflValue::String(y)) => x == y,
            (JsflValue::Array(x), JsflValue::Array(y)) => {
                x.len() == y.len()
                    && x.iter()
                        .zip(y.iter())
                        .all(|(lx, ry)| Self::strict_equal(lx, ry))
            }
            (JsflValue::Object(x), JsflValue::Object(y)) => {
                x.len() == y.len()
                    && x.iter()
                        .all(|(k, lv)| y.get(k).is_some_and(|rv| Self::strict_equal(lv, rv)))
            }
            (JsflValue::Doc(x), JsflValue::Doc(y))
            | (JsflValue::Library(x), JsflValue::Library(y)) => x == y,
            (JsflValue::Timeline(x), JsflValue::Timeline(y)) => x == y,
            (JsflValue::Layer(x), JsflValue::Layer(y))
            | (JsflValue::LayerFrames(x), JsflValue::LayerFrames(y)) => x == y,
            (JsflValue::Frame(x), JsflValue::Frame(y)) => x == y,
            (JsflValue::Item(x), JsflValue::Item(y)) => x == y,
            (JsflValue::Element(x), JsflValue::Element(y)) => x == y,
            (JsflValue::FlGlobal, JsflValue::FlGlobal)
            | (JsflValue::OutputPanel, JsflValue::OutputPanel)
            | (JsflValue::FlFile, JsflValue::FlFile) => true,
            _ => false,
        }
    }

    fn abstract_equal(a: &JsflValue, b: &JsflValue) -> bool {
        match (a, b) {
            (JsflValue::Undefined, JsflValue::Undefined)
            | (JsflValue::Null, JsflValue::Null)
            | (JsflValue::Null, JsflValue::Undefined)
            | (JsflValue::Undefined, JsflValue::Null) => true,
            (JsflValue::Number(x), JsflValue::Number(y)) => x == y,
            (JsflValue::String(x), JsflValue::String(y)) => x == y,
            (JsflValue::Bool(x), JsflValue::Bool(y)) => x == y,
            (JsflValue::Number(x), JsflValue::String(_)) => b.as_number().is_some_and(|y| *x == y),
            (JsflValue::String(_), JsflValue::Number(y)) => a.as_number().is_some_and(|x| x == *y),
            (JsflValue::Bool(flag), other) => {
                Self::abstract_equal(&JsflValue::Number(if *flag { 1.0 } else { 0.0 }), other)
            }
            (other, JsflValue::Bool(flag)) => {
                Self::abstract_equal(other, &JsflValue::Number(if *flag { 1.0 } else { 0.0 }))
            }
            _ => Self::strict_equal(a, b),
        }
    }
}

impl<'a> JsflVm<'a> {
    fn eval_assign(
        &mut self,
        op: AssignOp,
        target: &Expr,
        value_expr: &Expr,
        span: Span,
    ) -> Result<JsflValue, JsflDiagnostic> {
        let rhs = self.eval_expr(value_expr)?;
        match &target.kind {
            ExprKind::Ident(name) => {
                let final_val = if op == AssignOp::Assign {
                    rhs
                } else {
                    let cur = self.get_var(name, span)?;
                    self.apply_assign_op(op, &cur, &rhs)
                };
                self.set_var(name, final_val.clone());
                Ok(final_val)
            }
            ExprKind::Member { object, property } => {
                let recv = self.eval_expr(object)?;
                let final_val = if op == AssignOp::Assign {
                    rhs
                } else {
                    let cur = self.get_property(&recv, property, span)?;
                    self.apply_assign_op(op, &cur, &rhs)
                };
                if let ExprKind::Ident(var_name) = &object.kind
                    && let JsflValue::Object(mut map) = recv
                {
                    map.insert(property.clone(), final_val.clone());
                    self.set_var(var_name, JsflValue::Object(map));
                    return Ok(final_val);
                }
                self.set_property(&recv, property, final_val.clone(), span)?;
                Ok(final_val)
            }
            ExprKind::Index { object, index } => {
                let recv = self.eval_expr(object)?;
                let idx = self.eval_expr(index)?;
                let final_val = if op == AssignOp::Assign {
                    rhs
                } else {
                    let cur = self.get_index(&recv, &idx, span)?;
                    self.apply_assign_op(op, &cur, &rhs)
                };
                if let ExprKind::Ident(var_name) = &object.kind {
                    match (recv, &idx) {
                        (JsflValue::Array(mut arr), JsflValue::Number(n)) if *n >= 0.0 => {
                            let i = *n as usize;
                            if i >= arr.len() {
                                self.alloc_heap(i + 1 - arr.len(), span)?;
                                arr.resize(i + 1, JsflValue::Undefined);
                            }
                            arr[i] = final_val.clone();
                            self.set_var(var_name, JsflValue::Array(arr));
                            return Ok(final_val);
                        }
                        (JsflValue::Object(mut map), _) => {
                            map.insert(idx.to_display_string(), final_val.clone());
                            self.set_var(var_name, JsflValue::Object(map));
                            return Ok(final_val);
                        }
                        _ => {}
                    }
                } else if let ExprKind::Member {
                    object: inner_obj,
                    property,
                } = &object.kind
                    && let ExprKind::Ident(var_name) = &inner_obj.kind
                    && let Ok(JsflValue::Object(mut parent_map)) = self.get_var(var_name, span)
                    && let (JsflValue::Array(mut arr), JsflValue::Number(n)) = (recv, &idx)
                    && *n >= 0.0
                {
                    let i = *n as usize;
                    if i >= arr.len() {
                        self.alloc_heap(i + 1 - arr.len(), span)?;
                        arr.resize(i + 1, JsflValue::Undefined);
                    }
                    arr[i] = final_val.clone();
                    parent_map.insert(property.clone(), JsflValue::Array(arr));
                    self.set_var(var_name, JsflValue::Object(parent_map));
                    return Ok(final_val);
                }
                Err(self.err(span, "Invalid index assignment target."))
            }
            _ => Err(self.err(span, "Invalid assignment left-hand side.")),
        }
    }

    fn apply_assign_op(&self, op: AssignOp, cur: &JsflValue, rhs: &JsflValue) -> JsflValue {
        match op {
            AssignOp::Assign => rhs.clone(),
            AssignOp::AddAssign => {
                if matches!(cur, JsflValue::String(_)) || matches!(rhs, JsflValue::String(_)) {
                    JsflValue::String(format!(
                        "{}{}",
                        cur.to_display_string(),
                        rhs.to_display_string()
                    ))
                } else {
                    JsflValue::Number(
                        cur.as_number().unwrap_or(f64::NAN) + rhs.as_number().unwrap_or(f64::NAN),
                    )
                }
            }
            AssignOp::SubAssign => JsflValue::Number(
                cur.as_number().unwrap_or(f64::NAN) - rhs.as_number().unwrap_or(f64::NAN),
            ),
            AssignOp::MulAssign => JsflValue::Number(
                cur.as_number().unwrap_or(f64::NAN) * rhs.as_number().unwrap_or(f64::NAN),
            ),
            AssignOp::DivAssign => JsflValue::Number(
                cur.as_number().unwrap_or(f64::NAN) / rhs.as_number().unwrap_or(f64::NAN),
            ),
        }
    }

    fn eval_update(
        &mut self,
        target: &Expr,
        increment: bool,
        prefix: bool,
        span: Span,
    ) -> Result<JsflValue, JsflDiagnostic> {
        let delta = if increment { 1.0 } else { -1.0 };
        match &target.kind {
            ExprKind::Ident(name) => {
                let old = self.get_var(name, span)?.as_number().unwrap_or(f64::NAN);
                let new_val = old + delta;
                self.set_var(name, JsflValue::Number(new_val));
                Ok(JsflValue::Number(if prefix { new_val } else { old }))
            }
            ExprKind::Member { object, property } => {
                let recv = self.eval_expr(object)?;
                let old = self
                    .get_property(&recv, property, span)?
                    .as_number()
                    .unwrap_or(f64::NAN);
                let new_val = old + delta;
                self.set_property(&recv, property, JsflValue::Number(new_val), span)?;
                Ok(JsflValue::Number(if prefix { new_val } else { old }))
            }
            _ => Err(self.err(span, "Invalid update expression target.")),
        }
    }

    fn call_global_or_user(
        &mut self,
        func_name: &str,
        args: &[JsflValue],
        span: Span,
    ) -> Result<JsflValue, JsflDiagnostic> {
        match func_name {
            "parseInt" => {
                let s = args
                    .first()
                    .map(JsflValue::to_display_string)
                    .unwrap_or_default();
                let raw_radix = args.get(1).and_then(JsflValue::as_number).map(|n| n as i64);
                if let Some(r) = raw_radix
                    && r != 0
                    && !(2..=36).contains(&r)
                {
                    return Ok(JsflValue::Number(f64::NAN));
                }
                let trimmed = s.trim_start();
                let (sign, rest) = if let Some(after) = trimmed.strip_prefix('-') {
                    (-1.0, after)
                } else if let Some(after) = trimmed.strip_prefix('+') {
                    (1.0, after)
                } else {
                    (1.0, trimmed)
                };
                let (radix, body) = match raw_radix.unwrap_or(0) {
                    0 => {
                        if let Some(hex) =
                            rest.strip_prefix("0x").or_else(|| rest.strip_prefix("0X"))
                        {
                            (16u32, hex)
                        } else {
                            (10u32, rest)
                        }
                    }
                    16 => (
                        16u32,
                        rest.strip_prefix("0x")
                            .or_else(|| rest.strip_prefix("0X"))
                            .unwrap_or(rest),
                    ),
                    r => (r as u32, rest),
                };
                let prefix_len = body
                    .char_indices()
                    .take_while(|(_, c)| c.is_digit(radix))
                    .map(|(idx, c)| idx + c.len_utf8())
                    .last()
                    .unwrap_or(0);
                if prefix_len == 0 {
                    return Ok(JsflValue::Number(f64::NAN));
                }
                let mut acc = 0.0_f64;
                for ch in body[..prefix_len].chars() {
                    acc = acc * f64::from(radix) + f64::from(ch.to_digit(radix).unwrap_or(0));
                }
                return Ok(JsflValue::Number(sign * acc));
            }
            "parseFloat" => {
                let s = args
                    .first()
                    .map(JsflValue::to_display_string)
                    .unwrap_or_default();
                let trimmed = s.trim_start();
                let val = if trimmed.is_empty() {
                    f64::NAN
                } else {
                    trimmed.parse::<f64>().unwrap_or_else(|_| {
                        let mut end = 0usize;
                        let bytes = trimmed.as_bytes();
                        if end < bytes.len() && (bytes[end] == b'+' || bytes[end] == b'-') {
                            end += 1;
                        }
                        let mut saw_dot = false;
                        while end < bytes.len() {
                            if bytes[end].is_ascii_digit() {
                                end += 1;
                            } else if bytes[end] == b'.' && !saw_dot {
                                saw_dot = true;
                                end += 1;
                            } else {
                                break;
                            }
                        }
                        trimmed[..end].parse::<f64>().unwrap_or(f64::NAN)
                    })
                };
                return Ok(JsflValue::Number(val));
            }
            "Number" => {
                let val = match args.first() {
                    None => 0.0,
                    Some(v) => v.as_number().unwrap_or(f64::NAN),
                };
                return Ok(JsflValue::Number(val));
            }
            "String" => {
                let s = args
                    .first()
                    .map(JsflValue::to_display_string)
                    .unwrap_or_default();
                return Ok(JsflValue::String(s));
            }
            "Boolean" => {
                let b = args.first().is_some_and(JsflValue::is_truthy);
                return Ok(JsflValue::Bool(b));
            }
            "Array" => {
                return Ok(JsflValue::Array(args.to_vec()));
            }
            "Object" => {
                return Ok(JsflValue::Object(BTreeMap::new()));
            }
            "MMExecute" => {
                return Err(self.err(
                    span,
                    "Unsupported JSFL function 'MMExecute': Flash panel ActionScript bridging is outside the NF2 sandbox.",
                ));
            }
            _ => {}
        }

        let Some(user_fn) = self.functions.get(func_name).cloned() else {
            return Err(self.err(span, format!("TypeError: '{func_name}' is not a function.")));
        };
        if self.call_depth >= self.sandbox.limits.max_call_depth {
            return Err(self.err(
                span,
                format!(
                    "JSFL execution exceeded call depth limit ({}).",
                    self.sandbox.limits.max_call_depth
                ),
            ));
        }
        self.call_depth += 1;
        let mut frame = HashMap::new();
        for (i, param) in user_fn.params.iter().enumerate() {
            frame.insert(
                param.clone(),
                args.get(i).cloned().unwrap_or(JsflValue::Undefined),
            );
        }
        self.scopes.push(frame);
        let result = match self.exec_block(&user_fn.body) {
            Ok(Flow::Return(v)) => Ok(v),
            Ok(_) => Ok(JsflValue::Undefined),
            Err(e) => Err(e),
        };
        self.scopes.pop();
        self.call_depth -= 1;
        result
    }

    // -----------------------------------------------------------------------
    // Handle Resolution & Stale-Handle Guards
    // -----------------------------------------------------------------------

    fn ensure_doc(&self, doc: DocHandle, span: Span) -> Result<(), JsflDiagnostic> {
        if doc.0 != 0 {
            return Err(self.err(
                span,
                format!("Stale or closed Document handle DocHandle({}).", doc.0),
            ));
        }
        Ok(())
    }

    fn symbol_ref(&self, sym_id: &str, span: Span) -> Result<&Symbol, JsflDiagnostic> {
        self.project
            .symbol(sym_id)
            .ok_or_else(|| self.err(span, format!("Stale symbol/timeline handle '{sym_id}'.")))
    }

    fn symbol_mut(&mut self, sym_id: &str, span: Span) -> Result<&mut Symbol, JsflDiagnostic> {
        let err = self.err(span, format!("Stale symbol/timeline handle '{sym_id}'."));
        self.project.symbol_mut(sym_id).ok_or(err)
    }

    fn resolve_layer(&self, h: &LayerHandle, span: Span) -> Result<&Layer, JsflDiagnostic> {
        self.ensure_doc(h.doc, span)?;
        let sym = self.symbol_ref(&h.symbol_id, span)?;
        sym.timeline
            .layers
            .iter()
            .find(|l| l.id == h.layer_id)
            .ok_or_else(|| {
                self.err(
                    span,
                    format!("Stale LayerHandle '{}': layer was deleted.", h.layer_id),
                )
            })
    }

    fn resolve_layer_mut(
        &mut self,
        h: &LayerHandle,
        span: Span,
    ) -> Result<&mut Layer, JsflDiagnostic> {
        self.ensure_doc(h.doc, span)?;
        let err = self.err(
            span,
            format!("Stale LayerHandle '{}': layer was deleted.", h.layer_id),
        );
        let sym = self.symbol_mut(&h.symbol_id, span)?;
        sym.timeline
            .layers
            .iter_mut()
            .find(|l| l.id == h.layer_id)
            .ok_or(err)
    }

    fn resolve_frame_keyframe(
        &self,
        h: &FrameHandle,
        span: Span,
    ) -> Result<(&Layer, &Keyframe, u32), JsflDiagnostic> {
        self.ensure_doc(h.doc, span)?;
        let sym = self.symbol_ref(&h.symbol_id, span)?;
        if h.frame >= sym.timeline.frame_count {
            return Err(self.err(
                span,
                format!(
                    "Stale FrameHandle '{}:{}': frame is outside timeline (frame_count={}).",
                    h.layer_id, h.frame, sym.timeline.frame_count
                ),
            ));
        }
        let layer = sym
            .timeline
            .layers
            .iter()
            .find(|l| l.id == h.layer_id)
            .ok_or_else(|| {
                self.err(
                    span,
                    format!("Stale FrameHandle: layer '{}' was deleted.", h.layer_id),
                )
            })?;
        let split = layer.keyframes.partition_point(|k| k.frame <= h.frame);
        let kf = split
            .checked_sub(1)
            .and_then(|idx| layer.keyframes.get(idx))
            .ok_or_else(|| {
                self.err(
                    span,
                    format!(
                        "Stale FrameHandle '{}:{}': no keyframe span.",
                        h.layer_id, h.frame
                    ),
                )
            })?;
        let next_start = layer
            .keyframes
            .get(split)
            .map_or(sym.timeline.frame_count, |k| k.frame);
        let duration = next_start.saturating_sub(kf.frame).max(1);
        Ok((layer, kf, duration))
    }

    fn resolve_element(&self, h: &ElementHandle, span: Span) -> Result<&Element, JsflDiagnostic> {
        self.ensure_doc(h.doc, span)?;
        let sym = self.symbol_ref(&h.symbol_id, span)?;
        let layer = sym
            .timeline
            .layers
            .iter()
            .find(|l| l.id == h.layer_id)
            .ok_or_else(|| {
                self.err(
                    span,
                    format!("Stale ElementHandle '{}': layer was deleted.", h.element_id),
                )
            })?;
        let kf = layer
            .keyframes
            .iter()
            .find(|k| k.frame == h.keyframe)
            .or_else(|| layer.key_at(h.keyframe))
            .ok_or_else(|| {
                self.err(
                    span,
                    format!(
                        "Stale ElementHandle '{}': keyframe {} was deleted.",
                        h.element_id, h.keyframe
                    ),
                )
            })?;
        kf.elements
            .iter()
            .find(|e| e.id == h.element_id)
            .ok_or_else(|| {
                self.err(
                    span,
                    format!(
                        "Stale ElementHandle '{}': element no longer exists.",
                        h.element_id
                    ),
                )
            })
    }

    fn resolve_element_mut(
        &mut self,
        h: &ElementHandle,
        span: Span,
    ) -> Result<&mut Element, JsflDiagnostic> {
        self.ensure_doc(h.doc, span)?;
        let err_layer = self.err(
            span,
            format!("Stale ElementHandle '{}': layer was deleted.", h.element_id),
        );
        let err_kf = self.err(
            span,
            format!(
                "Stale ElementHandle '{}': keyframe {} was deleted.",
                h.element_id, h.keyframe
            ),
        );
        let err_el = self.err(
            span,
            format!(
                "Stale ElementHandle '{}': element no longer exists.",
                h.element_id
            ),
        );
        let sym = self.symbol_mut(&h.symbol_id, span)?;
        let layer = sym
            .timeline
            .layers
            .iter_mut()
            .find(|l| l.id == h.layer_id)
            .ok_or(err_layer)?;
        let kf_idx = layer
            .keyframes
            .iter()
            .position(|k| k.frame == h.keyframe)
            .or_else(|| {
                layer
                    .keyframes
                    .iter()
                    .enumerate()
                    .filter(|(_, k)| k.frame <= h.keyframe)
                    .max_by_key(|(_, k)| k.frame)
                    .map(|(idx, _)| idx)
            })
            .ok_or(err_kf)?;
        layer.keyframes[kf_idx]
            .elements
            .iter_mut()
            .find(|e| e.id == h.element_id)
            .ok_or(err_el)
    }

    fn get_index(
        &mut self,
        obj: &JsflValue,
        idx: &JsflValue,
        span: Span,
    ) -> Result<JsflValue, JsflDiagnostic> {
        match obj {
            JsflValue::Array(items) => {
                if let JsflValue::String(s) = idx
                    && s == "length"
                {
                    return Ok(JsflValue::Number(items.len() as f64));
                }
                let Some(n) = idx.as_number() else {
                    return Ok(JsflValue::Undefined);
                };
                if !n.is_finite() || n < 0.0 || n.fract() != 0.0 {
                    return Ok(JsflValue::Undefined);
                }
                Ok(items
                    .get(n as usize)
                    .cloned()
                    .unwrap_or(JsflValue::Undefined))
            }
            JsflValue::LayerFrames(lh) => {
                if let JsflValue::String(s) = idx
                    && s == "length"
                {
                    return self.get_property(obj, "length", span);
                }
                let _ = self.resolve_layer(lh, span)?;
                let fc = self.symbol_ref(&lh.symbol_id, span)?.timeline.frame_count;
                let Some(n) = idx.as_number() else {
                    return Ok(JsflValue::Undefined);
                };
                if !n.is_finite() || n < 0.0 || n.fract() != 0.0 || n >= f64::from(fc) {
                    return Ok(JsflValue::Undefined);
                }
                Ok(JsflValue::Frame(FrameHandle {
                    doc: lh.doc,
                    symbol_id: lh.symbol_id.clone(),
                    layer_id: lh.layer_id.clone(),
                    frame: n as u32,
                }))
            }
            JsflValue::String(s) => {
                if let JsflValue::String(prop) = idx
                    && prop == "length"
                {
                    return self.get_property(obj, "length", span);
                }
                let Some(n) = idx.as_number() else {
                    return Ok(JsflValue::Undefined);
                };
                if !n.is_finite() || n < 0.0 || n.fract() != 0.0 {
                    return Ok(JsflValue::Undefined);
                }
                let target = n as usize;
                let Some(unit) = s.encode_utf16().nth(target) else {
                    return Ok(JsflValue::Undefined);
                };
                Ok(JsflValue::String(String::from_utf16_lossy(&[unit])))
            }
            JsflValue::Object(map) => {
                let k = idx.to_display_string();
                Ok(map.get(&k).cloned().unwrap_or(JsflValue::Undefined))
            }
            _ => {
                let prop = idx.to_display_string();
                self.get_property(obj, &prop, span)
            }
        }
    }
}

fn js_to_int_or_inf(n: f64) -> isize {
    if n.is_nan() || n == 0.0 {
        0
    } else if n == f64::INFINITY || n >= (isize::MAX as f64) {
        isize::MAX
    } else if n == f64::NEG_INFINITY || n <= (isize::MIN as f64) {
        isize::MIN
    } else {
        n.trunc() as isize
    }
}

impl<'a> JsflVm<'a> {
    fn call_method(
        &mut self,
        recv: &JsflValue,
        method: &str,
        args: &[JsflValue],
        span: Span,
    ) -> Result<JsflValue, JsflDiagnostic> {
        self.step(span)?;
        match recv {
            JsflValue::FlGlobal => self.call_fl_method(method, args, span),
            JsflValue::OutputPanel => match method {
                "trace" => {
                    let msg = args
                        .iter()
                        .map(JsflValue::to_display_string)
                        .collect::<Vec<_>>()
                        .join(" ");
                    self.push_trace(msg, span)?;
                    Ok(JsflValue::Undefined)
                }
                "clear" => {
                    self.output_lines.clear();
                    Ok(JsflValue::Undefined)
                }
                _ => Err(self.err(
                    span,
                    format!("Unsupported outputPanel method 'fl.outputPanel.{method}'."),
                )),
            },
            JsflValue::FlFile => self.call_flfile_method(method, args, span),
            JsflValue::Doc(doc) => self.call_doc_method(*doc, method, args, span),
            JsflValue::Timeline(tl) => self.call_timeline_method(tl.clone(), method, args, span),
            JsflValue::Library(doc) => self.call_library_method(*doc, method, args, span),
            JsflValue::Element(eh) => self.call_element_method(eh.clone(), method, args, span),
            JsflValue::String(s) => match method {
                "toLowerCase" => Ok(JsflValue::String(s.to_lowercase())),
                "toUpperCase" => Ok(JsflValue::String(s.to_uppercase())),
                "trim" => Ok(JsflValue::String(s.trim().to_owned())),
                "charAt" => {
                    let pos = args
                        .first()
                        .and_then(JsflValue::as_number)
                        .map(js_to_int_or_inf)
                        .unwrap_or(0);
                    if pos < 0 {
                        return Ok(JsflValue::String(String::new()));
                    }
                    let out = s
                        .encode_utf16()
                        .nth(pos as usize)
                        .map(|u| String::from_utf16_lossy(&[u]))
                        .unwrap_or_default();
                    Ok(JsflValue::String(out))
                }
                "charCodeAt" => {
                    let pos = args
                        .first()
                        .and_then(JsflValue::as_number)
                        .map(js_to_int_or_inf)
                        .unwrap_or(0);
                    if pos < 0 {
                        return Ok(JsflValue::Number(f64::NAN));
                    }
                    let code = s
                        .encode_utf16()
                        .nth(pos as usize)
                        .map_or(f64::NAN, f64::from);
                    Ok(JsflValue::Number(code))
                }
                "substring" => {
                    let units: Vec<u16> = s.encode_utf16().collect();
                    let len = units.len() as isize;
                    let raw_start = args
                        .first()
                        .and_then(JsflValue::as_number)
                        .map(js_to_int_or_inf)
                        .unwrap_or(0)
                        .clamp(0, len) as usize;
                    let raw_end = match args.get(1) {
                        None | Some(JsflValue::Undefined) => units.len(),
                        Some(v) => v
                            .as_number()
                            .map(js_to_int_or_inf)
                            .unwrap_or(0)
                            .clamp(0, len) as usize,
                    };
                    let (a, b) = if raw_start <= raw_end {
                        (raw_start, raw_end)
                    } else {
                        (raw_end, raw_start)
                    };
                    Ok(JsflValue::String(String::from_utf16_lossy(&units[a..b])))
                }
                "slice" => {
                    let units: Vec<u16> = s.encode_utf16().collect();
                    let len = units.len() as isize;
                    let map_idx = |raw: isize| -> usize {
                        if raw < 0 {
                            (len + raw).max(0) as usize
                        } else {
                            raw.min(len) as usize
                        }
                    };
                    let a = map_idx(
                        args.first()
                            .and_then(JsflValue::as_number)
                            .map(js_to_int_or_inf)
                            .unwrap_or(0),
                    );
                    let b = match args.get(1) {
                        None | Some(JsflValue::Undefined) => units.len(),
                        Some(v) => map_idx(v.as_number().map(js_to_int_or_inf).unwrap_or(0)),
                    };
                    if a >= b {
                        Ok(JsflValue::String(String::new()))
                    } else {
                        Ok(JsflValue::String(String::from_utf16_lossy(&units[a..b])))
                    }
                }
                "substr" => {
                    let units: Vec<u16> = s.encode_utf16().collect();
                    let len = units.len() as isize;
                    let raw_start = args
                        .first()
                        .and_then(JsflValue::as_number)
                        .map(js_to_int_or_inf)
                        .unwrap_or(0);
                    let start = if raw_start < 0 {
                        (len + raw_start).max(0) as usize
                    } else {
                        raw_start.min(len) as usize
                    };
                    let count = match args.get(1) {
                        None | Some(JsflValue::Undefined) => units.len().saturating_sub(start),
                        Some(v) => v.as_number().map(js_to_int_or_inf).unwrap_or(0).max(0) as usize,
                    };
                    let end = start.saturating_add(count).min(units.len());
                    Ok(JsflValue::String(String::from_utf16_lossy(
                        &units[start..end],
                    )))
                }
                "indexOf" => {
                    let needle = args
                        .first()
                        .map(JsflValue::to_display_string)
                        .unwrap_or_default();
                    let hay_units: Vec<u16> = s.encode_utf16().collect();
                    let needle_units: Vec<u16> = needle.encode_utf16().collect();
                    let from = args
                        .get(1)
                        .and_then(JsflValue::as_number)
                        .map(js_to_int_or_inf)
                        .unwrap_or(0)
                        .max(0) as usize;
                    let found = if needle_units.is_empty() {
                        Some(from.min(hay_units.len()) as i64)
                    } else if from > hay_units.len() || needle_units.len() > hay_units.len() - from
                    {
                        None
                    } else {
                        hay_units[from..]
                            .windows(needle_units.len())
                            .position(|w| w == needle_units.as_slice())
                            .map(|off| (from + off) as i64)
                    };
                    Ok(JsflValue::Number(found.unwrap_or(-1) as f64))
                }
                "split" => {
                    let Some(sep_val) = args.first() else {
                        return Ok(JsflValue::Array(vec![JsflValue::String(s.clone())]));
                    };
                    if matches!(sep_val, JsflValue::Undefined) {
                        return Ok(JsflValue::Array(vec![JsflValue::String(s.clone())]));
                    }
                    let sep = sep_val.to_display_string();
                    let parts: Vec<JsflValue> = if sep.is_empty() {
                        s.encode_utf16()
                            .map(|u| JsflValue::String(String::from_utf16_lossy(&[u])))
                            .collect()
                    } else {
                        s.split(&sep)
                            .map(|p| JsflValue::String(p.to_owned()))
                            .collect()
                    };
                    self.alloc_heap(parts.len() + 1, span)?;
                    Ok(JsflValue::Array(parts))
                }
                "replace" => {
                    let from = args
                        .first()
                        .map(JsflValue::to_display_string)
                        .unwrap_or_default();
                    let to = args
                        .get(1)
                        .map(JsflValue::to_display_string)
                        .unwrap_or_default();
                    Ok(JsflValue::String(s.replacen(&from, &to, 1)))
                }
                _ => Err(self.err(span, format!("Unsupported String method '{method}'."))),
            },
            JsflValue::LayerFrames(lh) => match method {
                "indexOf" => {
                    let _ = self.resolve_layer(lh, span)?;
                    let fc = self.symbol_ref(&lh.symbol_id, span)?.timeline.frame_count;
                    let pos = match args.first() {
                        Some(JsflValue::Frame(fh))
                            if fh.doc == lh.doc
                                && fh.symbol_id == lh.symbol_id
                                && fh.layer_id == lh.layer_id
                                && fh.frame < fc =>
                        {
                            fh.frame as i64
                        }
                        _ => -1,
                    };
                    Ok(JsflValue::Number(pos as f64))
                }
                _ => Err(self.err(span, format!("Unsupported Array method '{method}'."))),
            },
            JsflValue::Array(items) => match method {
                "join" => {
                    let sep = args
                        .first()
                        .map(JsflValue::to_display_string)
                        .unwrap_or_else(|| ",".to_owned());
                    let joined = items
                        .iter()
                        .map(JsflValue::to_display_string)
                        .collect::<Vec<_>>()
                        .join(&sep);
                    Ok(JsflValue::String(joined))
                }
                "indexOf" => {
                    let target = args.first().cloned().unwrap_or(JsflValue::Undefined);
                    let pos = items
                        .iter()
                        .position(|item| Self::strict_equal(item, &target))
                        .map(|i| i as i64)
                        .unwrap_or(-1);
                    Ok(JsflValue::Number(pos as f64))
                }
                _ => Err(self.err(span, format!("Unsupported Array method '{method}'."))),
            },
            _ => Err(self.err(
                span,
                format!(
                    "Unsupported method '{method}' on {}.",
                    recv.to_display_string()
                ),
            )),
        }
    }
}
