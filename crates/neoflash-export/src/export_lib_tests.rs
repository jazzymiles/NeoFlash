use super::*;
use std::sync::atomic::{AtomicU64, Ordering};
fn temp() -> PathBuf {
    static ID: AtomicU64 = AtomicU64::new(1);
    let path = std::env::temp_dir().join(format!(
        "neoflash-export-{}-{}",
        std::process::id(),
        ID.fetch_add(1, Ordering::SeqCst)
    ));
    fs::create_dir_all(&path).unwrap();
    path
}
fn runtime(path: &Path) {
    fs::create_dir_all(path).unwrap();
    fs::write(path.join("neoflash_web.js"), "var NeoFlashWasm;").unwrap();
    fs::write(path.join("neoflash_web_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();
}
#[test]
fn atomic_write_uses_distinct_temps_and_cleans_them_after_parallel_replacement() {
    let dir = temp();
    let png = dir.join("sheet.png");
    let json = dir.join("sheet.json");
    let mut workers = Vec::new();
    for index in 0..16u8 {
        let path = if index % 2 == 0 {
            png.clone()
        } else {
            json.clone()
        };
        workers.push(std::thread::spawn(move || {
            let bytes = vec![index; 1024];
            atomic_write(&path, &bytes).expect("parallel atomic write");
        }));
    }
    for worker in workers {
        worker.join().expect("atomic writer thread");
    }
    for path in [&png, &json] {
        let bytes = fs::read(path).expect("final atomic output");
        assert_eq!(bytes.len(), 1024);
        assert!(bytes.iter().all(|byte| *byte == bytes[0]));
    }
    let leftovers: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().contains(".neoflash-"))
        .collect();
    assert!(
        leftovers.is_empty(),
        "temporary files leaked: {leftovers:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn package_paths_reject_generated_name_collisions_before_writing() {
    assert!(reserved_publish_path("index.html"));
    assert!(reserved_publish_path("RUNTIME.JS"));
    assert!(reserved_publish_path("neoflash-export.json"));
    assert!(reserved_publish_path("runtime.js/clip.mp4"));
    assert!(!reserved_publish_path("media/clip.mp4"));

    let duplicate = vec![
        ("media/Clip.mp4".to_owned(), vec![1]),
        ("media/clip.mp4".to_owned(), vec![2]),
    ];
    assert!(validate_package_file_names(&duplicate).is_err());
    let marker = vec![(MARKER.to_owned(), vec![1])];
    assert!(validate_package_file_names(&marker).is_err());
    for unsafe_name in [
        "C:outside.txt",
        "../outside.txt",
        "/tmp/outside.txt",
        "assets\\outside.txt",
        "assets/../../outside.txt",
        "assets//outside.txt",
        "CON.png",
        "assets/LPT1.txt",
        "name.",
        "name ",
        "bad*.png",
    ] {
        let unsafe_file = vec![(unsafe_name.to_owned(), vec![1])];
        assert!(
            validate_package_file_names(&unsafe_file).is_err(),
            "unsafe package path {unsafe_name:?} was accepted"
        );
    }
    let file_directory_collision = vec![
        ("runtime.js".to_owned(), vec![1]),
        ("RUNTIME.JS/clip.mp4".to_owned(), vec![2]),
    ];
    assert!(validate_package_file_names(&file_directory_collision).is_err());
    assert!(package_paths_collide("media", "Media/clip.mp4"));

    let dir = temp();
    let sentinel = dir.join("keep.txt");
    fs::write(&sentinel, b"keep").unwrap();
    assert!(write_package(&dir, &file_directory_collision, "collision", "project").is_err());
    assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
    assert!(!dir.join("media").exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn malformed_or_unsafe_ownership_marker_never_authorizes_a_destination() {
    let dir = temp();
    let outside = dir
        .parent()
        .unwrap()
        .join(format!("neoflash-marker-outside-{}", std::process::id()));
    fs::write(&outside, b"outside").unwrap();
    fs::write(dir.join("owned.txt"), b"owned").unwrap();

    for files in [
        serde_json::json!(["../outside.txt"]),
        serde_json::json!(["C:outside.txt"]),
        serde_json::json!(["safe.txt", 42]),
        serde_json::json!(["safe.txt", "SAFE.TXT"]),
        serde_json::json!(["tree", "tree/child.txt"]),
    ] {
        fs::write(
            dir.join(MARKER),
            serde_json::to_vec(&serde_json::json!({
                "generator": "NeoFlash",
                "format_version": 1,
                "kind": "project",
                "project": "unsafe marker",
                "files": files,
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(read_neoflash_marker_files(&dir).is_none());
        assert!(matches!(
            preflight_package_output_dir(&dir),
            Err(ExportError::Destination(_))
        ));
    }

    assert_eq!(fs::read(&outside).unwrap(), b"outside");
    fs::remove_file(outside).unwrap();
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn package_destination_preflight_matches_write_ownership_rules() {
    let empty = temp();
    preflight_package_output_dir(&empty).unwrap();

    let managed = temp();
    let package = vec![("index.html".to_owned(), b"managed".to_vec())];
    write_package(&managed, &package, "managed", "project").unwrap();
    preflight_package_output_dir(&managed).unwrap();

    let banner = temp();
    fs::write(
        banner.join("index.html"),
        "<meta name=\"ad.size\" content=\"width=300,height=250\"><div id=\"nf-ad\"></div><script>window.clickTag='';</script>",
    )
    .unwrap();
    preflight_package_output_dir(&banner).unwrap();

    let unowned = temp();
    fs::write(unowned.join("keep.txt"), b"unowned").unwrap();
    assert!(matches!(
        preflight_package_output_dir(&unowned),
        Err(ExportError::Destination(_))
    ));

    for path in [empty, managed, banner, unowned] {
        fs::remove_dir_all(path).unwrap();
    }
}

#[test]
fn temporary_path_guard_cleans_files_and_directories_on_early_return() {
    let dir = temp();
    let file = dir.join("temporary.bin");
    fs::write(&file, b"temporary").unwrap();
    {
        let _guard = TemporaryPathGuard::new(file.clone());
    }
    assert!(!file.exists());

    let nested = dir.join("temporary-dir");
    fs::create_dir_all(nested.join("nested")).unwrap();
    fs::write(nested.join("nested/file.bin"), b"temporary").unwrap();
    {
        let _guard = TemporaryPathGuard::new(nested.clone());
    }
    assert!(!nested.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn assets_folder_extracts_large_media_and_preserves_each_video_source() {
    use neoflash_core::{ResourceUnit, TimelineVideoSpan, VideoDeploymentMode};

    let dir = temp();
    let _cleanup = TemporaryPathGuard::new(dir.clone());
    runtime(&dir);
    let cfg = HtmlPublishConfig {
        assets_folder: true,
        ..HtmlPublishConfig::clean_publish_default()
    };
    let publish = |project: &Project| {
        let prepared = prepare_with_config(
            project,
            &dir,
            FontExportPolicy::Embed,
            AudioExportPolicy::Original,
            Some(&cfg),
        )
        .unwrap();
        let package =
            assemble_with_config(project, &prepared, &SizeLevel::Balanced, Some(&cfg), None)
                .unwrap();
        let files: std::collections::BTreeMap<_, _> = package.files.into_iter().collect();
        let json = std::str::from_utf8(&files["bundle.js"])
            .unwrap()
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap();
        let bundle: serde_json::Value = serde_json::from_str(json).unwrap();
        let published: Project = serde_json::from_value(bundle["project"].clone()).unwrap();
        published.validate_published_bundle().unwrap();
        assert_eq!(
            bundle["video_manifest"],
            serde_json::to_value(published.video_manifest_entries()).unwrap()
        );
        (files, bundle, published)
    };

    let mut project = Project::blank();
    project.set_large_bundle(true);
    let clip = b"\0\0\0\x18ftypisom\0\0\0\0isommp42";
    let sound = vec![0x51; neoflash_core::MAX_RESOURCE_BYTES + 1];
    project.resources.extend([
        ResourceUnit::from_bytes("clip", "video/clip.mp4", "video/mp4", clip).unwrap(),
        ResourceUnit::new_large("sound", "audio/long", "Audio/WAV", &sound).unwrap(),
        ResourceUnit::from_bytes("chime", "audio/chime.mp3", "audio/mpeg", b"sound").unwrap(),
        ResourceUnit::from_bytes("echo", "audio/echo.mp3", "audio/mpeg", b"sound").unwrap(),
    ]);
    project.symbols[0].timeline.layers[0].keyframes[0].video =
        Some(TimelineVideoSpan::embedded("clip"));
    project.upgrade_format_for_features();
    assert_eq!(project.format_version, 9);
    {
        let (files, bundle, published) = publish(&project);
        assert_eq!(published.format_version, 11);
        let urls = &bundle["asset_urls"];
        let path = urls["audio/long"].as_str().unwrap();
        assert!(path.starts_with("assets/long-") && path.ends_with(".wav"));
        assert_eq!(files[path], sound);
        assert!(published.resource("sound").unwrap().data_base64.is_empty());
        assert_eq!(urls["audio/chime.mp3"], urls["audio/echo.mp3"]);
        assert_eq!(files[urls["audio/chime.mp3"].as_str().unwrap()], b"sound");
        assert_eq!(
            files
                .keys()
                .filter(|name| name.starts_with("assets/"))
                .count(),
            3
        );
        assert_eq!(
            project
                .resource("sound")
                .unwrap()
                .decoded_bundle_slice()
                .unwrap(),
            sound
        );
    }

    project.resources.retain(|r| r.is_video());
    let stream = "https://cdn.example.com/clip.mp4";
    let timeline = &mut project.symbols[0].timeline;
    timeline.frame_count = 3;
    let keys = &mut timeline.layers[0].keyframes;
    for (frame, span) in [
        (
            1,
            TimelineVideoSpan {
                resource: "clip".into(),
                deployment: VideoDeploymentMode::External,
                ..Default::default()
            },
        ),
        (2, TimelineVideoSpan::progressive("clip", stream)),
    ] {
        let mut key = keys[0].clone();
        key.frame = frame;
        key.video = Some(span);
        keys.push(key);
    }
    project.upgrade_format_for_features();
    let (files, bundle, published) = publish(&project);
    let entries = published.video_manifest_entries();
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries[0].source.url_or_path,
        bundle["asset_urls"]["video/clip.mp4"]
    );
    assert_eq!(files[&entries[0].source.url_or_path], clip);
    assert_eq!(entries[1].source.url_or_path, "assets/video/clip.mp4");
    assert_eq!(files["assets/video/clip.mp4"], clip);
    assert!(entries[2].requires_network_cors && !entries[2].requires_external_file);
    assert_eq!(entries[2].source.url_or_path, stream);
}

#[test]
fn large_bundle_font_survives_css_extraction() {
    let dir = temp();
    let _cleanup = TemporaryPathGuard::new(dir.clone());
    runtime(&dir);
    let mut project = Project::blank();
    project.set_large_bundle(true);
    let mut font = include_bytes!("../../neoflash-ui/assets/fonts/Inter-Regular.ttf").to_vec();
    font.resize(neoflash_core::MAX_RESOURCE_BYTES + 1, 0);
    project.resources.push(
        neoflash_core::ResourceUnit::new_large("font", "fonts/Large.ttf", "font/ttf", &font)
            .unwrap(),
    );
    let prepared = prepare(
        &project,
        &dir,
        FontExportPolicy::Embed,
        AudioExportPolicy::Original,
    )
    .unwrap();
    assert!(
        prepared
            .published
            .resource("font")
            .unwrap()
            .data_base64
            .is_empty()
    );
    let encoded = prepared
        .fonts
        .css_rules
        .split_once("data:font/ttf;base64,")
        .unwrap()
        .1
        .split_once("')")
        .unwrap()
        .0;
    assert_eq!(STANDARD.decode(encoded).unwrap(), font);
}

#[test]
fn empty_external_video_still_rejects_generated_package_path_collision() {
    let dir = temp();
    let runtime_dir = dir.join("runtime");
    runtime(&runtime_dir);
    let output_dir = dir.join("output");

    let mut project = Project::blank();
    project.format_version = 11;
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes("video", "index.html", "video/mp4", &[]).unwrap(),
    );
    project.symbols[0].timeline.layers[0].keyframes[0].video = Some(
        neoflash_core::TimelineVideoSpan::external("video", "index.html"),
    );
    project.validate().unwrap();

    let error = export_project_with_config(
        &project,
        &output_dir,
        &runtime_dir,
        &PublishOptions::default(),
        &HtmlPublishConfig::clean_publish_default(),
    )
    .unwrap_err();
    assert!(
        error
            .to_string()
            .contains("collides with a generated package file"),
        "got: {error}"
    );
    assert!(
        !output_dir.exists(),
        "failed preflight must not write output"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn package_case_only_asset_rename_never_deletes_the_new_file() {
    let dir = temp();
    let first = vec![
        ("Media/clip.mp4".to_owned(), b"old".to_vec()),
        ("index.html".to_owned(), b"first".to_vec()),
    ];
    write_package(&dir, &first, "case rename", "project").unwrap();

    let second = vec![
        ("media/clip.mp4".to_owned(), b"new".to_vec()),
        ("index.html".to_owned(), b"second".to_vec()),
    ];
    write_package(&dir, &second, "case rename", "project").unwrap();
    assert_eq!(fs::read(dir.join("media/clip.mp4")).unwrap(), b"new");
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn package_commit_rolls_back_files_replaced_before_a_late_rename_failure() {
    let dir = temp();
    let first_target = dir.join("first.js");
    let second_target = dir.join("second.js");
    let first_temp = dir.join(".first.js.staged");
    let missing_second_temp = dir.join(".second.js.missing");
    fs::write(&first_target, b"old first").unwrap();
    fs::write(&second_target, b"old second").unwrap();
    fs::write(&first_temp, b"new first").unwrap();

    let err = commit_staged_files_atomically(&[
        (first_temp, first_target.clone()),
        (missing_second_temp, second_target.clone()),
    ])
    .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(fs::read(&first_target).unwrap(), b"old first");
    assert_eq!(fs::read(&second_target).unwrap(), b"old second");
    assert!(
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .all(|entry| !entry.file_name().to_string_lossy().contains(".backup")),
        "rollback must not leak backup files"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn package_commit_rejects_a_directory_target_before_replacing_any_file() {
    let dir = temp();
    let initial = vec![
        ("app.js".to_owned(), b"old app".to_vec()),
        ("index.html".to_owned(), b"old index".to_vec()),
    ];
    write_package(&dir, &initial, "initial", "project").unwrap();
    let old_marker = fs::read(dir.join(MARKER)).unwrap();
    fs::create_dir(dir.join("blocked.js")).unwrap();

    let replacement = vec![
        ("app.js".to_owned(), b"new app".to_vec()),
        (
            "new-assets/clip.js".to_owned(),
            b"new nested asset".to_vec(),
        ),
        ("blocked.js".to_owned(), b"must fail".to_vec()),
        ("index.html".to_owned(), b"new index".to_vec()),
    ];
    assert!(write_package(&dir, &replacement, "replacement", "project").is_err());
    assert_eq!(fs::read(dir.join("app.js")).unwrap(), b"old app");
    assert_eq!(fs::read(dir.join("index.html")).unwrap(), b"old index");
    assert_eq!(fs::read(dir.join(MARKER)).unwrap(), old_marker);
    assert!(dir.join("blocked.js").is_dir());
    assert!(
        !dir.join("new-assets").exists(),
        "failed commit must remove directories created only for staged files"
    );
    assert!(
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .all(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                !name.starts_with('.') || !name.contains(".neoflash-")
            }),
        "failed package commit must clean staging files"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[cfg(not(target_os = "windows"))]
#[test]
fn single_file_commit_uses_direct_atomic_replace_without_a_backup_name() {
    let dir = temp();
    // Valid on common Unix filesystems, but appending the transaction backup suffix would exceed
    // NAME_MAX. A successful replacement therefore proves the one-file direct path was used.
    let target = dir.join("x".repeat(240));
    let staged = dir.join(".staged");
    fs::write(&target, b"old").unwrap();
    fs::write(&staged, b"new").unwrap();

    commit_staged_files_atomically(&[(staged.clone(), target.clone())]).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"new");
    assert!(!staged.exists());
    assert!(
        fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .all(|entry| !entry.file_name().to_string_lossy().contains(".backup"))
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn export_escapes_title_and_keeps_sources_external() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);
    let mut project = Project::blank();
    project.name = "</title><script>alert('x')</script>".into();
    project.format_version = 3;
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "sample",
            "data/sample.txt",
            "text/plain",
            b"</script>portable data",
        )
        .unwrap(),
    );
    let output = dir.join("output");
    export_project(&project, &output, &rt).unwrap();
    let html = fs::read_to_string(output.join("index.html")).unwrap();
    assert!(html.contains("&lt;/title&gt;&lt;script&gt;"));
    assert!(!html.contains("<script>alert"));
    assert!(
        fs::read_to_string(output.join("bundle.js"))
            .unwrap()
            .contains("AGFzbQEAAAA=")
    );
    assert!(!html.contains("https://"));
    assert!(html.find("src=\"path.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"net.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"external.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"bitmap.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"text.js\"").unwrap() < html.find("src=\"display.js\"").unwrap());
    assert!(html.find("src=\"text-input.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"filters.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(
        html.find("src=\"audio-formats.js\"").unwrap() < html.find("src=\"audio.js\"").unwrap()
    );
    assert!(html.find("src=\"audio.js\"").unwrap() < html.find("src=\"video.js\"").unwrap());
    assert!(html.find("src=\"video.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"xml.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"loader.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"amf.js\"").unwrap() < html.find("src=\"storage.js\"").unwrap());
    assert!(html.find("src=\"storage.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(html.find("src=\"air.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap());
    assert!(
        html.find("src=\"as3-net-sys.js\"").unwrap() < html.find("src=\"runtime.js\"").unwrap()
    );
    assert!(
        html.find("src=\"as3-media-events.js\"").unwrap()
            < html.find("src=\"runtime.js\"").unwrap()
    );
    assert!(
        fs::read_to_string(output.join("air.js"))
            .unwrap()
            .contains("NeoFlashAIR")
    );
    assert!(
        fs::read_to_string(output.join("as3-media-events.js"))
            .unwrap()
            .contains("NeoFlashAS3MediaEvents")
    );
    let bundle = fs::read_to_string(output.join("bundle.js")).unwrap();
    assert!(bundle.contains("PC9zY3JpcHQ+cG9ydGFibGUgZGF0YQ=="));
    assert!(
        !output.join("data/sample.txt").exists(),
        "resource bytes stay in the portable bundle, without filesystem path writes"
    );
    assert!(
        fs::read_to_string(output.join("net.js"))
            .unwrap()
            .contains("NeoFlashNet")
    );
    assert!(
        fs::read_to_string(output.join("external.js"))
            .unwrap()
            .contains("NeoFlashExternal")
    );
    assert!(
        fs::read_to_string(output.join("path.js"))
            .unwrap()
            .contains("isPointInStroke")
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn size_levels_change_delivery_and_leave_out_only_unnamed_families() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);
    let banner = Project::blank();
    let out = dir.join("out");
    let publish = |project: &Project, size: SizeLevel| {
        let options = PublishOptions {
            fonts: FontExportPolicy::Embed,
            size,
            audio: AudioExportPolicy::Original,
        };
        export_project_with_options(project, &out, &rt, &options).unwrap();
        let bundle = fs::read_to_string(out.join("bundle.js")).unwrap();
        let html = fs::read_to_string(out.join("index.html")).unwrap();
        (bundle, html)
    };

    let (bundle, _) = publish(&banner, SizeLevel::Full);
    assert!(bundle.contains("\"wasm\":\"AGFzbQEAAAA=\"") && !out.join(WASM_FILE).exists());

    let (bundle, _) = publish(&banner, SizeLevel::Balanced);
    assert!(
        bundle.contains("\"wasm_url\":\"neoflash_web_bg.wasm\"") && !bundle.contains("\"wasm\":")
    );
    assert!(out.join(WASM_FILE).exists() && out.join("air.js").exists());

    // A banner without scripts drops every script family but keeps sound and video transport.
    let (bundle, html) = publish(&banner, SizeLevel::Compact);
    for gone in [
        "air.js",
        "as3-fte-3d.js",
        "as2-object.js",
        "xml.js",
        "timers.js",
    ] {
        assert!(
            !out.join(gone).exists() && !html.contains(gone),
            "{gone} left out"
        );
    }
    for kept in [
        "net.js",
        "byte-array.js",
        "audio.js",
        "display.js",
        "runtime.js",
        WASM_FILE,
    ] {
        assert!(out.join(kept).exists(), "{kept} kept");
    }
    assert!(
        !bundle.contains("\"program\":"),
        "a project without scripts ships no prelude"
    );
    assert!(bundle.contains("\"level\":\"compact\"") && bundle.contains("AIR desktop APIs"));

    let mut fte = Project::blank();
    let root = fte.root.clone();
    fte.symbol_mut(&root)
        .unwrap()
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source:
                    "import flash.text.engine.ElementFormat;\ntrace(new ElementFormat().fontSize);"
                        .into(),
            },
        });
    publish(&fte, SizeLevel::Compact);
    assert!(out.join("as3-fte-3d.js").exists() && out.join("xml.js").exists());
    assert!(!out.join("air.js").exists() && !out.join("as3-net-sys.js").exists());

    let (bundle, html) = publish(
        &banner,
        SizeLevel::Shared("https://cdn.example.com/nf/".into()),
    );
    let mut files: Vec<_> = fs::read_dir(&out)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    assert_eq!(
        files,
        ["README.txt", "bundle.js", "index.html", MODULE_FILE, MARKER],
        "stale runtime files are removed"
    );
    assert!(html.contains("src=\"https://cdn.example.com/nf/runtime-id.js\""));
    assert!(
        html.contains("src=\"bundle.js\"")
            && html.contains("src=\"https://cdn.example.com/nf/air.js\"")
    );
    assert!(bundle.contains("\"wasm_url\":\"https://cdn.example.com/nf/neoflash_web_bg.wasm\""));
    assert!(bundle.contains("\"runtime_id\":\""));

    let shared = dir.join("shared");
    export_shared_runtime(&shared, &rt).unwrap();
    let id = fs::read_to_string(shared.join(RUNTIME_ID_FILE)).unwrap();
    let bundle_id = bundle
        .split("\"runtime_id\":\"")
        .nth(1)
        .unwrap()
        .split('"')
        .next()
        .unwrap();
    assert!(
        id.contains(bundle_id) && shared.join(WASM_FILE).exists() && shared.join("air.js").exists()
    );

    let estimates = estimate_publish_sizes(
        &banner,
        &rt,
        FontExportPolicy::Embed,
        "https://cdn.example.com/nf",
    )
    .unwrap();
    let names: Vec<_> = estimates.iter().map(|e| e.level.name()).collect();
    assert_eq!(names, ["full", "balanced", "compact", "shared"]);
    assert!(estimates[2].bytes < estimates[1].bytes && estimates[3].bytes < estimates[2].bytes);
    assert!(estimates[3].shared_runtime_bytes.unwrap() > estimates[1].bytes / 2);
    let totals = |folder: &Path| {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| {
                let data = fs::read(entry.unwrap().path()).unwrap();
                (1usize, data.len(), gzip_len(&data))
            })
            .fold((0, 0, 0), |sum, item| {
                (sum.0 + item.0, sum.1 + item.1, sum.2 + item.2)
            })
    };
    let shared_totals = totals(&shared);
    assert_eq!(estimates[3].shared_runtime_bytes, Some(shared_totals.1));
    assert_eq!(
        estimates[3].shared_runtime_gzip_bytes,
        Some(shared_totals.2)
    );
    for estimate in &estimates {
        publish(&banner, estimate.level.clone());
        assert_eq!(
            totals(&out),
            (estimate.files, estimate.bytes, estimate.gzip_bytes)
        );

        assert_eq!(
            estimate.parts.iter().map(|p| p.bytes).sum::<usize>(),
            estimate.bytes
        );
        assert!(estimate.gzip_bytes < estimate.bytes);
    }
    assert!(estimates[2].omitted_modules.contains(&"air.js".to_owned()));
    assert!(estimates[0].tradeoffs.is_empty() && !estimates[1].tradeoffs.is_empty());
    assert_eq!(
        estimate_publish_options(
            &banner,
            &rt,
            &PublishOptions {
                fonts: FontExportPolicy::Embed,
                size: SizeLevel::Shared(" https://cdn.example.com/nf/ ".into()),
                audio: AudioExportPolicy::Original,
            }
        )
        .unwrap(),
        estimates[3],
        "selected normalized options measure exactly what publication writes"
    );
    let (root_bundle, root_html) = publish(&banner, SizeLevel::Shared("/".into()));
    assert!(root_html.contains("src=\"/runtime-id.js\""));
    assert!(root_bundle.contains("\"wasm_url\":\"/neoflash_web_bg.wasm\""));
    // Rebuilding the runtime must change the identity expected by Shared publications.
    fs::write(rt.join(BINDINGS_FILE), "var NeoFlashWasm; // rebuilt").unwrap();
    let (rebuilt, _) = publish(&banner, SizeLevel::Shared("../runtime".into()));
    assert!(!rebuilt.contains(&format!("\"runtime_id\":\"{bundle_id}\"")));
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn estimates_cancel_and_invalid_options_fail_before_runtime_io() {
    let dir = temp();
    let rt = dir.join("runtime");
    let project = Project::blank();
    let invalid = PublishOptions {
        fonts: FontExportPolicy::Embed,
        size: SizeLevel::Shared("https://".into()),
        audio: AudioExportPolicy::Original,
    };
    assert!(matches!(
        export_project_with_options(&project, &dir.join("out"), &rt, &invalid),
        Err(ExportError::Options(_))
    ));
    assert!(matches!(
        estimate_publish_options(&project, &rt, &invalid),
        Err(ExportError::Options(_))
    ));
    assert!(!dir.join("out").exists());
    assert!(
        estimate_publish_levels_cancellable(
            &project,
            &rt,
            FontExportPolicy::Embed,
            &[SizeLevel::Full],
            || true
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(
        estimate_publish_levels_cancellable(&project, &rt, FontExportPolicy::Embed, &[], || false)
            .unwrap(),
        Some(vec![])
    );
    runtime(&rt);
    let mut checks = 0;
    assert!(
        estimate_publish_levels_cancellable(
            &project,
            &rt,
            FontExportPolicy::Embed,
            &[SizeLevel::Full, SizeLevel::Compact],
            || {
                checks += 1;
                checks >= 6
            }
        )
        .unwrap()
        .is_none()
    );
    assert_eq!(
        checks, 6,
        "cancellation stops compression without publishing a partial result"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn multiple_scenes_publish_one_main_timeline_with_scene_ranges() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);
    let mut project = Project::blank();
    project.format_version = 6;
    let mut second = project.symbols[0].clone();
    second.id = "scene-two".into();
    second.name = "Scene 2".into();
    second.timeline.frame_count = 4;
    second.timeline.layers[0].id = "scene-two-layer".into();
    second.timeline.scripts.push(neoflash_core::FrameScript {
        layer: None,
        frame: 1,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: "gotoAndStop(1, \"Scene 1\");".into(),
        },
    });
    project.scenes = vec![project.root.clone(), second.id.clone()];
    project.symbols.push(second);
    let output = dir.join("output");
    export_project(&project, &output, &rt).unwrap();
    let bundle = fs::read_to_string(output.join("bundle.js")).unwrap();
    let json = bundle
        .strip_prefix("globalThis.NeoFlashBundle = ")
        .and_then(|rest| rest.strip_suffix(";\n"))
        .unwrap();
    let bundle: serde_json::Value = serde_json::from_str(json).unwrap();
    let published: Project = serde_json::from_value(bundle["project"].clone()).unwrap();
    published.validate().unwrap();
    assert!(published.scenes.is_empty());
    assert_eq!(published.symbols.len(), 1);
    let root = published.symbol(&published.root).unwrap();
    assert_eq!(root.timeline.frame_count, 124);
    assert_eq!(root.timeline.scripts[0].frame, 121);
    assert_eq!(
        bundle["scenes"],
        serde_json::json!([
            {"name": "Scene 1", "start": 0, "frames": 120},
            {"name": "Scene 2", "start": 120, "frames": 4},
        ])
    );
    assert!(
        bundle["scripts"][0]["location"]
            .as_str()
            .unwrap()
            .starts_with("Scene 2 / frame 2"),
        "diagnostics keep the authored scene frame"
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn multiple_scenes_publish_with_independent_expansion_budgets() {
    use neoflash_core::{Element, ElementKind, InstancePlayback};
    let mut project = Project::blank();
    project.format_version = 6;
    let mut second = project.symbols[0].clone();
    second.id = "second".into();
    second.name = "Second".into();
    second.timeline.layers[0].id = "second-layer".into();
    project.scenes = vec![project.root.clone(), second.id.clone()];
    project.symbols.push(second);

    // Repeated component instances expand to 65,535 nodes per scene. A single
    // flattened root would be rejected by WebPlayer before any frame renders.
    for i in 0..15 {
        let mut component = Project::blank().symbols.remove(0);
        component.id = format!("component-{i}");
        component.timeline.layers[0].id = format!("component-layer-{i}");
        project.symbols.push(component);
    }
    for i in 0..project.symbols.len() - 1 {
        let next = project.symbols[(i + 1).max(2)].id.clone();
        let symbol = &mut project.symbols[i];
        symbol.timeline.layers[0].keyframes[0].elements = (0..2)
            .map(|child| Element {
                id: format!("item-{i}-{child}"),
                kind: ElementKind::Instance {
                    symbol_id: next.clone(),
                    playback: InstancePlayback::Independent,
                },
                ..Default::default()
            })
            .collect();
    }
    project.validate().unwrap();
    assert!(neoflash_core::flatten_scenes(&project).validate().is_err());
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);
    let output = dir.join("output");
    export_project(&project, &output, &rt).unwrap();
    let bundle = fs::read_to_string(output.join("bundle.js")).unwrap();
    let json = bundle
        .strip_prefix("globalThis.NeoFlashBundle = ")
        .unwrap()
        .strip_suffix(";\n")
        .unwrap();
    let bundle: serde_json::Value = serde_json::from_str(json).unwrap();
    let published = Project::from_published_bundle_json(&bundle["project"].to_string()).unwrap();
    assert_eq!(published.scenes, project.scenes);
    assert_eq!(bundle["scenes"][1]["start"], 120);
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn export_strips_authoring_guides() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);
    let mut project = Project::blank();
    project.format_version = neoflash_core::Guide::FORMAT_VERSION;
    project.symbols[0]
        .timeline
        .guides
        .push(neoflash_core::Guide {
            axis: neoflash_core::GuideAxis::Vertical,
            position: 123.,
        });
    let output = dir.join("output");
    export_project(&project, &output, &rt).unwrap();
    let bundle = fs::read_to_string(output.join("bundle.js")).unwrap();
    assert!(bundle.contains("NeoFlashBundle"));
    assert!(!bundle.contains("\"guides\""), "guides are authoring-only");
    assert_eq!(
        project.symbols[0].timeline.guides.len(),
        1,
        "source untouched"
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn refuses_unrelated_output_without_modifying_it() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);
    let out = dir.join("output");
    fs::create_dir_all(&out).unwrap();
    fs::write(out.join("index.html"), "existing work").unwrap();
    assert!(matches!(
        export_project(&Project::blank(), &out, &rt),
        Err(ExportError::Destination(_))
    ));
    assert_eq!(
        fs::read_to_string(out.join("index.html")).unwrap(),
        "existing work"
    );
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn missing_runtime_does_not_create_output() {
    let dir = temp();
    let out = dir.join("out");
    assert!(matches!(
        export_project(&Project::blank(), &out, &dir.join("missing")),
        Err(ExportError::MissingRuntime(_))
    ));
    assert!(!out.exists());
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn publication_maps_handlers_and_groups_identical_authored_origins() {
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 2;
    let source = "// ё\ntrace('mapped');\nthrow new Error('boom');";
    project.symbols[0].timeline.scripts = (0..2)
        .map(|frame| neoflash_core::FrameScript {
            layer: None,
            frame,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: source.into(),
            },
        })
        .collect();
    let program = neoflash_script::compile_project(&project).unwrap();
    let scripts = compile_scripts(&project, &program).unwrap();
    assert_eq!(scripts.len(), 1);
    let script = &scripts[0];
    assert_eq!(script.source_url, "neoflash-script-0.js");
    assert_eq!(script.location, "Shared script 1");
    assert_eq!(script.locations.len(), 2);
    assert!(script.locations[0].ends_with("frame 1"));
    assert!(script.locations[1].ends_with("frame 2"));
    assert_eq!(script.source_map.sources, ["Shared script 1"]);
    assert!(
        script
            .source_locations
            .iter()
            .any(|location| location.line == 3 && location.source == "Shared script 1")
    );
    // A duplicate invalid script must report errors, never index an absent compiled entry.
    for frame in &mut project.symbols[0].timeline.scripts {
        frame.script.source = "var = ;".into();
    }
    assert!(matches!(
        compile_scripts(&project, &program),
        Err(ExportError::Scripts(_))
    ));
}

#[test]
fn unsupported_script_blocks_export_before_writing() {
    let dir = temp();
    let out = dir.join("out");
    let mut project = Project::blank();
    project.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: "package example { public class Missing {} }".into(),
            },
        });
    assert!(matches!(
        export_project(&project, &out, &dir.join("missing")),
        Err(ExportError::Scripts(_))
    ));
    assert!(!out.exists());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn size_report_breaks_down_scenes_frames_symbols_fonts_resources_and_scripts() {
    let mut project = Project::demo();
    project.format_version = 7;
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "sfx-beep",
            "audio/beep.wav",
            "audio/wav",
            &[0u8; 44],
        )
        .unwrap(),
    );
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "img-dot",
            "images/dot.png",
            "image/png",
            b"\x89PNG\r\n\x1a\n",
        )
        .unwrap(),
    );
    project.sources.push(neoflash_core::SourceUnit {
            id: "src-util".into(),
            path: "AppHelper.as".into(),
            language: ScriptLanguage::ActionScript3,
            source: "package { public class AppHelper { public static function tag():String { return \"ok\"; } } }".into(),
        });
    project.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: "trace(AppHelper.tag());".into(),
            },
        });
    let report = format_size_report(&project).expect("size report succeeds");
    assert!(report.contains("NeoFlash Size Report —"));
    assert!(report.contains("Project Weight:"));
    assert!(report.contains("Scenes & Frames"));
    assert!(report.contains("Frame 1"));
    assert!(report.contains("Symbols"));
    assert!(report.contains("Fonts"));
    assert!(report.contains("Embedded Resources (Audio / Bitmaps / Data)"));
    assert!(report.contains("audio/beep.wav"));
    assert!(report.contains("Audio"));
    assert!(report.contains("images/dot.png"));
    assert!(report.contains("Bitmap"));
    assert!(report.contains("Scripts"));
    assert!(report.contains("AppHelper.as"));
    assert!(report.contains("Scripts Subtotal:"));
    let summary = compute_load_summary(&project).expect("load summary succeeds");
    assert_eq!(summary.scenes_count, 1);
    assert_eq!(summary.resources_count, 2);
    assert_eq!(summary.audio_count, 1);
    assert_eq!(summary.bitmap_count, 1);
    assert!(summary.summary_line().contains("Project weight:"));
    assert!(summary.summary_line().contains("Loads:"));

    // Internal `.fla` provenance archive chunks never ship in published HTML5 `bundle.js` or
    // inflate `LoadSummary` / `Size Report` resource counts (`T-516`).
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "fla-original-0",
            "legacy/source.fla.part0",
            "application/x-neoflash-fla-source",
            b"D0CF11E0A1B11AE1-PROVENANCE-BLOB",
        )
        .unwrap(),
    );
    let summary_with_prov = compute_load_summary(&project).expect("load summary strips provenance");
    assert_eq!(summary_with_prov.resources_count, 2);
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);
    let out = dir.join("out");
    let outcome = export_project_with_config_and_report(
        &project,
        &out,
        &rt,
        &PublishOptions::default(),
        &HtmlPublishConfig::default(),
    )
    .expect("single-pass export + report");
    assert_eq!(outcome.load_summary.resources_count, 2);
    let bundle_js = fs::read_to_string(out.join("bundle.js")).unwrap();
    let folder_bytes: usize = fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().metadata().unwrap().len() as usize)
        .sum();
    let data: serde_json::Value = serde_json::from_str(
        bundle_js
            .trim()
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .trim_end_matches(';'),
    )
    .unwrap();
    assert_eq!(outcome.load_summary.total_package_bytes, folder_bytes);
    assert_eq!(data["load_summary"]["total_package_bytes"], folder_bytes);
    assert!(
        outcome
            .size_report
            .starts_with(&format!("HTML5 folder: {folder_bytes} bytes"))
    );
    assert!(!bundle_js.contains("fla-original-0"));
    assert!(!bundle_js.contains("x-neoflash-fla-source"));
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn font_policies_embed_subset_and_convert_static_text_to_outlines() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let mut project = Project::demo();
    project.format_version = 7;
    let ttf_bytes = include_bytes!("../../neoflash-ui/assets/fonts/Inter-Regular.ttf");
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "font-neo",
            "fonts/NeoFont.ttf",
            "font/ttf",
            ttf_bytes,
        )
        .unwrap(),
    );
    // Set the demo text element to use NeoFont
    if let Some(elem) = project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .iter_mut()
        .find(|e| matches!(e.kind, ElementKind::Text { .. }))
        && let ElementKind::Text { font_family, .. } = &mut elem.kind
    {
        *font_family = "NeoFont".into();
    }

    // 1. Embed policy injects @font-face CSS and suppresses unembedded font warning
    let warnings = export_warnings(&project);
    assert!(
        !warnings.iter().any(|w| w.contains("NeoFont")),
        "embedded font resource suppresses missing-font warning: {warnings:?}"
    );
    let out_embed = dir.join("out-embed");
    export_project_with_policy(&project, &out_embed, &rt, FontExportPolicy::Embed).unwrap();
    let html_embed = fs::read_to_string(out_embed.join("index.html")).unwrap();
    let bundle_embed = fs::read_to_string(out_embed.join("bundle.js")).unwrap();
    assert!(bundle_embed.contains("@font-face"));
    assert!(bundle_embed.contains("font-family: \\\"NeoFont\\\""));
    assert!(!html_embed.contains("data:font/"));
    assert!(html_embed.contains("src=\"dom-layout.js\""));
    assert!(
        fs::read_to_string(out_embed.join("dom-layout.js"))
            .unwrap()
            .contains("NeoFlashDomLayout")
    );

    // 2. Subset policy subsets embedded font resource to used characters
    let out_subset = dir.join("out-subset");
    export_project_with_policy(&project, &out_subset, &rt, FontExportPolicy::Subset).unwrap();
    let bundle_subset: serde_json::Value = serde_json::from_str(
        fs::read_to_string(out_subset.join("bundle.js"))
            .unwrap()
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bundle_subset["fonts"]["policy"], "subset");
    assert_eq!(
        bundle_subset["fonts"]["subset_stats"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(
        bundle_subset["fonts"]["subset_stats"][0]["codepoint_count"]
            .as_u64()
            .unwrap()
            > 0
    );
    assert_eq!(
        bundle_subset["fonts"]["subset_stats"][0]["subset_applied"], true,
        "subset policy must emit a real SFNT/TTF subset for TrueType fonts"
    );
    assert!(
        bundle_subset["fonts"]["subset_stats"][0]["subset_bytes"]
            .as_u64()
            .unwrap()
            < bundle_subset["fonts"]["subset_stats"][0]["original_bytes"]
                .as_u64()
                .unwrap()
    );
    assert!(
        !bundle_subset["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|warning| warning
                .as_str()
                .is_some_and(|warning| warning.contains("complete browser-loadable font")))
    );

    // 3. Outlines policy converts static text placements into vector Path elements
    let out_outlines = dir.join("out-outlines");
    export_project_with_policy(&project, &out_outlines, &rt, FontExportPolicy::Outlines).unwrap();
    let bundle_outlines: serde_json::Value = serde_json::from_str(
        fs::read_to_string(out_outlines.join("bundle.js"))
            .unwrap()
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bundle_outlines["fonts"]["policy"], "outlines");
    assert!(
        bundle_outlines["fonts"]["outlined_elements"]
            .as_u64()
            .unwrap()
            >= 1
    );
    let published: Project = serde_json::from_value(bundle_outlines["project"].clone()).unwrap();
    assert!(
        !published.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .iter()
            .any(|e| matches!(e.kind, ElementKind::Text { .. })),
        "static text was converted to vector path outlines"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn font_subset_fallback_emits_explicit_per_font_diagnostics_without_stale_placeholder() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let mut project = Project::blank();
    project.format_version = 7;
    let ttf_bytes = include_bytes!("../../neoflash-ui/assets/fonts/Inter-Regular.ttf");
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "font-dyn-unbounded",
            "fonts/DynamicUnbounded.ttf",
            "font/ttf",
            ttf_bytes,
        )
        .unwrap(),
    );
    let dyn_fmt = neoflash_core::TextFormat {
        font: "DynamicUnbounded".to_owned(),
        size: 16.0,
        ..neoflash_core::TextFormat::default()
    };
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(neoflash_core::Element {
            id: "dyn-score".to_owned(),
            name: "score_txt".to_owned(),
            kind: ElementKind::TextBox {
                text: "0".to_owned(),
                width: 120.0,
                height: 28.0,
                format: dyn_fmt,
                word_wrap: false,
                multiline: false,
            },
            ..Default::default()
        });

    let out_dir = dir.join("out-fallback");
    export_project_with_policy(&project, &out_dir, &rt, FontExportPolicy::Subset).unwrap();
    let bundle: serde_json::Value = serde_json::from_str(
        fs::read_to_string(out_dir.join("bundle.js"))
            .unwrap()
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap(),
    )
    .unwrap();
    assert_eq!(bundle["fonts"]["subset_stats"][0]["subset_applied"], false);
    assert!(
        bundle["fonts"]["metrics"]["DynamicUnbounded"]["advances"]["77"]
            .as_u64()
            .is_some(),
        "preserved font must still export embedded portable font metrics"
    );
    let warnings: Vec<String> = bundle["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("DynamicUnbounded") && w.contains("Dynamic/Input")),
        "expected explicit per-font fallback warning, got: {warnings:?}"
    );
    assert!(
        !warnings.iter().any(|w| w.contains("not implemented yet")),
        "stale subsetting warning must never appear: {warnings:?}"
    );
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn selected_text_embedding_uses_authored_family_style_ranges_and_field_state() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let mut project = Project::blank();
    project.format_version = 7;
    let font_id = "font-book-bold";
    let font_bytes = include_bytes!("../../neoflash-ui/assets/fonts/Inter-Regular.ttf");
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            font_id,
            "fonts/Book Antiqua Bold.ttf",
            "font/ttf",
            font_bytes,
        )
        .unwrap(),
    );
    let metadata = serde_json::json!([{
        "id": font_id,
        "name": "Book Antiqua Bold",
        "family": "Book Antiqua",
        "style": "Bold",
        "ranges": [true, false, false, false, false, false, false, false],
        "extra_chars": "Ω",
        "export_for_actionscript": false,
        "class_name": ""
    }]);
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "font-embedding-metadata",
            "fonts/embedding.json",
            "application/json",
            &serde_json::to_vec(&metadata).unwrap(),
        )
        .unwrap(),
    );
    let mut format = neoflash_core::TextFormat {
        font: "Book Antiqua".to_owned(),
        size: 18.0,
        bold: true,
        ..neoflash_core::TextFormat::default()
    };
    format.set_field_options(Some(neoflash_core::AuthoredTextFieldOptions {
        embed_fonts: true,
        ..Default::default()
    }));
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(neoflash_core::Element {
            id: "embedded-field".to_owned(),
            name: "Headline".to_owned(),
            kind: ElementKind::TextBox {
                text: "AΩ".to_owned(),
                width: 180.0,
                height: 40.0,
                format,
                word_wrap: false,
                multiline: false,
            },
            ..Default::default()
        });
    project.validate().unwrap();
    assert!(has_embedded_font_face(
        &project,
        "Book Antiqua",
        true,
        false
    ));
    assert!(
        !export_warnings(&project)
            .iter()
            .any(|warning| warning.contains("requires embedded font"))
    );

    let mut subset_project = project.clone();
    let subset = apply_font_policy(&mut subset_project, FontExportPolicy::Subset);
    assert_eq!(subset.subset_stats.len(), 1);
    assert!(subset.subset_stats[0].subset_applied);
    assert!(subset.subset_stats[0].subset_bytes < subset.subset_stats[0].original_bytes);
    let subset_decoded = subset_project.resources[0].decoded_bytes().unwrap();
    assert_eq!(subset_decoded.len(), subset.subset_stats[0].subset_bytes);
    let parsed_subset = ab_glyph::FontRef::try_from_slice(&subset_decoded).unwrap();
    let parsed_orig = ab_glyph::FontRef::try_from_slice(font_bytes).unwrap();
    use ab_glyph::Font as _;
    assert_eq!(parsed_subset.glyph_id('A'), parsed_orig.glyph_id('A'));
    assert_eq!(parsed_subset.glyph_id('Ω'), parsed_orig.glyph_id('Ω'));
    assert_eq!(
        subset.subset_stats[0].codepoint_count, 28,
        "space + A-Z + the explicit custom Omega"
    );

    let mut non_sfnt_project = project.clone();
    non_sfnt_project.resources[0] = neoflash_core::ResourceUnit::from_bytes(
        font_id,
        "fonts/Book Antiqua Bold.woff2",
        "font/woff2",
        b"wOF2-mock-font-payload-that-is-not-sfnt-ttf",
    )
    .unwrap();
    let non_sfnt_subset = apply_font_policy(&mut non_sfnt_project, FontExportPolicy::Subset);
    assert!(!non_sfnt_subset.subset_stats[0].subset_applied);
    assert_eq!(
        non_sfnt_subset.subset_stats[0].original_bytes,
        non_sfnt_subset.subset_stats[0].subset_bytes
    );

    let out = dir.join("out-selected-font");
    export_project_with_policy(&project, &out, &rt, FontExportPolicy::Embed).unwrap();
    let html = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(!html.contains("data:font/"));
    let bundle: serde_json::Value = serde_json::from_str(
        fs::read_to_string(out.join("bundle.js"))
            .unwrap()
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap(),
    )
    .unwrap();
    let css_rules = bundle["fonts"]["css_rules"].as_str().unwrap();
    assert!(css_rules.contains("font-family: \"Book Antiqua\""));
    assert!(css_rules.contains("font-style: normal"));
    assert!(css_rules.contains("font-weight: 700"));
    assert!(!css_rules.contains("font-family: \"Book Antiqua Bold\""));
    let published: Project = serde_json::from_value(bundle["project"].clone()).unwrap();
    let ElementKind::TextBox { format, .. } = &published.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .find(|element| element.id == "embedded-field")
        .unwrap()
        .kind
    else {
        panic!("published embedded field missing");
    };
    assert!(
        format
            .field_options()
            .is_some_and(|options| options.embed_fonts)
    );

    let ElementKind::TextBox { format, .. } = &mut project.symbols[0].timeline.layers[0].keyframes
        [0]
    .elements
    .iter_mut()
    .find(|element| element.id == "embedded-field")
    .unwrap()
    .kind
    else {
        unreachable!();
    };
    format.italic = true;
    assert!(export_warnings(&project).iter().any(|warning| {
        warning.contains("Book Antiqua")
            && warning.contains("Bold Italic")
            && warning.contains("Properties ▸ Embed font ▸ Embedding…")
    }));

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn executable_publish_code_preserves_token_boundaries_templates_and_comments_when_minified() {
    let source = "const plus = x + +y;\nconst minus = x - -y;\nconst template = `first\n// this line is template data\n${value /* expression comment */}\nlast`;\nconst matcher = /\\/\\//;";
    let config = HtmlPublishConfig {
        minify: true,
        strict_mode: true,
        ..HtmlPublishConfig::clean_publish_default()
    };

    let (published, shift) = apply_js_publish_transforms(source, Some(&config));

    assert_eq!(shift.generated_lines, 1);
    assert_eq!(shift.first_line_columns, 0);
    assert_eq!(published, format!("\"use strict\";\n{source}"));
    assert!(published.contains("x + +y"));
    assert!(published.contains("x - -y"));
    assert!(published.contains("// this line is template data"));
    assert!(published.contains("/* expression comment */"));
}

