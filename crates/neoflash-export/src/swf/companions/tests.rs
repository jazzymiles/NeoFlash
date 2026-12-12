use super::*;
use neoflash_core::{FrameScript, Script};

fn movie(source: &str) -> Project {
    let mut project = Project::blank();
    project.symbols[0].timeline.scripts.push(FrameScript {
        frame: 0,
        layer: None,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: source.into(),
        },
    });
    project.upgrade_format_for_features();
    project
}

fn resource(project: &mut Project, path: &str, media: &str, bytes: &[u8]) {
    let id = format!("asset_{}", project.resources.len());
    project
        .resources
        .push(ResourceUnit::from_bytes(&id, path, media, bytes).unwrap());
    project.upgrade_format_for_features();
}

fn bundle(project: &mut Project, path: &str, child: &Project) {
    let body = format!(
        "globalThis.NeoFlashBundle={};",
        serde_json::json!({"project":child})
    );
    resource(project, path, "text/javascript", body.as_bytes());
}

fn options() -> SwfPublishOptions {
    let mut options = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    options.compression = SwfCompression::UncompressedFws;
    options
}

fn deployed<'a>(report: &'a FlaCompatibilityReport, key: &str) -> &'a str {
    let item = report
        .items
        .iter()
        .find(|i| i.code == "swf_linked_resource" && i.location == format!("resource:{key}"))
        .unwrap_or_else(|| panic!("Missing companion for {key} in {:?}", report.items));
    item.message.split('\'').nth(1).unwrap()
}

#[test]
fn nested_load_movie_keeps_queries_scopes_and_protects_deep_files() {
    let mut main = movie(
        r#"
        loadMovieNum("./items/" + "index.html?lang=en#intro",1);
        loadMovieNum("items/bundle.js?v=2",2);
        loadVariablesNum("data.txt", 0);
    "#,
    );
    let mut child = movie(r#"this.loadMovie("items/"); loadVariablesNum("data.txt", 0);"#);
    let leaf = movie("trace('grandchild');");
    bundle(&mut child, "items/bundle.js", &leaf);
    resource(&mut child, "data.txt", "text/plain", b"x=child");
    bundle(&mut main, "items/bundle.js", &child);
    resource(&mut main, "data.txt", "text/plain", b"x=root");

    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("main.swf");
    let opts = options();
    let preflight = preflight_swf_publish(&main, &opts);
    assert!(preflight.can_proceed(), "{:?}", preflight.items);
    let report = publish_swf(&main, &dest, &opts).unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
    let child_name = deployed(&report, "items/bundle.js");
    let leaf_name = deployed(&report, "items/bundle.js → items/bundle.js");
    let root_data = deployed(&report, "data.txt");
    let child_data = deployed(&report, "items/bundle.js → data.txt");
    assert_ne!(root_data, child_data);
    let bytes = fs::read(&dest).unwrap();
    let parent = String::from_utf8_lossy(&bytes);
    assert!(parent.contains(&format!("{child_name}?lang=en#intro")));
    assert!(parent.contains(&format!("{child_name}?v=2")));
    assert!(parent.contains(root_data) && !parent.contains(child_data));
    let bytes = fs::read(dir.path().join(child_name)).unwrap();
    let nested = String::from_utf8_lossy(&bytes);
    assert!(nested.contains(leaf_name));
    assert!(nested.contains(child_data) && !nested.contains(root_data));
    let leaf_path = dir.path().join(leaf_name);
    let bytes = fs::read(&leaf_path).unwrap();
    assert_eq!(
        neoflash_import::play_swf_bytes(&bytes, 1)
            .unwrap()
            .trace_output,
        ["grandchild"]
    );

    fs::write(&dest, b"preserve main").unwrap();
    fs::write(&leaf_path, b"unrelated").unwrap();
    assert!(publish_swf(&main, &dest, &opts).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"preserve main");
    assert_eq!(fs::read(&leaf_path).unwrap(), b"unrelated");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5);
}

