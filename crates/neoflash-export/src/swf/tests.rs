//! Unit tests for SWF dictionary capacity, layout, bytecode, and container encoding.

use super::*;

fn root_keyframe_mut(project: &mut Project) -> &mut neoflash_core::Keyframe {
    let root = project.root.clone();
    &mut project
        .symbol_mut(&root)
        .expect("blank project root")
        .timeline
        .layers[0]
        .keyframes[0]
}

fn tiny_png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 20, 30, 255]));
    let mut bytes = Vec::new();
    image
        .write_to(
            &mut std::io::Cursor::new(&mut bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    bytes
}

fn wav_bytes(encoding: u16, channels: u16, sample_rate: u32, bits: u16) -> Vec<u8> {
    let bytes_per_sample = usize::from(bits.div_ceil(8));
    let block_align = channels.saturating_mul(bits.div_ceil(8));
    let byte_rate = sample_rate.saturating_mul(u32::from(block_align));
    let data_len = usize::from(channels)
        .saturating_mul(bytes_per_sample)
        .max(1)
        * 4;
    let mut wav = Vec::new();
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36u32 + u32::try_from(data_len).unwrap()).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt ");
    wav.extend_from_slice(&16u32.to_le_bytes());
    wav.extend_from_slice(&encoding.to_le_bytes());
    wav.extend_from_slice(&channels.to_le_bytes());
    wav.extend_from_slice(&sample_rate.to_le_bytes());
    wav.extend_from_slice(&byte_rate.to_le_bytes());
    wav.extend_from_slice(&block_align.to_le_bytes());
    wav.extend_from_slice(&bits.to_le_bytes());
    wav.extend_from_slice(b"data");
    wav.extend_from_slice(&u32::try_from(data_len).unwrap().to_le_bytes());
    wav.resize(wav.len() + data_len, 0);
    wav
}

fn one_frame_mp3() -> Vec<u8> {
    // MPEG-1 Layer III, 128 kbps, 44.1 kHz, stereo: floor(144*128000/44100)=417 bytes.
    let mut frame = vec![0u8; 417];
    frame[0..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
    frame
}

pub(super) fn collect_uncompressed_swf_tags(bytes: &[u8]) -> Vec<(u16, Vec<u8>)> {
    assert_eq!(&bytes[..3], b"FWS");
    let nbits = usize::from(bytes[8] >> 3);
    let rect_bytes = (5 + nbits * 4).div_ceil(8);
    let mut position = 8 + rect_bytes + 4;
    let mut tags = Vec::new();
    while position + 2 <= bytes.len() {
        let header = u16::from_le_bytes([bytes[position], bytes[position + 1]]);
        position += 2;
        let code = header >> 6;
        let short_len = usize::from(header & 0x3f);
        let length = if short_len == 0x3f {
            let length = u32::from_le_bytes(
                bytes[position..position + 4]
                    .try_into()
                    .expect("long SWF tag length"),
            ) as usize;
            position += 4;
            length
        } else {
            short_len
        };
        let end = position
            .checked_add(length)
            .expect("SWF tag length overflow");
        assert!(end <= bytes.len(), "truncated SWF tag {code}");
        tags.push((code, bytes[position..end].to_vec()));
        position = end;
        if code == 0 {
            break;
        }
    }
    tags
}

fn parse_export_assets(payload: &[u8]) -> Vec<(u16, String)> {
    assert!(payload.len() >= 2);
    let count = usize::from(u16::from_le_bytes([payload[0], payload[1]]));
    let mut position = 2;
    let mut exports = Vec::with_capacity(count);
    for _ in 0..count {
        assert!(position + 2 <= payload.len());
        let character_id = u16::from_le_bytes([payload[position], payload[position + 1]]);
        position += 2;
        let end = payload[position..]
            .iter()
            .position(|byte| *byte == 0)
            .map(|offset| position + offset)
            .expect("ExportAssets name terminator");
        exports.push((
            character_id,
            String::from_utf8(payload[position..end].to_vec()).expect("ASCII test linkage name"),
        ));
        position = end + 1;
    }
    assert_eq!(position, payload.len());
    exports
}

fn project_with_sound(media_type: &str, extension: &str, bytes: &[u8]) -> Project {
    let mut project = Project::blank();
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "sound",
            format!("sound.{extension}"),
            media_type,
            bytes,
        )
        .unwrap(),
    );
    root_keyframe_mut(&mut project).sound = Some(FrameSound::new("sound"));
    project
}

#[test]
fn character_allocator_never_reuses_the_last_swf_dictionary_id() {
    let project = Project::blank();
    let options = SwfPublishOptions::default();
    let mut compiler = SwfDictionaryCompiler::new(&project, &options);
    compiler.next_char_id = u32::from(u16::MAX);

    assert_eq!(compiler.alloc_char_id(), u16::MAX);
    assert!(!compiler.dictionary_overflow);
    assert_eq!(compiler.alloc_char_id(), 0);
    assert!(compiler.dictionary_overflow);
    assert_eq!(compiler.alloc_char_id(), 0);
}

#[test]
fn preflight_refuses_frame_rates_that_the_swf_header_would_clamp() {
    let mut project = Project::blank();
    project.fps = 256;
    let options = SwfPublishOptions::default();
    let report = preflight_swf_publish(&project, &options);
    assert!(report.items.iter().any(|item| {
        item.code == "swf_frame_rate_limit" && item.disposition == FlaCompatibilityStatus::Blocking
    }));
    assert!(
        !report
            .items
            .iter()
            .any(|item| item.code == "swf_frame_rate_exact")
    );
    assert!(matches!(
        publish_swf_bytes(&project, &options),
        Err(ExportError::CompatibilityBlocked { .. })
    ));

    project.fps = 255;
    let exact = preflight_swf_publish(&project, &options);
    assert!(exact.items.iter().any(|item| {
        item.code == "swf_frame_rate_exact" && item.disposition == FlaCompatibilityStatus::Exact
    }));
}

#[test]
fn preflight_checks_only_used_media_and_refuses_unsupported_codecs() {
    let jpeg = neoflash_core::ResourceUnit::from_bytes(
        "photo",
        "photo.jpg",
        "image/jpeg",
        &[0xff, 0xd8, 0xff, 0xd9],
    )
    .unwrap();
    let ogg = neoflash_core::ResourceUnit::from_bytes(
        "music",
        "music.ogg",
        "audio/ogg",
        b"OggS\0unsupported",
    )
    .unwrap();

    let mut unused = Project::blank();
    unused.resources.extend([jpeg.clone(), ogg.clone()]);
    let unused_report = preflight_swf_publish(&unused, &SwfPublishOptions::default());
    assert!(unused_report.can_proceed(), "{:#?}", unused_report.items);

    let avm1 = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    let unused_avm1_report = preflight_swf_publish(&unused, &avm1);
    assert!(
        unused_avm1_report.can_proceed(),
        "{:#?}",
        unused_avm1_report.items
    );

    let mut linked = unused.clone();
    linked.sources.push(neoflash_core::SourceUnit {
        id: "dynamic-library-media".into(),
        path: "DynamicLibraryMedia.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "var linkage:String = _root.requestedLinkage; new Sound().attachSound(linkage);"
            .into(),
    });
    let linked_report = preflight_swf_publish(&linked, &avm1);
    assert!(linked_report.items.iter().any(|item| {
        item.code == "swf_sound_codec_unsupported"
            && item.disposition == FlaCompatibilityStatus::Blocking
    }));
    assert!(linked_report.items.iter().any(|item| {
        item.code == "swf_bitmap_data_unsupported"
            && item.disposition == FlaCompatibilityStatus::Blocking
    }));
    assert!(!linked_report.can_proceed());

    let mut scriptless_avm1 = avm1.clone();
    scriptless_avm1.scriptless_mode = true;
    let scriptless_report = preflight_swf_publish(&linked, &scriptless_avm1);
    assert!(
        scriptless_report.can_proceed(),
        "{:#?}",
        scriptless_report.items
    );

    let mut placed_jpeg = Project::blank();
    placed_jpeg.resources.push(jpeg);
    root_keyframe_mut(&mut placed_jpeg).elements.push(Element {
        id: "photo-placement".to_owned(),
        kind: ElementKind::Bitmap {
            resource_id: "photo".to_owned(),
            width: 1,
            height: 1,
            smoothing: true,
        },
        ..Element::default()
    });
    let jpeg_report = preflight_swf_publish(&placed_jpeg, &SwfPublishOptions::default());
    assert!(
        jpeg_report
            .items
            .iter()
            .any(|item| item.code == "swf_bitmap_data_unsupported")
    );
    assert!(!jpeg_report.can_proceed());

    let mut used_ogg = Project::blank();
    used_ogg.resources.push(ogg);
    root_keyframe_mut(&mut used_ogg).sound = Some(FrameSound::new("music"));
    let ogg_report = preflight_swf_publish(&used_ogg, &SwfPublishOptions::default());
    assert!(
        ogg_report
            .items
            .iter()
            .any(|item| item.code == "swf_sound_codec_unsupported")
    );
    assert!(!ogg_report.can_proceed());
}

