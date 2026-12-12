use super::*;

fn viewport(name: &str, width: f64, height: f64) -> Element {
    Element {
        id: format!("id-{name}"),
        name: name.into(),
        kind: ElementKind::Video { width, height },
        ..Element::default()
    }
}

fn root_timeline(project: &mut Project) -> &mut Timeline {
    let root = project.root.clone();
    &mut project.symbol_mut(&root).unwrap().timeline
}

fn avm1_options() -> SwfPublishOptions {
    SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer8Avm1,
        compression: SwfCompression::UncompressedFws,
        ..Default::default()
    }
}

#[test]
fn empty_video_uses_a_real_dictionary_character_and_independent_named_placements() {
    let mut project = Project::blank();
    project.script_language = Some(ScriptLanguage::ActionScript2);
    let timeline = root_timeline(&mut project);
    timeline.layers[0].keyframes[0].elements = vec![
        viewport("playerA", 320., 180.),
        viewport("playerB", 320., 180.),
        viewport("playerC", 160., 120.),
    ];
    let options = avm1_options();
    let mut compiler = SwfDictionaryCompiler::new(&project, &options);
    let elements = &project.symbol(&project.root).unwrap().timeline.layers[0].keyframes[0].elements;
    let ids = elements
        .iter()
        .map(|el| {
            compiler
                .ensure_timeline_element_character(el, None)
                .unwrap()
                .unwrap()
        })
        .collect::<Vec<_>>();
    assert_eq!(ids, [1, 1, 2]);
    assert_eq!(
        compiler.root_tags.buf,
        [
            0x0a, 0x0f, 1, 0, 0, 0, 64, 1, 180, 0, 0, 0, 0x0a, 0x0f, 2, 0, 0, 0, 160, 0, 120, 0, 0,
            0,
        ]
    );

    for profile in [
        SwfPublishProfile::FlashPlayer8Avm1,
        SwfPublishProfile::FlashPlayer9Avm2,
        SwfPublishProfile::FlashPlayer10Avm2,
    ] {
        let options = SwfPublishOptions {
            profile,
            ..avm1_options()
        };
        let (bytes, report) = publish_swf_bytes(&project, &options).unwrap();
        assert!(report.can_proceed());
        for name in [b"playerA\0", b"playerB\0", b"playerC\0"] {
            assert!(bytes.windows(name.len()).any(|w| w == name));
        }
        neoflash_import::verify_swf_publication(&bytes, 0).unwrap();
    }
}

#[test]
fn viewport_pixel_extents_preserve_authored_geometry_and_reject_invalid_values() {
    let mut element = viewport("screen", 10.25, 4.75);
    element.transform.rotation = 90.;
    element.transform.scale_x = -2.;
    element.transform.x = 2.;
    let [_, b, c, _, x, _] = placement_matrix(&element);
    assert_eq!(dimensions(10.25, 4.75), Ok((11, 5)));
    assert_eq!(b * 11., -20.5);
    assert_eq!(c * 5., -4.75);
    assert_eq!(x, 2.);
    assert_eq!(dimensions(0., 0.), Ok((1, 1)));
    assert_eq!(placement_matrix(&viewport("collapsed", 0., 1.))[0], 0.);
    for value in [-1., f64::NAN, f64::INFINITY, 65536.] {
        assert!(dimensions(5., value).is_err());
    }
    let mut project = Project::blank();
    root_timeline(&mut project).layers[0].keyframes[0]
        .elements
        .push(viewport("invalid", 65536., 10.));
    let report = preflight_swf_publish(&project, &avm1_options());
    assert!(
        report
            .items
            .iter()
            .any(|entry| entry.code == "swf_video_dimensions" && entry.disposition.is_blocking())
    );
}

#[test]
fn avm1_video_stream_script_survives_and_unsupported_embedded_spans_still_block() {
    let mut project = Project::blank();
    project.script_language = Some(ScriptLanguage::ActionScript2);
    let timeline = root_timeline(&mut project);
    timeline.layers[0].keyframes[0]
        .elements
        .push(viewport("screen", 160., 120.));
    timeline.scripts.push(neoflash_core::FrameScript {
        frame: 0, layer: None,
        script: neoflash_core::Script {
            language: ScriptLanguage::ActionScript2,
            source: "var connection = new NetConnection(); connection.connect(null); var stream = new NetStream(connection); screen.attachVideo(stream); stream.play(\"clip.flv\");".into(),
        },
    });
    let (bytes, _) = publish_swf_bytes(&project, &avm1_options()).unwrap();
    for token in ["NetConnection", "NetStream", "attachVideo", "clip.flv"] {
        assert!(bytes.windows(token.len()).any(|w| w == token.as_bytes()));
    }
    root_timeline(&mut project).layers[0].keyframes[0].video =
        Some(neoflash_core::TimelineVideoSpan::embedded("missing"));
    let report = preflight_swf_publish(&project, &avm1_options());
    assert!(
        report
            .items
            .iter()
            .any(|entry| entry.code == "swf_video_unsupported" && entry.disposition.is_blocking())
    );
}