#[test]
fn siblings_resolve_relative_paths_and_reject_cycles_before_disk_writes() {
    let mut main = movie("loadMovieNum('a/bundle.js', 1); loadMovieNum('b/bundle.js', 2);");
    bundle(
        &mut main,
        "a/bundle.js",
        &movie("loadMovieNum('../b/index.html', 3);"),
    );
    bundle(&mut main, "b/bundle.js", &movie("trace('b');"));
    let opts = options();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("main.swf");
    let report = publish_swf(&main, &dest, &opts).unwrap();
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
    let a = fs::read(dir.path().join(deployed(&report, "a/bundle.js"))).unwrap();
    assert!(String::from_utf8_lossy(&a).contains(deployed(&report, "b/bundle.js")));

    main.resources.pop();
    bundle(
        &mut main,
        "b/bundle.js",
        &movie("loadMovieNum('../a/bundle.js?v=1',1);"),
    );
    let preflight = preflight_swf_publish(&main, &opts);
    assert!(!preflight.can_proceed());
    assert!(
        preflight
            .items
            .iter()
            .any(|i| i.code == "swf_companion_unavailable"
                && i.message.contains("Cyclic")
                && i.message.contains("a/bundle.js")
                && i.message.contains("b/bundle.js"))
    );
    assert!(publish_swf_bytes(&main, &opts).is_err());
    let old = fs::read(&dest).unwrap();
    assert!(publish_swf(&main, &dest, &opts).is_err());
    assert_eq!(fs::read(&dest).unwrap(), old);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 3);
}

#[test]
fn dynamic_movie_requests_are_reported_without_collecting_other_resources() {
    let mut main = movie("loadMovieNum('child.js', 1);");
    let child = movie("var file='unknown'; loadMovieNum(file + '.swf', 1);");
    bundle(&mut main, "child.js", &child);
    resource(
        &mut main,
        "unknown.swf",
        "application/x-shockwave-flash",
        b"unused",
    );
    let opts = options();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("main.swf");
    for report in [
        preflight_swf_publish(&main, &opts),
        publish_swf(&main, &dest, &opts).unwrap(),
    ] {
        assert!(report.can_proceed());
        assert!(
            report
                .items
                .iter()
                .any(|i| i.code == "swf_dynamic_movie_url"
                    && i.disposition == FlaCompatibilityStatus::Omitted
                    && i.location.contains("child.js")
                    && i.message.contains("loadMovieNum"))
        );
    }
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}

#[test]
fn long_movie_chains_have_a_nesting_limit() {
    let mut main = movie("loadMovieNum('0.js', 1);");
    for i in 0..MAX_CHILD_DEPTH {
        bundle(
            &mut main,
            &format!("{i}.js"),
            &movie(&format!("loadMovieNum('{}.js', 1);", i + 1)),
        );
    }
    let opts = options();
    assert!(preflight_swf_publish(&main, &opts).can_proceed());
    bundle(
        &mut main,
        &format!("{MAX_CHILD_DEPTH}.js"),
        &movie("trace('too deep');"),
    );
    let preflight = preflight_swf_publish(&main, &opts);
    assert!(!preflight.can_proceed());
    assert!(
        preflight
            .items
            .iter()
            .any(|i| i.message.contains("nesting exceeds"))
    );
}

#[test]
fn slim_child_keys_do_not_silently_compile_as_empty_actions() {
    let mut main = movie("loadMovieNum('slim.js', 1);");
    bundle(&mut main, "slim.js", &movie("/*nf:0*/"));
    let report = preflight_swf_publish(&main, &options());
    assert!(!report.can_proceed());
    assert!(
        report
            .items
            .iter()
            .any(|i| i.message.contains("Missing ActionScript source"))
    );
}

