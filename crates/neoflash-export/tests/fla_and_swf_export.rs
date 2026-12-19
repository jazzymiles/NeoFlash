use neoflash_core::{
    AssetWarpRig, BlendMode, CameraPose, ColorTransform, Easing, Element, ElementKind, FillRule,
    FilterSpec, FrameScript, FrameSound, GradientKind, GradientPaint, GradientSpread, GradientStop,
    IkArmature, IkBone, InstancePlayback, Keyframe, Layer, LayerProperties, LayerRole, MaskMode,
    ObjectEvent, ObjectScript, PathCommand, Project, ResourceUnit, Script, ScriptLanguage,
    SoundEffect, SoundSync, SourceUnit, StrokeProfilePreset, StrokeWidthProfile, Symbol,
    SymbolKind, TextAlign, TextFormat, Timeline, Transform, TweenKind, TweenProperty, WarpPin,
    WarpPinKind,
};
use neoflash_export::{
    FlaExportOptions, FlaFeatureCategory, FlaFeatureDisposition, FlaTargetProfile, SwfCompression,
    SwfPublishOptions, SwfPublishProfile, SwfVmKind, export_fla_bytes_with_profile,
    export_fla_with_profile, export_legacy_binary_fla_bytes, import_fla_bytes, import_swf_bytes,
    play_swf_bytes, preflight_fla_export, preflight_fla_export_with_options, preflight_swf_publish,
    prepare_project_for_fla_profile, publish_swf, publish_swf_bytes,
};

fn make_tiny_png_bytes() -> Vec<u8> {
    let mut img = image::RgbaImage::new(4, 4);
    for y in 0..4 {
        for x in 0..4 {
            img.put_pixel(x, y, image::Rgba([220, 40, 90, 255]));
        }
    }
    let mut buf = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut buf);
    img.write_to(&mut cursor, image::ImageFormat::Png)
        .expect("encode tiny png");
    buf
}

fn make_tiny_wav_bytes() -> Vec<u8> {
    let sample_rate = 44100u32;
    let num_samples = 64u32;
    let data_len = num_samples * 2;
    let riff_len = 36 + data_len;
    let mut wav = Vec::with_capacity((8 + riff_len) as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&riff_len.to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&1u16.to_le_bytes()); // PCM
    wav.extend_from_slice(&1u16.to_le_bytes()); // mono
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&(sample_rate * 2).to_le_bytes());
    wav.extend_from_slice(&2u16.to_le_bytes());
    wav.extend_from_slice(&16u16.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&data_len.to_le_bytes());
    for i in 0..num_samples {
        let sample: i16 = if i % 2 == 0 { 1200 } else { -1200 };
        wav.extend_from_slice(&sample.to_le_bytes());
    }
    wav
}

fn strip_project_scripts(project: &mut Project) {
    project.sources.clear();
    project.document_class = None;
    for symbol in &mut project.symbols {
        symbol.timeline.scripts.clear();
        for element in symbol
            .timeline
            .layers
            .iter_mut()
            .flat_map(|layer| &mut layer.keyframes)
            .flat_map(|key| &mut key.elements)
        {
            element.scripts.clear();
        }
    }
}

