//! Regression and integration suite for T-511 export review fixes (`IO-01, 02, 05, 06, 07, 08, 10, 32..41, 54..61`).

use neoflash_core::{
    Element, ElementKind, MAX_NFLASH_BUNDLE_BYTES, MAX_PROJECT_JSON_BYTES, NFLASH_BUNDLE_MAGIC,
    Project, ResourceUnit, Transform, new_id,
};
use neoflash_export::{
    AtlasFormat, AtlasImageFormat, AtlasOptions, DEFAULT_CRITEO_MAX_ZIP_BYTES, ExportError,
    FlaExportOptions, FlaTargetProfile, NflashFileReadError, PublishDeliveryRoute, PublishProfile,
    XFL_EXPORT_MANIFEST_FILENAME, export_fla_with_profile, export_profile_json,
    export_project_atlas, export_project_with_profile, import_profile_json,
    load_cli_project_source, path_is_inside_dir, paths_refer_to_same_file,
    preflight_xfl_output_dir, read_nflash_project_file, resolve_builtin_publish_profile,
    store_profiles_in_project,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

struct TempDirGuard(PathBuf);

impl TempDirGuard {
    fn new(tag: &str) -> Self {
        let dir = env::temp_dir().join(format!(
            "neoflash-t511-export-{tag}-{}-{}",
            std::process::id(),
            new_id("t")
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn dummy_runtime(dir: &Path) -> PathBuf {
    let rt = dir.join("runtime");
    fs::create_dir_all(&rt).unwrap();
    fs::write(rt.join("neoflash_web.js"), "var NeoFlashWasm;").unwrap();
    fs::write(rt.join("neoflash_web_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();
    rt
}

fn neoflash_export_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_neoflash-export"))
}

fn run_export_cli<I, S>(args: I) -> std::process::Output
where
    I: IntoIterator<Item = S>,
    S: AsRef<std::ffi::OsStr>,
{
    Command::new(neoflash_export_bin())
        .args(args)
        .output()
        .expect("spawn neoflash-export binary")
}

fn make_two_frame_project() -> Project {
    let mut project = Project::blank();
    project.name = "Review Sample".into();
    project.width = 120;
    project.height = 80;
    project.fps = 24;
    let root_id = project.root.clone();
    let root = project.symbol_mut(&root_id).unwrap();
    root.timeline.frame_count = 2;
    root.timeline.layers[0].keyframes[0].elements.push(Element {
        id: "rect-1".into(),
        name: "Box".into(),
        transform: Transform {
            x: 10.0,
            y: 10.0,
            ..Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 40.0,
            height: 30.0,
            fill: [220, 60, 40, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        ..Element::default()
    });
    let mut kf2 = neoflash_core::Keyframe {
        frame: 1,
        ..Default::default()
    };
    kf2.elements.push(Element {
        id: "rect-2".into(),
        name: "Box2".into(),
        transform: Transform {
            x: 50.0,
            y: 25.0,
            ..Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 40.0,
            height: 30.0,
            fill: [40, 140, 230, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        ..Element::default()
    });
    root.timeline.layers[0].keyframes.push(kf2);

    // Add a tiny valid PCM WAV resource so `--audio` also succeeds on disjoint paths.
    let wav_bytes = [
        b'R', b'I', b'F', b'F', 44, 0, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16, 0,
        0, 0, 1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0, b'd', b'a', b't', b'a',
        8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    ];
    let snd_id: neoflash_core::Id = "snd-1".into();
    project.resources.push(
        ResourceUnit::from_bytes(snd_id.clone(), "audio/beep.wav", "audio/wav", &wav_bytes)
            .unwrap(),
    );
    project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0].sound =
        Some(neoflash_core::FrameSound {
            resource: snd_id,
            sync: neoflash_core::SoundSync::Event,
            loops: 1,
            loop_forever: false,
            effect: neoflash_core::SoundEffect::None,
            envelope: None,
            in_point: None,
            out_point: None,
        });
    project.upgrade_format_for_features();
    project.validate().unwrap();
    project
}

fn make_nflashb1_binary_bytes(base: &Project) -> Vec<u8> {
    let mut bundle_proj = base.clone();
    bundle_proj.set_large_bundle(true);
    bundle_proj.upgrade_format_for_features();
    let bytes = bundle_proj.to_nflash_bytes().expect("encode NFLASHB1");
    assert!(bytes.starts_with(NFLASH_BUNDLE_MAGIC));
    bytes
}

#[test]
fn io01_path_helpers_and_standalone_cli_branches_refuse_replacing_source_project() {
    let tmp = TempDirGuard::new("io01");
    let rt = dummy_runtime(tmp.path());
    let project = make_two_frame_project();
    let original_bytes = project.to_json().unwrap().into_bytes();

    // 1. Direct path identity & containment checks (relative, symlinks, hardlinks, missing children).
    let real_dir = tmp.path().join("real_dir");
    fs::create_dir_all(&real_dir).unwrap();
    let file_a = real_dir.join("doc.nflash");
    fs::write(&file_a, &original_bytes).unwrap();
    let hardlink_a = tmp.path().join("hardlink_doc.nflash");
    fs::hard_link(&file_a, &hardlink_a).unwrap();
    assert!(paths_refer_to_same_file(&file_a, &hardlink_a));
    assert!(path_is_inside_dir(&file_a, &real_dir));
    assert!(path_is_inside_dir(
        &real_dir.join("nested/not_created_yet.svg"),
        &real_dir
    ));

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let sym_dir = tmp.path().join("sym_dir");
        symlink(&real_dir, &sym_dir).unwrap();
        let sym_file = tmp.path().join("sym_doc.nflash");
        symlink(&file_a, &sym_file).unwrap();
        assert!(paths_refer_to_same_file(&file_a, &sym_file));
        assert!(paths_refer_to_same_file(
            &real_dir.join("future.svg"),
            &sym_dir.join("future.svg")
        ));
        assert!(path_is_inside_dir(
            &sym_dir.join("deep/future.svg"),
            &real_dir
        ));
        assert!(path_is_inside_dir(&real_dir.join("doc.nflash"), &sym_dir));
    }

    // 2. Every standalone CLI branch must refuse overwriting its input or sidecar/companion/owned dir.
    let src = tmp.path().join("input.nflash");
    fs::write(&src, &original_bytes).unwrap();

    for flag in [
        "--svg",
        "--banner",
        "--lottie",
        "--video",
        "--audio",
        "--export-profile",
    ] {
        let out = run_export_cli([src.to_str().unwrap(), flag, src.to_str().unwrap()]);
        assert!(
            !out.status.success(),
            "expected {flag} to refuse overwriting source"
        );
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains("Refusing to overwrite"),
            "unexpected stderr for {flag}: {stderr}"
        );
        assert_eq!(fs::read(&src).unwrap(), original_bytes);
    }

    #[cfg(unix)]
    {
        let sym_out = tmp.path().join("alias_out.svg");
        std::os::unix::fs::symlink(&src, &sym_out).unwrap();
        let out = run_export_cli([src.to_str().unwrap(), "--svg", sym_out.to_str().unwrap()]);
        assert!(!out.status.success());
        assert_eq!(fs::read(&src).unwrap(), original_bytes);
    }

    // Separate SVG destination succeeds and keeps source byte-identical.
    let separate_svg = tmp.path().join("separate.svg");
    let ok_svg = run_export_cli([
        src.to_str().unwrap(),
        "--svg",
        separate_svg.to_str().unwrap(),
    ]);
    assert!(ok_svg.status.success(), "{:?}", ok_svg);
    assert!(separate_svg.is_file());
    assert_eq!(fs::read(&src).unwrap(), original_bytes);

    // AEP sidecar collision: source named `comp.jsx` vs `--aep comp.aep`
    let jsx_src = tmp.path().join("comp.jsx");
    fs::write(&jsx_src, &original_bytes).unwrap();
    let aep_target = tmp.path().join("comp.aep");
    let aep_out = run_export_cli([
        jsx_src.to_str().unwrap(),
        "--aep",
        aep_target.to_str().unwrap(),
    ]);
    assert!(!aep_out.status.success());
    assert_eq!(fs::read(&jsx_src).unwrap(), original_bytes);

    // Sequence numbered frame collision: source named `seq_0002.png` vs `--sequence seq.png`
    let seq_src = tmp.path().join("seq_0002.png");
    fs::write(&seq_src, &original_bytes).unwrap();
    let seq_base = tmp.path().join("seq.png");
    let seq_out = run_export_cli([
        seq_src.to_str().unwrap(),
        "--sequence",
        seq_base.to_str().unwrap(),
    ]);
    assert!(!seq_out.status.success());
    assert_eq!(fs::read(&seq_src).unwrap(), original_bytes);

    // Atlas companion image collision: source named `sheet.png` vs `--atlas sheet.json`
    let atlas_src = tmp.path().join("sheet.png");
    fs::write(&atlas_src, &original_bytes).unwrap();
    let atlas_meta = tmp.path().join("sheet.json");
    let atlas_out = run_export_cli([
        atlas_src.to_str().unwrap(),
        "--atlas",
        atlas_meta.to_str().unwrap(),
    ]);
    assert!(!atlas_out.status.success());
    assert_eq!(fs::read(&atlas_src).unwrap(), original_bytes);

    // Owned directory containment: source inside `--output` (HTML5), `--desktop`, and `xcode --output`
    let owned_dir = tmp.path().join("owned_bundle");
    fs::create_dir_all(&owned_dir).unwrap();
    let nested_src = owned_dir.join("inside.nflash");
    fs::write(&nested_src, &original_bytes).unwrap();

    let html_res = run_export_cli([
        nested_src.to_str().unwrap(),
        "--output",
        owned_dir.to_str().unwrap(),
        "--runtime",
        rt.to_str().unwrap(),
    ]);
    assert!(!html_res.status.success());
    assert_eq!(fs::read(&nested_src).unwrap(), original_bytes);

    let desktop_res = run_export_cli([
        nested_src.to_str().unwrap(),
        "--desktop",
        owned_dir.to_str().unwrap(),
        "--runtime",
        rt.to_str().unwrap(),
    ]);
    assert!(!desktop_res.status.success());
    assert_eq!(fs::read(&nested_src).unwrap(), original_bytes);

    let xcode_res = run_export_cli([
        "xcode",
        nested_src.to_str().unwrap(),
        "--output",
        owned_dir.to_str().unwrap(),
    ]);
    assert!(!xcode_res.status.success());
    assert_eq!(fs::read(&nested_src).unwrap(), original_bytes);
}

#[test]
fn io02_standalone_exporter_accepts_nflashb1_binary_old_formats_and_enforces_640mib_cap() {
    let tmp = TempDirGuard::new("io02");
    let rt = dummy_runtime(tmp.path());
    let base_proj = Project::demo();

    // 1. Native `NFLASHB1` binary bundle project
    let bin_bytes = make_nflashb1_binary_bytes(&base_proj);
    let bin_path = tmp.path().join("binary_bundle.nflash");
    fs::write(&bin_path, &bin_bytes).unwrap();

    // 2. Format v1 JSON project
    let mut v1_json: serde_json::Value =
        serde_json::from_str(&Project::blank().to_json().unwrap()).unwrap();
    v1_json["format_version"] = serde_json::json!(1);
    let v1_path = tmp.path().join("legacy_v1.nflash");
    fs::write(&v1_path, serde_json::to_vec_pretty(&v1_json).unwrap()).unwrap();

    for (tag, proj_path) in [("bin", &bin_path), ("v1", &v1_path)] {
        let rep = run_export_cli([proj_path.to_str().unwrap(), "--size-report"]);
        assert!(
            rep.status.success(),
            "{tag} --size-report failed: {}",
            String::from_utf8_lossy(&rep.stderr)
        );
        assert!(String::from_utf8_lossy(&rep.stdout).contains("NeoFlash Size Report"));

        let est = run_export_cli([
            proj_path.to_str().unwrap(),
            "--size-estimate",
            "--runtime",
            rt.to_str().unwrap(),
        ]);
        assert!(
            est.status.success(),
            "{tag} --size-estimate failed: {}",
            String::from_utf8_lossy(&est.stderr)
        );

        let svg_out = tmp.path().join(format!("{tag}.svg"));
        let svg = run_export_cli([
            proj_path.to_str().unwrap(),
            "--svg",
            svg_out.to_str().unwrap(),
        ]);
        assert!(svg.status.success(), "{tag} --svg failed");
        assert!(svg_out.is_file());

        let html_out = tmp.path().join(format!("{tag}_html5"));
        let html = run_export_cli([
            proj_path.to_str().unwrap(),
            "--output",
            html_out.to_str().unwrap(),
            "--runtime",
            rt.to_str().unwrap(),
        ]);
        assert!(html.status.success(), "{tag} HTML5 export failed");
        assert!(html_out.join("index.html").is_file());

        let xcode_out = tmp.path().join(format!("{tag}_xcode"));
        let xc = run_export_cli([
            "xcode",
            proj_path.to_str().unwrap(),
            "--output",
            xcode_out.to_str().unwrap(),
        ]);
        assert!(
            xc.status.success(),
            "{tag} xcode export failed: {}",
            String::from_utf8_lossy(&xc.stderr)
        );
        assert!(
            xcode_out
                .join("Generated/Scenes/GeneratedScenes.swift")
                .is_file()
        );
    }

    // 3. Interchange `.xfl` directory also loads cleanly through `load_cli_project_source` and CLI.
    let xfl_dir = tmp.path().join("interchange.xfl");
    let xfl_src_proj = make_two_frame_project();
    export_fla_with_profile(
        &xfl_src_proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .unwrap();
    assert!(load_cli_project_source(&xfl_dir).is_ok());
    assert!(load_cli_project_source(&xfl_dir.join("DOMDocument.xml")).is_ok());

    // 4. Size-limit checks: JSON > 128 MiB rejected immediately; NFLASHB1 > 640 MiB rejected;
    // truncated `NFLASHB` prefix rejected cleanly.
    let sparse_json = tmp.path().join("oversized_json.nflash");
    let f_json = fs::File::create(&sparse_json).unwrap();
    f_json.set_len(MAX_PROJECT_JSON_BYTES as u64 + 1).unwrap();
    drop(f_json);
    assert!(matches!(
        read_nflash_project_file(&sparse_json),
        Err(NflashFileReadError::LimitExceeded { limit_mib: 128, .. })
    ));

    let sparse_bundle = tmp.path().join("oversized_bundle.nflash");
    let mut f_bun = fs::File::create(&sparse_bundle).unwrap();
    use std::io::Write as _;
    f_bun.write_all(NFLASH_BUNDLE_MAGIC).unwrap();
    f_bun.set_len(MAX_NFLASH_BUNDLE_BYTES as u64 + 1).unwrap();
    drop(f_bun);
    assert!(matches!(
        read_nflash_project_file(&sparse_bundle),
        Err(NflashFileReadError::LimitExceeded { limit_mib: 640, .. })
    ));

    let truncated = tmp.path().join("truncated_bundle.nflash");
    fs::write(&truncated, b"NFLASHB").unwrap();
    assert!(matches!(
        read_nflash_project_file(&truncated),
        Err(NflashFileReadError::TruncatedBundleHeader { .. })
    ));
}

#[cfg(unix)]
#[test]
fn io06_video_export_handles_verbose_stderr_failure_and_hardware_to_software_fallback() {
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = TempDirGuard::new("io06");
    let proj = make_two_frame_project();
    let proj_path = tmp.path().join("video_proj.nflash");
    fs::write(&proj_path, proj.to_json().unwrap()).unwrap();

    // Mock ffmpeg that:
    // - on `-encoders`: advertises both `h264_videotoolbox` and `libx264`
    // - when invoked with `h264_videotoolbox`: dumps >300 KiB to stderr without reading stdin, exits 1
    // - when invoked with `libx264`: drains stdin (`cat >/dev/null`), writes valid dummy MP4 output, exits 0
    let mock_ffmpeg = tmp.path().join("mock_ffmpeg.sh");
    let line_256 = "E".repeat(255);
    let script = format!(
        r#"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = "-encoders" ]; then
    printf ' V..... h264_videotoolbox VideoToolbox H.264\n V..... libx264 libx264 H.264\n'
    exit 0
  fi
done
prev=""
encoder=""
last=""
for arg in "$@"; do
  if [ "$prev" = "-c:v" ]; then
    encoder="$arg"
  fi
  prev="$arg"
  last="$arg"
done
if [ "$encoder" = "h264_videotoolbox" ]; then
  i=0
  while [ "$i" -lt 1350 ]; do
    printf '%s\n' '{line_256}' >&2
    i=$((i + 1))
  done
  printf 'HW_ENCODER_PIPE_STRESS_FAILURE\n' >&2
  exit 1
fi
/bin/cat >/dev/null
printf 'MOCK_MP4_OK' > "$last"
exit 0
"#
    );
    fs::write(&mock_ffmpeg, script).unwrap();
    let mut perms = fs::metadata(&mock_ffmpeg).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&mock_ffmpeg, perms).unwrap();

    let out_mp4 = tmp.path().join("rendered.mp4");
    let output = Command::new(neoflash_export_bin())
        .args([
            proj_path.to_str().unwrap(),
            "--video",
            out_mp4.to_str().unwrap(),
        ])
        .env("NEOFLASH_FFMPEG", &mock_ffmpeg)
        .env("NEOFLASH_VIDEO_ENCODER_MODE", "hardware")
        .output()
        .expect("run neoflash-export --video with mock ffmpeg");

    assert!(
        output.status.success(),
        "hardware failure with >300 KiB stderr must fall back to software without deadlocking: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(fs::read(&out_mp4).unwrap(), b"MOCK_MP4_OK");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("fell back to software encoder 'libx264'")
    );
}

#[test]
fn io07_standalone_compound_export_rejects_collisions_and_preserves_profile_on_failure() {
    let tmp = TempDirGuard::new("io07");
    let rt = dummy_runtime(tmp.path());
    let proj = make_two_frame_project();
    let proj_path = tmp.path().join("doc.nflash");
    fs::write(&proj_path, proj.to_json().unwrap()).unwrap();

    // 1. Same path for `--svg` and `--export-profile` is rejected.
    let shared_out = tmp.path().join("same.json");
    let res_same = run_export_cli([
        proj_path.to_str().unwrap(),
        "--svg",
        shared_out.to_str().unwrap(),
        "--export-profile",
        shared_out.to_str().unwrap(),
    ]);
    assert!(!res_same.status.success());
    assert!(!shared_out.exists());

    // 2. `--export-profile` inside fresh HTML5 `--output` directory is rejected upfront.
    let fresh_html = tmp.path().join("fresh_html");
    let nested_prof = fresh_html.join("prof.json");
    let res_nested = run_export_cli([
        proj_path.to_str().unwrap(),
        "--output",
        fresh_html.to_str().unwrap(),
        "--export-profile",
        nested_prof.to_str().unwrap(),
        "--runtime",
        rt.to_str().unwrap(),
    ]);
    assert!(!res_nested.status.success());
    assert!(!fresh_html.exists());

    // 3. Failing primary export (missing runtime) preserves pre-existing `--export-profile` file!
    let existing_prof = tmp.path().join("keep_profile.json");
    let sentinel_profile_bytes = b"{\"sentinel\":\"preserve-me\"}\n";
    fs::write(&existing_prof, sentinel_profile_bytes).unwrap();
    let missing_rt = tmp.path().join("no_such_runtime");
    let bad_html = tmp.path().join("bad_html");
    let res_fail = run_export_cli([
        proj_path.to_str().unwrap(),
        "--output",
        bad_html.to_str().unwrap(),
        "--export-profile",
        existing_prof.to_str().unwrap(),
        "--runtime",
        missing_rt.to_str().unwrap(),
    ]);
    assert!(!res_fail.status.success());
    assert_eq!(fs::read(&existing_prof).unwrap(), sentinel_profile_bytes);

    // 4. Disjoint valid `--output` + `--export-profile` commits both cleanly.
    let good_html = tmp.path().join("good_html");
    let res_ok = run_export_cli([
        proj_path.to_str().unwrap(),
        "--output",
        good_html.to_str().unwrap(),
        "--export-profile",
        existing_prof.to_str().unwrap(),
        "--runtime",
        rt.to_str().unwrap(),
    ]);
    assert!(res_ok.status.success(), "{:?}", res_ok);
    assert!(good_html.join("index.html").is_file());
    assert_ne!(fs::read(&existing_prof).unwrap(), sentinel_profile_bytes);
}

#[test]
fn io08_criteo_native_banner_and_desktop_profiles_roundtrip_and_export_identically() {
    let tmp = TempDirGuard::new("io08");
    let rt = dummy_runtime(tmp.path());
    let mut proj = make_two_frame_project();
    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0].sound = None;
    proj.resources.clear();
    let proj_path = tmp.path().join("campaign.nflash");
    fs::write(&proj_path, proj.to_json().unwrap()).unwrap();

    // 1. Built-in Criteo preset populates default 150 KiB budget + CriteoZip delivery route.
    let criteo = resolve_builtin_publish_profile("criteo", None)
        .unwrap()
        .expect("criteo preset");
    assert_eq!(
        criteo.criteo_max_zip_kib,
        Some((DEFAULT_CRITEO_MAX_ZIP_BYTES / 1024) as u32)
    );
    assert_eq!(criteo.criteo_max_zip_kib, Some(150));
    assert_eq!(
        criteo.effective_delivery_route(),
        PublishDeliveryRoute::CriteoZip
    );

    // Round-trip Criteo JSON via CLI `--profile criteo --export-profile` -> `--import-profile`
    let criteo_json_path = tmp.path().join("criteo-profile.json");
    let exp_prof = run_export_cli([
        proj_path.to_str().unwrap(),
        "--profile",
        "criteo",
        "--export-profile",
        criteo_json_path.to_str().unwrap(),
    ]);
    assert!(exp_prof.status.success(), "{:?}", exp_prof);

    let reimported = import_profile_json(&fs::read_to_string(&criteo_json_path).unwrap()).unwrap();
    assert_eq!(reimported.criteo_max_zip_kib, Some(150));
    assert_eq!(
        reimported.effective_delivery_route(),
        PublishDeliveryRoute::CriteoZip
    );

    let criteo_out_dir = tmp.path().join("criteo_from_imported_profile");
    let imp_run = run_export_cli([
        proj_path.to_str().unwrap(),
        "--import-profile",
        criteo_json_path.to_str().unwrap(),
        "--output",
        criteo_out_dir.to_str().unwrap(),
    ]);
    assert!(
        imp_run.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&imp_run.stderr)
    );
    let expected_zip = criteo_out_dir.join("Review Sample.zip");
    assert!(
        expected_zip.is_file(),
        "reimported Criteo profile must produce a .zip archive, not unpacked HTML5"
    );
    assert!(!criteo_out_dir.join("neoflash_web.js").exists());
    let zip_bytes = fs::read(&expected_zip).unwrap();
    assert_eq!(&zip_bytes[..4], b"PK\x03\x04");

    // Stored Criteo profile in project + `export_project_with_profile` also produces ZIP
    let mut stored_proj = proj.clone();
    let custom_criteo = PublishProfile {
        id: "stored-criteo".into(),
        name: "Stored Criteo".into(),
        criteo_max_zip_kib: Some(120),
        ..PublishProfile::default()
    };
    store_profiles_in_project(
        &mut stored_proj,
        std::slice::from_ref(&custom_criteo),
        Some("stored-criteo"),
    )
    .unwrap();
    let direct_zip_dir = tmp.path().join("direct_criteo");
    let zip_res =
        export_project_with_profile(&stored_proj, &direct_zip_dir, &rt, &custom_criteo).unwrap();
    assert_eq!(zip_res, direct_zip_dir.join("Review Sample.zip"));
    assert!(zip_res.is_file());

    // 2. Native Banner and Desktop app presets also round-trip losslessly through JSON!
    let banner_preset = resolve_builtin_publish_profile("Web Banner · Native", None)
        .unwrap()
        .unwrap();
    let banner_rt = import_profile_json(&export_profile_json(&banner_preset).unwrap()).unwrap();
    assert_eq!(
        banner_rt.effective_delivery_route(),
        PublishDeliveryRoute::NativeBanner
    );
    let banner_dir = tmp.path().join("native_banner_out");
    let banner_html = export_project_with_profile(&proj, &banner_dir, &rt, &banner_rt).unwrap();
    assert!(banner_html.is_file());
    assert!(!banner_dir.join("neoflash_web.js").exists());

    let desktop_preset = resolve_builtin_publish_profile("Desktop app", None)
        .unwrap()
        .unwrap();
    let desktop_rt = import_profile_json(&export_profile_json(&desktop_preset).unwrap()).unwrap();
    assert_eq!(
        desktop_rt.effective_delivery_route(),
        PublishDeliveryRoute::DesktopApp
    );
    let desktop_dir = tmp.path().join("desktop_out");
    let app_bundle = export_project_with_profile(&proj, &desktop_dir, &rt, &desktop_rt).unwrap();
    assert!(app_bundle.join("Contents/Info.plist").is_file());

    // 3. Control: ordinary HTML5 profile produces standard Canvas/WASM package.
    let std_html_dir = tmp.path().join("std_html_out");
    let std_index =
        export_project_with_profile(&proj, &std_html_dir, &rt, &PublishProfile::default()).unwrap();
    assert_eq!(std_index, std_html_dir.join("index.html"));
    assert!(std_html_dir.join("bundle.js").is_file());
    assert!(std_html_dir.join("runtime.js").is_file());
}

#[test]
fn io10_uncompressed_xfl_refuses_unrelated_or_modified_dirs_and_allows_owned_reexport() {
    let tmp = TempDirGuard::new("io10");
    let proj = make_two_frame_project();

    // 1. Unrelated existing directory with user notes & nested source is preserved byte-for-byte.
    let user_dir = tmp.path().join("user_workspace");
    fs::create_dir_all(user_dir.join("src")).unwrap();
    fs::write(user_dir.join("notes.md"), b"important design notes").unwrap();
    fs::write(user_dir.join("src/main.rs"), b"fn main() {}\n").unwrap();

    let err = export_fla_with_profile(
        &proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &user_dir,
    )
    .expect_err("must refuse replacing unrelated directory");
    assert!(matches!(err, ExportError::Destination(_)), "got: {err:?}");
    assert_eq!(
        fs::read(user_dir.join("notes.md")).unwrap(),
        b"important design notes"
    );
    assert_eq!(
        fs::read(user_dir.join("src/main.rs")).unwrap(),
        b"fn main() {}\n"
    );

    // 2. Empty directory (with `.DS_Store`) is accepted, writes `.neoflash-xfl.json`, and
    //    supports clean same-project re-export.
    let xfl_dir = tmp.path().join("owned_doc.xfl");
    fs::create_dir_all(&xfl_dir).unwrap();
    fs::write(xfl_dir.join(".DS_Store"), b"finder").unwrap();

    export_fla_with_profile(
        &proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .expect("export into empty directory");
    assert!(xfl_dir.join("DOMDocument.xml").is_file());
    assert!(xfl_dir.join(XFL_EXPORT_MANIFEST_FILENAME).is_file());
    preflight_xfl_output_dir(&xfl_dir).expect("owned XFL dir passes preflight");

    let mut updated_proj = proj.clone();
    updated_proj.width = 640;
    export_fla_with_profile(
        &updated_proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .expect("re-export over NeoFlash-owned XFL directory");

    // 3. Adding a foreign user note inside an owned XFL directory blocks destructive replacement!
    fs::write(xfl_dir.join("artist_todo.txt"), b"do not delete").unwrap();
    let blocked = export_fla_with_profile(
        &proj,
        FlaTargetProfile::UncompressedXfl,
        &FlaExportOptions::default(),
        &xfl_dir,
    )
    .expect_err("foreign file inside XFL folder must block replacement");
    assert!(matches!(blocked, ExportError::Destination(_)));
    assert_eq!(
        fs::read(xfl_dir.join("artist_todo.txt")).unwrap(),
        b"do not delete"
    );
}

#[test]
fn io05_atlas_multipage_rollback_preserves_existing_pages_and_metadata_on_mid_batch_failure() {
    let tmp = TempDirGuard::new("io05");
    let proj = make_two_frame_project();
    let opts = AtlasOptions {
        format: AtlasFormat::JsonHash,
        image_format: AtlasImageFormat::Png,
        trim: false,
        max_width: proj.width + 8,
        max_height: proj.height + 8,
        multi_page: true,
        deduplicate: false,
        ..AtlasOptions::default()
    };

    let rep = export_project_atlas(&proj, tmp.path().join("atlas.json"), &opts).unwrap();
    assert_eq!(rep.page_paths.len(), 2);
    let page1_orig = fs::read(&rep.page_paths[0]).unwrap();
    let meta_orig = fs::read(&rep.metadata_path).unwrap();

    // Force failure on page 2 by turning `atlas_2.png` into a directory: page 1 and `atlas.json`
    // must NOT be overwritten!
    fs::remove_file(&rep.page_paths[1]).unwrap();
    fs::create_dir_all(&rep.page_paths[1]).unwrap();
    let mut updated = proj.clone();
    updated.background = [255, 0, 128, 255];
    assert!(export_project_atlas(&updated, tmp.path().join("atlas.json"), &opts).is_err());
    assert_eq!(fs::read(&rep.page_paths[0]).unwrap(), page1_orig);
    assert_eq!(fs::read(&rep.metadata_path).unwrap(), meta_orig);
}

#[test]
fn io32_fla_and_xfl_preserve_frame_script_layer_ownership_and_leave_unrelated_tweens_intact() {
    use neoflash_core::{
        Easing, FrameScript, InstancePlayback, Keyframe, Layer, LayerProperties, Script,
        ScriptLanguage, Symbol, SymbolKind, Timeline, TweenKind, evaluate_scene,
    };

    let tmp = TempDirGuard::new("io32");
    let mut proj = Project::blank();
    proj.width = 200;
    proj.height = 100;
    proj.fps = 24;
    proj.symbols.push(Symbol {
        id: "mover-sym".into(),
        name: "MoverSym".into(),
        folder: String::new(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![Layer {
                id: "ms-l".into(),
                name: "L".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "ms-rect".into(),
                        kind: ElementKind::Rectangle {
                            width: 20.0,
                            height: 20.0,
                            fill: [200, 50, 50, 255],
                            stroke: [0; 4],
                            stroke_width: 0.0,
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: LayerProperties::default(),
            }],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
        class_name: None,
        linkage_id: None,
    });
    let root_id = proj.root.clone();
    {
        let root = proj.symbol_mut(&root_id).unwrap();
        root.timeline.frame_count = 5;
        // Layer 0 (bottom): Actions layer spanning all 5 frames
        let actions_layer = Layer {
            id: "layer-actions".into(),
            name: "Actions".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        };
        // Layer 1 (middle): Classic tween from x=0 to x=40 across frames 0..=4 (so frame 2 has x=20!)
        let tween_layer = Layer {
            id: "layer-tween".into(),
            name: "MotionBox".into(),
            visible: true,
            locked: false,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    tween: Some(Easing::Linear),
                    tween_kind: TweenKind::Classic,
                    elements: vec![Element {
                        id: "tween-box".into(),
                        name: "mover".into(),
                        transform: Transform {
                            x: 0.0,
                            y: 10.0,
                            ..Transform::default()
                        },
                        kind: ElementKind::Instance {
                            symbol_id: "mover-sym".into(),
                            playback: InstancePlayback::SingleFrame(0),
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                },
                Keyframe {
                    frame: 4,
                    elements: vec![Element {
                        id: "tween-box".into(),
                        name: "mover".into(),
                        transform: Transform {
                            x: 40.0,
                            y: 10.0,
                            ..Transform::default()
                        },
                        kind: ElementKind::Instance {
                            symbol_id: "mover-sym".into(),
                            playback: InstancePlayback::SingleFrame(0),
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                },
            ],
            properties: LayerProperties::default(),
        };
        // Layer 2 (topmost drawable): short layer ending at frame 2 (`end_frame = Some(2)`)
        let short_top = Layer {
            id: "layer-short".into(),
            name: "ShortOverlay".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                elements: vec![Element {
                    id: "top-dot".into(),
                    kind: ElementKind::Rectangle {
                        width: 8.0,
                        height: 8.0,
                        fill: [40, 200, 80, 255],
                        stroke: [0; 4],
                        stroke_width: 0.0,
                    },
                    ..Element::default()
                }],
                ..Keyframe::default()
            }],
            properties: LayerProperties {
                end_frame: Some(2),
                ..LayerProperties::default()
            },
        };
        root.timeline.layers = vec![actions_layer, tween_layer, short_top];
        root.timeline.scripts = vec![
            FrameScript {
                layer: Some("layer-actions".into()),
                frame: 2,
                script: Script {
                    language: ScriptLanguage::ActionScript2,
                    source: "trace('mid_tween_2');".into(),
                },
            },
            FrameScript {
                layer: None,
                frame: 3,
                script: Script {
                    language: ScriptLanguage::ActionScript2,
                    source: "trace('after_short_top_3');".into(),
                },
            },
        ];
    }
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    for (tag, profile, ext) in [
        ("cs6", FlaTargetProfile::FlashCS6, "fla"),
        ("flash8", FlaTargetProfile::LegacyFlash8, "fla"),
    ] {
        let out_path = tmp.path().join(format!("{tag}.{ext}"));
        export_fla_with_profile(&proj, profile, &FlaExportOptions::default(), &out_path)
            .unwrap_or_else(|e| panic!("{tag} export failed: {e}"));
        let reopened = neoflash_import::import_project(&out_path)
            .unwrap_or_else(|e| panic!("{tag} reopen failed: {e}"));
        let r_root = reopened.symbol(&reopened.root).unwrap();
        assert!(
            r_root
                .timeline
                .scripts
                .iter()
                .any(|s| s.frame == 2 && s.script.source.contains("mid_tween_2")),
            "{tag}: missing frame 2 script: {:?}",
            r_root.timeline.scripts
        );
        assert!(
            r_root
                .timeline
                .scripts
                .iter()
                .any(|s| s.frame == 3 && s.script.source.contains("after_short_top_3")),
            "{tag}: missing frame 3 script beyond short upper layer: {:?}",
            r_root.timeline.scripts
        );

        let r_motion = r_root
            .timeline
            .layers
            .iter()
            .find(|l| l.name == "MotionBox")
            .expect("MotionBox layer preserved");
        let motion_kf_frames: Vec<u32> = r_motion.keyframes.iter().map(|kf| kf.frame).collect();
        assert_eq!(
            motion_kf_frames,
            vec![0, 4],
            "{tag}: MotionBox tween span must not be split by scripts on other layers"
        );

        let scene_f2 = evaluate_scene(&reopened, &reopened.root, 2, false, true);
        assert_eq!(
            scene_f2.draws.len(),
            1,
            "{tag}: ShortOverlay ended at frame 2 so only mover should draw at frame 2"
        );
        let mover_x = scene_f2.draws[0].item.transform[4];
        assert!(
            (mover_x - 20.0).abs() <= 1.0,
            "{tag}: expected tween pose x=20 at frame 2, got {mover_x}"
        );
    }
}

#[test]
fn io33_flash8_bakes_custom_cubic_bezier_and_ease_in_out_classic_tweens() {
    use neoflash_core::{
        Easing, Keyframe, Symbol, SymbolKind, Timeline, TweenKind, evaluate_scene,
    };
    use neoflash_export::{FlaExportOptions, FlaFeatureDisposition, preflight_fla_export};

    let tmp = TempDirGuard::new("io33");
    let mut proj = Project::blank();
    proj.width = 200;
    proj.height = 100;
    proj.symbols.push(Symbol {
        id: "box-sym".into(),
        name: "BoxSym".into(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![neoflash_core::Layer {
                id: "box-l".into(),
                name: "L".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "box-shape".into(),
                        kind: ElementKind::Rectangle {
                            width: 16.0,
                            height: 16.0,
                            fill: [240, 80, 40, 255],
                            stroke: [0; 4],
                            stroke_width: 0.0,
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: Default::default(),
            }],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
        linkage_id: None,
        class_name: None,
        folder: String::new(),
    });
    let root_id = proj.root.clone();
    {
        let root = proj.symbol_mut(&root_id).unwrap();
        root.timeline.frame_count = 5;
        root.timeline.layers[0].keyframes = vec![
            Keyframe {
                frame: 0,
                tween: Some(Easing::CubicBezier {
                    x1: 0.1,
                    y1: 0.9,
                    x2: 0.2,
                    y2: 1.0,
                }),
                tween_kind: TweenKind::Classic,
                elements: vec![Element {
                    id: "inst-1".into(),
                    name: "box".into(),
                    transform: Transform {
                        x: 0.0,
                        y: 20.0,
                        ..Transform::default()
                    },
                    kind: ElementKind::Instance {
                        symbol_id: "box-sym".into(),
                        playback: neoflash_core::InstancePlayback::Loop,
                    },
                    ..Element::default()
                }],
                ..Keyframe::default()
            },
            Keyframe {
                frame: 4,
                elements: vec![Element {
                    id: "inst-1".into(),
                    name: "box".into(),
                    transform: Transform {
                        x: 100.0,
                        y: 20.0,
                        ..Transform::default()
                    },
                    kind: ElementKind::Instance {
                        symbol_id: "box-sym".into(),
                        playback: neoflash_core::InstancePlayback::Loop,
                    },
                    ..Element::default()
                }],
                ..Keyframe::default()
            },
        ];
    }
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    let opts = FlaExportOptions::default();
    let rep = preflight_fla_export(&proj, FlaTargetProfile::LegacyFlash8);
    assert!(
        rep.items
            .iter()
            .any(|i| i.code == "classic_tween" && i.disposition == FlaFeatureDisposition::Baked),
        "expected classic_tween Baked disposition: {:?}",
        rep.items
    );

    let out_fla = tmp.path().join("baked_bezier.fla");
    export_fla_with_profile(&proj, FlaTargetProfile::LegacyFlash8, &opts, &out_fla).unwrap();
    let reopened = neoflash_import::import_project(&out_fla).unwrap();

    for f in 0..5u32 {
        let orig_x = evaluate_scene(&proj, &proj.root, f, false, true).draws[0]
            .item
            .transform[4];
        let re_x = evaluate_scene(&reopened, &reopened.root, f, false, true).draws[0]
            .item
            .transform[4];
        assert!(
            (orig_x - re_x).abs() <= 0.5,
            "frame {f}: expected baked x ≈ {orig_x}, got {re_x}"
        );
    }
}

#[test]
fn io34_flash8_preserves_unstyled_gaps_suffixes_and_utf16_boundaries_around_format_runs() {
    use neoflash_core::{AuthoredTextFieldOptions, TextFormat, TextFormatRun};

    let tmp = TempDirGuard::new("io34");
    let mut proj = Project::blank();
    let base_fmt = TextFormat {
        font: "Arial".into(),
        size: 16.0,
        color: 0x112233,
        bold: false,
        ..TextFormat::default()
    };
    let bold_fmt = TextFormat {
        bold: true,
        color: 0xCC0000,
        ..base_fmt.clone()
    };
    let mut fmt1 = base_fmt.clone();
    fmt1.set_field_options(Some(AuthoredTextFieldOptions {
        selectable: false,
        format_runs: vec![TextFormatRun {
            start: 1,
            end: 3,
            format: bold_fmt.clone(),
        }],
        ..AuthoredTextFieldOptions::default()
    }));

    // Second field with astral emoji "Hi 🎯 ok" (`"🎯"` = UTF-16 units 3..5) and styled `[3..5]`.
    let mut fmt2 = base_fmt.clone();
    fmt2.set_field_options(Some(AuthoredTextFieldOptions {
        selectable: false,
        format_runs: vec![TextFormatRun {
            start: 3,
            end: 5,
            format: bold_fmt,
        }],
        ..AuthoredTextFieldOptions::default()
    }));

    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "txt-abcd".into(),
            kind: ElementKind::TextBox {
                text: "ABCD".into(),
                width: 120.0,
                height: 30.0,
                format: fmt1,
                word_wrap: false,
                multiline: false,
            },
            ..Element::default()
        },
        Element {
            id: "txt-emoji".into(),
            transform: Transform {
                y: 40.0,
                ..Transform::default()
            },
            kind: ElementKind::TextBox {
                text: "Hi \u{1F3AF} ok".into(),
                width: 140.0,
                height: 30.0,
                format: fmt2,
                word_wrap: false,
                multiline: false,
            },
            ..Element::default()
        },
    ];
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    let out_fla = tmp.path().join("runs_gaps.fla");
    export_fla_with_profile(
        &proj,
        FlaTargetProfile::LegacyFlash8,
        &FlaExportOptions::default(),
        &out_fla,
    )
    .unwrap();
    let reopened = neoflash_import::import_project(&out_fla).unwrap();
    let texts: Vec<String> = reopened.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .filter_map(|e| match &e.kind {
            ElementKind::TextBox { text, .. } | ElementKind::Text { text, .. } => {
                Some(text.clone())
            }
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t == "ABCD"),
        "expected full 'ABCD' preserved across unstyled prefix/suffix, got {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t == "Hi \u{1F3AF} ok"),
        "expected full 'Hi 🎯 ok' preserved across UTF-16 surrogate pair, got {texts:?}"
    );
}

#[test]
fn io35_flash8_preserves_interleaved_shape_and_symbol_instance_stacking_order() {
    use neoflash_core::{Keyframe, Layer, Symbol, SymbolKind, Timeline};
    use neoflash_export::render_project_frame_rgba;

    let tmp = TempDirGuard::new("io35");
    let mut proj = Project::blank();
    proj.width = 64;
    proj.height = 64;
    proj.symbols.push(Symbol {
        id: "blue-sym".into(),
        name: "BlueSym".into(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![Layer {
                id: "bs-l".into(),
                name: "L".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "blue-rect".into(),
                        kind: ElementKind::Rectangle {
                            width: 48.0,
                            height: 48.0,
                            fill: [20, 60, 220, 255],
                            stroke: [0; 4],
                            stroke_width: 0.0,
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: Default::default(),
            }],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
        linkage_id: None,
        class_name: None,
        folder: String::new(),
    });

    // Painter order at overlapping center `(24, 24)`:
    //   0: orange raw shape `(0..64, 0..64)` `[240, 130, 20, 255]`
    //   1: blue symbol instance `(8..56, 8..56)` `[20, 60, 220, 255]`
    //   2: green raw shape `(16..48, 16..48)` `[30, 200, 70, 255]`
    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "orange-bottom".into(),
            kind: ElementKind::Rectangle {
                width: 64.0,
                height: 64.0,
                fill: [240, 130, 20, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        },
        Element {
            id: "blue-mid-inst".into(),
            transform: Transform {
                x: 8.0,
                y: 8.0,
                ..Transform::default()
            },
            kind: ElementKind::Instance {
                symbol_id: "blue-sym".into(),
                playback: neoflash_core::InstancePlayback::SingleFrame(0),
            },
            ..Element::default()
        },
        Element {
            id: "green-top".into(),
            transform: Transform {
                x: 16.0,
                y: 16.0,
                ..Transform::default()
            },
            kind: ElementKind::Rectangle {
                width: 32.0,
                height: 32.0,
                fill: [30, 200, 70, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        },
    ];
    proj.validate().unwrap();

    let out_fla = tmp.path().join("z_order.fla");
    export_fla_with_profile(
        &proj,
        FlaTargetProfile::LegacyFlash8,
        &FlaExportOptions::default(),
        &out_fla,
    )
    .unwrap();
    let reopened = neoflash_import::import_project(&out_fla).unwrap();
    let rgba = render_project_frame_rgba(&reopened, None, 0, 64, 64, false, false).unwrap();
    let px = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 64 + x) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    };
    // Outer ring `(4, 4)` = orange, middle ring `(12, 12)` = blue, center `(32, 32)` = green!
    assert_eq!(px(4, 4), [240, 130, 20, 255], "outer pixel must be orange");
    assert_eq!(
        px(12, 12),
        [20, 60, 220, 255],
        "middle pixel must be blue instance above orange shape"
    );
    assert_eq!(
        px(32, 32),
        [30, 200, 70, 255],
        "center pixel must be green shape above blue instance"
    );
}

#[test]
fn io36_and_io37_swf_synchronizes_graphic_modes_and_restarts_replaced_movieclips() {
    use neoflash_core::{InstancePlayback, Keyframe, Layer, Symbol, SymbolKind, Timeline};
    use neoflash_export::{
        SwfPublishOptions, SwfPublishProfile, play_swf_bytes, publish_swf_bytes,
    };

    // Build a 4-frame nested Graphic (`gx = 0, 30, 60, 90`) and 4-frame nested MovieClip (`mx = 0, 30, 60, 90`).
    let make_stepping_symbol = |id: &str, name: &str, kind: SymbolKind| -> Symbol {
        Symbol {
            id: id.into(),
            name: name.into(),
            kind,
            timeline: Timeline {
                frame_count: 4,
                layers: vec![Layer {
                    id: format!("{id}-l"),
                    name: "L".into(),
                    visible: true,
                    locked: false,
                    keyframes: (0..4u32)
                        .map(|f| Keyframe {
                            frame: f,
                            elements: vec![Element {
                                id: format!("{id}-dot"),
                                name: "dot".into(),
                                transform: Transform {
                                    x: f64::from(f * 30),
                                    ..Transform::default()
                                },
                                kind: ElementKind::Rectangle {
                                    width: 10.0,
                                    height: 10.0,
                                    fill: [220, 40, 40, 255],
                                    stroke: [0; 4],
                                    stroke_width: 0.0,
                                },
                                ..Element::default()
                            }],
                            ..Keyframe::default()
                        })
                        .collect(),
                    properties: Default::default(),
                }],
                scripts: Vec::new(),
                guides: Vec::new(),
            },
            linkage_id: None,
            class_name: None,
            folder: String::new(),
        }
    };

    let mut proj = Project::blank();
    proj.width = 200;
    proj.height = 100;
    proj.symbols.push(make_stepping_symbol(
        "sym-graphic",
        "StepGraphic",
        SymbolKind::Graphic,
    ));
    proj.symbols.push(make_stepping_symbol(
        "sym-mc",
        "StepMc",
        SymbolKind::MovieClip,
    ));
    let root_id = proj.root.clone();
    {
        let root = proj.symbol_mut(&root_id).unwrap();
        root.timeline.frame_count = 4;
        root.timeline.layers = vec![
            // Layer 0: Graphic `SingleFrame(1)` -> child x must stay 30 across all 4 frames!
            Layer {
                id: "l-single".into(),
                name: "Single".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "g-single".into(),
                        name: "g_single".into(),
                        kind: ElementKind::Instance {
                            symbol_id: "sym-graphic".into(),
                            playback: InstancePlayback::SingleFrame(1),
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: Default::default(),
            },
            // Layer 1: Graphic `PlayOnceFrom(2)` -> child x = [60, 90, 90, 90]!
            Layer {
                id: "l-once".into(),
                name: "Once".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "g-once".into(),
                        name: "g_once".into(),
                        kind: ElementKind::Instance {
                            symbol_id: "sym-graphic".into(),
                            playback: InstancePlayback::PlayOnceFrom(2),
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: Default::default(),
            },
            // Layer 2: Graphic `LoopFrom(2)` -> child x = [60, 90, 0, 30]!
            Layer {
                id: "l-loop".into(),
                name: "Loop".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "g-loop".into(),
                        name: "g_loop".into(),
                        kind: ElementKind::Instance {
                            symbol_id: "sym-graphic".into(),
                            playback: InstancePlayback::LoopFrom(2),
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: Default::default(),
            },
            // Layer 3 (IO-37): MovieClip replaced on frame 2 by a NEW `Element.id` ("mc-b") at the
            // exact same depth, symbol, transform, and name -> child must restart at 0 on frame 2!
            Layer {
                id: "l-mc-replace".into(),
                name: "McReplace".into(),
                visible: true,
                locked: false,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        elements: vec![Element {
                            id: "mc-a".into(),
                            name: "runner".into(),
                            kind: ElementKind::Instance {
                                symbol_id: "sym-mc".into(),
                                playback: InstancePlayback::Independent,
                            },
                            ..Element::default()
                        }],
                        ..Keyframe::default()
                    },
                    Keyframe {
                        frame: 2,
                        elements: vec![Element {
                            id: "mc-b".into(),
                            name: "runner".into(),
                            kind: ElementKind::Instance {
                                symbol_id: "sym-mc".into(),
                                playback: InstancePlayback::Independent,
                            },
                            ..Element::default()
                        }],
                        ..Keyframe::default()
                    },
                ],
                properties: Default::default(),
            },
            // Layer 4: Continuous MovieClip keeping same `Element.id` ("mc-cont") across keyframe 2
            // -> child continues uninterrupted `[0, 30, 60, 90]`!
            Layer {
                id: "l-mc-cont".into(),
                name: "McCont".into(),
                visible: true,
                locked: false,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        elements: vec![Element {
                            id: "mc-cont".into(),
                            name: "steady".into(),
                            kind: ElementKind::Instance {
                                symbol_id: "sym-mc".into(),
                                playback: InstancePlayback::Independent,
                            },
                            ..Element::default()
                        }],
                        ..Keyframe::default()
                    },
                    Keyframe {
                        frame: 2,
                        elements: vec![Element {
                            id: "mc-cont".into(),
                            name: "steady".into(),
                            transform: Transform {
                                y: 20.0,
                                ..Transform::default()
                            },
                            kind: ElementKind::Instance {
                                symbol_id: "sym-mc".into(),
                                playback: InstancePlayback::Independent,
                            },
                            ..Element::default()
                        }],
                        ..Keyframe::default()
                    },
                ],
                properties: Default::default(),
            },
        ];
    }
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    let opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    let (swf_bytes, _rep) = publish_swf_bytes(&proj, &opts).unwrap();
    let played = play_swf_bytes(&swf_bytes, 4).unwrap();
    assert_eq!(played.frames_executed.len(), 4);

    let child_x_of = |frame_idx: usize, parent_name: &str| -> f64 {
        let entry = played.frames_executed[frame_idx]
            .display_list
            .iter()
            .find(|d| d.name == parent_name)
            .unwrap_or_else(|| panic!("missing {parent_name} on frame {frame_idx}"));
        entry.children[0].x
    };

    let single_xs: Vec<i32> = (0..4)
        .map(|f| child_x_of(f, "g_single").round() as i32)
        .collect();
    let once_xs: Vec<i32> = (0..4)
        .map(|f| child_x_of(f, "g_once").round() as i32)
        .collect();
    let loop_xs: Vec<i32> = (0..4)
        .map(|f| child_x_of(f, "g_loop").round() as i32)
        .collect();
    let replace_xs: Vec<i32> = (0..4)
        .map(|f| child_x_of(f, "runner").round() as i32)
        .collect();
    let steady_xs: Vec<i32> = (0..4)
        .map(|f| child_x_of(f, "steady").round() as i32)
        .collect();

    assert_eq!(single_xs, vec![30, 30, 30, 30]);
    assert_eq!(once_xs, vec![60, 90, 90, 90]);
    assert_eq!(loop_xs, vec![60, 90, 0, 30]);
    assert_eq!(replace_xs, vec![0, 30, 0, 30]);
    assert_eq!(steady_xs, vec![0, 30, 60, 90]);
}

#[test]
fn io38_and_io39_swf_lzma_version_guard_and_unicode_source_paths() {
    use neoflash_core::{ScriptLanguage, SourceUnit};
    use neoflash_export::{
        FlaCompatibilityStatus, SwfCompression, SwfPublishOptions, SwfPublishProfile,
        preflight_swf_publish, publish_swf_bytes,
    };

    let mut proj = Project::blank();
    proj.script_language = Some(ScriptLanguage::ActionScript3);
    // IO-39: SourceUnit path without `.as` where `bytes.len() - 3` falls inside 2-byte UTF-8 `'д'`!
    proj.sources.push(SourceUnit {
        id: "src-cyr-bare".into(),
        path: "scripts/Кадр".into(),
        language: ScriptLanguage::ActionScript3,
        source: "package { public class HelperA { public static var v:int = 7; } }\n".into(),
    });
    proj.sources.push(SourceUnit {
        id: "src-cyr-ext".into(),
        path: "scripts/КадрДва.as".into(),
        language: ScriptLanguage::ActionScript3,
        source: "package { public class HelperB { public static var w:int = 9; } }\n".into(),
    });
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    // IO-39: Preflight and SWF export succeed cleanly without UTF-8 slicing panic.
    let cws_opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer10Avm2);
    let cws_rep = preflight_swf_publish(&proj, &cws_opts);
    assert!(cws_rep.can_export(), "{:?}", cws_rep.items);
    let (cws_bytes, _) = publish_swf_bytes(&proj, &cws_opts).unwrap();
    assert_eq!(&cws_bytes[..4], b"CWS\x0a");

    // IO-38: LZMA (`ZWS`) rejected on Flash Player 8, 9, and 10 (`swf_version < 13`), never mutating header!
    for profile in [
        SwfPublishProfile::FlashPlayer8Avm1,
        SwfPublishProfile::FlashPlayer9Avm2,
        SwfPublishProfile::FlashPlayer10Avm2,
    ] {
        let bad_lzma = SwfPublishOptions {
            profile,
            compression: SwfCompression::LzmaZws,
            ..SwfPublishOptions::for_profile(profile)
        };
        let pre = preflight_swf_publish(&Project::blank(), &bad_lzma);
        assert!(!pre.can_export());
        assert!(pre.items.iter().any(|i| {
            i.code == "swf_lzma_version_mismatch"
                && i.disposition == FlaCompatibilityStatus::Blocking
        }));
        assert!(publish_swf_bytes(&Project::blank(), &bad_lzma).is_err());
    }

    // Explicit `swf_version_override: Some(13)` with `LzmaZws` succeeds and writes exact `ZWS\x0d` header!
    let valid_lzma = SwfPublishOptions {
        profile: SwfPublishProfile::FlashPlayer10Avm2,
        compression: SwfCompression::LzmaZws,
        swf_version_override: Some(13),
        ..SwfPublishOptions::default()
    };
    let (zws_bytes, _) = publish_swf_bytes(&proj, &valid_lzma).unwrap();
    assert_eq!(&zws_bytes[..4], b"ZWS\x0d");
}

#[test]
fn io40_avm1_preserves_left_to_right_evaluation_order_for_calls_methods_new_and_arrays() {
    use neoflash_core::{FrameScript, Script, ScriptLanguage};
    use neoflash_export::{
        SwfPublishOptions, SwfPublishProfile, play_swf_bytes, publish_swf_bytes,
    };

    let mut proj = Project::blank();
    proj.script_language = Some(ScriptLanguage::ActionScript2);
    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id)
        .unwrap()
        .timeline
        .scripts
        .push(FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: r#"
                var log = "";
                function step(tag, val) {
                    if (log != "") { log = log + ","; }
                    log = log + tag;
                    return val;
                }
                function join3(a, b, c) {
                    return a + "-" + b + "-" + c;
                }
                var arr = [step("a1", 10), step("a2", 20), step("a3", 30)];
                trace("arr=" + arr[0] + ":" + arr[1] + ":" + arr[2] + " log=" + log);

                log = "";
                var r = join3(step("c1", "X"), step("c2", "Y"), step("c3", "Z"));
                trace("call=" + r + " log=" + log);

                log = "";
                var obj = {
                    m: function(x, y) { return x + "/" + y; }
                };
                function getObj() {
                    step("recv", 0);
                    return obj;
                }
                var mr = getObj().m(step("m1", "L"), step("m2", "R"));
                trace("method=" + mr + " log=" + log);

                log = "";
                function Box(p, q) {
                    this.pair = p + "+" + q;
                }
                var inst = new Box(step("n1", "P"), step("n2", "Q"));
                trace("new=" + inst.pair + " log=" + log);
            "#
                .into(),
            },
        });
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    let opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    let (swf_bytes, _) = publish_swf_bytes(&proj, &opts).unwrap();
    let played = play_swf_bytes(&swf_bytes, 1).unwrap();
    assert_eq!(
        played.trace_output,
        vec![
            "arr=10:20:30 log=a1,a2,a3",
            "call=X-Y-Z log=c1,c2,c3",
            "method=L/R log=recv,m1,m2",
            "new=P+Q log=n1,n2",
        ]
    );
}

#[test]
fn io41_and_io56_avm2_coercions_and_shared_project_preflight_graph() {
    use neoflash_core::{FrameScript, Script, ScriptLanguage, SourceUnit};
    use neoflash_export::{
        SwfPublishOptions, SwfPublishProfile, play_swf_bytes, preflight_swf_publish,
        publish_swf_bytes,
    };

    let mut proj = Project::blank();
    proj.script_language = Some(ScriptLanguage::ActionScript3);
    proj.sources.push(SourceUnit {
        id: "typed-cls".into(),
        path: "pkg/TypedCounter.as".into(),
        language: ScriptLanguage::ActionScript3,
        source: r#"
            package pkg {
                public class TypedCounter {
                    public static var sCount:int = 9.9;
                    public var count:int = 3.8;
                    public var mask:uint = -1;
                    public var flag:Boolean = Boolean(2);

                    public function TypedCounter(seed:int = 4.7) {
                        this.count = this.count + seed;
                    }

                    public function addTruncated(delta:int):int {
                        this.count = this.count + delta;
                        return this.count + 0.9;
                    }
                }
            }
        "#
        .into(),
    });
    // Add 24 extra independent classes to exercise O(N) shared preflight + export (`IO-56`).
    for idx in 0..24 {
        proj.sources.push(SourceUnit {
            id: format!("extra-{idx}"),
            path: format!("pkg/Extra{idx}.as"),
            language: ScriptLanguage::ActionScript3,
            source: format!(
                "package pkg {{ public class Extra{idx} {{ public static var k:int = {idx}.7; }} }}\n"
            ),
        });
    }

    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id).unwrap().timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: r#"
                import pkg.TypedCounter;
                var localInt:int = 3.8;
                var localUint:uint = -1;
                localInt = -2.9;
                var tc:TypedCounter = new TypedCounter();
                var ret:int = tc.addTruncated(1.9);
                trace("li=" + localInt + " lu=" + localUint + " sc=" + TypedCounter.sCount + " c=" + tc.count + " m=" + tc.mask + " r=" + ret);
            "#
            .into(),
        },
    });
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    let opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer10Avm2);
    let pre = preflight_swf_publish(&proj, &opts);
    assert!(pre.can_export(), "{:?}", pre.items);

    let (swf_bytes, _) = publish_swf_bytes(&proj, &opts).unwrap();
    let played = play_swf_bytes(&swf_bytes, 1).unwrap();
    assert_eq!(
        played.trace_output,
        vec!["li=-2 lu=4294967295 sc=9 c=8 m=4294967295 r=8"]
    );

    // IO-56: Verify duplicate class and source-located compile diagnostics still trigger accurately.
    let mut dup_proj = proj.clone();
    dup_proj.sources.push(SourceUnit {
        id: "dup-cls".into(),
        path: "pkg/Duplicate.as".into(),
        language: ScriptLanguage::ActionScript3,
        source: "package pkg { public class Extra0 {} }\n".into(),
    });
    let dup_pre = preflight_swf_publish(&dup_proj, &opts);
    assert!(
        dup_pre
            .items
            .iter()
            .any(|i| i.code == "swf_duplicate_as3_class"),
        "expected duplicate AS3 class diagnostic: {:?}",
        dup_pre.items
    );
}

#[test]
fn io54_font_outlines_preserves_interactive_fields_and_emits_multicolor_decorated_static_paths() {
    use neoflash_core::{AuthoredTextFieldOptions, TextFieldType, TextFormat, TextFormatRun};
    use neoflash_export::{FontExportPolicy, apply_font_policy};

    let mut proj = Project::blank();
    let inter_path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../neoflash-ui/assets/fonts/Inter-Regular.ttf");
    let inter = fs::read(inter_path).expect("read Inter-Regular.ttf");
    proj.resources.push(
        ResourceUnit::from_bytes("inter-font", "fonts/Inter.ttf", "font/ttf", &inter).unwrap(),
    );

    // 1. Unnamed Input TextField ("Type here") -> MUST remain live `TextBox` with diagnostic!
    let mut input_fmt = TextFormat {
        font: "Inter".into(),
        size: 20.0,
        ..TextFormat::default()
    };
    input_fmt.set_field_options(Some(AuthoredTextFieldOptions {
        field_type: TextFieldType::Input,
        ..AuthoredTextFieldOptions::default()
    }));

    // 2. Unnamed selectable Dynamic TextField -> MUST remain live `TextBox` with diagnostic!
    let mut sel_dyn_fmt = TextFormat {
        font: "Inter".into(),
        size: 18.0,
        ..TextFormat::default()
    };
    sel_dyn_fmt.set_field_options(Some(AuthoredTextFieldOptions {
        field_type: TextFieldType::Dynamic,
        selectable: true,
        ..AuthoredTextFieldOptions::default()
    }));

    // 3. Static non-selectable two-color rich TextBox ("AB": red 'A' + blue 'B', with yellow background & green border)
    let mut rich_fmt = TextFormat {
        font: "Inter".into(),
        color: 0xFF0000,
        size: 20.0,
        underline: true,
        ..TextFormat::default()
    };
    let blue_fmt = TextFormat {
        color: 0x0000FF,
        ..rich_fmt.clone()
    };
    rich_fmt.set_field_options(Some(AuthoredTextFieldOptions {
        selectable: false,
        background: true,
        background_color: 0xFFFF00,
        border: true,
        border_color: 0x00AA00,
        glyph_rotation: "90".into(),
        format_runs: vec![TextFormatRun {
            start: 1,
            end: 2,
            format: blue_fmt,
        }],
        ..AuthoredTextFieldOptions::default()
    }));

    let root_id = proj.root.clone();
    proj.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "unnamed-input".into(),
            kind: ElementKind::TextBox {
                text: "Type here".into(),
                width: 180.0,
                height: 40.0,
                format: input_fmt,
                word_wrap: false,
                multiline: false,
            },
            ..Element::default()
        },
        Element {
            id: "selectable-dyn".into(),
            kind: ElementKind::TextBox {
                text: "Copy me".into(),
                width: 180.0,
                height: 40.0,
                format: sel_dyn_fmt,
                word_wrap: false,
                multiline: false,
            },
            ..Element::default()
        },
        Element {
            id: "rich-static".into(),
            kind: ElementKind::TextBox {
                text: "AB".into(),
                width: 180.0,
                height: 48.0,
                format: rich_fmt,
                word_wrap: false,
                multiline: false,
            },
            ..Element::default()
        },
    ];
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    let bundle = apply_font_policy(&mut proj, FontExportPolicy::Outlines);
    assert_eq!(
        bundle.outlined_elements, 1,
        "only the static rich TextBox should be outlined"
    );
    assert!(
        bundle
            .outline_diagnostics
            .iter()
            .any(|d| d.contains("unnamed-input") && d.contains("Input TextField")),
        "expected Input preservation diagnostic, got {:?}",
        bundle.outline_diagnostics
    );
    assert!(
        bundle
            .outline_diagnostics
            .iter()
            .any(|d| d.contains("selectable-dyn") && d.contains("selectable Dynamic")),
        "expected selectable Dynamic diagnostic, got {:?}",
        bundle.outline_diagnostics
    );

    let elems = &proj.symbols[0].timeline.layers[0].keyframes[0].elements;
    assert!(matches!(elems[0].kind, ElementKind::TextBox { .. }));
    assert!(matches!(elems[1].kind, ElementKind::TextBox { .. }));

    let path_fills: Vec<[u8; 4]> = elems[2..]
        .iter()
        .filter_map(|e| match &e.kind {
            ElementKind::Path {
                fill,
                commands,
                stroke_width,
                ..
            } if !commands.is_empty() && *stroke_width == 0.0 => Some(*fill),
            _ => None,
        })
        .collect();
    assert!(
        path_fills.contains(&[255, 255, 0, 255]),
        "expected yellow background path: {path_fills:?}"
    );
    assert!(
        path_fills.contains(&[255, 0, 0, 255]),
        "expected red glyph run path: {path_fills:?}"
    );
    assert!(
        path_fills.contains(&[0, 0, 255, 255]),
        "expected blue glyph run path: {path_fills:?}"
    );
    assert!(
        elems[2..].iter().any(|e| matches!(
            e.kind,
            ElementKind::Path {
                stroke: [0, 170, 0, 255],
                stroke_width,
                ..
            } if stroke_width > 0.0
        )),
        "expected stroked green border path"
    );
}

#[test]
fn io55_mixed_hebrew_and_arabic_rtl_shaping_preserves_contextual_arabic_forms() {
    use neoflash_export::shape_opentype_line;
    use std::collections::BTreeMap;

    fn push_u16(b: &mut Vec<u8>, v: u16) {
        b.extend_from_slice(&v.to_be_bytes());
    }
    fn push_i16(b: &mut Vec<u8>, v: i16) {
        b.extend_from_slice(&v.to_be_bytes());
    }
    fn push_u32(b: &mut Vec<u8>, v: u32) {
        b.extend_from_slice(&v.to_be_bytes());
    }
    fn sfnt_sum(data: &[u8]) -> u32 {
        let mut sum = 0u32;
        let (chunks, rem) = data.as_chunks::<4>();
        for &c in chunks {
            sum = sum.wrapping_add(u32::from_be_bytes(c));
        }
        if !rem.is_empty() {
            let mut tail = [0u8; 4];
            tail[..rem.len()].copy_from_slice(rem);
            sum = sum.wrapping_add(u32::from_be_bytes(tail));
        }
        sum
    }
    fn single_subst_lookup(from_gid: u16, to_gid: u16) -> Vec<u8> {
        let mut lk = Vec::new();
        for v in [1u16, 0, 1, 8, 2, 8, 1, to_gid, 1, 1, from_gid] {
            push_u16(&mut lk, v);
        }
        lk
    }

    // Minimal valid OpenType SFNT with Latin, Hebrew (U+05D0..=U+05D2 -> 5..=7),
    // and Arabic Beh (U+0628 -> 8) + GSUB `init` -> 9, `medi` -> 10, `fina` -> 11.
    const NUM_GLYPHS: u16 = 12;
    let mut cmap_map = BTreeMap::<u16, u16>::new();
    cmap_map.insert(0x0020, 1);
    cmap_map.insert(b'A' as u16, 2);
    cmap_map.insert(b'B' as u16, 3);
    cmap_map.insert(0x05D0, 5);
    cmap_map.insert(0x05D1, 6);
    cmap_map.insert(0x05D2, 7);
    cmap_map.insert(0x0628, 8);

    let mut segs: Vec<(u16, u16, u16)> = Vec::new();
    for (&cp, &gid) in &cmap_map {
        segs.push((cp, cp, gid.wrapping_sub(cp)));
    }
    segs.push((0xFFFF, 0xFFFF, 1));
    let sc = segs.len() as u16;
    let es = 15u16.saturating_sub(sc.leading_zeros() as u16);
    let sr = 2 * (1u16 << es);
    let mut f4 = Vec::new();
    for v in [4u16, 16 + sc * 8, 0, sc * 2, sr, es, sc * 2 - sr] {
        push_u16(&mut f4, v);
    }
    for &(_, end, _) in &segs {
        push_u16(&mut f4, end);
    }
    push_u16(&mut f4, 0);
    for &(start, _, _) in &segs {
        push_u16(&mut f4, start);
    }
    for &(_, _, d) in &segs {
        push_u16(&mut f4, d);
    }
    for _ in &segs {
        push_u16(&mut f4, 0);
    }
    let mut cmap = Vec::new();
    push_u16(&mut cmap, 0);
    push_u16(&mut cmap, 2);
    push_u16(&mut cmap, 0);
    push_u16(&mut cmap, 3);
    push_u32(&mut cmap, 20);
    push_u16(&mut cmap, 3);
    push_u16(&mut cmap, 1);
    push_u32(&mut cmap, 20);
    cmap.extend_from_slice(&f4);

    // GSUB: scripts `DFLT`, `arab`, `hebr`, `latn`; features `fina`(0->lk2), `init`(1->lk0), `medi`(2->lk1)
    let mut sl = Vec::new();
    let scripts: [&[u8; 4]; 4] = [b"DFLT", b"arab", b"hebr", b"latn"];
    push_u16(&mut sl, 4);
    let so = (2 + 4 * 6) as u16;
    for t in scripts {
        sl.extend_from_slice(t);
        push_u16(&mut sl, so);
    }
    for v in [4u16, 0, 0, 0xFFFF, 3, 0, 1, 2] {
        push_u16(&mut sl, v);
    }
    let feats: [(&[u8; 4], u16); 3] = [(b"fina", 2), (b"init", 0), (b"medi", 1)];
    let mut fl = Vec::new();
    push_u16(&mut fl, 3);
    for (i, (t, _)) in feats.iter().enumerate() {
        fl.extend_from_slice(*t);
        push_u16(&mut fl, (2 + 3 * 6 + i * 6) as u16);
    }
    for &(_, lki) in &feats {
        for v in [0u16, 1, lki] {
            push_u16(&mut fl, v);
        }
    }
    let lks = [
        single_subst_lookup(8, 9),
        single_subst_lookup(8, 10),
        single_subst_lookup(8, 11),
    ];
    let mut ll = Vec::new();
    push_u16(&mut ll, 3);
    let mut ro = 2 + 3 * 2;
    for lk in &lks {
        push_u16(&mut ll, ro as u16);
        ro += lk.len();
    }
    for lk in &lks {
        ll.extend_from_slice(lk);
    }
    let mut gsub = Vec::new();
    push_u16(&mut gsub, 1);
    push_u16(&mut gsub, 0);
    push_u16(&mut gsub, 10);
    push_u16(&mut gsub, 10 + sl.len() as u16);
    push_u16(&mut gsub, 10 + (sl.len() + fl.len()) as u16);
    gsub.extend_from_slice(&sl);
    gsub.extend_from_slice(&fl);
    gsub.extend_from_slice(&ll);

    let mut gdef = Vec::new();
    for v in [1u16, 0, 12, 0, 0, 0, 2, 1, 1, NUM_GLYPHS - 1, 1] {
        push_u16(&mut gdef, v);
    }

    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    let mut hmtx = Vec::new();
    for g in 0..NUM_GLYPHS {
        push_u32(&mut loca, glyf.len() as u32);
        push_u16(&mut hmtx, 500);
        push_i16(&mut hmtx, 0);
        if g > 0 {
            push_i16(&mut glyf, 1);
            for v in [0i16, 0, 400, 700] {
                push_i16(&mut glyf, v);
            }
            push_u16(&mut glyf, 3);
            push_u16(&mut glyf, 0);
            glyf.extend_from_slice(&[1, 1, 1, 1]);
            for dx in [0i16, 0, 400, 0] {
                push_i16(&mut glyf, dx);
            }
            for dy in [0i16, 700, 0, -700] {
                push_i16(&mut glyf, dy);
            }
            while !glyf.len().is_multiple_of(4) {
                glyf.push(0);
            }
        }
    }
    push_u32(&mut loca, glyf.len() as u32);

    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[4..8].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[16..18].copy_from_slice(&0x000Bu16.to_be_bytes());
    head[18..20].copy_from_slice(&1000u16.to_be_bytes());
    head[50..52].copy_from_slice(&1i16.to_be_bytes());

    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[4..6].copy_from_slice(&800i16.to_be_bytes());
    hhea[6..8].copy_from_slice(&(-200i16).to_be_bytes());
    hhea[10..12].copy_from_slice(&500u16.to_be_bytes());
    hhea[34..36].copy_from_slice(&NUM_GLYPHS.to_be_bytes());

    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&NUM_GLYPHS.to_be_bytes());

    let mut post = vec![0u8; 32];
    post[0..4].copy_from_slice(&0x0003_0000u32.to_be_bytes());

    let mut tables = vec![
        (*b"GDEF", gdef),
        (*b"GSUB", gsub),
        (*b"cmap", cmap),
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"post", post),
    ];
    tables.sort_by_key(|(t, _)| *t);
    let tc = tables.len() as u16;
    let es2 = 15u16.saturating_sub(tc.leading_zeros() as u16);
    let sr2 = (1u16 << es2) * 16;
    let mut sfnt = Vec::new();
    push_u32(&mut sfnt, 0x0001_0000);
    for v in [tc, sr2, es2, tc * 16 - sr2] {
        push_u16(&mut sfnt, v);
    }
    let dir_pos = sfnt.len();
    sfnt.resize(dir_pos + (tc as usize) * 16, 0);
    let mut head_off = 0usize;
    for (i, (tag, data)) in tables.iter().enumerate() {
        let off = sfnt.len() as u32;
        let len = data.len() as u32;
        let sum = sfnt_sum(data);
        if tag == b"head" {
            head_off = off as usize;
        }
        let rec = dir_pos + i * 16;
        sfnt[rec..rec + 4].copy_from_slice(tag);
        sfnt[rec + 4..rec + 8].copy_from_slice(&sum.to_be_bytes());
        sfnt[rec + 8..rec + 12].copy_from_slice(&off.to_be_bytes());
        sfnt[rec + 12..rec + 16].copy_from_slice(&len.to_be_bytes());
        sfnt.extend_from_slice(data);
        while !sfnt.len().is_multiple_of(4) {
            sfnt.push(0);
        }
    }
    let adj = 0xB1B0_AFBAu32.wrapping_sub(sfnt_sum(&sfnt));
    sfnt[head_off + 8..head_off + 12].copy_from_slice(&adj.to_be_bytes());

    // Pure Arabic `"ببب"` -> visual `[fina=11, medi=10, init=9]`.
    let pure_arab: Vec<u16> = shape_opentype_line(&sfnt, 0, "ببب", 24.0, true, 0.0)
        .unwrap()
        .into_iter()
        .map(|g| g.glyph_id)
        .collect();
    assert_eq!(pure_arab, vec![11, 10, 9]);

    // Hebrew preceding Arabic in the SAME RTL visual run: `"אבג ببب"`
    // Visual order (left-to-right): Arabic `[11, 10, 9]`, space `1`, Hebrew `[7, 6, 5]`,
    // and visual clusters must strictly decrease!
    let heb_arab = shape_opentype_line(&sfnt, 0, "אבג ببب", 24.0, true, 0.0).unwrap();
    let heb_arab_gids: Vec<u16> = heb_arab.iter().map(|g| g.glyph_id).collect();
    let heb_arab_clusters: Vec<u32> = heb_arab.iter().map(|g| g.cluster).collect();
    assert_eq!(
        heb_arab_gids,
        vec![11, 10, 9, 1, 7, 6, 5],
        "Arabic following Hebrew in RTL run must retain joined [fina, medi, init] forms"
    );
    assert!(
        heb_arab_clusters.windows(2).all(|w| w[0] > w[1]),
        "RTL visual clusters must strictly decrease left-to-right: {heb_arab_clusters:?}"
    );

    // Mixed LTR + Hebrew + Arabic: `"AB אבג ببب"`
    let mixed_gids: Vec<u16> = shape_opentype_line(&sfnt, 0, "AB אבג ببب", 24.0, true, 0.0)
        .unwrap()
        .into_iter()
        .map(|g| g.glyph_id)
        .collect();
    assert!(
        mixed_gids.windows(3).any(|w| w == [11, 10, 9]),
        "expected joined Arabic [11, 10, 9] in mixed LTR+Hebrew+Arabic line: {mixed_gids:?}"
    );
}