#[test]
fn executable_publish_source_maps_follow_strict_prefix_and_same_line_removal() {
    let source = "const answer = value + 1;";
    let base_map = neoflash_script::build_source_map("author.js", source, source);
    let strict_config = HtmlPublishConfig {
        minify: true,
        strict_mode: true,
        ..HtmlPublishConfig::clean_publish_default()
    };
    let (strict_code, strict_shift) = apply_js_publish_transforms(source, Some(&strict_config));
    let strict_map = apply_publish_source_map_shift(&base_map, strict_shift);

    assert_eq!(strict_code, format!("\"use strict\";\n{source}"));
    assert!(
        strict_map
            .decode_segments()
            .iter()
            .all(|segment| segment.generated_line >= 1)
    );
    let mapped = strict_map
        .lookup_original_position(2, 1)
        .expect("first authored token remains mapped after strict prefix");
    assert_eq!(mapped.source, "author.js");
    assert_eq!((mapped.line, mapped.column), (1, 1));

    let same_line = "\"use strict\"; const answer = value + 1;";
    let same_line_map = neoflash_script::SourceMap::from_segments(
        None,
        vec!["author.js".into()],
        vec![source.into()],
        Vec::new(),
        vec![neoflash_script::SourceMappingSegment {
            generated_line: 0,
            generated_column: "\"use strict\"; ".encode_utf16().count(),
            source_index: 0,
            original_line: 0,
            original_column: 0,
            name_index: None,
        }],
    );
    let non_strict_config = HtmlPublishConfig {
        strict_mode: false,
        ..strict_config
    };
    let (non_strict_code, non_strict_shift) =
        apply_js_publish_transforms(same_line, Some(&non_strict_config));
    let non_strict_map = apply_publish_source_map_shift(&same_line_map, non_strict_shift);
    assert_eq!(non_strict_code, source);
    assert_eq!(non_strict_map.decode_segments()[0].generated_column, 0);
}