fn build_rich_authoring_project(script_lang: ScriptLanguage) -> Project {
    let png_res = ResourceUnit::from_bytes(
        "res_bmp_1",
        "bitmap_1.png",
        "image/png",
        &make_tiny_png_bytes(),
    )
    .expect("png resource");
    let wav_res = ResourceUnit::from_bytes(
        "res_snd_1",
        "sound_1.wav",
        "audio/wav",
        &make_tiny_wav_bytes(),
    )
    .expect("wav resource");

    let badge_symbol = Symbol {
        id: "sym_badge".to_owned(),
        name: "BadgeClip".to_owned(),
        folder: "UI/Icons".to_owned(),
        kind: SymbolKind::MovieClip,
        class_name: if script_lang == ScriptLanguage::ActionScript3 {
            Some("ui.BadgeClip".to_owned())
        } else {
            None
        },
        linkage_id: Some("badge_export".to_owned()),
        timeline: Timeline {
            frame_count: 4,
            layers: vec![Layer {
                id: "badge_layer_1".to_owned(),
                name: "BadgeShape".to_owned(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![
                        Element {
                            id: "badge_rect".to_owned(),
                            name: String::new(),
                            transform: Transform {
                                x: 10.0,
                                y: 12.0,
                                ..Transform::default()
                            },
                            kind: ElementKind::Rectangle {
                                width: 60.0,
                                height: 40.0,
                                fill: [40, 120, 240, 255],
                                stroke: [10, 20, 40, 255],
                                stroke_width: 2.0,
                            },
                            ..Element::default()
                        },
                        Element {
                            id: "badge_oval".to_owned(),
                            name: String::new(),
                            transform: Transform {
                                x: 20.0,
                                y: 15.0,
                                ..Transform::default()
                            },
                            kind: ElementKind::Ellipse {
                                width: 30.0,
                                height: 30.0,
                                fill: [250, 200, 40, 255],
                                stroke: [0, 0, 0, 0],
                                stroke_width: 0.0,
                            },
                            ..Element::default()
                        },
                    ],
                    ..Keyframe::default()
                }],
            }],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
    };

    let button_symbol = Symbol {
        id: "sym_btn".to_owned(),
        name: "ActionBtn".to_owned(),
        folder: "UI/Buttons".to_owned(),
        kind: SymbolKind::Button,
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 4,
            layers: vec![Layer {
                id: "btn_layer".to_owned(),
                name: "States".to_owned(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        elements: vec![Element {
                            id: "btn_up".to_owned(),
                            kind: ElementKind::Rectangle {
                                width: 80.0,
                                height: 32.0,
                                fill: [30, 180, 90, 255],
                                stroke: [255, 255, 255, 255],
                                stroke_width: 1.0,
                            },
                            ..Element::default()
                        }],
                        ..Keyframe::default()
                    },
                    Keyframe {
                        frame: 1,
                        elements: vec![Element {
                            id: "btn_over".to_owned(),
                            kind: ElementKind::Rectangle {
                                width: 80.0,
                                height: 32.0,
                                fill: [60, 220, 120, 255],
                                stroke: [255, 255, 255, 255],
                                stroke_width: 1.0,
                            },
                            ..Element::default()
                        }],
                        ..Keyframe::default()
                    },
                ],
            }],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
    };

    let gradient_paint = GradientPaint {
        kind: GradientKind::Linear,
        matrix: [0.05, 0.0, 0.0, 0.05, 50.0, 50.0],
        stops: vec![
            GradientStop {
                ratio: 0,
                color: [255, 60, 60, 255],
            },
            GradientStop {
                ratio: 255,
                color: [60, 60, 255, 255],
            },
        ],
        focal_point_ratio: 0.0,
        ..GradientPaint::default()
    };

    let text_fmt = TextFormat {
        font: "Arial".to_owned(),
        size: 18.0,
        color: 0x112233,
        bold: true,
        align: TextAlign::Center,
        ..TextFormat::default()
    };

    let mut btn_instance = Element {
        id: "inst_btn".to_owned(),
        name: "playButton".to_owned(),
        transform: Transform {
            x: 180.0,
            y: 220.0,
            ..Transform::default()
        },
        kind: ElementKind::Instance {
            symbol_id: "sym_btn".to_owned(),
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    };
    if matches!(
        script_lang,
        ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2
    ) {
        btn_instance.scripts.push(ObjectScript {
            event: ObjectEvent::Click,
            script: Script {
                language: script_lang,
                source: "gotoAndPlay(2);".to_owned(),
            },
        });
    }

    let scene1 = Symbol {
        id: "scene_1".to_owned(),
        name: "Scene 1".to_owned(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 6,
            layers: vec![
                Layer {
                    id: "layer_bg".to_owned(),
                    name: "ArtAndTween".to_owned(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: vec![
                        Keyframe {
                            frame: 0,
                            label: "intro".to_owned(),
                            tween: Some(Easing::EaseInOut),
                            tween_kind: TweenKind::Classic,
                            sound: Some(FrameSound {
                                resource: "res_snd_1".to_owned(),
                                sync: SoundSync::Event,
                                loops: 2,
                                loop_forever: false,
                                effect: SoundEffect::FadeIn,
                                envelope: None,
                                in_point: None,
                                out_point: None,
                            }),
                            elements: vec![
                                Element {
                                    id: "inst_badge".to_owned(),
                                    name: "heroBadge".to_owned(),
                                    transform: Transform {
                                        x: 40.0,
                                        y: 50.0,
                                        alpha: 0.9,
                                        color_transform: ColorTransform {
                                            multipliers: [1.0, 0.9, 0.8, 0.9],
                                            offsets: [10.0, 0.0, 0.0, 0.0],
                                        },
                                        ..Transform::default()
                                    },
                                    blend_mode: BlendMode::Multiply,
                                    filters: vec![
                                        FilterSpec::Blur {
                                            blur_x: 4.0,
                                            blur_y: 4.0,
                                            quality: 2,
                                        },
                                        FilterSpec::DropShadow {
                                            distance: 5.0,
                                            angle: 45.0,
                                            color: 0x000000,
                                            alpha: 0.75,
                                            blur_x: 6.0,
                                            blur_y: 6.0,
                                            strength: 1.0,
                                            quality: 2,
                                            inner: false,
                                            knockout: false,
                                            hide_object: false,
                                        },
                                    ],
                                    kind: ElementKind::Instance {
                                        symbol_id: "sym_badge".to_owned(),
                                        playback: InstancePlayback::Independent,
                                    },
                                    ..Element::default()
                                },
                                btn_instance,
                                Element {
                                    id: "grad_shape".to_owned(),
                                    name: String::new(),
                                    transform: Transform {
                                        x: 100.0,
                                        y: 80.0,
                                        ..Transform::default()
                                    },
                                    kind: ElementKind::PaintedPath {
                                        commands: vec![
                                            PathCommand::MoveTo { x: 0.0, y: 0.0 },
                                            PathCommand::LineTo { x: 70.0, y: 0.0 },
                                            PathCommand::QuadraticTo {
                                                cx: 90.0,
                                                cy: 35.0,
                                                x: 70.0,
                                                y: 70.0,
                                            },
                                            PathCommand::LineTo { x: 0.0, y: 70.0 },
                                            PathCommand::Close,
                                        ],
                                        fill_rule: FillRule::NonZero,
                                        fill: [255, 60, 60, 255],
                                        stroke: [20, 20, 20, 255],
                                        fill_gradient: Some(gradient_paint),
                                        stroke_gradient: None,
                                        stroke_width: 2.0,
                                    },
                                    ..Element::default()
                                },
                                Element {
                                    id: "bmp_el".to_owned(),
                                    name: String::new(),
                                    transform: Transform {
                                        x: 260.0,
                                        y: 40.0,
                                        ..Transform::default()
                                    },
                                    kind: ElementKind::Bitmap {
                                        resource_id: "res_bmp_1".to_owned(),
                                        width: 4,
                                        height: 4,
                                        smoothing: true,
                                    },
                                    ..Element::default()
                                },
                                Element {
                                    id: "title_text".to_owned(),
                                    name: "headlineTxt".to_owned(),
                                    transform: Transform {
                                        x: 50.0,
                                        y: 10.0,
                                        ..Transform::default()
                                    },
                                    kind: ElementKind::TextBox {
                                        text: "NeoFlash Title".to_owned(),
                                        width: 220.0,
                                        height: 36.0,
                                        format: text_fmt,
                                        word_wrap: true,
                                        multiline: false,
                                    },
                                    ..Element::default()
                                },
                            ],
                            ..Keyframe::default()
                        },
                        Keyframe {
                            frame: 5,
                            label: "end_pose".to_owned(),
                            elements: vec![Element {
                                id: "inst_badge".to_owned(),
                                name: "heroBadge".to_owned(),
                                transform: Transform {
                                    x: 240.0,
                                    y: 150.0,
                                    scale_x: 1.25,
                                    scale_y: 1.25,
                                    rotation: 15.0,
                                    alpha: 1.0,
                                    ..Transform::default()
                                },
                                kind: ElementKind::Instance {
                                    symbol_id: "sym_badge".to_owned(),
                                    playback: InstancePlayback::Independent,
                                },
                                ..Element::default()
                            }],
                            ..Keyframe::default()
                        },
                    ],
                },
                Layer {
                    id: "layer_morph".to_owned(),
                    name: "MorphLayer".to_owned(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: vec![
                        Keyframe {
                            frame: 0,
                            tween: Some(Easing::Linear),
                            tween_kind: TweenKind::Shape,
                            elements: vec![Element {
                                id: "morph_a".to_owned(),
                                kind: ElementKind::Rectangle {
                                    width: 40.0,
                                    height: 40.0,
                                    fill: [255, 0, 128, 255],
                                    stroke: [0, 0, 0, 255],
                                    stroke_width: 1.0,
                                },
                                ..Element::default()
                            }],
                            ..Keyframe::default()
                        },
                        Keyframe {
                            frame: 5,
                            elements: vec![Element {
                                id: "morph_b".to_owned(),
                                kind: ElementKind::Rectangle {
                                    width: 90.0,
                                    height: 30.0,
                                    fill: [0, 200, 255, 255],
                                    stroke: [0, 0, 0, 255],
                                    stroke_width: 2.0,
                                },
                                ..Element::default()
                            }],
                            ..Keyframe::default()
                        },
                    ],
                },
            ],
            scripts: vec![FrameScript {
                layer: None,
                frame: 0,
                script: Script {
                    language: script_lang,
                    source: "trace(\"frame1-ready\");\nstop();".to_owned(),
                },
            }],
            guides: Vec::new(),
        },
    };

    let scene2 = Symbol {
        id: "scene_2".to_owned(),
        name: "Scene 2".to_owned(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 2,
            layers: vec![Layer {
                id: "s2_layer".to_owned(),
                name: "OutroLayer".to_owned(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    label: "scene2_start".to_owned(),
                    elements: vec![Element {
                        id: "s2_rect".to_owned(),
                        kind: ElementKind::Rectangle {
                            width: 100.0,
                            height: 60.0,
                            fill: [120, 80, 220, 255],
                            stroke: [0, 0, 0, 0],
                            stroke_width: 0.0,
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
            }],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
    };

    Project {
        format_version: 9,
        name: "RichExportTest".to_owned(),
        width: 640,
        height: 480,
        fps: 30,
        background: [24, 32, 48, 255],
        root: "scene_1".to_owned(),
        scenes: vec!["scene_1".to_owned(), "scene_2".to_owned()],
        symbols: vec![scene1, scene2, badge_symbol, button_symbol],
        library_folders: vec![
            "UI".to_owned(),
            "UI/Icons".to_owned(),
            "UI/Buttons".to_owned(),
        ],
        sources: vec![SourceUnit {
            id: "src_1".to_owned(),
            path: "scripts/MainHelper.as".to_owned(),
            language: script_lang,
            source: if script_lang == ScriptLanguage::ActionScript3 {
                "package {\n  import flash.display.MovieClip;\n  public class MainHelper extends MovieClip {\n    trace(\"helper-ctor\");\n  }\n}\n".to_owned()
            } else {
                "var helperReady = 1;\ntrace(\"helper-avm1\");\n".to_owned()
            },
        }],
        resources: vec![png_res, wav_res],
        document_class: if script_lang == ScriptLanguage::ActionScript3 {
            Some("MainHelper".to_owned())
        } else {
            None
        },
        script_language: None,
        also_compile_compatible_scripts: true,
    }
}

#[test]
fn t188_all_seven_profiles_round_trip_and_never_mutate_live_project() {
    let temp_root = std::env::temp_dir().join(format!("neoflash-t188-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_root);
    std::fs::create_dir_all(&temp_root).expect("create temp dir");

    for profile in FlaTargetProfile::ALL {
        let script_lang = if profile.supports_as3() {
            ScriptLanguage::ActionScript3
        } else {
            ScriptLanguage::ActionScript2
        };
        let mut project = build_rich_authoring_project(script_lang);
        let matrix = [6.25, -0.5, 0.75, 9., 12.5, -3.25];
        if !profile.is_legacy_binary() {
            let key = &mut project.symbols[1].timeline.layers[0].keyframes[0];
            key.bitmap_fills.push(neoflash_core::AuthoredBitmapFill {
                element_id: key.elements[0].id.clone(),
                resource_id: "res_bmp_1".into(),
                matrix,
                repeat: false,
                smoothing: true,
            });
        }
        let check_bitmap = |reopened: &Project| {
            let brush = reopened
                .symbols
                .iter()
                .flat_map(|s| &s.timeline.layers)
                .flat_map(|l| &l.keyframes)
                .flat_map(|k| &k.bitmap_fills)
                .find(|f| f.matrix == matrix)
                .expect("reopened image fill with all six affine coefficients");
            assert!(!brush.repeat && brush.smoothing);
            let pixels = reopened
                .resource(&brush.resource_id)
                .unwrap()
                .decode_image()
                .unwrap();
            assert_eq!(&pixels.rgba[..4], &[220, 40, 90, 255]);
        };
        let original_snapshot = project.clone();

        let preflight = preflight_fla_export(&project, profile);
        assert!(
            preflight.can_export(),
            "Profile {:?} should pass preflight without blocking items: {:?}",
            profile,
            preflight.blocking_items()
        );

        let options = FlaExportOptions::default();
        if matches!(profile, FlaTargetProfile::UncompressedXfl) {
            let xfl_dir = temp_root.join("uncompressed_project");
            let report = export_fla_with_profile(&project, profile, &options, &xfl_dir)
                .expect("export uncompressed XFL directory");
            assert!(report.can_export());
            assert!(xfl_dir.join("DOMDocument.xml").is_file());
            assert!(xfl_dir.join("META-INF/metadata.xml").is_file());
            assert!(xfl_dir.join("PublishSettings.xml").is_file());
            assert!(xfl_dir.join("LIBRARY").is_dir());

            let dom_xml = std::fs::read_to_string(xfl_dir.join("DOMDocument.xml")).unwrap();
            assert!(dom_xml.contains(&format!("xflVersion=\"{}\"", profile.xfl_version())));
            assert!(dom_xml.contains(&format!("creatorInfo=\"{}\"", profile.creator_info())));
            assert!(
                dom_xml
                    .contains("<BitmapFill bitmapPath=\"bitmap_1.png\" bitmapIsClipped=\"true\"")
            );

            let reimported =
                neoflash_import::import_project(&xfl_dir).expect("reimport XFL directory");
            assert_eq!(reimported.width, 640);
            assert_eq!(reimported.height, 480);
            assert_eq!(reimported.fps, 30);
            assert_eq!(reimported.background, [24, 32, 48, 255]);
            assert_eq!(reimported.scenes.len(), 2);
            check_bitmap(&reimported);
        } else {
            let file_name = format!("export_{:?}.fla", profile);
            let out_path = temp_root.join(file_name);
            let report = export_fla_with_profile(&project, profile, &options, &out_path)
                .expect("export FLA file with profile");
            assert!(report.can_export());
            assert!(out_path.is_file());

            let (bytes, byte_report) = export_fla_bytes_with_profile(&project, profile, &options)
                .expect("export FLA bytes with profile");
            assert!(byte_report.can_export());
            assert!(!bytes.is_empty());

            let reimported = import_fla_bytes(&bytes).expect("reimport FLA bytes");
            assert_eq!(reimported.width, 640);
            assert_eq!(reimported.height, 480);
            assert_eq!(reimported.fps, 30);
            assert_eq!(reimported.background, [24, 32, 48, 255]);
            assert_eq!(reimported.scenes.len(), 2);
            assert!(reimported.symbols.iter().any(|s| s.name == "BadgeClip"));
            assert!(reimported.symbols.iter().any(|s| s.name == "ActionBtn"));
            if !profile.is_legacy_binary() {
                check_bitmap(&reimported);
            }
        }

        // Verify live project was never mutated
        assert_eq!(project, original_snapshot);
    }

    let _ = std::fs::remove_dir_all(&temp_root);
}

#[test]
fn t188_preflight_blocks_js_ts_and_mixed_vm_unless_strip_enabled() {
    let mut project = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    // Add a TypeScript frame script -> should block Flash/Animate export by default
    project.symbols[0].timeline.scripts.push(FrameScript {
        layer: None,
        frame: 1,
        script: Script {
            language: ScriptLanguage::TypeScript,
            source: "const x: number = 42;".to_owned(),
        },
    });
    // Also add an AS2 object script -> mixed AVM1 + AVM2
    project.symbols[0].timeline.layers[0].keyframes[0].elements[0]
        .scripts
        .push(ObjectScript {
            event: ObjectEvent::Load,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "stop();".to_owned(),
            },
        });

    let report = preflight_fla_export(&project, FlaTargetProfile::AnimateCC);
    assert!(!report.can_export());
    assert!(
        report
            .blocking_items()
            .iter()
            .any(|i| i.code == "script_web_language" && i.category == FlaFeatureCategory::Scripts)
    );
    assert!(
        report
            .blocking_items()
            .iter()
            .any(|i| i.code == "mixed_avm1_avm2_scripts")
    );

    // Ensure atomic target protection: existing file at target path is untouched when blocked
    let temp_file =
        std::env::temp_dir().join(format!("neoflash-blocked-{}.fla", std::process::id()));
    std::fs::write(&temp_file, b"ORIGINAL_SENTINEL").unwrap();
    let res = export_fla_with_profile(
        &project,
        FlaTargetProfile::AnimateCC,
        &FlaExportOptions::default(),
        &temp_file,
    );
    assert!(res.is_err());
    assert_eq!(
        std::fs::read(&temp_file).unwrap(),
        b"ORIGINAL_SENTINEL",
        "blocked export must never overwrite target file"
    );

    // Enabling strip_unsupported_scripts converts blocking script items to Omitted and succeeds
    let strip_opts = FlaExportOptions {
        strip_unsupported_scripts: true,
        ..FlaExportOptions::default()
    };
    let strip_report =
        preflight_fla_export_with_options(&project, FlaTargetProfile::AnimateCC, &strip_opts);
    assert!(strip_report.can_export());
    assert!(strip_report.count_by_disposition(FlaFeatureDisposition::Omitted) >= 2);
    let ok_report = export_fla_with_profile(
        &project,
        FlaTargetProfile::AnimateCC,
        &strip_opts,
        &temp_file,
    )
    .expect("export succeeds when strip_unsupported_scripts is true");
    assert!(ok_report.can_export());
    let _ = std::fs::remove_file(&temp_file);
}

#[test]
fn t188_motion_ik_warp_camera_and_text_outlining_bake_on_derived_copy() {
    let mut project = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    {
        let layer = &mut project.symbols[0].timeline.layers[0];
        layer.keyframes[0].tween = Some(Easing::Linear);
        layer.keyframes[0].tween_kind = TweenKind::Motion;
        layer.keyframes[0].camera = Some(CameraPose {
            x: 15.0,
            y: -10.0,
            zoom: 1.2,
            rotation: 5.0,
            ..CameraPose::default()
        });
        layer.keyframes[0].ik_armatures.push(IkArmature {
            id: "arm_1".to_owned(),
            name: "Arm".to_owned(),
            bones: vec![IkBone {
                id: "bone_1".to_owned(),
                element_id: "inst_badge".to_owned(),
                parent_bone_id: None,
                length: 50.0,
                min_angle: None,
                max_angle: None,
                stiffness: 1.0,
            }],
            effector_bone_id: "bone_1".to_owned(),
            target_pos: [120.0, 90.0],
            pole_pos: None,
        });
        layer.keyframes[0].asset_warps.push(AssetWarpRig {
            element_id: "grad_shape".to_owned(),
            pins: vec![WarpPin {
                id: "pin_1".to_owned(),
                kind: WarpPinKind::Open,
                rest_pos: [10.0, 10.0],
                pos: [18.0, 14.0],
                rotation: 0.0,
                stiffness: 1.0,
            }],
            envelop_subdivisions: 4,
        });
        // Variable-width stroke on grad_shape
        layer.keyframes[0].elements[2].set_stroke_width_profile(StrokeWidthProfile::from_preset(
            StrokeProfilePreset::TaperBoth,
        ));
        layer.keyframes[1].keyed_properties = Some(vec![TweenProperty::X, TweenProperty::Y]);
    }
    let live_snapshot = project.clone();

    let opts = FlaExportOptions {
        bake_unsupported_tweens: true,
        outline_unsupported_text: true,
        ..FlaExportOptions::default()
    };
    let (bytes, report) =
        export_fla_bytes_with_profile(&project, FlaTargetProfile::FlashCS6, &opts)
            .expect("bake and outline FLA export");
    assert!(report.can_export());
    assert!(report.count_by_disposition(FlaFeatureDisposition::Baked) >= 4);
    assert!(report.count_by_disposition(FlaFeatureDisposition::Outlined) >= 1);

    let reimported = import_fla_bytes(&bytes).expect("reimport baked CS6 FLA");
    // Outlined text should have been converted to vector paths (no TextBox left)
    let has_textbox = reimported.symbols.iter().any(|s| {
        s.timeline.layers.iter().any(|l| {
            l.keyframes.iter().any(|k| {
                k.elements
                    .iter()
                    .any(|e| matches!(e.kind, ElementKind::TextBox { .. }))
            })
        })
    });
    assert!(!has_textbox, "TextBox should be outlined into vector paths");

    // Live project must still have Motion tween, IK, AssetWarp, Camera, and TextBox untouched
    assert_eq!(project, live_snapshot);
}

#[test]
fn t189_legacy_binary_fla_cs4_and_flash8_round_trip() {
    for profile in [
        FlaTargetProfile::LegacyFlashCS4,
        FlaTargetProfile::LegacyFlash8,
    ] {
        let lang = if profile == FlaTargetProfile::LegacyFlashCS4 {
            ScriptLanguage::ActionScript3
        } else {
            ScriptLanguage::ActionScript2
        };
        let project = build_rich_authoring_project(lang);
        let (bytes, report) =
            export_legacy_binary_fla_bytes(&project, profile).expect("write legacy binary FLA");
        assert!(report.can_export());
        // Verify OLE2 CFB magic signature
        assert_eq!(
            &bytes[0..8],
            &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]
        );

        let reimported = import_fla_bytes(&bytes).expect("reimport legacy binary FLA");
        assert_eq!(reimported.width, 640);
        assert_eq!(reimported.height, 480);
        assert_eq!(reimported.fps, 30);
        assert_eq!(reimported.background, [24, 32, 48, 255]);
        assert_eq!(reimported.scenes.len(), 2);
        assert!(reimported.symbols.iter().any(|s| s.name == "BadgeClip"));
        assert!(reimported.symbols.iter().any(|s| s.name == "ActionBtn"));
        assert!(!reimported.resources.is_empty());

        let root_sym = reimported.symbol(&reimported.root).expect("root scene");
        assert_eq!(root_sym.timeline.frame_count, 6);
        assert!(
            root_sym
                .timeline
                .scripts
                .iter()
                .any(|fs| fs.script.source.contains("stop()")),
            "frame script must round-trip in {:?}",
            profile
        );
        let first_kf = &root_sym.timeline.layers[0].keyframes[0];
        assert_eq!(first_kf.label, "intro");
        assert!(first_kf.sound.is_some());
        assert!(
            first_kf
                .elements
                .iter()
                .any(|e| matches!(e.kind, ElementKind::Instance { .. }))
        );
        assert!(
            first_kf
                .elements
                .iter()
                .any(|e| matches!(e.kind, ElementKind::TextBox { .. }))
        );
    }
}

#[test]
fn t192_publish_swf_profiles_compressions_and_bytecode_execution() {
    // 1. Test FlashPlayer8Avm1 across FWS, CWS, and ZWS + AVM1 bytecode execution
    let avm1_project = build_rich_authoring_project(ScriptLanguage::ActionScript2);
    for compression in [
        SwfCompression::UncompressedFws,
        SwfCompression::DeflateCws,
        SwfCompression::LzmaZws,
    ] {
        let opts = SwfPublishOptions {
            profile: SwfPublishProfile::FlashPlayer8Avm1,
            compression,
            swf_version_override: (compression == SwfCompression::LzmaZws).then_some(13),
            outline_text: true,
            ..SwfPublishOptions::default()
        };
        let (swf_bytes, report) =
            publish_swf_bytes(&avm1_project, &opts).expect("publish AVM1 SWF");
        assert!(report.can_proceed());
        match compression {
            SwfCompression::UncompressedFws => {
                assert_eq!(&swf_bytes[0..3], b"FWS");
                assert_eq!(swf_bytes[3], 8);
            }
            SwfCompression::DeflateCws => {
                assert_eq!(&swf_bytes[0..3], b"CWS");
                assert_eq!(swf_bytes[3], 8);
            }
            SwfCompression::LzmaZws => {
                assert_eq!(&swf_bytes[0..3], b"ZWS");
                assert!(swf_bytes[3] >= 13);
            }
        }

        let reimported = import_swf_bytes(&swf_bytes).expect("reimport AVM1 SWF");
        assert_eq!(reimported.width, 640);
        assert_eq!(reimported.height, 480);
        assert_eq!(reimported.fps, 30);
        assert_eq!(reimported.background, [24, 32, 48, 255]);

        let playback = play_swf_bytes(&swf_bytes, 6).expect("play AVM1 SWF");
        assert_eq!(playback.vm_kind, SwfVmKind::Avm1);
        assert!(
            !playback.frames_executed[0].playing,
            "stop() action on frame 0 must stop playback"
        );
        assert!(
            playback.trace_output.iter().any(|t| t == "frame1-ready"),
            "AVM1 trace output must include frame1-ready, got {:?}",
            playback.trace_output
        );
        assert!(!playback.frames_executed.is_empty());
        assert!(!playback.frames_executed[0].display_list.is_empty());
        assert!(!playback.audio_events.is_empty());
    }

    // 2. Test FlashPlayer9Avm2 and FlashPlayer10Avm2 + AVM2 DoABC2 / SymbolClass execution
    let avm2_project = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    for profile in [
        SwfPublishProfile::FlashPlayer9Avm2,
        SwfPublishProfile::FlashPlayer10Avm2,
    ] {
        let opts = SwfPublishOptions {
            profile,
            compression: SwfCompression::DeflateCws,
            outline_text: true,
            ..SwfPublishOptions::default()
        };
        let (swf_bytes, report) =
            publish_swf_bytes(&avm2_project, &opts).expect("publish AVM2 SWF");
        assert!(report.can_proceed());
        assert_eq!(&swf_bytes[0..3], b"CWS");
        assert_eq!(swf_bytes[3], profile.swf_version());

        let reimported = import_swf_bytes(&swf_bytes).expect("reimport AVM2 SWF");
        assert_eq!(reimported.width, 640);
        assert_eq!(reimported.height, 480);
        assert_eq!(reimported.fps, 30);
        assert_eq!(reimported.document_class.as_deref(), Some("MainHelper"));
        assert!(!reimported.sources.is_empty());

        let playback = play_swf_bytes(&swf_bytes, 6).expect("play AVM2 SWF");
        assert_eq!(playback.vm_kind, SwfVmKind::Avm2);
        assert!(!playback.frames_executed[0].playing);
        assert!(
            playback.trace_output.iter().any(|t| t == "frame1-ready"),
            "AVM2 addFrameScript trace must execute, got {:?}",
            playback.trace_output
        );
    }

    // 3. Test atomic publish_swf file writer
    let tmp_swf = std::env::temp_dir().join(format!("neoflash-pub-{}.swf", std::process::id()));
    let pub_report = publish_swf(
        &avm2_project,
        &tmp_swf,
        &SwfPublishOptions {
            profile: SwfPublishProfile::FlashPlayer10Avm2,
            outline_text: true,
            ..SwfPublishOptions::default()
        },
    )
    .expect("publish_swf to disk");
    assert!(pub_report.can_proceed());
    assert!(tmp_swf.is_file());
    let _ = std::fs::remove_file(&tmp_swf);
}

#[test]
fn t192_swf_preflight_blocks_incompatible_scripts_unless_scriptless_mode() {
    let mut project = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    // Publishing AS3 project to FlashPlayer8Avm1 must block by default
    let avm1_opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    let report = preflight_swf_publish(&project, &avm1_opts);
    assert!(!report.can_proceed());
    assert!(publish_swf_bytes(&project, &avm1_opts).is_err());

    // With scriptless_mode = true, publishing visual-only SWF succeeds
    let scriptless_opts = SwfPublishOptions {
        scriptless_mode: true,
        outline_text: true,
        ..avm1_opts
    };
    let (swf_bytes, ok_report) =
        publish_swf_bytes(&project, &scriptless_opts).expect("scriptless SWF publish");
    assert!(ok_report.can_proceed());
    assert!(import_swf_bytes(&swf_bytes).is_ok());

    // Adding a JavaScript frame script blocks AVM2 publish unless scriptless_mode is true
    project.symbols[0].timeline.scripts.push(FrameScript {
        layer: None,
        frame: 2,
        script: Script {
            language: ScriptLanguage::JavaScript,
            source: "console.log('hi');".to_owned(),
        },
    });
    let avm2_opts = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer10Avm2,
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    assert!(!preflight_swf_publish(&project, &avm2_opts).can_proceed());
    assert!(publish_swf_bytes(&project, &avm2_opts).is_err());

    let mut unsupported = Project::demo();
    strip_project_scripts(&mut unsupported);
    let root_id = unsupported.root.clone();
    unsupported
        .symbol_mut(&root_id)
        .expect("demo root")
        .timeline
        .scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: "with (stage) { trace(\"lost\"); }".to_owned(),
        },
    }];
    let unsupported_report = preflight_swf_publish(&unsupported, &avm2_opts);
    assert!(!unsupported_report.can_proceed());
    assert!(unsupported_report.items.iter().any(|item| {
        item.code == "swf_avm2_frame_script_unsupported_syntax"
            && item.location.contains("frame[0]")
            && item.message.contains("bounded SWF compiler")
    }));
    assert!(publish_swf_bytes(&unsupported, &avm2_opts).is_err());

    unsupported
        .symbol_mut(&root_id)
        .expect("demo root")
        .timeline
        .scripts[0]
        .script
        .source =
        "var x:Number = 1.5; do { if (x > 1) { x = 2; trace(x); } } while (false); stop(); gotoAndStop(1);".to_owned();
    let supported_report = preflight_swf_publish(&unsupported, &avm2_opts);
    assert!(
        supported_report.can_proceed(),
        "supported bounded statements should pass: {:?}",
        supported_report.items
    );
}

#[test]
fn t205_expanded_avm1_and_avm2_swf_compiler_executes_control_flow_functions_and_properties() {
    // 1. AVM1 (AS2) full script compilation & execution:
    //    variables, compound assignments, ++/--, if/else, while, for, user functions,
    //    MovieClip properties (_x, _y, this._x, hero._x), Math calls, and on(release)/onClipEvent(enterFrame).
    let mut avm1_proj = build_rich_authoring_project(ScriptLanguage::ActionScript2);
    strip_project_scripts(&mut avm1_proj);
    let root_id = avm1_proj.root.clone();
    // Reject AVM1 object handlers ('on (release) { ... }') inside timeline frame scripts.
    avm1_proj
        .symbol_mut(&root_id)
        .expect("root")
        .timeline
        .scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: "on (release) { trace('bad'); }".to_owned(),
        },
    }];
    let bad_frame_handler_report = preflight_swf_publish(
        &avm1_proj,
        &SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1),
    );
    assert!(
        !bad_frame_handler_report.can_proceed(),
        "button 'on (...)' handler in a frame script must be blocked by preflight"
    );

    avm1_proj
        .symbol_mut(&root_id)
        .expect("root")
        .timeline
        .scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: r#"
                function computeBonus(base, mult) {
                    var result = base * mult;
                    if (result > 25) {
                        result -= 5;
                    } else {
                        result += 5;
                    }
                    return result;
                }
                var total = 0;
                var i = 1;
                while (i <= 4) {
                    total += i;
                    i++;
                }
                for (var j = 0; j < 3; j++) {
                    total += 2;
                }
                var bonus = computeBonus(total, 2);
                this._x = 140;
                this._x += 10;
                heroBadge._x = 220;
                heroBadge._y = 95;
                trace("avm1-bonus=" + bonus);
                trace("avm1-this-x=" + this._x);
                trace("avm1-hero=" + heroBadge._x + "," + heroBadge._y);
                stop();
            "#
            .to_owned(),
        },
    }];
    // Attach a genuine button instance script (`on (release)`) on the button placement.
    if let Some(btn_el) = avm1_proj
        .symbol_mut(&root_id)
        .expect("root")
        .timeline
        .layers[0]
        .keyframes[0]
        .elements
        .iter_mut()
        .find(|el| el.id == "inst_btn")
    {
        btn_el.scripts.push(ObjectScript {
            event: ObjectEvent::Click,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "on (release) { trace('btn-clicked'); }".to_owned(),
            },
        });
    }

    let avm1_opts = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer8Avm1,
        compression: SwfCompression::UncompressedFws,
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    let (avm1_bytes, avm1_report) =
        publish_swf_bytes(&avm1_proj, &avm1_opts).expect("publish expanded AVM1 SWF");
    assert!(avm1_report.can_proceed());
    let avm1_play = play_swf_bytes(&avm1_bytes, 2).expect("play expanded AVM1 SWF");
    assert_eq!(
        avm1_play.trace_output,
        vec![
            "avm1-bonus=27".to_owned(),
            "avm1-this-x=150".to_owned(),
            "avm1-hero=220,95".to_owned(),
        ]
    );
    let hero_entry = avm1_play.frames_executed[0]
        .display_list
        .iter()
        .find(|e| e.name == "heroBadge")
        .expect("heroBadge instance on stage");
    assert_eq!(hero_entry.x, 220.0);
    assert_eq!(hero_entry.y, 95.0);

    // 2. AVM2 (AS3) full script compilation & execution:
    //    typed variables, floats, expressions, if/else, while, for, user functions,
    //    and MovieClip property access/mutation (this.x, heroBadge.x, heroBadge.y).
    let mut avm2_proj = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    strip_project_scripts(&mut avm2_proj);
    let root_id = avm2_proj.root.clone();
    avm2_proj
        .symbol_mut(&root_id)
        .expect("root")
        .timeline
        .scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: r#"
                function calcScore(a:Number, b:Number):Number {
                    var s:Number = a * b;
                    if (s >= 20 && b > 0) {
                        s = s - 3;
                    } else {
                        s = s + 3;
                    }
                    return s;
                }
                var acc:int = 0;
                var k:int = 1;
                while (k <= 3) {
                    acc += k;
                    k++;
                }
                for (var m:int = 0; m < 4; m++) {
                    acc += 2;
                }
                var finalScore:Number = calcScore(acc, 2);
                this.x = 80;
                this.x += 25;
                heroBadge.x = 310;
                heroBadge.x += 15;
                heroBadge.y = 180;
                trace("avm2-score=" + finalScore);
                trace("avm2-this-x=" + this.x);
                trace("avm2-hero=" + heroBadge.x + "," + heroBadge.y);
                stop();
            "#
            .to_owned(),
        },
    }];

    let avm2_opts = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer10Avm2,
        compression: SwfCompression::DeflateCws,
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    let (avm2_bytes, avm2_report) =
        publish_swf_bytes(&avm2_proj, &avm2_opts).expect("publish expanded AVM2 SWF");
    assert!(avm2_report.can_proceed());
    let avm2_play = play_swf_bytes(&avm2_bytes, 2).expect("play expanded AVM2 SWF");
    assert_eq!(
        avm2_play.trace_output,
        vec![
            "avm2-score=25".to_owned(),
            "avm2-this-x=105".to_owned(),
            "avm2-hero=325,180".to_owned(),
        ]
    );
    let avm2_hero = avm2_play.frames_executed[0]
        .display_list
        .iter()
        .find(|e| e.name == "heroBadge")
        .expect("heroBadge instance on stage in AVM2");
    assert_eq!(avm2_hero.x, 325.0);
    assert_eq!(avm2_hero.y, 180.0);
}