#[test]
fn avm2_nested_url_request_keeps_precompiled_swf_verbatim() {
    fn request(url: &str) -> Project {
        let mut project = movie(&format!(
            "import flash.net.URLRequest; var req = new URLRequest({url});"
        ));
        project.symbols[0].timeline.scripts[0].script.language = ScriptLanguage::ActionScript3;
        project
    }
    let opts = SwfPublishOptions {
        compression: SwfCompression::UncompressedFws,
        ..Default::default()
    };
    let (leaf, _) = publish_swf_bytes(&movie("trace('binary');"), &options()).unwrap();
    let mut main = request("'ui/bundle.js'");
    let child = request("'movies/' + 'leaf.swf?branch=left'");
    bundle(&mut main, "ui/bundle.js", &child);
    resource(
        &mut main,
        "ui/movies/leaf.swf",
        "application/x-shockwave-flash",
        &leaf,
    );
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("main.swf");
    let report = publish_swf(&main, &dest, &opts).unwrap();
    let child_name = deployed(&report, "ui/bundle.js");
    let leaf_name = deployed(&report, "ui/movies/leaf.swf");
    let bytes = fs::read(dir.path().join(child_name)).unwrap();
    assert!(String::from_utf8_lossy(&bytes).contains(&format!("{leaf_name}?branch=left")));
    assert_eq!(fs::read(dir.path().join(leaf_name)).unwrap(), leaf);
}

#[test]
fn only_complete_local_loader_arguments_resolve() {
    let mut project = Project::blank();
    resource(
        &mut project,
        "film.swf",
        "application/x-shockwave-flash",
        b"fixture",
    );
    let library = Library::new(&project, None);
    let mut dynamic = Vec::new();
    let hits = find_literals(
        r#"
        trace("film.swf");
        // loadMovie("film.swf", parent);
        function loadMovie(path) {}
        loadMovieNum("../../film.swf", 0);
        loadMovie("/film.swf", clip);
        loadMovieNum("https://example.test/film.swf", 2);
        this.loadMovie("film.swf" + suffix);
        loader.loadClip("./folder/../" + "film.swf?foo=1#start", other);
    "#,
        &library,
        |method| dynamic.push(method.to_owned()),
    );
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].link.resource.path, "film.swf");
    assert_eq!(hits[0].suffix, "?foo=1#start");
    assert_eq!(dynamic, ["loadMovie"]);
}

const SWF_MIME: &str = "application/x-shockwave-flash";

fn compiled(source: &str) -> Vec<u8> {
    let opts = SwfPublishOptions::for_profile(SwfPublishProfile::FlashPlayer8Avm1);
    publish_swf_bytes(&movie(source), &opts).unwrap().0
}

fn raw_chain() -> Project {
    let mut root = movie("loadMovieNum('chapters/start.swf', 1);");
    for (path, code) in [
        (
            "chapters/start.swf",
            "trace('first'); loadMovie('./sub/next.swf?v=1', slot);",
        ),
        (
            "chapters/sub/next.swf",
            "trace('second'); slot.loadMovie('../last.swf');",
        ),
        ("chapters/last.swf", "trace('third');"),
        ("sub/next.swf", "trace('wrong root');"),
    ] {
        resource(&mut root, path, SWF_MIME, &compiled(code));
    }
    root
}

fn select_runtime_files(project: &mut Project, paths: &[&str]) {
    let mut settings = project.publish_settings();
    settings.swf_runtime_files = paths.iter().map(|name| name.to_string()).collect();
    project.set_publish_settings(&settings);
}

#[test]
fn raw_movies_keep_bytes_and_original_and_host_relative_bases() {
    let root = raw_chain();
    let options = options();
    let preview = preview_swf_runtime_files(&root, &options).unwrap();
    assert_eq!(
        preview,
        [
            "chapters/last.swf",
            "chapters/start.swf",
            "chapters/sub/next.swf",
            "last.swf",
            "sub/next.swf",
        ]
    );
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("show.swf");
    let report = publish_swf(&root, &dest, &options).unwrap();
    assert_eq!(
        report
            .items
            .iter()
            .filter(|i| i.code == "swf_linked_resource")
            .count(),
        preview.len()
    );
    for (file, i) in [
        ("chapters/start.swf", 0),
        ("chapters/sub/next.swf", 1),
        ("sub/next.swf", 1),
        ("last.swf", 2),
        ("chapters/last.swf", 2),
    ] {
        assert_eq!(
            fs::read(dir.path().join(file)).unwrap(),
            root.resources[i].decoded_bundle_slice().unwrap()
        );
    }
    publish_swf(&root, &dest, &options).unwrap();
}

