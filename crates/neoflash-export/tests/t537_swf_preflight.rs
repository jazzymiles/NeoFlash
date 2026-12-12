//! Exercise the public SWF compatibility report, byte writer, verified file
//! publisher and player with the same project and options.
use neoflash_core::{
    DisplacementSpec, Easing, Element, ElementKind, FilterSpec, FrameScript, FrameSound,
    InstancePlayback, Keyframe, LayerRole, Project, ResourceUnit, Script, ScriptLanguage,
    SoundSync, SourceUnit, SymbolKind, TweenKind,
};
use neoflash_export::{
    SwfAudioEncoding, SwfCompression, SwfExportOptions, SwfPublishOptions, SwfPublishProfile,
    SwfVmKind, export_swf, export_swf_bytes, play_swf_bytes, preflight_swf_export,
};
use std::fs;

fn frame(language: ScriptLanguage, source: &str) -> FrameScript {
    FrameScript {
        frame: 0,
        layer: None,
        script: Script {
            language,
            source: source.into(),
        },
    }
}

fn rejected(project: &Project, options: &SwfExportOptions, code: &str) {
    let report = preflight_swf_export(project, options);
    assert!(!report.can_proceed(), "{code}: {report:?}");
    assert!(
        report
            .blocking_items()
            .iter()
            .any(|issue| issue.code == code
                && !issue.location.is_empty()
                && !issue.message.is_empty()),
        "{code}: {report:?}"
    );
    assert!(export_swf_bytes(project, options).is_err(), "{code}");
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("keep.swf");
    fs::write(&dest, b"prior movie").unwrap();
    assert!(export_swf(project, &dest, options).is_err(), "{code}");
    assert_eq!(fs::read(&dest).unwrap(), b"prior movie");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[test]
fn profiles_and_containers_match_their_headers_scripts_and_disk_outputs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("movie.swf");
    for profile in [
        SwfPublishProfile::FlashPlayer8Avm1,
        SwfPublishProfile::FlashPlayer9Avm2,
        SwfPublishProfile::FlashPlayer10Avm2,
    ] {
        let mut project = Project::blank();
        let (lang, vm) = if profile.is_avm2() {
            (ScriptLanguage::ActionScript3, SwfVmKind::Avm2)
        } else {
            (ScriptLanguage::ActionScript2, SwfVmKind::Avm1)
        };
        project.symbols[0]
            .timeline
            .scripts
            .push(frame(lang, "trace('ready'); stop();"));
        project.fps = 255;
        let original = project.clone();
        let mut options = SwfExportOptions::strict_for_profile(profile);
        options.publish.movie.generate_size_report = true;
        options.publish.movie.script_timeout = Some(17);
        options.publish.swf_version_override = Some(profile.swf_version() - 1);
        rejected(&project, &options, "swf_version_override_below_profile");
        options.publish.swf_version_override = None;
        options.publish.compression = SwfCompression::LzmaZws;
        rejected(&project, &options, "swf_lzma_version_mismatch");
        for (compression, header, version) in [
            (SwfCompression::UncompressedFws, b"FWS", None),
            (SwfCompression::DeflateCws, b"CWS", None),
            (SwfCompression::LzmaZws, b"ZWS", Some(13)),
        ] {
            options.publish.compression = compression;
            options.publish.swf_version_override = version;
            let pre = preflight_swf_export(&project, &options);
            assert!(pre.can_proceed(), "{pre:?}");
            let (bytes, report) = export_swf_bytes(&project, &options).unwrap();
            assert_eq!(pre, report);
            assert_eq!(&bytes[..3], header);
            assert_eq!(bytes[3], options.publish.effective_swf_version());
            let played = play_swf_bytes(&bytes, 1).unwrap();
            assert_eq!(played.vm_kind, vm);
            assert_eq!(played.trace_output, ["ready"]);
            let disk = export_swf(&project, &path, &options).unwrap();
            assert_eq!(disk, pre);
            assert_eq!(bytes, fs::read(&path).unwrap());
            let sizes = fs::read_to_string(dir.path().join("movie.swf.size.txt")).unwrap();
            assert!(sizes.contains(&format!("File bytes  {}\n", bytes.len())));
            assert_eq!(project, original);
        }
    }
}

