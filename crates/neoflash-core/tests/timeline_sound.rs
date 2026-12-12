//! Timeline (frame) sounds: model validation and the Player's sound commands for each
//! Flash sync mode, including loops, goto/seek, stop and Restart.
use neoflash_core::{
    AuthoredPlayback, DisplayMutation, DynamicKind, FrameSound, Keyframe, Layer, LayerProperties,
    PlaybackCommand, Player, Project, ResourceUnit, SoundCommand, SoundEffect, SoundSync, Symbol,
    SymbolKind, Timeline, timeline_sound_resources,
};

fn layer(id: &str, keyframes: Vec<Keyframe>) -> Layer {
    Layer {
        id: id.into(),
        name: id.into(),
        visible: true,
        locked: false,
        keyframes,
        properties: LayerProperties::default(),
    }
}

fn key(frame: u32, sound: Option<(&str, SoundSync)>) -> Keyframe {
    Keyframe {
        frame,
        sound: sound.map(|(resource, sync)| FrameSound {
            sync,
            ..FrameSound::new(resource)
        }),
        ..Default::default()
    }
}

fn project(frame_count: u32, layers: Vec<Layer>) -> Project {
    let mut project = Project::blank();
    project.fps = 10;
    project.symbols[0].timeline = Timeline {
        frame_count,
        layers,
        scripts: vec![],
        guides: vec![],
    };
    project.resources = vec![
        ResourceUnit::from_bytes("beep", "audio/beep.wav", "audio/wav", b"RIFF....WAVE").unwrap(),
        ResourceUnit::from_bytes("song", "audio/song.mp3", "audio/mpeg", b"ID3").unwrap(),
        ResourceUnit::from_bytes("pic", "images/pic.png", "image/png", b"PNG").unwrap(),
    ];
    project.format_version = 6;
    project.validate().unwrap();
    project
}

