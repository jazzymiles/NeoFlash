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
    let plan = plan_timeline_stream_sounds(tl, 15, 24, &streams).unwrap();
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
    assert!(plan_timeline_stream_sounds(tl, 65535, 1, &streams).is_err());
}
