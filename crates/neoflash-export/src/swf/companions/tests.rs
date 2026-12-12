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