#[test]
fn malformed_documents_do_not_get_clamped_flattened_or_silently_truncated() {
    let opts = SwfExportOptions::default();
    let mut p = Project::blank();
    p.width = 0;
    rejected(&p, &opts, "swf_stage_size_limit");
    p.width = u32::MAX;
    rejected(&p, &opts, "swf_stage_size_limit");
    p.width = 640;
    p.fps = 256;
    rejected(&p, &opts, "swf_frame_rate_limit");
    p.fps = 24;
    for count in [0, 65_536, u32::MAX] {
        p.symbols[0].timeline.frame_count = count;
        rejected(&p, &opts, "swf_timeline_frame_limit");
    }
    p.symbols[0].timeline.frame_count = 1;
    p.symbols[0].timeline.layers[0]
        .keyframes
        .push(Keyframe::default());
    rejected(&p, &opts, "swf_invalid_keyframe_order");
    p.symbols[0].timeline.layers[0].keyframes.pop();
    let mut bad_frame = frame(ScriptLanguage::ActionScript3, "stop();");
    bad_frame.frame = 1;
    p.symbols[0].timeline.scripts.push(bad_frame);
    rejected(&p, &opts, "swf_frame_script_out_of_range");
    p.symbols[0].timeline.scripts.clear();
    p.scenes = vec![p.root.clone(), "next".into()];
    rejected(&p, &opts, "swf_invalid_scene");
    let mut child = p.symbols[0].clone();
    child.id = "next".into();
    child.name = "Next".into();
    child.timeline.frame_count = 65_535;
    p.symbols.push(child);
    rejected(&p, &opts, "swf_flattened_scene_frame_limit");
    p.scenes.clear();
    p.symbols[1].timeline.frame_count = 1;
    p.symbols[1].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "recursive".into(),
            kind: ElementKind::Instance {
                symbol_id: "next".into(),
                playback: InstancePlayback::Independent,
            },
            ..Default::default()
        });
    rejected(&p, &opts, "swf_symbol_dependency");
    p.symbols[1].id = p.root.clone();
    rejected(&p, &opts, "swf_duplicate_symbol_id");
    p.symbols.clear();
    rejected(&p, &opts, "swf_missing_root");
}

