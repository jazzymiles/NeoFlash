use crate::evaluate::{DisplayPatch, Evaluation, EvaluationPurpose, Node, snapshot};
use crate::runtime_graph::{AuthoredLeafKind, AuthoredPlacement};
use crate::runtime_lifecycle::LifecycleScope;
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet, VecDeque};

const SCRIPT_BUDGET: usize = 4096;

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptEvent {
    Load,
    Click,
    EnterFrame,
    Frame(u32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ScriptDispatch {
    pub target_path: Vec<Id>,
    pub target_lifetime: u64,
    pub event: ScriptEvent,
    pub script: Script,
    /// Frame visit or, for display-host Load registrations, the revision of
    /// an updated AS1/AS2 wrapper set. Initial Load always uses zero.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub visit_id: u64,
}

#[derive(Clone, Copy, Debug)]
pub enum PlaybackCommand {
    Play,
    Stop,
    GotoAndPlay(u32),
    GotoAndStop(u32),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccessibleNode {
    pub instance_path: Vec<Id>,
    pub lifetime_id: String,
    pub accessibility: Accessibility,
}

/// Active placement metadata, including invisible content. Geometry queries,
/// event receivers and linked classes share these lifetime-stamped identities.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct DisplayNode {
    pub path: Vec<Id>,
    pub lifetime_id: String,
    pub name: String,
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol_id: Option<Id>,
    pub class_name: Option<String>,
    pub transform: Transform,
    pub world: [f64; 6],
    pub visible: bool,
    pub effective_visible: bool,
    pub frame: u32,
    pub total_frames: u32,
    pub independent: bool,
    #[serde(default, skip_serializing_if = "BlendMode::is_normal")]
    pub blend_mode: BlendMode,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cache_as_bitmap: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub filters: Vec<FilterSpec>,
    pub kind: Option<ElementKind>,
}

/// AS3 FrameLabel values use one-based frames. The public constructor also
/// permits arbitrary int values, independently of an authored timeline.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameLabel {
    pub name: String,
    pub frame: i32,
}

impl FrameLabel {
    pub fn new(name: String, frame: i32) -> Self {
        Self { name, frame }
    }
}

/// Read-only metadata for a locally materialized MovieClip timeline. Ordinary
/// clips and documents without scenes expose one unnamed scene. A flattened
/// multi-scene main timeline reports the scene containing the current frame:
/// `labels`, `current_label`, `total_frames` (the scene's numFrames) and
/// `scene_frame` are scoped to that scene with scene-relative one-based
/// frames, while `frames_loaded` covers the whole main timeline. Streamed SWF
/// loading is outside this runtime's timeline model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelineMetadata {
    pub current_label: Option<String>,
    pub current_frame_label: Option<String>,
    pub labels: Vec<FrameLabel>,
    pub frames_loaded: u32,
    pub total_frames: u32,
    pub scene_name: String,
    /// One-based frame inside the current scene (AS3 `currentFrame`).
    pub scene_frame: u32,
    /// All scenes in play order (AS3 `MovieClip.scenes`).
    pub scenes: Vec<SceneMetadata>,
    pub is_playing: bool,
}

#[derive(Clone, Debug)]
pub(crate) struct Clock {
    pub(crate) symbol_id: Id,
    pub(crate) frame: u32,
    pub(crate) playing: bool,
    pub(crate) programmatically_played: bool,
    pub(crate) visit_id: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct SubtreePlaybackSnapshot {
    pub(crate) frame: u32,
    pub(crate) playing: bool,
    pub(crate) programmatically_played: bool,
    pub(crate) sub_clocks: Vec<(Vec<Id>, Clock)>,
    pub(crate) sub_overrides: Vec<(Vec<Id>, DisplayPatch)>,
}

/// Stateful playback. Scripts are queued as source, never evaluated by authoring code.
///
/// Dispatch order: newly placed objects' Load (preorder), entered timeline frame
/// scripts (root first), then object EnterFrame (preorder). Click bubbles from the
/// leaf through its ancestors. These are NeoFlash's defined initial semantics.
pub struct Player {
    pub(crate) graph: crate::runtime_graph::RuntimeGraph,
    source_root: Option<Id>,
    suppressed_content: HashMap<Vec<Id>, Option<Id>>,
    pub(crate) runtime_scripts: VecDeque<RuntimeScriptDispatch>,
    pub(crate) clocks: HashMap<Vec<Id>, Clock>,
    pub(crate) overrides: HashMap<Vec<Id>, DisplayPatch>,
    pub(crate) previous: HashMap<Vec<Id>, Node>,
    lifetimes: HashMap<Vec<Id>, u64>,
    handler_visits: HashMap<Vec<Id>, u64>,
    next_lifetime: u64,
    pub(crate) next_visit_id: u64,
    pub(crate) reset_generation: u64,
    pub(crate) lifecycle_mode: bool,
    pub(crate) lifecycle_stack: Vec<LifecycleScope>,
    pub(crate) lifecycle_steps: usize,
    pub(crate) scripts: VecDeque<ScriptDispatch>,
    playing: bool,
    pub(crate) budget: usize,
    pub(crate) overflowed: bool,
    /// Scene ranges of a flattened multi-scene main timeline; empty is one
    /// unnamed scene. Only the root of a non-nested player uses them.
    scenes: Vec<SceneRange>,
    /// Timeline sound commands for the host and the active stream channels.
    pub(crate) sound: crate::timeline_sound::SoundState,
    /// Temporary sound transform forwarded from a parent player during linked button state transitions.
    pub(crate) pending_button_sound_transform: Option<[f64; 2]>,
    /// Authored timeline-video commands and active decoder channels.
    pub(crate) video: crate::timeline_video::TimelineVideoState,
}

fn skip_as2_ws_and_comments(bytes: &[u8], mut i: usize, allow_semicolons: bool) -> Option<usize> {
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() || (allow_semicolons && b == b';') {
            i += 1;
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
        } else if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
        } else {
            break;
        }
    }
    Some(i)
}

fn skip_balanced_as2_group(bytes: &[u8], start: usize, open: u8, close: u8) -> Option<usize> {
    if start >= bytes.len() || bytes[start] != open {
        return None;
    }
    let mut depth = 0usize;
    let mut i = start;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return None;
            }
            continue;
        }
        if b == open {
            depth += 1;
        } else if b == close {
            depth -= 1;
            if depth == 0 {
                return Some(i + 1);
            }
        }
        i += 1;
    }
    None
}

/// True when `script` is an AS1/AS2 object script composed solely of top-level `on(...) { ... }`
/// and/or `onClipEvent(...) { ... }` event-wrapper blocks (plus comments/whitespace).
///
/// `neoflash-script` compiles those blocks into `__nfDisplay.addLegacyEvent(...)` registration
/// stubs, so `Player` must enqueue them on placement and again if their definitions change, regardless of
/// whether the author or importer stored them under `ObjectEvent::Load`, `ObjectEvent::Click`, or
/// `ObjectEvent::EnterFrame`, and must not re-enqueue them on every click or frame.
pub(crate) fn is_as2_legacy_event_wrapper_script(script: &Script) -> bool {
    if !matches!(
        script.language,
        ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2
    ) {
        return false;
    }
    let bytes = script.source.as_bytes();
    let mut i = 0usize;
    let mut saw_wrapper = false;
    loop {
        let Some(next) = skip_as2_ws_and_comments(bytes, i, true) else {
            return false;
        };
        i = next;
        if i >= bytes.len() {
            return saw_wrapper;
        }
        let kw_len = if bytes[i..].starts_with(b"onClipEvent")
            && bytes
                .get(i + 11)
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_' && *b != b'$')
        {
            11
        } else if bytes[i..].starts_with(b"on")
            && bytes
                .get(i + 2)
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_' && *b != b'$')
        {
            2
        } else {
            return false;
        };
        let Some(paren_pos) = skip_as2_ws_and_comments(bytes, i + kw_len, false) else {
            return false;
        };
        let Some(after_paren) = skip_balanced_as2_group(bytes, paren_pos, b'(', b')') else {
            return false;
        };
        let Some(brace_pos) = skip_as2_ws_and_comments(bytes, after_paren, false) else {
            return false;
        };
        let Some(after_brace) = skip_balanced_as2_group(bytes, brace_pos, b'{', b'}') else {
            return false;
        };
        saw_wrapper = true;
        i = after_brace;
    }
}

