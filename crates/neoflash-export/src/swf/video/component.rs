//! An imported AS2 FLVPlayback shell may contain the class registrations and
//! nested VideoPlayer artwork, but no mx.video class definitions. Bind only
//! that layout to a local, native NetStream implementation.

use super::*;
use neoflash_core::Script;

fn has_path(expr: &SwfExpr, path: &[&str]) -> bool {
    match (expr, path) {
        (SwfExpr::Ident(value), [name]) => value == name,
        (SwfExpr::Member(object, member), [prefix @ .., name]) => {
            member == name && has_path(object, prefix)
        }
        _ => false,
    }
}

fn registers(symbol: &Symbol, name: &str) -> bool {
    if symbol.kind != SymbolKind::MovieClip || symbol.class_name.is_some() {
        return false;
    }
    symbol.timeline.scripts.iter().any(|frame| {
        let source = &frame.script.source;
        if frame.frame != 0 || !source.contains(name) || !source.contains("registerClass") {
            return false;
        }
        let Ok(statements) = parse_swf_statements_strict(source, false) else {
            return false;
        };
        statements.iter().any(|stmt| {
            let SwfStmt::Expr(SwfExpr::Call { callee, args }) = stmt else {
                return false;
            };
            let [SwfExpr::Str(link), class] = args.as_slice() else {
                return false;
            };
            link == name
                && has_path(callee, &["Object", "registerClass"])
                && has_path(class, &["mx", "video", name])
        })
    })
}

pub(super) fn player<'a>(
    project: &'a Project,
    symbol: &Symbol,
    options: &SwfPublishOptions,
) -> Option<&'a Symbol> {
    if options.profile.is_avm2() || options.scriptless_mode {
        return None;
    }
    component_player(project, symbol)
}

fn component_player<'a>(project: &'a Project, symbol: &Symbol) -> Option<&'a Symbol> {
    if !registers(symbol, "FLVPlayback")
        || project.sources.iter().any(|s| {
            s.path
                .replace('\\', "/")
                .ends_with("mx/video/FLVPlayback.as")
                || s.source.contains("class mx.video.FLVPlayback")
        })
    {
        return None;
    }
    let elements = || {
        symbol
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
    };
    if !elements().any(|e| e.name == "boundingBox_mc") {
        return None;
    }
    elements().find_map(|el| {
        let ElementKind::Instance { symbol_id, .. } = &el.kind else {
            return None;
        };
        let player = project.symbol(symbol_id)?;
        (registers(player, "VideoPlayer")
            && player.timeline.layers.iter().any(|l| {
                l.keyframes.iter().any(|k| {
                    k.frame == 0
                        && k.video.is_none()
                        && k.elements.iter().any(|e| {
                            e.name == "_video" && matches!(e.kind, ElementKind::Video { .. })
                        })
                })
            }))
        .then_some(player)
    })
}

/// An AS2 component distributed with a stopped bounds frame and a second
/// frame containing the helper player and icon. The latter is library artwork
/// and must not cycle into nested Stage playback when scripts are disabled.
pub fn is_stopped_flv_playback_shell(project: &Project, symbol: &Symbol) -> bool {
    if symbol.timeline.frame_count != 2 {
        return false;
    }
    let Some(player) = component_player(project, symbol) else {
        return false;
    };
    let has_helper_frame = symbol.timeline.layers.iter().flat_map(|l| &l.keyframes).any(|k| {
        k.frame == 1 && k.elements.iter().any(|e| matches!(&e.kind, ElementKind::Instance { symbol_id, .. } if symbol_id == &player.id))
    });
    has_helper_frame && symbol.timeline.scripts.iter().any(|frame| {
        frame.frame == 0
            && matches!(frame.script.language, ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2)
            && parse_swf_statements_strict(&frame.script.source, false).is_ok_and(|stmts| {
                stmts.iter().any(|stmt| matches!(stmt, SwfStmt::Expr(SwfExpr::Call { callee, args })
                    if args.is_empty() && (has_path(callee, &["stop"]) || has_path(callee, &["this", "stop"]))))
            })
    })
}