static FFMPEG_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn io57_and_io58_video_subrange_looping_1frame_mc_continuity_and_stream_preroll_seek() {
    let _ffmpeg_guard = FFMPEG_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use neoflash_core::{
        FrameSound, InstancePlayback, Keyframe, Layer, SoundSync, Symbol, SymbolKind, Timeline,
    };
    use neoflash_export::{
        AudioBitDepth, AudioChannels, VideoFormat, VideoOptions, VideoStopMode, encode_wav,
        export_project_video_with_progress,
    };

    let tmp = TempDirGuard::new("io57-58");
    let color_rect = |fill: [u8; 4]| Element {
        id: "sq".into(),
        kind: ElementKind::Rectangle {
            width: 16.0,
            height: 16.0,
            fill,
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Element::default()
    };

    // 1. IO-57 (a): 3-frame R/G/B project exported with `from_frame=1, to_frame=Some(2)` for 0.5s @ 10fps
    //    must loop `[R, G, R, G, R]` under BOTH `runtime_capture: true` and `false` (never leaking frame 3 Blue!).
    let mut rgb_proj = Project::blank();
    rgb_proj.width = 16;
    rgb_proj.height = 16;
    rgb_proj.fps = 10;
    {
        let tl = &mut rgb_proj.symbols[0].timeline;
        tl.frame_count = 3;
        tl.layers[0].keyframes = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]
            .into_iter()
            .enumerate()
            .map(|(i, c)| Keyframe {
                frame: i as u32,
                elements: vec![color_rect(c)],
                ..Keyframe::default()
            })
            .collect();
    }
    rgb_proj.validate().unwrap();

    for runtime_capture in [true, false] {
        let mut seen = Vec::new();
        let opts = VideoOptions {
            format: VideoFormat::PngSequence,
            from_frame: 1,
            to_frame: Some(2),
            include_audio: false,
            runtime_capture,
            stop_mode: VideoStopMode::AfterSeconds(0.5),
            ..VideoOptions::default()
        };
        let rep = export_project_video_with_progress(
            &rgb_proj,
            &tmp.path().join(format!("subrange_{runtime_capture}.png")),
            &opts,
            |p| {
                seen.push([p.rgba[0], p.rgba[1], p.rgba[2], p.rgba[3]]);
                true
            },
        )
        .unwrap();
        assert_eq!(rep.frame_count, 5);
        assert_eq!(
            seen,
            vec![
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [255, 0, 0, 255],
                [0, 255, 0, 255],
                [255, 0, 0, 255],
            ],
            "runtime_capture={runtime_capture}: subrange 1..=2 must never visit frame 3 Blue"
        );
    }

    // 2. IO-57 (b) Adversarial Caveat: 1-frame root project (`is_subrange == false`) containing an
    //    independent 3-frame R/G/B MovieClip exported with `AfterSeconds(0.3)` @ 10fps + `runtime_capture: true`
    //    MUST advance `[R, G, B]` (never resetting the 1-frame root MovieClip back to R on every frame!).
    let mut mc_proj = Project::blank();
    mc_proj.width = 16;
    mc_proj.height = 16;
    mc_proj.fps = 10;
    mc_proj.symbols.push(Symbol {
        id: "child-rgb".into(),
        name: "ChildRgb".into(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            frame_count: 3,
            layers: vec![Layer {
                id: "cl".into(),
                name: "L".into(),
                visible: true,
                locked: false,
                keyframes: [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]]
                    .into_iter()
                    .enumerate()
                    .map(|(i, c)| Keyframe {
                        frame: i as u32,
                        elements: vec![color_rect(c)],
                        ..Keyframe::default()
                    })
                    .collect(),
                properties: Default::default(),
            }],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
        linkage_id: None,
        class_name: None,
        folder: String::new(),
    });
    mc_proj.symbols[0].timeline.frame_count = 1;
    mc_proj.symbols[0].timeline.layers[0].keyframes[0].elements = vec![Element {
        id: "mc-inst".into(),
        kind: ElementKind::Instance {
            symbol_id: "child-rgb".into(),
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    }];
    mc_proj.validate().unwrap();

    let mut mc_seen = Vec::new();
    export_project_video_with_progress(
        &mc_proj,
        &tmp.path().join("full_1f_mc.png"),
        &VideoOptions {
            format: VideoFormat::PngSequence,
            include_audio: false,
            runtime_capture: true,
            stop_mode: VideoStopMode::AfterSeconds(0.3),
            ..VideoOptions::default()
        },
        |p| {
            mc_seen.push([p.rgba[0], p.rgba[1], p.rgba[2], p.rgba[3]]);
            true
        },
    )
    .unwrap();
    assert_eq!(
        mc_seen,
        vec![[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]],
        "full-timeline 1-frame root MovieClip must advance naturally without reset"
    );

    // 3. IO-58: Held `SoundSync::Stream` starting on frame 1 (0..4410 samples = 0.2, 4410..13230 = 0.75)
    //    exported starting at `from_frame = 2` (`0.1s` seek offset @ 10fps): must include audio and
    //    start immediately at the `0.75` amplitude segment!
    let mut samples = vec![[0.2f32, 0.2f32]; 4_410];
    samples.extend(std::iter::repeat_n([0.75f32, 0.75f32], 8_820));
    let wav_bytes = encode_wav(
        &samples,
        44_100,
        AudioChannels::Stereo,
        AudioBitDepth::Bit16,
    );
    rgb_proj.resources.push(
        ResourceUnit::from_bytes("stream-tone", "tone.wav", "audio/wav", &wav_bytes).unwrap(),
    );
    rgb_proj.symbols[0].timeline.layers.push(Layer {
        id: "audio-l".into(),
        name: "Audio".into(),
        visible: true,
        locked: false,
        keyframes: vec![Keyframe {
            frame: 0,
            sound: Some(FrameSound {
                sync: SoundSync::Stream,
                ..FrameSound::new("stream-tone")
            }),
            ..Keyframe::default()
        }],
        properties: Default::default(),
    });
    rgb_proj.upgrade_format_for_features();
    rgb_proj.validate().unwrap();

    let stream_rep = export_project_video_with_progress(
        &rgb_proj,
        &tmp.path().join("stream_from_f2.png"),
        &VideoOptions {
            format: VideoFormat::PngSequence,
            from_frame: 2,
            include_audio: true,
            ..VideoOptions::default()
        },
        |_| true,
    )
    .unwrap();
    assert!(
        stream_rep.audio_included,
        "export starting mid-Stream at frame 2 must include pre-rolled Stream audio"
    );
    let wav_sidecar = tmp.path().join("stream_from_f2.wav");
    let exported_wav = fs::read(&wav_sidecar).expect("stream_from_f2.wav written");
    // 44-byte PCM WAV header followed by 16-bit LE stereo samples; sample at +100 frames must be ~0.75 (`~24575`), not 0.2 (`~6553`)!
    let sample_offset = 44 + 100 * 4;
    let first_l =
        i16::from_le_bytes([exported_wav[sample_offset], exported_wav[sample_offset + 1]]);
    assert!(
        first_l > 20_000,
        "expected seek-offset sample ~24575 (0.75 amplitude from frame 2), got {first_l}"
    );
}

#[cfg(unix)]
#[test]
fn io59_and_io60_rotated_mp4_decode_and_streaming_video_cancel_and_incremental_pipe() {
    let _ffmpeg_guard = FFMPEG_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use neoflash_export::{
        VideoFormat, VideoOptions, decode_video_stream_bytes, export_project_video_with_progress,
    };
    use std::os::unix::fs::PermissionsExt as _;

    let tmp = TempDirGuard::new("io59-60");

    // 1. IO-59: Mock `ffprobe` + `ffmpeg` pair simulating a 64x32 coded MP4 carrying `rotation=90`
    //    side-data whose decoded PAM frames are auto-rotated to `32x64` (testing both eager and
    //    windowed decode paths deterministically without requiring system codecs!).
    let bin_dir = tmp.path().join("mock_media_bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let mock_ffprobe = bin_dir.join("ffprobe");
    let mock_ffmpeg = bin_dir.join("ffmpeg");

    fs::write(
        &mock_ffprobe,
        "#!/bin/sh\nprintf 'width=64\\nheight=32\\navg_frame_rate=24/1\\nr_frame_rate=24/1\\nduration=0.250000\\nnb_frames=2\\nrotation=90\\n'\nexit 0\n",
    )
    .unwrap();

    // Build a valid 32x64 RGBA PAM frame (`WIDTH 32`, `HEIGHT 64`, `8192` pixel bytes) via python3 or dd/head:
    let pam_payload = tmp.path().join("rotated_frame.pam");
    {
        let mut pam =
            b"P7\nWIDTH 32\nHEIGHT 64\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec();
        pam.extend(std::iter::repeat_n([40u8, 180, 240, 255], 32 * 64).flatten());
        fs::write(&pam_payload, &pam).unwrap();
    }
    fs::write(
        &mock_ffmpeg,
        format!(
            "#!/bin/sh\n/bin/cat '{}' '{}'\nexit 0\n",
            pam_payload.display(),
            pam_payload.display()
        ),
    )
    .unwrap();
    for p in [&mock_ffprobe, &mock_ffmpeg] {
        let mut perms = fs::metadata(p).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(p, perms).unwrap();
    }

    // Minimal valid `ftypisom` + `moov`/`avc1` header bytes passing `inspect_video_resource`:
    let mut minimal_mp4 = Vec::new();
    minimal_mp4.extend_from_slice(&20u32.to_be_bytes());
    minimal_mp4.extend_from_slice(b"ftypisom");
    minimal_mp4.extend_from_slice(&0u32.to_be_bytes());
    minimal_mp4.extend_from_slice(b"isom");
    minimal_mp4.extend_from_slice(&16u32.to_be_bytes());
    minimal_mp4.extend_from_slice(b"moov");
    minimal_mp4.extend_from_slice(&8u32.to_be_bytes());
    minimal_mp4.extend_from_slice(b"avc1");

    unsafe {
        std::env::set_var("NEOFLASH_FFMPEG", &mock_ffmpeg);
    }
    let decoded_rot = decode_video_stream_bytes("rotated_90.mp4", "video/mp4", &minimal_mp4);
    unsafe {
        std::env::remove_var("NEOFLASH_FFMPEG");
    }
    let decoded_rot = decoded_rot.expect("rotated 64x32 MP4 with rotation=90 must decode as 32x64");
    assert_eq!((decoded_rot.width, decoded_rot.height), (32, 64));

    // 2. IO-60: Verify streaming encode feeds frame 1 into `ffmpeg` stdin *before* frame 2 renders,
    //    and cancelling mid-stream preserves any pre-existing target file with zero temp leftovers!
    let proj = make_two_frame_project();
    let stream_marker = tmp.path().join("saw_frame_1_live");
    let frame_bytes_len = (proj.width * proj.height * 4) as usize;
    let streaming_ffmpeg = tmp.path().join("streaming_ffmpeg.sh");
    fs::write(
        &streaming_ffmpeg,
        format!(
            r#"#!/bin/sh
for arg in "$@"; do
  if [ "$arg" = "-encoders" ]; then
    printf ' V..... libx264 libx264 H.264\n'
    exit 0
  fi
  last="$arg"
done
dd bs={frame_bytes_len} count=1 of=/dev/null 2>/dev/null
printf 'ok' > '{}'
/bin/cat >/dev/null
printf 'STREAMED_MP4_OK' > "$last"
exit 0
"#,
            stream_marker.display()
        ),
    )
    .unwrap();
    let mut perms = fs::metadata(&streaming_ffmpeg).unwrap().permissions();
    perms.set_mode(0o755);
    fs::set_permissions(&streaming_ffmpeg, perms).unwrap();

    let out_mp4 = tmp.path().join("streamed.mp4");
    fs::write(&out_mp4, b"PRE_EXISTING_MP4").unwrap();

    // (a) Cancel on frame 1 -> pre-existing `streamed.mp4` preserved byte-for-byte, zero temp files!
    unsafe {
        std::env::set_var("NEOFLASH_FFMPEG", &streaming_ffmpeg);
        std::env::set_var("NEOFLASH_VIDEO_ENCODER_MODE", "software");
    }
    let cancel_res = export_project_video_with_progress(
        &proj,
        &out_mp4,
        &VideoOptions {
            format: VideoFormat::Mp4,
            include_audio: false,
            ..VideoOptions::default()
        },
        |_p| false,
    );
    assert!(cancel_res.is_err());
    assert_eq!(fs::read(&out_mp4).unwrap(), b"PRE_EXISTING_MP4");

    // (b) Full streaming run: by the time `on_progress` runs on frame 2, `streaming_ffmpeg` has
    //     already received frame 1 from `stdin` and written `saw_frame_1_live`!
    let _ = fs::remove_file(&stream_marker);
    let mut marker_seen_during_frame_2 = false;
    let ok_res = export_project_video_with_progress(
        &proj,
        &out_mp4,
        &VideoOptions {
            format: VideoFormat::Mp4,
            include_audio: false,
            ..VideoOptions::default()
        },
        |p| {
            if p.frame_index == 2 {
                // Allow brief pipe scheduling turn for child `dd` to write marker.
                for _ in 0..50 {
                    if stream_marker.is_file() {
                        marker_seen_during_frame_2 = true;
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            true
        },
    );
    unsafe {
        std::env::remove_var("NEOFLASH_FFMPEG");
        std::env::remove_var("NEOFLASH_VIDEO_ENCODER_MODE");
    }
    assert!(ok_res.is_ok(), "{ok_res:?}");
    assert!(
        marker_seen_during_frame_2,
        "encoder child must receive frame 1 while render loop is still on frame 2 (streaming, not buffered)"
    );
    assert_eq!(fs::read(&out_mp4).unwrap(), b"STREAMED_MP4_OK");

    // Also verify GIF cancellation preserves pre-existing `.gif` file!
    let out_gif = tmp.path().join("anim.gif");
    fs::write(&out_gif, b"KEEP_EXISTING_GIF").unwrap();
    let gif_cancel = export_project_video_with_progress(
        &proj,
        &out_gif,
        &VideoOptions {
            format: VideoFormat::Gif,
            include_audio: false,
            ..VideoOptions::default()
        },
        |p| p.frame_index < 2,
    );
    assert!(gif_cancel.is_err());
    assert_eq!(fs::read(&out_gif).unwrap(), b"KEEP_EXISTING_GIF");
}

#[test]
fn io61_native_rasterizer_deduplicates_mesh_diagonal_alpha_and_renders_textbox_surface() {
    use neoflash_core::{
        AuthoredTextFieldOptions, ElementVectorEffects, TextFormat, VectorMeshPaint,
        VectorMeshTriangle,
    };
    use neoflash_export::render_project_frame_rgba;

    // 1. Two translucent mesh triangles (`alpha = 128`) sharing diagonal `(0,0) -> (16,16)`:
    //    diagonal pixel `(5, 5)` and off-diagonal pixel `(5, 6)` must BOTH have `alpha == 128`!
    let mut mesh_proj = Project::blank();
    mesh_proj.width = 16;
    mesh_proj.height = 16;
    let key = &mut mesh_proj.symbols[0].timeline.layers[0].keyframes[0];
    key.elements.push(Element {
        id: "surface".into(),
        kind: ElementKind::Rectangle {
            width: 16.0,
            height: 16.0,
            fill: [236, 90, 68, 128],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Element::default()
    });
    key.set_vector_effects(ElementVectorEffects {
        element_id: "surface".into(),
        vector_mesh: Some(VectorMeshPaint {
            triangles: vec![
                VectorMeshTriangle {
                    points: [[0.0, 0.0], [16.0, 0.0], [16.0, 16.0]],
                    colors: [[236, 90, 68, 128]; 3],
                },
                VectorMeshTriangle {
                    points: [[0.0, 0.0], [16.0, 16.0], [0.0, 16.0]],
                    colors: [[236, 90, 68, 128]; 3],
                },
            ],
            ..VectorMeshPaint::default()
        }),
        ..ElementVectorEffects::default()
    });
    mesh_proj.upgrade_format_for_features();
    mesh_proj.validate().unwrap();

    let mesh_rgba = render_project_frame_rgba(&mesh_proj, None, 0, 16, 16, true, false).unwrap();
    let mesh_px = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 16 + x) * 4;
        [
            mesh_rgba[i],
            mesh_rgba[i + 1],
            mesh_rgba[i + 2],
            mesh_rgba[i + 3],
        ]
    };
    assert_eq!(
        mesh_px(5, 5)[3],
        128,
        "shared mesh diagonal must not double-composite alpha (got {:?})",
        mesh_px(5, 5)
    );
    assert_eq!(mesh_px(5, 6)[3], 128);

    // 2. TextBox with red background (`0xFF0000`) and blue border (`0x0000FF`) renders both!
    let mut text_proj = Project::blank();
    text_proj.width = 64;
    text_proj.height = 32;
    let mut fmt = TextFormat {
        size: 12.0,
        color: 0xFFFFFF,
        ..TextFormat::default()
    };
    fmt.set_field_options(Some(AuthoredTextFieldOptions {
        background: true,
        background_color: 0xFF0000,
        border: true,
        border_color: 0x0000FF,
        ..AuthoredTextFieldOptions::default()
    }));
    text_proj.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "styled-field".into(),
            kind: ElementKind::TextBox {
                text: "Test".into(),
                width: 64.0,
                height: 32.0,
                format: fmt,
                word_wrap: false,
                multiline: false,
            },
            ..Element::default()
        });
    text_proj.upgrade_format_for_features();
    text_proj.validate().unwrap();

    let text_rgba = render_project_frame_rgba(&text_proj, None, 0, 64, 32, true, false).unwrap();
    let tpx = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 64 + x) * 4;
        [
            text_rgba[i],
            text_rgba[i + 1],
            text_rgba[i + 2],
            text_rgba[i + 3],
        ]
    };
    // Perimeter `(0, 0)` and `(32, 0)` -> blue border `[0, 0, 255, 255]`;
    // Unoccupied right-side interior `(56, 16)` -> red background `[255, 0, 0, 255]`!
    assert_eq!(tpx(32, 0), [0, 0, 255, 255], "top border must be blue");
    assert_eq!(tpx(0, 16), [0, 0, 255, 255], "left border must be blue");
    assert_eq!(
        tpx(56, 16),
        [255, 0, 0, 255],
        "interior background must be red"
    );
}