#[test]
fn avm1_library_media_emit_dictionary_tags_export_assets_and_roundtrip() {
    let mut project = Project::blank();
    project.resources.extend([
        neoflash_core::ResourceUnit::from_bytes(
            "resource-wall",
            "textures/wall.png",
            "image/png",
            &tiny_png(),
        )
        .unwrap(),
        neoflash_core::ResourceUnit::from_bytes(
            "resource-sfx",
            "audio/weapon.shot.wav",
            "audio/wav",
            &wav_bytes(1, 1, 44_100, 16),
        )
        .unwrap(),
    ]);
    project.sources.push(neoflash_core::SourceUnit {
        id: "library-media-script".into(),
        path: "LibraryMedia.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "import flash.display.BitmapData; var s:Sound = new Sound(); s.attachSound(\"weapon\"); var b:BitmapData = BitmapData.loadBitmap(\"wall\");".into(),
    });

    let mut options = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    options.compression = SwfCompression::UncompressedFws;
    let report = preflight_swf_publish(&project, &options);
    assert!(report.can_proceed(), "{:#?}", report.items);
    assert!(report.items.iter().any(|item| {
        item.code == "swf_bitmap_lossless" && item.message.contains("BitmapData.loadBitmap")
    }));
    assert!(report.items.iter().any(|item| {
        item.code == "swf_sound_embedded" && item.message.contains("Sound.attachSound")
    }));

    let (movie, publish_report) = publish_swf_bytes(&project, &options).unwrap();
    assert!(publish_report.can_proceed(), "{:#?}", publish_report.items);
    let tags = collect_uncompressed_swf_tags(&movie);
    let bitmap_tag = tags
        .iter()
        .find(|(code, _)| *code == 36)
        .expect("DefineBitsLossless2");
    let sound_tag = tags
        .iter()
        .find(|(code, _)| *code == 14)
        .expect("DefineSound");
    let export_tag = tags
        .iter()
        .find(|(code, _)| *code == 56)
        .expect("ExportAssets");
    let bitmap_id = u16::from_le_bytes(bitmap_tag.1[..2].try_into().unwrap());
    let sound_id = u16::from_le_bytes(sound_tag.1[..2].try_into().unwrap());
    let exports = parse_export_assets(&export_tag.1);
    for alias in [
        "resource-wall",
        "textures/wall.png",
        "wall.png",
        "textures/wall",
        "wall",
    ] {
        assert!(
            exports.contains(&(bitmap_id, alias.to_owned())),
            "missing bitmap linkage {alias}: {exports:?}"
        );
    }
    for alias in [
        "resource-sfx",
        "audio/weapon.shot.wav",
        "weapon.shot.wav",
        "audio/weapon.shot",
        "weapon.shot",
        "weapon",
    ] {
        assert!(
            exports.contains(&(sound_id, alias.to_owned())),
            "missing sound linkage {alias}: {exports:?}"
        );
    }

    let recovered = import_swf_bytes(&movie).expect("library media SWF reimports");
    assert!(
        recovered
            .resources
            .iter()
            .any(|resource| resource.is_image()),
        "round-trip keeps the linked bitmap resource"
    );
    assert!(
        recovered
            .resources
            .iter()
            .any(|resource| resource.is_audio()),
        "round-trip keeps the linked sound resource"
    );
}

#[test]
fn avm1_library_media_reject_ambiguous_export_aliases() {
    let mut project = Project::blank();
    project.resources.extend([
        neoflash_core::ResourceUnit::from_bytes(
            "first-sound",
            "audio/one/shot.wav",
            "audio/wav",
            &wav_bytes(1, 1, 44_100, 16),
        )
        .unwrap(),
        neoflash_core::ResourceUnit::from_bytes(
            "second-sound",
            "audio/two/shot.wav",
            "audio/wav",
            &wav_bytes(1, 1, 44_100, 16),
        )
        .unwrap(),
    ]);
    project.sources.push(neoflash_core::SourceUnit {
        id: "ambiguous-library-media".into(),
        path: "AmbiguousLibraryMedia.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "new Sound().attachSound(_root.dynamicLinkage);".into(),
    });
    let options = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    let report = preflight_swf_publish(&project, &options);
    assert!(report.items.iter().any(|item| {
        item.code == "swf_duplicate_linkage_id"
            && item.disposition == FlaCompatibilityStatus::Blocking
            && item.message.contains("shot")
    }));
    assert!(!report.can_proceed());
    assert!(matches!(
        publish_swf_bytes(&project, &options),
        Err(ExportError::CompatibilityBlocked { .. })
    ));
}

#[test]
fn avm1_library_media_ignore_skipped_foreign_avm1_scripts() {
    let mut project = Project::blank();
    project.script_language = Some(ScriptLanguage::JavaScript);
    project.also_compile_compatible_scripts = false;
    project.resources.extend([
        neoflash_core::ResourceUnit::from_bytes(
            "unused-wall",
            "textures/unused-wall.png",
            "image/png",
            &tiny_png(),
        )
        .unwrap(),
        neoflash_core::ResourceUnit::from_bytes(
            "unused-shot",
            "audio/unused-shot.wav",
            "audio/wav",
            &wav_bytes(1, 1, 44_100, 16),
        )
        .unwrap(),
    ]);
    project.sources.push(neoflash_core::SourceUnit {
        id: "skipped-library-media".into(),
        path: "SkippedLibraryMedia.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "new Sound().attachSound('unused-shot'); BitmapData.loadBitmap('unused-wall');"
            .into(),
    });

    let mut options = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    options.compression = SwfCompression::UncompressedFws;
    let report = preflight_swf_publish(&project, &options);
    assert!(report.can_proceed(), "{:#?}", report.items);
    assert!(
        report
            .items
            .iter()
            .any(|item| item.code == "swf_skipped_foreign_script")
    );
    assert!(
        !report.items.iter().any(|item| {
            item.code == "swf_bitmap_lossless" || item.code == "swf_sound_embedded"
        })
    );

    let (movie, publish_report) = publish_swf_bytes(&project, &options).unwrap();
    assert!(publish_report.can_proceed(), "{:#?}", publish_report.items);
    let tags = collect_uncompressed_swf_tags(&movie);
    assert!(!tags.iter().any(|(code, _)| matches!(*code, 14 | 36)));
}

#[test]
fn swf_sound_layouts_are_proven_instead_of_clamped_or_guessed() {
    let wav = wav_bytes(1, 1, 44_100, 16);
    let wav_info = analyze_swf_sound_resource("audio/wav", &wav).unwrap();
    assert_eq!(wav_info.sample_count, 4);
    assert_eq!(wav_info.sample_rate, 44_100);
    assert!(!wav_info.stereo);
    assert!(
        preflight_swf_publish(
            &project_with_sound("audio/wav", "wav", &wav),
            &SwfPublishOptions::default()
        )
        .can_proceed()
    );

    let mp3 = one_frame_mp3();
    let mp3_info = analyze_swf_sound_resource("audio/mpeg", &mp3).unwrap();
    assert_eq!(mp3_info.sample_count, 1152);
    assert_eq!(mp3_info.sample_rate, 44_100);
    assert!(mp3_info.stereo);
    let mp3_payload =
        build_define_sound_payload(7, &mp3_info, &mp3[mp3_info.data_start..mp3_info.data_end]);
    assert_eq!(
        u32::from_le_bytes(mp3_payload[3..7].try_into().unwrap()),
        1152
    );
    assert!(
        preflight_swf_publish(
            &project_with_sound("audio/mpeg", "mp3", &mp3),
            &SwfPublishOptions::default()
        )
        .can_proceed()
    );

    let mut source = wav_bytes(1, 2, 8_000, 24);
    for pair in source[44..].as_chunks_mut::<6>().0 {
        pair.copy_from_slice(&[0, 0, 64, 0, 0, 192]);
    }
    let converted = project_with_sound("audio/wav", "wav", &source);
    let export = SwfExportOptions::strict_for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    let strict = preflight_swf_export(&converted, &export);
    assert!(
        strict
            .blocking_items()
            .iter()
            .any(|issue| issue.code == "swf_sound_pcm_conversion")
    );
    let mut options = export.publish;
    options.compression = SwfCompression::UncompressedFws;
    let (bytes, report) = publish_swf_bytes(&converted, &options).unwrap();
    assert!(report.items.iter().any(|issue| {
        issue.code == "swf_sound_pcm_conversion"
            && issue.disposition == FlaCompatibilityStatus::Converted
            && issue.message.contains("8000 Hz, 24-bit")
            && issue.message.contains("44100 Hz, 16-bit")
    }));
    let tags = collect_uncompressed_swf_tags(&bytes);
    let define = &tags.iter().find(|(code, _)| *code == 14).unwrap().1;
    let start = &tags.iter().find(|(code, _)| *code == 15).unwrap().1;
    assert_eq!(&start[..2], &define[..2]);
    assert_eq!(&define[2..7], &[0x3f, 22, 0, 0, 0]);
    assert_eq!(&define[7..], &[0, 64, 0, 192].repeat(22));

    for (label, invalid) in [
        ("IEEE-float", wav_bytes(3, 1, 44_100, 32)),
        ("three-channel", wav_bytes(1, 3, 44_100, 16)),
        ("zero-Hz", wav_bytes(1, 2, 0, 16)),
        ("12-bit", wav_bytes(1, 2, 44_100, 12)),
    ] {
        let report = preflight_swf_publish(
            &project_with_sound("audio/wav", "wav", &invalid),
            &SwfPublishOptions::default(),
        );
        assert!(
            report
                .items
                .iter()
                .any(|item| item.code == "swf_sound_layout_unsupported"),
            "{label}: {:#?}",
            report.items
        );
        assert!(!report.can_proceed(), "{label}");
    }
}

#[test]
fn valid_png_and_intentional_basic_text_outlines_remain_publishable() {
    let mut project = Project::blank();
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes("image", "image.png", "image/png", &tiny_png())
            .unwrap(),
    );
    root_keyframe_mut(&mut project).elements.extend([
        Element {
            id: "image-placement".to_owned(),
            kind: ElementKind::Bitmap {
                resource_id: "image".to_owned(),
                width: 2,
                height: 2,
                smoothing: false,
            },
            ..Element::default()
        },
        Element {
            id: "static-text".to_owned(),
            kind: ElementKind::Text {
                text: "SWF".to_owned(),
                font_family: "Arial".to_owned(),
                font_size: 20.0,
                color: [10, 20, 30, 255],
            },
            ..Element::default()
        },
    ]);

    let default_report = preflight_swf_publish(&project, &SwfPublishOptions::default());
    assert!(default_report.can_proceed(), "{:#?}", default_report.items);
    assert!(
        default_report
            .items
            .iter()
            .any(|item| item.code == "swf_font3_embedded")
    );

    let mut non_bmp = project.clone();
    root_keyframe_mut(&mut non_bmp).elements.push(Element {
        id: "emoji-text".to_owned(),
        kind: ElementKind::Text {
            text: "SWF \u{1F680}".to_owned(),
            font_family: "Arial".to_owned(),
            font_size: 20.0,
            color: [10, 20, 30, 255],
        },
        ..Element::default()
    });
    let non_bmp_report = preflight_swf_publish(&non_bmp, &SwfPublishOptions::default());
    assert!(
        non_bmp_report
            .items
            .iter()
            .any(|item| item.code == "swf_text_requires_outlines")
    );
    assert!(!non_bmp_report.can_proceed());

    let options = SwfPublishOptions {
        outline_text: true,
        compression: SwfCompression::UncompressedFws,
        ..SwfPublishOptions::default()
    };
    let report = preflight_swf_publish(&project, &options);
    assert!(report.can_proceed(), "{:#?}", report.items);
    assert!(
        report
            .items
            .iter()
            .any(|item| item.code == "swf_text_outlined")
    );
    let (bytes, _) = publish_swf_bytes(&project, &options).unwrap();
    assert!(bytes.starts_with(b"FWS"));
}