#[test]
fn t199_swf_preserves_dense_layers_and_changed_artwork_for_stable_ids() {
    let mut dense = Project::demo();
    dense.sources.clear();
    dense.document_class = None;
    let root_id = dense.root.clone();
    let dense_root = dense.symbol_mut(&root_id).expect("demo root");
    dense_root.timeline = Timeline {
        frame_count: 1,
        layers: vec![Layer {
            id: "dense-layer".to_owned(),
            name: "Dense".to_owned(),
            visible: true,
            locked: false,
            properties: LayerProperties::default(),
            keyframes: vec![Keyframe {
                frame: 0,
                elements: (0..16)
                    .map(|index| Element {
                        id: format!("dense-{index}"),
                        name: format!("dense-{index}"),
                        transform: Transform {
                            x: f64::from(index) * 12.0,
                            ..Transform::default()
                        },
                        kind: ElementKind::Rectangle {
                            width: 10.0,
                            height: 10.0,
                            fill: [index * 8, 80, 180, 255],
                            stroke: [0, 0, 0, 0],
                            stroke_width: 0.0,
                        },
                        ..Element::default()
                    })
                    .collect(),
                ..Keyframe::default()
            }],
        }],
        scripts: Vec::new(),
        guides: Vec::new(),
    };
    let options = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer10Avm2,
        compression: SwfCompression::UncompressedFws,
        scriptless_mode: true,
        ..SwfPublishOptions::default()
    };
    let (dense_bytes, _) = publish_swf_bytes(&dense, &options).expect("publish dense SWF");
    let dense_playback = play_swf_bytes(&dense_bytes, 1).expect("play dense SWF");
    assert_eq!(dense_playback.frames_executed[0].display_list.len(), 16);
    let depths: std::collections::BTreeSet<_> = dense_playback.frames_executed[0]
        .display_list
        .iter()
        .map(|entry| entry.depth)
        .collect();
    assert_eq!(depths.len(), 16);

    let mut changed = Project::demo();
    changed.sources.clear();
    changed.document_class = None;
    let root_id = changed.root.clone();
    let changed_root = changed.symbol_mut(&root_id).expect("demo root");
    let shape = |frame, fill| Keyframe {
        frame,
        elements: vec![Element {
            id: "stable-id".to_owned(),
            name: "stable-art".to_owned(),
            kind: ElementKind::Rectangle {
                width: 20.0,
                height: 20.0,
                fill,
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Element::default()
        }],
        ..Keyframe::default()
    };
    changed_root.timeline = Timeline {
        frame_count: 2,
        layers: vec![Layer {
            id: "changed-layer".to_owned(),
            name: "Changed".to_owned(),
            visible: true,
            locked: false,
            properties: LayerProperties::default(),
            keyframes: vec![shape(0, [255, 0, 0, 255]), shape(1, [0, 0, 255, 255])],
        }],
        scripts: Vec::new(),
        guides: Vec::new(),
    };
    let (changed_bytes, _) = publish_swf_bytes(&changed, &options).expect("publish changed SWF");
    let changed_playback = play_swf_bytes(&changed_bytes, 2).expect("play changed SWF");
    assert_eq!(changed_playback.frames_executed.len(), 2);
    assert_ne!(
        changed_playback.frames_executed[0].display_list[0].character_id,
        changed_playback.frames_executed[1].display_list[0].character_id,
        "a stable element id must not reuse stale SWF artwork"
    );
}