// ============================================================================
// Batch 2B Regressions: IO-62 .. IO-79
// ============================================================================

fn test_encode_rgba_png(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    use image::ImageEncoder as _;
    let mut buf = Vec::new();
    image::codecs::png::PngEncoder::new(&mut buf)
        .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
        .unwrap();
    buf
}

fn write_stub_web_runtime(rt_dir: &Path) {
    fs::create_dir_all(rt_dir).unwrap();
    fs::write(
        rt_dir.join("neoflash_web.js"),
        "let NeoFlashWasm = (function(exports) { return exports; })({ __proto__: null });\n",
    )
    .unwrap();
    fs::write(
        rt_dir.join("neoflash_web_bg.wasm"),
        b"\x00asm\x01\x00\x00\x00",
    )
    .unwrap();
}

#[test]
fn io62_io63_io64_io65_html5_ownership_canvas_override_single_font_and_tabindex() {
    use neoflash_core::{Accessibility, AccessibleRole, HtmlRenderMode};
    use neoflash_export::{
        FontExportPolicy, HtmlPublishConfig, PublishOptions,
        estimate_publish_options_cancellable_with_config, export_project_with_config,
        resolve_published_accessibility_overlay_nodes,
    };

    let tmp = TempDirGuard::new("io62-65");
    let rt = tmp.path().join("runtime");
    write_stub_web_runtime(&rt);
    let opts = PublishOptions::default();

    // IO-62: Module-only publish followed by user-authored `index.html` must NOT be overwritten
    // when re-publishing with `include_html: true`.
    let pkg_dir = tmp.path().join("pkg");
    let no_html_cfg = HtmlPublishConfig {
        include_html: false,
        ..HtmlPublishConfig::default()
    };
    export_project_with_config(&Project::blank(), &pkg_dir, &rt, &opts, &no_html_cfg).unwrap();
    let custom_html = b"<!doctype html><title>Author Custom Host Page</title>";
    fs::write(pkg_dir.join("index.html"), custom_html).unwrap();
    let err = export_project_with_config(
        &Project::blank(),
        &pkg_dir,
        &rt,
        &opts,
        &HtmlPublishConfig::default(),
    )
    .unwrap_err();
    assert!(
        matches!(err, ExportError::Destination(_)),
        "expected Destination conflict error, got {err:?}"
    );
    assert_eq!(fs::read(pkg_dir.join("index.html")).unwrap(), custom_html);
    assert!(pkg_dir.join("module.mjs").is_file());

    // IO-63: Explicit `Canvas` config on a `Dom` project exports `Canvas` and matches estimator bytes!
    let mut dom_proj = Project::blank();
    dom_proj.set_html_render_mode(HtmlRenderMode::Dom);
    dom_proj.upgrade_format_for_features();
    dom_proj.validate().unwrap();
    let canvas_cfg = HtmlPublishConfig {
        render_mode: HtmlRenderMode::Canvas,
        ..HtmlPublishConfig::default()
    };
    let canvas_out = tmp.path().join("dom-as-canvas");
    export_project_with_config(&dom_proj, &canvas_out, &rt, &opts, &canvas_cfg).unwrap();
    let page = fs::read_to_string(canvas_out.join("index.html")).unwrap();
    assert!(
        !page.contains("data-render-mode=\"dom\""),
        "explicit Canvas config must not emit DOM body attribute"
    );
    let est = estimate_publish_options_cancellable_with_config(
        &dom_proj,
        &rt,
        &opts,
        &canvas_cfg,
        || false,
    )
    .unwrap()
    .unwrap();
    let actual_bytes: usize = fs::read_dir(&canvas_out)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len() as usize)
        .sum();
    assert_eq!(est.bytes, actual_bytes);

    // IO-64: Embedded font serialized once in `bundle.js` (`css_rules`) and 0 times in `index.html`;
    // `Device` and `Outlines` ship 0 copies of raw font base64!
    let mut font_proj = Project::blank();
    let ttf_bytes = include_bytes!("../../neoflash-ui/assets/fonts/Inter-Regular.ttf");
    let font_unit =
        ResourceUnit::from_bytes("inter", "fonts/Inter.ttf", "font/ttf", ttf_bytes).unwrap();
    let b64 = font_unit.data_base64.to_base64_string();
    font_proj.resources.push(font_unit);
    font_proj.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "txt".into(),
            kind: ElementKind::Text {
                text: "Hello".into(),
                font_family: "Inter".into(),
                font_size: 18.0,
                color: [0, 0, 0, 255],
            },
            ..Element::default()
        });
    font_proj.upgrade_format_for_features();
    font_proj.validate().unwrap();

    let embed_dir = tmp.path().join("font-embed");
    export_project_with_config(
        &font_proj,
        &embed_dir,
        &rt,
        &PublishOptions {
            fonts: FontExportPolicy::Embed,
            ..PublishOptions::default()
        },
        &HtmlPublishConfig::default(),
    )
    .unwrap();
    let embed_bundle = fs::read_to_string(embed_dir.join("bundle.js")).unwrap();
    let embed_html = fs::read_to_string(embed_dir.join("index.html")).unwrap();
    assert_eq!(embed_bundle.matches(b64.as_str()).count(), 1);
    assert_eq!(embed_html.matches(b64.as_str()).count(), 0);

    for (tag, pol) in [
        ("font-device", FontExportPolicy::Device),
        ("font-outlines", FontExportPolicy::Outlines),
    ] {
        let pol_dir = tmp.path().join(tag);
        export_project_with_config(
            &font_proj,
            &pol_dir,
            &rt,
            &PublishOptions {
                fonts: pol,
                ..PublishOptions::default()
            },
            &HtmlPublishConfig::default(),
        )
        .unwrap();
        let b = fs::read_to_string(pol_dir.join("bundle.js")).unwrap();
        let h = fs::read_to_string(pol_dir.join("index.html")).unwrap();
        assert_eq!(b.matches(b64.as_str()).count(), 0, "{tag} leaked font b64");
        assert_eq!(h.matches(b64.as_str()).count(), 0, "{tag} leaked font b64");
    }

    // IO-65: Monotonic positive `tab_index` across mixed manual (`5`) and automatic (`6`) items!
    let mut a11y_proj = Project::blank();
    let mut first = Element {
        id: "first".into(),
        kind: ElementKind::Text {
            text: "First".into(),
            font_family: "Inter".into(),
            font_size: 16.0,
            color: [0, 0, 0, 255],
        },
        ..Element::default()
    };
    first.accessibility = Some(Accessibility {
        tab_order: 5,
        name: "First".into(),
        role: AccessibleRole::Button,
        description: String::new(),
        disabled: false,
    });
    let second = Element {
        id: "auto".into(),
        kind: ElementKind::Text {
            text: "Second".into(),
            font_family: "Inter".into(),
            font_size: 16.0,
            color: [0, 0, 0, 255],
        },
        ..Element::default()
    };
    a11y_proj.symbols[0].timeline.layers[0].keyframes[0].elements = vec![first, second];
    a11y_proj.upgrade_format_for_features();
    a11y_proj.validate().unwrap();
    let nodes = resolve_published_accessibility_overlay_nodes(&a11y_proj, None, 0);
    assert_eq!(nodes.len(), 2);
    assert_eq!((nodes[0].reading_order, nodes[0].tab_index), (1, 5));
    assert_eq!((nodes[1].reading_order, nodes[1].tab_index), (2, 6));
}