fn linked_stream_project() -> Project {
    let mut project = project(4, vec![]);
    project.symbols.push(Symbol {
        id: "linked-sound".into(),
        name: "Linked sound".into(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            frame_count: 4,
            layers: vec![layer(
                "linked-music",
                vec![key(0, Some(("song", SoundSync::Stream)))],
            )],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: Some("LinkedSound".into()),
    });
    project.validate().unwrap();
    project
}

fn ops(commands: &[SoundCommand]) -> Vec<String> {
    commands
        .iter()
        .map(|command| match command {
            SoundCommand::Play { resource, sync, .. } => format!("play {resource} {sync:?}"),
            SoundCommand::Stop { resource } => format!("stop {resource}"),
            SoundCommand::StreamStart {
                resource, offset, ..
            } => format!("stream {resource} @{offset:.1}"),
            SoundCommand::StreamStop { .. } => "stream-stop".into(),
            SoundCommand::StopAll => "stop-all".into(),
        })
        .collect()
}

fn stream_start_channels(commands: &[SoundCommand]) -> Vec<String> {
    let mut channels: Vec<_> = commands
        .iter()
        .filter_map(|command| match command {
            SoundCommand::StreamStart { channel, .. } => Some(channel.clone()),
            _ => None,
        })
        .collect();
    channels.sort();
    channels
}

fn stream_stop_channels(commands: &[SoundCommand]) -> Vec<String> {
    let mut channels: Vec<_> = commands
        .iter()
        .filter_map(|command| match command {
            SoundCommand::StreamStop { channel } => Some(channel.clone()),
            _ => None,
        })
        .collect();
    channels.sort();
    channels
}

fn tick(player: &mut Player, project: &Project) -> Vec<String> {
    player.tick(project);
    ops(&player.drain_sound_commands())
}

#[test]
fn event_start_and_stop_fire_once_per_keyframe_entry() {
    let project = project(
        6,
        vec![
            layer(
                "fx",
                vec![
                    key(0, None),
                    key(2, Some(("beep", SoundSync::Event))),
                    key(3, Some(("song", SoundSync::Start))),
                    key(5, Some(("song", SoundSync::Stop))),
                ],
            ),
            layer("art", vec![key(0, None)]),
        ],
    );
    let mut player = Player::new(&project);
    assert!(player.drain_sound_commands().is_empty());
    assert!(tick(&mut player, &project).is_empty());
    assert_eq!(tick(&mut player, &project), ["play beep Event"]);
    assert_eq!(tick(&mut player, &project), ["play song Start"]);
    // Staying inside the span does not re-trigger.
    assert!(tick(&mut player, &project).is_empty());
    assert_eq!(tick(&mut player, &project), ["stop song"]);
    // Looping back re-enters frame 2 and plays the Event sound again (overlapping).
    assert!(tick(&mut player, &project).is_empty());
    assert!(tick(&mut player, &project).is_empty());
    assert_eq!(tick(&mut player, &project), ["play beep Event"]);
    // gotoAndPlay re-enters a keyframe; a stopped timeline triggers nothing more.
    assert!(player.control(&project, &[], PlaybackCommand::GotoAndStop(3)));
    assert_eq!(ops(&player.drain_sound_commands()), ["play song Start"]);
    assert!(tick(&mut player, &project).is_empty());
}

#[test]
fn event_sound_carries_repeat_loop_and_effect_envelope() {
    let mut sound_key = key(0, Some(("beep", SoundSync::Event)));
    let sound = sound_key.sound.as_mut().unwrap();
    sound.loops = 3;
    sound.effect = SoundEffect::FadeIn;
    let project = project(2, vec![layer("fx", vec![sound_key])]);
    let mut player = Player::new(&project);
    let commands = player.drain_sound_commands();
    assert_eq!(
        commands,
        [SoundCommand::Play {
            resource: "beep".into(),
            sync: SoundSync::Event,
            loops: 3,
            loop_forever: false,
            envelope: vec![[0.0, 0.0, 0.0], [1.0, 1.0, 1.0]],
            in_point: None,
            out_point: None,
        }]
    );
    let json = serde_json::to_value(&commands[0]).unwrap();
    assert_eq!(json["op"], "play");
    assert_eq!(json["sync"], "event");
    assert!(json.get("in_point").is_none());
    assert!(json.get("out_point").is_none());
    assert_eq!(SoundEffect::FadeLeftToRight.gains_at(0.25), (0.75, 0.25));
}

#[test]
fn stream_follows_the_playhead_through_its_span() {
    let project = project(
        10,
        vec![layer(
            "music",
            vec![
                key(0, None),
                key(2, Some(("song", SoundSync::Stream))),
                key(6, None),
            ],
        )],
    );
    let mut player = Player::new(&project);
    assert!(player.drain_sound_commands().is_empty());
    assert!(tick(&mut player, &project).is_empty());
    assert_eq!(tick(&mut player, &project), ["stream song @0.0"]);
    // Continuous playback keeps the one stream running.
    for _ in 3..6 {
        assert!(tick(&mut player, &project).is_empty());
    }
    // Leaving the span (next keyframe) stops it.
    assert_eq!(tick(&mut player, &project), ["stream-stop"]);

    // A goto into the middle of the span starts at the frame offset (frame 4 = 0.2 s at 10 fps).
    assert!(player.control(&project, &[], PlaybackCommand::GotoAndPlay(4)));
    assert_eq!(ops(&player.drain_sound_commands()), ["stream song @0.2"]);
    assert!(tick(&mut player, &project).is_empty());
    // A jump inside the span restarts the stream at the new offset.
    assert!(player.control(&project, &[], PlaybackCommand::GotoAndPlay(3)));
    assert_eq!(
        ops(&player.drain_sound_commands()),
        ["stream-stop", "stream song @0.1"]
    );
    // stop() on the timeline stops the stream; play() resumes it at the current offset.
    assert!(player.control(&project, &[], PlaybackCommand::Stop));
    assert_eq!(ops(&player.drain_sound_commands()), ["stream-stop"]);
    assert!(tick(&mut player, &project).is_empty());
    assert!(player.control(&project, &[], PlaybackCommand::Play));
    assert_eq!(ops(&player.drain_sound_commands()), ["stream song @0.1"]);
    assert!(tick(&mut player, &project).is_empty());
    // A transport pause stops streams; resuming restarts at the offset of the next frame.
    player.set_playing(false);
    assert_eq!(ops(&player.drain_sound_commands()), ["stream-stop"]);
    player.set_playing(true);
    assert_eq!(tick(&mut player, &project), ["stream song @0.3"]);
    // gotoAndStop inside the span is silent.
    assert!(player.control(&project, &[], PlaybackCommand::GotoAndStop(4)));
    assert_eq!(ops(&player.drain_sound_commands()), ["stream-stop"]);
}

#[test]
fn stream_restarts_when_the_timeline_loops_and_seek_resyncs() {
    let project = project(
        4,
        vec![layer(
            "music",
            vec![key(0, Some(("song", SoundSync::Stream)))],
        )],
    );
    let mut player = Player::new(&project);
    assert_eq!(ops(&player.drain_sound_commands()), ["stream song @0.0"]);
    for _ in 1..4 {
        assert!(tick(&mut player, &project).is_empty());
    }
    assert_eq!(
        tick(&mut player, &project),
        ["stream-stop", "stream song @0.0"]
    );
    player.seek(&project, 3);
    assert_eq!(
        ops(&player.drain_sound_commands()),
        ["stream-stop", "stream song @0.3"]
    );
    // The editor preview starting mid-span hears only the stream at its offset.
    let mut preview = AuthoredPlayback::new(&project, &project.root, 2);
    assert_eq!(
        ops(&preview.drain_sound_commands()),
        ["stream-stop", "stream song @0.2"]
    );
    preview.tick(&project);
    assert!(preview.drain_sound_commands().is_empty());
}

#[test]
fn stop_all_and_restart_silence_everything() {
    let project = project(
        3,
        vec![layer(
            "music",
            vec![key(0, Some(("song", SoundSync::Stream)))],
        )],
    );
    let mut player = Player::new(&project);
    player.drain_sound_commands();
    player.stop_all_sounds();
    assert_eq!(ops(&player.drain_sound_commands()), ["stop-all"]);
    // The stream resumes at its offset on the next frame, as Flash streams do.
    assert_eq!(tick(&mut player, &project), ["stream song @0.1"]);
    player.reset(&project);
    assert_eq!(
        ops(&player.drain_sound_commands()),
        ["stop-all", "stream song @0.0"]
    );
}

#[test]
fn linked_streams_obey_pause_stop_seek_and_reset_lifecycle() {
    let project = linked_stream_project();
    let mut player = Player::new(&project);

    // A global StopAll before the host drains the linked start must not be followed
    // by that stale start. The stream resynchronises on the next advancing frame.
    player.create_linked(&project, "LinkedSound").unwrap();
    player.stop_all_sounds();
    assert_eq!(ops(&player.drain_sound_commands()), ["stop-all"]);
    assert_eq!(tick(&mut player, &project), ["stream song @0.1"]);

    // The parent transport controls linked timelines and their stream channels.
    player.set_playing(false);
    assert_eq!(ops(&player.drain_sound_commands()), ["stream-stop"]);
    player.set_playing(true);
    assert_eq!(tick(&mut player, &project), ["stream song @0.2"]);

    // Seek retires runtime-created linked namespaces, but their host streams still
    // receive a namespaced stop before the graph forgets them.
    player.seek(&project, 0);
    assert_eq!(ops(&player.drain_sound_commands()), ["stream-stop"]);

    // Restart also retires the namespace. A linked-only active stream is enough to
    // retain the one host-global silence command after graph reset.
    player.create_linked(&project, "LinkedSound").unwrap();
    assert_eq!(ops(&player.drain_sound_commands()), ["stream song @0.0"]);
    player.reset(&project);
    assert_eq!(ops(&player.drain_sound_commands()), ["stop-all"]);
}

#[test]
fn linked_play_stop_preserves_frame_visit_and_reconciles_changed_media() {
    use neoflash_core::{
        Element, ElementKind, FrameScript, Script, ScriptLanguage, TimelineVideoSpan, VideoCommand,
        VideoDeploymentMode,
    };

    let mut project = linked_stream_project();
    project.format_version = 12;
    let path = "video/screen.mp4";
    project.resources.push(
        ResourceUnit::new_video_source(
            "screen",
            path,
            "video/mp4",
            VideoDeploymentMode::External,
            path,
        )
        .unwrap(),
    );
    let timeline = &mut project.symbol_mut("linked-sound").unwrap().timeline;
    let music = timeline.layers[0].keyframes[0].sound.take();
    timeline.layers.push(layer(
        "video-layer",
        vec![Keyframe {
            elements: vec![Element {
                id: "viewport".into(),
                kind: ElementKind::Video {
                    width: 80.,
                    height: 60.,
                },
                ..Default::default()
            }],
            ..Default::default()
        }],
    ));
    timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::JavaScript,
            source: "stop();".into(),
        },
    });
    project.validate().unwrap();
    let mut player = Player::new(&project);
    let clip = player.create_linked(&project, "LinkedSound").unwrap();
    let entry = player.drain_runtime_scripts().pop().unwrap();
    player.drain_display_events().unwrap();
    assert!(player.object_control(&project, &clip, PlaybackCommand::Stop));
    assert!(player.drain_sound_commands().is_empty());
    assert!(player.drain_video_commands().is_empty());

    // Editing the current key can introduce the very first stream between
    // clock controls. No tick or frame re-entry is needed to start it.
    let layers = &mut project.symbol_mut("linked-sound").unwrap().timeline.layers;
    layers[0].keyframes[0].sound = music;
    layers[1].keyframes[0].video = Some(TimelineVideoSpan::external("screen", path));
    project.validate().unwrap();
    assert!(player.object_control(&project, &clip, PlaybackCommand::Play));
    assert_eq!(ops(&player.drain_sound_commands()), ["stream song @0.0"]);
    let commands = player.drain_video_commands();
    let [
        VideoCommand::SeekAndPresent {
            playing: true,
            channel,
            target_path,
            ..
        },
    ] = commands.as_slice()
    else {
        panic!("expected one playing video stream, got {commands:?}");
    };
    let viewport = player.object_ref(target_path).unwrap();
    assert!(player.object_control(&project, &clip, PlaybackCommand::Stop));
    assert_eq!(ops(&player.drain_sound_commands()), ["stream-stop"]);
    assert!(matches!(
        player.drain_video_commands().as_slice(),
        [VideoCommand::SeekAndPresent { playing: false, channel: ch, .. }] if ch == channel
    ));
    assert!(player.object_control(&project, &clip, PlaybackCommand::Play));
    player.drain_sound_commands();
    player.drain_video_commands();

    // The last stream key can disappear while a channel is still active.
    let layers = &mut project.symbol_mut("linked-sound").unwrap().timeline.layers;
    layers[0].keyframes[0].sound = None;
    layers[1].keyframes[0].video = None;
    assert!(player.object_control(&project, &clip, PlaybackCommand::Stop));
    assert_eq!(ops(&player.drain_sound_commands()), ["stream-stop"]);
    assert!(matches!(
        player.drain_video_commands().as_slice(),
        [VideoCommand::StopChannel { channel: ch }] if ch == channel
    ));
    assert_eq!(player.object_ref(target_path), Some(viewport));
    assert!(player.is_runtime_dispatch_current(&project, &entry));
    assert!(player.drain_runtime_scripts().is_empty());
    assert!(player.drain_display_events().unwrap().events.is_empty());
}

