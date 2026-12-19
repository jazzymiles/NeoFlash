//! Standalone CLI routing and output integrity for the non-interactive targets.
use neoflash_core::Project;
use neoflash_export::{
    AtlasOptions, AudioBitDepth, AudioChannels, ImageExportFormat, ImageExportOptions, SvgOptions,
    encode_wav, export_project_atlas, export_project_image, export_project_svg,
};
use std::fs;
use std::path::Path;
use std::process::Command;

fn cli(project: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_neoflash-export"));
    command.arg(project);
    command
}

#[test]
fn cli_resolves_names_and_writes_the_exact_planned_directory_and_atlas() {
    let tmp = tempfile::tempdir().unwrap();
    let mut project = Project::blank();
    project.width = 64;
    project.height = 32;
    project.symbols[0].name = "Named scene".into();
    project.symbols[0].timeline.frame_count = 2;
    let input = tmp.path().join("input.nflash");
    fs::write(&input, project.to_json().unwrap()).unwrap();

    let folder = tmp.path().join("Frames");
    let dotted = tmp.path().join("Frames 1.0");
    fs::create_dir(&dotted).unwrap();
    for dir in [&folder, &dotted] {
        let run = cli(&input)
            .args(["--symbol", "Named scene", "--sequence"])
            .arg(dir)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        for name in ["frame_0001.png", "frame_0002.png"] {
            assert_eq!(image::image_dimensions(dir.join(name)).unwrap(), (64, 32));
        }
    }
    assert!(!tmp.path().join("Frames_0001.png").exists());
    assert!(!tmp.path().join(".neoflash-sequences.json").exists());
    assert_eq!(
        ImageExportFormat::sequence_target(&dotted, Some(ImageExportFormat::Webp)).unwrap(),
        (ImageExportFormat::Webp, dotted.join("frame.webp"))
    );

    for (ext, codec) in [
        ("webp", image::ImageFormat::WebP),
        ("jpg", image::ImageFormat::Jpeg),
    ] {
        let sheet = tmp.path().join(format!("sheet.{ext}"));
        let run = cli(&input)
            .args(["--symbol", "Named scene", "--atlas"])
            .arg(&sheet)
            .output()
            .unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(
            image::guess_format(&fs::read(&sheet).unwrap()).unwrap(),
            codec
        );
        let meta: serde_json::Value =
            serde_json::from_slice(&fs::read(sheet.with_extension("json")).unwrap()).unwrap();
        assert_eq!(meta["meta"]["image"], format!("sheet.{ext}"));
    }

    for flag in ["--video", "--audio", "--sequence"] {
        let invalid = tmp.path().join("prior.invalid");
        fs::write(&invalid, b"prior").unwrap();
        let profile = tmp.path().join("profile.json");
        let run = cli(&input)
            .arg(flag)
            .arg(&invalid)
            .arg("--export-profile")
            .arg(&profile)
            .output()
            .unwrap();
        assert!(!run.status.success());
        assert_eq!(fs::read(invalid).unwrap(), b"prior");
        assert!(!profile.exists());
        assert!(!tmp.path().join("prior_0001.png").exists());
    }
}

#[test]
fn invalid_symbols_ranges_and_oversized_atlases_never_replace_existing_outputs() {
    let tmp = tempfile::tempdir().unwrap();
    let p = Project::blank();
    let path = tmp.path().join("prior.svg");
    fs::write(&path, "prior").unwrap();
    for options in [
        SvgOptions {
            symbol_id: Some("absent".into()),
            ..Default::default()
        },
        SvgOptions {
            end_frame: Some(u32::MAX),
            ..Default::default()
        },
        SvgOptions {
            frame: 2,
            end_frame: Some(1),
            ..Default::default()
        },
    ] {
        assert!(export_project_svg(&p, &path, &options).is_err());
    }
    assert!(
        export_project_image(
            &p,
            &path,
            &ImageExportOptions {
                format: ImageExportFormat::Svg,
                symbol_id: Some("absent".into()),
                ..Default::default()
            }
        )
        .is_err()
    );
    for options in [
        AtlasOptions {
            border_padding: u32::MAX,
            ..Default::default()
        },
        AtlasOptions {
            frame_width: Some(u32::MAX),
            ..Default::default()
        },
        AtlasOptions {
            frame_width: Some(70),
            frame_height: Some(10),
            trim: false,
            max_width: 100,
            power_of_two: true,
            ..Default::default()
        },
    ] {
        assert!(export_project_atlas(&p, &path, &options).is_err());
    }
    assert_eq!(fs::read(&path).unwrap(), b"prior");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[test]
fn wav_pads_odd_mono_payload_without_counting_padding_as_a_sample() {
    for bits in [AudioBitDepth::Bit8, AudioBitDepth::Bit24] {
        let bytes = encode_wav(&[[0., 0.]], 8000, AudioChannels::Mono, bits);
        assert_eq!(bytes.len() % 2, 0);
        assert_eq!(
            u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize,
            bytes.len() - 8
        );
        assert_eq!(
            u32::from_le_bytes(bytes[40..44].try_into().unwrap()) as usize,
            bytes.len() - 45
        );
        assert_eq!(bytes.last(), Some(&0));
    }
}

#[cfg(unix)]
#[test]
fn jsx_refuses_a_footage_link_and_preserves_every_previous_output() {
    use neoflash_export::{AepOptions, export_project_aep};
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let outside = dir.path().join("existing");
    fs::create_dir(&outside).unwrap();
    let path = dir.path().join("scene.jsx");
    let footage = dir.path().join("scene_Footage");
    let project = neoflash_export::read_nflash_project_file(
        &Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/video-and-audio/timeline-sound.nflash"),
    )
    .unwrap();
    let options = AepOptions {
        use_native_writer: false,
        ..Default::default()
    };
    fs::write(&path, b"prior").unwrap();
    symlink(&outside, &footage).unwrap();
    assert!(export_project_aep(&project, &path, &options).is_err());
    assert_eq!(fs::read(&path).unwrap(), b"prior");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_file(footage).unwrap();
    let report = export_project_aep(&project, &path, &options).unwrap();
    assert_eq!(report.jsx_path.as_ref(), Some(&path));
    assert!(!report.footage_files.is_empty());
    assert!(report.footage_files.iter().all(|asset| asset.is_file()));
}