#[test]
fn computed_chapters_persist_and_only_deploy_explicit_files_and_dependencies() {
    let mut root = raw_chain();
    root.symbols[0].timeline.scripts[0].script.source =
        "var chapter = 'start'; loadMovieNum('chapters/' + chapter + '.swf',1);".into();
    let options = options();
    assert!(
        preview_swf_runtime_files(&root, &options)
            .unwrap()
            .is_empty()
    );
    resource(
        &mut root,
        "chapters/other.swf",
        SWF_MIME,
        &compiled("trace('other');"),
    );
    resource(
        &mut root,
        "secret.swf",
        SWF_MIME,
        &compiled("trace('unrelated');"),
    );
    select_runtime_files(&mut root, &["chapters/start.swf", "chapters/other.swf"]);
    let root = Project::from_json(&root.to_json().unwrap()).unwrap();
    assert_eq!(swf_runtime_file_choices(&root).len(), 6);
    let preview = preview_swf_runtime_files(&root, &options).unwrap();
    assert_eq!(preview.len(), 6);
    let dir = tempfile::tempdir().unwrap();
    let report = publish_swf(&root, dir.path().join("show.swf"), &options).unwrap();
    assert!(
        report
            .items
            .iter()
            .any(|i| i.code == "swf_dynamic_movie_url")
    );
    for file in preview {
        assert!(dir.path().join(file).is_file());
    }
    assert!(dir.path().join("chapters/other.swf").is_file());
    assert!(!dir.path().join("secret.swf").exists());
}