#[test]
fn html_publish_config_drives_clean_publish_preview_chrome_templates_scale_jpeg_maps_sprites_and_minify()
 {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let mut project = Project::demo();
    project.format_version = 3;
    let mut rgb = image::RgbImage::new(8, 8);
    for (x, y, px) in rgb.enumerate_pixels_mut() {
        *px = image::Rgb([(x * 28) as u8, (y * 28) as u8, ((x + y) * 16) as u8]);
    }
    let mut jpeg_high = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_high, 98);
    enc.encode_image(&image::DynamicImage::ImageRgb8(rgb))
        .unwrap();
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "photo-jpg",
            "images/photo.jpg",
            "image/jpeg",
            &jpeg_high,
        )
        .unwrap(),
    );

    let options = PublishOptions {
        fonts: FontExportPolicy::Embed,
        size: SizeLevel::Full,
        audio: AudioExportPolicy::Original,
    };

    // 1. Clean publish vs Preview chrome + individual HUD toggles
    let out_clean = dir.join("out-clean");
    let clean_cfg = HtmlPublishConfig::clean_publish_default();
    export_project_with_config(&project, &out_clean, &rt, &options, &clean_cfg).unwrap();
    let html_clean = fs::read_to_string(out_clean.join("index.html")).unwrap();
    assert!(html_clean.contains("<body data-clean=\"true\">"));
    assert!(html_clean.contains("<footer hidden>"));

    let out_hud = dir.join("out-hud");
    let hud_cfg = HtmlPublishConfig {
        single_file: false,
        asset_root: None,
        chrome: PlayerChromeConfig {
            clean: false,
            show_fps: false,
            show_dimensions: true,
            show_controls: false,
            show_load_summary: false,
            show_trace: true,
            ..PlayerChromeConfig::preview_default()
        },
        template: HtmlTemplate::Centered,
        scale_mode: HtmlScaleMode::NoScale,
        stage_align: HtmlStageAlign::BottomRight,
        allow_fullscreen: true,
        acceleration: HtmlAcceleration::GpuWebGl,
        loop_timeline: false,
        autoplay: false,
        preloader: false,
        source_maps: true,
        sprite_sheets: true,
        include_trace: false,
        minify: false,
        jpeg_quality: 30,
        strict_mode: true,
        assets_folder: false,
        include_html: true,
        sequence_policy: SequencePublishPolicy::KeepFrames,
        render_mode: neoflash_core::HtmlRenderMode::Canvas,
        breakpoints: Vec::new(),
        omit_file_fallback: false,
    };
    export_project_with_config(&project, &out_hud, &rt, &options, &hud_cfg).unwrap();
    let html_hud = fs::read_to_string(out_hud.join("index.html")).unwrap();
    assert!(!html_hud.contains("<body data-clean=\"true\">"));
    assert!(html_hud.contains("border-radius: 6px; overflow: hidden;"));
    assert!(html_hud.contains("Ideas in motion · 960×600"));
    assert!(html_hud.contains("id=\"fullscreen-toggle\""));
    assert!(html_hud.contains("<span id=\"status\" hidden></span>"));
    assert!(html_hud.contains("<div class=\"transport\" aria-label=\"Preview controls\" hidden>"));
    assert!(html_hud.contains("<span id=\"load-info\" hidden></span>"));
    assert!(
        !html_hud.contains(
            "id=\"trace\" role=\"status\" aria-live=\"polite\" aria-atomic=\"true\" hidden"
        )
    );
    assert!(html_hud.contains("id=\"loading\" role=\"status\" hidden style=\"display:none\""));

    let bundle_hud_raw = fs::read_to_string(out_hud.join("bundle.js")).unwrap();
    assert!(bundle_hud_raw.contains("\"stage_align\": \"bottom_right\""));
    assert!(bundle_hud_raw.contains("\"allow_fullscreen\": true"));
    assert!(bundle_hud_raw.ends_with(";\n"));
    assert!(
        bundle_hud_raw.lines().count() > 20,
        "minify: false pretty-prints bundle.js"
    );
    assert!(out_hud.join("bundle.js.map").is_file());
    assert!(out_hud.join("sprite_sheet.json").is_file());

    let bundle_json = bundle_hud_raw
        .strip_prefix("globalThis.NeoFlashBundle = ")
        .unwrap()
        .strip_suffix(";\n")
        .unwrap();
    let bundle_val: serde_json::Value = serde_json::from_str(bundle_json).unwrap();
    assert!(
        bundle_val["program"]["code"]
            .as_str()
            .unwrap()
            .ends_with("//# sourceMappingURL=bundle.js.map"),
        "the map belongs to the dynamically evaluated neoflash-project.js program"
    );
    let map: serde_json::Value =
        serde_json::from_slice(&fs::read(out_hud.join("bundle.js.map")).unwrap()).unwrap();
    assert_eq!(map["file"], "neoflash-project.js");
    assert_eq!(bundle_val["player_config"]["template"], "centered");
    assert_eq!(bundle_val["player_config"]["scale_mode"], "no_scale");
    assert_eq!(bundle_val["player_config"]["acceleration"], "gpu_web_gl");
    assert_eq!(bundle_val["player_config"]["loop_timeline"], false);
    assert_eq!(bundle_val["player_config"]["autoplay"], false);
    assert_eq!(bundle_val["player_config"]["preloader"], false);
    assert_eq!(bundle_val["player_config"]["include_trace"], false);
    assert_eq!(bundle_val["player_config"]["strict_mode"], true);
    assert_eq!(bundle_val["player_config"]["chrome"]["show_fps"], false);
    assert_eq!(
        bundle_val["player_config"]["chrome"]["show_dimensions"],
        true
    );

    let reencoded_b64 = bundle_val["project"]["resources"][0]["data_base64"]
        .as_str()
        .unwrap();
    let reencoded_bytes = STANDARD.decode(reencoded_b64).unwrap();
    assert!(
        reencoded_bytes.len() < jpeg_high.len(),
        "jpeg_quality=30 re-encodes JPEG to fewer bytes than quality=98 ({} < {})",
        reencoded_bytes.len(),
        jpeg_high.len()
    );

    // Verify background size estimate matches exact on-disk bytes for custom HtmlPublishConfig
    let est_hud =
        estimate_publish_options_cancellable_with_config(&project, &rt, &options, &hud_cfg, || {
            false
        })
        .unwrap()
        .unwrap();
    let totals = |folder: &Path| {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| {
                let data = fs::read(entry.unwrap().path()).unwrap();
                (1usize, data.len(), gzip_len(&data))
            })
            .fold((0, 0, 0), |sum, item| {
                (sum.0 + item.0, sum.1 + item.1, sum.2 + item.2)
            })
    };
    assert_eq!(
        totals(&out_hud),
        (est_hud.files, est_hud.bytes, est_hud.gzip_bytes)
    );

    // 2. include_html: false omits index.html and matches size estimate
    let mut no_html_cfg = clean_cfg.clone();
    no_html_cfg.include_html = false;
    let out_no_html = dir.join("out-no-html");
    export_project_with_config(&project, &out_no_html, &rt, &options, &no_html_cfg).unwrap();
    assert!(!out_no_html.join("index.html").exists());
    assert!(out_no_html.join("bundle.js").is_file());
    let est_no_html = estimate_publish_options_cancellable_with_config(
        &project,
        &rt,
        &options,
        &no_html_cfg,
        || false,
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        totals(&out_no_html),
        (est_no_html.files, est_no_html.bytes, est_no_html.gzip_bytes)
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn compact_and_balanced_packages_embed_file_protocol_wasm_fallback_for_authored_and_classic_fla_scenes()
 {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let manifest_dir = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir.join("../..");
    let mut scenes: Vec<(String, Project)> = vec![("demo".into(), Project::demo())];
    for rel in [
        "examples/fla-corpus/authored/nested-playback-as2/nested-playback-as2.fla",
        "examples/fla-corpus/authored/frame-scripts-as3/frame-scripts-as3.fla",
    ] {
        let path = workspace_root.join(rel);
        if path.is_file()
            && let Ok(proj) = neoflash_import::import_project(&path)
        {
            scenes.push((rel.to_owned(), proj));
        }
    }
    if let Ok(entries) = fs::read_dir(workspace_root.join("examples")) {
        let mut subdirs: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.file_name().is_none_or(|name| name != "fla-corpus"))
            .collect();
        subdirs.sort();
        'local_scan: for subdir in subdirs {
            let Ok(files) = fs::read_dir(&subdir) else {
                continue;
            };
            let mut candidates: Vec<_> = files
                .filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| {
                    p.is_file()
                        && p.extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("fla"))
                })
                .collect();
            candidates.sort();
            for cand in candidates {
                if neoflash_import::inspect(&cand).is_ok_and(|rep| {
                    rep.format == neoflash_import::ImportFormat::LegacyBinaryFla && rep.can_import
                }) && let Ok(proj) = neoflash_import::import_project(&cand)
                {
                    scenes.push(("local-binary-fla".to_owned(), proj));
                    break 'local_scan;
                }
            }
        }
    }
    assert!(
        scenes.len() >= 3,
        "expected demo plus at least two imported FLA scenes"
    );

    let totals = |folder: &Path| {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| {
                let data = fs::read(entry.unwrap().path()).unwrap();
                (1usize, data.len(), gzip_len(&data))
            })
            .fold((0, 0, 0), |sum, item| {
                (sum.0 + item.0, sum.1 + item.1, sum.2 + item.2)
            })
    };

    for (idx, (label, scene)) in scenes.iter().enumerate() {
        for level in [SizeLevel::Full, SizeLevel::Balanced, SizeLevel::Compact] {
            let out = dir.join(format!("scene-{idx}-{}", level.name()));
            let options = PublishOptions {
                fonts: FontExportPolicy::Embed,
                size: level.clone(),
                audio: AudioExportPolicy::Original,
            };
            let cfg = HtmlPublishConfig::clean_publish_default();
            export_project_with_config(scene, &out, &rt, &options, &cfg)
                .unwrap_or_else(|e| panic!("failed exporting {label} at {}: {e}", level.name()));
            let bindings = fs::read_to_string(out.join(BINDINGS_FILE)).unwrap();
            assert!(
                !bindings.contains("NeoFlashWasmBase64"),
                "neoflash_web.js stays pure JS glue without inline base64 WASM ({label}, {})",
                level.name()
            );
            if level.wasm_inline() {
                assert!(
                    !out.join(WASM_FALLBACK_FILE).exists(),
                    "Full level inlines wasm in bundle.js and omits neoflash_wasm_fallback.js ({label})"
                );
            } else {
                let expected_b64 =
                    STANDARD.encode(fs::read(out.join(WASM_FILE)).expect("wasm file"));
                let fallback = fs::read_to_string(out.join(WASM_FALLBACK_FILE))
                    .expect("neoflash_wasm_fallback.js");
                assert!(
                    fallback.contains(&format!(
                        "globalThis.NeoFlashWasmBase64 = \"{expected_b64}\";"
                    )),
                    "{} level must emit NeoFlashWasmBase64 in neoflash_wasm_fallback.js for direct file:// opening ({label})",
                    level.name()
                );
            }
            let est = estimate_publish_options_cancellable_with_config(
                scene,
                &rt,
                &options,
                &cfg,
                || false,
            )
            .unwrap()
            .unwrap();
            assert_eq!(
                totals(&out),
                (est.files, est.bytes, est.gzip_bytes),
                "size estimate matches published disk bytes for {label} ({})",
                level.name()
            );
        }
    }

    let shared_dir = dir.join("shared-runtime");
    export_shared_runtime(&shared_dir, &rt).unwrap();
    let shared_bindings = fs::read_to_string(shared_dir.join(BINDINGS_FILE)).unwrap();
    assert!(!shared_bindings.contains("NeoFlashWasmBase64"));
    let shared_fallback = fs::read_to_string(shared_dir.join(WASM_FALLBACK_FILE)).unwrap();
    assert!(
        shared_fallback.contains("globalThis.NeoFlashWasmBase64 = \"AGFzbQEAAAA=\";"),
        "shared runtime emits neoflash_wasm_fallback.js for local relative-path file:// setups"
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn export_desktop_app_creates_macos_windows_and_linux_launchers() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let project = Project::demo();
    let out_desktop = dir.join("desktop-out");
    let options = PublishOptions {
        fonts: FontExportPolicy::Embed,
        size: SizeLevel::Full,
        audio: AudioExportPolicy::Original,
    };
    let app_bundle = export_desktop_app(
        &project,
        &out_desktop,
        &rt,
        &options,
        &HtmlPublishConfig::clean_publish_default(),
    )
    .unwrap();
    assert!(app_bundle.ends_with("Ideas in motion.app"));
    assert!(app_bundle.join("Contents/Info.plist").is_file());
    let mac_launcher = app_bundle.join("Contents/MacOS/Ideas in motion");
    assert!(mac_launcher.is_file());
    let mac_text = fs::read_to_string(&mac_launcher).unwrap();
    assert!(mac_text.contains("../Resources/web"));
    assert!(mac_text.contains("open \"$DIR/index.html\""));
    assert!(
        app_bundle
            .join("Contents/Resources/web/index.html")
            .is_file()
    );
    let windows_launcher = out_desktop.join("Launch Ideas in motion.bat");
    assert!(windows_launcher.is_file());
    let windows_text = fs::read_to_string(&windows_launcher).unwrap();
    assert!(
        windows_text.contains("%~dp0Ideas in motion.app\\Contents\\Resources\\web\\index.html")
    );
    let linux_launcher = out_desktop.join("Launch Ideas in motion.sh");
    assert!(linux_launcher.is_file());
    let linux_text = fs::read_to_string(&linux_launcher).unwrap();
    assert!(linux_text.contains("if xdg-open \"$INDEX\"; then"));
    assert!(linux_text.contains("gio open \"$INDEX\""));
    assert!(linux_text.contains("Ideas in motion.app/Contents/Resources/web/index.html"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_ne!(
            fs::metadata(&mac_launcher).unwrap().permissions().mode() & 0o111,
            0
        );
        assert_ne!(
            fs::metadata(&linux_launcher).unwrap().permissions().mode() & 0o111,
            0
        );
        assert!(
            std::process::Command::new("/bin/sh")
                .args(["-n"])
                .arg(&linux_launcher)
                .status()
                .unwrap()
                .success()
        );
    }

    let html = fs::read_to_string(app_bundle.join("Contents/Resources/web/index.html")).unwrap();
    assert!(html.contains("<body data-clean=\"true\">"));

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn export_project_emits_stage_a11y_overlay_with_extended_aria_attributes() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let mut project = Project::blank();
    project.format_version = 9;
    let kf = &mut project.symbols[0].timeline.layers[0].keyframes[0];
    kf.elements.clear();
    kf.extended_accessibility.clear();

    kf.elements.push(neoflash_core::Element {
        id: "el-cta".into(),
        name: "play_btn".into(),
        transform: neoflash_core::Transform {
            x: 40.0,
            y: 120.0,
            ..neoflash_core::Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 140.0,
            height: 44.0,
            fill: [40, 80, 160, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        accessibility: Some(neoflash_core::Accessibility {
            name: "Launch Campaign".into(),
            description: "Starts the main mission".into(),
            role: neoflash_core::AccessibleRole::Button,
            tab_order: 2,
            disabled: false,
        }),
        ..neoflash_core::Element::default()
    });
    kf.elements.push(neoflash_core::Element {
        id: "el-banner".into(),
        name: "score_banner".into(),
        transform: neoflash_core::Transform {
            x: 40.0,
            y: 20.0,
            ..neoflash_core::Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 240.0,
            height: 32.0,
            fill: [20, 30, 40, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        accessibility: Some(neoflash_core::Accessibility {
            name: "Live Score".into(),
            description: "Current mission points".into(),
            role: neoflash_core::AccessibleRole::Image,
            tab_order: 1,
            disabled: false,
        }),
        ..neoflash_core::Element::default()
    });
    kf.extended_accessibility
        .push(neoflash_core::ExtendedAccessibility {
            element_id: "el-cta".into(),
            role: neoflash_core::ContentAccessibleRole::Button,
            shortcut: "Enter".into(),
            live: neoflash_core::AccessibilityLivePoliteness::Off,
            ..neoflash_core::ExtendedAccessibility::default()
        });
    kf.extended_accessibility
        .push(neoflash_core::ExtendedAccessibility {
            element_id: "el-banner".into(),
            role: neoflash_core::ContentAccessibleRole::Heading,
            live: neoflash_core::AccessibilityLivePoliteness::Polite,
            ..neoflash_core::ExtendedAccessibility::default()
        });

    let out = dir.join("a11y-export");
    export_project(&project, &out, &rt).unwrap();

    let html = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(
        html.contains("id=\"stage-a11y-overlay\""),
        "exported index.html must contain #stage-a11y-overlay"
    );
    assert!(html.contains("role=\"heading\""));
    assert!(html.contains("aria-label=\"Live Score\""));
    assert!(html.contains("aria-description=\"Current mission points\""));
    assert!(html.contains("aria-live=\"polite\""));
    assert!(html.contains("tabindex=\"1\""));
    assert!(html.contains("role=\"button\""));
    assert!(html.contains("aria-label=\"Launch Campaign\""));
    assert!(html.contains("aria-description=\"Starts the main mission\""));
    assert!(html.contains("aria-keyshortcuts=\"Enter\""));
    assert!(html.contains("tabindex=\"2\""));

    let banner_pos = html.find("data-element-id=\"el-banner\"").unwrap();
    let cta_pos = html.find("data-element-id=\"el-cta\"").unwrap();
    assert!(
        banner_pos < cta_pos,
        "tab_order=1 must precede tab_order=2 in #stage-a11y-overlay"
    );

    let bundle = fs::read_to_string(out.join("bundle.js")).unwrap();
    assert!(
        bundle.contains("\"extended_accessibility\""),
        "exported bundle.js must preserve extended_accessibility for runtime frame sync"
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn default_canvas_export_stays_byte_identical_and_dom_mode_supports_full_compact_shared_and_diagnostics()
 {
    fn collect_tree(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, cur: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(cur).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    let rel = path
                        .strip_prefix(base)
                        .unwrap()
                        .components()
                        .map(|c| c.as_os_str().to_string_lossy().into_owned())
                        .collect::<Vec<_>>()
                        .join("/");
                    out.insert(rel, fs::read(&path).unwrap());
                }
            }
        }
        let mut map = std::collections::BTreeMap::new();
        walk(root, root, &mut map);
        map
    }

    let dir = temp();
    let mock_rt = dir.join("mock-runtime");
    runtime(&mock_rt);
    let real_rt = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/web-runtime");
    let rt = if real_rt.join("neoflash_web_bg.wasm").is_file() {
        real_rt.as_path()
    } else {
        mock_rt.as_path()
    };

    // 1. Byte-identical Canvas default invariant across API entry points and T-292 example.
    let example_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/as3/06-dynamic-input-html-text.nflash");
    let example_project = Project::from_json(&fs::read_to_string(&example_path).unwrap()).unwrap();
    assert_eq!(
        example_project.html_render_mode(),
        neoflash_core::HtmlRenderMode::Canvas
    );

    for (tag, base_project) in [("demo", Project::demo()), ("t292_text", example_project)] {
        let out_default = dir.join(format!("{tag}-default"));
        let out_options = dir.join(format!("{tag}-options"));
        let out_html_opts = dir.join(format!("{tag}-html-opts"));
        let out_profile = dir.join(format!("{tag}-profile"));
        let out_roundtrip = dir.join(format!("{tag}-roundtrip"));

        export_project(&base_project, &out_default, &mock_rt).unwrap();
        export_project_with_options(
            &base_project,
            &out_options,
            &mock_rt,
            &PublishOptions::default(),
        )
        .unwrap();
        export_html_with_options(
            &base_project,
            &out_html_opts,
            &mock_rt,
            &HtmlExportOptions::default(),
        )
        .unwrap();
        export_project_with_profile(
            &base_project,
            &out_profile,
            &mock_rt,
            &PublishProfile::default(),
        )
        .unwrap();

        let orig_json = base_project.to_json().unwrap();
        let mut toggled = base_project.clone();
        toggled.set_html_render_mode(neoflash_core::HtmlRenderMode::Dom);
        assert_eq!(
            toggled.html_render_mode(),
            neoflash_core::HtmlRenderMode::Dom
        );
        toggled.set_html_render_mode(neoflash_core::HtmlRenderMode::Canvas);
        assert_eq!(
            toggled.html_render_mode(),
            neoflash_core::HtmlRenderMode::Canvas
        );
        assert_eq!(
            toggled.to_json().unwrap(),
            orig_json,
            "resetting render_mode to Canvas must leave .nflash JSON byte-identical"
        );
        export_project(&toggled, &out_roundtrip, &mock_rt).unwrap();

        let baseline = collect_tree(&out_default);
        assert_eq!(
            collect_tree(&out_options),
            baseline,
            "{tag}: options mismatch"
        );
        assert_eq!(
            collect_tree(&out_html_opts),
            baseline,
            "{tag}: html_options mismatch"
        );
        assert_eq!(
            collect_tree(&out_profile),
            baseline,
            "{tag}: default profile mismatch"
        );
        assert_eq!(
            collect_tree(&out_roundtrip),
            baseline,
            "{tag}: Dom->Canvas roundtrip mismatch"
        );

        let canvas_html = String::from_utf8(baseline["index.html"].clone()).unwrap();
        let canvas_bundle = String::from_utf8(baseline["bundle.js"].clone()).unwrap();
        assert!(!canvas_html.contains("data-render-mode=\"dom\""));
        assert!(!canvas_html.contains("<neoflash-stage"));
        assert!(!canvas_html.contains(".nf-dom-scene"));
        assert!(!canvas_bundle.contains("\"renderMode\""));
    }

    // 2. Explicit publish diagnostics for unsupported graphics (<canvas> islands) in DOM mode.
    let mut app_project = Project::demo();
    app_project.format_version = 7;
    app_project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(neoflash_core::Element {
            id: "glow-badge".into(),
            name: "glowBadge".into(),
            blend_mode: neoflash_core::BlendMode::Add,
            filters: vec![neoflash_core::FilterSpec::Blur {
                blur_x: 8.0,
                blur_y: 8.0,
                quality: 1,
            }],
            kind: ElementKind::Rectangle {
                width: 80.0,
                height: 36.0,
                fill: [64, 156, 255, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..neoflash_core::Element::default()
        });
    assert!(
        !export_warnings(&app_project)
            .iter()
            .any(|w| w.contains("DOM publish mode:")),
        "Canvas mode must not emit DOM island warnings"
    );
    let dom_diags = dom_publish_diagnostics(&app_project);
    assert_eq!(dom_diags.len(), 1);
    assert!(dom_diags[0].contains("bitmap filters"));
    assert!(dom_diags[0].contains("composited blend modes"));
    assert!(dom_diags[0].contains("scoped <canvas> islands"));

    app_project.set_html_render_mode(neoflash_core::HtmlRenderMode::Dom);
    assert!(
        export_warnings(&app_project)
            .iter()
            .any(|w| w.contains("scoped <canvas> islands")),
        "DOM mode must include explicit <canvas> island diagnostics in export_warnings"
    );

    // 3. DOM mode export across Full, Compact, and Shared runtime modes.
    let dom_full = dir.join("dom-full");
    export_html_with_options(&app_project, &dom_full, rt, &HtmlExportOptions::dom()).unwrap();

    let dom_shared_parent = dir.join("dom-shared");
    let shared_rt_dir = dom_shared_parent.join("shared_runtime");
    let dom_shared_app = dom_shared_parent.join("app");
    export_shared_runtime(&shared_rt_dir, rt).unwrap();
    let mut shared_opts = HtmlExportOptions::dom();
    shared_opts.options.size = SizeLevel::Shared("../shared_runtime".into());
    export_html_with_options(&app_project, &dom_shared_app, rt, &shared_opts).unwrap();

    let mut mode_dirs = vec![("full", dom_full), ("shared", dom_shared_app)];
    if rt == real_rt.as_path() {
        let dom_compact = dir.join("dom-compact");
        let mut compact_opts = HtmlExportOptions::dom();
        compact_opts.options.size = SizeLevel::Compact;
        export_html_with_options(&app_project, &dom_compact, rt, &compact_opts).unwrap();
        let wasm_bytes = fs::read(dom_compact.join("neoflash_web_bg.wasm")).unwrap();
        let wasm_ascii = String::from_utf8_lossy(&wasm_bytes);
        assert!(
            wasm_ascii.contains("object_text_input") && wasm_ascii.contains("object_click"),
            "Compact WASM stripping must retain DOM form/button entry points"
        );
        mode_dirs.push(("compact", dom_compact));
    }

    for (mode_name, mode_dir) in mode_dirs {
        let html = fs::read_to_string(mode_dir.join("index.html")).unwrap();
        let bundle = fs::read_to_string(mode_dir.join("bundle.js")).unwrap();
        assert!(
            html.contains("data-render-mode=\"dom\""),
            "{mode_name}: index.html missing data-render-mode=\"dom\""
        );
        assert!(
            html.contains("<neoflash-stage id=\"stage-dom-root\" data-render-mode=\"dom\""),
            "{mode_name}: index.html missing <neoflash-stage id=\"stage-dom-root\">"
        );
        assert!(
            html.contains(".nf-dom-canvas-island"),
            "{mode_name}: index.html missing DOM stylesheet"
        );
        assert!(
            bundle.contains("\"renderMode\":\"dom\"") && bundle.contains("\"render_mode\":\"dom\""),
            "{mode_name}: bundle.js missing renderMode/render_mode dom metadata"
        );
        assert!(
            bundle.contains("scoped <canvas> islands"),
            "{mode_name}: bundle.js warnings must preserve DOM island diagnostic"
        );
    }

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn t315_compile_and_html5_export_enforce_foreign_script_policy() {
    let dir = temp();
    let rt = dir.join("rt");
    runtime(&rt);

    let mut project = Project::blank();
    project.format_version = 6;
    project.script_language = Some(ScriptLanguage::TypeScript);
    project.also_compile_compatible_scripts = true;

    // 1. Primary TypeScript source compiles cleanly.
    project.sources.push(neoflash_core::SourceUnit {
        id: "src-ts".into(),
        path: "main.ts".into(),
        language: ScriptLanguage::TypeScript,
        source: "const stageTick: number = 42;\n".into(),
    });
    // 2. Compatible JavaScript frame script compiles with 1 warning when also_compile_compatible_scripts == true.
    project.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::JavaScript,
                source: "console.log('compat-js');".into(),
            },
        });
    // 3. Skipped foreign ActionScript 3.0 source & ActionScript 2.0 object script have INVALID syntax,
    //    yet MUST NOT block compile_project, check_project, or HTML5 publish!
    project.sources.push(neoflash_core::SourceUnit {
        id: "src-as3-broken".into(),
        path: "BrokenForeign.as".into(),
        language: ScriptLanguage::ActionScript3,
        source: "package { public class BrokenForeign { if ((( } }".into(),
    });
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(neoflash_core::Element {
            id: "el-btn".into(),
            name: "foreignBtn".into(),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 24.0,
                fill: [80, 120, 200, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            scripts: vec![neoflash_core::ObjectScript {
                event: neoflash_core::ObjectEvent::Click,
                script: Script {
                    language: ScriptLanguage::ActionScript2,
                    source: "var broken = );".into(),
                },
            }],
            ..neoflash_core::Element::default()
        });

    project.validate().unwrap();
    neoflash_script::compile_project(&project)
        .expect("skipped foreign AS3 source must not fail compile_project");
    neoflash_script::check_project(&project)
        .expect("skipped foreign AS3/AS2 scripts must not fail check_project");

    let warnings = export_warnings(&project);
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("Compiled as compatible language") && w.contains("JavaScript")),
        "expected compatible JS warning in export_warnings: {warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("Skipped when publishing") && w.contains("BrokenForeign.as")),
        "expected skipped AS3 source warning in export_warnings: {warnings:?}"
    );
    assert!(
        warnings
            .iter()
            .any(|w| w.contains("Skipped when publishing") && w.contains("ActionScript 2.0")),
        "expected skipped AS2 object script warning in export_warnings: {warnings:?}"
    );

    let out_compat = dir.join("ts-compat");
    export_project(&project, &out_compat, &rt)
        .expect("HTML5 publish succeeds while skipping foreign scripts");
    let bundle_compat = fs::read_to_string(out_compat.join("bundle.js")).unwrap();
    assert!(bundle_compat.contains("compat-js"));
    assert!(!bundle_compat.contains("public class BrokenForeign"));
    assert!(!bundle_compat.contains("var broken ="));

    // Turning off `also_compile_compatible_scripts` skips the JavaScript frame script too (even if broken!).
    project.also_compile_compatible_scripts = false;
    project.symbols[0].timeline.scripts[0].script.source = "let brokenJs = ;".into();
    neoflash_script::check_project(&project)
        .expect("skipped JS script must not fail check_project when compatible toggle is off");
    let out_strict = dir.join("ts-strict");
    export_project(&project, &out_strict, &rt)
        .expect("HTML5 publish succeeds when JS compatible toggle is off");
    let bundle_strict = fs::read_to_string(out_strict.join("bundle.js")).unwrap();
    assert!(!bundle_strict.contains("brokenJs"));

    // AS2 <-> AS1 compatible compilation also works with 1 warning.
    let mut as2_proj = Project::blank();
    as2_proj.format_version = 6;
    as2_proj.script_language = Some(ScriptLanguage::ActionScript2);
    as2_proj.also_compile_compatible_scripts = true;
    as2_proj.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript1,
                source: "stop();".into(),
            },
        });
    let as2_warnings = export_warnings(&as2_proj);
    assert!(
        as2_warnings.iter().any(
            |w| w.contains("Compiled as compatible language") && w.contains("ActionScript 1.0")
        ),
        "expected compatible AS1 warning: {as2_warnings:?}"
    );
    let out_as2 = dir.join("as2-compat");
    export_project(&as2_proj, &out_as2, &rt).expect("AS2 project with AS1 script exports cleanly");

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn t320_atomic_publish_and_secondary_exporters_edge_case_hardening() {
    let dir = temp();
    let rt = dir.join("rt");
    runtime(&rt);

    fn snapshot_dir(root: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
        fn walk(base: &Path, cur: &Path, out: &mut std::collections::BTreeMap<String, Vec<u8>>) {
            for entry in fs::read_dir(cur).unwrap() {
                let entry = entry.unwrap();
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, out);
                } else {
                    let rel = path
                        .strip_prefix(base)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/");
                    out.insert(rel, fs::read(&path).unwrap());
                }
            }
        }
        let mut out = std::collections::BTreeMap::new();
        if root.is_dir() {
            walk(root, root, &mut out);
        }
        out
    }

    // 1. `.DS_Store` in an otherwise empty output folder must not block HTML5 publish.
    let out_html = dir.join("html-out");
    fs::create_dir_all(&out_html).unwrap();
    fs::write(out_html.join(".DS_Store"), b"macos-finder-metadata").unwrap();

    let mut good_project = Project::demo();
    good_project.script_language = Some(ScriptLanguage::ActionScript3);
    good_project.upgrade_format_for_features();
    export_project(&good_project, &out_html, &rt)
        .expect("initial HTML5 publish succeeds over .DS_Store");
    assert!(out_html.join("index.html").is_file());
    assert!(out_html.join("bundle.js").is_file());
    assert!(out_html.join("neoflash-export.json").is_file());
    let good_snapshot = snapshot_dir(&out_html);

    // 2a. Failed publish due to blocking script compile error preserves `out_html` byte-for-byte.
    let mut broken_script_project = good_project.clone();
    broken_script_project.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: "var brokenSyntax = (;".into(),
            },
        });
    assert!(
        matches!(
            export_project(&broken_script_project, &out_html, &rt),
            Err(ExportError::Scripts(_))
        ),
        "syntax error must fail HTML5 export"
    );
    assert_eq!(
        snapshot_dir(&out_html),
        good_snapshot,
        "failed script compile must never wipe or partially overwrite existing output_dir"
    );

    // 2b. Failed publish due to missing WASM runtime preserves `out_html` byte-for-byte.
    let missing_rt = dir.join("no-such-runtime");
    assert!(export_project(&good_project, &out_html, &missing_rt).is_err());
    assert_eq!(
        snapshot_dir(&out_html),
        good_snapshot,
        "missing runtime failure must preserve existing output_dir"
    );

    // 2c. Failed `Web Banner · Native` publish (strict gzip budget) into existing HTML5 folder preserves `out_html`!
    let impossible_banner_opts = crate::BannerOptions {
        max_gzip_bytes: Some(8),
        max_raw_bytes: Some(16),
        ..crate::BannerOptions::default()
    };
    assert!(
        crate::export_native_banner_html(
            &good_project,
            out_html.join("index.html"),
            &impossible_banner_opts
        )
        .is_err()
    );
    assert_eq!(
        snapshot_dir(&out_html),
        good_snapshot,
        "failed banner preflight/budget must preserve existing HTML5 package untouched"
    );

    // 2d. Valid `Web Banner · Native` publish into existing HTML5 folder cleans up stale WASM/JS/manifest,
    //     and switching BACK to Standard HTML5 succeeds without NotOwnedExportDir!
    let banner_project = Project::blank();
    crate::export_native_banner_html(
        &banner_project,
        out_html.join("index.html"),
        &crate::BannerOptions::default(),
    )
    .expect("valid native banner overwrites owned HTML5 folder cleanly");
    assert!(out_html.join("index.html").is_file());
    assert!(
        !out_html.join("neoflash-export.json").exists(),
        "switching to native banner removes stale standard HTML5 manifest"
    );
    assert!(
        !out_html.join("bundle.js").exists(),
        "switching to native banner removes stale bundle.js"
    );
    export_project(&good_project, &out_html, &rt)
        .expect("switching back from native banner to standard HTML5 succeeds");
    assert!(out_html.join("bundle.js").is_file());

    // 2e. `export_desktop_app` refuses foreign non-empty target before creating `.app` and propagates DOM mode + breakpoints.
    let foreign_app_parent = dir.join("foreign-parent");
    let foreign_web_dir =
        foreign_app_parent.join(format!("{}.app/Contents/Resources/web", good_project.name));
    fs::create_dir_all(&foreign_web_dir).unwrap();
    fs::write(foreign_web_dir.join("important-user-file.txt"), b"keep-me").unwrap();
    assert!(
        export_desktop_app(
            &good_project,
            &foreign_app_parent,
            &rt,
            &PublishOptions::default(),
            &HtmlPublishConfig::clean_publish_default(),
        )
        .is_err(),
        "desktop app export must refuse overwriting foreign web folder"
    );
    assert_eq!(
        fs::read(foreign_web_dir.join("important-user-file.txt")).unwrap(),
        b"keep-me"
    );

    let mut dom_app_project = Project::blank();
    dom_app_project.set_html_render_mode(neoflash_core::HtmlRenderMode::Dom);
    let mut bp_settings = dom_app_project.publish_settings();
    bp_settings
        .breakpoints
        .push(neoflash_core::PublishBreakpoint {
            name: "mobile".into(),
            max_width: Some(600),
            scale_mode: Some("exactFit".into()),
            stage_width: Some(360),
            stage_height: Some(640),
            ..Default::default()
        });
    dom_app_project.set_publish_settings(&bp_settings);
    dom_app_project.upgrade_format_for_features();
    let clean_app_parent = dir.join("desktop-dom");
    let app_bundle = export_desktop_app(
        &dom_app_project,
        &clean_app_parent,
        &rt,
        &PublishOptions::default(),
        &HtmlPublishConfig::clean_publish_for_project(&dom_app_project),
    )
    .expect("DOM desktop app export succeeds");
    let app_html =
        fs::read_to_string(app_bundle.join("Contents/Resources/web/index.html")).unwrap();
    let app_bundle_js =
        fs::read_to_string(app_bundle.join("Contents/Resources/web/bundle.js")).unwrap();
    assert!(app_html.contains("data-render-mode=\"dom\""));
    assert!(app_bundle_js.contains("\"renderMode\":\"dom\""));
    assert!(app_bundle_js.contains("\"mobile\""));

    // 3. Adversarial Secondary Exporters Torture Suite (0-frame, 0x0 bounds, empty path, 0-stop & 1-stop gradients, >15 stops, NaN floats).
    let mut torture = Project::blank();
    torture.format_version = 6;
    torture.symbols[0].timeline.frame_count = 0; // edge-case 0-frame timeline in memory
    let empty_grad = neoflash_core::GradientPaint {
        kind: neoflash_core::GradientKind::Linear,
        stops: vec![],
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        spread: neoflash_core::GradientSpread::Extend,
        linear_rgb: false,
        focal_point_ratio: f64::NAN,
    };
    let one_stop_grad = neoflash_core::GradientPaint {
        kind: neoflash_core::GradientKind::Radial,
        stops: vec![neoflash_core::GradientStop {
            ratio: 128,
            color: [255, 80, 40, 255],
        }],
        matrix: [1.0, 0.0, 0.0, 1.0, 10.0, 10.0],
        spread: neoflash_core::GradientSpread::Extend,
        linear_rgb: false,
        focal_point_ratio: f64::NAN,
    };
    let many_stops_grad = neoflash_core::GradientPaint {
        kind: neoflash_core::GradientKind::Linear,
        stops: (0..20)
            .map(|i| neoflash_core::GradientStop {
                ratio: ((i * 255) / 19) as u8,
                color: [(i * 12) as u8, 100, 200, 255],
            })
            .collect(),
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        spread: neoflash_core::GradientSpread::Extend,
        linear_rgb: false,
        focal_point_ratio: 0.25,
    };
    torture.symbols[0].timeline.layers[0].keyframes[0].elements = vec![
        neoflash_core::Element {
            id: "zero-rect".into(),
            name: String::new(),
            kind: ElementKind::Rectangle {
                width: 0.0,
                height: 0.0,
                fill: [255, 0, 0, 255],
                stroke: [0, 0, 0, 255],
                stroke_width: 0.0,
            },
            ..neoflash_core::Element::default()
        },
        neoflash_core::Element {
            id: "empty-path".into(),
            name: String::new(),
            kind: ElementKind::Path {
                commands: vec![],
                fill_rule: neoflash_core::FillRule::NonZero,
                fill: [0, 255, 0, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..neoflash_core::Element::default()
        },
        neoflash_core::Element {
            id: "grad-0-stop".into(),
            name: String::new(),
            kind: ElementKind::PaintedPath {
                commands: vec![
                    neoflash_core::PathCommand::MoveTo { x: 0.0, y: 0.0 },
                    neoflash_core::PathCommand::LineTo { x: 40.0, y: 0.0 },
                    neoflash_core::PathCommand::LineTo { x: 40.0, y: 30.0 },
                    neoflash_core::PathCommand::Close,
                ],
                fill_rule: neoflash_core::FillRule::NonZero,
                fill: [20, 40, 60, 255],
                stroke: [10, 20, 30, 255],
                fill_gradient: Some(empty_grad),
                stroke_gradient: Some(one_stop_grad),
                stroke_width: 2.0,
            },
            ..neoflash_core::Element::default()
        },
        neoflash_core::Element {
            id: "grad-20-stops".into(),
            name: String::new(),
            kind: ElementKind::PaintedPath {
                commands: vec![
                    neoflash_core::PathCommand::MoveTo { x: 5.0, y: 5.0 },
                    neoflash_core::PathCommand::LineTo { x: 25.0, y: 5.0 },
                    neoflash_core::PathCommand::LineTo { x: 25.0, y: 25.0 },
                    neoflash_core::PathCommand::Close,
                ],
                fill_rule: neoflash_core::FillRule::NonZero,
                fill: [0, 0, 0, 255],
                stroke: [0, 0, 0, 0],
                fill_gradient: Some(many_stops_grad),
                stroke_gradient: None,
                stroke_width: 0.0,
            },
            ..neoflash_core::Element::default()
        },
    ];

    let mut valid_edge_project = Project::blank();
    valid_edge_project.format_version = 6;
    valid_edge_project.width = 64;
    valid_edge_project.height = 48;
    valid_edge_project.symbols[0].timeline.frame_count = 2;
    let valid_one_stop_grad = neoflash_core::GradientPaint {
        kind: neoflash_core::GradientKind::Radial,
        stops: vec![neoflash_core::GradientStop {
            ratio: 128,
            color: [255, 80, 40, 255],
        }],
        matrix: [1.0, 0.0, 0.0, 1.0, 10.0, 10.0],
        spread: neoflash_core::GradientSpread::Extend,
        linear_rgb: false,
        focal_point_ratio: 0.75,
    };
    let fifteen_stop_grad = neoflash_core::GradientPaint {
        kind: neoflash_core::GradientKind::Linear,
        stops: (0..15)
            .map(|i| neoflash_core::GradientStop {
                ratio: ((i * 255) / 14) as u8,
                color: [(i * 15) as u8, 100, 200, 255],
            })
            .collect(),
        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        spread: neoflash_core::GradientSpread::Extend,
        linear_rgb: false,
        focal_point_ratio: 0.25,
    };
    valid_edge_project.symbols[0].timeline.layers[0].keyframes[0].elements = vec![
        torture.symbols[0].timeline.layers[0].keyframes[0].elements[0].clone(), // 0x0 rect
        torture.symbols[0].timeline.layers[0].keyframes[0].elements[1].clone(), // empty path
        neoflash_core::Element {
            id: "grad-1-stop".into(),
            name: String::new(),
            kind: ElementKind::PaintedPath {
                commands: vec![
                    neoflash_core::PathCommand::MoveTo { x: 0.0, y: 0.0 },
                    neoflash_core::PathCommand::LineTo { x: 40.0, y: 0.0 },
                    neoflash_core::PathCommand::LineTo { x: 40.0, y: 30.0 },
                    neoflash_core::PathCommand::Close,
                ],
                fill_rule: neoflash_core::FillRule::NonZero,
                fill: [20, 40, 60, 255],
                stroke: [10, 20, 30, 255],
                fill_gradient: Some(valid_one_stop_grad.clone()),
                stroke_gradient: Some(valid_one_stop_grad),
                stroke_width: 2.0,
            },
            ..neoflash_core::Element::default()
        },
        neoflash_core::Element {
            id: "grad-15-stops".into(),
            name: String::new(),
            kind: ElementKind::PaintedPath {
                commands: vec![
                    neoflash_core::PathCommand::MoveTo { x: 5.0, y: 5.0 },
                    neoflash_core::PathCommand::LineTo { x: 25.0, y: 5.0 },
                    neoflash_core::PathCommand::LineTo { x: 25.0, y: 25.0 },
                    neoflash_core::PathCommand::Close,
                ],
                fill_rule: neoflash_core::FillRule::NonZero,
                fill: [0, 0, 0, 255],
                stroke: [0, 0, 0, 0],
                fill_gradient: Some(fifteen_stop_grad),
                stroke_gradient: None,
                stroke_width: 0.0,
            },
            ..neoflash_core::Element::default()
        },
    ];
    valid_edge_project.upgrade_format_for_features();
    valid_edge_project
        .validate()
        .expect("valid_edge_project passes validation");

    // 3a. SWF (valid 0x0 + empty-path + 1-stop + 15-stop succeeds; malformed torture fails preflight cleanly while preserving existing SWF!)
    let swf_path = dir.join("torture.swf");
    crate::publish_swf(
        &valid_edge_project,
        &swf_path,
        &crate::SwfPublishOptions::default(),
    )
    .expect("SWF export handles 0x0/empty-path/1-stop/15-stop cleanly");
    let swf_bytes = fs::read(&swf_path).unwrap();
    assert!(swf_bytes.starts_with(b"FWS") || swf_bytes.starts_with(b"CWS"));
    assert!(
        crate::publish_swf(&torture, &swf_path, &crate::SwfPublishOptions::default()).is_err(),
        "malformed torture project must fail SWF preflight cleanly without panicking"
    );
    assert_eq!(
        fs::read(&swf_path).unwrap(),
        swf_bytes,
        "failed SWF publish must preserve pre-existing SWF file untouched"
    );

    // 3b. Lottie JSON & dotLottie (1-stop gradient expands to >= 2 stops; malformed torture preserves existing JSON!)
    let lottie_json_path = dir.join("torture.json");
    crate::export_project_lottie(
        &valid_edge_project,
        &lottie_json_path,
        &crate::LottieOptions {
            format: crate::LottieFormat::Json,
            ..crate::LottieOptions::default()
        },
    )
    .expect("Lottie JSON export succeeds on 0x0 + empty-path + 1-stop + 15-stop");
    let lottie_text = fs::read_to_string(&lottie_json_path).unwrap();
    assert!(
        !lottie_text.contains("NaN"),
        "Lottie JSON must never contain NaN"
    );
    assert!(
        !lottie_text.contains("\"p\":0")
            && !lottie_text.contains("\"p\": 0")
            && !lottie_text.contains("\"p\":1,")
            && !lottie_text.contains("\"p\": 1,"),
        "Lottie JSON must expand 1-stop gradients to >= 2 stops"
    );
    let parsed_lottie: serde_json::Value = serde_json::from_str(&lottie_text).unwrap();
    assert!(parsed_lottie.get("layers").is_some());
    assert!(
        crate::export_project_lottie(
            &torture,
            &lottie_json_path,
            &crate::LottieOptions::default(),
        )
        .is_err()
    );
    assert_eq!(
        fs::read_to_string(&lottie_json_path).unwrap(),
        lottie_text,
        "failed Lottie export must preserve pre-existing JSON file untouched"
    );

    let dotlottie_path = dir.join("torture.lottie");
    crate::export_project_lottie(
        &valid_edge_project,
        &dotlottie_path,
        &crate::LottieOptions {
            format: crate::LottieFormat::DotLottie,
            ..crate::LottieOptions::default()
        },
    )
    .expect("dotLottie export succeeds");
    assert!(dotlottie_path.is_file());

    // 3c. FLA (XFL + Legacy Binary FLA)
    let fla_path = dir.join("torture.fla");
    crate::export_fla_with_profile(
        &valid_edge_project,
        crate::FlaTargetProfile::default(),
        &crate::FlaExportOptions::default(),
        &fla_path,
    )
    .expect("XFL FLA export succeeds on 0x0 + empty-path + 1-stop + 15-stop project");
    let valid_fla_bytes = fs::read(&fla_path).unwrap();
    assert!(!valid_fla_bytes.is_empty());
    assert!(
        crate::export_fla_with_profile(
            &torture,
            crate::FlaTargetProfile::default(),
            &crate::FlaExportOptions::default(),
            &fla_path,
        )
        .is_err()
    );
    assert_eq!(
        fs::read(&fla_path).unwrap(),
        valid_fla_bytes,
        "failed FLA export must preserve pre-existing FLA file untouched"
    );
    let (legacy_bytes, _) = crate::export_legacy_binary_fla_bytes(
        &valid_edge_project,
        crate::FlaTargetProfile::LegacyFlashCS4,
    )
    .expect("Legacy binary CS4 FLA export succeeds on 0x0 + empty-path + 1-stop + 15-stop project");
    assert!(!legacy_bytes.is_empty());

    // 3d. SVG (valid edge shapes + unvalidated torture shapes without NaN or panic)
    let svg_path = dir.join("torture.svg");
    crate::export_project_svg(
        &valid_edge_project,
        &svg_path,
        &crate::SvgOptions::default(),
    )
    .expect("SVG export succeeds on valid edge shapes");
    let _ = crate::export_project_svg(
        &torture,
        dir.join("raw-torture.svg"),
        &crate::SvgOptions::default(),
    );
    let svg_text = fs::read_to_string(&svg_path).unwrap();
    assert!(!svg_text.contains("NaN") && !svg_text.contains("inf"));

    // 3e. Image (PNG, WebP, AI)
    for (fmt, ext) in [
        (crate::ImageExportFormat::Png, "png"),
        (crate::ImageExportFormat::Webp, "webp"),
        (crate::ImageExportFormat::Ai, "ai"),
    ] {
        let img_path = dir.join(format!("torture.{ext}"));
        let mut img_opts = crate::ImageExportOptions::for_project(&valid_edge_project, 0);
        img_opts.format = fmt;
        crate::export_project_image(&valid_edge_project, &img_path, &img_opts)
            .unwrap_or_else(|e| panic!("Image export ({ext}) failed: {e}"));
        assert!(img_path.is_file());
        if ext == "ai" {
            let ai_text = fs::read_to_string(&img_path).unwrap();
            assert!(!ai_text.contains("NaN"));
        }
    }

    // 3f. Atlas (JSON)
    let atlas_path = dir.join("torture-atlas.json");
    crate::export_project_atlas(
        &valid_edge_project,
        &atlas_path,
        &crate::AtlasOptions::default(),
    )
    .expect("Atlas export succeeds on valid edge shapes");
    assert!(atlas_path.is_file());

    // 3g. Video (GIF + atomic preservation on error)
    let gif_path = dir.join("torture.gif");
    let mut gif_opts = crate::VideoOptions {
        format: crate::VideoFormat::Gif,
        ..crate::VideoOptions::default()
    };
    crate::export_project_video(&valid_edge_project, &gif_path, &gif_opts)
        .expect("GIF video export succeeds on valid edge project");
    let valid_gif_bytes = fs::read(&gif_path).unwrap();
    assert!(valid_gif_bytes.starts_with(b"GIF89a") || valid_gif_bytes.starts_with(b"GIF87a"));

    gif_opts.symbol = Some("missing-symbol-id".into());
    assert!(crate::export_project_video(&valid_edge_project, &gif_path, &gif_opts).is_err());
    assert_eq!(
        fs::read(&gif_path).unwrap(),
        valid_gif_bytes,
        "failed video export must preserve pre-existing GIF file untouched"
    );

    // 3h. Audio (NaN fade sanitized to valid WAV + atomic preservation on missing resource error)
    let nan_wav_path = dir.join("nan_fade.wav");
    crate::export_project_audio(
        &valid_edge_project,
        &nan_wav_path,
        &crate::AudioExportOptions {
            format: crate::AudioFormat::Wav,
            fade_out_seconds: f64::NAN,
            ..crate::AudioExportOptions::default()
        },
    )
    .expect("WAV export sanitizes NaN fade_out_seconds without panicking");
    assert!(fs::read(&nan_wav_path).unwrap().starts_with(b"RIFF"));

    let wav_path = dir.join("existing.wav");
    fs::write(&wav_path, b"PREEXISTING-WAV").unwrap();
    assert!(
        crate::export_project_audio(
            &valid_edge_project,
            &wav_path,
            &crate::AudioExportOptions {
                format: crate::AudioFormat::Wav,
                source: crate::AudioExportSource::Resource("missing-audio-res".into()),
                ..crate::AudioExportOptions::default()
            }
        )
        .is_err()
    );
    assert_eq!(
        fs::read(&wav_path).unwrap(),
        b"PREEXISTING-WAV",
        "failed audio export must preserve pre-existing audio file untouched"
    );

    // 3i. AEP (missing symbol must not create orphan `<stem>_Footage/` directory; valid edge project succeeds)
    let missing_aep_path = dir.join("missing_comp.json");
    assert!(
        crate::export_project_aep(
            &valid_edge_project,
            &missing_aep_path,
            &crate::AepOptions {
                symbol: Some("nonexistent-symbol".into()),
                ..crate::AepOptions::default()
            }
        )
        .is_err()
    );
    assert!(
        !dir.join("missing_comp_Footage").exists(),
        "failed AEP symbol lookup must not create an orphan _Footage folder"
    );
    let ok_aep_path = dir.join("torture_comp.jsx");
    crate::export_project_aep(
        &valid_edge_project,
        &ok_aep_path,
        &crate::AepOptions::default(),
    )
    .expect("AEP export succeeds on valid edge project");
    assert!(
        fs::read_to_string(ok_aep_path)
            .unwrap()
            .contains("app.project.save")
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn t488_as_prelude_dedup_omit_file_fallback_and_script_linked_resource_warnings() {
    let dir = temp();
    let rt = dir.join("runtime");
    runtime(&rt);

    let mut project = Project::blank();
    project.script_language = Some(ScriptLanguage::ActionScript2);
    project.sources.push(neoflash_core::SourceUnit {
        id: "src1".into(),
        path: "doom/LevelData.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: "class doom.LevelData { public static var W:Number = 16; }".into(),
    });
    project.symbols[0].timeline.frame_count = 2;
    project.symbols[0].timeline.scripts.push(neoflash_core::FrameScript {
        layer: None,
        frame: 0,
        script: neoflash_core::Script {
            language: ScriptLanguage::ActionScript2,
            source: "import doom.LevelData;\nvar s:Sound = new Sound();\ns.attachSound(\"shotgun\");\ntrace(LevelData.W);\nstop();".into(),
        },
    });
    project.symbols[0]
        .timeline
        .scripts
        .push(neoflash_core::FrameScript {
            layer: None,
            frame: 1,
            script: neoflash_core::Script {
                language: ScriptLanguage::ActionScript2,
                source: "trace(\"frame2\");".into(),
            },
        });
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "res_shotgun",
            "audio/shotgun.wav",
            "audio/wav",
            b"RIFF$\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00D\xac\x00\x00\x88X\x01\x00\x02\x00\x10\x00data\x00\x00\x00\x00",
        )
        .unwrap(),
    );
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "res_fonts_meta",
            "neoflash/fonts.json",
            "application/json",
            b"{}",
        )
        .unwrap(),
    );
    project.upgrade_format_for_features();

    // [DM-16] + [AUD-08]: attachSound("shotgun") marks audio/shotgun.wav as referenced and
    // internal neoflash/fonts.json is excluded -> 0 unused warnings.
    let warnings = crate::export_warnings(&project);
    assert!(
        warnings
            .iter()
            .all(|w| !w.contains("available by their relative paths")),
        "script-referenced attachSound resource and internal neoflash/fonts.json should not trigger unused-resource warning: {warnings:?}"
    );

    // [AUD-08]: an unreferenced asset named `a.png` must NOT be suppressed merely because
    // identifiers or comments contain the letter `a` (`// a.png`).
    project.symbols[0].timeline.scripts[1].script.source =
        "var a:Number = 1; // comment mentioning a.png\ntrace(\"frame2\");".into();
    project.resources.push(
        neoflash_core::ResourceUnit::from_bytes(
            "res_unused_short",
            "images/a.png",
            "image/png",
            b"\x89PNG\r\n\x1a\n",
        )
        .unwrap(),
    );
    let warnings_with_unused = crate::export_warnings(&project);
    assert!(
        warnings_with_unused
            .iter()
            .any(|w| w.contains("1 project resource(s) are embedded")),
        "unreferenced images/a.png must still emit 1 unused-resource warning despite variable/comment 'a': {warnings_with_unused:?}"
    );
    project.resources.retain(|r| r.id != "res_unused_short");

    // [DM-07] + [DM-08] + [DM-10] + [AUD-11]: Compact + omit_file_fallback omits neoflash_wasm_fallback.js,
    // records omit_file_fallback in bundle.publish, and deduplicates AS prelude
    let out = dir.join("compact-http");
    let options = PublishOptions {
        fonts: FontExportPolicy::Embed,
        size: SizeLevel::Compact,
        audio: AudioExportPolicy::Original,
    };
    let mut cfg = HtmlPublishConfig::clean_publish_default();
    cfg.omit_file_fallback = true;
    export_project_with_config(&project, &out, &rt, &options, &cfg).unwrap();
    assert!(
        !out.join(WASM_FALLBACK_FILE).exists(),
        "omit_file_fallback=true omits neoflash_wasm_fallback.js"
    );
    let html = fs::read_to_string(out.join("index.html")).unwrap();
    assert!(
        html.contains("#viewport:focus { outline: none; }"),
        "HTML5 template suppresses unintended focus ring on #viewport"
    );
    let bundle_text = fs::read_to_string(out.join("bundle.js")).unwrap();
    assert!(
        !bundle_text.contains("\"as_prelude\":"),
        "bundle.js externalizes shared ActionScript intrinsics instead of embedding as_prelude"
    );
    assert!(
        out.join("as-intrinsics.js").is_file(),
        "ActionScript export emits standalone as-intrinsics.js alongside runtime.js"
    );
    assert!(
        html.contains("as-intrinsics.js"),
        "index.html loads as-intrinsics.js before runtime.js"
    );
    let expected_prelude_json =
        serde_json::to_string(&neoflash_script::as_runtime_prelude_js()).unwrap();
    assert!(
        AS_INTRINSICS.contains(&expected_prelude_json),
        "web/as-intrinsics.js must stay byte-for-byte in sync with neoflash_script::as_runtime_prelude_js()"
    );
    assert!(
        bundle_text.contains("\"omit_file_fallback\":true"),
        "bundle.js publish metadata records omit_file_fallback=true"
    );
    let marker_hits = bundle_text.matches("/*__NF_AS_PRELUDE__*/").count();
    assert_eq!(
        marker_hits, 3,
        "program + 2 frame scripts each reference /*__NF_AS_PRELUDE__*/ instead of duplicating ~340 KB"
    );
    assert!(
        bundle_text.len() < 80_000,
        "externalized bundle.js with 3 AS2 units must stay well under 80 KB, got {} B",
        bundle_text.len()
    );

    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn single_file_is_movable_escaped_and_measured_on_disk() {
    use neoflash_core::{ResourceUnit, TimelineVideoSpan};
    let dir = temp();
    let _cleanup = TemporaryPathGuard::new(dir.clone());
    let rt = dir.join("rt");
    runtime(&rt);
    let inputs = dir.join("inputs");
    fs::create_dir_all(inputs.join("nested")).unwrap();
    fs::write(inputs.join("nested/data.xml"), b"<movie/>").unwrap();
    fs::write(
        inputs.join("nested/old.flv"),
        b"\0\0\0\x18ftypisom\0\0\0\0isommp42",
    )
    .unwrap();
    fs::write(inputs.join(".secret.txt"), b"secret").unwrap();
    fs::write(inputs.join("edit.fla"), b"private").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(inputs.join("edit.fla"), inputs.join("link.txt")).unwrap();
    let mut project = Project::demo();
    project.name = "Ω </ScRiPt><script>window.injected=true</script><!--".into();
    let clip = b"\0\0\0\x18ftypisom\0\0\0\0isommp42";
    project
        .resources
        .push(ResourceUnit::from_bytes("clip", "video/clip.mp4", "video/mp4", clip).unwrap());
    project.symbols[0].timeline.layers[0].keyframes[0].video =
        Some(TimelineVideoSpan::external("clip", "external/clip.mp4"));
    project.upgrade_format_for_features();
    let original = project.clone();
    let cfg = HtmlPublishConfig {
        single_file: true,
        source_maps: true,
        asset_root: Some(inputs.clone()),
        ..HtmlPublishConfig::clean_publish_default()
    };
    let options = PublishOptions {
        size: SizeLevel::Balanced,
        ..Default::default()
    };
    let out = dir.join("out");
    let result =
        export_project_with_config_and_report(&project, &out, &rt, &options, &cfg).unwrap();
    assert_eq!(fs::read_dir(&out).unwrap().count(), 1);
    let page = fs::read_to_string(result.index_path).unwrap();
    assert!(!page.contains("</ScRiPt><script>"));
    assert!(!page.contains(&inputs.display().to_string()));
    assert!(
        page.contains("nested/data.xml")
            && !page.contains(".secret.txt")
            && !page.contains("link.txt")
            && !page.contains("edit.fla")
    );
    assert!(!page.contains("<script defer src="));
    let json = page
        .split_once("id=\"neoflash-project\" type=\"application/json\">")
        .unwrap()
        .1
        .split_once("</script>")
        .unwrap()
        .0;
    let bundle: serde_json::Value = serde_json::from_str(json).unwrap();
    assert!(bundle["wasm_url"].is_null());
    assert_eq!(bundle["wasm"], STANDARD.encode(b"\0asm\x01\0\0\0"));
    assert!(
        bundle["program"]["code"]
            .as_str()
            .unwrap()
            .contains("sourceMappingURL=data:application/json;base64,")
    );
    let mp4_path = bundle["resource_aliases"]["nested/old.flv"]
        .as_str()
        .unwrap();
    assert!(mp4_path.ends_with(".mp4") && page.contains(mp4_path));
    let published: Project = serde_json::from_value(bundle["project"].clone()).unwrap();
    assert_eq!(published.name, project.name);
    assert!(
        published
            .video_manifest_entries()
            .iter()
            .all(|e| e.source.mode.is_embedded())
    );
    assert_eq!(
        published.resource("clip").unwrap().decoded_bytes().unwrap(),
        clip
    );
    assert_eq!(project, original);
    assert_eq!(result.load_summary.total_package_bytes, page.len());
    assert_eq!(bundle["load_summary"]["total_package_bytes"], page.len());
    assert!(
        result
            .size_report
            .starts_with(&format!("Single HTML file: {} bytes", page.len()))
    );
    let size =
        estimate_publish_options_cancellable_with_config(&project, &rt, &options, &cfg, || false)
            .unwrap()
            .unwrap();
    assert_eq!(size.files, 1);
    assert_eq!(size.bytes, page.len());
    assert_eq!(size.gzip_bytes, gzip_len(page.as_bytes()));

    // Switch the same folder both ways without leaving a stale package or touching user files.
    fs::write(out.join("keep.txt"), "keep").unwrap();
    export_project_with_options(&project, &out, &rt, &options).unwrap();
    assert!(out.join(MARKER).exists());
    export_project_with_config(&project, &out, &rt, &options, &cfg).unwrap();
    assert!(!out.join(MARKER).exists() && !out.join("bundle.js").exists());
    assert_eq!(fs::read_to_string(out.join("keep.txt")).unwrap(), "keep");
    let explicit = dir.join("film.html");
    fs::write(&explicit, "user page").unwrap();
    assert!(matches!(
        export_project_with_config(&project, &explicit, &rt, &options, &cfg),
        Err(ExportError::Destination(_))
    ));
    assert_eq!(fs::read_to_string(&explicit).unwrap(), "user page");
    assert!(
        export_project_with_config(
            &project,
            &out,
            &rt,
            &PublishOptions {
                size: SizeLevel::Shared("https://example.org/lib".into()),
                ..options.clone()
            },
            &cfg
        )
        .is_err()
    );
    assert_eq!(fs::read_to_string(out.join("index.html")).unwrap(), page);
}