fn wav() -> ResourceUnit {
    let mut bytes = b"RIFF".to_vec();
    let len = 44_100u32 * 2;
    bytes.extend_from_slice(&(36 + len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&[1, 0, 1, 0]);
    bytes.extend_from_slice(&44_100u32.to_le_bytes());
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(&[2, 0, 16, 0]);
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.resize(44 + len as usize, 0);
    ResourceUnit::from_bytes("sound", "audio.wav", "audio/wav", &bytes).unwrap()
}

#[test]
fn streams_share_the_actual_sample_range_and_enforce_trim_and_memory_limits() {
    let mut p = Project::blank();
    let mut opts = SwfExportOptions {
        strict: true,
        ..Default::default()
    };
    p.fps = 10;
    p.resources.push(wav());
    p.symbols[0].timeline.frame_count = 32;
    let mut sound = FrameSound::new("sound");
    sound.sync = SoundSync::Stream;
    p.symbols[0].timeline.layers[0].keyframes[0].sound = Some(sound.clone());
    let mut second = p.symbols[0].timeline.layers[0].clone();
    second.id = "second".into();
    second.keyframes[0].frame = 10;
    p.symbols[0].timeline.layers.push(second);
    let pre = preflight_swf_export(&p, &opts);
    assert!(pre.can_proceed(), "{pre:?}");
    assert_eq!(
        pre.items
            .iter()
            .filter(|i| i.code == "swf_stream_sound")
            .count(),
        2
    );
    let (bytes, _) = export_swf_bytes(&p, &opts).unwrap();
    let played = play_swf_bytes(&bytes, 32).unwrap();
    assert!(!played.audio_events.is_empty());
    assert!(played.audio_events.iter().all(|e| e.sync == "stream"));
    p.symbols[0].timeline.layers[1].keyframes[0].frame = 9;
    rejected(&p, &opts, "swf_overlapping_stream_sounds_approximated");
    opts.strict = false;
    assert!(export_swf_bytes(&p, &opts).is_ok());
    p.symbols[0].timeline.layers.pop();
    let key = |p: &mut Project, snd: &FrameSound| {
        p.symbols[0].timeline.layers[0].keyframes[0].sound = Some(snd.clone());
    };
    sound.in_point = Some(0.7);
    sound.out_point = Some(0.4);
    key(&mut p, &sound);
    rejected(&p, &opts, "swf_sound_trim_invalid");
    sound.in_point = Some(2.);
    sound.out_point = None;
    key(&mut p, &sound);
    rejected(&p, &opts, "swf_stream_trim_empty");
    sound.in_point = None;
    sound.loop_forever = true;
    p.fps = 1;
    p.symbols[0].timeline.frame_count = 1000;
    key(&mut p, &sound);
    rejected(&p, &opts, "swf_stream_pcm_limit");
    p.symbols[0].timeline.frame_count = 1;
    opts.publish.movie.audio_stream = SwfAudioEncoding::Mp3 {
        kbps: 9,
        stereo: true,
    };
    rejected(&p, &opts, "swf_sound_mp3_conversion");
    opts.publish.movie.audio_stream = SwfAudioEncoding::Original;
    p.symbols[0].kind = SymbolKind::Button;
    rejected(&p, &opts, "swf_button_stream_unsupported");
    p.symbols[0].kind = SymbolKind::MovieClip;
    // At 1 fps each of these scenes needs ~40 MiB of repeated PCM. The
    // flattened root would exceed the budget even though either fits.
    p.symbols[0].timeline.frame_count = 460;
    let mut next = p.symbols[0].clone();
    next.id = "next".into();
    p.scenes = vec![p.root.clone(), next.id.clone()];
    p.symbols.push(next);
    rejected(&p, &opts, "swf_stream_pcm_limit");
    p.scenes.clear();
    p.symbols.pop();
    // A single packet can expand into more than 150 MiB unless the
    // original compressed audio path is bounded independently of decoding.
    let mut packet = [0; 417];
    packet[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
    p.resources[0] = ResourceUnit::from_bytes("sound", "audio.mp3", "audio/mpeg", &packet).unwrap();
    p.symbols[0].timeline.frame_count = 10_000;
    rejected(&p, &opts, "swf_stream_mp3_limit");
    p.symbols[0].timeline.frame_count = 1;
    assert!(export_swf_bytes(&p, &opts).is_ok());
}

#[test]
fn hidden_folder_content_does_not_emit_sound_or_require_missing_graphics() {
    let mut p = Project::blank();
    let mut opts = SwfExportOptions::default();
    p.resources.push(wav());
    let mut folder = p.symbols[0].timeline.layers[0].clone();
    folder.id = "folder".into();
    folder.visible = false;
    folder.properties.role = LayerRole::Folder;
    let layer = &mut p.symbols[0].timeline.layers[0];
    layer.properties.parent = Some(folder.id.clone());
    layer.keyframes[0].sound = Some(FrameSound::new("sound"));
    p.symbols[0].timeline.layers.push(folder);
    let play = |opts: &SwfExportOptions| {
        let (bytes, _) = export_swf_bytes(&p, opts).unwrap();
        play_swf_bytes(&bytes, 1).unwrap().audio_events
    };
    assert!(play(&opts).is_empty());
    opts.publish.movie.export_hidden_layers = true;
    assert!(!play(&opts).is_empty());
    p.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "image".into(),
            kind: ElementKind::Bitmap {
                resource_id: "missing".into(),
                width: 10,
                height: 10,
                smoothing: false,
            },
            ..Default::default()
        });
    rejected(&p, &opts, "swf_bitmap_resource_missing");
    opts.publish.movie.export_hidden_layers = false;
    assert!(export_swf_bytes(&p, &opts).is_ok());
    // A guide can still carry timeline labels and establish the library
    // behavior of a scripted Graphic without emitting that placement.
    let mut clip = Project::blank().symbols.remove(0);
    clip.id = "scripted".into();
    clip.kind = SymbolKind::Graphic;
    clip.timeline
        .scripts
        .push(frame(ScriptLanguage::ActionScript2, "trace('hidden');"));
    let mut guide = clip.timeline.layers[0].clone();
    guide.id = "guide".into();
    guide.properties.role = LayerRole::Guide;
    guide.visible = false;
    guide.keyframes[0].elements.push(Element {
        id: "ref".into(),
        instance_behavior: Some(SymbolKind::MovieClip),
        kind: ElementKind::Instance {
            symbol_id: clip.id.clone(),
            playback: InstancePlayback::Independent,
        },
        ..Default::default()
    });
    p.symbols.push(clip);
    p.symbols[0].timeline.layers.push(guide);
    opts.publish.profile = SwfPublishProfile::FlashPlayer8Avm1;
    let (bytes, _) = export_swf_bytes(&p, &opts).unwrap();
    assert!(play_swf_bytes(&bytes, 1).unwrap().trace_output.is_empty());
    p.symbols[0].timeline.layers[2].keyframes[0].label = "hidden\0label".into();
    rejected(&p, &opts, "swf_invalid_frame_label");
}