#[test]
fn system_outline_fallback_requires_glyph_coverage_and_reuses_the_installed_face() {
    let mut db = fontdb::Database::new();
    db.load_font_data(crate::fonts::fallback_font("Inter", false).to_vec());
    let mut fonts = SwfOutlineFonts {
        system: Some(db),
        ..Default::default()
    };
    let extract = |data: &[u8]| {
        crate::fonts::extract_text_outline_commands_with_diagnostics(
            "Caption",
            "Ω",
            "Requested",
            18.,
            Some(data),
        )
    };
    let a = fonts
        .system_outline("Requested", false, false, "Ω", extract)
        .unwrap();
    let b = fonts
        .system_outline("Requested", false, false, "Ω", extract)
        .unwrap();
    assert!(!a.is_empty() && a == b);
    assert_eq!(fonts.recent.len(), 1);
    assert_eq!(fonts.substitutions.len(), 1);
    assert!(
        fonts
            .system_outline("Requested", false, false, "中", |_| Ok(Vec::new()))
            .is_none()
    );
}

#[test]
fn text_outline_preflight_preserves_named_fields_and_html() {
    let mut project = Project::blank();
    root_keyframe_mut(&mut project).elements.push(Element {
        id: "editable-text".to_owned(),
        name: "scoreField".to_owned(),
        kind: ElementKind::TextBox {
            text: "42".to_owned(),
            width: 100.0,
            height: 30.0,
            format: neoflash_core::TextFormat::default(),
            word_wrap: false,
            multiline: false,
        },
        ..Element::default()
    });
    let outlined = SwfPublishOptions {
        outline_text: true,
        ..SwfPublishOptions::default()
    };
    let report = preflight_swf_publish(&project, &outlined);
    assert!(report.can_proceed(), "{:#?}", report.items);
    assert!(
        report
            .items
            .iter()
            .any(|item| item.code == "swf_text_field")
    );

    let element = &mut root_keyframe_mut(&mut project).elements[0];
    let ElementKind::TextBox { format, .. } = &mut element.kind else {
        unreachable!()
    };
    let field_options = neoflash_core::AuthoredTextFieldOptions {
        html: true,
        ..neoflash_core::AuthoredTextFieldOptions::default()
    };
    format.set_field_options(Some(field_options));
    let rich_report = preflight_swf_publish(&project, &outlined);
    assert!(rich_report.can_proceed(), "{:#?}", rich_report.items);
    assert!(
        rich_report
            .items
            .iter()
            .any(|item| item.code == "swf_text_html")
    );
}

#[test]
fn text_fields_preserve_input_and_embedded_rich_runs_in_all_swf_profiles() {
    use neoflash_core::{
        AuthoredTextFieldOptions, TextFieldState, TextFieldType, TextFormat, TextFormatRun,
    };
    let mut project = Project::blank();
    let mut rich = TextFormat {
        font: "Arial".into(),
        size: 12.0,
        color: 0x123456,
        bold: true,
        align: TextAlign::Center,
        ..Default::default()
    };
    let other = TextFormat {
        font: "Times New Roman".into(),
        size: 19.0,
        color: 0xbada55,
        letter_spacing: 0.75,
        italic: true,
        underline: true,
        align: TextAlign::Center,
        url: "https://example.org/help".into(),
        target: "_blank".into(),
        ..Default::default()
    };
    rich.set_field_options(Some(AuthoredTextFieldOptions {
        html: true,
        embed_fonts: true,
        selectable: false,
        anti_alias_type: "advanced".into(),
        format_runs: vec![
            TextFormatRun {
                start: 0,
                end: 5,
                format: rich.clone(),
            },
            TextFormatRun {
                start: 5,
                end: 7,
                format: other,
            },
        ],
        ..Default::default()
    }));
    let mut input = TextFormat::default();
    input.set_field_options(Some(AuthoredTextFieldOptions {
        field_type: TextFieldType::Input,
        variable: Some("enteredName".into()),
        max_chars: 20,
        display_as_password: true,
        border: true,
        background: true,
        ..Default::default()
    }));
    let box_element = |name: &str, text: &str, format: TextFormat, multiline: bool| Element {
        id: format!("field-{name}"),
        name: name.into(),
        kind: ElementKind::TextBox {
            text: text.into(),
            width: if name.is_empty() { 3840.0 } else { 280.0 },
            height: 70.0,
            format,
            word_wrap: multiline,
            multiline,
        },
        ..Default::default()
    };
    root_keyframe_mut(&mut project).elements = vec![
        box_element("status", "А<&>\nΩ!", rich, true),
        box_element("entry", "abc", input, false),
        box_element(
            "",
            "static",
            TextFormat {
                align: TextAlign::Right,
                ..Default::default()
            },
            false,
        ),
    ];
    project.upgrade_format_for_features();
    project.validate().unwrap();
    for profile in [
        SwfPublishProfile::FlashPlayer8Avm1,
        SwfPublishProfile::FlashPlayer9Avm2,
        SwfPublishProfile::FlashPlayer10Avm2,
    ] {
        for outline_text in [false, true] {
            let options = SwfPublishOptions {
                profile,
                outline_text,
                compression: SwfCompression::UncompressedFws,
                ..Default::default()
            };
            let (bytes, report) = publish_swf_bytes(&project, &options).unwrap();
            assert!(report.can_proceed());
            let tags = collect_uncompressed_swf_tags(&bytes);
            assert_eq!(tags.iter().filter(|(code, _)| *code == 37).count(), 2);
            assert_eq!(tags.iter().any(|(code, _)| *code == 33), !outline_text);
            assert!(tags.iter().any(|(code, _)| *code == 74));
            let original_html = tags
                .iter()
                .find(|(code, bytes)| {
                    *code == 37 && String::from_utf8_lossy(bytes).contains("<font")
                })
                .unwrap();
            assert!(String::from_utf8_lossy(&original_html.1).contains("А&lt;&amp;&gt;"));
            for (name, flags) in [("Arial", 1), ("Times New Roman", 2)] {
                assert!(
                    tags.iter().any(|(code, bytes)| *code == 75
                        && bytes[2] & 0x83 == 0x80 | flags
                        && &bytes[5..5 + bytes[4] as usize] == name.as_bytes()),
                    "missing embedded {name}"
                );
            }
            let reopened = import_swf_bytes(&bytes).unwrap();
            reopened.validate().unwrap();
            let field = |name: &str| {
                reopened
                    .symbol(&reopened.root)
                    .unwrap()
                    .timeline
                    .layers
                    .iter()
                    .flat_map(|l| &l.keyframes)
                    .flat_map(|k| &k.elements)
                    .find(|el| el.name == name)
                    .and_then(|el| TextFieldState::from_kind(&el.kind))
                    .unwrap_or_else(|| panic!("missing {name} field"))
            };
            let status = field("status");
            assert!(status.html && status.embed_fonts && status.multiline && status.word_wrap);
            assert!(!status.selectable);
            assert_eq!(status.text, "А<&>\nΩ!");
            let first = status.format_at_utf16_offset(0);
            let last = status.format_at_utf16_offset(5);
            assert_eq!(first.font, "Arial");
            assert!(first.bold && !first.italic);
            assert_eq!(first.color, 0x123456);
            assert_eq!(last.font, "Times New Roman");
            assert_eq!(last.color, 0xbada55);
            assert!(!last.bold && last.italic && last.underline);
            assert_eq!(last.size, 19.0);
            assert_eq!(last.letter_spacing, 0.75);
            assert_eq!(last.url, "https://example.org/help");
            assert_eq!(last.target_str(), "_blank");
            let entry = field("entry");
            assert_eq!(entry.field_type, TextFieldType::Input);
            assert!(entry.display_as_password && entry.selectable && entry.as2_viewport.border);
            assert!(!entry.html && !entry.embed_fonts);
            assert_eq!(entry.variable.as_deref(), Some("enteredName"));
            assert_eq!(entry.max_chars, 20);
        }
    }
}