#[test]
fn io66_io67_io70_video_subrange_preflight_gif_cumulative_duration_and_sequence_mp4_safety() {
    let _ffmpeg_guard = FFMPEG_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use neoflash_core::{Keyframe, TimelineVideoSpan, VideoDeploymentMode};
    use neoflash_export::{
        HtmlPublishConfig, ImageExportFormat, ImageExportOptions, ImageExportRange, PublishOptions,
        SequencePublishPolicy, VideoCodec, VideoFormat, VideoOptions, export_project_image,
        export_project_video, export_project_with_config,
    };

    let tmp = TempDirGuard::new("io66-70");

    // IO-66: Missing external video on frame 3 must not block authored PNG export of frames 1..=2!
    let mut vid_proj = Project::blank();
    vid_proj.width = 32;
    vid_proj.height = 32;
    vid_proj.resources.push(ResourceUnit {
        id: "ext-vid".into(),
        path: "clips/missing-frame3.mp4".into(),
        media_type: "video/mp4".into(),
        data_base64: "".into(),
        audio_export: None,
        bitmap_export: None,
        video_source: Some(neoflash_core::ResourceVideoSource {
            deployment: VideoDeploymentMode::External,
            source_url_or_path: "clips/missing-frame3.mp4".into(),
        }),
    });
    {
        let tl = &mut vid_proj.symbols[0].timeline;
        tl.frame_count = 3;
        tl.layers[0].keyframes = vec![
            Keyframe {
                frame: 0,
                elements: vec![Element {
                    id: "r0".into(),
                    kind: ElementKind::Rectangle {
                        width: 16.0,
                        height: 16.0,
                        fill: [255, 0, 0, 255],
                        stroke: [0; 4],
                        stroke_width: 0.0,
                    },
                    ..Element::default()
                }],
                ..Keyframe::default()
            },
            Keyframe {
                frame: 2,
                video: Some(TimelineVideoSpan::external(
                    "ext-vid",
                    "clips/missing-frame3.mp4",
                )),
                elements: vec![Element {
                    id: "v2".into(),
                    kind: ElementKind::Video {
                        width: 32.0,
                        height: 32.0,
                    },
                    ..Element::default()
                }],
                ..Keyframe::default()
            },
        ];
    }
    vid_proj.upgrade_format_for_features();
    vid_proj.validate().unwrap();

    let seq_out = tmp.path().join("subrange/frame.png");
    let vid_rep = export_project_video(
        &vid_proj,
        &seq_out,
        &VideoOptions {
            format: VideoFormat::PngSequence,
            codec: VideoCodec::PngLossless,
            from_frame: 1,
            to_frame: Some(2),
            runtime_capture: false,
            ..VideoOptions::default()
        },
    )
    .expect("IO-66: authored subrange video export must ignore frame 3 missing video");
    assert_eq!(vid_rep.frame_count, 2);

    let img_out = tmp.path().join("img-subrange/shot.png");
    let img_rep = export_project_image(
        &vid_proj,
        &img_out,
        &ImageExportOptions {
            format: ImageExportFormat::Png,
            range: ImageExportRange::Frames { start: 0, end: 1 },
            runtime_capture: false,
            ..ImageExportOptions::default()
        },
    )
    .expect("IO-66: authored subrange image export must ignore frame 3 missing video");
    assert_eq!(img_rep.files.len(), 2);

    // IO-67: 60 FPS 60-frame GIF sums to exact 100 centiseconds (`1.00 s`) instead of `1.20 s`!
    let mut gif_proj = Project::blank();
    gif_proj.width = 16;
    gif_proj.height = 16;
    gif_proj.fps = 60;
    gif_proj.symbols[0].timeline.frame_count = 60;
    gif_proj.validate().unwrap();
    let gif_path = tmp.path().join("one_sec_60fps.gif");
    export_project_video(
        &gif_proj,
        &gif_path,
        &VideoOptions {
            format: VideoFormat::Gif,
            codec: VideoCodec::GifLzw,
            fps: 60.0,
            runtime_capture: false,
            ..VideoOptions::default()
        },
    )
    .unwrap();
    let gif_file = fs::File::open(&gif_path).unwrap();
    let mut decoder = gif::DecodeOptions::new().read_info(gif_file).unwrap();
    let mut total_delay_cs = 0u32;
    let mut decoded_frames = 0u32;
    while let Some(frame) = decoder.read_next_frame().unwrap() {
        total_delay_cs += u32::from(frame.delay);
        decoded_frames += 1;
    }
    assert_eq!(decoded_frames, 60);
    assert_eq!(total_delay_cs, 100);

    // IO-70: Bitmap sequence with transparent pixels, moving transforms, and frame labels must
    // preserve keyframes/labels/alpha rather than collapsing into opaque MP4 at x=0!
    let rt = tmp.path().join("rt");
    write_stub_web_runtime(&rt);
    let mut seq_proj = Project::blank();
    let mut kfs = Vec::new();
    for idx in 0..3u32 {
        let mut rgba = vec![0u8; 8 * 8 * 4];
        rgba[0..4].copy_from_slice(&[255, (idx * 60) as u8, 40, 255]); // rest stays transparent!
        let png = test_encode_rgba_png(&rgba, 8, 8);
        let rid = format!("bmp-{idx}");
        seq_proj.resources.push(
            ResourceUnit::from_bytes(&rid, format!("seq/{rid}.png"), "image/png", &png).unwrap(),
        );
        kfs.push(Keyframe {
            frame: idx,
            label: format!("state-{idx}"),
            elements: vec![Element {
                id: format!("el-{idx}"),
                transform: Transform {
                    x: f64::from(idx * 9),
                    ..Transform::default()
                },
                kind: ElementKind::Bitmap {
                    resource_id: rid,
                    width: 8,
                    height: 8,
                    smoothing: false,
                },
                ..Element::default()
            }],
            ..Keyframe::default()
        });
    }
    seq_proj.symbols[0].timeline.frame_count = 3;
    seq_proj.symbols[0].timeline.layers[0].keyframes = kfs;
    seq_proj.upgrade_format_for_features();
    seq_proj.validate().unwrap();

    let mp4_pkg = tmp.path().join("seq-mp4-safe");
    export_project_with_config(
        &seq_proj,
        &mp4_pkg,
        &rt,
        &PublishOptions::default(),
        &HtmlPublishConfig {
            sequence_policy: SequencePublishPolicy::TranscodeVideo,
            ..HtmlPublishConfig::default()
        },
    )
    .unwrap();
    let bundle_txt = fs::read_to_string(mp4_pkg.join("bundle.js")).unwrap();
    let bundle_val: serde_json::Value = serde_json::from_str(
        bundle_txt
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap(),
    )
    .unwrap();
    let pub_proj: Project = serde_json::from_value(bundle_val["project"].clone()).unwrap();
    let pub_kfs = &pub_proj.symbols[0].timeline.layers[0].keyframes;
    assert_eq!(pub_kfs.len(), 3, "IO-70: must preserve all 3 keyframes");
    assert_eq!(pub_kfs[1].label, "state-1");
    assert_eq!(pub_kfs[2].elements[0].transform.x, 18.0);
}