#[test]
fn t199_fla_preflight_never_claims_unserialized_filters_or_video_are_exact() {
    let mut project = Project::demo();
    let root_id = project.root.clone();
    let root = project.symbol_mut(&root_id).expect("demo root");
    let keyframe = &mut root.timeline.layers[0].keyframes[0];
    // AdjustColor-equivalent ColorMatrix is serialized as <AdjustColorFilter> on XFL profiles
    // and blocked only on legacy binary FLA profiles, whereas an arbitrary 4x5 ColorMatrix
    // (such as an R<->B channel swap) is blocked across all FLA/XFL profiles.
    keyframe.elements[0].filters = vec![FilterSpec::ColorMatrix {
        matrix: neoflash_core::IDENTITY_COLOR_MATRIX,
    }];
    for profile in FlaTargetProfile::ALL {
        let report = preflight_fla_export(&project, profile);
        if profile.is_legacy_binary() {
            assert!(
                report
                    .items
                    .iter()
                    .any(|item| item.code == "filter_not_serialized"
                        && item.disposition == FlaFeatureDisposition::Blocking)
            );
        } else {
            assert!(
                report
                    .items
                    .iter()
                    .any(|item| item.code == "filter_serialized"
                        && item.disposition == FlaFeatureDisposition::Exact),
                "{profile:?}: {report:?}"
            );
        }
    }

    let root = project.symbol_mut(&root_id).expect("demo root");
    let non_adjust_channel_swap = [
        0.0, 0.0, 1.0, 0.0, 0.0, //
        0.0, 1.0, 0.0, 0.0, 0.0, //
        1.0, 0.0, 0.0, 0.0, 0.0, //
        0.0, 0.0, 0.0, 1.0, 0.0,
    ];
    root.timeline.layers[0].keyframes[0].elements[0].filters = vec![FilterSpec::ColorMatrix {
        matrix: non_adjust_channel_swap,
    }];

    for profile in FlaTargetProfile::ALL {
        let report = preflight_fla_export(&project, profile);
        assert!(report.items.iter().any(|item| {
            item.code == "filter_not_serialized"
                && item.disposition == FlaFeatureDisposition::Blocking
                && item.message.contains("ColorMatrix")
        }));
        assert!(!report.can_export());
    }

    let root = project.symbol_mut(&root_id).expect("demo root");
    let keyframe = &mut root.timeline.layers[0].keyframes[0];
    let blur = FilterSpec::Blur {
        blur_x: 4.0,
        blur_y: 4.0,
        quality: 1,
    };
    keyframe.elements[0].filters = vec![blur.clone(); 3];
    keyframe.filters = vec![blur.clone(); 3];
    root.timeline.layers[0].properties.filters = vec![blur; 3];
    let overflow = preflight_fla_export(&project, FlaTargetProfile::AnimateCC);
    assert!(overflow.items.iter().any(|item| {
        item.code == "effective_filter_stack_too_large"
            && item.disposition == FlaFeatureDisposition::Blocking
    }));

    let root = project.symbol_mut(&root_id).expect("demo root");
    root.timeline.layers[0].properties.filters.clear();
    let keyframe = &mut root.timeline.layers[0].keyframes[0];
    keyframe.filters.clear();
    keyframe.elements[0].filters.clear();
    keyframe.elements[0].kind = ElementKind::Video {
        width: 320.0,
        height: 180.0,
    };
    let report = preflight_fla_export(&project, FlaTargetProfile::AnimateCC);
    let video = report
        .items
        .iter()
        .find(|item| item.code == "video_instance")
        .expect("video finding");
    assert_eq!(video.disposition, FlaFeatureDisposition::Approximated);
    assert_ne!(video.disposition, FlaFeatureDisposition::Exact);

    let strict = FlaExportOptions {
        allow_approximations: false,
        ..FlaExportOptions::default()
    };
    let strict_report =
        preflight_fla_export_with_options(&project, FlaTargetProfile::AnimateCC, &strict);
    assert!(strict_report.items.iter().any(|item| {
        item.code == "video_instance" && item.disposition == FlaFeatureDisposition::Blocking
    }));

    let mut filter_project = Project::demo();
    strip_project_scripts(&mut filter_project);
    let filter_root_id = filter_project.root.clone();
    let mut disabled_blur = FilterSpec::Blur {
        blur_x: 6.0,
        blur_y: 4.0,
        quality: 1,
    };
    disabled_blur.set_enabled(false);
    filter_project
        .symbol_mut(&filter_root_id)
        .unwrap()
        .timeline
        .layers[0]
        .keyframes[0]
        .elements[0]
        .filters = vec![disabled_blur];
    filter_project.upgrade_format_for_features();
    let xfl_dir = std::env::temp_dir().join(format!(
        "neoflash-t199-disabled-filter-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&xfl_dir);
    export_fla_with_profile(
        &filter_project,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .expect("export disabled filter to XFL");
    let dom = std::fs::read_to_string(xfl_dir.join("DOMDocument.xml")).unwrap();
    assert!(dom.contains("<BlurFilter"));
    assert!(dom.contains("quality=\"1\""));
    assert!(dom.contains("isEnabled=\"false\""));
    let _ = std::fs::remove_dir_all(&xfl_dir);

    let stops: Vec<u32> = (0..16).map(|index| index * 0x010101).collect();
    let mut legacy = Project::demo();
    strip_project_scripts(&mut legacy);
    let legacy_filter_target = legacy
        .symbols
        .iter_mut()
        .flat_map(|symbol| &mut symbol.timeline.layers)
        .flat_map(|layer| &mut layer.keyframes)
        .flat_map(|key| &mut key.elements)
        .find(|element| matches!(element.kind, ElementKind::Instance { .. }))
        .expect("demo has a symbol instance for legacy filter serialization");
    legacy_filter_target.filters = vec![FilterSpec::GradientGlow {
        distance: 4.0,
        angle: 45.0,
        colors: stops,
        alphas: vec![1.0; 16],
        ratios: (0..16).map(|index| index * 17).collect(),
        blur_x: 4.0,
        blur_y: 4.0,
        strength: 1.0,
        quality: 1,
        placement: "outer".to_owned(),
        knockout: false,
    }];
    legacy.upgrade_format_for_features();
    let legacy_report = preflight_fla_export(&legacy, FlaTargetProfile::LegacyFlashCS4);
    assert!(legacy_report.items.iter().any(|item| {
        item.code == "legacy_filter_gradient_stop_limit"
            && item.disposition == FlaFeatureDisposition::Blocking
    }));
    assert!(
        export_legacy_binary_fla_bytes(&legacy, FlaTargetProfile::LegacyFlashCS4).is_err(),
        "a valid 16-stop NeoFlash filter must not be silently truncated to 15 in legacy FLA"
    );
}

#[test]
fn t199_fla_preflight_reports_frame_rate_clamp_before_export() {
    let mut project = Project::demo();
    project.fps = 121;

    let report = preflight_fla_export(&project, FlaTargetProfile::AnimateCC);
    assert!(report.items.iter().any(|item| {
        item.code == "frame_rate_clamped"
            && item.location == "Project.fps"
            && item.disposition == FlaFeatureDisposition::Approximated
            && item.message.contains("120 fps")
    }));
    assert!(!report.items.iter().any(|item| {
        item.code == "document_frame_rate_exact" && item.disposition == FlaFeatureDisposition::Exact
    }));

    let strict = FlaExportOptions {
        allow_approximations: false,
        ..FlaExportOptions::default()
    };
    let strict_report =
        preflight_fla_export_with_options(&project, FlaTargetProfile::AnimateCC, &strict);
    assert!(strict_report.items.iter().any(|item| {
        item.code == "frame_rate_clamped" && item.disposition == FlaFeatureDisposition::Blocking
    }));

    let (prepared, prepared_report) = prepare_project_for_fla_profile(
        &project,
        FlaTargetProfile::AnimateCC,
        &FlaExportOptions::default(),
    );
    assert_eq!(prepared.fps, 120);
    assert!(prepared_report.items.iter().any(|item| {
        item.code == "frame_rate_clamped" && item.disposition == FlaFeatureDisposition::Approximated
    }));

    project.fps = 120;
    let exact = preflight_fla_export(&project, FlaTargetProfile::AnimateCC);
    assert!(exact.items.iter().any(|item| {
        item.code == "document_frame_rate_exact" && item.disposition == FlaFeatureDisposition::Exact
    }));
    assert!(
        !exact
            .items
            .iter()
            .any(|item| item.code == "frame_rate_clamped")
    );
}

fn collect_swf_tags(fws_bytes: &[u8]) -> Vec<(u16, Vec<u8>)> {
    assert_eq!(&fws_bytes[0..3], b"FWS", "expected uncompressed FWS header");
    let nbits = (fws_bytes[8] >> 3) as usize;
    let rect_bytes = (5 + 4 * nbits).div_ceil(8);
    let mut pos = 8 + rect_bytes + 4;
    let mut out = Vec::new();
    while pos + 2 <= fws_bytes.len() {
        let code_and_len = u16::from_le_bytes([fws_bytes[pos], fws_bytes[pos + 1]]);
        pos += 2;
        let tag_code = code_and_len >> 6;
        let mut len = usize::from(code_and_len & 0x3f);
        if len == 0x3f {
            len = u32::from_le_bytes(fws_bytes[pos..pos + 4].try_into().unwrap()) as usize;
            pos += 4;
        }
        let payload = fws_bytes[pos..pos + len].to_vec();
        pos += len;
        out.push((tag_code, payload));
        if tag_code == 0 {
            break;
        }
    }
    out
}

fn collect_avm1_opcodes(actions: &[u8]) -> Vec<(u8, Vec<u8>)> {
    let mut pos = 0usize;
    let mut ops = Vec::new();
    while pos < actions.len() {
        let op = actions[pos];
        pos += 1;
        if op == 0 {
            break;
        }
        if op >= 0x80 {
            let len = usize::from(u16::from_le_bytes([actions[pos], actions[pos + 1]]));
            pos += 2;
            let payload = actions[pos..pos + len].to_vec();
            pos += len;
            ops.push((op, payload));
        } else {
            ops.push((op, Vec::new()));
        }
    }
    ops
}

fn read_abc_u30(data: &[u8], pos: &mut usize) -> u32 {
    let mut result = 0u32;
    let mut shift = 0u32;
    for _ in 0..5 {
        let b = data[*pos];
        *pos += 1;
        result |= u32::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            break;
        }
        shift += 7;
    }
    result
}

#[test]
fn t241_avm1_raw_bytecode_opcodes_short_circuit_and_nested_movieclips() {
    let mut proj = build_rich_authoring_project(ScriptLanguage::ActionScript2);
    strip_project_scripts(&mut proj);
    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id).unwrap().timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: r#"
                var rhsCalls = 0;
                function bumpRhs(val) {
                    rhsCalls = rhsCalls + 1;
                    return val;
                }
                var modVal = 17 % 5;
                var bitAnd = 12 & 10;
                var bitOr = 12 | 10;
                var bitXor = 12 ^ 10;
                var shlVal = 3 << 4;
                var shrVal = -16 >> 2;
                var ushrVal = 32 >>> 3;
                var orShort = "kept" || bumpRhs("skipped");
                var andShort = 0 && bumpRhs(99);
                var andFull = "first" && bumpRhs(42);
                heroBadge._x = 125;
                heroBadge._x += 15;
                heroBadge._y = 85;
                heroBadge._alpha = 50;
                heroBadge._rotation = 30;
                trace("bits=" + modVal + "," + bitAnd + "," + bitOr + "," + bitXor + "," + shlVal + "," + shrVal + "," + ushrVal);
                trace("sc=" + orShort + "," + andShort + "," + andFull + ",calls=" + rhsCalls);
                trace("mc=" + heroBadge._x + "," + heroBadge._y + "," + heroBadge._rotation);
                stop();
            "#
            .to_owned(),
        },
    }];

    let opts = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer8Avm1,
        compression: SwfCompression::UncompressedFws,
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    let (swf_bytes, report) = publish_swf_bytes(&proj, &opts).expect("publish AVM1 SWF");
    assert!(report.can_proceed());

    // Structurally independent raw-bytecode verification against official SWF AVM1 spec constants:
    // ActionModulo = 0x3F (NOT 0x53 ActionNewMethod),
    // ActionBitAnd = 0x60, ActionBitOr = 0x61, ActionBitXor = 0x62,
    // ActionBitLShift = 0x63, ActionBitRShift = 0x64, ActionBitURShift = 0x65,
    // ActionPushDuplicate = 0x4C, ActionIf = 0x9D, ActionPop = 0x17.
    let tags = collect_swf_tags(&swf_bytes);
    let do_action = tags
        .iter()
        .find(|(code, _)| *code == 12)
        .expect("DoAction tag (12) present");
    let opcodes: Vec<u8> = collect_avm1_opcodes(&do_action.1)
        .into_iter()
        .map(|(op, _)| op)
        .collect();
    assert!(
        opcodes.contains(&0x3F),
        "DoAction must emit ActionModulo (0x3F)"
    );
    assert!(
        !opcodes.contains(&0x53),
        "DoAction must not emit ActionNewMethod (0x53) for modulo"
    );
    for expected_op in [0x60_u8, 0x61, 0x62, 0x63, 0x64, 0x65, 0x4C, 0x9D, 0x17] {
        assert!(
            opcodes.contains(&expected_op),
            "DoAction missing expected AVM1 spec opcode 0x{expected_op:02X} in {opcodes:02X?}"
        );
    }

    let play = play_swf_bytes(&swf_bytes, 2).expect("play AVM1 SWF");
    assert_eq!(
        play.trace_output,
        vec![
            "bits=2,8,14,6,48,-4,4".to_owned(),
            "sc=kept,0,42,calls=1".to_owned(),
            "mc=140,85,30".to_owned(),
        ]
    );
    let hero = play.frames_executed[0]
        .display_list
        .iter()
        .find(|e| e.name == "heroBadge")
        .expect("heroBadge in display list");
    assert_eq!(hero.x, 140.0);
    assert_eq!(hero.y, 85.0);
    assert!((hero.rotation - 30.0).abs() < 1e-3);

    let reimported = import_swf_bytes(&swf_bytes).expect("reimport AVM1 SWF");
    let root_sym = reimported.symbol(&reimported.root).unwrap();
    let decompiled = &root_sym.timeline.scripts[0].script.source;
    assert!(
        decompiled.contains('%') && decompiled.contains("||") && decompiled.contains("&&"),
        "decompiled AVM1 script should preserve %, ||, &&: {decompiled}"
    );
}