#[test]
fn text_font3_uses_project_character_ranges_for_future_input_and_preserves_initial_text() {
    use neoflash_core::{AuthoredTextFieldOptions, ResourceUnit, TextFieldType, TextFormat};
    let mut project = Project::blank();
    let mut format = TextFormat {
        font: "InputFace".into(),
        ..Default::default()
    };
    format.set_field_options(Some(AuthoredTextFieldOptions {
        field_type: TextFieldType::Input,
        embed_fonts: true,
        ..Default::default()
    }));
    root_keyframe_mut(&mut project).elements.push(Element {
        id: "field".into(),
        name: "entry".into(),
        kind: ElementKind::TextBox {
            text: "A".into(),
            width: 120.0,
            height: 34.0,
            format,
            word_wrap: false,
            multiline: false,
        },
        ..Default::default()
    });
    project.resources.push(
        ResourceUnit::from_bytes(
            "inputfont",
            "fonts/InputFace.ttf",
            "font/ttf",
            crate::fonts::fallback_font("Inter", false),
        )
        .unwrap(),
    );
    project.upgrade_format_for_features();
    for explicit in [false, true] {
        let mut source = project.clone();
        if explicit {
            let metadata = serde_json::json!([{
                "id": "inputfont", "family": "InputFace", "style": "Regular",
                "ranges": [false, false, true], "extra_chars": "Ω",
            }]);
            source.resources.push(
                ResourceUnit::from_bytes(
                    "meta",
                    "fonts/embedding.json",
                    "application/json",
                    &serde_json::to_vec(&metadata).unwrap(),
                )
                .unwrap(),
            );
        }
        let (bytes, _) = publish_swf_bytes(
            &source,
            &SwfPublishOptions {
                compression: SwfCompression::UncompressedFws,
                outline_text: true,
                ..Default::default()
            },
        )
        .unwrap();
        let tags = collect_uncompressed_swf_tags(&bytes);
        let payload = &tags.iter().find(|tag| tag.0 == 75).unwrap().1;
        let count_pos = 5 + payload[4] as usize;
        let count =
            u16::from_le_bytes(payload[count_pos..count_pos + 2].try_into().unwrap()) as usize;
        let offsets = &payload[count_pos + 2..];
        let codes_pos =
            u32::from_le_bytes(offsets[count * 4..count * 4 + 4].try_into().unwrap()) as usize;
        let codes = offsets[codes_pos..codes_pos + count * 2]
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<BTreeSet<_>>();
        for required in ['A', '5', 'Ω'] {
            assert!(codes.contains(&(required as u16)), "missing {required}");
        }
        assert_eq!(codes.contains(&('z' as u16)), !explicit);
    }
}

#[test]
fn baked_shape_tween_depth_band_reserves_both_endpoint_sets() {
    let element = Element::default();
    let timeline = Timeline {
        frame_count: 3,
        layers: vec![
            neoflash_core::Layer {
                id: "shape".to_owned(),
                name: "Shape".to_owned(),
                visible: true,
                locked: false,
                properties: Default::default(),
                keyframes: vec![
                    neoflash_core::Keyframe {
                        frame: 0,
                        elements: vec![element.clone(), element.clone()],
                        tween: Some(Easing::Linear),
                        tween_kind: TweenKind::Shape,
                        ..Default::default()
                    },
                    neoflash_core::Keyframe {
                        frame: 2,
                        elements: vec![element.clone(), element.clone(), element.clone()],
                        ..Default::default()
                    },
                ],
            },
            neoflash_core::Layer {
                id: "following".to_owned(),
                name: "Following".to_owned(),
                visible: true,
                locked: false,
                properties: Default::default(),
                keyframes: vec![neoflash_core::Keyframe {
                    frame: 0,
                    elements: vec![element],
                    ..Default::default()
                }],
            },
        ],
        scripts: Vec::new(),
        guides: Vec::new(),
    };

    assert_eq!(timeline_depth_bands(&timeline), Some(vec![(1, 5), (6, 6)]));
}

#[test]
fn button_depths_support_more_than_4096_single_element_layers_without_overflow() {
    let mut project = Project::blank();
    let element = Element {
        id: "button-art".to_owned(),
        kind: ElementKind::Rectangle {
            width: 8.0,
            height: 8.0,
            fill: [20, 90, 180, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        ..Element::default()
    };
    let layers = (0..4097)
        .map(|index| {
            let mut layer_element = element.clone();
            layer_element.id = format!("button-art-{index}");
            neoflash_core::Layer {
                id: format!("button-layer-{index}"),
                name: format!("Button layer {index}"),
                visible: true,
                locked: false,
                properties: Default::default(),
                keyframes: vec![neoflash_core::Keyframe {
                    frame: 0,
                    elements: vec![layer_element],
                    ..Default::default()
                }],
            }
        })
        .collect();
    project.symbols.push(Symbol {
        id: "large-button".to_owned(),
        name: "Large button".to_owned(),
        folder: String::new(),
        kind: SymbolKind::Button,
        timeline: Timeline {
            frame_count: 4,
            layers,
            scripts: Vec::new(),
            guides: Vec::new(),
        },
        class_name: None,
        linkage_id: None,
    });
    project.validate().unwrap();

    let options = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        ..SwfPublishOptions::default()
    };
    let (bytes, report) = publish_swf_bytes(&project, &options).unwrap();
    assert!(report.can_proceed());
    assert!(bytes.starts_with(b"FWS"));

    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "large-button-instance".to_owned(),
            kind: ElementKind::Instance {
                symbol_id: "large-button".to_owned(),
                playback: neoflash_core::InstancePlayback::Independent,
            },
            scripts: vec![ObjectScript {
                event: ObjectEvent::Click,
                script: neoflash_core::Script {
                    language: ScriptLanguage::ActionScript2,
                    source: "stop();".to_owned(),
                },
            }],
            ..Element::default()
        });
    project.validate().unwrap();
    let avm1_options = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer8Avm1,
        compression: SwfCompression::UncompressedFws,
        ..SwfPublishOptions::default()
    };
    let error = publish_swf_bytes(&project, &avm1_options).unwrap_err();
    assert!(
        error.to_string().contains("state records occupy"),
        "got: {error}"
    );
}

#[test]
fn clip_actions_use_spec_event_flag_bits() {
    let scripts = [
        ObjectScript {
            event: ObjectEvent::Load,
            script: neoflash_core::Script {
                language: ScriptLanguage::ActionScript2,
                source: "trace('load');".to_owned(),
            },
        },
        ObjectScript {
            event: ObjectEvent::EnterFrame,
            script: neoflash_core::Script {
                language: ScriptLanguage::ActionScript2,
                source: "trace('frame');".to_owned(),
            },
        },
        ObjectScript {
            event: ObjectEvent::Click,
            script: neoflash_core::Script {
                language: ScriptLanguage::ActionScript2,
                source: "trace('click');".to_owned(),
            },
        },
    ];
    let project = Project::blank();
    let encoded = encode_clip_actions(&project, &scripts, false)
        .unwrap()
        .unwrap();
    assert_eq!(
        u32::from_le_bytes(encoded[2..6].try_into().unwrap()),
        0x0803
    );
    let mut offset = 6;
    for expected in [0x01_u32, 0x02, 0x0800] {
        assert_eq!(
            u32::from_le_bytes(encoded[offset..offset + 4].try_into().unwrap()),
            expected
        );
        let size = u32::from_le_bytes(encoded[offset + 4..offset + 8].try_into().unwrap()) as usize;
        offset += 8 + size;
    }
    assert_eq!(
        u32::from_le_bytes(encoded[offset..offset + 4].try_into().unwrap()),
        0
    );
}

#[test]
fn clip_event_header_override_preserves_comma_quote_and_numeric_key_codes() {
    assert_eq!(
        parse_clip_event_header_override("// onClipEvent(keyPress \",\")\ntrace('comma');"),
        Some((0x0002_0000, Some(b',')))
    );
    assert_eq!(
        parse_clip_event_header_override("// onClipEvent(press, keyPress \"key#200\")"),
        Some((0x0002_0400, Some(200)))
    );
    assert_eq!(
        parse_clip_event_header_override("// onClipEvent(keyPress \"\"\")"),
        Some((0x0002_0000, Some(b'"')))
    );
    assert_eq!(
        parse_clip_event_header_override("// onClipEvent(keyPress \"key#999\")"),
        None
    );

    let project = Project::blank();
    for (source, expected_key) in [
        ("// onClipEvent(keyPress \",\")\ntrace('comma');", b','),
        (
            "// onClipEvent(keyPress \"key#200\")\ntrace('numeric');",
            200,
        ),
    ] {
        let encoded = encode_clip_actions(
            &project,
            &[ObjectScript {
                event: ObjectEvent::Load,
                script: neoflash_core::Script {
                    language: ScriptLanguage::ActionScript2,
                    source: source.to_owned(),
                },
            }],
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            u32::from_le_bytes(encoded[2..6].try_into().unwrap()),
            0x0002_0000
        );
        assert_eq!(
            u32::from_le_bytes(encoded[6..10].try_into().unwrap()),
            0x0002_0000
        );
        assert_eq!(encoded[14], expected_key);
    }
}