#[test]
fn malformed_masks_filters_and_disabled_baking_block_before_encoding() {
    let mut p = Project::blank();
    let mut opts = SwfExportOptions::default();
    let mut item = Element {
        id: "item".into(),
        kind: ElementKind::Rectangle {
            width: 10.,
            height: 8.,
            fill: [255; 4],
            stroke: [0; 4],
            stroke_width: 0.,
        },
        ..Default::default()
    };
    let set = |p: &mut Project, el: &Element| {
        p.symbols[0].timeline.layers[0].keyframes[0].elements = vec![el.clone()];
    };
    set(&mut p, &item);
    p.symbols[0].timeline.layers[0].properties.mask = Some("missing".into());
    rejected(&p, &opts, "swf_invalid_mask_target");
    p.symbols[0].timeline.layers[0].properties.mask = None;
    let mut embeddable = FilterSpec::Blur {
        blur_x: 1.,
        blur_y: 1.,
        quality: 1,
    };
    item.filters = vec![embeddable.clone(); 17];
    set(&mut p, &item);
    rejected(&p, &opts, "swf_filter_count_limit");
    item.filters = vec![FilterSpec::Blur {
        blur_x: f64::NAN,
        blur_y: 1.,
        quality: 1,
    }];
    set(&mut p, &item);
    rejected(&p, &opts, "swf_invalid_filter");
    item.filters = vec![FilterSpec::from_displacement(&DisplacementSpec {
        map_bitmap: None,
        map_width: 1,
        map_height: 1,
        map_rgba: vec![0; 4],
        map_point: [0; 2],
        component_x: 1,
        component_y: 2,
        scale_x: 1.,
        scale_y: 1.,
        mode: "clamp".into(),
        color: 0,
        alpha: 1.,
    })];
    set(&mut p, &item);
    rejected(&p, &opts, "swf_runtime_filter_unsupported");
    item.filters[0].set_enabled(false);
    embeddable.set_enabled(true);
    item.filters.push(embeddable);
    set(&mut p, &item);
    assert!(export_swf_bytes(&p, &opts).is_ok());
    p.symbols[0].timeline.frame_count = 2;
    let keys = &mut p.symbols[0].timeline.layers[0].keyframes;
    keys.push(Keyframe {
        frame: 1,
        ..Default::default()
    });
    keys[0].tween = Some(Easing::Linear);
    keys[0].tween_kind = TweenKind::Motion;
    opts.publish.bake_unsupported_tweens = false;
    rejected(&p, &opts, "swf_motion_tween_requires_baking");
    p.symbols[0].timeline.layers[0].keyframes[0].tween_kind = TweenKind::Shape;
    rejected(&p, &opts, "swf_shape_tween_requires_baking");
    opts.publish.bake_unsupported_tweens = true;
    assert!(export_swf_bytes(&p, &opts).is_ok());
}

#[test]
fn visual_only_omits_invalid_code_without_claiming_to_compile_it() {
    let mut p = Project::blank();
    let mut opts = SwfExportOptions::default();
    p.sources.push(SourceUnit {
        id: "main".into(),
        path: "Main.as".into(),
        language: ScriptLanguage::ActionScript3,
        source: "package { this is invalid; }".into(),
    });
    rejected(&p, &opts, "swf_as3_source_unsupported_syntax");
    p.symbols[0]
        .timeline
        .scripts
        .push(frame(ScriptLanguage::ActionScript2, "trace('foreign');"));
    opts.publish.scriptless_mode = true;
    let (bytes, report) = export_swf_bytes(&p, &opts).unwrap();
    assert!(report.items.iter().any(|i| i.code == "swf_source_omitted"));
    assert!(play_swf_bytes(&bytes, 1).unwrap().trace_output.is_empty());
    opts.publish = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    rejected(&p, &opts, "swf_mixed_avm1_avm2_scripts");
}