fn component_project() -> Project {
    use neoflash_core::{FrameScript, Keyframe, Script};
    let mut project = Project::blank();
    project.script_language = Some(ScriptLanguage::ActionScript2);
    let template = project.symbol(&project.root).unwrap().clone();
    let script = |source: &str| Script {
        language: ScriptLanguage::ActionScript2,
        source: source.into(),
    };
    let instance = |name: &str, id: &str| Element {
        id: format!("placed-{name}"),
        name: name.into(),
        kind: ElementKind::Instance {
            symbol_id: id.into(),
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    };
    let symbol = |id: &str, class: &str, child: Element| {
        let mut sym = template.clone();
        sym.id = id.into();
        sym.name = format!("Library {id}");
        sym.timeline.layers[0].id = format!("layer-{id}");
        sym.timeline.layers[0].keyframes[0].elements = vec![child];
        sym.timeline.scripts.push(FrameScript {
            frame: 0,
            layer: None,
            script: script(&format!(
                r#"Object.registerClass("{class}", mx.video.{class}); stop();"#
            )),
        });
        sym
    };
    let helper = symbol("helper", "VideoPlayer", viewport("_video", 160., 120.));
    let mut shell = symbol(
        "shell",
        "FLVPlayback",
        Element {
            id: "bounds".into(),
            name: "boundingBox_mc".into(),
            kind: ElementKind::Rectangle {
                width: 320.,
                height: 180.,
                fill: [0; 4],
                stroke: [0; 4],
                stroke_width: 0.,
            },
            ..Element::default()
        },
    );
    shell.timeline.frame_count = 2;
    shell.timeline.layers[0].keyframes.push(Keyframe {
        frame: 1,
        elements: vec![instance("nested", "helper")],
        ..Keyframe::default()
    });
    project.symbols.extend([shell, helper]);
    let mut movie = instance("view", "shell");
    movie.scripts.push(ObjectScript {
        event: ObjectEvent::Load,
        script: script("this.autoPlay=false; this.contentPath=\"\";"),
    });
    movie.scripts.push(ObjectScript {
        event: ObjectEvent::Load,
        script: script("trace(\"authored-load\");"),
    });
    let timeline = root_timeline(&mut project);
    timeline.layers[0].keyframes[0].elements.push(movie);
    timeline.scripts.push(FrameScript {
        frame: 0,
        layer: None,
        script: script("view.contentPath=\"sample.flv\"; view.play();"),
    });
    project
}

#[test]
fn avm1_flv_component_links_real_video_and_keeps_user_actions_and_settings() {
    let project = component_project();
    let original = project.clone();
    let options = avm1_options();
    let (bytes, report) = publish_swf_bytes(&project, &options).unwrap();
    assert!(
        report
            .items
            .iter()
            .any(|entry| entry.code == "swf_avm1_flv_playback"
                && entry.disposition == FlaCompatibilityStatus::Approximated)
    );
    for token in [
        "NetConnection",
        "NetStream",
        "attachVideo",
        "attachAudio",
        "playheadUpdate",
        "bytesLoaded",
        "bytesTotal",
        "onStatus",
        "__nfVideoPlayer",
        "authored-load",
        "sample.flv",
    ] {
        assert!(
            bytes.windows(token.len()).any(|w| w == token.as_bytes()),
            "missing {token}"
        );
    }
    neoflash_import::verify_swf_publication(&bytes, 0).unwrap();
    let mut visuals = options.clone();
    visuals.scriptless_mode = true;
    let (bytes, report) = publish_swf_bytes(&project, &visuals).unwrap();
    assert!(
        !report
            .items
            .iter()
            .any(|entry| entry.code == "swf_avm1_flv_playback")
    );
    assert!(!bytes.windows(9).any(|w| w == b"NetStream"));
    assert_eq!(project, original);
}

#[test]
fn avm1_flv_component_ignores_lookalikes_and_user_class_implementations() {
    let mut project = component_project();
    let options = avm1_options();
    let is_component =
        |p: &Project| component::player(p, p.symbol("shell").unwrap(), &options).is_some();
    assert!(is_component(&project));
    project.symbol_mut("helper").unwrap().timeline.layers[0].keyframes[0].elements[0].name =
        "other".into();
    assert!(!is_component(&project));
    project.symbol_mut("helper").unwrap().timeline.layers[0].keyframes[0].elements[0].name =
        "_video".into();
    project.sources.push(neoflash_core::SourceUnit {
        id: "player-class".into(),
        path: "mx/video/FLVPlayback.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "class mx.video.FLVPlayback extends MovieClip {}".into(),
    });
    assert!(!is_component(&project));
}