#[test]
fn io68_io69_io71_io72_psd_folder_svg_atomic_pdf_stroke_alpha_and_per_frame_filters() {
    use neoflash_core::{
        FillRule, FilterSpec, GradientKind, GradientPaint, GradientStop, Keyframe, Layer,
        LayerProperties, LayerRole, PathCommand, VideoDeploymentMode,
    };
    use neoflash_export::{
        ImageExportFormat, ImageExportOptions, SvgOptions, export_clipboard_pdf,
        export_project_atlas, export_project_image, export_project_svg, render_frame_svg,
    };

    let tmp = TempDirGuard::new("io68-72");

    // IO-68: Visible child layer inside a visible Folder layer must render its red pixels in PSD!
    let mut psd_proj = Project::blank();
    psd_proj.width = 16;
    psd_proj.height = 16;
    psd_proj.symbols[0].timeline.layers = vec![
        Layer {
            id: "folder-1".into(),
            name: "Group".into(),
            visible: true,
            locked: false,
            keyframes: Vec::new(),
            properties: LayerProperties {
                role: LayerRole::Folder,
                ..LayerProperties::default()
            },
        },
        Layer {
            id: "art-1".into(),
            name: "Visible artwork".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                elements: vec![Element {
                    id: "red-box".into(),
                    kind: ElementKind::Rectangle {
                        width: 12.0,
                        height: 12.0,
                        fill: [255, 0, 0, 255],
                        stroke: [0; 4],
                        stroke_width: 0.0,
                    },
                    ..Element::default()
                }],
                ..Keyframe::default()
            }],
            properties: LayerProperties {
                parent: Some("folder-1".into()),
                ..LayerProperties::default()
            },
        },
    ];
    psd_proj.format_version = 4;
    psd_proj.upgrade_format_for_features();
    psd_proj.validate().unwrap();
    let psd_path = tmp.path().join("folder_layer.psd");
    export_project_image(
        &psd_proj,
        &psd_path,
        &ImageExportOptions {
            format: ImageExportFormat::Psd,
            transparent_background: true,
            ..ImageExportOptions::default()
        },
    )
    .unwrap();
    let (imported_psd_proj, _) = neoflash_import::import_psd_bytes(
        &fs::read(&psd_path).unwrap(),
        "folder_layer.psd",
        &neoflash_import::PsdImportOptions::default(),
    )
    .unwrap();
    let has_red_layer_pixels = imported_psd_proj
        .resources
        .iter()
        .filter_map(|r| r.decode_image().ok())
        .any(|img| {
            img.rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[0] > 200 && px[1] < 20 && px[3] > 200)
        });
    assert!(
        has_red_layer_pixels,
        "IO-68: PSD layer inside visible folder must retain opaque red pixels"
    );

    // IO-69: Standalone `export_project_svg` series uses `SequenceSetTransaction` and never clobbers an
    // existing frame 1 file when frame 2 fails!
    let mut svg_fail_proj = Project::blank();
    svg_fail_proj.resources.push(ResourceUnit {
        id: "missing-v".into(),
        path: "clips/unavailable.mp4".into(),
        media_type: "video/mp4".into(),
        data_base64: "".into(),
        audio_export: None,
        bitmap_export: None,
        video_source: Some(neoflash_core::ResourceVideoSource {
            deployment: VideoDeploymentMode::External,
            source_url_or_path: "clips/unavailable.mp4".into(),
        }),
    });
    svg_fail_proj.symbols[0].timeline.frame_count = 2;
    svg_fail_proj.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![Element {
                id: "ok".into(),
                kind: ElementKind::Rectangle {
                    width: 10.0,
                    height: 10.0,
                    fill: [0, 200, 80, 255],
                    stroke: [0; 4],
                    stroke_width: 0.0,
                },
                ..Element::default()
            }],
            ..Keyframe::default()
        },
        Keyframe {
            frame: 1,
            video: Some(neoflash_core::TimelineVideoSpan::external(
                "missing-v",
                "clips/unavailable.mp4",
            )),
            elements: vec![Element {
                id: "v".into(),
                kind: ElementKind::Video {
                    width: 32.0,
                    height: 32.0,
                },
                ..Element::default()
            }],
            ..Keyframe::default()
        },
    ];
    svg_fail_proj.upgrade_format_for_features();
    svg_fail_proj.validate().unwrap();

    let svg_dir = tmp.path().join("svg-atomic");
    fs::create_dir_all(&svg_dir).unwrap();
    let protected_svg = svg_dir.join("shot_0001.svg");
    fs::write(&protected_svg, b"<svg><!-- keep me --></svg>").unwrap();
    let err = export_project_svg(
        &svg_fail_proj,
        svg_dir.join("shot.svg"),
        &SvgOptions {
            frame: 0,
            end_frame: Some(1),
            ..SvgOptions::default()
        },
    )
    .unwrap_err();
    assert!(matches!(
        err,
        ExportError::Destination(_) | ExportError::Options(_)
    ));
    assert_eq!(
        fs::read(&protected_svg).unwrap(),
        b"<svg><!-- keep me --></svg>"
    );

    // Also test a clean directory where frame 1 stages and frame 2 fails: zero partial files left!
    let clean_svg_dir = tmp.path().join("svg-rollback");
    fs::create_dir_all(&clean_svg_dir).unwrap();
    assert!(
        export_project_svg(
            &svg_fail_proj,
            clean_svg_dir.join("anim.svg"),
            &SvgOptions {
                frame: 0,
                end_frame: Some(1),
                ..SvgOptions::default()
            },
        )
        .is_err()
    );
    assert!(!clean_svg_dir.join("anim_0001.svg").exists());

    // IO-71: Outlined stroke (`ai_strokes_as_strokes: false`) and gradient stroke on a fill-less
    // shape emit a non-zero fill-alpha `/Gs` state around the expanded stroke fill!
    let mut pdf_proj = Project::blank();
    pdf_proj.width = 64;
    pdf_proj.height = 64;
    let grad = GradientPaint {
        kind: GradientKind::Linear,
        stops: vec![
            GradientStop {
                ratio: 0,
                color: [0, 80, 255, 255],
            },
            GradientStop {
                ratio: 255,
                color: [0, 220, 255, 255],
            },
        ],
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        spread: neoflash_core::GradientSpread::Extend,
        focal_point_ratio: 0.0,
        linear_rgb: false,
    };
    pdf_proj.symbols[0].timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "hollow-rect".into(),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 30.0,
                fill: [0, 0, 0, 0],
                stroke: [0, 80, 255, 255],
                stroke_width: 4.0,
            },
            ..Element::default()
        },
        Element {
            id: "grad-stroke".into(),
            kind: ElementKind::PaintedPath {
                commands: vec![
                    PathCommand::MoveTo { x: 4.0, y: 50.0 },
                    PathCommand::LineTo { x: 54.0, y: 50.0 },
                ],
                fill_rule: FillRule::NonZero,
                fill: [0, 0, 0, 0],
                stroke: [0, 80, 255, 255],
                fill_gradient: None,
                stroke_gradient: Some(grad),
                stroke_width: 4.0,
            },
            ..Element::default()
        },
    ];
    pdf_proj.upgrade_format_for_features();
    pdf_proj.validate().unwrap();

    let pdf_out = tmp.path().join("stroke_outlined.pdf");
    export_project_image(
        &pdf_proj,
        &pdf_out,
        &ImageExportOptions {
            format: ImageExportFormat::Pdf,
            ai_strokes_as_strokes: false,
            transparent_background: true,
            ..ImageExportOptions::default()
        },
    )
    .unwrap();
    let pdf_text = String::from_utf8_lossy(&fs::read(&pdf_out).unwrap()).into_owned();
    assert!(
        pdf_text.contains("/ca 1 /CA 1"),
        "IO-71: PDF must define opaque /ca 1 ExtGState for expanded stroke fills, got:\n{pdf_text}"
    );
    let root_id = pdf_proj.root.clone();
    let clip_pdf = export_clipboard_pdf(&pdf_proj, Some(&root_id), 0, None).unwrap();
    let clip_pdf_text = String::from_utf8_lossy(&clip_pdf).into_owned();
    assert!(
        clip_pdf_text.contains("/ca 1 /CA 1"),
        "IO-71: clipboard PDF must define /ca 1 ExtGState for gradient stroke shading"
    );

    // IO-72: Per-frame filters in SVG (`Blur(2)` vs `Blur(8)`) and distinct trimmed sprite sizes in Atlas!
    let mut flt_proj = Project::blank();
    flt_proj.width = 64;
    flt_proj.height = 64;
    flt_proj.symbols[0].timeline.frame_count = 2;
    let make_filtered_rect = |blur: f64| Element {
        id: "same-box".into(),
        transform: Transform {
            x: 20.0,
            y: 20.0,
            ..Transform::default()
        },
        filters: vec![FilterSpec::Blur {
            blur_x: blur,
            blur_y: blur,
            quality: 1,
        }],
        kind: ElementKind::Rectangle {
            width: 10.0,
            height: 8.0,
            fill: [255, 60, 40, 255],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Element::default()
    };
    flt_proj.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![make_filtered_rect(2.0)],
            ..Keyframe::default()
        },
        Keyframe {
            frame: 1,
            elements: vec![make_filtered_rect(8.0)],
            ..Keyframe::default()
        },
    ];
    flt_proj.upgrade_format_for_features();
    flt_proj.validate().unwrap();

    let (svg_f0, _, _) = render_frame_svg(
        &flt_proj,
        &SvgOptions {
            frame: 0,
            ..SvgOptions::default()
        },
    )
    .unwrap();
    let (svg_f1, _, _) = render_frame_svg(
        &flt_proj,
        &SvgOptions {
            frame: 1,
            ..SvgOptions::default()
        },
    )
    .unwrap();
    assert!(svg_f0.contains("stdDeviation=\"1 1\""), "svg_f0={svg_f0}");
    assert!(svg_f1.contains("stdDeviation=\"4 4\""), "svg_f1={svg_f1}");

    let atlas_out = tmp.path().join("flt_atlas.png");
    export_project_atlas(
        &flt_proj,
        &atlas_out,
        &AtlasOptions {
            format: AtlasFormat::JsonHash,
            image_format: AtlasImageFormat::Png,
            trim: true,
            transparent_background: true,
            ..AtlasOptions::default()
        },
    )
    .unwrap();
    let atlas_json: serde_json::Value =
        serde_json::from_slice(&fs::read(tmp.path().join("flt_atlas.json")).unwrap()).unwrap();
    let frames_obj = atlas_json["frames"].as_object().unwrap();
    let mut keys: Vec<&String> = frames_obj.keys().collect();
    keys.sort();
    assert_eq!(keys.len(), 2);
    let w0 = frames_obj[keys[0]]["frame"]["w"].as_u64().unwrap();
    let w1 = frames_obj[keys[1]]["frame"]["w"].as_u64().unwrap();
    assert!(
        w1 > w0,
        "IO-72: Frame 2 blur(8) sprite width ({w1}) must exceed Frame 1 blur(2) width ({w0})"
    );
}

