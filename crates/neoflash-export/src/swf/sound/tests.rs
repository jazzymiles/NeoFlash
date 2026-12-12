use super::*;

fn pcm(rate: u32, bits: u16, stereo: bool, bytes: &[u8]) -> (SwfSoundInfo, Vec<u8>) {
    let count = bytes.len() / (usize::from(bits / 8) * (1 + usize::from(stereo)));
    let info = PcmSource::plan(rate, bits, stereo, count as u32, 0..bytes.len()).unwrap();
    (info, info.audio_bytes(bytes).into_owned())
}

#[test]
fn integer_pcm_sign_depth_channels_and_native_payloads() {
    // All four layouts represent two stereo frames in the same L/R order.
    let samples = [-32768i16, 16384, -8192, 0];
    for depth in [8, 16, 24, 32] {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|&sample| {
                let extended = (i32::from(sample) << 16).to_le_bytes();
                if depth == 8 {
                    vec![extended[3] ^ 0x80]
                } else {
                    extended[4 - usize::from(depth / 8)..].to_vec()
                }
            })
            .collect();
        let (info, encoded) = pcm(44_100, depth, true, &data);
        assert!(info.stereo);
        assert_eq!(info.sample_count, 2);
        if depth <= 16 {
            assert!(matches!(info.audio_bytes(&data), Cow::Borrowed(_)));
            assert_eq!(data, encoded);
        } else {
            assert_eq!(
                encoded,
                samples
                    .iter()
                    .flat_map(|s| s.to_le_bytes())
                    .collect::<Vec<_>>()
            );
        }
        let (info, converted) = pcm(8_000, depth, true, &data);
        assert_eq!(info.sample_rate, 44_100);
        assert_eq!(info.sample_count, 11);
        assert_eq!(converted.len(), 44);
        assert_eq!(&converted[..4], &[0, 128, 0, 64]);
    }
    let (_, clipped) = pcm(11_025, 24, false, &[0xff, 0xff, 0x7f, 0, 0, 0x80]);
    assert_eq!(clipped, [255, 127, 0, 128]);
}

#[test]
fn downsampling_filters_out_of_band_audio_and_preserves_a_constant_channel() {
    let input: Vec<u8> = (0..960)
        .flat_map(|i| {
            let left: i16 = if i % 2 == 0 { 20_000 } else { -20_000 };
            [left, -1_000].into_iter().flat_map(i16::to_le_bytes)
        })
        .collect();
    let (info, output) = pcm(96_000, 16, true, &input);
    assert_eq!(info.sample_count, 441);
    for frame in output.as_chunks::<4>().0.iter().skip(16).take(409) {
        assert!(i16::from_le_bytes([frame[0], frame[1]]).unsigned_abs() < 30);
        assert_eq!(i16::from_le_bytes([frame[2], frame[3]]), -1000);
    }
}

#[test]
fn non_native_input_rejects_unreasonable_rates_and_sizes_before_conversion() {
    for rate in [0, 384_001, u32::MAX] {
        assert!(PcmSource::plan(rate, 8, false, 1, 0..1).is_err());
    }
    assert!(PcmSource::plan(1, 8, false, 1_000, 0..1_000).is_err());
    let (info, data) = pcm(384_000, 8, false, &[128]);
    assert_eq!(info.sample_count, 1);
    assert_eq!(data, [0, 0]);
}