#[test]
fn linked_stream_created_while_parent_paused_waits_for_advance() {
    let mut project = linked_stream_project();
    project
        .symbols
        .iter_mut()
        .find(|symbol| symbol.linkage_id.as_deref() == Some("LinkedSound"))
        .unwrap()
        .timeline
        .layers
        .push(layer(
            "linked-event",
            vec![key(0, Some(("beep", SoundSync::Event)))],
        ));
    project.validate().unwrap();
    let mut player = Player::new(&project);
    player.set_playing(false);

    player.create_linked(&project, "LinkedSound").unwrap();
    let paused_commands = player.drain_sound_commands();
    assert!(
        paused_commands.is_empty(),
        "paused creation must suppress both frame-event playback and stream starts"
    );

    player.set_playing(true);
    assert!(player.drain_sound_commands().is_empty());
    player.tick(&project);
    let resumed_commands = player.drain_sound_commands();
    assert_eq!(ops(&resumed_commands), ["stream song @0.1"]);
    assert_eq!(stream_start_channels(&resumed_commands).len(), 1);
}

#[test]
fn linked_stream_channels_match_exactly_across_namespaces() {
    let project = linked_stream_project();
    let mut player = Player::new(&project);
    player.create_linked(&project, "LinkedSound").unwrap();
    player.create_linked(&project, "LinkedSound").unwrap();

    let starts = stream_start_channels(&player.drain_sound_commands());
    assert_eq!(starts.len(), 2);
    assert_ne!(starts[0], starts[1]);

    player.set_playing(false);
    let pause_commands = player.drain_sound_commands();
    assert_eq!(stream_stop_channels(&pause_commands), starts);

    player.set_playing(true);
    player.tick(&project);
    let resumed_starts = stream_start_channels(&player.drain_sound_commands());
    assert_eq!(resumed_starts, starts);

    player.seek(&project, 0);
    let seek_commands = player.drain_sound_commands();
    assert_eq!(stream_stop_channels(&seek_commands), starts);
}