#[test]
fn avm1_record_lengths_refuse_oversized_strings_labels_and_conditional_blocks() {
    let mut project = Project::blank();
    let oversized_string = "x".repeat(usize::from(u16::MAX) - 1);
    let trace_source = format!("trace(\"{oversized_string}\");");
    let issue = swf_script_compilation_issue(
        &project,
        ScriptLanguage::ActionScript2,
        "",
        &trace_source,
        false,
        false,
    )
    .expect("oversized ActionPush must fail preflight");
    assert!(issue.contains("ActionPush"), "got: {issue}");
    assert!(compile_avm1_actions(&trace_source).is_err());

    let oversized_label = "l".repeat(usize::from(u16::MAX));
    let goto_source = format!("gotoAndStop(\"{oversized_label}\");");
    let issue = swf_script_compilation_issue(
        &project,
        ScriptLanguage::ActionScript1,
        "",
        &goto_source,
        false,
        false,
    )
    .expect("oversized ActionGotoLabel must fail preflight");
    assert!(issue.contains("ActionGotoLabel"), "got: {issue}");

    let many_actions = "stop();".repeat(usize::from(u16::MAX));
    let scripts = vec![
        ObjectScript {
            event: ObjectEvent::Click,
            script: neoflash_core::Script {
                language: ScriptLanguage::ActionScript2,
                source: many_actions,
            },
        },
        ObjectScript {
            event: ObjectEvent::Click,
            script: neoflash_core::Script {
                language: ScriptLanguage::ActionScript2,
                source: "on (rollOver) { play(); }".to_owned(),
            },
        },
    ];
    let error = encode_button2_cond_actions(&project, &scripts, false).unwrap_err();
    assert!(error.contains("BUTTONCONDACTION"), "got: {error}");

    let bad_btn_event = vec![ObjectScript {
        event: ObjectEvent::Load,
        script: neoflash_core::Script {
            language: ScriptLanguage::ActionScript2,
            source: "play();".to_owned(),
        },
    }];
    let bad_err = encode_button2_cond_actions(&project, &bad_btn_event, false).unwrap_err();
    assert!(bad_err.contains("Button instance"), "got: {bad_err}");

    let mut button = project.symbols[0].clone();
    button.id = "button".to_owned();
    button.name = "Button".to_owned();
    button.kind = SymbolKind::Button;
    project.symbols.push(button);
    root_keyframe_mut(&mut project).elements.push(Element {
        id: "button-instance".to_owned(),
        kind: ElementKind::Instance {
            symbol_id: "button".to_owned(),
            playback: neoflash_core::InstancePlayback::Independent,
        },
        scripts,
        ..Element::default()
    });
    let report = preflight_swf_publish(
        &project,
        &SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1),
    );
    assert!(
        report
            .items
            .iter()
            .any(|item| item.code == "swf_avm1_button_action_capacity")
    );
}

#[test]
fn bounded_script_preflight_rejects_trailing_as3_and_keeps_avm1_associativity() {
    let project = Project::blank();
    let valid_external = "package app {\nimport flash.display.MovieClip;\npublic class Main extends MovieClip {\ntrace(-1);\n}\n}";
    assert_eq!(
        swf_script_compilation_issue(
            &project,
            ScriptLanguage::ActionScript3,
            "",
            valid_external,
            true,
            false,
        ),
        None
    );
    assert_eq!(
        swf_script_compilation_issue(
            &project,
            ScriptLanguage::ActionScript3,
            "",
            "package app { public class Main { trace(1.5); } }",
            true,
            false,
        ),
        None
    );
    assert!(
        swf_script_compilation_issue(
            &project,
            ScriptLanguage::ActionScript3,
            "",
            "package app { public class Main { with (stage) { trace(1); } } }",
            true,
            false,
        )
        .is_some()
    );
    assert!(
        swf_script_compilation_issue(
            &project,
            ScriptLanguage::ActionScript3,
            "",
            "import flash.display.MovieClip; trace(1);",
            true,
            false,
        )
        .is_some()
    );
    assert!(
        swf_script_compilation_issue(
            &project,
            ScriptLanguage::ActionScript3,
            "",
            "evil public class Main extends MovieClip {",
            true,
            false,
        )
        .is_some()
    );

    let stmts = parse_swf_statements_strict("trace(8 - 4 - 2); trace(8 / 4 / 2);", false)
        .expect("parse left-associative binary ops");
    assert_eq!(stmts.len(), 2);
    assert_eq!(unquote_literal("\"a\" + \"b\""), None);

    assert!(compile_avm1_actions("gotoAndStop(65536);").is_ok());
    assert!(compile_avm1_actions("gotoAndStop(3.0);").is_ok());
    assert!(compile_avm1_actions("gotoAndStop(0);").is_err());
    assert!(compile_avm1_actions("gotoAndStop(-1);").is_err());
    let issue = swf_script_compilation_issue(
        &project,
        ScriptLanguage::ActionScript2,
        "",
        "gotoAndStop(65537);",
        false,
        false,
    )
    .expect("out-of-range numeric AVM1 frame must fail preflight");
    assert!(issue.contains("65536 one-based frames"), "got: {issue}");

    let unqual_goto = compile_avm1_actions("gotoAndStop(3);").unwrap();
    assert!(
        unqual_goto.contains(&0x81),
        "unqualified gotoAndStop uses ActionGotoFrame"
    );
    let local_goto = compile_avm1_actions("this.gotoAndStop(3);").unwrap();
    assert!(
        local_goto.contains(&0x52) && !local_goto.contains(&0x81),
        "this.gotoAndStop uses ActionCallMethod on `this` instead of lexical ActionGotoFrame"
    );
    let root_goto = compile_avm1_actions("_root.gotoAndStop(3);").unwrap();
    assert!(
        root_goto.contains(&0x52),
        "_root.gotoAndStop must call the root MovieClip method"
    );
    assert!(
        !root_goto.contains(&0x81),
        "_root.gotoAndStop must not retarget the current nested timeline"
    );
    let root_x = compile_avm1_actions("_root._x = 25;").unwrap();
    assert!(root_x.contains(&0x4f), "_root._x uses ActionSetMember");
    assert!(!root_x.contains(&0x1d), "_root._x is not a local variable");
}

#[test]
fn avm2_integer_emission_preserves_negative_and_large_i32_values() {
    let mut pool = AbcPoolBuilder::default();
    let mut code = SwfBitWriter::new();
    emit_avm2_int(&mut pool, &mut code, -1);
    assert_eq!(code.buf.first(), Some(&0x25));
    assert!(pool.ints.is_empty());

    let mut large_code = SwfBitWriter::new();
    emit_avm2_int(&mut pool, &mut large_code, i32::MAX);
    assert_eq!(large_code.buf, vec![0x2D, 0x01]);
    assert_eq!(pool.ints, vec![i32::MAX]);
    assert_eq!(pool.add_int(i32::MAX), 1);
    assert!(
        swf_script_compilation_issue(
            &Project::blank(),
            ScriptLanguage::ActionScript3,
            "",
            "trace(2147483647);",
            false,
            false,
        )
        .is_none()
    );
}

#[test]
fn avm1_and_avm2_logical_operators_short_circuit_rhs_evaluation() {
    let mut avm1_and = Vec::new();
    avm1_compile_expr(
        &mut avm1_and,
        &SwfExpr::Binary {
            op: SwfBinaryOp::And,
            lhs: Box::new(SwfExpr::Bool(false)),
            rhs: Box::new(SwfExpr::Int(7)),
        },
        &Default::default(),
    )
    .unwrap();
    assert!(avm1_and.contains(&0x9d), "AVM1 && uses ActionIf");
    assert!(!avm1_and.contains(&0x10), "AVM1 && is not eager ActionAnd");

    let mut avm1_or = Vec::new();
    avm1_compile_expr(
        &mut avm1_or,
        &SwfExpr::Binary {
            op: SwfBinaryOp::Or,
            lhs: Box::new(SwfExpr::Bool(true)),
            rhs: Box::new(SwfExpr::Int(7)),
        },
        &Default::default(),
    )
    .unwrap();
    assert!(avm1_or.contains(&0x9d), "AVM1 || uses ActionIf");
    assert!(!avm1_or.contains(&0x11), "AVM1 || is not eager ActionOr");

    fn compile(op: SwfBinaryOp, lhs: bool) -> Vec<u8> {
        let mut pool = AbcPoolBuilder::default();
        let mut code = SwfBitWriter::new();
        let mut state = Avm2CompilerState::default();
        let mut env = Avm2LexicalEnv {
            init_scope_depth: 1,
            compile_depth: 0,
            needs_activation: false,
            uses_dxns: false,
            act_reg: None,
            active_catch_regs: Vec::new(),
            max_catch_scopes: 0,
            next_temp_reg: 1,
            declared_names: HashSet::new(),
            local_regs: HashMap::new(),
            own_slots: HashMap::new(),
            outer_slots: HashMap::new(),
            activation_traits: Vec::new(),
            exceptions: Vec::new(),
            flow_stack: Vec::new(),
            finally_stack: Vec::new(),
            imports: Avm2ImportCtx::default(),
            post_super: None,
            return_type: None,
            var_types: HashMap::new(),
        };
        compile_avm2_expr(
            &mut pool,
            &SwfExpr::Binary {
                op,
                lhs: Box::new(SwfExpr::Bool(lhs)),
                rhs: Box::new(SwfExpr::Int(7)),
            },
            &mut code,
            &mut state,
            &mut env,
        )
        .unwrap();
        code.buf
    }

    let and_code = compile(SwfBinaryOp::And, false);
    assert_eq!(&and_code[..4], &[0x27, 0x82, 0x2A, 0x12]);
    assert!(and_code.contains(&0x29), "non-short-circuit path drops lhs");
    assert!(
        !and_code.contains(&0x76),
        "logical && preserves operand value without convert_b"
    );
    assert!(!and_code.contains(&0xA8), "logical && is not eager bitand");

    let or_code = compile(SwfBinaryOp::Or, true);
    assert_eq!(&or_code[..4], &[0x26, 0x82, 0x2A, 0x11]);
    assert!(or_code.contains(&0x29), "non-short-circuit path drops lhs");
    assert!(
        !or_code.contains(&0x76),
        "logical || preserves operand value without convert_b"
    );
    assert!(!or_code.contains(&0xA9), "logical || is not eager bitor");
}