#[test]
fn raw_cycles_ambiguous_aliases_and_missing_selections_fail_before_writing() {
    let mut cycle = movie("loadMovieNum('a.swf',1);");
    resource(
        &mut cycle,
        "a.swf",
        SWF_MIME,
        &compiled("loadMovieNum('b.swf',1);"),
    );
    resource(
        &mut cycle,
        "b.swf",
        SWF_MIME,
        &compiled("loadMovieNum('./a.swf?v=3',1);"),
    );
    let mut overlap = raw_chain();
    select_runtime_files(&mut overlap, &["sub/next.swf"]);
    let mut missing = raw_chain();
    select_runtime_files(&mut missing, &["missing.swf"]);
    let mut traversal = raw_chain();
    select_runtime_files(&mut traversal, &["../unsafe.swf"]);
    for project in [cycle, overlap, missing, traversal] {
        let options = options();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("new/export/show.swf");
        assert!(preview_swf_runtime_files(&project, &options).is_err());
        assert!(!preflight_swf_publish(&project, &options).can_proceed());
        assert!(publish_swf_bytes(&project, &options).is_err());
        assert!(publish_swf(&project, &dest, &options).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}

#[test]
fn raw_conflicts_preserve_existing_tree_and_unrelated_files() {
    let root = raw_chain();
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("show.swf");
    let conflict = dir.path().join("sub/next.swf");
    fs::create_dir(dir.path().join("sub")).unwrap();
    fs::write(&dest, b"preserve").unwrap();
    fs::write(&conflict, b"unrelated").unwrap();
    let mut opts = options();
    opts.movie.generate_size_report = true;
    assert!(publish_swf(&root, &dest, &opts).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"preserve");
    assert_eq!(fs::read(&conflict).unwrap(), b"unrelated");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
    let clean = tempfile::tempdir().unwrap();
    for name in ["LAST.SWF", "chapters", "sub"] {
        assert!(publish_swf(&root, clean.path().join(name), &opts).is_err());
        assert_eq!(fs::read_dir(clean.path()).unwrap().count(), 0);
    }
}

#[cfg(unix)]
#[test]
fn raw_delivery_never_crosses_output_symlinks() {
    let root = raw_chain();
    let external = tempfile::tempdir().unwrap();
    for name in ["sub", "chapters", "last.swf", "show.swf"] {
        let dir = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(external.path(), dir.path().join(name)).unwrap();
        assert!(publish_swf(&root, dir.path().join("show.swf"), &options()).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(fs::read_dir(external.path()).unwrap().count(), 0);
    }
}

#[test]
fn opaque_and_dynamic_raw_requests_warn_without_guessing_assets() {
    let mut root = movie("loadMovieNum('opaque.swf',1); loadMovieNum('dynamic.swf',2);");
    resource(&mut root, "opaque.swf", SWF_MIME, b"damaged");
    resource(
        &mut root,
        "dynamic.swf",
        SWF_MIME,
        &compiled("var x = 'asset'; loadMovieNum(x + '.swf',3);"),
    );
    resource(
        &mut root,
        "asset.swf",
        SWF_MIME,
        &compiled("trace('unselected');"),
    );
    let dir = tempfile::tempdir().unwrap();
    let report = publish_swf(&root, dir.path().join("show.swf"), &options()).unwrap();
    assert!(
        report
            .items
            .iter()
            .any(|i| i.code == "swf_dynamic_movie_url" && i.location.contains("dynamic.swf"))
    );
    assert!(
        report
            .items
            .iter()
            .any(|i| i.code == "swf_unresolved_dependency" && i.location.contains("opaque.swf"))
    );
    assert!(!dir.path().join("asset.swf").exists());
    assert_eq!(fs::read(dir.path().join("opaque.swf")).unwrap(), b"damaged");
}

#[test]
fn independent_chapters_share_only_identical_aliases_and_ignore_unreferenced_movies() {
    let mut root = movie("loadMovieNum('a/start.swf', 1); loadMovieNum('b/start.swf', 2);");
    let start = compiled("loadMovieNum('common.swf', 3);");
    let common = compiled("trace('shared');");
    for folder in ["a", "b", "unused"] {
        resource(&mut root, &format!("{folder}/start.swf"), SWF_MIME, &start);
        resource(
            &mut root,
            &format!("{folder}/common.swf"),
            SWF_MIME,
            &common,
        );
    }
    let opts = options();
    assert_eq!(
        preview_swf_runtime_files(&root, &opts).unwrap(),
        [
            "a/common.swf",
            "a/start.swf",
            "b/common.swf",
            "b/start.swf",
            "common.swf"
        ]
    );
    root.resources[3].data_base64 =
        neoflash_core::ResourcePayload::from_bytes(compiled("trace('different');"));
    let issue = preview_swf_runtime_files(&root, &opts)
        .unwrap_err()
        .to_string();
    assert!(
        issue.contains("a/common.swf") && issue.contains("b/common.swf"),
        "{issue}"
    );
}

#[test]
fn compiled_as3_url_request_extracts_local_dependencies_without_grepping_trace() {
    let mut chapter = movie(
        "import flash.net.URLRequest; var req = new URLRequest('pics/test%20file.png?a=one'); trace('secret.swf');",
    );
    chapter.symbols[0].timeline.scripts[0].script.language = ScriptLanguage::ActionScript3;
    let (binary, _) = publish_swf_bytes(&chapter, &SwfPublishOptions::default()).unwrap();
    let mut root = movie("loadMovieNum('module.swf', 1);");
    resource(&mut root, "module.swf", SWF_MIME, &binary);
    resource(&mut root, "pics/test file.png", "image/png", b"fixture");
    resource(
        &mut root,
        "secret.swf",
        SWF_MIME,
        &compiled("trace('unrelated');"),
    );
    assert_eq!(
        preview_swf_runtime_files(&root, &options()).unwrap(),
        ["module.swf", "pics/test file.png"]
    );
}

#[test]
fn avm1_empty_url_unload_does_not_report_a_missing_dependency() {
    let mut root = movie("loadMovieNum('first.swf', 1);");
    resource(
        &mut root,
        "first.swf",
        SWF_MIME,
        &compiled("unloadMovie(slot); unloadMovieNum(2);"),
    );
    let dir = tempfile::tempdir().unwrap();
    let report = publish_swf(&root, dir.path().join("show.swf"), &options()).unwrap();
    assert!(
        !report
            .items
            .iter()
            .any(|i| i.code == "swf_dynamic_movie_url" || i.code == "swf_unresolved_dependency"),
        "{:?}",
        report.items
    );
}

#[cfg(unix)]
#[test]
fn failed_staging_removes_only_new_companion_directories() {
    let root = raw_chain();
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("chapters")).unwrap();
    // Valid final name, but no room for a sibling temporary filename.
    let dest = dir.path().join(format!("{}.swf", "x".repeat(247)));
    assert!(publish_swf(&root, &dest, &options()).is_err());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    assert_eq!(
        fs::read_dir(dir.path().join("chapters")).unwrap().count(),
        0
    );
}