#[test]
fn t241_avm2_raw_bytecode_short_circuit_register_params_method_metrics_and_scenes() {
    let mut proj = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    strip_project_scripts(&mut proj);

    // Reject package/class declarations inside frame scripts during preflight so preflight and emission never disagree.
    proj.symbols[0].timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: "package { public class BadInFrame {} }".to_owned(),
        },
    }];
    let avm2_opts = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer10Avm2,
        compression: SwfCompression::UncompressedFws,
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    let bad_preflight = preflight_swf_publish(&proj, &avm2_opts);
    assert!(
        !bad_preflight.can_proceed(),
        "package/class inside a frame script must be rejected by preflight"
    );
    assert!(
        publish_swf_bytes(&proj, &avm2_opts).is_err(),
        "package/class inside a frame script must fail publish_swf_bytes"
    );

    // Now configure multi-scene AS3 frame scripts, register-based FunctionDecl, short-circuit &&/||,
    // and nested MovieClip property reads/writes.
    proj.symbols[0].timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: r#"
                var sideEffects:int = 0;
                function recordHit(v:int):int {
                    sideEffects = sideEffects + 1;
                    return v;
                }
                function combinePair(leftVal:int, rightVal:int):int {
                    var sum:int = leftVal + rightVal;
                    return sum * 2;
                }
                var a:String = "alpha" || "beta";
                var b:int = 0 && recordHit(77);
                var c:int = 1 && recordHit(19);
                var computed:int = combinePair(c, 6);
                heroBadge.x = 200;
                heroBadge.x += 35;
                heroBadge.y = 140;
                heroBadge.alpha = 0.5;
                heroBadge.rotation = 45;
                trace("s1=" + a + "," + b + "," + c + ",fx=" + sideEffects + ",pair=" + computed);
                trace("hero=" + heroBadge.x + "," + heroBadge.y + "," + heroBadge.alpha + "," + heroBadge.rotation);
                gotoAndStop(1, "Scene 2");
            "#
            .to_owned(),
        },
    }];
    proj.symbols[1].timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: r#"
                trace("s2-entered");
                stop();
            "#
            .to_owned(),
        },
    }];

    let (swf_bytes, report) = publish_swf_bytes(&proj, &avm2_opts).expect("publish AVM2 SWF");
    assert!(report.can_proceed());

    // Structurally independent raw-bytecode inspection of DoABC2 (tag 82):
    let tags = collect_swf_tags(&swf_bytes);
    let (_, do_abc_payload) = tags
        .iter()
        .find(|(code, _)| *code == 82)
        .expect("DoABC2 tag (82) present");
    // Skip flags (4 bytes) + null-terminated ABC name
    let name_end = do_abc_payload[4..]
        .iter()
        .position(|&b| b == 0)
        .expect("ABC name nul")
        + 5;
    let abc = &do_abc_payload[name_end..];
    assert_eq!(&abc[0..4], &[16, 0, 46, 0], "ABC version 46.16");
    let mut pos = 4usize;
    let int_count = read_abc_u30(abc, &mut pos);
    for _ in 1..int_count {
        let _ = read_abc_u30(abc, &mut pos);
    }
    let uint_count = read_abc_u30(abc, &mut pos);
    for _ in 1..uint_count {
        let _ = read_abc_u30(abc, &mut pos);
    }
    let double_count = read_abc_u30(abc, &mut pos);
    if double_count > 1 {
        pos += (double_count as usize - 1) * 8;
    }
    let string_count = read_abc_u30(abc, &mut pos);
    let mut abc_strings = vec![String::new()];
    for _ in 1..string_count {
        let slen = read_abc_u30(abc, &mut pos) as usize;
        abc_strings.push(String::from_utf8_lossy(&abc[pos..pos + slen]).into_owned());
        pos += slen;
    }
    // Verify no __nf_mc_ mangled property names exist in the ABC constant pool
    assert!(
        !abc_strings.iter().any(|s| s.starts_with("__nf_mc_")),
        "ABC string pool must not contain mangled __nf_mc_ names: {abc_strings:?}"
    );
    assert!(abc_strings.iter().any(|s| s == "heroBadge"));
    assert!(abc_strings.iter().any(|s| s == "x"));

    // Advance to MethodBodyInfo table to verify max_stack, local_count, register params, and short-circuit opcodes
    let ns_count = read_abc_u30(abc, &mut pos);
    for _ in 1..ns_count {
        pos += 1;
        let _ = read_abc_u30(abc, &mut pos);
    }
    let ns_set_count = read_abc_u30(abc, &mut pos);
    for _ in 1..ns_set_count {
        let cnt = read_abc_u30(abc, &mut pos);
        for _ in 0..cnt {
            let _ = read_abc_u30(abc, &mut pos);
        }
    }
    let multiname_count = read_abc_u30(abc, &mut pos);
    for _ in 1..multiname_count {
        let kind = abc[pos];
        pos += 1;
        match kind {
            0x07 | 0x0D => {
                let _ = read_abc_u30(abc, &mut pos);
                let _ = read_abc_u30(abc, &mut pos);
            }
            0x0F | 0x10 => {
                let _ = read_abc_u30(abc, &mut pos);
            }
            0x11 | 0x12 => {}
            0x09 | 0x0E => {
                let _ = read_abc_u30(abc, &mut pos);
                let _ = read_abc_u30(abc, &mut pos);
            }
            0x1B | 0x1C => {
                let _ = read_abc_u30(abc, &mut pos);
            }
            _ => panic!("unexpected multiname kind 0x{kind:02X}"),
        }
    }
    let method_count = read_abc_u30(abc, &mut pos);
    let mut method_param_counts = Vec::with_capacity(method_count as usize);
    for _ in 0..method_count {
        let pcount = read_abc_u30(abc, &mut pos);
        let _ret = read_abc_u30(abc, &mut pos);
        for _ in 0..pcount {
            let _ = read_abc_u30(abc, &mut pos);
        }
        let _name = read_abc_u30(abc, &mut pos);
        let flags = abc[pos];
        pos += 1;
        if flags & 0x08 != 0 {
            let opt_cnt = read_abc_u30(abc, &mut pos);
            for _ in 0..opt_cnt {
                let _ = read_abc_u30(abc, &mut pos);
                pos += 1;
            }
        }
        if flags & 0x80 != 0 {
            for _ in 0..pcount {
                let _ = read_abc_u30(abc, &mut pos);
            }
        }
        method_param_counts.push(pcount);
    }
    let metadata_count = read_abc_u30(abc, &mut pos);
    for _ in 0..metadata_count {
        let _ = read_abc_u30(abc, &mut pos);
        let icnt = read_abc_u30(abc, &mut pos);
        for _ in 0..icnt {
            let _ = read_abc_u30(abc, &mut pos);
            let _ = read_abc_u30(abc, &mut pos);
        }
    }
    let class_count = read_abc_u30(abc, &mut pos);
    for _ in 0..class_count {
        let _ = read_abc_u30(abc, &mut pos);
        let _ = read_abc_u30(abc, &mut pos);
        let flags = abc[pos];
        pos += 1;
        if flags & 0x08 != 0 {
            let _ = read_abc_u30(abc, &mut pos);
        }
        let intf_cnt = read_abc_u30(abc, &mut pos);
        for _ in 0..intf_cnt {
            let _ = read_abc_u30(abc, &mut pos);
        }
        let _iinit = read_abc_u30(abc, &mut pos);
        let tcnt = read_abc_u30(abc, &mut pos);
        for _ in 0..tcnt {
            let _ = read_abc_u30(abc, &mut pos);
            let kind = abc[pos];
            pos += 1;
            let _ = read_abc_u30(abc, &mut pos);
            let _ = read_abc_u30(abc, &mut pos);
            if matches!(kind & 0x0f, 0 | 6) {
                let vindex = read_abc_u30(abc, &mut pos);
                if vindex != 0 {
                    pos += 1;
                }
            }
        }
    }
    for _ in 0..class_count {
        let _cinit = read_abc_u30(abc, &mut pos);
        let tcnt = read_abc_u30(abc, &mut pos);
        for _ in 0..tcnt {
            let _ = read_abc_u30(abc, &mut pos);
            let _ = abc[pos];
            pos += 1;
            let _ = read_abc_u30(abc, &mut pos);
            let _ = read_abc_u30(abc, &mut pos);
        }
    }
    let script_count = read_abc_u30(abc, &mut pos);
    for _ in 0..script_count {
        let _init = read_abc_u30(abc, &mut pos);
        let tcnt = read_abc_u30(abc, &mut pos);
        for _ in 0..tcnt {
            let _ = read_abc_u30(abc, &mut pos);
            let _ = abc[pos];
            pos += 1;
            let _ = read_abc_u30(abc, &mut pos);
            let _ = read_abc_u30(abc, &mut pos);
        }
    }
    let body_count = read_abc_u30(abc, &mut pos);
    let mut saw_two_param_fn = false;
    let mut saw_frame_body = false;
    for _ in 0..body_count {
        let method_idx = read_abc_u30(abc, &mut pos) as usize;
        let max_stack = read_abc_u30(abc, &mut pos);
        let local_count = read_abc_u30(abc, &mut pos);
        let _init_scope = read_abc_u30(abc, &mut pos);
        let _max_scope = read_abc_u30(abc, &mut pos);
        let code_len = read_abc_u30(abc, &mut pos) as usize;
        let code = &abc[pos..pos + code_len];
        pos += code_len;
        let exc_cnt = read_abc_u30(abc, &mut pos);
        assert_eq!(exc_cnt, 0);
        let trait_cnt = read_abc_u30(abc, &mut pos);
        assert_eq!(trait_cnt, 0);

        assert!(
            (1..16).contains(&max_stack),
            "MethodBodyInfo max_stack must be computed accurately instead of hardcoded 16, got {max_stack}"
        );
        if method_param_counts[method_idx] == 2 && code_len > 10 {
            // combinePair(leftVal, rightVal): must read local registers 1 and 2 (0xD1, 0xD2)
            saw_two_param_fn = true;
            assert_eq!(
                local_count, 4,
                "2-param function with 1 local var must declare local_count == 4 (this + 2 param registers + sum), got {local_count}"
            );
            assert!(
                code.contains(&0xD1) && code.contains(&0xD2),
                "2-param function must read parameters from local registers 1 and 2 (getlocal_1 0xD1, getlocal_2 0xD2), got {code:02X?}"
            );
        }
        if code.contains(&0x2A) && code.contains(&0x29) {
            saw_frame_body = true;
            // Short-circuit && and || use dup (0x2A) + iffalse/iftrue (0x12/0x11) + pop (0x29) without convert_b (0x76)
            assert!(
                !code.contains(&0x76),
                "short-circuit && and || must not emit convert_b (0x76)"
            );
            assert!(
                code.contains(&0x66) && code.contains(&0x61),
                "frame script must use getproperty (0x66) and setproperty (0x61) on MovieClip receiver"
            );
        }
    }
    assert!(saw_two_param_fn, "expected combinePair(a, b) method body");
    assert!(saw_frame_body, "expected Scene 1 frame 0 method body");

    let play = play_swf_bytes(&swf_bytes, 4).expect("play multi-scene AVM2 SWF");
    assert_eq!(
        play.trace_output,
        vec![
            "s1=alpha,0,19,fx=1,pair=50".to_owned(),
            "hero=235,140,0.5,45".to_owned(),
            "s2-entered".to_owned(),
        ]
    );

    // Reimport and verify both Scene 1 and Scene 2 retain their frame scripts
    let reimported = import_swf_bytes(&swf_bytes).expect("reimport multi-scene AVM2 SWF");
    assert_eq!(reimported.scenes.len(), 2);
    let scene1_sym = reimported.symbol(&reimported.scenes[0]).unwrap();
    let scene2_sym = reimported.symbol(&reimported.scenes[1]).unwrap();
    assert!(
        scene1_sym
            .timeline
            .scripts
            .iter()
            .any(|fs| fs.script.source.contains("combinePair")),
        "Scene 1 frame script must be restored on import, got {:?}",
        scene1_sym.timeline.scripts
    );
    assert!(
        scene2_sym
            .timeline
            .scripts
            .iter()
            .any(|fs| fs.script.source.contains("s2-entered")),
        "Scene 2 frame script must be restored on import, got {:?}",
        scene2_sym.timeline.scripts
    );
}