fn avm1_instance_project(kind: SymbolKind) -> Project {
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 1;
    let mut child = project.symbols[0].clone();
    child.id = "child".into();
    child.name = "Child".into();
    child.kind = kind;
    child.timeline.layers[0].id = "art".into();
    child.timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "hit".into(),
            kind: ElementKind::Rectangle {
                width: 120.0,
                height: 50.0,
                fill: [53, 170, 80, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    project.symbols.push(child);
    root_keyframe_mut(&mut project).elements.push(Element {
        id: "placement".into(),
        name: "placed".into(),
        kind: ElementKind::Instance {
            symbol_id: "child".into(),
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    });
    project
}

fn avm1_script(source: &str) -> neoflash_core::Script {
    neoflash_core::Script {
        language: ScriptLanguage::ActionScript2,
        source: source.into(),
    }
}

#[test]
fn omit_trace_applies_to_avm1_clip_and_button_handlers() {
    let mut options = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    options.compression = SwfCompression::UncompressedFws;
    for (kind, source) in [
        (SymbolKind::Button, "on(release)"),
        (SymbolKind::MovieClip, "onClipEvent(load)"),
    ] {
        let mut project = avm1_instance_project(kind);
        if kind == SymbolKind::Button {
            project.symbols[1].timeline.frame_count = 4;
        }
        root_keyframe_mut(&mut project).elements[0]
            .scripts
            .push(ObjectScript {
                event: ObjectEvent::Load,
                script: avm1_script(&format!(
                    "{source} {{ trace('debug-event'); logger.trace('user-event'); }}"
                )),
            });
        project.upgrade_format_for_features();
        for omit in [false, true] {
            options.movie.omit_trace = omit;
            let bytes = publish_swf_bytes(&project, &options).unwrap().0;
            let contains = |s: &str| bytes.windows(s.len()).any(|part| part == s.as_bytes());
            assert_eq!(contains("debug-event"), !omit, "{kind:?}");
            assert!(contains("user-event"), "{kind:?}");
        }
    }
}

#[test]
fn explicit_button_events_override_import_default_without_promoting_bare_code() {
    let mut project = avm1_instance_project(SymbolKind::Button);
    project.symbols[1].timeline.frame_count = 4;
    let opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    root_keyframe_mut(&mut project).elements[0]
        .scripts
        .push(ObjectScript {
            event: ObjectEvent::Load,
            script: avm1_script(
                r#"/* object actions */ on(rollOver, dragOver){trace("over");}
            on(release){trace("up");} on(keyPress "<Enter>"){trace("enter");}"#,
            ),
        });
    project.upgrade_format_for_features();
    project.validate().unwrap();
    let (bytes, report) = publish_swf_bytes(&project, &opts).unwrap();
    assert!(report.can_proceed());
    let mut player = SwfBytecodePlayer::from_bytes(&bytes).unwrap();
    player.step_frame();
    assert!(player.trace_output().is_empty());
    player.trigger_pointer_roll_over();
    player.trigger_pointer_drag_over();
    player.trigger_pointer_click();
    player.trigger_key_press(13);
    assert_eq!(player.trace_output(), ["over", "over", "up", "enter"]);

    for invalid in [
        "on(release) { play(); } stop();",
        "onClipEvent(load){play();}",
        "if (ok) {on(press){stop();}}",
        r#"on(keyPress "é"){stop();}"#,
    ] {
        root_keyframe_mut(&mut project).elements[0].scripts[0].script = avm1_script(invalid);
        let report = preflight_swf_publish(&project, &opts);
        assert_eq!(report.blocking_count(), 1, "{invalid}: {:?}", report.items);
        assert!(publish_swf_bytes(&project, &opts).is_err());
    }
}

#[test]
fn graphic_with_movie_clip_behavior_executes_only_on_live_placements() {
    let mut project = avm1_instance_project(SymbolKind::Graphic);
    let opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    project.symbols[1]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            frame: 0,
            layer: None,
            script: avm1_script("trace(this._name); stop();"),
        });
    assert!(preflight_swf_publish(&project, &opts).has_blocking());
    project.symbols[1].timeline.frame_count = 4;
    project.symbols[0].timeline.frame_count = 2;
    let key = root_keyframe_mut(&mut project);
    let mut live = key.elements[0].clone();
    live.id = "second".into();
    live.name = "live".into();
    live.instance_behavior = Some(SymbolKind::MovieClip);
    key.elements.push(live);
    let mut end = key.clone();
    end.frame = 1;
    end.elements[1].transform.x = 48.;
    key.tween = Some(Easing::Linear);
    key.sync_symbols = true;
    project.symbols[0].timeline.layers[0].keyframes.push(end);
    project.upgrade_format_for_features();
    project.validate().unwrap();
    let original = project.clone();
    assert!(preflight_swf_publish(&project, &opts).can_proceed());
    let (bytes, _) = publish_swf_bytes(&project, &opts).unwrap();
    assert_eq!(original, project);
    let mut player = SwfBytecodePlayer::from_bytes(&bytes).unwrap();
    player.step_frame();
    assert_eq!(player.trace_output(), ["live"]);
    let list = player.display_list();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].total_frames, 1);
    assert_eq!(list[1].total_frames, 4);
    player.step_frame();
    assert_eq!(player.trace_output(), ["live"]);
}

#[test]
fn silent_screen_video_preserves_packets_and_uses_timed_placement_ratios() {
    // Two independent 2x2 ScreenVideo frames, each one compressed BGR block.
    // 10 fps video on a 20 fps timeline needs a held frame, not extra bitmaps.
    let mut flv = b"FLV\x01\x01\0\0\0\x09\0\0\0\0".to_vec();
    let mut expected = Vec::new();
    for (timestamp, color) in [(0, [0, 0, 255]), (100, [255, 0, 0])] {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(&color.repeat(4)).unwrap();
        let data = encoder.finish().unwrap();
        let mut packet = vec![0, 2, 0, 2];
        packet.extend_from_slice(&(data.len() as u16).to_be_bytes());
        packet.extend_from_slice(&data);
        let len = (1 + packet.len()) as u32;
        flv.push(9);
        flv.extend_from_slice(&len.to_be_bytes()[1..]);
        flv.extend_from_slice(&[0, 0, timestamp, 0, 0, 0, 0, 0x13]);
        flv.extend_from_slice(&packet);
        flv.extend_from_slice(&(11 + len).to_be_bytes());
        expected.push(packet);
    }
    let mut project = Project::blank();
    project.fps = 20;
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes("clip", "video.flv", "video/x-flv", &flv).unwrap(),
    );
    project.symbols[0].timeline.frame_count = 4;
    let key = root_keyframe_mut(&mut project);
    key.elements.push(Element {
        id: "viewport".into(),
        kind: ElementKind::Video {
            width: 100.,
            height: 50.,
        },
        ..Default::default()
    });
    key.video = Some(neoflash_core::TimelineVideoSpan::embedded("clip"));
    project.upgrade_format_for_features();
    project.validate().unwrap();
    let mut opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    opts.compression = SwfCompression::UncompressedFws;
    let (movie, report) = publish_swf_bytes(&project, &opts).unwrap();
    assert!(report.items.iter().any(|i| i.code == "swf_video_stream"));
    let tags = collect_uncompressed_swf_tags(&movie);
    let streams: Vec<_> = tags.iter().filter(|(tag, _)| *tag == 60).collect();
    assert_eq!(streams.len(), 1);
    assert_eq!(&streams[0].1[2..], &[2, 0, 2, 0, 2, 0, 1, 3]);
    let mut frames = Vec::new();
    let mut positions = Vec::new();
    let mut frame = 0;
    for (tag, body) in &tags {
        match tag {
            1 => frame += 1,
            61 => {
                assert_eq!(&body[..2], &streams[0].1[..2]);
                assert_eq!(
                    u16::from_le_bytes([body[2], body[3]]) as usize,
                    frames.len()
                );
                frames.push(body[4..].to_vec());
            }
            26 => {
                assert_ne!(body[0] & 0x10, 0);
                positions.push((
                    frame,
                    u16::from_le_bytes(body[body.len() - 2..].try_into().unwrap()),
                ));
            }
            21 | 36 => panic!("video was rasterized"),
            _ => (),
        }
    }
    assert_eq!(frames, expected);
    assert_eq!(positions, [(0, 0), (2, 1)]);
    neoflash_import::verify_swf_publication(&movie, 0).unwrap();
    // A playable first frame does not authorize exporting an incomplete stream.
    flv.truncate(flv.len() - 6);
    project.resources[0] =
        neoflash_core::ResourceUnit::from_bytes("clip", "video.flv", "video/x-flv", &flv).unwrap();
    let report = preflight_swf_publish(&project, &opts);
    assert!(
        report
            .blocking_items()
            .iter()
            .any(|i| i.code == "swf_invalid_video_stream")
    );
}