#[test]
fn single_file_requires_local_bytes_and_does_not_grant_profile_filesystem_access() {
    let dir = temp();
    let _cleanup = TemporaryPathGuard::new(dir.clone());
    runtime(&dir);
    let mut project = Project::blank();
    project.resources.push(
        neoflash_core::ResourceUnit::new_video_source(
            "ext",
            "movie.mp4",
            "video/mp4",
            neoflash_core::VideoDeploymentMode::External,
            "assets/clip.mp4",
        )
        .unwrap(),
    );
    project.symbols[0].timeline.layers[0].keyframes[0].video = Some(
        neoflash_core::TimelineVideoSpan::external("ext", "assets/clip.mp4"),
    );
    project.upgrade_format_for_features();
    let path = dir.join("movie.html");
    let mut cfg: HtmlPublishConfig =
        serde_json::from_value(serde_json::json!({"single_file":true, "asset_root":dir})).unwrap();
    assert!(cfg.asset_root.is_none());
    let options = PublishOptions::default();
    let err = export_project_with_config(&project, &path, &dir, &options, &cfg).unwrap_err();
    assert!(err.to_string().contains("assets/clip.mp4"), "{err}");
    assert!(!path.exists());
    fs::create_dir_all(dir.join("assets")).unwrap();
    fs::write(
        dir.join("assets/clip.mp4"),
        b"\0\0\0\x18ftypisom\0\0\0\0isommp42",
    )
    .unwrap();
    cfg.asset_root = Some(dir.clone());
    let index = export_project_with_config(&project, &path, &dir, &options, &cfg).unwrap();
    assert_eq!(index, path);
    assert!(standalone::is_owned(&path));
}