#[test]
fn t242_fla_xfl_no_double_wrap_folder_layer_frame_scripts_and_sources_round_trip() {
    // 1. Pre-wrapped on(...) / onClipEvent(...) (including leading whitespace and // or /* */ comments)
    //    plus timeline.scripts when layers[0] is LayerRole::Folder
    let mut as2_proj = build_rich_authoring_project(ScriptLanguage::ActionScript2);
    // Distinct symbol instances must remain reachable on case-insensitive XFL filesystems.
    let button = as2_proj.symbol_mut("sym_btn").unwrap();
    button.folder = "UI/Icons".into();
    button.name = "badgeclip".into();
    let root_id = as2_proj.root.clone();
    {
        let root_sym = as2_proj.symbol_mut(&root_id).unwrap();
        // Prepend a Folder layer at index 0 so layers[0] is LayerRole::Folder
        root_sym.timeline.layers.insert(
            0,
            Layer {
                id: "folder_top".to_owned(),
                name: "TopFolder".to_owned(),
                visible: true,
                locked: false,
                keyframes: Vec::new(),
                properties: LayerProperties {
                    role: neoflash_core::LayerRole::Folder,
                    ..LayerProperties::default()
                },
            },
        );
        root_sym.timeline.layers[1].properties.parent = Some("folder_top".to_owned());

        // Give the button instance and MovieClip instance pre-wrapped handlers with leading comments
        let elements = &mut root_sym.timeline.layers[1].keyframes[0].elements;
        elements[0].scripts = vec![ObjectScript {
            event: ObjectEvent::EnterFrame,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "// leading line comment\nonClipEvent (enterFrame) {\n  this._x += 1;\n}"
                    .to_owned(),
            },
        }];
        elements[1].scripts = vec![ObjectScript {
            event: ObjectEvent::Click,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "/* block comment */ on (press) {\n  gotoAndStop(3);\n}".to_owned(),
            },
        }];
    }

    for profile in [
        FlaTargetProfile::AnimateCC,
        FlaTargetProfile::FlashCS6,
        FlaTargetProfile::LegacyFlashCS4,
        FlaTargetProfile::LegacyFlash8,
    ] {
        let preflight = preflight_fla_export(&as2_proj, profile);
        assert!(preflight.can_export());
        if profile.is_legacy_binary() {
            assert!(
                preflight.items.iter().any(|i| {
                    i.code == "legacy_fla_external_source_approximated"
                        && i.disposition == FlaFeatureDisposition::Approximated
                }),
                "binary FLA preflight must report Approximated for project.sources on {:?}",
                profile
            );
        }

        let (bytes, report) =
            export_fla_bytes_with_profile(&as2_proj, profile, &FlaExportOptions::default())
                .expect("export AS2 FLA");
        assert!(report.can_export());

        let reimported = import_fla_bytes(&bytes).expect("reimport AS2 FLA");
        let root_re = reimported.symbol(&reimported.root).unwrap();
        // Frame script on Scene 1 must be preserved even though layers[0] is a Folder!
        assert!(
            root_re
                .timeline
                .scripts
                .iter()
                .any(|fs| fs.script.source.contains("frame1-ready")),
            "frame script must survive when layers[0] is Folder in {:?}, got {:?}",
            profile,
            root_re.timeline.scripts
        );
        // Pre-wrapped on(...) / onClipEvent(...) must NOT be double-wrapped
        let all_obj_scripts: Vec<&str> = root_re
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
            .flat_map(|e| &e.scripts)
            .map(|os| os.script.source.as_str())
            .collect();
        assert!(
            all_obj_scripts
                .iter()
                .any(|s| s.contains("onClipEvent (enterFrame)")),
            "onClipEvent handler must survive in {:?}: {:?}",
            profile,
            all_obj_scripts
        );
        assert!(
            all_obj_scripts.iter().any(|s| s.contains("on (press)")),
            "on(press) handler must survive in {:?}: {:?}",
            profile,
            all_obj_scripts
        );
        for src in &all_obj_scripts {
            assert!(
                !src.contains("on (release) {\n/*")
                    && !src.contains("on (release) {\n//")
                    && !src.contains("onClipEvent (enterFrame) {\n//")
                    && !src.contains("onClipEvent (load) {\n/*"),
                "object script must never be double-wrapped in {:?}: {src}",
                profile
            );
        }
        // Bundled project.sources must round-trip
        assert_eq!(
            reimported.sources.len(),
            1,
            "project.sources must round-trip in {:?}",
            profile
        );
        assert_eq!(reimported.sources[0].path, "scripts/MainHelper.as");
        assert!(reimported.sources[0].source.contains("helperReady"));
    }

    // 2. AS3 document_class + project.sources round-trip across UncompressedXfl, AnimateCC, and LegacyFlashCS4
    let mut as3_proj = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    as3_proj.document_class = Some("com.example.AppMain".to_owned());
    as3_proj.sources = vec![SourceUnit {
        id: "src_main".to_owned(),
        path: "com/example/AppMain.as".to_owned(),
        language: ScriptLanguage::ActionScript3,
        source: "package com.example {\n  import flash.display.MovieClip;\n  public class AppMain extends MovieClip {}\n}\n".to_owned(),
    }];

    let xfl_dir = std::env::temp_dir().join(format!("neoflash-t242-xfl-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&xfl_dir);
    export_fla_with_profile(
        &as3_proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .expect("export UncompressedXfl");
    let dom_xml = std::fs::read_to_string(xfl_dir.join("DOMDocument.xml")).unwrap();
    assert!(
        dom_xml.contains("documentClass=\"com.example.AppMain\""),
        "DOMDocument.xml must include documentClass attribute: {dom_xml}"
    );
    assert!(xfl_dir.join("com/example/AppMain.as").is_file());
    let reimported_xfl = neoflash_import::import_project(&xfl_dir).expect("reimport XFL");
    assert_eq!(
        reimported_xfl.document_class.as_deref(),
        Some("com.example.AppMain")
    );
    assert_eq!(reimported_xfl.sources.len(), 1);
    assert_eq!(reimported_xfl.sources[0].path, "com/example/AppMain.as");
    let _ = std::fs::remove_dir_all(&xfl_dir);

    for profile in [
        FlaTargetProfile::AnimateCC,
        FlaTargetProfile::LegacyFlashCS4,
    ] {
        let (bytes, _) =
            export_fla_bytes_with_profile(&as3_proj, profile, &FlaExportOptions::default())
                .expect("export AS3 FLA");
        let reimported = import_fla_bytes(&bytes).expect("reimport AS3 FLA");
        assert_eq!(
            reimported.document_class.as_deref(),
            Some("com.example.AppMain"),
            "document_class must round-trip in {:?}",
            profile
        );
        assert_eq!(
            reimported.sources.len(),
            1,
            "sources must round-trip in {:?}",
            profile
        );
        assert_eq!(reimported.sources[0].path, "com/example/AppMain.as");
        assert!(
            reimported.sources[0]
                .source
                .contains("public class AppMain")
        );
    }
}

#[test]
fn t293_as2_swf_matrix_masks_sounds_buttons_gradients_includes_and_fail_closed() {
    let mut proj = build_rich_authoring_project(ScriptLanguage::ActionScript2);
    strip_project_scripts(&mut proj);
    proj.scenes = vec![proj.root.clone()];
    proj.symbols
        .retain(|s| s.id == proj.root || s.id == "sym_badge" || s.id == "sym_btn");

    // Add an `.as` ResourceUnit plus two distinct AVM1 SourceUnits using `#include`.
    let inc_res = ResourceUnit::from_bytes(
        "res_inc_as2",
        "scripts/inc_as2.as",
        "text/plain",
        b"var incBonus = 7;\n",
    )
    .expect("inc as2 resource");
    proj.resources.push(inc_res);
    proj.sources = vec![
        SourceUnit {
            id: "src_init_1".to_owned(),
            path: "scripts/init_one.as".to_owned(),
            language: ScriptLanguage::ActionScript2,
            source: "#include \"inc_as2.as\"\nvar initOne = incBonus + 1;\n".to_owned(),
        },
        SourceUnit {
            id: "src_init_2".to_owned(),
            path: "scripts/init_two.as".to_owned(),
            language: ScriptLanguage::ActionScript2,
            source: "var initTwo = 9;\n".to_owned(),
        },
    ];

    let root_id = proj.root.clone();
    {
        let root_sym = proj.symbol_mut(&root_id).expect("root");
        root_sym.timeline.frame_count = 4;

        // Layer 0 (bottom): masked layer referencing Mask layer above it (Layer 1).
        let masked_layer = Layer {
            id: "layer_masked".to_owned(),
            name: "MaskedLayer".to_owned(),
            visible: true,
            locked: false,
            properties: LayerProperties {
                mask: Some("layer_mask".to_owned()),
                end_frame: Some(3),
                ..LayerProperties::default()
            },
            keyframes: vec![Keyframe {
                frame: 0,
                elements: vec![Element {
                    id: "masked_grad".to_owned(),
                    kind: ElementKind::PaintedPath {
                        commands: vec![
                            PathCommand::MoveTo { x: 0.0, y: 0.0 },
                            PathCommand::LineTo { x: 80.0, y: 0.0 },
                            PathCommand::LineTo { x: 80.0, y: 80.0 },
                            PathCommand::LineTo { x: 0.0, y: 80.0 },
                            PathCommand::Close,
                        ],
                        fill_rule: FillRule::NonZero,
                        fill: [200, 50, 50, 255],
                        stroke: [0, 0, 0, 0],
                        fill_gradient: Some(GradientPaint {
                            kind: GradientKind::Linear,
                            matrix: [0.05, 0.0, 0.0, 0.05, 0.0, 0.0],
                            stops: vec![
                                GradientStop {
                                    ratio: 0,
                                    color: [255, 0, 0, 255],
                                },
                                GradientStop {
                                    ratio: 255,
                                    color: [0, 0, 255, 255],
                                },
                            ],
                            focal_point_ratio: 0.0,
                            spread: GradientSpread::Reflect,
                            linear_rgb: true,
                        }),
                        stroke_gradient: None,
                        stroke_width: 0.0,
                    },
                    ..Element::default()
                }],
                sound: Some(FrameSound {
                    resource: "res_snd_1".to_owned(),
                    sync: SoundSync::Start,
                    loops: 2,
                    loop_forever: false,
                    effect: SoundEffect::Custom,
                    envelope: Some(vec![[0.0, 1.0, 0.25], [1.0, 0.5, 1.0]]),
                    in_point: Some(0.0005),
                    out_point: Some(0.0012),
                }),
                ..Keyframe::default()
            }],
        };

        // Layer 1 (above masked_layer): Mask layer with single vector rect.
        let mask_layer = Layer {
            id: "layer_mask".to_owned(),
            name: "MaskLayer".to_owned(),
            visible: true,
            locked: false,
            properties: LayerProperties {
                role: LayerRole::Mask,
                end_frame: Some(3),
                ..LayerProperties::default()
            },
            keyframes: vec![Keyframe {
                frame: 0,
                elements: vec![Element {
                    id: "mask_rect".to_owned(),
                    kind: ElementKind::Rectangle {
                        width: 50.0,
                        height: 50.0,
                        fill: [0, 0, 0, 255],
                        stroke: [0, 0, 0, 0],
                        stroke_width: 0.0,
                    },
                    ..Element::default()
                }],
                ..Keyframe::default()
            }],
        };

        // Layer 2: Two instances of the SAME Button symbol with DIFFERENT per-instance scripts!
        let btn_layer = Layer {
            id: "layer_buttons".to_owned(),
            name: "Buttons".to_owned(),
            visible: true,
            locked: false,
            properties: LayerProperties::default(),
            keyframes: vec![Keyframe {
                frame: 0,
                elements: vec![
                    Element {
                        id: "btn_inst_a".to_owned(),
                        name: "btnA".to_owned(),
                        transform: Transform {
                            x: 10.0,
                            y: 10.0,
                            ..Transform::default()
                        },
                        kind: ElementKind::Instance {
                            symbol_id: "sym_btn".to_owned(),
                            playback: InstancePlayback::Independent,
                        },
                        scripts: vec![ObjectScript {
                            event: ObjectEvent::Click,
                            script: Script {
                                language: ScriptLanguage::ActionScript2,
                                source: "on (release) { trace('btnA'); }".to_owned(),
                            },
                        }],
                        ..Element::default()
                    },
                    Element {
                        id: "btn_inst_b".to_owned(),
                        name: "btnB".to_owned(),
                        transform: Transform {
                            x: 120.0,
                            y: 10.0,
                            ..Transform::default()
                        },
                        kind: ElementKind::Instance {
                            symbol_id: "sym_btn".to_owned(),
                            playback: InstancePlayback::Independent,
                        },
                        scripts: vec![ObjectScript {
                            event: ObjectEvent::Click,
                            script: Script {
                                language: ScriptLanguage::ActionScript2,
                                source: "on (rollOver) { trace('btnB'); }".to_owned(),
                            },
                        }],
                        ..Element::default()
                    },
                ],
                ..Keyframe::default()
            }],
        };

        root_sym.timeline.layers = vec![masked_layer, mask_layer, btn_layer];
        root_sym.timeline.scripts = vec![FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source:
                    "#include \"scripts/inc_as2.as\"\ntrace(\"as2-matrix=\" + incBonus);\nstop();"
                        .to_owned(),
            },
        }];
    }

    let avm1_opts = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer8Avm1,
        compression: SwfCompression::UncompressedFws,
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    let preflight = preflight_swf_publish(&proj, &avm1_opts);
    assert!(
        preflight.can_proceed(),
        "AVM1 matrix preflight blocked: {:?}",
        preflight.blocking_items()
    );
    let (swf_bytes, report) =
        publish_swf_bytes(&proj, &avm1_opts).expect("publish AVM1 matrix SWF");
    assert!(
        report.can_proceed(),
        "unexpected blocking items: {:?}",
        report.items
    );

    let tags = collect_swf_tags(&swf_bytes);
    let define_button2_count = tags.iter().filter(|(code, _)| *code == 34).count();
    assert_eq!(
        define_button2_count, 2,
        "two Button instances with distinct scripts must emit two distinct DefineButton2 tags"
    );
    let do_init_count = tags.iter().filter(|(code, _)| *code == 59).count();
    assert_eq!(
        do_init_count, 2,
        "two AVM1 SourceUnits must emit two distinct DoInitAction tags"
    );
    let do_init_sprite_ids: std::collections::BTreeSet<u16> = tags
        .iter()
        .filter(|(code, _)| *code == 59)
        .map(|(_, payload)| u16::from_le_bytes([payload[0], payload[1]]))
        .collect();
    assert_eq!(
        do_init_sprite_ids.len(),
        2,
        "each AVM1 SourceUnit DoInitAction must target a unique DefineSprite ID"
    );
    // Verify PlaceObject2 precedes StartSound and DoAction before the first ShowFrame.
    let first_show = tags
        .iter()
        .position(|(code, _)| *code == 1)
        .expect("ShowFrame");
    let frame0 = &tags[..first_show];
    let last_place = frame0
        .iter()
        .rposition(|(code, _)| *code == 26 || *code == 70)
        .expect("PlaceObject2/3 in frame 0");
    let start_sound_pos = frame0
        .iter()
        .position(|(code, _)| *code == 15)
        .expect("StartSound in frame 0");
    let do_action_pos = frame0
        .iter()
        .position(|(code, _)| *code == 12)
        .expect("DoAction in frame 0");
    assert!(
        start_sound_pos > last_place && do_action_pos > last_place,
        "StartSound and DoAction must appear after PlaceObject2/3 before ShowFrame"
    );

    let play = play_swf_bytes(&swf_bytes, 4).expect("play AVM1 matrix SWF");
    assert_eq!(play.vm_kind, SwfVmKind::Avm1);
    assert!(play.trace_output.iter().any(|t| t == "as2-matrix=7"));
    let reimported = import_swf_bytes(&swf_bytes).expect("reimport AVM1 matrix SWF");
    let re_root = reimported
        .symbol(&reimported.root)
        .expect("reimported root");
    let has_trimmed_sound = re_root.timeline.layers.iter().any(|l| {
        l.keyframes.iter().any(|k| {
            k.sound.as_ref().is_some_and(|s| {
                s.in_point.is_some() && s.out_point.is_some() && s.envelope.is_some()
            })
        })
    });
    assert!(
        has_trimmed_sound,
        "StartSound trims and custom stereo envelope must round-trip"
    );
    assert!(
        re_root
            .timeline
            .layers
            .iter()
            .any(|l| l.properties.role == LayerRole::Mask),
        "Mask above masked layer must round-trip cleanly"
    );

    // Fail-closed negative checks for AVM1 SWF:
    // Legacy containers supply Load as the default even for complete on(...)
    // handlers. Their explicit release action must compile identically to Click.
    let mut bad_btn_event = proj.clone();
    bad_btn_event.symbol_mut(&root_id).unwrap().timeline.layers[2].keyframes[0].elements[0]
        .scripts[0]
        .event = ObjectEvent::Load;
    assert_eq!(
        publish_swf_bytes(&bad_btn_event, &avm1_opts).unwrap().0,
        publish_swf_bytes(&proj, &avm1_opts).unwrap().0,
    );
    // 1. An actual, unwrapped Load action on a Button must still block.
    bad_btn_event.symbol_mut(&root_id).unwrap().timeline.layers[2].keyframes[0].elements[0]
        .scripts[0]
        .script
        .source = "trace('bad');".into();
    assert!(!preflight_swf_publish(&bad_btn_event, &avm1_opts).can_proceed());
    assert!(publish_swf_bytes(&bad_btn_event, &avm1_opts).is_err());

    // 2. `onClipEvent(load)` on Button instance must block.
    let mut bad_btn_clip = proj.clone();
    bad_btn_clip.symbol_mut(&root_id).unwrap().timeline.layers[2].keyframes[0].elements[0]
        .scripts[0]
        .script
        .source = "onClipEvent (load) { trace('bad'); }".to_owned();
    assert!(!preflight_swf_publish(&bad_btn_clip, &avm1_opts).can_proceed());
    assert!(publish_swf_bytes(&bad_btn_clip, &avm1_opts).is_err());

    // 3. Object script attached directly to a Shape must block.
    let mut bad_shape_script = proj.clone();
    bad_shape_script
        .symbol_mut(&root_id)
        .unwrap()
        .timeline
        .layers[1]
        .keyframes[0]
        .elements[0]
        .scripts
        .push(ObjectScript {
            event: ObjectEvent::Click,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "stop();".to_owned(),
            },
        });
    assert!(!preflight_swf_publish(&bad_shape_script, &avm1_opts).can_proceed());
    assert!(publish_swf_bytes(&bad_shape_script, &avm1_opts).is_err());

    // 4. Inverted mask, alpha mask mode, and non-contiguous mask must block.
    let mut bad_inv_mask = proj.clone();
    bad_inv_mask.symbol_mut(&root_id).unwrap().timeline.layers[1]
        .properties
        .mask_invert = true;
    assert!(!preflight_swf_publish(&bad_inv_mask, &avm1_opts).can_proceed());

    let mut bad_alpha_mask = proj.clone();
    bad_alpha_mask.symbol_mut(&root_id).unwrap().timeline.layers[1]
        .properties
        .mask_mode = MaskMode::Alpha;
    assert!(!preflight_swf_publish(&bad_alpha_mask, &avm1_opts).can_proceed());

    let mut bad_non_contig = proj.clone();
    let root_layers = &mut bad_non_contig.symbol_mut(&root_id).unwrap().timeline.layers;
    root_layers.swap(1, 2); // Puts layer_buttons between layer_masked (0) and layer_mask (2)!
    assert!(!preflight_swf_publish(&bad_non_contig, &avm1_opts).can_proceed());

    // 5. Missing `#include` must block.
    let mut bad_include = proj.clone();
    bad_include.symbol_mut(&root_id).unwrap().timeline.scripts[0]
        .script
        .source = "#include \"scripts/does_not_exist.as\"\n".to_owned();
    assert!(!preflight_swf_publish(&bad_include, &avm1_opts).can_proceed());
    assert!(publish_swf_bytes(&bad_include, &avm1_opts).is_err());

    // 6. Unsupported audio codec (audio/ogg) must block.
    let mut bad_audio = proj.clone();
    bad_audio.resources.retain(|r| r.id != "res_snd_1");
    bad_audio.resources.push(
        ResourceUnit::from_bytes("res_snd_1", "bad.ogg", "audio/ogg", b"OggS\x00\x02")
            .expect("ogg res"),
    );
    assert!(!preflight_swf_publish(&bad_audio, &avm1_opts).can_proceed());
    assert!(publish_swf_bytes(&bad_audio, &avm1_opts).is_err());

    // 7. Mixed AS2 + AS3 VMs without scriptless_mode must block.
    let mut mixed_vm = proj.clone();
    mixed_vm.sources.push(SourceUnit {
        id: "src_as3".to_owned(),
        path: "app/Other.as".to_owned(),
        language: ScriptLanguage::ActionScript3,
        source: "package app { import flash.display.MovieClip; public class Other extends MovieClip {} }"
            .to_owned(),
    });
    assert!(!preflight_swf_publish(&mixed_vm, &avm1_opts).can_proceed());
    assert!(publish_swf_bytes(&mixed_vm, &avm1_opts).is_err());
}