pub(crate) fn contains_uncommented_as2_legacy_event_wrapper(script: &Script) -> bool {
    if !matches!(
        script.language,
        ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2
    ) {
        return false;
    }
    let bytes = script.source.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    i = (i + 2).min(bytes.len());
                    continue;
                }
                if bytes[i] == quote {
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'/' {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            let mut closed = false;
            while i + 1 < bytes.len() {
                if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                    i += 2;
                    closed = true;
                    break;
                }
                i += 1;
            }
            if !closed {
                return false;
            }
            continue;
        }
        let boundary_before = i == 0
            || bytes[i - 1].is_ascii_whitespace()
            || (!bytes[i - 1].is_ascii_alphanumeric()
                && bytes[i - 1] != b'_'
                && bytes[i - 1] != b'$'
                && bytes[i - 1] != b'.');
        if boundary_before {
            let kw_len = if bytes[i..].starts_with(b"onClipEvent")
                && bytes
                    .get(i + 11)
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_' && *c != b'$')
            {
                Some(11usize)
            } else if bytes[i..].starts_with(b"on")
                && bytes
                    .get(i + 2)
                    .is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_' && *c != b'$')
            {
                Some(2usize)
            } else {
                None
            };
            if let Some(kw_len) = kw_len
                && let Some(paren_pos) = skip_as2_ws_and_comments(bytes, i + kw_len, false)
                && let Some(after_paren) = skip_balanced_as2_group(bytes, paren_pos, b'(', b')')
                && let Some(brace_pos) = skip_as2_ws_and_comments(bytes, after_paren, false)
                && skip_balanced_as2_group(bytes, brace_pos, b'{', b'}').is_some()
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

impl Player {
    pub fn new(project: &Project) -> Self {
        Self::with_source_root(project, None)
    }

    pub(crate) fn with_source_root(project: &Project, source_root: Option<Id>) -> Self {
        Self::with_source_root_playing(project, source_root, true)
    }

    pub(crate) fn with_source_root_playing(
        project: &Project,
        source_root: Option<Id>,
        playing: bool,
    ) -> Self {
        let mut player = Self {
            graph: crate::runtime_graph::RuntimeGraph::default(),
            source_root,
            suppressed_content: HashMap::new(),
            runtime_scripts: VecDeque::new(),
            clocks: HashMap::new(),
            overrides: HashMap::new(),
            previous: HashMap::new(),
            lifetimes: HashMap::new(),
            handler_visits: HashMap::new(),
            next_lifetime: 1,
            next_visit_id: 1,
            reset_generation: 0,
            lifecycle_mode: false,
            lifecycle_stack: Vec::new(),
            lifecycle_steps: 0,
            scripts: VecDeque::new(),
            playing: true,
            budget: SCRIPT_BUDGET,
            overflowed: false,
            scenes: vec![],
            sound: Default::default(),
            pending_button_sound_transform: None,
            video: Default::default(),
        };
        player.reset_with_playing(project, playing);
        player
    }

    pub(crate) fn alloc_visit_id(&mut self) -> u64 {
        let id = self.next_visit_id.max(1);
        self.next_visit_id = id.wrapping_add(1).max(1);
        id
    }

    fn root_id<'a>(&'a self, project: &'a Project) -> &'a str {
        self.source_root.as_deref().unwrap_or(&project.root)
    }

    pub fn reset(&mut self, project: &Project) {
        self.reset_with_playing(project, true);
    }

    fn reset_display_graph(&mut self, project: &Project) {
        self.graph.reset();
        self.handler_visits.clear();
        self.suppressed_content.clear();
        if self.source_root.is_none() {
            self.graph.prepare_bitmaps(project);
        }
    }

    fn reset_with_playing(&mut self, project: &Project, playing: bool) {
        if self.linked_sound_started() {
            // Linked players are retired by graph.reset(). Preserve the one global
            // silence command that their already-started host audio still needs.
            self.sound.stop_all();
        }
        let linked_video_started = self.linked_video_started();
        self.reset_display_graph(project);
        self.clocks.clear();
        self.overrides.clear();
        self.previous.clear();
        self.lifetimes.clear();
        self.scripts.clear();
        self.runtime_scripts.clear();
        self.lifecycle_stack.clear();
        self.lifecycle_steps = 0;
        self.reset_generation = self.reset_generation.wrapping_add(1);
        self.playing = playing;
        self.budget = SCRIPT_BUDGET;
        self.overflowed = false;
        self.sound.reset();
        self.video.reset();
        if linked_video_started && !self.video.has_started() {
            self.video.prepend_stop_all();
        }
        let visit_id = self.alloc_visit_id();
        self.clocks.insert(
            vec![],
            Clock {
                symbol_id: self.root_id(project).into(),
                frame: 0,
                playing: project
                    .symbol(self.root_id(project))
                    .is_none_or(|s| s.kind != SymbolKind::Button),
                programmatically_played: false,
                visit_id,
            },
        );
        self.refresh(project, false, &HashSet::new());
        if self.lifecycle_mode {
            self.push_lifecycle_scope(false);
        }
    }

    pub fn frame(&self) -> u32 {
        self.clocks.get(&Vec::new()).map_or(0, |c| c.frame)
    }
    pub fn is_playing(&self) -> bool {
        self.playing
    }
    /// Global transport pause. Script stop() uses control(..., Stop) instead.
    /// Pausing stops timeline streams; they resume at their offset on the next tick.
    pub fn set_playing(&mut self, playing: bool) {
        self.playing = playing;
        if !playing {
            self.sound.stop_streams();
            self.video.pause_streams();
        }
        self.set_linked_playing(playing);
    }

    /// Timeline sound commands produced since the last call, including those of
    /// runtime-created (linked) clips' own timelines.
    pub fn drain_sound_commands(&mut self) -> Vec<crate::SoundCommand> {
        let mut commands = self.sound.drain();
        commands.extend(self.drain_linked_sound_commands());
        commands
    }

    /// Authoritative `(channel, offset_seconds)` pairs for all currently playing timeline
    /// `Stream` sounds, including runtime-created (linked) timelines.
    pub fn active_stream_offsets(&self) -> Vec<(String, f64)> {
        let mut offsets = self.sound.active_stream_offsets();
        offsets.extend(self.linked_active_stream_offsets());
        offsets.sort_by(|a, b| a.0.cmp(&b.0));
        offsets
    }

    /// Authored timeline-video commands produced since the previous host drain, including
    /// runtime-created (linked) and mounted child timelines (`RT-72`).
    pub fn drain_video_commands(&mut self) -> Vec<crate::VideoCommand> {
        let mut commands = self.video.drain();
        commands.extend(self.drain_linked_video_commands());
        commands
    }

    pub(crate) fn has_started_sounds(&self) -> bool {
        self.sound.has_started() || self.linked_sound_started()
    }

    pub(crate) fn has_started_videos(&self) -> bool {
        self.video.has_started() || self.linked_video_started()
    }

    /// AS2 `stopAllSounds()` / AS3 `SoundMixer.stopAll()`: stop every sound now.
    pub fn stop_all_sounds(&mut self) {
        // One host StopAll is global. Clear linked pending starts and stream state
        // before emitting it so the later linked drain cannot restart audio after it.
        self.clear_linked_sounds_for_global_stop();
        self.sound.stop_all();
    }

    fn sync_sound_streams(&mut self, project: &Project) {
        let playing = self.playing;
        let clocks = &self.clocks;
        let running = |path: &[Id]| {
            playing
                && (0..=path.len())
                    .rev()
                    .find_map(|n| clocks.get(&path[..n]))
                    .is_some_and(|clock| clock.playing)
        };
        let mut nodes: Vec<_> = self
            .previous
            .values()
            .filter(|node| node.symbol_id.is_some())
            .collect();
        nodes.sort_by(|a, b| a.path.cmp(&b.path));
        self.sound.sync_streams(project, nodes.into_iter(), running);
    }

    fn sync_video_scene(&mut self, project: &Project, scene: &Evaluation) {
        let playing = self.playing;
        let clocks = &self.clocks;
        let running = |path: &[Id]| {
            playing
                && (0..=path.len())
                    .rev()
                    .find_map(|n| clocks.get(&path[..n]))
                    .is_some_and(|clock| clock.playing)
        };
        self.video
            .sync(project, &scene.nodes, &scene.items, running);
    }

    /// Reconcile authored video after a transport play/resume that does not itself advance a
    /// frame. Tick, seek and timeline controls already call this through `refresh`.
    pub fn sync_timeline_videos(&mut self, project: &Project) {
        let scene = self.snapshot(project);
        self.sync_video_scene(project, &scene);
    }

    /// Play/Stop do not enter a frame. Only stream audio and authored video
    /// can need an immediate update. Check the current document so a new span
    /// (including Stop without a Video placement) is seen before the next tick.
    /// Previously active channels also need cleanup after their last key is gone.
    fn sync_playback_media(&mut self, project: &Project) {
        let mut audio = self.sound.has_started();
        let mut video = self.video.has_started();
        for key in project
            .symbols
            .iter()
            .flat_map(|symbol| &symbol.timeline.layers)
            .flat_map(|layer| &layer.keyframes)
        {
            if audio && video {
                break;
            }
            audio |= key
                .sound
                .as_ref()
                .is_some_and(|s| s.sync == SoundSync::Stream);
            video |= key.video.is_some();
        }
        if audio {
            self.sync_sound_streams(project);
        }
        if video {
            self.sync_timeline_videos(project);
        }
    }

    pub fn script_overflowed(&self) -> bool {
        self.overflowed
    }

    pub fn tick(&mut self, project: &Project) {
        self.tick_budgeted(project, SCRIPT_BUDGET, false);
    }

    /// Advance a published movie whose authored timelines cannot be edited
    /// between calls. Loading and unloading a child synchronize its graph
    /// immediately. Mutable authoring previews must use `tick` instead.
    pub fn tick_published(&mut self, project: &Project) {
        self.tick_budgeted(project, SCRIPT_BUDGET, true);
    }

    pub(crate) fn stationary_linked_timeline(&self, project: &Project) -> bool {
        !self.lifecycle_mode
            && self.scripts.is_empty()
            && self.runtime_scripts.is_empty()
            && !self.overflowed
            && self.graph.namespaces.is_empty()
            && self.graph.promoted_symbols.is_empty()
            && self.graph.as2_promoted.is_empty()
            && self.suppressed_content.is_empty()
            && !self.has_started_sounds()
            && !self.has_started_videos()
            && self.clocks.values().all(|clock| {
                !clock.playing
                    || project
                        .symbol(&clock.symbol_id)
                        .is_some_and(|s| s.timeline.frame_count <= 1)
            })
            && !self.previous.values().any(|node| {
                node.scripts.iter().any(|handler| {
                    handler.event == ObjectEvent::EnterFrame
                        && !is_as2_legacy_event_wrapper_script(&handler.script)
                })
            })
    }

    pub(crate) fn snapshot_subtree_playback_state(
        &self,
        root_path: &[Id],
        fallback_frame: u32,
    ) -> SubtreePlaybackSnapshot {
        let (frame, playing, programmatically_played) =
            if let Some(clock) = self.clocks.get(root_path) {
                (clock.frame, clock.playing, clock.programmatically_played)
            } else {
                (fallback_frame, true, false)
            };
        let mut sub_clocks = Vec::new();
        for (path, clock) in &self.clocks {
            if path.len() > root_path.len() && path.starts_with(root_path) {
                sub_clocks.push((path[root_path.len()..].to_vec(), clock.clone()));
            }
        }
        let mut sub_overrides = Vec::new();
        for (path, ov) in &self.overrides {
            if path.len() > root_path.len() && path.starts_with(root_path) {
                sub_overrides.push((path[root_path.len()..].to_vec(), ov.clone()));
            }
        }
        SubtreePlaybackSnapshot {
            frame,
            playing,
            programmatically_played,
            sub_clocks,
            sub_overrides,
        }
    }

    /// Refresh live frame/play state on `as2_promoted` authored clips right before clocks advance
    /// or `control` refreshes the timeline (`RT-71`).
    pub(crate) fn sync_promoted_authored_state(&mut self) {
        if self.graph.as2_promoted.is_empty() {
            return;
        }
        let promoted_refs: Vec<ObjectRef> = self.graph.as2_promoted.keys().cloned().collect();
        for reference in promoted_refs {
            if let Some(path) = self.graph.paths.get(&reference).cloned() {
                if let Some(node) = self.previous.get(&path) {
                    let mut t = node.transform;
                    let mut vis = node.visible;
                    let mut nm = node.name.clone();
                    if let Some(patch) = self.overrides.get(&path) {
                        patch.apply(&mut t);
                        if let Some(v) = patch.visible {
                            vis = v;
                        }
                        if let Some(n) = &patch.name {
                            nm = n.clone();
                        }
                    }
                    let snap = self.snapshot_subtree_playback_state(&path, node.frame);
                    if let Some(meta) = self.graph.as2_promoted.get_mut(&reference) {
                        meta.name = nm;
                        meta.transform = t;
                        meta.visible = vis;
                        meta.kind = node.kind.clone();
                        meta.symbol_id = node.symbol_id.clone();
                        meta.frame = snap.frame;
                        meta.playing = snap.playing;
                        meta.programmatically_played = snap.programmatically_played;
                        meta.sub_clocks = snap.sub_clocks;
                        meta.sub_overrides = snap.sub_overrides;
                    }
                }
            } else if let Some(address) = self.graph.linked_paths.get(&reference).cloned()
                && let Some(scoped) = self.graph.namespaces.get(&address.namespace)
                && let Some(node) = scoped.player.previous.get(&address.path)
            {
                let mut t = node.transform;
                let mut vis = node.visible;
                let mut nm = node.name.clone();
                if let Some(patch) = scoped.player.overrides.get(&address.path) {
                    patch.apply(&mut t);
                    if let Some(v) = patch.visible {
                        vis = v;
                    }
                    if let Some(n) = &patch.name {
                        nm = n.clone();
                    }
                }
                let snap = scoped
                    .player
                    .snapshot_subtree_playback_state(&address.path, node.frame);
                if let Some(meta) = self.graph.as2_promoted.get_mut(&reference) {
                    meta.name = nm;
                    meta.transform = t;
                    meta.visible = vis;
                    meta.kind = node.kind.clone();
                    meta.symbol_id = node.symbol_id.clone();
                    meta.frame = snap.frame;
                    meta.playing = snap.playing;
                    meta.programmatically_played = snap.programmatically_played;
                    meta.sub_clocks = snap.sub_clocks;
                    meta.sub_overrides = snap.sub_overrides;
                }
            }
        }
    }

    /// Return this tick's ordered placements for immediate reconciliation by
    /// the enclosing player. A paused player has no fresh evaluation to share.
    pub(crate) fn tick_budgeted(
        &mut self,
        project: &Project,
        budget: usize,
        published: bool,
    ) -> Option<Vec<AuthoredPlacement>> {
        if !self.playing {
            return None;
        }
        self.sync_promoted_authored_state();
        self.budget = budget;
        self.overflowed = false;
        let mut entered = HashSet::new();
        let mut next_visit = self.next_visit_id.max(1);
        for (path, clock) in &mut self.clocks {
            if clock.playing
                && let Some(symbol) = project.symbol(&clock.symbol_id)
            {
                let next_frame = (clock.frame + 1) % symbol.timeline.frame_count.max(1);
                // A one-frame timeline stays on its initial visit. Its children
                // and EnterFrame handlers still tick, but its frame script does
                // not run again until an explicit navigation re-enters it.
                if next_frame == clock.frame {
                    continue;
                }
                clock.frame = next_frame;
                clock.visit_id = next_visit;
                next_visit = next_visit.wrapping_add(1).max(1);
                entered.insert(path.clone());
            }
        }
        self.next_visit_id = next_visit;
        self.video.mark_tick_pending();
        let placements = self.refresh(project, true, &entered);
        self.tick_linked(project, published);
        if self.lifecycle_mode {
            self.lifecycle_steps = 0;
            self.push_lifecycle_scope(false);
        }
        Some(placements)
    }

    /// Explicit preview seek resets nested runtime state. Authoring scrub uses evaluate().
    pub fn seek(&mut self, project: &Project, frame: u32) {
        // graph.reset() retires runtime-created linked players. Drain their pending
        // commands and stream stops first, retaining the established root-before-linked
        // command order in the root sound queue.
        let linked_sound_commands = self.stop_and_drain_linked_streams();
        let linked_video_commands = self.stop_and_drain_linked_videos();
        self.reset_display_graph(project);
        self.clocks.clear();
        self.overrides.clear();
        self.previous.clear();
        self.lifetimes.clear();
        self.scripts.clear();
        self.runtime_scripts.clear();
        self.lifecycle_stack.clear();
        self.lifecycle_steps = 0;
        self.reset_generation = self.reset_generation.wrapping_add(1);
        self.budget = SCRIPT_BUDGET;
        self.overflowed = false;
        self.sound.stop_streams();
        self.video.stop_streams();
        self.sound.extend(linked_sound_commands);
        self.video.extend(linked_video_commands);
        let count = project
            .symbol(self.root_id(project))
            .map_or(1, |s| s.timeline.frame_count.max(1));
        let visit_id = self.alloc_visit_id();
        self.clocks.insert(
            vec![],
            Clock {
                symbol_id: self.root_id(project).into(),
                frame: frame.min(count - 1),
                playing: true,
                programmatically_played: false,
                visit_id,
            },
        );
        self.refresh(project, false, &HashSet::new());
        if self.lifecycle_mode {
            self.push_lifecycle_scope(false);
        }
    }

    fn snapshot(&self, project: &Project) -> Evaluation {
        self.evaluate_placements(project, EvaluationPurpose::Playback)
    }

    fn evaluate_placements(&self, project: &Project, purpose: EvaluationPurpose) -> Evaluation {
        let mut scene = snapshot(
            project,
            self.root_id(project),
            self.frame(),
            &|path| Some(self.clocks.get(path).map_or(0, |c| c.frame)),
            &|path| self.overrides.get(path).cloned(),
            purpose,
        );
        if self.suppressed_content.is_empty() {
            return scene;
        }
        let blocked: HashSet<_> = scene
            .nodes
            .iter()
            .filter(|node| self.suppressed_content.get(&node.path) == Some(&node.symbol_id))
            .map(|node| node.path.clone())
            .collect();
        let descendant = |path: &[Id]| (0..path.len()).any(|n| blocked.contains(&path[..n]));
        scene.nodes.retain_mut(|node| {
            if descendant(&node.path) {
                return false;
            }
            if blocked.contains(&node.path) {
                node.scripts.clear();
                node.independent = false;
                node.frame = 0;
            }
            true
        });
        scene.items.retain(|item| !descendant(&item.instance_path));
        scene
    }
    pub(crate) fn suppress_loaded_content(&mut self, project: &Project, path: &[Id]) {
        if let Some(node) = self.previous.get(path) {
            self.suppressed_content
                .insert(path.to_vec(), node.symbol_id.clone());
        }
        self.scripts
            .retain(|item| !item.target_path.starts_with(path));
        self.refresh(project, false, &HashSet::new());
    }

    pub(crate) fn authored_snapshot(&self, project: &Project) -> Evaluation {
        self.evaluate_placements(project, EvaluationPurpose::RuntimeGraph)
    }

    pub fn evaluate(&self, project: &Project) -> Vec<DrawItem<RuntimeDrawKind>> {
        self.runtime_snapshot(project)
            .draws
            .into_iter()
            .map(|draw| draw.item)
            .collect()
    }

    pub fn display_nodes(&self, project: &Project) -> Vec<DisplayNode> {
        self.snapshot(project)
            .nodes
            .into_iter()
            .filter_map(|node| self.display_node_from_evaluation(project, node))
            .collect()
    }

    pub(crate) fn node_owner(project: &Project, node: &Node) -> &'static str {
        match node.symbol_kind.or_else(|| {
            node.symbol_id
                .as_ref()
                .and_then(|id| project.symbol(id))
                .map(|s| s.kind)
        }) {
            Some(SymbolKind::MovieClip) => "movie_clip",
            Some(SymbolKind::Graphic) => "graphic",
            Some(SymbolKind::Button) => "button",
            None if matches!(
                node.kind.as_ref(),
                Some(ElementKind::Text { .. } | ElementKind::TextBox { .. })
            ) =>
            {
                "text"
            }
            None if matches!(node.kind.as_ref(), Some(ElementKind::Bitmap { .. })) => "bitmap",
            None if matches!(node.kind.as_ref(), Some(ElementKind::Video { .. })) => "video",
            None => "shape",
        }
    }

    /// Move the sampled placement and its potentially large path geometry into
    /// the display graph. The corresponding draw owns its own copy for tinting.
    pub(crate) fn display_node_from_evaluation(
        &self,
        project: &Project,
        node: Node,
    ) -> Option<DisplayNode> {
        let lifetime_id = self.lifetime_id(&node.path)?.to_string();
        let symbol = node.symbol_id.as_ref().and_then(|id| project.symbol(id));
        let owner = Self::node_owner(project, &node);
        let class_name = if node.path.is_empty() && self.source_root.is_none() {
            project.document_class.clone()
        } else {
            symbol.and_then(|s| s.class_name.clone())
        };
        let symbol_id = if node.path.is_empty() && self.source_root.is_none() {
            None
        } else {
            node.symbol_id
        };
        Some(DisplayNode {
            path: node.path,
            lifetime_id,
            name: node.name,
            owner: owner.into(),
            symbol_id,
            class_name,
            transform: node.transform,
            world: node.world,
            visible: node.visible,
            effective_visible: node.effective_visible,
            frame: node.frame,
            total_frames: symbol.map_or(0, |s| s.timeline.frame_count),
            independent: node.independent,
            blend_mode: node.blend_mode,
            cache_as_bitmap: node.cache_as_bitmap,
            filters: node.filters,
            kind: node.kind,
        })
    }

    /// Stable authored order breaks equal tab-order ties. A semantic target's
    /// identity includes its placement lifetime so it cannot activate a replacement.
    pub fn accessibility_nodes(&self, project: &Project) -> Vec<AccessibleNode> {
        let scene = self.snapshot(project);
        // Multiplication can introduce a nonzero rounded determinant below a
        // truly singular ancestor. Preserve authored singularity independently.
        let singular: HashSet<_> = scene
            .nodes
            .iter()
            .filter(|node| node.transform.scale_x == 0. || node.transform.scale_y == 0.)
            .map(|node| node.path.clone())
            .collect();
        let disabled: HashSet<_> = scene
            .nodes
            .iter()
            .filter(|node| {
                node.accessibility
                    .as_ref()
                    .is_some_and(|a| a.disabled && a.role == AccessibleRole::Button)
            })
            .map(|node| node.path.clone())
            .collect();
        let mut nodes: Vec<_> = scene
            .nodes
            .iter()
            .filter_map(|node| {
                let mut accessibility = node.accessibility.clone()?;
                let lifetime_id = self.lifetime_id(&node.path)?.to_string();
                if !node.effective_visible
                    || node.alpha <= 0.
                    || (1..=node.path.len()).any(|length| singular.contains(&node.path[..length]))
                    || (node.world[0] * node.world[3] - node.world[1] * node.world[2]).abs() < 1e-12
                {
                    return None;
                }
                if (1..node.path.len()).any(|length| disabled.contains(&node.path[..length])) {
                    accessibility.disabled = true;
                }
                Some(AccessibleNode {
                    instance_path: node.path.clone(),
                    lifetime_id,
                    accessibility,
                })
            })
            .collect();
        nodes.sort_by_key(|node| node.accessibility.tab_order);
        nodes
    }

    pub fn activate_accessible(
        &mut self,
        project: &Project,
        path: &[Id],
        lifetime_id: &str,
    ) -> bool {
        if !self.accessibility_nodes(project).iter().any(|node| {
            node.instance_path == path
                && node.lifetime_id == lifetime_id
                && node.accessibility.role == AccessibleRole::Button
                && !node.accessibility.disabled
        }) {
            return false;
        }
        self.dispatch_click(project, path);
        true
    }

    fn stabilized(&mut self, project: &Project) -> Evaluation {
        let mut invalidated = HashSet::new();
        // At most one pass per nesting level is required when a key swaps a symbol.
        for _ in 0..=crate::evaluate::MAX_DEPTH {
            let scene = self.snapshot(project);
            let replacements: HashSet<_> = scene
                .nodes
                .iter()
                .filter(|node| {
                    self.previous.get(&node.path).is_some_and(|old| {
                        old.symbol_id != node.symbol_id || old.symbol_kind != node.symbol_kind
                    }) && invalidated.insert(node.path.clone())
                })
                .map(|node| node.path.clone())
                .collect();
            let replaced =
                |path: &[Id]| (0..=path.len()).any(|n| replacements.contains(&path[..n]));
            // Same path does not imply the same object after a library-symbol
            // replacement. Descendants also belong to the new placement lifetime.
            if !replacements.is_empty() {
                self.overrides.retain(|path, _| !replaced(path));
                self.clocks.retain(|path, _| !replaced(path));
            }
            let mut changed = !replacements.is_empty();
            let mut alive = HashSet::new();
            for node in &scene.nodes {
                if !node.independent {
                    continue;
                }
                let Some(symbol_id) = &node.symbol_id else {
                    continue;
                };
                alive.insert(node.path.as_slice());
                match self.clocks.get_mut(&node.path) {
                    Some(clock) if clock.symbol_id == *symbol_id => {
                        let count = project
                            .symbol(symbol_id)
                            .map_or(1, |s| s.timeline.frame_count.max(1));
                        if clock.frame >= count {
                            clock.frame = count - 1;
                            changed = true;
                        }
                    }
                    _ => {
                        let visit_id = self.next_visit_id.max(1);
                        self.next_visit_id = visit_id.wrapping_add(1).max(1);
                        // Missing independent clocks already sampled frame zero.
                        // Only replacing a stale clock can change that evaluation.
                        let previous = self.clocks.insert(
                            node.path.clone(),
                            Clock {
                                symbol_id: symbol_id.clone(),
                                frame: 0,
                                playing: true,
                                programmatically_played: false,
                                visit_id,
                            },
                        );
                        changed |= previous.is_some();
                    }
                }
            }
            self.clocks
                .retain(|path, _| alive.contains(path.as_slice()));
            if !self.overrides.is_empty() {
                let active_paths: HashSet<_> =
                    scene.nodes.iter().map(|n| n.path.as_slice()).collect();
                self.overrides
                    .retain(|path, _| active_paths.contains(path.as_slice()));
            }
            if !changed {
                return scene;
            }
        }
        self.snapshot(project)
    }

    pub(crate) fn enqueue(&mut self, target_path: Vec<Id>, event: ScriptEvent, script: Script) {
        let visit_id = if matches!(event, ScriptEvent::Frame(_)) {
            self.clocks.get(&target_path).map_or(0, |c| c.visit_id)
        } else {
            0
        };
        self.enqueue_visit(target_path, event, script, visit_id);
    }

    fn enqueue_visit(
        &mut self,
        target_path: Vec<Id>,
        event: ScriptEvent,
        script: Script,
        visit_id: u64,
    ) {
        if (0..=target_path.len()).any(|n| self.suppressed_content.contains_key(&target_path[..n]))
            || (script.source.trim().is_empty() && !(event == ScriptEvent::Load && visit_id != 0))
        {
            return;
        }
        if self.budget == 0 || self.scripts.len() >= SCRIPT_BUDGET {
            self.overflowed = true;
            return;
        }
        self.budget -= 1;
        self.scripts.push_back(ScriptDispatch {
            target_lifetime: self.lifetimes.get(&target_path).copied().unwrap_or(0),
            target_path,
            event,
            script,
            visit_id,
        });
    }

    pub(crate) fn snapshot_authored_placements(&self, project: &Project) -> Vec<AuthoredPlacement> {
        self.authored_placements(&self.snapshot(project))
    }

    fn authored_placements(&self, scene: &Evaluation) -> Vec<AuthoredPlacement> {
        scene
            .nodes
            .iter()
            .filter_map(|node| {
                Some(AuthoredPlacement {
                    lifetime: *self.lifetimes.get(&node.path)?,
                    path: node.path.clone(),
                    blend_mode: node.blend_mode,
                    cache_as_bitmap: node.cache_as_bitmap,
                    filters: node.filters.clone(),
                    leaf_kind: AuthoredLeafKind::from_element_kind(node.kind.as_ref()),
                })
            })
            .collect()
    }

    pub(crate) fn refresh(
        &mut self,
        project: &Project,
        enter_frame: bool,
        forced: &HashSet<Vec<Id>>,
    ) -> Vec<AuthoredPlacement> {
        let scene = self.stabilized(project);
        if !self.suppressed_content.is_empty() {
            let current_symbols: HashMap<_, _> = scene
                .nodes
                .iter()
                .map(|node| (node.path.as_slice(), &node.symbol_id))
                .collect();
            self.suppressed_content.retain(|path, symbol| {
                current_symbols
                    .get(path.as_slice())
                    .is_some_and(|current| *current == &*symbol)
            });
        }
        let mut created = HashSet::new();
        for node in &scene.nodes {
            let is_new = self.previous.get(&node.path).is_none_or(|old| {
                old.symbol_id != node.symbol_id || old.symbol_kind != node.symbol_kind
            }) || (0..node.path.len()).any(|n| created.contains(&node.path[..n]));
            if is_new {
                created.insert(node.path.clone());
                self.handler_visits.remove(&node.path);
                self.lifetimes.insert(node.path.clone(), self.next_lifetime);
                self.next_lifetime = self.next_lifetime.wrapping_add(1);
                if node.symbol_kind != Some(SymbolKind::Graphic) {
                    for handler in &node.scripts {
                        if handler.event == ObjectEvent::Load
                            || is_as2_legacy_event_wrapper_script(&handler.script)
                        {
                            self.enqueue(
                                node.path.clone(),
                                ScriptEvent::Load,
                                handler.script.clone(),
                            );
                        }
                    }
                }
            } else if node.symbol_kind != Some(SymbolKind::Graphic)
                && let Some(old) = self.previous.get(&node.path)
                && old.scripts != node.scripts
            {
                // A continuous placement can have different on(...) blocks
                // across keys. Keep its identity and ordinary Load callbacks.
                let wrappers =
                    |handler: &&ObjectScript| is_as2_legacy_event_wrapper_script(&handler.script);
                let mut next = node.scripts.iter().filter(wrappers).peekable();
                if old.scripts.iter().filter(wrappers).ne(next.clone()) {
                    let visit = self.alloc_visit_id();
                    self.handler_visits.insert(node.path.clone(), visit);
                    if next.peek().is_none() {
                        // The display host must also clear the final removed wrapper.
                        self.enqueue_visit(
                            node.path.clone(),
                            ScriptEvent::Load,
                            Script::default(),
                            visit,
                        );
                    }
                    for handler in next {
                        self.enqueue_visit(
                            node.path.clone(),
                            ScriptEvent::Load,
                            handler.script.clone(),
                            visit,
                        );
                    }
                }
            }
        }
        for node in &scene.nodes {
            if let Some(symbol_id) = &node.symbol_id {
                let moved = created.contains(&node.path)
                    || self.previous.get(&node.path).is_none_or(|old| {
                        old.frame != node.frame
                            || old.symbol_id != node.symbol_id
                            || old.symbol_kind != node.symbol_kind
                    });
                let entered = forced.contains(&node.path) || moved;
                if entered && let Some(symbol) = project.symbol(symbol_id) {
                    // A one-frame timeline that "loops" in place does not re-enter its frame.
                    // Button transitions still play their frame sounds even when transport is paused.
                    let effective_kind = node.symbol_kind.unwrap_or(symbol.kind);
                    let is_button = effective_kind == SymbolKind::Button;
                    if (self.playing || is_button) && (moved || symbol.timeline.frame_count > 1) {
                        let sound_transform = if is_button {
                            self.object_ref(&node.path)
                                .and_then(|r| self.graph.button_states.get(&r))
                                .and_then(|b| b.sound_transform)
                                .or(self.pending_button_sound_transform)
                        } else {
                            None
                        };
                        self.sound.frame_entered_with_transform(
                            symbol,
                            node.frame,
                            sound_transform,
                        );
                    }
                    if effective_kind == SymbolKind::MovieClip {
                        for script in &symbol.timeline.scripts {
                            if script.frame == node.frame {
                                self.enqueue(
                                    node.path.clone(),
                                    ScriptEvent::Frame(node.frame),
                                    script.script.clone(),
                                );
                            }
                        }
                    }
                }
            }
        }
        if enter_frame {
            for node in &scene.nodes {
                if node.symbol_kind == Some(SymbolKind::Graphic) {
                    continue;
                }
                for handler in &node.scripts {
                    if handler.event == ObjectEvent::EnterFrame
                        && !is_as2_legacy_event_wrapper_script(&handler.script)
                    {
                        self.enqueue(
                            node.path.clone(),
                            ScriptEvent::EnterFrame,
                            handler.script.clone(),
                        );
                    }
                }
            }
        }
        let placements = self.authored_placements(&scene);
        self.sync_video_scene(project, &scene);
        let (retired_sound_commands, retired_video_commands) = self.graph.reconcile(&placements);
        self.previous = scene
            .nodes
            .into_iter()
            .map(|node| (node.path.clone(), node))
            .collect();
        self.lifetimes
            .retain(|path, _| self.previous.contains_key(path));
        self.handler_visits
            .retain(|path, _| self.previous.contains_key(path));
        self.sync_sound_streams(project);
        self.sound.extend(retired_sound_commands);
        self.video.extend(retired_video_commands);
        placements
    }

    /// Changes when a placement is recreated; stays stable across continuous keys.
    pub fn lifetime_id(&self, path: &[Id]) -> Option<u64> {
        self.lifetimes.get(path).copied()
    }

    /// Control an independent MovieClip/root; synchronized Graphic instances follow their parent.
    pub fn control(&mut self, project: &Project, path: &[Id], command: PlaybackCommand) -> bool {
        if matches!(
            command,
            PlaybackCommand::GotoAndPlay(_) | PlaybackCommand::GotoAndStop(_)
        ) {
            self.sync_promoted_authored_state();
        }
        let Some(clock) = self.clocks.get_mut(path) else {
            return false;
        };
        let effective_kind = self
            .previous
            .get(path)
            .and_then(|node| node.symbol_kind)
            .or_else(|| project.symbol(&clock.symbol_id).map(|s| s.kind));
        if matches!(
            effective_kind,
            Some(SymbolKind::Button | SymbolKind::Graphic)
        ) {
            return false;
        }
        let count = project
            .symbol(&clock.symbol_id)
            .map_or(1, |s| s.timeline.frame_count.max(1));
        let refreshed = match command {
            PlaybackCommand::Play => {
                clock.playing = true;
                clock.programmatically_played |= count > 1;
                false
            }
            PlaybackCommand::Stop => {
                clock.playing = false;
                false
            }
            PlaybackCommand::GotoAndPlay(frame) | PlaybackCommand::GotoAndStop(frame) => {
                if frame >= count {
                    return false;
                }
                let old_frame = clock.frame;
                clock.frame = frame;
                let visit_id = self.next_visit_id.max(1);
                self.next_visit_id = visit_id.wrapping_add(1).max(1);
                clock.visit_id = visit_id;
                clock.playing = matches!(command, PlaybackCommand::GotoAndPlay(_));
                clock.programmatically_played |= clock.playing && count > 1;
                if old_frame != frame {
                    self.scripts.retain(|d| {
                        !(d.target_path == path
                            && matches!(d.event, ScriptEvent::Frame(f) if f != frame))
                    });
                }
                let mut forced = HashSet::new();
                forced.insert(path.to_vec());
                self.refresh(project, false, &forced);
                if !self.graph.promoted_symbols.is_empty() {
                    self.sync_linked(project);
                }
                true
            }
        };
        // A goto already reconciled both schedulers in refresh().
        if !refreshed {
            self.sync_playback_media(project);
        }
        true
    }

    pub(crate) fn button_state(&mut self, project: &Project, path: &[Id], state: u32) -> bool {
        self.button_state_with_sound(project, path, state, None)
    }

    pub(crate) fn button_state_with_sound(
        &mut self,
        project: &Project,
        path: &[Id],
        state: u32,
        sound_transform: Option<[f64; 2]>,
    ) -> bool {
        if state > 2
            || !self
                .previous
                .get(path)
                .and_then(|node| {
                    node.symbol_kind.or_else(|| {
                        node.symbol_id
                            .as_ref()
                            .and_then(|id| project.symbol(id))
                            .map(|s| s.kind)
                    })
                })
                .is_some_and(|kind| kind == SymbolKind::Button)
        {
            return false;
        }
        let prev_pending = self.pending_button_sound_transform;
        self.pending_button_sound_transform = sound_transform;
        if path.is_empty()
            && let Some(clock) = self.clocks.get_mut(path)
        {
            if clock.frame != state {
                clock.frame = state;
                clock.playing = false;
                self.refresh(project, false, &HashSet::new());
            } else {
                clock.playing = false;
            }
            self.pending_button_sound_transform = prev_pending;
            return true;
        }
        let patch = self.overrides.entry(path.to_vec()).or_default();
        if patch.button_frame.unwrap_or(0) != state {
            patch.button_frame = Some(state);
            self.refresh(project, false, &HashSet::new());
        }
        self.pending_button_sound_transform = prev_pending;
        true
    }

    pub fn dispatch_click(&mut self, project: &Project, path: &[Id]) {
        self.budget = SCRIPT_BUDGET;
        self.overflowed = false;
        let scene = self.snapshot(project);
        if !scene
            .nodes
            .iter()
            .any(|n| n.path == path && n.effective_visible)
        {
            return;
        }
        if scene.nodes.iter().any(|node| {
            path.starts_with(&node.path)
                && node
                    .accessibility
                    .as_ref()
                    .is_some_and(|a| a.disabled && a.role == AccessibleRole::Button)
        }) {
            return;
        }
        for length in (1..=path.len()).rev() {
            if let Some(node) = scene.nodes.iter().find(|n| n.path == path[..length]) {
                for handler in &node.scripts {
                    if handler.event == ObjectEvent::Click
                        && !is_as2_legacy_event_wrapper_script(&handler.script)
                    {
                        self.enqueue(
                            node.path.clone(),
                            ScriptEvent::Click,
                            handler.script.clone(),
                        );
                    }
                }
            }
        }
    }

    pub(crate) fn placement_accessibility(&self, path: &[Id]) -> Option<&Accessibility> {
        self.previous.get(path)?.accessibility.as_ref()
    }
    pub(crate) fn queue_object_click(&mut self, project: &Project, path: &[Id]) {
        if let Some(node) = self
            .snapshot(project)
            .nodes
            .into_iter()
            .find(|node| node.path == path)
        {
            for handler in node.scripts {
                if handler.event == ObjectEvent::Click
                    && !is_as2_legacy_event_wrapper_script(&handler.script)
                {
                    self.enqueue(node.path.clone(), ScriptEvent::Click, handler.script);
                }
            }
        }
    }

    pub fn drain_scripts(&mut self) -> Vec<ScriptDispatch> {
        // The raw preview API has no display-host registration table. A
        // revision packet must never look like a second placement Load.
        self.scripts
            .drain(..)
            .filter(|item| item.event != ScriptEvent::Load || item.visit_id == 0)
            .collect()
    }

    pub(crate) fn drain_display_scripts(&mut self) -> Vec<ScriptDispatch> {
        self.scripts.drain(..).collect()
    }

    /// Hosts check each drained dispatch immediately before execution. A prior
    /// handler may have navigated away from this frame or removed this object.
    pub fn is_dispatch_current(&self, project: &Project, dispatch: &ScriptDispatch) -> bool {
        if self.lifetime_id(&dispatch.target_path) != Some(dispatch.target_lifetime) {
            return false;
        }
        let Some(node) = self.previous.get(&dispatch.target_path) else {
            return false;
        };
        match dispatch.event {
            ScriptEvent::Frame(frame) => {
                if node.frame != frame
                    || (dispatch.visit_id != 0
                        && self
                            .clocks
                            .get(&dispatch.target_path)
                            .is_none_or(|clock| clock.visit_id != dispatch.visit_id))
                {
                    return false;
                }
                node.symbol_id
                    .as_ref()
                    .and_then(|id| project.symbol(id))
                    .is_some_and(|symbol| {
                        symbol
                            .timeline
                            .scripts
                            .iter()
                            .any(|script| script.frame == frame && script.script == dispatch.script)
                    })
            }
            ScriptEvent::Load | ScriptEvent::Click | ScriptEvent::EnterFrame => {
                if dispatch.event == ScriptEvent::Load
                    && (dispatch.visit_id != 0
                        || is_as2_legacy_event_wrapper_script(&dispatch.script))
                {
                    let current = self
                        .handler_visits
                        .get(&dispatch.target_path)
                        .copied()
                        .unwrap_or(0);
                    if current != dispatch.visit_id {
                        return false;
                    }
                    if current != 0 && dispatch.script.source.is_empty() {
                        return true;
                    }
                }
                let event = match dispatch.event {
                    ScriptEvent::Load => ObjectEvent::Load,
                    ScriptEvent::Click => ObjectEvent::Click,
                    ScriptEvent::EnterFrame => ObjectEvent::EnterFrame,
                    ScriptEvent::Frame(_) => unreachable!(),
                };
                node.scripts.iter().any(|handler| {
                    handler.script == dispatch.script
                        && (handler.event == event
                            || (dispatch.event == ScriptEvent::Load
                                && is_as2_legacy_event_wrapper_script(&handler.script)))
                })
            }
        }
    }

    /// Visibility does not remove a placement or stop its timeline/scripts.
    /// The root path is supported so `_root._visible` hides the whole scene.
    pub fn set_visible(&mut self, path: &[Id], visible: bool) -> bool {
        if !self.previous.contains_key(path) {
            return false;
        }
        self.overrides.entry(path.to_vec()).or_default().visible = Some(visible);
        true
    }

    /// Returns the local property, even if a hidden ancestor prevents rendering.
    pub fn visible(&self, _project: &Project, path: &[Id]) -> Option<bool> {
        let node = self.previous.get(path)?;
        Some(
            self.overrides
                .get(path)
                .and_then(|p| p.visible)
                .unwrap_or(node.visible),
        )
    }

    pub fn set_property(&mut self, path: &[Id], property: &str, value: f64) -> bool {
        if !value.is_finite() || !self.previous.contains_key(path) {
            return false;
        }
        if property == "alpha" && !(0.0..=1.0).contains(&value) {
            return false;
        }
        if !matches!(
            property,
            "x" | "y" | "scale_x" | "scale_y" | "rotation" | "alpha"
        ) {
            return false;
        }
        if let Some(reference) = self.object_ref(path)
            && let Some(result) = self.set_transform_property_override(&reference, property, value)
        {
            return result;
        }
        let patch = self.overrides.entry(path.to_vec()).or_default();
        match property {
            "x" => patch.x = Some(value),
            "y" => patch.y = Some(value),
            "scale_x" => patch.scale_x = Some(value),
            "scale_y" => patch.scale_y = Some(value),
            "rotation" => patch.rotation = Some(value),
            "alpha" => patch.alpha = Some(value),
            _ => unreachable!(),
        }
        true
    }

    pub fn set_name(&mut self, path: &[Id], name: &str) -> bool {
        if !self.previous.contains_key(path) || name.len() > 4096 {
            return false;
        }
        self.overrides.entry(path.to_vec()).or_default().name = Some(name.into());
        true
    }

    /// Plain text remains a runtime override; authored evaluation and files stay unchanged.
    /// Hosts use UTF-16 indices and normalize public line separators before this boundary.
    pub fn set_text(&mut self, path: &[Id], text: &str) -> bool {
        if text.len() > 1_048_576 || !self.is_text(path) {
            return false;
        }
        if let Some(reference) = self.object_ref(path)
            && let Some(kind) = self.previous.get(path).and_then(|node| node.kind.as_ref())
            && self
                .graph
                .patch_path_text(
                    &reference,
                    kind,
                    &TextPatch {
                        text: Some(text.into()),
                        ..TextPatch::default()
                    },
                )
                .is_err()
        {
            return false;
        }
        self.overrides.entry(path.to_vec()).or_default().text =
            Some(crate::text::normalize_text(text));
        true
    }

    pub fn set_text_color(&mut self, path: &[Id], color: u32) -> bool {
        if color > 0xff_ffff || !self.is_text(path) {
            return false;
        }
        if let Some(reference) = self.object_ref(path)
            && let Some(kind) = self.previous.get(path).and_then(|node| node.kind.as_ref())
            && self
                .graph
                .patch_path_text(
                    &reference,
                    kind,
                    &TextPatch {
                        format: Some(TextFormatPatch {
                            color: Some(color),
                            ..TextFormatPatch::default()
                        }),
                        ..TextPatch::default()
                    },
                )
                .is_err()
        {
            return false;
        }
        self.overrides.entry(path.to_vec()).or_default().text_color = Some(color);
        true
    }

    fn is_text(&self, path: &[Id]) -> bool {
        self.previous.get(path).is_some_and(|node| {
            matches!(
                node.kind,
                Some(ElementKind::Text { .. } | ElementKind::TextBox { .. })
            )
        })
    }

    pub(crate) fn node_transform(&self, project: &Project, path: &[Id]) -> Option<Transform> {
        if path.len() > 1
            && (1..path.len()).any(|k| {
                self.overrides
                    .get(&path[..k])
                    .is_some_and(|p| p.scale_x.is_some() || p.scale_y.is_some())
            })
        {
            let scene = self.snapshot(project);
            return scene
                .nodes
                .iter()
                .find(|n| n.path == path)
                .map(|n| n.transform);
        }
        let mut t = self.previous.get(path)?.transform;
        if let Some(patch) = self.overrides.get(path) {
            patch.apply(&mut t);
        }
        Some(t)
    }

    pub fn property(&self, project: &Project, path: &[Id], property: &str) -> Option<f64> {
        if let Some(reference) = self.object_ref(path)
            && let Some(value) = self.transform_property_override(&reference, property)
        {
            return Some(value);
        }
        let t = self.node_transform(project, path)?;
        match property {
            "x" => Some(t.x),
            "y" => Some(t.y),
            "scale_x" => Some(t.scale_x),
            "scale_y" => Some(t.scale_y),
            "rotation" => Some(t.rotation),
            "alpha" => Some(t.alpha),
            _ => None,
        }
    }

    pub fn clip_frame(&self, path: &[Id]) -> Option<u32> {
        self.previous
            .get(path)
            .filter(|n| n.symbol_id.is_some())
            .map(|n| n.frame)
    }

    /// Snapshot every currently materialized symbol placement frame. Authoring
    /// navigation uses this immutable map to keep a paused parent tree frozen
    /// while re-evaluating its live document after entering a child symbol.
    pub(crate) fn clip_frames(&self) -> HashMap<Vec<Id>, u32> {
        self.previous
            .iter()
            .filter_map(|(path, node)| node.symbol_id.as_ref().map(|_| (path.clone(), node.frame)))
            .collect()
    }

    pub fn clip_frame_count(&self, project: &Project, path: &[Id]) -> Option<u32> {
        let id = self.previous.get(path)?.symbol_id.as_ref()?;
        Some(project.symbol(id)?.timeline.frame_count)
    }

    pub fn clip_metadata(&self, project: &Project, path: &[Id]) -> Option<TimelineMetadata> {
        let node = self.previous.get(path)?;
        let symbol = project.symbol(node.symbol_id.as_ref()?)?;
        if node.symbol_kind.unwrap_or(symbol.kind) != SymbolKind::MovieClip {
            return None;
        }
        let clock = self.clocks.get(path)?;
        let ranges = self.timeline_scenes(project, path, symbol);
        let labels = symbol.timeline.navigable_labels();
        let scenes = crate::scenes::scene_metadata(&ranges, &labels);
        let index = ranges
            .iter()
            .position(|scene| scene.contains(node.frame))
            .unwrap_or(0);
        let start = ranges.get(index).map_or(0, |scene| scene.start);
        let scene = scenes.get(index).cloned().unwrap_or_else(|| SceneMetadata {
            name: String::new(),
            num_frames: symbol.timeline.frame_count,
            labels: vec![],
        });
        // Stable ordering preserves all authored labels. When multiple layers
        // label one frame, the first authored layer supplies the current label.
        let frame = (node.frame - start + 1) as i32;
        let mut current: Option<&FrameLabel> = None;
        for label in &scene.labels {
            if label.frame > frame {
                break;
            }
            if current.is_none_or(|previous| previous.frame < label.frame) {
                current = Some(label);
            }
        }
        // Flash distinguishes automatic timeline playback from explicit play.
        // Semantic reference: pinned Ruffle fe6cfc545405b888ebb478ce1c211d63147ca49b,
        // avm2/globals/flash/display/movie_clip.rs::get_is_playing and
        // display_object/movie_clip.rs::set_programmatically_played.
        Some(TimelineMetadata {
            current_label: current.map(|label| label.name.clone()),
            current_frame_label: current
                .filter(|label| label.frame == frame)
                .map(|label| label.name.clone()),
            labels: scene.labels.clone(),
            frames_loaded: symbol.timeline.frame_count,
            total_frames: scene.num_frames,
            // Pinned Ruffle MovieClip get_current_scene/get_scenes use an
            // empty name when the movie has no authored scene metadata.
            scene_name: scene.name,
            scene_frame: frame as u32,
            scenes,
            is_playing: clock.playing && clock.programmatically_played,
        })
    }

    /// Scene ranges of a flattened multi-scene main timeline (see
    /// [`flatten_scenes_with_ranges`]). The ranges must cover the root
    /// timeline exactly; an empty list restores the single unnamed scene.
    pub fn set_scenes(&mut self, project: &Project, scenes: Vec<SceneRange>) -> Result<(), String> {
        if self.source_root.is_some() && !scenes.is_empty() {
            return Err("Only the main timeline can have scenes.".into());
        }
        let frames = project
            .symbol(self.root_id(project))
            .map_or(0, |symbol| symbol.timeline.frame_count);
        crate::scenes::validate_ranges(&scenes, frames)?;
        self.scenes = scenes;
        Ok(())
    }

    pub fn scenes(&self) -> &[SceneRange] {
        &self.scenes
    }

    /// Scenes of the timeline at `path`: the main timeline's authored scenes,
    /// otherwise one unnamed scene covering the whole timeline.
    fn timeline_scenes(&self, project: &Project, path: &[Id], symbol: &Symbol) -> Vec<SceneRange> {
        if path.is_empty()
            && self.source_root.is_none()
            && symbol.id == project.root
            && !self.scenes.is_empty()
        {
            return self.scenes.clone();
        }
        vec![SceneRange {
            name: String::new(),
            start: 0,
            frames: symbol.timeline.frame_count,
        }]
    }

    fn live_timeline<'a>(&self, project: &'a Project, path: &[Id]) -> Option<(&'a Symbol, u32)> {
        let node = self.previous.get(path)?;
        Some((project.symbol(node.symbol_id.as_ref()?)?, node.frame))
    }

    /// Authored timeline scripts at zero-based `frame` for the live symbol at `path`.
    pub fn frame_scripts(&self, project: &Project, path: &[Id], frame: u32) -> Vec<Script> {
        let Some((symbol, _)) = self.live_timeline(project, path) else {
            return Vec::new();
        };
        symbol
            .timeline
            .scripts
            .iter()
            .filter(|entry| entry.frame == frame)
            .map(|entry| entry.script.clone())
            .collect()
    }

    /// Number of scenes of the live timeline at `path` (one for ordinary clips).
    pub fn clip_scene_count(&self, project: &Project, path: &[Id]) -> Option<u32> {
        let (symbol, _) = self.live_timeline(project, path)?;
        Some(self.timeline_scenes(project, path, symbol).len() as u32)
    }

    /// Resolve `gotoAndPlay`/`gotoAndStop` arguments, including a scene name,
    /// to a zero-based frame of the live timeline at `path`. See
    /// [`resolve_goto`] for the language rules.
    pub fn resolve_goto(
        &self,
        project: &Project,
        path: &[Id],
        request: &GotoRequest,
    ) -> Result<Option<u32>, String> {
        let (symbol, frame) = self
            .live_timeline(project, path)
            .ok_or("Timeline controls apply to symbols and the root scene.")?;
        let mut scenes = self.timeline_scenes(project, path, symbol);
        // A main timeline without scene metadata is the document's only
        // scene; Flash publishes it under the root timeline's name.
        if path.is_empty() && self.source_root.is_none() && self.scenes.is_empty() {
            scenes[0].name = symbol.name.clone();
        }
        let labels = symbol.timeline.navigable_labels();
        crate::scenes::resolve_goto(&scenes, &labels, frame, request)
    }

    /// First frame of the next (`step` = 1) or previous (-1) scene.
    pub fn resolve_scene_step(&self, project: &Project, path: &[Id], step: i32) -> Option<u32> {
        let (symbol, frame) = self.live_timeline(project, path)?;
        crate::scenes::scene_step(&self.timeline_scenes(project, path, symbol), frame, step)
    }

    pub fn resolve_frame(&self, project: &Project, path: &[Id], label: &str) -> Option<u32> {
        let id = self.previous.get(path)?.symbol_id.as_ref()?;
        project
            .symbol(id)?
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .find(|k| k.is_navigable_label() && k.label == label)
            .map(|k| k.frame)
    }

    /// AS2 labels fold ASCII case only and resolve duplicate names to the
    /// earliest frame, regardless of the authored layer order.
    ///
    /// Resolution is read-only: a missing label must not change playback state.
    /// Hosts opt into this behavior for AS2; the strict resolver above remains
    /// the JS/AS3 boundary.
    pub fn resolve_frame_as2(&self, project: &Project, path: &[Id], label: &str) -> Option<u32> {
        if label.is_empty() {
            return None;
        }
        let id = self.previous.get(path)?.symbol_id.as_ref()?;
        project
            .symbol(id)?
            .timeline
            .layers
            .iter()
            .flat_map(|layer| &layer.keyframes)
            .filter(|key| key.is_navigable_label() && key.label.eq_ignore_ascii_case(label))
            .map(|key| key.frame)
            .min()
    }

    pub fn child_path(&self, project: &Project, parent: &[Id], name: &str) -> Option<Vec<Id>> {
        self.snapshot(project)
            .nodes
            .into_iter()
            .find(|n| {
                n.path.len() == parent.len() + 1 && n.path.starts_with(parent) && n.name == name
            })
            .map(|n| n.path)
    }
}