#[test]
fn pcm_stream_resamples_once_and_keeps_cumulative_cadence_trim_loops_and_stereo_pan() {
    let sound = FrameSound {
        sync: SoundSync::Stream,
        in_point: Some(0.125),
        out_point: Some(0.375),
        effect: SoundEffect::Custom,
        envelope: Some(vec![[0., 0., 1.], [1., 1., 0.]]),
        loops: 2,
        ..FrameSound::new("source")
    };
    let (info, audio_bytes) = pcm(8_000, 8, false, &vec![160; 4_000]);
    let start = build_start_sound_payload(7, &sound, 22_050);
    assert_eq!(u32::from_le_bytes(start[3..7].try_into().unwrap()), 5513);
    assert_eq!(u32::from_le_bytes(start[7..11].try_into().unwrap()), 16538);
    assert_eq!(u16::from_le_bytes(start[11..13].try_into().unwrap()), 2);

    let mut project = Project::blank();
    let root = project.root.clone();
    let tl = &mut project.symbol_mut(&root).unwrap().timeline;
    tl.frame_count = 15;
    tl.layers[0].keyframes[0].sound = Some(sound);
    let streams = BTreeMap::from([(
        "source".into(),
        PreparedSwfStreamSound {
            info,
            audio_bytes,
            mp3_frames: vec![],
        },
    )]);
    let plan =
        plan_timeline_stream_sounds(tl, 15, 24, &streams, SwfAudioEncoding::Original).unwrap();
    assert_eq!(plan.head_by_frame[&0], [15, 63, 46, 7]); // 1838 frames, 16-bit stereo
    assert_eq!(plan.block_by_frame.len(), 12);
    let mut count = 0usize;
    for (i, block) in plan.block_by_frame.values().enumerate() {
        for frame in block.as_chunks::<4>().0 {
            let left = i16::from_le_bytes([frame[0], frame[1]]);
            let right = i16::from_le_bytes([frame[2], frame[3]]);
            assert_eq!(left, (8192. * count as f64 / 22050.).round() as i16);
            assert_eq!(left + right, 8192);
            count += 1;
        }
        assert_eq!(count, (i + 1) * 44100 / 24);
    }
    assert_eq!(count, 22050);
    let source = &streams["source"];
    assert_eq!(source.audio_bytes.len(), 44100);
    assert!(!source.info.stereo);
    assert_eq!(source.audio_bytes[..2], [0, 32]);
    let sound = tl.layers[0].keyframes[0].sound.as_mut().unwrap();
    sound.loop_forever = true;
    assert!(
        plan_timeline_stream_sounds(tl, 65535, 1, &streams, SwfAudioEncoding::Original).is_err()
    );
}

fn audio_project() -> Project {
    use crate::audio::{AudioBitDepth, AudioChannels, encode_wav};
    let mut project = Project::blank();
    project.fps = 24;
    let frames: Vec<_> = (0..44_100)
        .map(|i| {
            let signal = (i as f32 * std::f32::consts::TAU * 440. / 44_100.).sin();
            [signal * 0.5, signal * 0.25]
        })
        .collect();
    let wav = encode_wav(&frames, 44_100, AudioChannels::Stereo, AudioBitDepth::Bit16);
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes("tone", "tone.wav", "audio/wav", &wav).unwrap(),
    );
    let timeline = &mut project.symbols[0].timeline;
    timeline.frame_count = 17;
    let event = FrameSound {
        sync: SoundSync::Start,
        in_point: Some(0.125),
        out_point: Some(0.375),
        loops: 2,
        effect: SoundEffect::FadeIn,
        ..FrameSound::new("tone")
    };
    timeline.layers[0].keyframes[0].sound = Some(event.clone());
    let mut second = timeline.layers[0].clone();
    second.id = "stream".into();
    second.keyframes[0].sound = Some(FrameSound {
        sync: SoundSync::Stream,
        ..event
    });
    timeline.layers.push(second);
    project.upgrade_format_for_features();
    project
}

#[test]
fn invalid_mp3_bitrate_blocks_publication_without_changing_original_mode() {
    let project = audio_project();
    let mut options = SwfPublishOptions::default();
    assert!(preflight_swf_publish(&project, &options).can_proceed());
    options.movie.audio_event = SwfAudioEncoding::Mp3 {
        kbps: 81,
        stereo: false,
    };
    assert!(
        preflight_swf_publish(&project, &options)
            .blocking_items()
            .iter()
            .any(|item| item.code == "swf_sound_mp3_conversion")
    );
    assert!(publish_swf_bytes(&project, &options).is_err());
}