#[test]
fn avm1_global_loaders_emit_native_actions_with_methods_and_levels() {
    for (source, flags, level) in [
        ("loadMovie('child.swf', clip, 'POST');", 0x42, false),
        ("loadMovieNum('child.swf', i + 1);", 0x40, true),
        ("loadVariables('form', this, 'GET');", 0xc1, false),
        ("loadVariablesNum('form', 1, 'POST');", 0xc2, true),
        ("unloadMovie(clip);", 0x40, false),
        ("unloadMovieNum(1);", 0x40, true),
    ] {
        let actions = compile_avm1_actions(source).unwrap();
        assert!(actions.ends_with(&[0x9a, 1, 0, flags, 0]), "{source}");
        assert_eq!(actions.windows(7).any(|s| s == b"_level\0"), level);
    }
    assert!(compile_avm1_actions("loadMovie('file', clip, mode);").is_err());
}

#[test]
fn point_labels_grow_for_runtime_assignments_while_sized_fields_keep_their_box() {
    fn flags(kind: ElementKind) -> (bool, bool) {
        let plan = text::TextPlan::new(&Element {
            name: "result".into(),
            kind,
            ..Element::default()
        });
        let bytes = build_define_edit_text_payload(1, 2, &plan);
        let rect_bits = 5 + usize::from(bytes[2] >> 3) * 4;
        let pos = 2 + rect_bits.div_ceil(8);
        (bytes[pos] & 0x20 != 0, bytes[pos + 1] & 0x40 != 0)
    }
    assert_eq!(
        flags(ElementKind::Text {
            text: String::new(),
            font_family: "Arial".into(),
            font_size: 18.0,
            color: [0, 0, 0, 255],
        }),
        (true, true)
    );
    assert_eq!(
        flags(ElementKind::TextBox {
            text: String::new(),
            width: 64.0,
            height: 20.0,
            word_wrap: false,
            multiline: false,
            format: Default::default(),
        }),
        (false, false)
    );
}

#[test]
fn generated_movie_classes_do_not_capture_authored_linkage_names() {
    let mut project = Project::blank();
    project.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            frame: 0,
            layer: None,
            script: neoflash_core::Script {
                language: ScriptLanguage::ActionScript3,
                source: "stop();".into(),
            },
        });
    for link in ["MainTimeline", "_NeoFlashMainTimeline_1", "ui.menu-card"] {
        let mut sym = project.symbols[0].clone();
        sym.id = link.replace('.', "_");
        sym.name = link.into();
        sym.timeline.scripts.clear();
        sym.linkage_id = Some(link.into());
        project.symbols.push(sym);
    }
    project.upgrade_format_for_features();
    let options = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        ..Default::default()
    };
    let (bytes, _) = publish_swf_bytes(&project, &options).unwrap();
    let tags = collect_uncompressed_swf_tags(&bytes);
    let links = parse_export_assets(&tags.iter().find(|t| t.0 == 76).unwrap().1);
    assert_eq!(links.len(), 4);
    assert!(links.contains(&(0, "_NeoFlashMainTimeline_2".into())));
    assert!(
        links
            .iter()
            .any(|(id, name)| *id > 0 && name == "ui.menu-card")
    );
    project.symbols[1].class_name = Some("not-a-source-class".into());
    assert!(!preflight_swf_publish(&project, &options).can_proceed());
}

#[test]
fn disk_publish_copies_linked_xml_verbatim_and_preserves_non_request_strings() {
    use neoflash_core::{FrameScript, ResourceUnit, Script};
    let mut project = Project::blank();
    let data = b"<feed><item id='7'/></feed>";
    project
        .resources
        .push(ResourceUnit::from_bytes("feed", "data/status.xml", "text/xml", data).unwrap());
    project.symbols[0].timeline.scripts.push(FrameScript {
        frame: 0,
        layer: None,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: r#"
                import flash.net.URLRequest;
                var feed = new URLRequest("./data/status.xml");
                trace("./data/status.xml");
            "#
            .into(),
        },
    });
    project.upgrade_format_for_features();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("feed.swf");
    let opts = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        ..Default::default()
    };
    let report = publish_swf(&project, &dest, &opts).unwrap();
    assert!(
        report
            .items
            .iter()
            .any(|it| it.code == "swf_linked_resource")
    );
    let name = format!("nf-{}.xml", crate::sha256_hex(data));
    assert_eq!(std::fs::read(dir.path().join(&name)).unwrap(), data);
    let movie = std::fs::read(dest).unwrap();
    let decoded = String::from_utf8_lossy(&movie);
    assert!(decoded.contains(&name) && decoded.contains("./data/status.xml"));
}

#[test]
fn disk_publish_rewrites_only_literal_resource_requests_and_protects_existing_files() {
    use neoflash_core::{FrameScript, ResourceUnit, Script};
    let mut project = Project::blank();
    let mut child = Project::blank();
    let action = |source: &str| FrameScript {
        frame: 0,
        layer: None,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: source.into(),
        },
    };
    child.symbols[0]
        .timeline
        .scripts
        .push(action("trace('child');"));
    let bundle = format!(
        "globalThis.NeoFlashBundle = {};",
        serde_json::json!({"project":child})
    );
    project.resources.push(
        ResourceUnit::from_bytes(
            "child",
            "ui/module.js",
            "text/javascript",
            bundle.as_bytes(),
        )
        .unwrap(),
    );
    project
        .resources
        .push(ResourceUnit::from_bytes("pic", "ui/tile.png", "image/png", &tiny_png()).unwrap());
    project.symbols[0].timeline.scripts.push(action(
        r#"
        import flash.net.URLRequest;
        trace("ui/module.js");
        // new URLRequest("ui/tile.png")
        var suffix = "?v";
        var a = new URLRequest("ui/tile.png" + suffix);
        var b = new URLRequest('ui/module.js');
        var c = new URLRequest("ui/module.js");
    "#,
    ));
    project.upgrade_format_for_features();
    let orig = project.to_json().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("main.swf");
    let opts = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        ..Default::default()
    };
    let report = publish_swf(&project, &dest, &opts).unwrap();
    assert_eq!(
        report
            .items
            .iter()
            .filter(|it| it.code == "swf_linked_resource")
            .count(),
        1
    );
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    let sibling = std::fs::read_dir(dir.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .find(|p| p != &dest)
        .unwrap();
    let child_bytes = std::fs::read(&sibling).unwrap();
    let main = std::fs::read(&dest).unwrap();
    let decoded = String::from_utf8_lossy(&main);
    assert!(decoded.contains(sibling.file_name().unwrap().to_str().unwrap()));
    assert!(decoded.contains("ui/module.js") && decoded.contains("ui/tile.png"));
    assert!(String::from_utf8_lossy(&child_bytes).contains("_NF"));
    publish_swf(&project, &dest, &opts).unwrap();
    assert_eq!(project.to_json().unwrap(), orig);
    assert_eq!(std::fs::read(&dest).unwrap(), main);
    std::fs::write(&dest, b"keep movie").unwrap();
    std::fs::write(&sibling, b"keep resource").unwrap();
    assert!(publish_swf(&project, &dest, &opts).is_err());
    assert_eq!(std::fs::read(&dest).unwrap(), b"keep movie");
    assert_eq!(std::fs::read(&sibling).unwrap(), b"keep resource");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn tween_fade_keeps_a_live_clip_across_an_unnamed_end_key() {
    let mut project = avm1_instance_project(SymbolKind::MovieClip);
    let opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    project.symbols[1].timeline.frame_count = 6;
    project.symbols[1]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            frame: 0,
            layer: None,
            script: avm1_script("trace(this._name);"),
        });
    project.symbols[0].timeline.frame_count = 5;
    let first = root_keyframe_mut(&mut project);
    let mut end = first.clone();
    end.frame = 2;
    end.elements[0].name.clear();
    first.tween = Some(Easing::Linear);
    first.sync_symbols = true;
    first.elements[0].transform.color_transform.multipliers[3] = 0.;
    let mut replacement = end.clone();
    replacement.frame = 4;
    replacement.elements[0].id = "replacement".into();
    replacement.elements[0].name = "next".into();
    project.symbols[0].timeline.layers[0]
        .keyframes
        .extend([end, replacement]);
    project.upgrade_format_for_features();
    let (bytes, _) = publish_swf_bytes(&project, &opts).unwrap();
    let result = play_swf_bytes(&bytes, 5).unwrap();
    assert_eq!(result.trace_output, ["placed", "next"]);
    for (frame, alpha) in [0., 50., 100., 100.].into_iter().enumerate() {
        let clip = &result.frames_executed[frame].display_list[0];
        assert_eq!(clip.name, "placed");
        assert_eq!(clip.alpha, alpha);
        assert_eq!(clip.current_frame, frame as u32);
    }
}