#[test]
fn io75_io76_audio_real_encoder_errors_ogg_mono_stereo_and_layer_id_isolation() {
    let _ffmpeg_guard = FFMPEG_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use neoflash_core::{FrameSound, Keyframe, Layer};
    use neoflash_export::{
        AudioBitDepth, AudioChannels, AudioExportOptions, AudioExportSource, AudioFormat,
        AudioSampleRate, decode_audio_bytes, encode_ogg, encode_wav, export_project_audio_bytes,
    };

    let make_tone = |hz: f32| -> Vec<u8> {
        let sr = 22_050u32;
        let frames: Vec<[f32; 2]> = (0..5_512)
            .map(|i| {
                let s = ((i as f32 / sr as f32) * hz * std::f32::consts::TAU).sin() * 0.6;
                [s, s]
            })
            .collect();
        encode_wav(&frames, sr, AudioChannels::Mono, AudioBitDepth::Bit16)
    };

    // IO-75: When FFmpeg is present, both Mono and Stereo Ogg Vorbis encode to valid decodable audio!
    if neoflash_export::video::detect_ffmpeg().is_some() {
        let frames: Vec<[f32; 2]> = (0..11_025)
            .map(|i| {
                let s = ((i as f32 / 44_100.0) * 440.0 * std::f32::consts::TAU).sin() * 0.5;
                [s, s]
            })
            .collect();
        for ch in [AudioChannels::Mono, AudioChannels::Stereo] {
            let ogg = encode_ogg(&frames, 44_100, ch, 128).unwrap();
            assert!(ogg.starts_with(b"OggS"));
            let dec = decode_audio_bytes(&ogg).expect("IO-75: Ogg output must decode cleanly");
            let rms = (dec.frames.iter().map(|f| f[0] * f[0]).sum::<f32>()
                / dec.frames.len().max(1) as f32)
                .sqrt();
            assert!(
                rms > 0.05,
                "IO-75: Ogg ({ch:?}) must be audible, got rms={rms}"
            );
        }
    }

    // IO-76 (1): Two layers sharing display name `"Music"` (`l1` = 440 Hz, `l2` = 1320 Hz);
    // exporting `Layer("l1")` must NOT mix `l2`!
    let mut proj = Project::blank();
    proj.fps = 24;
    proj.resources.push(
        ResourceUnit::from_bytes("t440", "audio/t440.wav", "audio/wav", &make_tone(440.0)).unwrap(),
    );
    proj.resources.push(
        ResourceUnit::from_bytes("t1320", "audio/t1320.wav", "audio/wav", &make_tone(1320.0))
            .unwrap(),
    );
    proj.symbols[0].timeline.frame_count = 6;
    proj.symbols[0].timeline.layers = vec![
        Layer {
            id: "l1".into(),
            name: "Music".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                sound: Some(FrameSound::new("t440")),
                ..Keyframe::default()
            }],
            properties: Default::default(),
        },
        Layer {
            id: "l2".into(),
            name: "Music".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                sound: Some(FrameSound::new("t1320")),
                ..Keyframe::default()
            }],
            properties: Default::default(),
        },
    ];
    proj.upgrade_format_for_features();
    proj.validate().unwrap();

    let mut solo_proj = proj.clone();
    solo_proj.symbols[0].timeline.layers.truncate(1);

    let l1_opts = AudioExportOptions {
        format: AudioFormat::Wav,
        sample_rate: AudioSampleRate::Hz22050,
        channels: AudioChannels::Mono,
        source: AudioExportSource::Layer("l1".into()),
        normalize: false,
        ..AudioExportOptions::default()
    };
    let (l1_wav, _) = export_project_audio_bytes(&proj, &l1_opts).unwrap();
    let (solo_wav, _) = export_project_audio_bytes(&solo_proj, &l1_opts).unwrap();
    assert_eq!(
        l1_wav, solo_wav,
        "IO-76: Layer('l1') must match solo layer byte-for-byte without mixing same-named 'l2'"
    );

    // IO-76 (2): `TimelineMix` on a silent timeline with an unplaced Library sound renders silence!
    let mut silent_proj = Project::blank();
    silent_proj.resources.push(
        ResourceUnit::from_bytes("lib-music", "audio/lib.wav", "audio/wav", &make_tone(440.0))
            .unwrap(),
    );
    silent_proj.symbols[0].timeline.frame_count = 2;
    silent_proj.upgrade_format_for_features();
    silent_proj.validate().unwrap();
    let (silent_wav, _) = export_project_audio_bytes(
        &silent_proj,
        &AudioExportOptions {
            format: AudioFormat::Wav,
            normalize: false,
            ..AudioExportOptions::default()
        },
    )
    .unwrap();
    let dec_silent = decode_audio_bytes(&silent_wav).unwrap();
    let peak = dec_silent
        .frames
        .iter()
        .fold(0.0f32, |m, f| m.max(f[0].abs()).max(f[1].abs()));
    assert!(
        peak < 1e-4,
        "IO-76: silent TimelineMix must not export unplaced Library audio (peak={peak})"
    );
}