#[test]
fn t293_as3_swf_matrix_document_class_symbols_includes_and_fail_closed() {
    let mut proj = build_rich_authoring_project(ScriptLanguage::ActionScript3);
    strip_project_scripts(&mut proj);
    proj.scenes = vec![proj.root.clone()];
    proj.symbols
        .retain(|s| s.id == proj.root || s.id == "sym_badge" || s.id == "sym_btn");

    // External `#include` / `include` resource for AS3
    let inc_res = ResourceUnit::from_bytes(
        "res_inc_as3",
        "scripts/as3_inc.as",
        "text/plain",
        b"var incVal:int = 41;\n",
    )
    .expect("as3 include resource");
    proj.resources.push(inc_res);

    // Custom document_class extending MovieClip + external symbol class + Button SimpleButton stub + linkage-only MC.
    proj.document_class = Some("app.AppRoot".to_owned());
    proj.sources = vec![
        SourceUnit {
            id: "src_root".to_owned(),
            path: "app/AppRoot.as".to_owned(),
            language: ScriptLanguage::ActionScript3,
            source: "package app {\nimport flash.display.MovieClip;\npublic class AppRoot extends MovieClip {\ntrace(\"root-ctor\");\n}\n}\n".to_owned(),
        },
        SourceUnit {
            id: "src_badge".to_owned(),
            path: "ui/BadgeClip.as".to_owned(),
            language: ScriptLanguage::ActionScript3,
            source: "package ui {\nimport flash.display.MovieClip;\npublic class BadgeClip extends MovieClip {\n}\n}\n".to_owned(),
        },
        SourceUnit {
            id: "src_btn".to_owned(),
            path: "ui/NavBtn.as".to_owned(),
            language: ScriptLanguage::ActionScript3,
            source: "package ui {\nimport flash.display.SimpleButton;\npublic class NavBtn extends SimpleButton {\n}\n}\n".to_owned(),
        },
    ];
    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id).unwrap().timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source:
                "include \"scripts/as3_inc.as\";\ntrace(\"as3-root=\" + (incVal + 1));\nstop();"
                    .to_owned(),
        },
    }];
    // Symbol with class_name + frame script + another symbol with only linkage_id (valid QName)
    proj.symbol_mut("sym_badge").unwrap().timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: "trace(\"badge-frame0\");".to_owned(),
        },
    }];
    proj.symbol_mut("sym_btn").unwrap().class_name = Some("ui.NavBtn".to_owned());
    let mut link_sym = proj.symbol("sym_badge").unwrap().clone();
    link_sym.id = "sym_linked_only".to_owned();
    link_sym.name = "LinkedClip".to_owned();
    link_sym.class_name = None;
    link_sym.linkage_id = Some("LinkedExport".to_owned());
    link_sym.timeline.scripts.clear();
    proj.symbols.push(link_sym);

    for profile in [
        SwfPublishProfile::FlashPlayer9Avm2,
        SwfPublishProfile::FlashPlayer10Avm2,
    ] {
        let opts = SwfPublishOptions {
            profile,
            compression: SwfCompression::UncompressedFws,
            outline_text: true,
            ..SwfPublishOptions::default()
        };
        let preflight = preflight_swf_publish(&proj, &opts);
        assert!(
            preflight.can_proceed(),
            "AS3 matrix {:?} preflight blocked: {:?}",
            profile,
            preflight.blocking_items()
        );
        let (swf_bytes, report) = publish_swf_bytes(&proj, &opts).expect("publish AS3 matrix SWF");
        assert!(report.can_proceed(), "report: {:?}", report.items);
        assert!(
            report
                .items
                .iter()
                .any(|i| i.code == "swf_avm2_linkage_to_symbol_class"
                    && i.disposition == neoflash_export::FlaCompatibilityStatus::Converted)
        );
        let play = play_swf_bytes(&swf_bytes, 3).expect("play AS3 matrix SWF");
        assert_eq!(play.vm_kind, SwfVmKind::Avm2);
        assert!(
            play.trace_output.iter().any(|t| t == "as3-root=42"),
            "root frame script attached onto AppRoot must run: {:?}",
            play.trace_output
        );
        let reimported = import_swf_bytes(&swf_bytes).expect("reimport AS3 matrix SWF");
        assert_eq!(reimported.document_class.as_deref(), Some("app.AppRoot"));
        assert!(
            !reimported
                .sources
                .iter()
                .any(|s| s.path.ends_with("MainTimeline.as")),
            "document_class must bind frame scripts directly without creating orphan MainTimeline"
        );
        assert!(
            reimported
                .symbols
                .iter()
                .any(|s| s.class_name.as_deref() == Some("LinkedExport")),
            "linkage_id-only MovieClip must bind via SymbolClass as LinkedExport"
        );
    }

    // Verify generated Button stub without external `.as` gets SimpleButton superclass in SymbolClass/DoABC2!
    let mut stub_btn_proj = proj.clone();
    stub_btn_proj.sources.retain(|s| s.id != "src_btn");
    stub_btn_proj.symbol_mut("sym_btn").unwrap().class_name = Some("ui.StubBtn".to_owned());
    let avm2_opts = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer10Avm2,
        compression: SwfCompression::UncompressedFws,
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    let (stub_bytes, _) = publish_swf_bytes(&stub_btn_proj, &avm2_opts).expect("stub btn SWF");
    let stub_re = import_swf_bytes(&stub_bytes).expect("reimport stub btn SWF");
    let stub_src = stub_re
        .sources
        .iter()
        .find(|s| s.path.contains("StubBtn"))
        .expect("decompiled StubBtn.as");
    assert!(
        stub_src.source.contains("SimpleButton"),
        "generated Button class stub must extend SimpleButton: {}",
        stub_src.source
    );

    // Fail-closed negative AS3 SWF checks:
    // 1. Sprite document_class when root has frame scripts -> blocked.
    let mut sprite_doc = proj.clone();
    sprite_doc.sources[0].source =
        "package app {\nimport flash.display.Sprite;\npublic class AppRoot extends Sprite {}\n}\n"
            .to_owned();
    assert!(!preflight_swf_publish(&sprite_doc, &avm2_opts).can_proceed());

    // 2. Duplicate class definition in project.sources -> blocked.
    let mut dup_cls = proj.clone();
    let dup_src = dup_cls.sources[1].clone();
    dup_cls.sources.push(SourceUnit {
        id: "src_badge_dup".to_owned(),
        ..dup_src
    });
    assert!(!preflight_swf_publish(&dup_cls, &avm2_opts).can_proceed());
    assert!(publish_swf_bytes(&dup_cls, &avm2_opts).is_err());

    // 3. Button class extending MovieClip -> blocked.
    let mut bad_btn_super = proj.clone();
    bad_btn_super.sources[2].source =
        "package ui {\nimport flash.display.MovieClip;\npublic class NavBtn extends MovieClip {}\n}\n"
            .to_owned();
    assert!(!preflight_swf_publish(&bad_btn_super, &avm2_opts).can_proceed());

    // 4. Invalid QName document_class -> blocked.
    let mut bad_qname = proj.clone();
    bad_qname.document_class = Some("bad class!".to_owned());
    assert!(!preflight_swf_publish(&bad_qname, &avm2_opts).can_proceed());

    // 5. Unsupported AS3 syntax (`with`) -> blocked.
    let mut bad_syntax = proj.clone();
    bad_syntax.symbol_mut(&root_id).unwrap().timeline.scripts[0]
        .script
        .source = "with (stage) { trace(1); }".to_owned();
    assert!(!preflight_swf_publish(&bad_syntax, &avm2_opts).can_proceed());
    assert!(publish_swf_bytes(&bad_syntax, &avm2_opts).is_err());
}

#[test]
fn t293_fla_xfl_matrix_all_profiles_features_and_fail_closed() {
    for profile in FlaTargetProfile::ALL {
        let lang = if profile.supports_as3() {
            ScriptLanguage::ActionScript3
        } else {
            ScriptLanguage::ActionScript2
        };
        let mut proj = build_rich_authoring_project(lang);
        // Add `.as` ResourceUnit alongside SourceUnit, custom envelope + trims, Reflect gradient + linearRGB,
        // CubicBezier custom ease, and Bounce approximation.
        proj.resources.push(
            ResourceUnit::from_bytes(
                "res_ext_as",
                "scripts/shared_inc.as",
                "text/plain",
                b"// shared external include\nvar extReady = 1;\n",
            )
            .expect("ext .as resource"),
        );
        let root_id = proj.root.clone();
        {
            let root = proj.symbol_mut(&root_id).unwrap();
            root.timeline.layers[0].keyframes[0].tween = Some(Easing::CubicBezier {
                x1: 0.25,
                y1: 0.1,
                x2: 0.25,
                y2: 1.0,
            });
            root.timeline.layers[0].keyframes[0].sound = Some(FrameSound {
                resource: "res_snd_1".to_owned(),
                sync: SoundSync::Event,
                loops: 2,
                loop_forever: false,
                effect: SoundEffect::Custom,
                envelope: Some(vec![[0.0, 1.0, 0.2], [1.0, 0.0, 1.0]]),
                in_point: Some(0.0005),
                out_point: Some(0.0012),
            });
        }
        let report = preflight_fla_export(&proj, profile);
        assert!(
            report.can_export(),
            "Profile {:?} should succeed: {:?}",
            profile,
            report.blocking_items()
        );
        let temp_dir = std::env::temp_dir().join(format!(
            "neoflash-t293-fla-{:?}-{}",
            profile,
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&temp_dir);
        if matches!(profile, FlaTargetProfile::UncompressedXfl) {
            export_fla_with_profile(&proj, profile, &FlaExportOptions::default(), &temp_dir)
                .expect("export uncompressed XFL");
            let re = neoflash_import::import_project(&temp_dir).expect("reimport XFL");
            assert!(
                re.sources.iter().any(|s| s.path == "scripts/shared_inc.as")
                    || re
                        .resources
                        .iter()
                        .any(|r| r.path == "scripts/shared_inc.as"),
                "shared_inc.as must round-trip in {:?}: sources={:?}, resources={:?}",
                profile,
                re.sources.iter().map(|s| &s.path).collect::<Vec<_>>(),
                re.resources.iter().map(|r| &r.path).collect::<Vec<_>>()
            );
            let _ = std::fs::remove_dir_all(&temp_dir);
        } else {
            let (bytes, _) =
                export_fla_bytes_with_profile(&proj, profile, &FlaExportOptions::default())
                    .expect("export FLA bytes");
            let re = import_fla_bytes(&bytes).expect("reimport FLA bytes");
            assert!(
                re.sources.iter().any(|s| s.path == "scripts/MainHelper.as"),
                "MainHelper.as must round-trip in {:?}",
                profile
            );
            assert!(
                re.sources.iter().any(|s| s.path == "scripts/shared_inc.as")
                    || re
                        .resources
                        .iter()
                        .any(|r| r.path == "scripts/shared_inc.as"),
                "shared_inc.as must round-trip in {:?}: sources={:?}, resources={:?}",
                profile,
                re.sources.iter().map(|s| &s.path).collect::<Vec<_>>(),
                re.resources.iter().map(|r| &r.path).collect::<Vec<_>>()
            );
        }
    }

    // Fail-closed negative FLA/XFL matrix checks:
    let base = build_rich_authoring_project(ScriptLanguage::ActionScript3);

    // 1. Unsupported audio codec (audio/ogg) must block & fail export.
    let mut bad_audio = base.clone();
    bad_audio.resources.retain(|r| r.id != "res_snd_1");
    bad_audio.resources.push(
        ResourceUnit::from_bytes("res_snd_1", "bad.ogg", "audio/ogg", b"OggS\x00\x02").unwrap(),
    );
    for profile in [
        FlaTargetProfile::AnimateCC,
        FlaTargetProfile::FlashCS6,
        FlaTargetProfile::LegacyFlashCS4,
        FlaTargetProfile::LegacyFlash8,
    ] {
        assert!(!preflight_fla_export(&bad_audio, profile).can_export());
        assert!(
            export_fla_bytes_with_profile(&bad_audio, profile, &FlaExportOptions::default())
                .is_err()
        );
    }

    // 2. Gradient with 16 stops (>15 Flash limit) must block.
    let mut bad_grad = base.clone();
    let stops16: Vec<GradientStop> = (0..16)
        .map(|i| GradientStop {
            ratio: (i * 16) as u8,
            color: [i as u8 * 10, 0, 255, 255],
        })
        .collect();
    if let ElementKind::PaintedPath {
        fill_gradient: Some(ref mut g),
        ..
    } = bad_grad.symbols[0].timeline.layers[0].keyframes[0].elements[2].kind
    {
        g.stops = stops16;
    }
    assert!(!preflight_fla_export(&bad_grad, FlaTargetProfile::AnimateCC).can_export());
    assert!(!preflight_fla_export(&bad_grad, FlaTargetProfile::LegacyFlash8).can_export());
    assert!(
        export_fla_bytes_with_profile(
            &bad_grad,
            FlaTargetProfile::LegacyFlash8,
            &FlaExportOptions::default()
        )
        .is_err()
    );

    // 3. `.as` ResourceUnit colliding with SourceUnit path must block.
    let mut bad_dup_as = base.clone();
    bad_dup_as.resources.push(
        ResourceUnit::from_bytes(
            "res_dup_as",
            "scripts/MainHelper.as",
            "text/plain",
            b"package {}",
        )
        .unwrap(),
    );
    assert!(!preflight_fla_export(&bad_dup_as, FlaTargetProfile::FlashCS6).can_export());
    assert!(
        export_fla_bytes_with_profile(
            &bad_dup_as,
            FlaTargetProfile::FlashCS6,
            &FlaExportOptions::default()
        )
        .is_err()
    );

    // 4. Button with ObjectEvent::Load must block.
    let mut bad_btn = build_rich_authoring_project(ScriptLanguage::ActionScript2);
    bad_btn.symbols[0].timeline.layers[0].keyframes[0].elements[1].scripts[0].event =
        ObjectEvent::Load;
    assert!(!preflight_fla_export(&bad_btn, FlaTargetProfile::LegacyFlash8).can_export());
    assert!(!preflight_fla_export(&bad_btn, FlaTargetProfile::FlashCS6).can_export());

    // 5. Invalid AS3 `document_class` QName on CS5/Animate must block.
    let mut bad_doc = base.clone();
    bad_doc.document_class = Some("bad class!".to_owned());
    assert!(!preflight_fla_export(&bad_doc, FlaTargetProfile::AnimateCC).can_export());

    // 6. Verify `neoflash_import::export_fla_bytes` entrypoint succeeds on clean project.
    let direct_bytes = neoflash_import::export_fla_bytes(&base).expect("direct export_fla_bytes");
    let direct_re = import_fla_bytes(&direct_bytes).expect("reimport direct export_fla_bytes");
    assert_eq!(direct_re.document_class.as_deref(), Some("MainHelper"));
}

#[test]
#[ignore = "writes FLA/XFL/SWF verification artifacts to target/t293-oracle-check for JPEXS oracle check"]
fn t293_dump_oracle_fixtures_to_target() {
    let out_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("target/t293-oracle-check/fixtures");
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).expect("create oracle fixtures dir");

    let as2_proj = build_rich_authoring_project(ScriptLanguage::ActionScript2);
    let as3_proj = build_rich_authoring_project(ScriptLanguage::ActionScript3);

    for profile in FlaTargetProfile::ALL {
        let proj = if profile.supports_as3() {
            &as3_proj
        } else {
            &as2_proj
        };
        let label = format!("{profile:?}");
        if matches!(profile, FlaTargetProfile::UncompressedXfl) {
            let dir = out_dir.join("xfl_uncompressed");
            export_fla_with_profile(proj, profile, &FlaExportOptions::default(), &dir)
                .expect("write uncompressed XFL oracle fixture");
        } else {
            let (bytes, _) =
                export_fla_bytes_with_profile(proj, profile, &FlaExportOptions::default())
                    .expect("write FLA oracle fixture");
            std::fs::write(out_dir.join(format!("{label}.fla")), bytes).expect("write .fla");
        }
    }

    for profile in [
        SwfPublishProfile::FlashPlayer8Avm1,
        SwfPublishProfile::FlashPlayer9Avm2,
        SwfPublishProfile::FlashPlayer10Avm2,
    ] {
        let proj = if profile.is_avm2() {
            &as3_proj
        } else {
            &as2_proj
        };
        let opts = SwfPublishOptions {
            profile,
            compression: SwfCompression::UncompressedFws,
            outline_text: true,
            ..SwfPublishOptions::default()
        };
        let (bytes, _) = publish_swf_bytes(proj, &opts).expect("write SWF oracle fixture");
        std::fs::write(out_dir.join(format!("{profile:?}.swf")), bytes).expect("write .swf");
    }
}