#[test]
fn mp3_settings_encode_event_and_stream_separately_and_preserve_timing() {
    if crate::video::detect_ffmpeg().is_none() {
        eprintln!("FFmpeg is unavailable; skipping libmp3lame integration.");
        return;
    }
    use crate::swf::dictionary_capacity_tests::collect_uncompressed_swf_tags;
    let mut project = audio_project();
    let mut options = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        ..Default::default()
    };
    let publish = |project: &Project, opts: &SwfPublishOptions| {
        let (bytes, report) = publish_swf_bytes(project, opts).unwrap();
        assert!(report.can_proceed());
        neoflash_import::verify_swf_publication(&bytes, 0).unwrap();
        collect_uncompressed_swf_tags(&bytes)
    };
    let original = publish(&project, &options);
    let start = &original.iter().find(|t| t.0 == 15).unwrap().1;
    let expected_start = build_start_sound_payload(
        u16::from_le_bytes(start[..2].try_into().unwrap()),
        project.symbols[0].timeline.layers[0].keyframes[0]
            .sound
            .as_ref()
            .unwrap(),
        44100,
    );
    assert_eq!(*start, expected_start);
    assert!(original.iter().any(|t| t.0 == 14 && t.1[2] == 0x3f));
    options.movie.audio_event = SwfAudioEncoding::Mp3 {
        kbps: 80,
        stereo: false,
    };
    options.movie.audio_stream = SwfAudioEncoding::Mp3 {
        kbps: 16,
        stereo: false,
    };
    let tags = publish(&project, &options);
    let event = &tags.iter().find(|t| t.0 == 14).unwrap().1;
    assert_eq!(event[2], 0x2e);
    assert_eq!(u32::from_le_bytes(event[3..7].try_into().unwrap()), 44100);
    assert_eq!(i16::from_le_bytes(event[7..9].try_into().unwrap()), 1105);
    assert_eq!(&tags.iter().find(|t| t.0 == 15).unwrap().1, start);
    // Inspect the MPEG headers as well as the SWF metadata.
    let mp3 = &event[9..];
    let event_info = analyze_swf_mp3(mp3, false, |frame| {
        assert_eq!(mp3[frame.start + 2] >> 4, 6); // MPEG-1, 80 kbps
        assert_eq!(mp3[frame.start + 3] >> 6, 3); // mono
    })
    .unwrap();
    assert_eq!(event_info.sample_rate, 44100);
    let stream = &tags.iter().find(|t| t.0 == 45).unwrap().1;
    assert_eq!(stream, &[10, 42, 151, 3, 81, 4]); // 22050 Hz mono, 919 samples/frame, latency 1105
    let mut bytes = Vec::new();
    let mut position = 0u32;
    let blocks: Vec<_> = tags.iter().filter(|t| t.0 == 19).collect();
    assert_eq!(blocks.len(), 12);
    for (i, (_, block)) in blocks.iter().enumerate() {
        let count = u16::from_le_bytes(block[..2].try_into().unwrap());
        let seek = i16::from_le_bytes(block[2..4].try_into().unwrap());
        assert_eq!(seek as u32, 1105 + i as u32 * 22050 / 24 - position);
        let info = analyze_swf_mp3(&block[4..], false, |frame| {
            assert_eq!(block[frame.start + 6] >> 4, 2); // MPEG-2, 16 kbps
            assert_eq!(block[frame.start + 7] >> 6, 3);
        })
        .unwrap();
        assert_eq!(info.sample_count, u32::from(count));
        assert_eq!(info.sample_rate, 22050);
        position += u32::from(count);
        bytes.extend_from_slice(&block[4..]);
    }
    assert!((11025 + 1105..11025 + 1105 + 1152).contains(&position));
    let decoded = audio_settings::decode_mp3(
        &analyze_swf_sound_resource("audio/mpeg", &bytes).unwrap(),
        &bytes,
    )
    .unwrap();
    let energy = |index: usize| {
        decoded
            .audio_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .skip(1105 + index)
            .take(1000)
            .map(|pair| i64::from(i16::from_le_bytes(*pair)).pow(2))
            .sum::<i64>()
    };
    assert!(energy(9000) > energy(1000) * 5 && energy(1000) > 0);

    // Re-encode real MP3 audio. A stream-only resource must not also be
    // exported as DefineSound. A high FPS produces explicit empty blocks.
    project.resources[0] =
        neoflash_core::ResourceUnit::from_bytes("tone", "tone.mp3", "audio/mpeg", mp3).unwrap();
    project.symbols[0].timeline.layers.remove(0);
    project.fps = 60;
    options.movie.audio_stream = SwfAudioEncoding::Mp3 {
        kbps: 128,
        stereo: true,
    };
    let tags = publish(&project, &options);
    assert!(!tags.iter().any(|t| t.0 == 14 || t.0 == 15));
    assert!(tags.iter().any(|t| t.0 == 45 && t.1[1] == 0x2f));
    let blocks: Vec<_> = tags.iter().filter(|t| t.0 == 19).collect();
    assert_eq!(blocks.len(), 17);
    assert!(blocks.iter().any(|t| t.1 == [0, 0, 0, 0]));
    let data: Vec<_> = blocks
        .iter()
        .flat_map(|t| t.1[4..].iter().copied())
        .collect();
    let stream_info =
        analyze_swf_mp3(&data, false, |frame| assert_eq!(frame.bitrate_kbps, 128)).unwrap();
    assert!(stream_info.stereo);
}