#[test]
fn io77_io78_io79_lottie_shared_folder_images_presence_gaps_text_keys_and_aep_rollback() {
    use neoflash_core::Keyframe;
    use neoflash_export::{
        AepOptions, LottieImageFormat, LottieImageMode, LottieOptions, LottieTextMode,
        export_lottie, export_project_aep, export_project_lottie,
    };

    let tmp = TempDirGuard::new("io77-79");

    let solid_png = |rgba: [u8; 4]| -> Vec<u8> {
        let mut buf = Vec::with_capacity(4 * 4 * 4);
        for _ in 0..16 {
            buf.extend_from_slice(&rgba);
        }
        test_encode_rgba_png(&buf, 4, 4)
    };

    // IO-77: Two Lottie animations exported to the same folder with same resource ID `"photo"`
    // and different pixel colors must never overwrite each other's image files!
    let make_photo_proj = |rgba: [u8; 4]| -> Project {
        let mut p = Project::blank();
        p.resources.push(
            ResourceUnit::from_bytes("photo", "bitmaps/photo.png", "image/png", &solid_png(rgba))
                .unwrap(),
        );
        p.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(Element {
                id: "bmp".into(),
                kind: ElementKind::Bitmap {
                    resource_id: "photo".into(),
                    width: 4,
                    height: 4,
                    smoothing: false,
                },
                ..Element::default()
            });
        p.upgrade_format_for_features();
        p.validate().unwrap();
        p
    };

    let shared_dir = tmp.path().join("shared-lottie");
    let folder_opts = LottieOptions {
        image_mode: LottieImageMode::Folder,
        image_format: LottieImageFormat::Png,
        ..LottieOptions::default()
    };
    let red_proj = make_photo_proj([255, 30, 40, 255]);
    let blue_proj = make_photo_proj([40, 30, 255, 255]);
    export_project_lottie(&red_proj, &shared_dir.join("first.json"), &folder_opts).unwrap();
    export_project_lottie(&blue_proj, &shared_dir.join("second.json"), &folder_opts).unwrap();

    let first_val: serde_json::Value =
        serde_json::from_slice(&fs::read(shared_dir.join("first.json")).unwrap()).unwrap();
    let second_val: serde_json::Value =
        serde_json::from_slice(&fs::read(shared_dir.join("second.json")).unwrap()).unwrap();
    let p1 = first_val["assets"][0]["p"].as_str().unwrap();
    let p2 = second_val["assets"][0]["p"].as_str().unwrap();
    assert_ne!(
        p1, p2,
        "IO-77: colliding folder images must get distinct filenames"
    );
    let img1 = image::load_from_memory(&fs::read(shared_dir.join("images").join(p1)).unwrap())
        .unwrap()
        .to_rgba8();
    let img2 = image::load_from_memory(&fs::read(shared_dir.join("images").join(p2)).unwrap())
        .unwrap()
        .to_rgba8();
    assert_eq!(img1.get_pixel(0, 0).0, [255, 30, 40, 255]);
    assert_eq!(img2.get_pixel(0, 0).0, [40, 30, 255, 255]);

    // IO-78: Presence gap on middle frame (`f = 1`) splits Lottie tracks into `[0, 1)` and `[2, 3)`,
    // and editable Text preserves discrete `t.d.k` keys + semi-transparent `color[3]` opacity!
    let mut gap_proj = Project::blank();
    gap_proj.symbols[0].timeline.frame_count = 3;
    let icon_el = Element {
        id: "icon".into(),
        name: "Icon".into(),
        kind: ElementKind::Rectangle {
            width: 20.0,
            height: 20.0,
            fill: [255, 120, 0, 255],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Element::default()
    };
    let text_kf = |txt: &str| Element {
        id: "caption".into(),
        name: "Caption".into(),
        kind: ElementKind::Text {
            text: txt.into(),
            font_family: "Inter".into(),
            font_size: 16.0,
            color: [255, 40, 60, 128],
        },
        ..Element::default()
    };
    gap_proj.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![icon_el.clone(), text_kf("Before")],
            ..Keyframe::default()
        },
        Keyframe {
            frame: 1,
            elements: vec![text_kf("After")],
            ..Keyframe::default()
        },
        Keyframe {
            frame: 2,
            elements: vec![icon_el, text_kf("After")],
            ..Keyframe::default()
        },
    ];
    gap_proj.upgrade_format_for_features();
    gap_proj.validate().unwrap();

    let (lottie_val, _) = export_lottie(
        &gap_proj,
        &LottieOptions {
            text_mode: LottieTextMode::TextLayers,
            outline_text_glyphs: Some(false),
            include_background: false,
            ..LottieOptions::default()
        },
    )
    .unwrap();
    let layers = lottie_val["layers"].as_array().unwrap();
    let icon_ranges: Vec<(u64, u64)> = layers
        .iter()
        .filter(|l| l["ty"] == 4)
        .map(|l| (l["ip"].as_u64().unwrap(), l["op"].as_u64().unwrap()))
        .collect();
    assert!(
        icon_ranges.iter().all(|&(ip, op)| !(ip <= 1 && op > 1)),
        "IO-78: Icon must not be visible on omitted frame 1, got ranges {icon_ranges:?}"
    );
    assert_eq!(icon_ranges.len(), 2);

    let text_layer = layers.iter().find(|l| l["ty"] == 5).unwrap();
    let text_keys = text_layer["t"]["d"]["k"].as_array().unwrap();
    assert_eq!(text_keys.len(), 2, "IO-78: expected Before -> After keys");
    assert_eq!(text_keys[0]["s"]["t"], "Before");
    assert_eq!(text_keys[1]["s"]["t"], "After");
    let opacity = text_layer["ks"]["o"]["k"].as_f64().unwrap();
    assert!(
        (opacity - 50.196).abs() < 0.5,
        "IO-78: semi-transparent text alpha 128 must map to ~50.2% opacity, got {opacity}"
    );

    // IO-79: Failed After Effects export (`use_native_writer: false, include_extendscript: false`)
    // must preserve prior `<stem>_Footage/` bytes untouched!
    let aep_dir = tmp.path().join("aep");
    fs::create_dir_all(&aep_dir).unwrap();
    let jsx_rep = export_project_aep(
        &red_proj,
        aep_dir.join("scene.jsx"),
        &AepOptions {
            use_native_writer: false,
            include_extendscript: true,
            ..AepOptions::default()
        },
    )
    .unwrap();
    assert_eq!(jsx_rep.footage_files.len(), 1);
    let ft_path = &jsx_rep.footage_files[0];
    let prior_ft_bytes = fs::read(ft_path).unwrap();

    let fail_res = export_project_aep(
        &blue_proj,
        aep_dir.join("scene.aep"),
        &AepOptions {
            use_native_writer: false,
            include_extendscript: false,
            ..AepOptions::default()
        },
    );
    assert!(fail_res.is_err());
    assert_eq!(
        fs::read(ft_path).unwrap(),
        prior_ft_bytes,
        "IO-79: failed AEP export must preserve prior Footage file byte-for-byte"
    );
}