#[test]
fn gradient_fade_morph_preserves_outline_and_composes_placement_alpha() {
    let [a, b, c, d] = [
        [-1700., -850.],
        [1700., -850.],
        [1700., 850.],
        [-1700., 850.],
    ];
    let key = |frame, points: [[f64; 2]; 4], scale, opacity| {
        let [x, y] = points[0];
        let mut commands = vec![PathCommand::MoveTo { x, y }];
        commands.extend(
            points[1..]
                .iter()
                .map(|&[x, y]| PathCommand::LineTo { x, y }),
        );
        commands.push(PathCommand::LineTo { x, y });
        commands.push(PathCommand::Close);
        let mut shape = Element {
            id: "cover".into(),
            kind: ElementKind::PaintedPath {
                commands,
                fill_rule: FillRule::NonZero,
                fill: [0; 4],
                stroke: [0; 4],
                stroke_width: 0.,
                stroke_gradient: None,
                fill_gradient: Some(GradientPaint {
                    kind: GradientKind::Radial,
                    matrix: [scale, 0., 0., scale, 0., 0.],
                    stops: vec![
                        neoflash_core::GradientStop {
                            ratio: 0,
                            color: [0, 0, 0, opacity],
                        },
                        neoflash_core::GradientStop {
                            ratio: 255,
                            color: [0, 0, 0, 255],
                        },
                    ],
                    ..Default::default()
                }),
            },
            ..Element::default()
        };
        shape.transform.x = 100.;
        shape.transform.alpha = if frame == 0 { 0. } else { 1. };
        shape.transform.color_transform.multipliers[3] = 0.5;
        shape.transform.color_transform.offsets[3] = 40.;
        neoflash_core::Keyframe {
            frame,
            tween: (frame == 0).then_some(Easing::Linear),
            tween_kind: TweenKind::Shape,
            elements: vec![shape],
            ..Default::default()
        }
    };
    let first = key(0, [a, b, c, d], 2., 0);
    let morph = |end: &neoflash_core::Keyframe| {
        build_define_morph_shape_tag(1, prepare_morph_keys(&first, end).unwrap())
    };
    let reference = morph(&key(2, [a, b, c, d], 0.25, 255));
    assert_eq!(reference.0, 84);
    let last = key(2, [b, c, d, a], 0.25, 255);
    assert_eq!(morph(&last), reference);
    assert_eq!(morph(&key(2, [c, b, a, d], 0.25, 255)), reference);
    assert_ne!(morph(&key(2, [b, c, d, a], 1., 255)), reference);
    assert_ne!(morph(&key(2, [b, c, d, a], 0.25, 128)), reference);

    let mut project = Project::blank();
    let root = project.root.clone();
    let timeline = &mut project.symbol_mut(&root).unwrap().timeline;
    timeline.frame_count = 3;
    timeline.layers[0].keyframes = vec![first, last];
    project.upgrade_format_for_features();
    let (bytes, _) = publish_swf_bytes(&project, &SwfPublishOptions::default()).unwrap();
    let mut player = SwfBytecodePlayer::from_bytes(&bytes).unwrap();
    for (mul, offset) in [(0., 0.), (0.25, 20.), (0.5, 40.)] {
        player.step_frame();
        let entry = &player.display_list()[0];
        assert_eq!(entry.rotation, 0.);
        let color = entry.color_transform.with_alpha(entry.alpha / 100.);
        assert_eq!(color.multipliers[3], mul);
        assert_eq!(color.offsets[3], offset);
    }
}

#[test]
fn swf_single_item_layer_blend_and_filter_reach_morph_and_normal_placements() {
    let mut project = Project::blank();
    let root = project.root.clone();
    let timeline = &mut project.symbol_mut(&root).unwrap().timeline;
    timeline.frame_count = 3;
    let layer = &mut timeline.layers[0];
    layer.properties.blend_mode = BlendMode::Screen;
    let blur = FilterSpec::Blur {
        blur_x: 2.,
        blur_y: 3.,
        quality: 1,
    };
    layer.properties.filters.push(blur.clone());
    let first = &mut layer.keyframes[0];
    first.elements = vec![Element {
        id: "panel".into(),
        kind: ElementKind::Rectangle {
            width: 120.,
            height: 50.,
            fill: [40, 100, 255, 255],
            stroke: [0; 4],
            stroke_width: 0.,
        },
        ..Element::default()
    }];
    let mut last = first.clone();
    last.frame = 2;
    last.elements[0].transform.x = 50.;
    first.tween = Some(Easing::Linear);
    first.tween_kind = TweenKind::Shape;
    layer.keyframes.push(last);
    project.upgrade_format_for_features();
    let options = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        ..Default::default()
    };
    let (bytes, _) = publish_swf_bytes(&project, &options).unwrap();
    let tags = collect_uncompressed_swf_tags(&bytes);
    assert!(tags.iter().any(|(code, _)| matches!(code, 46 | 84)));
    let placements: Vec<_> = tags.iter().filter(|(code, _)| *code == 70).collect();
    assert_eq!(placements.len(), 3);
    for (_, placement) in placements {
        // One blur in little-endian 16.16 fixed point, then blend code 4 (Screen).
        assert!(placement.ends_with(&[1, 1, 0, 0, 2, 0, 0, 0, 3, 0, 8, 4]));
    }
    neoflash_import::verify_swf_publication(&bytes, 0).unwrap();
    root_keyframe_mut(&mut project).elements[0].filters =
        vec![blur; neoflash_core::MAX_OBJECT_FILTERS];
    assert!(
        preflight_swf_publish(&project, &options)
            .blocking_items()
            .iter()
            .any(|item| item.code == "swf_filter_count_limit")
    );
    let first = root_keyframe_mut(&mut project);
    first.elements[0].filters.clear();
    let mut second = first.elements[0].clone();
    second.id = "overlap".into();
    first.elements.push(second);
    assert!(
        preflight_swf_publish(&project, &options)
            .blocking_items()
            .iter()
            .any(|item| item.code == "swf_layer_effects_unsupported")
    );
}

#[test]
fn animated_rigs_match_the_same_explicit_poses_at_the_document_frame_rate() {
    // Use real connected bones and a pinned curve, isolated from the
    // example's other layers so the output poses can be compared.
    let mut project = Project::from_json(include_str!(
        "../../../../examples/animation/midnight-express-4.nflash"
    ))
    .unwrap();
    let fps = f64::from(project.fps);
    let root = project.root.clone();
    project.symbols.retain(|s| s.id == root);
    project.scenes.clear(); // The isolated timeline no longer has other scenes.
    project.resources.clear();
    let timeline = &mut project.symbols[0].timeline;
    timeline.layers.retain(|layer| {
        layer
            .keyframes
            .iter()
            .any(|k| !k.ik_armatures.is_empty() || !k.asset_warps.is_empty())
    });
    assert_eq!(timeline.layers.len(), 2);
    timeline.scripts.clear();
    timeline.frame_count = 6;
    for layer in &mut timeline.layers {
        layer.keyframes.truncate(2);
        if let Some(k) = layer.keyframes.get_mut(1) {
            k.frame = 5;
        }
    }
    let opts = SwfPublishOptions::default();
    let mut sampled = project.clone();
    let source = &project.symbols[0].timeline;
    for (layer, original) in sampled.symbols[0]
        .timeline
        .layers
        .iter_mut()
        .zip(&source.layers)
    {
        layer.keyframes = (0..source.frame_count)
            .map(|frame| neoflash_core::Keyframe {
                frame,
                elements: neoflash_core::sample_layer_in_at_fps(source, original, frame, fps),
                ..Default::default()
            })
            .collect();
    }
    let (baked, report) = publish_swf_bytes(&project, &opts).unwrap();
    assert!(
        report
            .items
            .iter()
            .filter(|i| i.code == "swf_rig_baked")
            .count()
            >= 2
    );
    // Explicit keys can reorder dictionary IDs and use tighter depth bands.
    // Compare the rendered stack after decoding each movie.
    let poses = |bytes: &[u8]| {
        let p = import_swf_bytes(bytes).unwrap();
        let tl = &p.symbol(&p.root).unwrap().timeline;
        assert_eq!(tl.frame_count, 6);
        (0..tl.frame_count)
            .map(|frame| {
                tl.layers
                    .iter()
                    .flat_map(|layer| neoflash_core::sample_layer_in_at_fps(tl, layer, frame, fps))
                    .map(|e| {
                        let ElementKind::Instance { symbol_id, .. } = &e.kind else {
                            panic!("expected dictionary placement")
                        };
                        let shape = &p.symbol(symbol_id).unwrap().timeline;
                        let geometry = shape
                            .layers
                            .iter()
                            .flat_map(|l| neoflash_core::sample_layer_in_at_fps(shape, l, 0, fps))
                            .map(|art| (art.kind, art.transform))
                            .collect::<Vec<_>>();
                        assert!(!geometry.is_empty());
                        (geometry, e.transform, e.blend_mode, e.visible)
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let actual = poses(&baked);
    assert_eq!(actual[0].len(), 3);
    assert_ne!(actual[0], actual[3]);
    assert_eq!(
        actual,
        poses(&publish_swf_bytes(&sampled, &opts).unwrap().0)
    );
    let no_bake = SwfPublishOptions {
        bake_unsupported_tweens: false,
        ..opts
    };
    assert!(!preflight_swf_publish(&project, &no_bake).can_proceed());
}