fn event(kind: &str, body: &str) -> ObjectScript {
    ObjectScript {
        event: ObjectEvent::Load,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: format!("// onClipEvent({kind})\n{body}"),
        },
    }
}

// Flash component parameter records become ordinary Load scripts on FLA
// import. Only move literal options to Initialize so user Load actions keep
// their lifecycle and parent frame assignments win over the initial defaults.
fn is_component_settings(script: &ObjectScript) -> bool {
    if script.event != ObjectEvent::Load || !script.script.source.contains("this.contentPath") {
        return false;
    }
    let Ok(statements) = parse_swf_statements_strict(&script.script.source, false) else {
        return false;
    };
    statements.iter().all(|stmt| {
        let SwfStmt::Assign {
            target: SwfLValue::Member(receiver, property),
            op: SwfAssignOp::Assign,
            value,
        } = stmt
        else {
            return false;
        };
        let option = matches!(
            property.as_str(),
            "autoPlay"
                | "autoRewind"
                | "autoSize"
                | "bufferTime"
                | "contentPath"
                | "cuePoints"
                | "isLive"
                | "maintainAspectRatio"
                | "skin"
                | "skinAutoHide"
                | "totalTime"
                | "volume"
        ) || property.starts_with("version_");
        let literal = matches!(
            value,
            SwfExpr::Int(_) | SwfExpr::Float(_) | SwfExpr::Str(_) | SwfExpr::Bool(_)
        ) || matches!(value, SwfExpr::ArrayLit(a) if a.is_empty());
        option && literal && has_path(receiver, &["this"])
    })
}

fn scripts(link: &str, authored: &[ObjectScript]) -> Vec<ObjectScript> {
    let mut scripts = vec![
        event("initialize", &INIT.replace("@VIDEO@", link)),
        event("enterFrame", "this.__nfVideoTick();"),
        event("unload", "this.__nfVideoClose();"),
    ];
    scripts.extend(authored.iter().map(|script| {
        if is_component_settings(script) {
            event("initialize", &script.script.source)
        } else {
            script.clone()
        }
    }));
    scripts
}

pub(super) fn preflight(project: &Project, report: &mut FlaCompatibilityReport, location: &str) {
    match encode_clip_actions(project, &scripts("player", &[]), false) {
        Ok(_) => report.push(
            "swf_avm1_flv_playback",
            FlaCompatibilityCategory::MediaAndSound,
            FlaCompatibilityStatus::Approximated,
            location,
            "The imported FLVPlayback shell uses progressive NetStream playback. Keep its external URLs available and use a codec supported by the target player. H.264 requires Flash Player 9.0.115 or later. Custom skins, RTMP, playlists, cue-point controls and multiple players require the original mx.video implementation.",
        ),
        Err(error) => report.push(
            "swf_avm1_flv_playback",
            FlaCompatibilityCategory::MediaAndSound,
            FlaCompatibilityStatus::Blocking,
            location,
            format!("Cannot compile the FLVPlayback NetStream controls: {error}"),
        ),
    }
}

pub(in crate::swf) struct Component {
    link: String,
    // Held placements are sampled on every frame. Compile each set of
    // authored options and listeners once for this component.
    actions: HashMap<String, Vec<u8>>,
}

impl SwfDictionaryCompiler<'_> {
    pub(in crate::swf) fn register_video_player(&mut self, symbol: &Symbol) {
        let Some(player) = player(self.project, symbol, self.options) else {
            return;
        };
        let Some(&id) = self.symbol_char_ids.get(&player.id) else {
            return;
        };
        // Generate a private linkage, never splice an authored name into code.
        let mut link = format!("__nfVideoPlayer{id}");
        while self.avm1_exports.iter().any(|(_, alias)| alias == &link)
            || self
                .project
                .symbols
                .iter()
                .any(|s| s.linkage_id.as_ref() == Some(&link))
        {
            link.push('_');
        }
        self.avm1_exports.push((id, link.clone()));
        self.video_players.insert(
            symbol.id.clone(),
            Component {
                link,
                actions: HashMap::new(),
            },
        );
    }

    pub(in crate::swf) fn placement_actions(
        &mut self,
        element: &Element,
    ) -> Result<Option<Vec<u8>>, String> {
        if let ElementKind::Instance { symbol_id, .. } = &element.kind
            && let Some(component) = self.video_players.get_mut(symbol_id)
        {
            let key = button_scripts_variant_key(&element.scripts);
            if let Some(actions) = component.actions.get(&key) {
                return Ok(Some(actions.clone()));
            }
            let scripts = scripts(&component.link, &element.scripts);
            let actions =
                encode_clip_actions(self.project, &scripts, self.options.movie.omit_trace)?;
            if let Some(bytes) = &actions {
                component.actions.insert(key, bytes.clone());
            }
            return Ok(actions);
        }
        encode_clip_actions(
            self.project,
            &element.scripts,
            self.options.movie.omit_trace,
        )
    }
}