#[test]
fn t306_binary_fla_mixed_utf16_runs_and_bitmap_fill_full_roundtrip() {
    use neoflash_core::{
        AuthoredBitmapFill, AuthoredTextFieldOptions, TextFieldState, TextFieldType, TextFormatRun,
    };

    let mut seed = Project::blank();
    seed.format_version = 5;
    seed.name = "T306 Roundtrip".into();
    seed.resources.push(
        ResourceUnit::from_bytes(
            "tile-png",
            "library/tile.png",
            "image/png",
            &make_tiny_png_bytes(),
        )
        .expect("valid png resource"),
    );

    let mut base_fmt = TextFormat {
        font: "Arial".into(),
        size: 18.0,
        color: 0x0066cc,
        bold: true,
        leading: 4.0,
        letter_spacing: 1.0,
        ..TextFormat::default()
    };
    base_fmt.set_align_mode(Some("justify".into()));
    let mut run0_fmt = base_fmt.clone();
    run0_fmt.set_align_mode(Some("justify".into()));
    let mut run1_fmt = TextFormat {
        font: "Courier New".into(),
        size: 24.0,
        color: 0xee2211,
        italic: true,
        leading: 4.0,
        letter_spacing: 1.0,
        ..TextFormat::default()
    };
    run1_fmt.set_align_mode(Some("justify".into()));
    let mut run2_fmt = TextFormat {
        font: "Georgia".into(),
        size: 14.0,
        color: 0x228833,
        leading: 4.0,
        letter_spacing: 1.0,
        ..TextFormat::default()
    };
    run2_fmt.set_align_mode(Some("justify".into()));

    // "Score: 🎯 100 pts" -> 17 UTF-16 code units ("🎯" at 7..9).
    base_fmt.set_field_options(Some(AuthoredTextFieldOptions {
        field_type: TextFieldType::Dynamic,
        selectable: false,
        variable: Some("scoreLabel".into()),
        format_runs: vec![
            TextFormatRun {
                start: 0,
                end: 10,
                format: run0_fmt,
            },
            TextFormatRun {
                start: 10,
                end: 13,
                format: run1_fmt,
            },
            TextFormatRun {
                start: 13,
                end: 17,
                format: run2_fmt,
            },
        ],
        ..AuthoredTextFieldOptions::default()
    }));

    let kf = &mut seed.symbols[0].timeline.layers[0].keyframes[0];
    kf.elements.push(Element {
        id: "tile-shape".into(),
        name: String::new(),
        kind: ElementKind::PaintedPath {
            commands: vec![
                PathCommand::MoveTo { x: 0.0, y: 0.0 },
                PathCommand::LineTo { x: 80.0, y: 0.0 },
                PathCommand::LineTo { x: 80.0, y: 60.0 },
                PathCommand::LineTo { x: 0.0, y: 60.0 },
                PathCommand::Close,
            ],
            fill_rule: FillRule::EvenOdd,
            fill: [220, 40, 90, 255],
            stroke: [0, 0, 0, 0],
            fill_gradient: None,
            stroke_gradient: None,
            stroke_width: 0.0,
        },
        ..Element::default()
    });
    kf.bitmap_fills.push(AuthoredBitmapFill {
        element_id: "tile-shape".into(),
        resource_id: "tile-png".into(),
        matrix: [1.5, 0.0, 0.0, 1.5, 12.0, 24.0],
        repeat: false,
        smoothing: false,
    });
    kf.elements.push(Element {
        id: "score-el".into(),
        name: "score_txt".into(),
        transform: Transform {
            x: 30.0,
            y: 90.0,
            ..Transform::default()
        },
        kind: ElementKind::TextBox {
            text: "Score: 🎯 100 pts".into(),
            width: 240.0,
            height: 48.0,
            format: base_fmt,
            word_wrap: true,
            multiline: true,
        },
        ..Element::default()
    });
    seed.upgrade_format_for_features();
    seed.validate().expect("seed project validates");

    let assert_fidelity = |proj: &Project, check_non_gray_fallback: bool| {
        proj.validate().expect("round-tripped project validates");
        let root_sym = proj
            .symbols
            .iter()
            .find(|s| s.id == proj.root)
            .expect("root symbol");
        let root_kf = &root_sym.timeline.layers[0].keyframes[0];

        assert_eq!(
            root_kf.bitmap_fills.len(),
            1,
            "bitmap fill must be preserved on keyframe"
        );
        let bf = &root_kf.bitmap_fills[0];
        assert!(!bf.repeat, "clipped bitmap fill repeat=false must survive");
        assert!(
            proj.resources.iter().any(|r| r.id == bf.resource_id),
            "bitmap fill resource must resolve in project.resources"
        );
        for (got, want) in bf.matrix.iter().zip([1.5, 0.0, 0.0, 1.5, 12.0, 24.0]) {
            assert!(
                (got - want).abs() < 0.02,
                "bitmap fill matrix mismatch: got {:?}, want [1.5, 0, 0, 1.5, 12, 24]",
                bf.matrix
            );
        }
        let shape_el = root_kf
            .elements
            .iter()
            .find(|e| e.id == bf.element_id)
            .expect("element matching bitmap_fill.element_id");
        if check_non_gray_fallback && let ElementKind::PaintedPath { fill, .. } = &shape_el.kind {
            assert_eq!(*fill, [220, 40, 90, 255]);
        }

        let txt_el = root_kf
            .elements
            .iter()
            .find(|e| e.name == "score_txt")
            .expect("score_txt element");
        let state = TextFieldState::from_kind(&txt_el.kind).expect("TextFieldState");
        assert_eq!(state.text, "Score: 🎯 100 pts");
        assert_eq!(state.field_type, TextFieldType::Dynamic);
        assert!(!state.selectable);
        assert_eq!(state.variable.as_deref(), Some("scoreLabel"));
        assert_eq!(state.format.align_mode(), Some("justify"));
        assert_eq!(state.format_runs.len(), 3, "all 3 UTF-16 runs preserved");

        assert_eq!(
            (state.format_runs[0].start, state.format_runs[0].end),
            (0, 10)
        );
        assert_eq!(state.format_runs[0].format.font, "Arial");
        assert_eq!(state.format_runs[0].format.size, 18.0);
        assert!(state.format_runs[0].format.bold);
        assert!(!state.format_runs[0].format.italic);
        assert_eq!(state.format_runs[0].format.color, 0x0066cc);

        assert_eq!(
            (state.format_runs[1].start, state.format_runs[1].end),
            (10, 13)
        );
        assert_eq!(state.format_runs[1].format.font, "Courier New");
        assert_eq!(state.format_runs[1].format.size, 24.0);
        assert!(!state.format_runs[1].format.bold);
        assert!(state.format_runs[1].format.italic);
        assert_eq!(state.format_runs[1].format.color, 0xee2211);

        assert_eq!(
            (state.format_runs[2].start, state.format_runs[2].end),
            (13, 17)
        );
        assert_eq!(state.format_runs[2].format.font, "Georgia");
        assert_eq!(state.format_runs[2].format.size, 14.0);
        assert!(!state.format_runs[2].format.bold);
        assert!(!state.format_runs[2].format.italic);
        assert_eq!(state.format_runs[2].format.color, 0x228833);
    };

    let tmp_dir = std::env::temp_dir().join(format!("neoflash-t306-rt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).expect("create temp dir");

    // 1. Serialize real Flash 8 binary CFB `.fla` and import through legacy binary importer.
    let (bin_fla_bytes, _) = export_legacy_binary_fla_bytes(&seed, FlaTargetProfile::LegacyFlash8)
        .expect("serialize Flash 8 binary FLA");
    assert_eq!(
        &bin_fla_bytes[..8],
        b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1",
        "must be a genuine OLE2/CFB binary FLA"
    );
    let bin_fla_path = tmp_dir.join("legacy_f8.fla");
    std::fs::write(&bin_fla_path, &bin_fla_bytes).expect("write binary FLA");

    let bin_report = neoflash_import::inspect(&bin_fla_path).expect("inspect binary FLA");
    let imported = neoflash_import::import_project(&bin_fla_path).expect("import binary FLA");
    assert!(
        !bin_report
            .diagnostics
            .iter()
            .any(|d| d.code == "fla_shape_approximated" || d.code == "fla_text_approximated"),
        "unexpected binary import approximations: {:?}",
        bin_report.diagnostics
    );
    assert_fidelity(&imported, true);

    // 2. Save to `.nflash` and reopen.
    let nflash_json = imported.to_json().expect("serialize .nflash");
    let reopened = Project::from_json(&nflash_json).expect("reopen .nflash");
    assert_eq!(reopened, imported);
    assert_fidelity(&reopened, true);

    // 3. Export to HTML5 and verify bundle output.
    let runtime_dir = tmp_dir.join("runtime");
    std::fs::create_dir_all(&runtime_dir).expect("create runtime dir");
    std::fs::write(runtime_dir.join("neoflash_web.js"), "var NeoFlashWasm;")
        .expect("write mock wasm js");
    std::fs::write(runtime_dir.join("neoflash_web_bg.wasm"), b"\0asm\x01\0\0\0")
        .expect("write mock wasm");
    let html_dir = tmp_dir.join("html5_out");
    neoflash_export::export_project_with_policy(
        &reopened,
        &html_dir,
        &runtime_dir,
        neoflash_export::FontExportPolicy::Device,
    )
    .expect("export HTML5 bundle");
    assert!(html_dir.join("index.html").is_file());
    assert!(html_dir.join("bundle.js").is_file());
    let bundle_js = std::fs::read_to_string(html_dir.join("bundle.js")).expect("read bundle.js");
    assert!(
        bundle_js.contains("Courier New")
            && bundle_js.contains("scoreLabel")
            && bundle_js.contains("bitmap_fills"),
        "HTML5 export bundle.js must embed project text runs, variable binding, and bitmap_fills"
    );

    // 4. Export to `.fla` / XFL archive and re-import.
    let xfl_fla_path = tmp_dir.join("reexported_xfl.fla");
    neoflash_import::export_fla(&reopened, &xfl_fla_path).expect("export XFL .fla");
    let xfl_report = neoflash_import::inspect(&xfl_fla_path).expect("inspect XFL .fla");
    let xfl_reimported =
        neoflash_import::import_project(&xfl_fla_path).expect("re-import XFL .fla");
    assert!(
        !xfl_report
            .diagnostics
            .iter()
            .any(|d| d.code == "xfl_shape_approximated"),
        "XFL re-import must preserve BitmapFill without approximation: {:?}",
        xfl_report.diagnostics
    );
    assert_fidelity(&xfl_reimported, false);

    // 5. Re-export back to CS4 binary FLA as well and verify lossless cycle.
    let (cs4_bytes, _) =
        export_legacy_binary_fla_bytes(&xfl_reimported, FlaTargetProfile::LegacyFlashCS4)
            .expect("re-export CS4 binary FLA");
    let cs4_reimported = import_fla_bytes(&cs4_bytes).expect("re-import CS4 binary FLA");
    assert_fidelity(&cs4_reimported, true);

    let _ = std::fs::remove_dir_all(&tmp_dir);
}

#[test]
fn flash8_fits_the_entire_oversized_stage_including_nested_and_animated_placements() {
    let mut project = Project::blank();
    project.width = 2160;
    project.height = 3840;
    let mut graphic = project.symbols[0].clone();
    graphic.id = "corner".into();
    graphic.name = "Corner".into();
    graphic.kind = SymbolKind::Graphic;
    graphic.timeline.frame_count = 1;
    graphic.timeline.layers[0].id = "corner-layer".into();
    graphic.timeline.layers[0].keyframes[0].elements = vec![Element {
        id: "corner-art".into(),
        kind: ElementKind::Rectangle {
            width: 160.,
            height: 240.,
            fill: [220, 50, 33, 255],
            stroke: [0; 4],
            stroke_width: 0.,
        },
        ..Default::default()
    }];
    project.symbols.push(graphic);
    let scene = &mut project.symbols[0].timeline;
    scene.frame_count = 2;
    let keys = &mut scene.layers[0].keyframes;
    keys[0].elements = vec![Element {
        id: "mark".into(),
        kind: ElementKind::Instance {
            symbol_id: "corner".into(),
            playback: InstancePlayback::Independent,
        },
        transform: Transform {
            x: 2000.,
            y: 3600.,
            ..Default::default()
        },
        ..Default::default()
    }];
    let mut next = keys[0].clone();
    next.frame = 1;
    next.elements[0].transform.y = 3200.;
    keys.push(next);
    project.validate().unwrap();

    let (bytes, report) =
        export_legacy_binary_fla_bytes(&project, FlaTargetProfile::LegacyFlash8).unwrap();
    assert!(
        report
            .items
            .iter()
            .any(|item| item.code == "stage_dimensions_clamped"
                && item.message.contains("1620x2880"))
    );
    let imported = import_fla_bytes(&bytes).unwrap();
    assert_eq!((imported.width, imported.height), (1620, 2880));
    for (frame, y) in [(0, 2700.), (1, 2400.)] {
        let scene = neoflash_core::evaluate_scene(&imported, &imported.root, frame, false, true);
        let art = &scene.draws[0].item;
        assert_eq!(art.transform, [0.75, 0., 0., 0.75, 1500., y]);
    }
    let strict = FlaExportOptions {
        allow_approximations: false,
        ..Default::default()
    };
    assert!(
        export_fla_bytes_with_profile(&project, FlaTargetProfile::LegacyFlash8, &strict).is_err()
    );
    let (cs4, report) = prepare_project_for_fla_profile(
        &project,
        FlaTargetProfile::LegacyFlashCS4,
        &FlaExportOptions::default(),
    );
    assert!(report.can_export());
    assert_eq!((cs4.width, cs4.height), (2160, 3840));
    assert_eq!(
        cs4.symbols[0].timeline.layers[0].keyframes[0].elements[0].transform,
        project.symbols[0].timeline.layers[0].keyframes[0].elements[0].transform
    );
    project.width = 1080;
    project.height = 1920;
    let (within, _) =
        prepare_project_for_fla_profile(&project, FlaTargetProfile::LegacyFlash8, &strict);
    assert_eq!((within.width, within.height), (1080, 1920));
    assert_eq!(
        within.symbols[0].timeline.layers[0].keyframes[0].elements[0].transform,
        project.symbols[0].timeline.layers[0].keyframes[0].elements[0].transform
    );
}

#[test]
fn t496b_fo05_xfl_and_fla_preserve_audio_and_bitmap_linkage_stems_and_roundtrip() {
    let wav_bytes: [u8; 52] = [
        b'R', b'I', b'F', b'F', 44, 0, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16, 0,
        0, 0, 1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0, b'd', b'a', b't', b'a',
        8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let mut img_buf = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 4, image::Rgba([30, 210, 90, 255]))
        .write_to(&mut img_buf, image::ImageFormat::Png)
        .unwrap();
    let png_bytes = img_buf.into_inner();

    let mut as2_proj = Project::blank();
    as2_proj.script_language = Some(ScriptLanguage::ActionScript2);
    as2_proj.resources.push(
        ResourceUnit::from_bytes("resource-35", "sfx/pistol10mm.wav", "audio/wav", &wav_bytes)
            .unwrap(),
    );
    as2_proj.resources.push(
        ResourceUnit::from_bytes(
            "explicit_klaxon",
            "sfx/klaxon_raw.wav",
            "audio/wav",
            &wav_bytes,
        )
        .unwrap(),
    );
    as2_proj.resources.push(
        ResourceUnit::from_bytes(
            "resource-36",
            "gfx/vault_tiles.png",
            "image/png",
            &png_bytes,
        )
        .unwrap(),
    );
    as2_proj.symbols[0].timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: "var s = new Sound(this); s.attachSound(\"pistol10mm\");".into(),
        },
    });
    as2_proj.upgrade_format_for_features();
    as2_proj.validate().unwrap();

    let tmp_dir = tempfile::tempdir().unwrap();
    let xfl_dir = tmp_dir.path().join("fallout_xfl");
    let xfl_report = export_fla_with_profile(
        &as2_proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .expect("export XFL dir");
    assert!(!xfl_report.has_blocking(), "{:?}", xfl_report.items);
    let dom_xml = std::fs::read_to_string(xfl_dir.join("DOMDocument.xml")).unwrap();
    assert!(
        !dom_xml.contains("resource-35") && !dom_xml.contains("resource-36"),
        "auto-generated resource-N IDs must never leak into XFL linkageIdentifier:\n{dom_xml}"
    );
    assert!(
        dom_xml.contains("linkageExportForAS=\"true\"")
            && dom_xml.contains("linkageIdentifier=\"pistol10mm\"")
            && dom_xml.contains("linkageIdentifier=\"explicit_klaxon\"")
            && dom_xml.contains("linkageIdentifier=\"vault_tiles\""),
        "DOMDocument.xml must emit linkageExportForAS and deterministic stem/explicit linkageIdentifier on both DOMSoundItem and DOMBitmapItem:\n{dom_xml}"
    );

    let fla_path = tmp_dir.path().join("fallout_roundtrip.fla");
    export_fla_with_profile(
        &as2_proj,
        FlaTargetProfile::AnimateCC,
        &FlaExportOptions::default(),
        &fla_path,
    )
    .expect("export .fla archive");
    let reimported = neoflash_import::import_project(&fla_path).expect("re-import .fla archive");
    reimported.validate().unwrap();
    let sound_ids: Vec<&str> = reimported
        .resources
        .iter()
        .filter(|r| r.is_audio())
        .map(|r| r.id.as_str())
        .collect();
    assert!(
        sound_ids.contains(&"pistol10mm") && sound_ids.contains(&"explicit_klaxon"),
        "re-imported .fla must preserve sound linkage IDs, got: {sound_ids:?}"
    );

    // Also verify AS3 emits linkageClassName alongside linkageIdentifier for valid QNames.
    let mut as3_proj = as2_proj.clone();
    as3_proj.script_language = Some(ScriptLanguage::ActionScript3);
    as3_proj.symbols[0].timeline.scripts[0].script.language = ScriptLanguage::ActionScript3;
    as3_proj.symbols[0].timeline.scripts[0].script.source = "stop();".into();
    let as3_xfl_dir = tmp_dir.path().join("as3_xfl");
    export_fla_with_profile(
        &as3_proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &as3_xfl_dir,
    )
    .expect("export AS3 XFL");
    let as3_dom_xml = std::fs::read_to_string(as3_xfl_dir.join("DOMDocument.xml")).unwrap();
    assert!(
        as3_dom_xml.contains("linkageClassName=\"pistol10mm\"")
            && as3_dom_xml.contains("linkageClassName=\"vault_tiles\"")
            && as3_dom_xml.contains("linkageBaseClass=\"flash.display.BitmapData\""),
        "AS3 XFL must emit linkageClassName on DOMSoundItem and DOMBitmapItem:\n{as3_dom_xml}"
    );
}