#[test]
fn malformed_media_placements_and_strict_lossy_overrides_are_reported() {
    let mut p = Project::blank();
    let mut opts = SwfExportOptions::default();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 84)
        .encode(&[10u8; 12], 2, 2, image::ExtendedColorType::Rgb8)
        .unwrap();
    let bitmap =
        |bytes: &[u8]| ResourceUnit::from_bytes("photo", "photo.jpg", "image/jpeg", bytes).unwrap();
    p.resources.push(bitmap(b"invalid image"));
    let el = Element {
        id: "image".into(),
        kind: ElementKind::Bitmap {
            resource_id: "photo".into(),
            width: 2,
            height: 2,
            smoothing: false,
        },
        ..Default::default()
    };
    p.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(el.clone());
    rejected(&p, &opts, "swf_bitmap_data_unsupported");
    p.resources[0] = bitmap(&jpeg);
    p.resources.push(bitmap(&jpeg));
    rejected(&p, &opts, "swf_duplicate_resource_id");
    p.resources.pop();
    p.symbols[0].timeline.layers[0].keyframes[0].label = "hidden\0suffix".into();
    rejected(&p, &opts, "swf_invalid_frame_label");
    p.symbols[0].timeline.layers[0].keyframes[0].label.clear();
    p.symbols[0].timeline.layers[0].keyframes[0].elements[0].name = "item\0suffix".into();
    rejected(&p, &opts, "swf_invalid_instance_name");
    p.symbols[0].timeline.layers[0].keyframes[0].elements[0]
        .transform
        .x = 1e10;
    rejected(&p, &opts, "swf_placement_transform");
    p.symbols[0].timeline.layers[0].keyframes[0].elements[0] = el;
    opts.publish.movie.jpeg_quality = Some(0);
    rejected(&p, &opts, "swf_jpeg_quality");
    opts.publish.movie.jpeg_quality = Some(20);
    assert!(export_swf_bytes(&p, &opts).is_ok());
    opts.strict = true;
    rejected(&p, &opts, "swf_bitmap_jpeg_reencoded");
    opts.publish.movie.jpeg_quality = None;
    assert!(export_swf_bytes(&p, &opts).is_ok());
}

#[test]
fn broken_linked_children_and_destination_collisions_never_replace_a_batch() {
    let mut p = Project::blank();
    let mut opts = SwfExportOptions::default();
    opts.publish.movie.generate_size_report = true;
    p.resources.push(
        ResourceUnit::from_bytes(
            "child",
            "child.js",
            "text/javascript",
            b"globalThis.NeoFlashBundle = {bad};",
        )
        .unwrap(),
    );
    p.symbols[0].timeline.scripts.push(frame(
        ScriptLanguage::ActionScript3,
        "var req = new URLRequest('child.js');",
    ));
    rejected(&p, &opts, "swf_companion_unavailable");
    p.symbols[0].timeline.scripts[0].script.source =
        "trace('child.js'); var req = new URLRequest('feed.xml');".into();
    p.resources
        .push(ResourceUnit::from_bytes("feed", "feed.xml", "application/xml", b"<root/>").unwrap());
    assert!(preflight_swf_export(&p, &opts).can_proceed());
    let dir = tempfile::tempdir().unwrap();
    let output = dir.path().join("movie.swf");
    let sizes = dir.path().join("movie.swf.size.txt");
    export_swf(&p, &output, &opts).unwrap();
    let linked = fs::read_dir(dir.path())
        .unwrap()
        .map(|r| r.unwrap().path())
        .find(|path| path.extension().is_some_and(|ext| ext == "xml"))
        .unwrap();
    assert_eq!(fs::read(&linked).unwrap(), b"<root/>");
    assert_eq!(
        play_swf_bytes(&fs::read(&output).unwrap(), 1)
            .unwrap()
            .trace_output,
        ["child.js"]
    );
    fs::write(&linked, b"user changes").unwrap();
    fs::write(&output, b"prior movie").unwrap();
    let report_bytes = fs::read(&sizes).unwrap();
    assert!(export_swf(&p, &output, &opts).is_err());
    assert_eq!(fs::read(&output).unwrap(), b"prior movie");
    assert_eq!(fs::read(&linked).unwrap(), b"user changes");
    assert_eq!(fs::read(&sizes).unwrap(), report_bytes);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}