// This is AS2 target code, compiled by the same AVM1 emitter as authored
// actions. It runs in the component instance; no shared global or JavaScript
// host is needed. Progress, media time and completion come from NetStream.
const INIT: &str = r#"
this.__nfListeners = new Object();
this.activeVideoPlayerIndex = 0;
this.state = "disconnected";
this.bytesLoaded = 0;
this.bytesTotal = 0;
this.playheadTime = 0;
this.playheadUpdateInterval = 250;
this.progressInterval = 250;
this.autoPlay = true;
this.autoRewind = false;
this.volume = 100;
this.contentPath = "";
this.__nfSource = "";
this.getVideoPlayer = function(index) {
    if (index != undefined && index != 0) { return undefined; }
    if (!this.__nfPlayer) {
        this.attachMovie("@VIDEO@", "__nfPlayer", this.getNextHighestDepth());
    }
    return this.__nfPlayer;
};
this.addEventListener = function(type, listener) {
    if (!this.__nfListeners[type]) { this.__nfListeners[type] = []; }
    var list = this.__nfListeners[type];
    var i = 0;
    while (i < list.length) {
        if (list[i] == listener) { return; }
        i++;
    }
    list.push(listener);
};
this.removeEventListener = function(type, listener) {
    var list = this.__nfListeners[type];
    var i = 0;
    while (i < list.length) {
        if (list[i] == listener) { list.splice(i,1); return; }
        i++;
    }
};
this.__nfNotify = function(type, info) {
    var list = this.__nfListeners[type];
    if (!list) { return; }
    var event = {type:type, target:this, vp:0, state:this.state, playheadTime:this.playheadTime, bytesLoaded:this.bytesLoaded, bytesTotal:this.bytesTotal, info:info};
    var copy = list.slice();
    var i = 0;
    while (i < copy.length) {
        var listener = copy[i];
        if (typeof(listener) == "function") { listener(event); }
        else if (listener[type]) { listener[type](event); }
        i++;
    }
};
this.__nfState = function(value) {
    if (this.state != value) {
        this.state = value;
        this.__nfNotify("stateChange");
    }
};
this.__nfStatus = function(info) {
    var owner = this.__nfOwner;
    if (!owner) { return; }
    if (info.code == "NetStream.Play.Stop") {
        owner.playheadTime = this.time;
        owner.__nfNotify("playheadUpdate");
        owner.__nfEnded = true;
        owner.__nfState("stopped");
        owner.__nfNotify("complete");
        if (owner.autoRewind && owner.__nfEnded) { owner.seek(0); }
    } else if (info.level == "error") {
        owner.__nfState("connectionError");
    }
};
this.__nfMetadata = function(info) {
    var owner = this.__nfOwner;
    if (!owner) { return; }
    if (info.duration > 0) { owner.totalTime = info.duration; }
    if (info.width > 0 && info.height > 0) {
        owner.__nfSize = info;
        owner.__nfSized = false;
    }
    owner.__nfNotify("metadataReceived", info);
};
this.__nfFit = function() {
    var box = this.boundingBox_mc;
    var sx = Math.abs(this._xscale) / 100;
    var sy = Math.abs(this._yscale) / 100;
    if (!box || sx == 0 || sy == 0) { return; }
    var width = box._width;
    var height = box._height;
    var size = this.__nfSize;
    if (size && (this.autoSize || this.maintainAspectRatio)) {
        var factor = 1;
        if (!this.autoSize) {
            factor = Math.min(width * sx / size.width, height * sy / size.height);
        }
        width = factor * size.width / sx;
        height = factor * size.height / sy;
    }
    this.__nfPlayer._width = width;
    this.__nfPlayer._height = height;
    this.__nfPlayer._x = box._x + (box._width - width) / 2;
    this.__nfPlayer._y = box._y + (box._height - height) / 2;
    this.__nfSized = true;
};
this.__nfVideoClose = function() {
    var stream = this.__nfStream;
    if (stream) {
        stream.__nfOwner = null;
        stream.pause(true);
        stream.close();
        this.__nfConnection.close();
        this.__nfStream = null;
    }
};
this.__nfOpen = function(playing) {
    this.__nfVideoClose();
    this.__nfSource = this.contentPath;
    this.__nfEnded = false;
    this.__nfReady = false;
    this.__nfSized = false;
    this.__nfSize = null;
    this.__nfProgress = -1;
    this.__nfLastTime = 0;
    this.__nfLastProgress = 0;
    this.bytesLoaded = 0;
    this.bytesTotal = 0;
    this.playheadTime = 0;
    if (!this.__nfSource) { this.__nfState("disconnected"); return; }
    var player = this.getVideoPlayer(0);
    this.__nfConnection = new NetConnection();
    this.__nfConnection.connect(null);
    var stream = new NetStream(this.__nfConnection);
    this.__nfStream = stream;
    stream.__nfOwner = this;
    stream.onStatus = this.__nfStatus;
    stream.onMetaData = this.__nfMetadata;
    if (this.bufferTime >= 0) { stream.setBufferTime(this.bufferTime); }
    player._video.attachVideo(stream);
    player.attachAudio(stream);
    this.__nfSound = new Sound(player);
    this.__nfSound.setVolume(this.volume);
    this.__nfVolume = this.volume;
    stream.play(this.__nfSource);
    if (playing) { this.__nfState("playing"); }
    else { stream.pause(true); this.__nfState("paused"); }
};
this.load = function(path) {
    if (path != undefined) { this.contentPath = path; }
    this.__nfOpen(false);
};
this.play = function(path) {
    if (path != undefined) { this.contentPath = path; }
    if (!this.__nfStream || this.__nfSource != this.contentPath) { this.__nfOpen(true); return; }
    if (this.__nfEnded) { this.seek(0); }
    this.__nfStream.pause(false);
    this.__nfState("playing");
};
this.pause = function() {
    this.__nfStream.pause(true);
    this.__nfState("paused");
};
this.seek = function(seconds) {
    this.__nfEnded = false;
    this.__nfStream.seek(seconds);
};
this.stop = function() {
    this.__nfStream.pause(true);
    this.seek(0);
    this.__nfState("stopped");
};
this.__nfVideoTick = function() {
    if (this.contentPath != this.__nfSource) { this.__nfOpen(this.autoPlay); }
    var stream = this.__nfStream;
    if (!stream) { return; }
    if (!this.__nfSized) { this.__nfFit(); }
    if (this.volume != this.__nfVolume) {
        this.__nfSound.setVolume(this.volume);
        this.__nfVolume = this.volume;
    }
    var now = getTimer();
    this.bytesLoaded = stream.bytesLoaded;
    this.bytesTotal = stream.bytesTotal;
    this.playheadTime = stream.time;
    if (!this.__nfReady && this.bytesLoaded > 0) {
        this.__nfReady = true;
        this.__nfNotify("ready");
    }
    if (this.bytesLoaded > 0 && this.bytesLoaded != this.__nfProgress &&
       (now - this.__nfLastProgress >= this.progressInterval || this.bytesLoaded == this.bytesTotal)) {
        this.__nfLastProgress = now;
        this.__nfProgress = this.bytesLoaded;
        this.__nfNotify("progress");
    }
    if (this.state == "playing" && now - this.__nfLastTime >= this.playheadUpdateInterval) {
        this.__nfLastTime = now;
        this.__nfNotify("playheadUpdate");
    }
};
"#;