#[test]
fn loader_replacement_retires_linked_stream_with_exact_stop_channel() {
    let project = linked_stream_project();
    let mut player = Player::new(&project);
    let target = player.create_display(DynamicKind::MovieClip).unwrap();
    let linked = player.create_linked(&project, "LinkedSound").unwrap();
    player
        .display_mutate(
            &project,
            DisplayMutation::Add {
                parent: target.clone(),
                child: linked.clone(),
                index: None,
            },
        )
        .unwrap();

    let starts = stream_start_channels(&player.drain_sound_commands());
    assert_eq!(starts.len(), 1);

    player
        .loader_replace(&project, &target, None, true)
        .unwrap();
    let retirement_commands = player.drain_sound_commands();
    assert_eq!(stream_stop_channels(&retirement_commands), starts);
    assert!(!player.object_alive(&linked));
}

#[test]
fn sounds_in_nested_movie_clips_and_guide_layers() {
    use neoflash_core::{Element, ElementKind, InstancePlayback, LayerRole, Symbol, SymbolKind};
    let mut project = project(4, vec![]);
    project.symbols.push(Symbol {
        id: "clip".into(),
        name: "clip".into(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            frame_count: 2,
            layers: vec![layer(
                "clip-fx",
                vec![key(1, Some(("beep", SoundSync::Event)))],
            )],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    let instance = Element {
        id: "inst".into(),
        name: "inst".into(),
        transform: Default::default(),
        kind: ElementKind::Instance {
            symbol_id: "clip".into(),
            playback: InstancePlayback::Independent,
        },
        scripts: vec![],
        accessibility: None,
        ..Element::default()
    };
    let mut guide = layer("guide", vec![key(0, Some(("song", SoundSync::Event)))]);
    guide.properties.role = LayerRole::Guide;
    project.symbols[0].timeline.layers = vec![
        guide,
        layer(
            "art",
            vec![Keyframe {
                frame: 0,
                elements: vec![instance],
                ..Default::default()
            }],
        ),
    ];
    project.validate().unwrap();
    let mut player = Player::new(&project);
    assert!(
        player.drain_sound_commands().is_empty(),
        "guide layers are not published"
    );
    assert_eq!(tick(&mut player, &project), ["play beep Event"]);
    assert_eq!(
        timeline_sound_resources(&project),
        ["beep"],
        "hosts should preload only sound layers that playback can publish"
    );
}

#[test]
fn validation_requires_an_audio_resource_and_format_6() {
    let mut project = project(
        2,
        vec![layer("fx", vec![key(0, Some(("beep", SoundSync::Event)))])],
    );
    let json = project.to_json().unwrap();
    assert!(json.contains("\"sound\""));
    assert!(
        !json.contains("\"sync\""),
        "Event sync and defaults are not serialized"
    );
    assert_eq!(Project::from_json(&json).unwrap(), project);
    // Older documents without sounds still parse with the field absent.
    let legacy = r#"{"frame":0,"elements":[],"tween":null,"label":""}"#;
    assert_eq!(
        serde_json::from_str::<Keyframe>(legacy).unwrap().sound,
        None
    );
    let parsed: FrameSound = serde_json::from_str(r#"{"resource":"beep"}"#).unwrap();
    assert_eq!(parsed, FrameSound::new("beep"));

    let sound = |p: &mut Project| {
        p.symbols[0].timeline.layers[0].keyframes[0]
            .sound
            .as_mut()
            .unwrap()
            .resource = "pic".into();
    };
    sound(&mut project);
    assert!(
        project
            .validate()
            .unwrap_err()
            .to_string()
            .contains("not audio")
    );
    project.symbols[0].timeline.layers[0].keyframes[0]
        .sound
        .as_mut()
        .unwrap()
        .resource = "missing".into();
    assert!(
        project
            .validate()
            .unwrap_err()
            .to_string()
            .contains("does not exist")
    );
    project.symbols[0].timeline.layers[0].keyframes[0]
        .sound
        .as_mut()
        .unwrap()
        .resource = "beep".into();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .sound
        .as_mut()
        .unwrap()
        .loops = 0;
    assert!(
        project
            .validate()
            .unwrap_err()
            .to_string()
            .contains("repeat count")
    );
    project.symbols[0].timeline.layers[0].keyframes[0]
        .sound
        .as_mut()
        .unwrap()
        .loops = 1;
    project.format_version = 5;
    assert!(project.uses_format_6());
    assert!(
        project
            .validate()
            .unwrap_err()
            .to_string()
            .contains("frame sounds")
    );
    project.upgrade_format_for_features();
    assert_eq!(project.format_version, 6);
}

#[test]
fn custom_stereo_sound_envelope_emits_points_and_validates_bounds() {
    use neoflash_core::SoundEffect;
    let pts = vec![[0.0, 0.2, 0.9], [0.5, 1.0, 0.3], [1.0, 0.0, 0.8]];
    let mut proj = project(
        4,
        vec![layer("fx", vec![key(0, Some(("beep", SoundSync::Event)))])],
    );
    {
        let sound = proj.symbols[0].timeline.layers[0].keyframes[0]
            .sound
            .as_mut()
            .unwrap();
        sound.effect = SoundEffect::Custom;
        sound.envelope = Some(pts.clone());
        let (gl, gr) = sound.gains_at(0.25);
        assert!((gl - 0.6).abs() < 1e-9 && (gr - 0.6).abs() < 1e-9);
    }
    assert!(proj.uses_format_7());
    assert!(
        proj.validate().is_err(),
        "format 6 rejects custom envelopes"
    );
    proj.upgrade_format_for_features();
    assert_eq!(proj.format_version, 7);
    proj.validate().unwrap();

    let mut player = Player::new(&proj);
    let cmds = player.drain_sound_commands();
    assert!(matches!(
        cmds.as_slice(),
        [SoundCommand::Play { envelope, .. }] if *envelope == pts
    ));

    let round_trip = Project::from_json(&proj.to_json().unwrap()).unwrap();
    assert_eq!(round_trip, proj);

    // Reject empty, >32 points, unsorted timestamps, and out-of-range gains.
    for bad in [
        vec![],
        (0..33).map(|i| [i as f64 / 32.0, 1.0, 1.0]).collect(),
        vec![[0.6, 1.0, 1.0], [0.2, 1.0, 1.0]],
        vec![[0.0, 1.5, 0.5]],
    ] {
        let mut invalid = proj.clone();
        invalid.symbols[0].timeline.layers[0].keyframes[0]
            .sound
            .as_mut()
            .unwrap()
            .envelope = Some(bad);
        assert!(invalid.validate().is_err());
    }
}

#[test]
fn frame_sound_trim_points_validate_format_7_and_emit_on_commands() {
    let mut proj = project(
        4,
        vec![
            layer("fx", vec![key(0, Some(("beep", SoundSync::Event)))]),
            layer("music", vec![key(0, Some(("song", SoundSync::Stream)))]),
        ],
    );
    {
        let fx = proj.symbols[0].timeline.layers[0].keyframes[0]
            .sound
            .as_mut()
            .unwrap();
        fx.in_point = Some(0.15);
        fx.out_point = Some(0.65);
        let stream = proj.symbols[0].timeline.layers[1].keyframes[0]
            .sound
            .as_mut()
            .unwrap();
        stream.in_point = Some(0.25);
        stream.out_point = Some(1.25);
    }
    assert!(proj.uses_format_7());
    assert!(
        proj.validate().is_err(),
        "format 6 rejects sound trim points"
    );
    proj.upgrade_format_for_features();
    assert_eq!(proj.format_version, 7);
    proj.validate().unwrap();

    let mut player = Player::new(&proj);
    let cmds = player.drain_sound_commands();
    assert!(matches!(
        cmds.as_slice(),
        [
            SoundCommand::Play {
                in_point: Some(inp1),
                out_point: Some(outp1),
                ..
            },
            SoundCommand::StreamStart {
                in_point: Some(inp2),
                out_point: Some(outp2),
                ..
            }
        ] if (*inp1 - 0.15).abs() < 1e-9
            && (*outp1 - 0.65).abs() < 1e-9
            && (*inp2 - 0.25).abs() < 1e-9
            && (*outp2 - 1.25).abs() < 1e-9
    ));

    let round_trip = Project::from_json(&proj.to_json().unwrap()).unwrap();
    assert_eq!(round_trip, proj);

    for (bad_in, bad_out) in [
        (Some(-0.1), None),
        (None, Some(-0.5)),
        (Some(0.8), Some(0.8)),
        (Some(0.9), Some(0.4)),
        (Some(f64::NAN), None),
        (None, Some(100_000.0)),
    ] {
        let mut invalid = proj.clone();
        let sound = invalid.symbols[0].timeline.layers[0].keyframes[0]
            .sound
            .as_mut()
            .unwrap();
        sound.in_point = bad_in;
        sound.out_point = bad_out;
        assert!(invalid.validate().is_err());
    }
}

#[test]
fn pure_wav_and_pcm_waveform_peaks_extract_stereo_envelope_and_trim_slices() {
    use neoflash_core::{sample_waveform_peaks, wav_waveform_peaks};

    // Synthesize 400 stereo frames at 1000 Hz (0.4 s):
    // First 200 frames: L = +0.5, R = -0.25; Next 200 frames: L = -1.0, R = +0.75.
    let mut wav = b"RIFF".to_vec();
    let frames = 400usize;
    let mut pcm = Vec::with_capacity(frames * 4);
    for f in 0..frames {
        let (l, r): (i16, i16) = if f < 200 {
            (16_384, -8_192)
        } else {
            (-32_768, 24_576)
        };
        pcm.extend_from_slice(&l.to_le_bytes());
        pcm.extend_from_slice(&r.to_le_bytes());
    }
    wav.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&2u16.to_le_bytes()); // stereo
    wav.extend_from_slice(&1000u32.to_le_bytes()); // 1000 Hz
    wav.extend_from_slice(&4000u32.to_le_bytes()); // byte rate
    wav.extend_from_slice(&4u16.to_le_bytes()); // block align
    wav.extend_from_slice(&16u16.to_le_bytes()); // bits
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    wav.extend_from_slice(&pcm);

    let peaks = wav_waveform_peaks(&wav, 4).unwrap();
    assert_eq!(peaks.channels, 2);
    assert_eq!(peaks.sample_rate, 1000);
    assert_eq!(peaks.frames, 400);
    assert!((peaks.duration - 0.4).abs() < 1e-9);
    assert_eq!(peaks.buckets(), 4);
    assert!((peaks.left[0][1] - 0.5).abs() < 1e-4);
    assert!((peaks.right[0][0] - (-0.25)).abs() < 1e-4);
    assert!((peaks.left[2][0] - (-1.0)).abs() < 1e-4);
    assert!((peaks.right[2][1] - 0.75).abs() < 1e-4);
    assert!((peaks.peak_amplitude(0, 2) - 1.0).abs() < 1e-4);
    assert!((peaks.peak_amplitude(1, 2) - 0.75).abs() < 1e-4);
    assert_eq!(peaks.slice_range(Some(0.1), Some(0.3)), 1..3);

    let mono = sample_waveform_peaks(&[0.0, 0.4, -0.8, 0.2], 1, 100, 2).unwrap();
    assert!(mono.right.is_empty());
    assert_eq!(mono.buckets(), 2);
    assert!((mono.peak_amplitude(0, 1) - 0.8).abs() < 1e-6);
}

#[test]
fn format_6_frame_sound_without_trim_loads_cleanly_and_seek_emits_trimmed_stream_offset() {
    let base = project(
        12,
        vec![
            layer("fx", vec![key(0, Some(("beep", SoundSync::Start)))]),
            layer("music", vec![key(2, Some(("song", SoundSync::Stream)))]),
        ],
    );
    assert_eq!(base.format_version, 6);
    let raw_v6 = base.to_json().unwrap();
    assert!(
        !raw_v6.contains("in_point") && !raw_v6.contains("out_point"),
        "untrimmed format-6 sound omits trim fields on disk"
    );
    let loaded_v6 = Project::from_json(&raw_v6).unwrap();
    loaded_v6.validate().unwrap();
    assert_eq!(loaded_v6.format_version, 6);
    assert_eq!(
        loaded_v6.symbols[0].timeline.layers[0].keyframes[0]
            .sound
            .as_ref()
            .map(|s| (s.in_point, s.out_point)),
        Some((None, None))
    );

    let mut trimmed = loaded_v6;
    {
        let stream = trimmed.symbols[0].timeline.layers[1].keyframes[0]
            .sound
            .as_mut()
            .unwrap();
        stream.in_point = Some(0.2);
        stream.out_point = Some(0.9);
    }
    trimmed.upgrade_format_for_features();
    assert_eq!(trimmed.format_version, 7);
    trimmed.validate().unwrap();

    let mut player = Player::new(&trimmed);
    let _ = player.drain_sound_commands();
    player.seek(&trimmed, 8);
    let cmds = player.drain_sound_commands();
    assert!(matches!(
        cmds.as_slice(),
        [SoundCommand::StreamStart {
            resource,
            offset,
            in_point: Some(inp),
            out_point: Some(outp),
            ..
        }] if resource == "song"
            && (*offset - (6.0 / 10.0)).abs() < 1e-9
            && (*inp - 0.2).abs() < 1e-9
            && (*outp - 0.9).abs() < 1e-9
    ));
}
