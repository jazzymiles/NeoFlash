//! Comprehensive regression tests for `T-511` (`neoflash-core` Lane 3):
//! `IO-02`, `IO-73`, `IO-78`, `ED-01..03`, `ED-08`, `ED-10`, `ED-12`, `ED-20..31`, `ED-35`,
//! `ED-36`, `ED-38`, `ED-41`, `ED-43..45`, `ED-56`, `ED-61`, `ED-66`, `ED-73`, `ED-74`, `ED-76`,
//! `ED-104`, `RT-10`, `RT-11`, `RT-13`, `RT-14`, `RT-20`, `RT-21`, `RT-28`, `RT-70..89`, and `AIR-01..03`.

use base64::Engine as _;
use flate2::{Compression, write::ZlibEncoder};
use image::{ExtendedColorType, ImageEncoder as _};
use neoflash_core::as3_fte_3d::{Fte3dError, Stage3dArena};
use neoflash_core::jsfl::{
    ProjectColorCache, collect_element_colors_with_cache, element_uses_color_with_cache,
};
use neoflash_core::merge_drawing::{
    BooleanOp, BrushPaintMode, apply_brush_stroke_with_mode, erase_merge_geometry_with_shape,
    merge_connected_stroke_ids, paint_bucket_planar_face, remerge_moved_elements_in_keyframe,
    split_merge_geometry_by_polygon, try_combine_elements_boolean,
};
use neoflash_core::*;
use std::collections::{BTreeMap, HashSet};
use std::io::{Cursor, Write as _};

fn rect_path_cmds(x: f64, y: f64, w: f64, h: f64) -> Vec<PathCommand> {
    vec![
        PathCommand::MoveTo { x, y },
        PathCommand::LineTo { x: x + w, y },
        PathCommand::LineTo { x: x + w, y: y + h },
        PathCommand::LineTo { x, y: y + h },
        PathCommand::Close,
    ]
}

fn path_contains_fill(cmds: &[PathCommand], rule: FillRule, pt: [f64; 2]) -> bool {
    hit_test_path(cmds, rule, pt, true, 0.0, FlattenOptions::default()).unwrap()
}

fn make_layer(id: &str, name: &str) -> Layer {
    Layer {
        id: id.into(),
        name: name.into(),
        visible: true,
        locked: false,
        keyframes: vec![Keyframe {
            frame: 0,
            ..Default::default()
        }],
        properties: LayerProperties::default(),
    }
}

fn make_clip_symbol(id: &str, name: &str) -> Symbol {
    Symbol {
        id: id.into(),
        name: name.into(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![make_layer(&format!("{id}-l0"), "Layer 1")],
            scripts: Vec::new(),
            guides: Vec::new(),
        },
        class_name: None,
        linkage_id: None,
    }
}

fn make_element(id: &str, kind: ElementKind, merge: bool) -> Element {
    Element {
        id: id.into(),
        name: String::new(),
        transform: Transform::default(),
        kind,
        merge,
        ..Default::default()
    }
}

fn make_merge_fill(id: &str, x: f64, y: f64, w: f64, h: f64, fill: Color) -> Element {
    make_element(
        id,
        ElementKind::Path {
            commands: rect_path_cmds(x, y, w, h),
            fill_rule: FillRule::NonZero,
            fill,
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        true,
    )
}

fn make_merge_stroke(id: &str, x0: f64, y0: f64, x1: f64, y1: f64) -> Element {
    make_element(
        id,
        ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: x0, y: y0 },
                PathCommand::LineTo { x: x1, y: y1 },
            ],
            fill_rule: FillRule::NonZero,
            fill: [0, 0, 0, 0],
            stroke: [20, 30, 40, 255],
            stroke_width: 2.0,
        },
        true,
    )
}

#[test]
fn t511_io02_peek_budget_and_streaming_reader() {
    assert_eq!(
        peek_nflash_file_budget(NFLASH_BUNDLE_MAGIC).unwrap(),
        MAX_NFLASH_BUNDLE_BYTES
    );
    assert_eq!(
        peek_nflash_file_budget(b"{\"format_version\":16}").unwrap(),
        MAX_PROJECT_JSON_BYTES
    );
    assert!(peek_nflash_file_budget(b"NFLASHB").is_err());

    let project = Project::demo();
    let json = project.to_json().unwrap();
    let from_json = Project::from_nflash_reader(Cursor::new(json.as_bytes())).unwrap();
    assert_eq!(from_json.name, project.name);

    let mut project = project;
    project.set_large_bundle(true);
    let bundle = project.to_nflash_bytes().unwrap();
    assert!(is_nflash_bundle_bytes(&bundle));
    assert_eq!(
        Project::from_nflash_reader(Cursor::new(&bundle)).unwrap(),
        project
    );
    assert!(Project::from_nflash_reader(Cursor::new(b"NFLASHB")).is_err());

    // Partial reads and Interrupted can occur in the middle of the magic header.
    struct Fragmented<'a>(&'a [u8], bool);
    impl std::io::Read for Fragmented<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.1 = !self.1;
            if self.1 {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            let len = buf.len().min(3);
            self.0.read(&mut buf[..len])
        }
    }
    assert_eq!(
        read_nflash_bytes(Fragmented(&bundle, false), Some(2)).unwrap(),
        bundle
    );
    for (bytes, limit) in [
        (json.as_bytes(), MAX_PROJECT_JSON_BYTES),
        (&bundle[..], MAX_NFLASH_BUNDLE_BYTES),
    ] {
        let mut reader = Cursor::new(bytes);
        assert!(
            matches!(read_nflash_bytes(&mut reader, Some(limit as u64 + 1)),
            Err(NflashReadError::LimitExceeded { max_bytes }) if max_bytes == limit)
        );
        assert_eq!(reader.position(), NFLASH_BUNDLE_MAGIC.len() as u64);
    }
}

#[test]
fn t511_ed12_max_timeline_frames_constant_and_validation() {
    assert_eq!(MAX_TIMELINE_FRAMES, 1_000_000);
    assert_eq!(Timeline::MAX_FRAMES, MAX_TIMELINE_FRAMES);

    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = MAX_TIMELINE_FRAMES;
    assert!(project.validate().is_ok());

    project.symbols[0].timeline.frame_count = MAX_TIMELINE_FRAMES + 1;
    assert!(project.validate().is_err());
}

#[test]
fn t511_ed01_ed03_authored_hit_index_and_mask_coverage() {
    let mut unmasked = Project::blank();
    let root_id = unmasked.root.clone();
    unmasked.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(make_element(
            "box-1",
            ElementKind::Rectangle {
                width: 40.0,
                height: 40.0,
                fill: [255, 0, 0, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            false,
        ));
    let scene_unmasked = evaluate_scene(&unmasked, &root_id, 0, false, true);
    let idx_unmasked = scene_unmasked.hit_index();
    let path = vec!["box-1".to_string()];
    assert_eq!(idx_unmasked.draw_index(&path), Some(0));
    assert!(idx_unmasked.contains_point(&path, [500.0, 500.0]));
    assert!(!idx_unmasked.contains_point(&["missing".to_string()], [10.0, 10.0]));

    let mut masked = Project::blank();
    let masked_root = masked.root.clone();
    let mut mask_layer = make_layer("mask-layer", "Mask");
    mask_layer.properties.role = LayerRole::Mask;
    mask_layer.properties.mask_mode = MaskMode::Alpha;
    mask_layer.properties.mask_invert = true;
    mask_layer.keyframes[0].elements.push(make_element(
        "mask-rect",
        ElementKind::Rectangle {
            width: 50.0,
            height: 50.0,
            fill: [255, 255, 255, 128],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        false,
    ));
    let mut target_layer = make_layer("target-layer", "Target");
    target_layer.properties.mask = Some("mask-layer".into());
    target_layer.keyframes[0].elements.push(make_element(
        "target-rect",
        ElementKind::Rectangle {
            width: 100.0,
            height: 100.0,
            fill: [0, 128, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        false,
    ));
    masked.symbols[0].timeline.layers = vec![target_layer, mask_layer];

    let scene = evaluate_scene(&masked, &masked_root, 0, false, true);
    let hit = scene.hit_index_with_coverage(&masked);
    let target_path = vec!["target-rect".to_string()];
    assert!(hit.contains_point(&target_path, [25.0, 25.0]));
    assert!(scene.contains_point(&target_path, [25.0, 25.0]));
    assert!(hit.contains_point(&target_path, [80.0, 80.0]));

    if let ElementKind::Rectangle { fill, .. } =
        &mut masked.symbols[0].timeline.layers[1].keyframes[0].elements[0].kind
    {
        fill[3] = 255;
    }
    let scene_opaque_inv = evaluate_scene(&masked, &masked_root, 0, false, true);
    assert!(!scene_opaque_inv.contains_point(&target_path, [25.0, 25.0]));
    assert!(scene_opaque_inv.contains_point(&target_path, [80.0, 80.0]));

    masked.symbols[0].timeline.layers[1].properties.mask_invert = false;
    masked.symbols[0].timeline.layers[1].properties.mask_mode = MaskMode::Luminance;
    if let ElementKind::Rectangle { fill, .. } =
        &mut masked.symbols[0].timeline.layers[1].keyframes[0].elements[0].kind
    {
        *fill = [0, 0, 0, 255];
    }
    let scene_lum_black = evaluate_scene(&masked, &masked_root, 0, false, true);
    assert!(!scene_lum_black.contains_point(&target_path, [25.0, 25.0]));

    let mut png_bytes = Vec::new();
    image::codecs::png::PngEncoder::new(&mut png_bytes)
        .write_image(
            &[255, 255, 255, 0, 255, 255, 255, 255],
            2,
            1,
            ExtendedColorType::Rgba8,
        )
        .unwrap();
    masked.resources.push(
        ResourceUnit::from_bytes("bmp-mask", "bitmaps/mask.png", "image/png", &png_bytes).unwrap(),
    );
    masked.symbols[0].timeline.layers[1].properties.mask_mode = MaskMode::Alpha;
    let mut bmp_el = make_element(
        "mask-bmp",
        ElementKind::Bitmap {
            resource_id: "bmp-mask".into(),
            width: 2,
            height: 1,
            smoothing: false,
        },
        false,
    );
    bmp_el.transform.scale_x = 50.0;
    bmp_el.transform.scale_y = 100.0;
    masked.symbols[0].timeline.layers[1].keyframes[0].elements = vec![bmp_el];
    let scene_bmp = evaluate_scene(&masked, &masked_root, 0, false, true);
    assert!(!scene_bmp.contains_point_with_coverage(&masked, &target_path, [10.0, 10.0]));
    assert!(scene_bmp.contains_point_with_coverage(&masked, &target_path, [75.0, 10.0]));
}

#[test]
fn t511_ed02_video_resource_source_survives_last_span_removal_and_bundle_roundtrip() {
    let mut project = Project::blank();
    project.resources.push(
        ResourceUnit::new_video_source(
            "vid-prog",
            "video/intro.mp4",
            "video/mp4",
            VideoDeploymentMode::Progressive,
            "https://cdn.example.com/intro.mp4",
        )
        .unwrap(),
    );
    project.symbols[0].timeline.layers[0].keyframes[0].video = Some(TimelineVideoSpan {
        resource: "vid-prog".into(),
        sync: VideoSyncMode::Stream,
        deployment: VideoDeploymentMode::Progressive,
        stream_url: Some("https://cdn.example.com/intro.mp4".into()),
        ..Default::default()
    });
    project.upgrade_format_for_features();
    project.validate().unwrap();

    project.resources[0].media_type = "video/".into();
    assert!(
        project
            .validate()
            .unwrap_err()
            .to_string()
            .contains("media_type")
    );
    project.resources[0].media_type = "video/mp4".into();
    project.symbols[0].timeline.layers[0].keyframes[0].video = None;
    project.validate().unwrap();

    let resolved = timeline_video::resolve_video_resource_source(&project, "vid-prog").unwrap();
    assert_eq!(resolved.mode, VideoDeploymentMode::Progressive);
    assert_eq!(resolved.url_or_path, "https://cdn.example.com/intro.mp4");

    let bundle = project.to_nflash_bytes().unwrap();
    let reopened = Project::from_nflash_bytes(&bundle).unwrap();
    let resolved_after =
        timeline_video::resolve_video_resource_source(&reopened, "vid-prog").unwrap();
    assert_eq!(resolved_after, resolved);
}

#[test]
fn t511_ed08_ed10_history_slice_patches_dual_stack_budget_and_commit_baseline() {
    let mut project = Project::blank();
    for i in 0..4 {
        project.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(make_merge_fill(
                &format!("base-{i}"),
                i as f64 * 20.0,
                0.0,
                10.0,
                10.0,
                [10, 20, 30, 255],
            ));
    }
    let mut sym_unmodified = make_clip_symbol("sym-untouched", "Untouched");
    sym_unmodified.timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill("u-0", 0.0, 0.0, 5.0, 5.0, [1, 2, 3, 255]));
    project.symbols.push(sym_unmodified);

    let mut history = History::new(50);
    history.set_element_budget(10);

    for step in 0..7 {
        history.begin_named(&project, format!("Add {step}"));
        project.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(make_merge_fill(
                &format!("added-{step}"),
                100.0 + step as f64 * 15.0,
                0.0,
                10.0,
                10.0,
                [200, 50, 50, 255],
            ));
        assert!(history.commit(&project));
        assert!(history.retained_delta_elements() <= 10);
    }
    assert_eq!(history.undo_len(), 7);

    for expected_extra in (0..7).rev() {
        assert!(history.undo(&mut project));
        assert_eq!(
            project.symbols[0].timeline.layers[0].keyframes[0]
                .elements
                .len(),
            4 + expected_extra
        );
        assert!(
            history.retained_delta_elements() <= 10,
            "retained {} exceeded budget 10",
            history.retained_delta_elements()
        );
    }
    for _ in 0..7 {
        assert!(history.redo(&mut project));
        assert!(history.retained_delta_elements() <= 10);
    }
    assert_eq!(
        project.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .len(),
        11
    );

    assert!(history.undo(&mut project));
    assert!(history.undo(&mut project));
    history.set_element_budget(3);
    assert!(history.retained_delta_elements() <= 3);
    assert!(history.can_undo() || history.can_redo());

    // Verify ED-10 `commit_with_baseline` distinguishes unchanged omitted symbols from newly added symbols in O(1).
    history.set_element_budget(100);
    history.begin_named(&project, "Add Symbol");
    project.symbols.push(make_clip_symbol("sym-new", "NewClip"));
    let mut checked = false;
    assert!(history.commit_with_baseline(&mut project, |baseline, _| {
        assert!(baseline.is_unchanged_symbol("sym-untouched"));
        assert!(!baseline.is_new_symbol("sym-untouched"));
        assert!(baseline.is_new_symbol("sym-new"));
        assert!(!baseline.is_unchanged_symbol("sym-new"));
        checked = true;
    }));
    assert!(checked);
    assert!(project.symbol("sym-new").is_some());
    assert!(history.undo(&mut project));
    assert!(project.symbol("sym-new").is_none());
    assert!(history.redo(&mut project));
    assert!(project.symbol("sym-new").is_some());
}

#[test]
fn t511_ed20_remerge_moved_fills_partitions_disjoint_batches_and_preserves_order() {
    let red = [220, 40, 40, 255];
    let blue = [40, 80, 220, 255];
    let mut elements = vec![make_merge_fill("stat-red", 0.0, 0.0, 20.0, 20.0, red)];
    let mut moved_ids = Vec::new();
    let overlap_red = make_merge_fill("mov-0", 10.0, 0.0, 20.0, 20.0, red);
    moved_ids.push(overlap_red.id.clone());
    elements.push(overlap_red);
    for i in 1..40 {
        let m = make_merge_fill(
            &format!("mov-{i}"),
            i as f64 * 40.0 + 50.0,
            0.0,
            20.0,
            20.0,
            red,
        );
        moved_ids.push(m.id.clone());
        elements.push(m);
    }
    let blue_el = make_merge_fill("mov-blue", 15.0, 5.0, 10.0, 10.0, blue);
    moved_ids.push(blue_el.id.clone());
    elements.push(blue_el);

    let _ = remerge_moved_elements_in_keyframe(&mut elements, &moved_ids);
    assert_eq!(elements.last().unwrap().id, "mov-blue");
    for i in 1..40 {
        let expected_id = format!("mov-{i}");
        assert!(
            elements.iter().any(|e| e.id == expected_id),
            "disjoint moved shape {expected_id} should preserve its ID"
        );
    }
}

#[test]
fn t511_ed21_merge_connected_stroke_ids_spatial_index_matches_bfs_order() {
    let mut els = Vec::new();
    for i in 0..200 {
        let x = i as f64 * 10.0;
        els.push(make_merge_stroke(&format!("s-{i}"), x, 0.0, x + 10.0, 0.0));
    }
    els.push(make_merge_stroke("other-0", 0.0, 100.0, 10.0, 100.0));
    let connected = merge_connected_stroke_ids(&els, "s-0");
    assert_eq!(connected.len(), 200);
    assert_eq!(connected[0], "s-0");
    assert_eq!(connected[199], "s-199");
}

#[test]
fn t511_ed22_try_combine_elements_boolean_multi_island_and_budget_errors() {
    let a = make_merge_fill("a", 0.0, 0.0, 30.0, 30.0, [255, 0, 0, 255]);
    let b = make_merge_fill("b", 100.0, 100.0, 30.0, 30.0, [0, 255, 0, 255]);
    let empty =
        try_combine_elements_boolean(&[a.clone(), b], BooleanOp::Intersection, false).unwrap();
    assert!(empty.is_empty());

    let mut multi = Vec::new();
    for i in 0..20 {
        multi.push(make_merge_fill(
            &format!("isl-{i}"),
            i as f64 * 10.0,
            0.0,
            15.0,
            15.0,
            [255, 0, 0, 255],
        ));
    }
    let united = try_combine_elements_boolean(&multi, BooleanOp::Union, false).unwrap();
    assert_eq!(united.len(), 1);

    let mut huge_cmds = vec![PathCommand::MoveTo { x: 0.0, y: 0.0 }];
    for i in 1..=MAX_PATH_COMMANDS {
        huge_cmds.push(PathCommand::LineTo {
            x: (i % 97) as f64,
            y: (i / 97) as f64,
        });
    }
    let invalid = make_element(
        "huge",
        ElementKind::Path {
            commands: huge_cmds,
            fill_rule: FillRule::NonZero,
            fill: [255, 0, 0, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        true,
    );
    assert!(try_combine_elements_boolean(&[a, invalid], BooleanOp::Union, false).is_err());
}

#[test]
fn t511_ed24_planar_graph_and_dissolve_rings_on_wide_stacked_segments() {
    let mut bars = Vec::with_capacity(101);
    for i in 0..100 {
        let y = i as f64 * 6.0;
        bars.push(make_merge_fill(
            &format!("bar-{i}"),
            0.0,
            y,
            500.0,
            3.0,
            [100, 150, 200, 255],
        ));
    }
    bars.push(make_merge_fill(
        "spine",
        245.0,
        0.0,
        10.0,
        600.0,
        [100, 150, 200, 255],
    ));
    let united = try_combine_elements_boolean(&bars, BooleanOp::Union, false).unwrap();
    assert_eq!(united.len(), 1);
}

#[test]
fn t511_ed25_paint_bucket_annulus_preserves_disconnected_inner_hole() {
    let outer = make_element(
        "outer-stroke",
        ElementKind::Path {
            commands: rect_path_cmds(0.0, 0.0, 100.0, 100.0),
            fill_rule: FillRule::NonZero,
            fill: [0, 0, 0, 0],
            stroke: [0, 0, 0, 255],
            stroke_width: 2.0,
        },
        true,
    );
    let inner = make_element(
        "inner-stroke",
        ElementKind::Path {
            commands: rect_path_cmds(35.0, 35.0, 30.0, 30.0),
            fill_rule: FillRule::NonZero,
            fill: [0, 0, 0, 0],
            stroke: [0, 0, 0, 255],
            stroke_width: 2.0,
        },
        true,
    );

    let cmds = paint_bucket_planar_face(&[outer.clone(), inner.clone()], [15.0, 50.0], 0.0)
        .unwrap()
        .expect("annulus enclosed face");
    assert!(path_contains_fill(&cmds, FillRule::NonZero, [15.0, 50.0]));
    assert!(
        !path_contains_fill(&cmds, FillRule::NonZero, [50.0, 50.0]),
        "Paint Bucket in annulus must preserve disconnected inner obstacle hole"
    );

    let center_cmds = paint_bucket_planar_face(&[outer, inner], [50.0, 50.0], 0.0)
        .unwrap()
        .expect("inner face");
    assert!(path_contains_fill(
        &center_cmds,
        FillRule::NonZero,
        [50.0, 50.0]
    ));
    assert!(!path_contains_fill(
        &center_cmds,
        FillRule::NonZero,
        [15.0, 50.0]
    ));
}

#[test]
fn t511_ed26_paint_selection_respects_evenodd_holes() {
    let mut cmds = rect_path_cmds(0.0, 0.0, 100.0, 100.0);
    cmds.extend(rect_path_cmds(30.0, 30.0, 40.0, 40.0));
    let target = make_element(
        "eo-donut",
        ElementKind::Path {
            commands: cmds,
            fill_rule: FillRule::EvenOdd,
            fill: [50, 120, 220, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        true,
    );

    let mut elements = vec![target];
    let stamp = make_merge_fill("brush", 0.0, 45.0, 100.0, 10.0, [255, 200, 0, 255]);
    let _ = apply_brush_stroke_with_mode(
        &mut elements,
        stamp,
        BrushPaintMode::PaintSelection,
        &["eo-donut".to_string()],
        None,
    );
    let mut saw_yellow = false;
    for el in &elements {
        if let ElementKind::Path {
            commands,
            fill_rule,
            fill,
            ..
        } = &el.kind
            && *fill == [255, 200, 0, 255]
        {
            saw_yellow = true;
            assert!(
                !path_contains_fill(commands, *fill_rule, [50.0, 50.0]),
                "PaintSelection must not paint inside an EvenOdd hole"
            );
            assert!(path_contains_fill(commands, *fill_rule, [15.0, 50.0]));
        }
    }
    assert!(saw_yellow);
}

#[test]
fn t511_ed27_protected_merge_shape_allows_empty_hole_and_whole_lasso_but_refuses_split() {
    let mut cmds = rect_path_cmds(0.0, 0.0, 100.0, 100.0);
    cmds.extend([
        PathCommand::MoveTo { x: 25.0, y: 25.0 },
        PathCommand::LineTo { x: 25.0, y: 75.0 },
        PathCommand::LineTo { x: 75.0, y: 75.0 },
        PathCommand::LineTo { x: 75.0, y: 25.0 },
        PathCommand::Close,
    ]);
    let mut donut = make_element(
        "prot-donut",
        ElementKind::Path {
            commands: cmds,
            fill_rule: FillRule::EvenOdd,
            fill: [200, 80, 80, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        true,
    );
    donut.cache_as_bitmap = true;

    let mut els_hole = vec![donut.clone()];
    let hole_poly = rect_path_cmds(40.0, 40.0, 20.0, 20.0);
    let sel_hole = split_merge_geometry_by_polygon(&mut els_hole, &hole_poly)
        .expect("lasso inside empty hole must not error");
    assert!(sel_hole.is_empty());
    assert_eq!(els_hole.len(), 1);

    let mut els_whole = vec![donut.clone()];
    let whole_poly = rect_path_cmds(-10.0, -10.0, 120.0, 120.0);
    let sel_whole = split_merge_geometry_by_polygon(&mut els_whole, &whole_poly)
        .expect("whole-shape lasso must succeed without splitting");
    assert_eq!(sel_whole, vec!["prot-donut".to_string()]);

    let mut els_erase = vec![donut.clone()];
    let changed = erase_merge_geometry_with_shape(
        &mut els_erase,
        &[[50.0, 50.0]],
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        5.0,
        0.5,
        true,
    )
    .expect("erasing inside empty hole must not error");
    assert!(!changed);
    assert_eq!(els_erase.len(), 1);

    let mut els_half = vec![donut];
    let half_poly = rect_path_cmds(-10.0, -10.0, 60.0, 120.0);
    assert!(split_merge_geometry_by_polygon(&mut els_half, &half_poly).is_err());
}

#[test]
fn t511_ed28_live_corners_preserves_two_point_open_and_closed_subpaths() {
    let mut cmds = vec![
        PathCommand::MoveTo { x: 0.0, y: 0.0 },
        PathCommand::LineTo { x: 50.0, y: 0.0 },
    ];
    cmds.extend(rect_path_cmds(100.0, 0.0, 40.0, 40.0));
    let out = apply_vector_modifier(&cmds, &VectorModifier::LiveCorners { radius: 6.0 });
    let bounds = path_bounds(&out).unwrap().expect("non-empty bounds");
    assert!(
        (bounds.x_min - 0.0).abs() < 1e-6,
        "2-point straight subpath starting at x=0 must be preserved, got x_min={}",
        bounds.x_min
    );

    let single_line = vec![
        PathCommand::MoveTo { x: 5.0, y: 10.0 },
        PathCommand::LineTo { x: 25.0, y: 30.0 },
    ];
    let out_single =
        apply_vector_modifier(&single_line, &VectorModifier::LiveCorners { radius: 8.0 });
    assert_eq!(out_single, single_line);
}

#[test]
fn t511_ed29_pattern_brush_expands_closing_segment_of_closed_contour() {
    let rect = rect_path_cmds(0.0, 0.0, 100.0, 100.0);
    let tile = rect_path_cmds(-2.0, -2.0, 4.0, 4.0);
    let brush = PatternBrushKind::PatternRepeat {
        tile_commands: tile,
        spacing: 20.0,
    };
    let expanded = expand_pattern_brush_stroke(&rect, 2.0, &brush);
    let has_left_edge_tile = expanded.iter().any(|cmd| match cmd {
        PathCommand::MoveTo { x, y } | PathCommand::LineTo { x, y } => {
            x.abs() <= 5.0 && *y >= 25.0 && *y <= 75.0
        }
        _ => false,
    });
    assert!(
        has_left_edge_tile,
        "closed contour pattern brush must stamp along the closing segment"
    );
}

#[test]
fn t511_ed30_asset_warp_enforces_max_path_commands_on_bake_and_evaluate() {
    let mut cmds = Vec::with_capacity(7_001);
    cmds.push(PathCommand::MoveTo { x: 0.0, y: 0.0 });
    for i in 1..=7_000 {
        cmds.push(PathCommand::LineTo {
            x: (i % 100) as f64,
            y: (i / 100) as f64,
        });
    }
    let shape = make_element(
        "mesh-shape",
        ElementKind::Path {
            commands: cmds,
            fill_rule: FillRule::NonZero,
            fill: [100, 150, 250, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        false,
    );
    let rig = AssetWarpRig {
        element_id: "mesh-shape".into(),
        pins: vec![WarpPin {
            id: "p1".into(),
            kind: WarpPinKind::Open,
            rest_pos: [0.0, 0.0],
            pos: [10.0, 5.0],
            rotation: 0.0,
            stiffness: 0.5,
        }],
        envelop_subdivisions: 16,
    };
    assert!(try_apply_asset_warp_to_element(&shape, &rig).is_err());

    let mut kf = Keyframe {
        frame: 0,
        elements: vec![shape],
        asset_warps: vec![rig],
        ..Default::default()
    };
    assert!(kf.try_bake_asset_warp("mesh-shape").is_err());
    assert!(!kf.bake_asset_warp("mesh-shape"));
    assert_eq!(kf.asset_warps.len(), 1);

    let mut layer = make_layer("l1", "Layer 1");
    layer.keyframes = vec![kf];
    let sampled = sample_layer(&layer, 0);
    assert_eq!(sampled.len(), 1);
    if let ElementKind::Path { commands, .. } = &sampled[0].kind {
        assert!(commands.len() <= MAX_PATH_COMMANDS);
        assert!(validate_path_commands(commands).is_ok());
    } else {
        panic!("expected Path");
    }
}

#[test]
fn t511_ed31_pattern_and_dashed_strokes_enforce_max_path_commands_and_fallback() {
    let long_line = vec![
        PathCommand::MoveTo { x: 0.0, y: 0.0 },
        PathCommand::LineTo {
            x: 100_000.0,
            y: 0.0,
        },
    ];
    let mut tile = Vec::with_capacity(501);
    tile.push(PathCommand::MoveTo { x: 0.0, y: 0.0 });
    for i in 1..=500 {
        tile.push(PathCommand::LineTo {
            x: (i % 10) as f64,
            y: (i / 10) as f64,
        });
    }
    let huge_brush = PatternBrushKind::PatternRepeat {
        tile_commands: tile,
        spacing: 2.0,
    };
    assert!(try_expand_pattern_brush_stroke(&long_line, 2.0, &huge_brush).is_none());

    let base_el = make_element(
        "long-stroke",
        ElementKind::Path {
            commands: long_line,
            fill_rule: FillRule::NonZero,
            fill: [0, 0, 0, 0],
            stroke: [255, 0, 0, 255],
            stroke_width: 2.0,
        },
        false,
    );
    let app = ElementAppearance {
        element_id: "long-stroke".into(),
        entries: vec![AppearancePaintEntry::Stroke {
            color: [0, 255, 0, 255],
            gradient: None,
            width: 3.0,
            swatch_id: None,
            offset_distance: 0.0,
            pattern_brush: Some(PatternBrushKind::DashPattern {
                dash: 0.5,
                gap: 0.5,
            }),
            opacity: 1.0,
        }],
        ..Default::default()
    };
    let evaluated = evaluate_element_appearance(&base_el, &app);
    assert_eq!(evaluated.len(), 1);
    if let ElementKind::Path { commands, .. } = &evaluated[0].kind {
        assert_eq!(commands.len(), 2);
        assert!(validate_path_commands(commands).is_ok());
    } else {
        panic!("expected fallback Path");
    }
}

#[test]
fn t511_ed35_convert_to_keyframes_avoids_double_baking_parenting_filters_warps_and_appearances() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    project.fps = 24;
    project.symbols[0].timeline.frame_count = 5;
    project.symbols[0].timeline.layers = vec![make_layer("lyr", "Art")];
    let layer = &mut project.symbols[0].timeline.layers[0];
    layer.properties.filters.push(FilterSpec::Blur {
        blur_x: 4.0,
        blur_y: 4.0,
        quality: 1,
    });

    let mut parent_start = make_merge_fill("parent", 0.0, 0.0, 10.0, 10.0, [255, 0, 0, 255]);
    parent_start.transform.x = 10.0;
    let mut child_start = make_merge_fill("child", 0.0, 0.0, 10.0, 10.0, [0, 255, 0, 255]);
    child_start.transform.x = 5.0;

    let mut parent_end = parent_start.clone();
    parent_end.transform.x = 50.0;
    let child_end = child_start.clone();

    let k0 = Keyframe {
        frame: 0,
        elements: vec![parent_start, child_start],
        tween: Some(Easing::Linear),
        tween_kind: TweenKind::Classic,
        element_parents: vec![ElementParentLink {
            child_id: "child".into(),
            parent_id: "parent".into(),
        }],
        filters: vec![FilterSpec::Blur {
            blur_x: 2.0,
            blur_y: 2.0,
            quality: 1,
        }],
        ..Default::default()
    };
    let k4 = Keyframe {
        frame: 4,
        elements: vec![parent_end, child_end],
        filters: vec![FilterSpec::Blur {
            blur_x: 10.0,
            blur_y: 10.0,
            quality: 1,
        }],
        ..Default::default()
    };
    layer.keyframes = vec![k0, k4];

    let before_f2 = sample_layer_in_at_fps(
        &project.symbols[0].timeline,
        &project.symbols[0].timeline.layers[0],
        2,
        24.0,
    );
    let before_child = before_f2.iter().find(|e| e.id == "child").unwrap();
    assert!((before_child.transform.x - 35.0).abs() < 1e-6);
    assert_eq!(before_child.filters.len(), 2);

    edit_frames(
        &mut project,
        &root_id,
        TimelineEdit::ConvertToKeyframes {
            range: FrameRange {
                layers: vec!["lyr".into()],
                start: 1,
                end: 4,
            },
            blank: false,
        },
    )
    .unwrap();

    let after_f2 = sample_layer_in_at_fps(
        &project.symbols[0].timeline,
        &project.symbols[0].timeline.layers[0],
        2,
        24.0,
    );
    let after_child = after_f2.iter().find(|e| e.id == "child").unwrap();
    assert!(
        (after_child.transform.x - 35.0).abs() < 1e-6,
        "parenting transform must not apply twice after ConvertToKeyframes (got {})",
        after_child.transform.x
    );
    assert_eq!(
        after_child.filters.len(),
        2,
        "layer/keyframe filters must not duplicate after ConvertToKeyframes"
    );
}

#[test]
fn t511_ed36_classic_and_shape_tween_partner_lookup_preserves_order() {
    let mut from_els = Vec::new();
    let mut to_els = Vec::new();
    for i in 0..64 {
        let mut a = make_merge_fill(&format!("el-{i}"), 0.0, 0.0, 10.0, 10.0, [255, 0, 0, 255]);
        a.transform.x = i as f64;
        from_els.push(a);
    }
    for i in (0..64).rev() {
        let mut b = make_merge_fill(&format!("el-{i}"), 0.0, 0.0, 10.0, 10.0, [0, 0, 255, 255]);
        b.transform.x = i as f64 + 100.0;
        to_els.push(b);
    }
    let mut layer = make_layer("l", "L");
    layer.keyframes = vec![
        Keyframe {
            frame: 0,
            elements: from_els.clone(),
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Classic,
            ..Default::default()
        },
        Keyframe {
            frame: 2,
            elements: to_els.clone(),
            ..Default::default()
        },
    ];
    let mid = sample_layer(&layer, 1);
    assert_eq!(mid.len(), 64);
    for (i, el) in mid.iter().enumerate() {
        assert_eq!(el.id, format!("el-{i}"));
        assert!((el.transform.x - (i as f64 + 50.0)).abs() < 1e-6);
    }

    let shape_mid = shape_tween_elements(&from_els, &to_els, 0.5);
    assert_eq!(shape_mid.len(), 64);
    for (i, el) in shape_mid.iter().enumerate() {
        assert_eq!(el.id, format!("el-{i}"));
    }
}

#[test]
fn t511_ed38_project_color_cache_collects_direct_and_cyclic_symbol_colors() {
    let mut project = Project::blank();
    let mut sym_a = make_clip_symbol("sym-a", "A");
    sym_a.timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill(
            "fill-a",
            0.0,
            0.0,
            10.0,
            10.0,
            [12, 34, 56, 255],
        ));
    sym_a.timeline.layers[0].keyframes[0]
        .elements
        .push(make_element(
            "inst-b",
            ElementKind::Instance {
                symbol_id: "sym-b".into(),
                playback: InstancePlayback::Independent,
            },
            false,
        ));
    let mut sym_b = make_clip_symbol("sym-b", "B");
    sym_b.timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill(
            "fill-b",
            0.0,
            0.0,
            10.0,
            10.0,
            [78, 90, 12, 255],
        ));
    sym_b.timeline.layers[0].keyframes[0]
        .elements
        .push(make_element(
            "inst-a",
            ElementKind::Instance {
                symbol_id: "sym-a".into(),
                playback: InstancePlayback::Independent,
            },
            false,
        ));
    project.symbols.push(sym_a);
    project.symbols.push(sym_b);

    let root_inst = make_element(
        "stage-inst",
        ElementKind::Instance {
            symbol_id: "sym-a".into(),
            playback: InstancePlayback::Independent,
        },
        false,
    );
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(root_inst);

    let mut cache = ProjectColorCache::new(&project);
    let kf = &project.symbols[0].timeline.layers[0].keyframes[0];
    let el = &kf.elements[0];
    let colors = collect_element_colors_with_cache(kf, el, &mut cache);
    assert!(colors.contains(&[12, 34, 56, 255]));
    assert!(colors.contains(&[78, 90, 12, 255]));
    assert!(element_uses_color_with_cache(
        kf,
        el,
        [78, 90, 12, 255],
        &mut cache
    ));
}

#[test]
fn t511_ed41_timeline_markers_work_area_and_perspective_grid_survive_leading_folders() {
    let mut folder = make_layer("folder-0", "Folder");
    folder.properties.role = LayerRole::Folder;
    folder.keyframes.clear();
    let art = make_layer("art-1", "Art");

    let mut timeline = Timeline {
        frame_count: 20,
        layers: vec![folder.clone(), art],
        scripts: Vec::new(),
        guides: Vec::new(),
    };

    timeline.set_work_area(Some(motion_tools::PreviewWorkArea {
        enabled: true,
        in_frame: 2,
        out_frame: 10,
        skip_nth_frame: 0,
    }));
    timeline.set_markers(vec![motion_tools::TimelineMarker {
        id: "m1".into(),
        frame: 4,
        duration_frames: 3,
        name: "Cue".into(),
        comment: "Note".into(),
        color_tag: Some("orange".into()),
        cue_point_parameters: BTreeMap::new(),
    }]);
    timeline.set_perspective_grid(Some(PerspectiveGridSpec::default()));

    assert!(
        timeline.layers[0].keyframes.is_empty(),
        "Folder layer must stay keyframeless"
    );
    assert_eq!(
        timeline.work_area().map(|w| (w.in_frame, w.out_frame)),
        Some((2, 10))
    );
    assert_eq!(timeline.markers().len(), 1);
    assert!(timeline.perspective_grid().is_some());

    let mut folders_only = Timeline {
        frame_count: 10,
        layers: vec![folder],
        scripts: Vec::new(),
        guides: Vec::new(),
    };
    folders_only.set_markers(vec![motion_tools::TimelineMarker {
        id: "m2".into(),
        frame: 0,
        duration_frames: 1,
        name: "Saved".into(),
        comment: String::new(),
        color_tag: None,
        cue_point_parameters: BTreeMap::new(),
    }]);
    assert_eq!(folders_only.markers().len(), 1);
}

#[test]
fn t511_ed43_is_reserved_internal_resource_path_covers_fonts_and_publish_profiles() {
    assert!(is_reserved_internal_resource_path("neoflash/fonts.json"));
    assert!(is_reserved_internal_resource_path("/NEOFLASH/custom.json"));
    assert!(is_reserved_internal_resource_path("publish/profiles.json"));
    assert!(is_reserved_internal_resource_path(
        "library/shared_libraries.json"
    ));
    assert!(!is_reserved_internal_resource_path("images/logo.png"));
    assert!(!is_reserved_internal_resource_path("audio/click.wav"));
}

#[test]
fn t511_ed44_expand_appearance_and_vector_effects_reserve_ids_and_materialize_blends() {
    let base = make_merge_fill("shape", 0.0, 0.0, 20.0, 20.0, [255, 0, 0, 255]);
    let sibling = make_merge_fill("shape-app-1", 50.0, 0.0, 20.0, 20.0, [0, 0, 255, 255]);
    let app = ElementAppearance {
        element_id: "shape".into(),
        entries: vec![
            AppearancePaintEntry::Fill {
                color: [255, 0, 0, 255],
                gradient: None,
                swatch_id: None,
                offset: [0.0, 0.0],
                opacity: 1.0,
            },
            AppearancePaintEntry::Stroke {
                color: [0, 255, 0, 255],
                gradient: None,
                width: 2.0,
                swatch_id: None,
                offset_distance: 0.0,
                pattern_brush: None,
                opacity: 1.0,
            },
        ],
        ..Default::default()
    };
    let mut kf = Keyframe {
        frame: 0,
        elements: vec![base, sibling],
        appearances: vec![app],
        ..Default::default()
    };
    assert!(!kf.expand_element_appearance("shape").is_empty());
    let unique: HashSet<&str> = kf.elements.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(
        unique.len(),
        kf.elements.len(),
        "expanded appearance IDs must be collision-free"
    );

    let src = make_merge_fill("blend-src", 0.0, 0.0, 10.0, 10.0, [255, 0, 0, 255]);
    let dst = make_merge_fill("blend-dst", 100.0, 0.0, 10.0, 10.0, [0, 255, 0, 255]);
    let mut blend_kf = Keyframe {
        frame: 0,
        elements: vec![src, dst],
        vector_effects: vec![ElementVectorEffects {
            element_id: "blend-src".into(),
            vector_blend: Some(VectorBlendSpec {
                target_element_id: "blend-dst".into(),
                spacing: VectorBlendSpacing::SpecifiedSteps(3),
                align_to_path: false,
                spine: None,
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(blend_kf.expand_element_vector_effects("blend-src"));
    assert_eq!(blend_kf.elements.len(), 5);
    assert!(blend_kf.vector_effects.is_empty());
}

#[test]
fn t511_ed45_shared_library_sync_respects_donor_url_and_always_update() {
    let mut donor_right = Project::blank();
    let mut d_sym = make_clip_symbol("d-btn", "SharedBtn");
    d_sym.timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill(
            "new-art",
            0.0,
            0.0,
            50.0,
            50.0,
            [0, 200, 50, 255],
        ));
    donor_right.symbols.push(d_sym.clone());
    donor_right.set_shared_library(
        "d-btn",
        Some(SharedLibraryLinkage {
            symbol_id: "d-btn".into(),
            url: "libs/shared.swf".into(),
            export_for_runtime: true,
            import_for_runtime: false,
            always_update: true,
        }),
    );

    let mut donor_wrong = Project::blank();
    donor_wrong.symbols.push(d_sym);
    donor_wrong.set_shared_library(
        "d-btn",
        Some(SharedLibraryLinkage {
            symbol_id: "d-btn".into(),
            url: "libs/other.swf".into(),
            export_for_runtime: true,
            import_for_runtime: false,
            always_update: true,
        }),
    );

    let mut recipient = Project::blank();
    let r_auto = make_clip_symbol("r-auto", "SharedBtn");
    let mut d_manual_donor_sym = make_clip_symbol("d-manual", "ManualBtn");
    d_manual_donor_sym.timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill(
            "manual-art",
            0.0,
            0.0,
            30.0,
            30.0,
            [200, 50, 0, 255],
        ));
    donor_right.symbols.push(d_manual_donor_sym);
    donor_right.set_shared_library(
        "d-manual",
        Some(SharedLibraryLinkage {
            symbol_id: "d-manual".into(),
            url: "libs/shared.swf".into(),
            export_for_runtime: true,
            import_for_runtime: false,
            always_update: true,
        }),
    );

    let r_manual = make_clip_symbol("r-manual", "ManualBtn");
    recipient.symbols.push(r_auto);
    recipient.symbols.push(r_manual);
    recipient.set_shared_library(
        "r-auto",
        Some(SharedLibraryLinkage {
            symbol_id: "r-auto".into(),
            url: "./libs\\shared.swf".into(),
            export_for_runtime: false,
            import_for_runtime: true,
            always_update: true,
        }),
    );
    recipient.set_shared_library(
        "r-manual",
        Some(SharedLibraryLinkage {
            symbol_id: "r-manual".into(),
            url: "libs/shared.swf".into(),
            export_for_runtime: false,
            import_for_runtime: true,
            always_update: false,
        }),
    );

    assert_eq!(
        recipient.sync_shared_library_for_open(&donor_wrong, Some("libs/other.swf")),
        0
    );
    assert_eq!(
        recipient.sync_shared_library_for_open(&donor_right, Some("libs/shared.swf")),
        1
    );
    assert_eq!(
        recipient.symbol("r-auto").unwrap().timeline.layers[0].keyframes[0]
            .elements
            .len(),
        1
    );
    assert!(
        recipient.symbol("r-manual").unwrap().timeline.layers[0].keyframes[0]
            .elements
            .is_empty(),
        "always_update=false symbol must not auto-sync on open"
    );

    // Both films have an empty payload. The donor's ID is already a source
    // ID here and its library path collides after Unicode case conversion.
    let id = "ф".repeat(128);
    let donor_url = "https://example.org/donor.mp4";
    let local_url = "https://example.org/local.mp4";
    donor_right.resources.push(
        ResourceUnit::new_video_source(
            &id,
            "media/Épisode.mp4",
            "video/mp4",
            VideoDeploymentMode::Progressive,
            donor_url,
        )
        .unwrap(),
    );
    donor_right.symbol_mut("d-btn").unwrap().timeline.layers[0].keyframes[0].video =
        Some(TimelineVideoSpan {
            resource: id.clone(),
            deployment: VideoDeploymentMode::Progressive,
            ..Default::default()
        });
    recipient.sources.push(SourceUnit {
        id: id.clone(),
        path: "script.js".into(),
        language: ScriptLanguage::JavaScript,
        source: String::new(),
    });
    recipient.resources.push(
        ResourceUnit::new_video_source(
            "local",
            "media/épisode.mp4",
            "video/mp4",
            VideoDeploymentMode::Progressive,
            local_url,
        )
        .unwrap(),
    );
    // Older files use the path itself as the URL. A collision must only
    // rename the logical library entry, never the case-sensitive URL.
    let legacy_url = "https://example.org/Film.mp4";
    let mut legacy = ResourceUnit::from_bytes("legacy", "film.mp4", "video/mp4", &[]).unwrap();
    legacy.path = legacy_url.into();
    donor_right.resources.push(legacy.clone());
    legacy.id = "local-legacy".into();
    legacy.path = legacy_url.to_lowercase();
    recipient.resources.push(legacy);
    let mut layer = make_layer("legacy-film", "Film");
    layer.keyframes[0].video = Some(TimelineVideoSpan {
        resource: "legacy".into(),
        deployment: VideoDeploymentMode::Progressive,
        ..Default::default()
    });
    donor_right
        .symbol_mut("d-btn")
        .unwrap()
        .timeline
        .layers
        .push(layer);
    donor_right.upgrade_format_for_features();
    donor_right.validate().unwrap();
    recipient.upgrade_format_for_features();
    recipient.validate().unwrap();
    for _ in 0..2 {
        assert_eq!(
            recipient.sync_shared_library_for_open(&donor_right, Some("libs/shared.swf")),
            1
        );
        recipient.validate().unwrap();
        let span = recipient.symbol("r-auto").unwrap().timeline.layers[0].keyframes[0]
            .video
            .as_ref()
            .unwrap();
        assert_ne!(span.resource, id);
        assert_eq!(
            resolve_video_source(&recipient, span).unwrap().url_or_path,
            donor_url
        );
        assert_eq!(
            resolve_video_resource_source(&recipient, "local")
                .unwrap()
                .url_or_path,
            local_url
        );
        assert_eq!(
            resolve_video_resource_source(&recipient, "legacy")
                .unwrap()
                .url_or_path,
            legacy_url
        );
        assert_eq!(
            recipient.resources.iter().filter(|r| r.is_video()).count(),
            4
        );
    }
}

#[test]
fn t511_rt10_canonicalize_format_runs_and_linear_paste_sweep() {
    let fmt_red = TextFormat {
        color: 0xFF0000,
        ..Default::default()
    };
    let fmt_blue = TextFormat {
        color: 0x0000FF,
        ..Default::default()
    };

    let runs = vec![
        TextFormatRun {
            start: 2,
            end: 6,
            format: fmt_red,
        },
        TextFormatRun {
            start: 0,
            end: 10,
            format: fmt_blue,
        },
    ];
    let canon = canonicalize_format_runs(&runs);
    assert_eq!(canon.len(), 3);
    assert_eq!(
        (canon[0].start, canon[0].end, canon[0].format.color),
        (0, 2, 0x0000FF)
    );
    assert_eq!(
        (canon[1].start, canon[1].end, canon[1].format.color),
        (2, 6, 0xFF0000)
    );
    assert_eq!(
        (canon[2].start, canon[2].end, canon[2].format.color),
        (6, 10, 0x0000FF)
    );

    let mut field = TextFieldState {
        multiline: true,
        ..Default::default()
    };
    let mut big_text = String::with_capacity(10_000);
    let mut big_runs = Vec::with_capacity(5_000);
    let mut u16_pos = 0u32;
    for i in 0..5_000 {
        let ch = if i % 5 == 0 { "😀" } else { "a" };
        let len16 = ch.encode_utf16().count() as u32;
        let f = TextFormat {
            color: if i % 2 == 0 { 0x112233 } else { 0x445566 },
            ..Default::default()
        };
        big_runs.push(TextFormatRun {
            start: u16_pos,
            end: u16_pos + len16,
            format: f,
        });
        big_text.push_str(ch);
        u16_pos += len16;
    }
    let caret = field
        .replace_utf16_range_with_runs(0, 0, &big_text, &big_runs, None)
        .unwrap();
    assert_eq!(caret, u16_pos as usize);
    assert_eq!(field.format_runs.len(), 5_000);
}

#[test]
fn t511_rt11_stage3d_presented_and_backbuffer_dimensions_zero_copy() {
    let mut arena = Stage3dArena::default();
    let ctx = arena
        .create_context("software", "baselineConstrained")
        .unwrap();
    assert_eq!(arena.presented_dimensions(ctx).unwrap(), (0, 0));
    assert!(matches!(
        arena.backbuffer_dimensions(ctx),
        Err(Fte3dError::IllegalOperation(_))
    ));

    arena.configure_back_buffer(ctx, 320, 240, 0, true).unwrap();
    assert_eq!(arena.backbuffer_dimensions(ctx).unwrap(), (320, 240));
    assert_eq!(arena.presented_dimensions(ctx).unwrap(), (0, 0));

    arena
        .clear(ctx, 0.0, 0.0, 0.0, 1.0, 1.0, 0, u32::MAX)
        .unwrap();
    arena.present(ctx).unwrap();
    assert_eq!(arena.presented_dimensions(ctx).unwrap(), (320, 240));
}

#[test]
fn t511_rt13_decode_swf_jpeg_with_alpha_tags_6_21_35_and_90() {
    let mut jpeg_bytes = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_bytes, 100)
        .encode(&[0u8, 0, 0, 128, 0, 0], 2, 1, ExtendedColorType::Rgb8)
        .unwrap();

    let mut tag21 = vec![7u8, 0];
    tag21.extend_from_slice(&[0xFF, 0xD9, 0xFF, 0xD8]);
    tag21.extend_from_slice(&jpeg_bytes);
    let (id21, dec21) = decode_swf_jpeg_bitmap_tag(21, &tag21, None).unwrap();
    assert_eq!(id21, 7);
    assert_eq!(dec21.media_type, "image/jpeg");
    assert_eq!((dec21.width, dec21.height), (2, 1));

    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(&[0u8, 128u8]).unwrap();
    let alpha_zlib = z.finish().unwrap();

    let mut tag35 = vec![9u8, 0];
    tag35.extend_from_slice(&(jpeg_bytes.len() as u32).to_le_bytes());
    tag35.extend_from_slice(&jpeg_bytes);
    tag35.extend_from_slice(&alpha_zlib);
    let (png35, mime35) = decode_swf_jpeg_with_alpha(35, &tag35, None).unwrap();
    assert_eq!(mime35, "image/png");
    let img35 = image::load_from_memory(&png35).unwrap().into_rgba8();
    assert_eq!(img35.get_pixel(0, 0).0, [0, 0, 0, 0]);
    let right_px = img35.get_pixel(1, 0).0;
    assert_eq!(right_px[3], 128);
    assert!(
        right_px[0] >= 240,
        "premultiplied 128/128 red should un-premultiply near 255, got {}",
        right_px[0]
    );

    let mut tag90 = vec![11u8, 0];
    tag90.extend_from_slice(&(jpeg_bytes.len() as u32).to_le_bytes());
    tag90.extend_from_slice(&[0x00, 0x01]);
    tag90.extend_from_slice(&jpeg_bytes);
    tag90.extend_from_slice(&alpha_zlib);
    let (id90, dec90) = decode_swf_jpeg_bitmap_tag(90, &tag90, None).unwrap();
    assert_eq!(id90, 11);
    assert_eq!(dec90.media_type, "image/png");

    let sos_pos = jpeg_bytes
        .windows(2)
        .position(|w| w == [0xFF, 0xDA])
        .expect("JPEG SOS marker");
    let mut tables = jpeg_bytes[..sos_pos].to_vec();
    tables.extend_from_slice(&[0xFF, 0xD9]);
    let mut body = vec![0xFF, 0xD8];
    body.extend_from_slice(&jpeg_bytes[sos_pos..]);
    let mut tag6 = vec![13u8, 0];
    tag6.extend_from_slice(&body);
    let (id6, dec6) = decode_swf_jpeg_bitmap_tag(6, &tag6, Some(&tables)).unwrap();
    assert_eq!(id6, 13);
    assert_eq!((dec6.width, dec6.height), (2, 1));
}

#[test]
fn t511_rt14_amf_and_sol_externalizable_offset_readers() {
    let payload_a = [0xDE, 0xAD, 0xBE, 0xEF];
    let payload_b = [0xCA, 0xFE];
    let graph = AmfGraph {
        root: AmfValue::Ref(0),
        nodes: vec![
            AmfNode::Object {
                class_name: None,
                entries: vec![
                    ("first".into(), AmfValue::Ref(1)),
                    ("second".into(), AmfValue::Ref(2)),
                ],
            },
            AmfNode::Externalizable {
                class_name: "pkg.Custom".into(),
                base64: base64::engine::general_purpose::STANDARD.encode(payload_a),
                ext_token: None,
            },
            AmfNode::Externalizable {
                class_name: "pkg.Custom".into(),
                base64: base64::engine::general_purpose::STANDARD.encode(payload_b),
                ext_token: None,
            },
        ],
    };
    let encoded = amf_encode(3, &graph).unwrap();
    let mut offsets = Vec::new();
    let mut cb = |cls: &str, off: usize| -> Result<(usize, Option<usize>), String> {
        assert_eq!(cls, "pkg.Custom");
        let len = if encoded[off..].starts_with(&payload_a) {
            4
        } else {
            2
        };
        let tok = offsets.len();
        offsets.push(off);
        Ok((len, Some(tok)))
    };
    let dec = AmfDecoded::decode_with_ext_offset(3, &encoded, Some(&mut cb)).unwrap();
    assert_eq!(offsets.len(), 2);
    assert_eq!(&encoded[offsets[0]..offsets[0] + 4], &payload_a);
    assert_eq!(&encoded[offsets[1]..offsets[1] + 2], &payload_b);
    assert_eq!(dec.consumed, encoded.len());

    let sol = graph.encode_sol("test/ext", 3).unwrap();
    let mut sol_offsets = Vec::new();
    let mut sol_cb = |_cls: &str, off: usize| -> Result<(usize, Option<usize>), String> {
        let len = if sol[off..].starts_with(&payload_a) {
            4
        } else {
            2
        };
        let tok = sol_offsets.len();
        sol_offsets.push(off);
        Ok((len, Some(tok)))
    };
    let (name, fmt, sol_dec) =
        AmfDecoded::decode_sol_with_ext_offset(&sol, Some(&mut sol_cb)).unwrap();
    assert_eq!(name, "test/ext");
    assert_eq!(fmt, 3);
    assert_eq!(&sol[sol_offsets[0]..sol_offsets[0] + 4], &payload_a);
    assert_eq!(&sol[sol_offsets[1]..sol_offsets[1] + 2], &payload_b);
    assert_eq!(sol_dec.consumed, sol.len());
}

#[test]
fn t511_rt20_multi_scene_property_expressions_use_scene_local_frame_and_time() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    project.fps = 24;
    project.symbols[0].timeline.frame_count = 10;

    let mut scene2 = make_clip_symbol("scene-2", "Scene 2");
    scene2.timeline.frame_count = 5;
    scene2.timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill(
            "s2-box",
            0.0,
            0.0,
            20.0,
            20.0,
            [255, 100, 0, 255],
        ));
    scene2.timeline.layers[0].keyframes[0].property_expressions = vec![
        PropertyExpression {
            property: TweenProperty::X,
            expression: "frame * 10".into(),
            ..Default::default()
        },
        PropertyExpression {
            property: TweenProperty::Y,
            expression: "spring(2, 1.5, 20)".into(),
            phase: 0.5,
            ..Default::default()
        },
    ];
    let authored_f0 = sample_layer_in_at_fps(&scene2.timeline, &scene2.timeline.layers[0], 0, 24.0);
    let authored_f2 = sample_layer_in_at_fps(&scene2.timeline, &scene2.timeline.layers[0], 2, 24.0);

    project.symbols.push(scene2);
    project.scenes = vec![root_id, "scene-2".into()];
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let (flat, ranges) = flatten_scenes_with_ranges(&project);
    flat.validate()
        .expect("flattened multi-scene project with expressions must validate");

    let json = serde_json::to_string(&flat).unwrap();
    let deserialized_flat: Project = serde_json::from_str(&json).unwrap();

    let eval_f10 = evaluate(&deserialized_flat, &deserialized_flat.root, 10);
    let eval_f12 = evaluate(&deserialized_flat, &deserialized_flat.root, 12);
    assert!((eval_f10[0].transform[4] - authored_f0[0].transform.x).abs() < 1e-9);
    assert!((eval_f10[0].transform[5] - authored_f0[0].transform.y).abs() < 1e-9);
    assert!((eval_f12[0].transform[4] - authored_f2[0].transform.x).abs() < 1e-9);
    assert!((eval_f12[0].transform[5] - authored_f2[0].transform.y).abs() < 1e-9);

    let mut player = Player::new(&deserialized_flat);
    player.set_scenes(&deserialized_flat, ranges).unwrap();
    assert!(player.control(&deserialized_flat, &[], PlaybackCommand::GotoAndStop(10),));
    let draws = player.evaluate(&deserialized_flat);
    assert!((draws[0].transform[4] - authored_f0[0].transform.x).abs() < 1e-9);
    assert!((draws[0].transform[5] - authored_f0[0].transform.y).abs() < 1e-9);
}

#[test]
fn t511_rt21_failed_loader_mount_replacement_preserves_previous_child() {
    let mut host = Project::blank();
    let mut player = Player::new(&host);
    let loader = player.create_display(DynamicKind::Loader).unwrap();

    let mut valid_child = Project::blank();
    valid_child.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill(
            "ok-rect",
            0.0,
            0.0,
            25.0,
            25.0,
            [0, 200, 80, 255],
        ));
    valid_child.upgrade_format_for_features();
    let first_mount = player
        .loader_mount_project(&mut host, &loader, valid_child, false)
        .expect("initial mount succeeds");
    let first_content = first_mount.mutation.content_ref.expect("content ref");
    assert!(player.object_alive(&first_content));
    let sym_count_after_first = host.symbols.len();
    let res_count_after_first = host.resources.len();

    let mut leaf = make_clip_symbol("leaf", "Leaf");
    for i in 0..1005 {
        leaf.timeline.layers[0].keyframes[0]
            .elements
            .push(make_merge_fill(
                &format!("lf-{i}"),
                0.0,
                0.0,
                2.0,
                2.0,
                [1, 2, 3, 255],
            ));
    }
    let mut bad_child = Project::blank();
    for i in 0..101 {
        bad_child.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(make_element(
                &format!("inst-{i}"),
                ElementKind::Instance {
                    symbol_id: "leaf".into(),
                    playback: InstancePlayback::Independent,
                },
                false,
            ));
    }
    bad_child.symbols.push(leaf);
    bad_child.upgrade_format_for_features();

    assert!(
        player
            .loader_mount_project(&mut host, &loader, bad_child, false)
            .is_err(),
        "over-budget child replacement must fail"
    );

    assert!(
        player.object_alive(&first_content),
        "failed replacement must not retire the previously mounted child"
    );
    assert_eq!(host.symbols.len(), sym_count_after_first);
    assert_eq!(host.resources.len(), res_count_after_first);
}

#[test]
fn t511_rt28_discard_provisional_display_reclaims_detached_but_keeps_attached() {
    let mut project = Project::blank();
    let mut linked = make_clip_symbol("linked-mc", "LinkedMc");
    linked.linkage_id = Some("ExportedClip".into());
    project.symbols.push(linked);

    let mut player = Player::new(&project);

    for i in 0..5_000 {
        let obj = if i % 2 == 0 {
            player.create_display(DynamicKind::Sprite).unwrap()
        } else {
            player.create_linked(&project, "ExportedClip").unwrap()
        };
        assert!(player.discard_provisional_display(&obj));
        assert!(!player.object_alive(&obj));
    }

    let attached = player.create_display(DynamicKind::Sprite).unwrap();
    player
        .stage_mutate(
            &project,
            StageMutation::Add {
                child: attached.clone(),
                index: None,
            },
        )
        .unwrap();
    assert!(!player.discard_provisional_display(&attached));
    assert!(player.object_alive(&attached));

    let child = player.create_display(DynamicKind::Shape).unwrap();
    player
        .display_mutate(
            &project,
            DisplayMutation::Add {
                parent: attached.clone(),
                child: child.clone(),
                index: None,
            },
        )
        .unwrap();
    assert!(!player.discard_provisional_display(&child));
    assert!(player.object_alive(&child));
}

// ============================================================================
// Wave 2A Regression Tests (ED-54, ED-82..84, ED-111..115, ED-119..120, IO-73..74, RT-86..89, AIR-01..03)
// ============================================================================

#[test]
fn t511_ed54_custom_grid_envelope_warp_maps_normalized_uv_into_non_origin_bounds() {
    let bounds = [100.0, 50.0, 200.0, 100.0];
    let mut control_points = Vec::with_capacity(9);
    for r in 0..=2 {
        for c in 0..=2 {
            control_points.push([(c as f64) * 0.5, (r as f64) * 0.5]);
        }
    }
    let identity_warp = EnvelopeWarp {
        preset: EnvelopeWarpPreset::CustomGrid,
        rows: 2,
        cols: 2,
        control_points: control_points.clone(),
        ..EnvelopeWarp::default()
    };
    for pt in [[100.0, 50.0], [200.0, 100.0], [300.0, 150.0]] {
        let mapped = apply_envelope_warp_to_point(&identity_warp, pt, bounds);
        assert!(
            (mapped[0] - pt[0]).abs() < 1e-9 && (mapped[1] - pt[1]).abs() < 1e-9,
            "identity CustomGrid must preserve non-origin coordinates: got {mapped:?} for {pt:?}"
        );
    }

    // Shift center UV handle from (0.5, 0.5) -> (0.6, 0.8) => stage [220.0, 130.0]
    control_points[4] = [0.6, 0.8];
    let shifted_warp = EnvelopeWarp {
        preset: EnvelopeWarpPreset::CustomGrid,
        rows: 2,
        cols: 2,
        control_points,
        ..EnvelopeWarp::default()
    };
    let center = apply_envelope_warp_to_point(&shifted_warp, [200.0, 100.0], bounds);
    assert!((center[0] - 220.0).abs() < 1e-9);
    assert!((center[1] - 130.0).abs() < 1e-9);
}

#[test]
fn t511_ed82_dense_vector_mesh_tessellates_without_dropping_and_partitions_u16_batches() {
    let triangles: Vec<VectorMeshTriangle> = (0..25_000u32)
        .map(|i| {
            let x = (i as f64) * 3.0;
            VectorMeshTriangle {
                points: [[x, 0.0], [x + 1.0, 0.0], [x, 1.0]],
                colors: [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]],
            }
        })
        .collect();
    let mesh = VectorMeshPaint {
        patches: Vec::new(),
        triangles,
        linear_rgb: false,
    };
    assert!(mesh.validate().is_ok());
    let tess = mesh.tessellate(None, ColorTransform::default());
    assert_eq!(
        tess.indices.len(),
        25_000 * 3,
        "dense validated mesh (>65,535 vertices) must not truncate triangles"
    );
    assert!(tess.vertices.len() > TessellatedColorMesh::MAX_U16_BATCH_VERTICES);

    let batches = tess.partition_u16_batches();
    assert!(batches.len() >= 2);
    let total_batch_indices: usize = batches.iter().map(|b| b.indices.len()).sum();
    assert_eq!(total_batch_indices, 25_000 * 3);
    for batch in &batches {
        assert!(batch.vertices.len() <= TessellatedColorMesh::MAX_U16_BATCH_VERTICES);
        assert!(
            batch
                .indices
                .iter()
                .all(|&idx| (idx as usize) < batch.vertices.len())
        );
    }
}

#[test]
fn t511_ed83_expand_vector_effects_and_appearance_preserve_gradient_mesh_and_blend_steps() {
    let base = make_merge_fill("mesh-el", 10.0, 20.0, 80.0, 60.0, [200, 100, 50, 255]);
    let target = make_merge_fill("blend-end", 160.0, 20.0, 80.0, 60.0, [50, 100, 200, 255]);
    let gm = GradientMesh {
        rows: 1,
        cols: 1,
        vertices: vec![
            GradientMeshPatchVertex {
                position: [10.0, 20.0],
                handle_u: [25.0, 0.0],
                handle_v: [0.0, 20.0],
                color: [255, 0, 0, 255],
            },
            GradientMeshPatchVertex {
                position: [90.0, 20.0],
                handle_u: [25.0, 0.0],
                handle_v: [0.0, 20.0],
                color: [0, 255, 0, 255],
            },
            GradientMeshPatchVertex {
                position: [10.0, 80.0],
                handle_u: [25.0, 0.0],
                handle_v: [0.0, 20.0],
                color: [0, 0, 255, 255],
            },
            GradientMeshPatchVertex {
                position: [90.0, 80.0],
                handle_u: [25.0, 0.0],
                handle_v: [0.0, 20.0],
                color: [255, 255, 0, 255],
            },
        ],
    };
    let mut kf = Keyframe {
        frame: 0,
        elements: vec![base.clone(), target.clone()],
        vector_effects: vec![ElementVectorEffects {
            element_id: "mesh-el".into(),
            gradient_mesh: Some(gm.clone()),
            vector_blend: Some(VectorBlendSpec {
                target_element_id: "blend-end".into(),
                spacing: VectorBlendSpacing::SpecifiedSteps(2),
                align_to_path: false,
                spine: None,
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    assert!(kf.expand_element_vector_effects("mesh-el"));
    assert_eq!(
        kf.elements.len(),
        4,
        "2 intermediate blend steps must be materialized"
    );
    assert!(
        kf.vector_effects("mesh-el")
            .and_then(|fx| fx.vector_mesh.as_ref())
            .is_some(),
        "gradient_mesh must be preserved as resolved vector_mesh on expand"
    );

    // Also verify expand_element_appearance preserves resolved vector_mesh & blend steps.
    let mut app_kf = Keyframe {
        frame: 0,
        elements: vec![base, target],
        appearances: vec![ElementAppearance {
            element_id: "mesh-el".into(),
            modifiers: vec![VectorModifier::OffsetContour { delta: 4.0 }],
            ..Default::default()
        }],
        vector_effects: vec![ElementVectorEffects {
            element_id: "mesh-el".into(),
            gradient_mesh: Some(gm),
            vector_blend: Some(VectorBlendSpec {
                target_element_id: "blend-end".into(),
                spacing: VectorBlendSpacing::SpecifiedSteps(2),
                align_to_path: false,
                spine: None,
            }),
            ..Default::default()
        }],
        ..Default::default()
    };
    let expanded_ids = app_kf.expand_element_appearance("mesh-el");
    assert_eq!(expanded_ids.len(), 3);
    assert!(
        app_kf
            .vector_effects("mesh-el")
            .and_then(|fx| fx.vector_mesh.as_ref())
            .is_some()
    );
}

#[test]
fn t511_ed84_procedural_vector_effects_enforce_path_command_and_stack_budgets() {
    let mut cmds = Vec::with_capacity(4_002);
    cmds.push(PathCommand::MoveTo { x: 0.0, y: 0.0 });
    for i in 1..=4_000 {
        cmds.push(PathCommand::LineTo {
            x: i as f64,
            y: (i % 5) as f64,
        });
    }
    cmds.push(PathCommand::Close);

    // 4,000 segments * 32 ridges * 2 = 256,000 > MAX_PATH_COMMANDS (100,000) -> rejected cleanly.
    let zigzag = ProceduralVectorEffect::ZigZag {
        size: 3.0,
        ridges_per_segment: 32,
        smooth: false,
    };
    assert!(try_apply_procedural_effect_to_path(&zigzag, &cmds).is_none());
    let fallback = apply_procedural_effect_to_path(&zigzag, &cmds);
    assert_eq!(fallback.len(), cmds.len());
    assert!(fallback.len() <= MAX_PATH_COMMANDS);

    // Validation rejects > MAX_PROCEDURAL_VECTOR_EFFECTS stacked procedural effects.
    let mut project = Project::blank();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(make_merge_fill(
            "p1",
            0.0,
            0.0,
            20.0,
            20.0,
            [255, 0, 0, 255],
        ));
    project.symbols[0].timeline.layers[0].keyframes[0]
        .vector_effects
        .push(ElementVectorEffects {
            element_id: "p1".into(),
            procedural_effects: vec![
                ProceduralVectorEffect::Roughen {
                    size: 1.0,
                    detail: 16,
                    seed: 1,
                };
                MAX_PROCEDURAL_VECTOR_EFFECTS + 1
            ],
            ..Default::default()
        });
    project.upgrade_format_for_features();
    assert!(
        project.validate().is_err(),
        "stack exceeding MAX_PROCEDURAL_VECTOR_EFFECTS must fail validation"
    );
}

#[test]
fn t511_ed119_convert_to_keyframes_preserves_discrete_sound_frame_and_splits_stream_sound() {
    let mut project = Project::blank();
    project.fps = 10;
    project
        .resources
        .push(ResourceUnit::from_bytes("snd-ev", "click.wav", "audio/wav", &[0u8; 44]).unwrap());
    project
        .resources
        .push(ResourceUnit::from_bytes("snd-st", "music.wav", "audio/wav", &[0u8; 44]).unwrap());
    let root_id = project.root.clone();
    let sym = project.symbol_mut(&root_id).unwrap();
    sym.timeline.frame_count = 10;
    let ev_layer_id = sym.timeline.layers[0].id.clone();
    sym.timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![make_merge_fill("a", 0.0, 0.0, 10.0, 10.0, [255, 0, 0, 255])],
            ..Default::default()
        },
        Keyframe {
            frame: 2,
            elements: vec![make_merge_fill(
                "a",
                20.0,
                0.0,
                10.0,
                10.0,
                [255, 0, 0, 255],
            )],
            sound: Some(FrameSound {
                resource: "snd-ev".into(),
                sync: SoundSync::Event,
                loops: 1,
                loop_forever: false,
                effect: SoundEffect::None,
                envelope: None,
                in_point: None,
                out_point: None,
            }),
            ..Default::default()
        },
    ];
    let mut st_layer = make_layer("layer-stream", "Stream");
    st_layer.keyframes = vec![Keyframe {
        frame: 0,
        sound: Some(FrameSound {
            resource: "snd-st".into(),
            sync: SoundSync::Stream,
            loops: 1,
            loop_forever: false,
            effect: SoundEffect::None,
            envelope: None,
            in_point: Some(1.0),
            out_point: Some(3.0),
        }),
        ..Default::default()
    }];
    sym.timeline.layers.push(st_layer);
    project.upgrade_format_for_features();

    edit_frames(
        &mut project,
        &root_id,
        TimelineEdit::ConvertToKeyframes {
            range: FrameRange {
                layers: vec![ev_layer_id, "layer-stream".into()],
                start: 1,
                end: 4,
            },
            blank: false,
        },
    )
    .expect("ConvertToKeyframes succeeds");
    project.validate().expect("project validates");

    let ev_kfs = &project.symbol(&root_id).unwrap().timeline.layers[0].keyframes;
    let sound_frames: Vec<u32> = ev_kfs
        .iter()
        .filter(|k| k.sound.is_some())
        .map(|k| k.frame)
        .collect();
    assert_eq!(
        sound_frames,
        vec![2],
        "discrete Event sound must trigger strictly on frame 2 without duplicating onto neighbors"
    );

    let st_kfs = &project.symbol(&root_id).unwrap().timeline.layers[1].keyframes;
    let kf0 = st_kfs
        .iter()
        .find(|k| k.frame == 0)
        .unwrap()
        .sound
        .as_ref()
        .unwrap();
    let kf1 = st_kfs
        .iter()
        .find(|k| k.frame == 1)
        .unwrap()
        .sound
        .as_ref()
        .unwrap();
    let kf5 = st_kfs
        .iter()
        .find(|k| k.frame == 5)
        .unwrap()
        .sound
        .as_ref()
        .unwrap();
    assert!((kf0.in_point.unwrap() - 1.0).abs() < 1e-6);
    assert!((kf0.out_point.unwrap() - 1.1).abs() < 1e-6);
    assert!((kf1.in_point.unwrap() - 1.1).abs() < 1e-6);
    assert!((kf1.out_point.unwrap() - 1.2).abs() < 1e-6);
    assert!((kf5.in_point.unwrap() - 1.5).abs() < 1e-6);
    assert!((kf5.out_point.unwrap() - 3.0).abs() < 1e-6);
}

#[test]
fn t511_ed120_bake_armature_matches_by_id_preserves_unrelated_edits_and_cleans_metadata() {
    let mut bone_a = make_merge_fill("bone-a", 0.0, 0.0, 30.0, 10.0, [200, 50, 50, 255]);
    bone_a.transform.x = 10.0;
    bone_a.transform.y = 20.0;
    let mut bone_b = make_merge_fill("bone-b", 0.0, 0.0, 30.0, 10.0, [50, 50, 200, 255]);
    bone_b.transform.x = 50.0;
    bone_b.transform.y = 20.0;
    let mut bg0 = make_merge_fill("bg", 0.0, 0.0, 15.0, 15.0, [80, 200, 80, 255]);
    bg0.transform.x = 5.0;
    let mut bg2 = bg0.clone();
    bg2.transform.x = 250.0;

    let arm1 = IkArmature {
        id: "arm-main".into(),
        name: "Main".into(),
        bones: vec![
            IkBone {
                id: "b1".into(),
                element_id: "bone-a".into(),
                parent_bone_id: None,
                length: 40.0,
                min_angle: None,
                max_angle: None,
                stiffness: 0.0,
            },
            IkBone {
                id: "b2".into(),
                element_id: "bone-b".into(),
                parent_bone_id: Some("b1".into()),
                length: 30.0,
                min_angle: None,
                max_angle: None,
                stiffness: 0.0,
            },
        ],
        effector_bone_id: "b2".into(),
        target_pos: [80.0, 20.0],
        pole_pos: None,
    };
    let arm_other = IkArmature {
        id: "arm-other".into(),
        name: "Other".into(),
        bones: vec![IkBone {
            id: "bo".into(),
            element_id: "bg".into(),
            parent_bone_id: None,
            length: 15.0,
            min_angle: None,
            max_angle: None,
            stiffness: 0.0,
        }],
        effector_bone_id: "bo".into(),
        target_pos: [999.0, 999.0],
        pole_pos: None,
    };
    let mut arm1_end = arm1.clone();
    arm1_end.target_pos = [40.0, 70.0];

    let mut project = Project::blank();
    project
        .resources
        .push(ResourceUnit::from_bytes("snd-1", "cue.wav", "audio/wav", &[0u8; 44]).unwrap());
    let root_id = project.root.clone();
    let sym = project.symbol_mut(&root_id).unwrap();
    sym.timeline.frame_count = 5;
    sym.timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            label: "intro".into(),
            sound: Some(FrameSound {
                resource: "snd-1".into(),
                sync: SoundSync::Event,
                loops: 1,
                loop_forever: false,
                effect: SoundEffect::None,
                envelope: None,
                in_point: None,
                out_point: None,
            }),
            elements: vec![bone_a.clone(), bone_b.clone(), bg0],
            ik_armatures: vec![arm1],
            ..Default::default()
        },
        Keyframe {
            frame: 2,
            label: "mid".into(),
            elements: vec![bone_a.clone(), bone_b.clone(), bg2],
            ..Default::default()
        },
        Keyframe {
            frame: 4,
            // Reordered slice on end_frame: `arm-other` at index 0, `arm-main` at index 1!
            elements: vec![bone_a, bone_b],
            ik_armatures: vec![arm_other, arm1_end],
            ..Default::default()
        },
    ];

    let baked = bake_armature_to_keyframes(&mut sym.timeline.layers[0], 0, 4, &[]);
    assert_eq!(baked, 5);
    let kfs = &project.symbol(&root_id).unwrap().timeline.layers[0].keyframes;
    assert_eq!(kfs.len(), 5);
    // Inserted keyframe 1 must have clean metadata (no duplicated "intro" label or Event sound)
    assert_eq!(kfs[1].label, "");
    assert!(kfs[1].sound.is_none());
    // Existing keyframe 2 preserves its "mid" label AND its edited non-IK `bg` element (x = 250)
    assert_eq!(kfs[2].label, "mid");
    let bg_at_2 = kfs[2].elements.iter().find(|e| e.id == "bg").unwrap();
    assert!((bg_at_2.transform.x - 250.0).abs() < 1e-6);
    // End target matched `arm-main` ([40, 70]) by ID rather than index 0 (`[999, 999]`)
    let solved_end = kfs[4]
        .ik_armatures
        .iter()
        .find(|a| a.id == "arm-main")
        .unwrap();
    assert!((solved_end.target_pos[0] - 40.0).abs() < 1e-6);
    assert!((solved_end.target_pos[1] - 70.0).abs() < 1e-6);
    project.upgrade_format_for_features();
    project.validate().expect("baked IK project validates");
}

#[test]
fn t511_ed111_jsfl_multi_layer_selection_and_timeline_edits_apply_across_all_selected_layers() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    {
        let sym = project.symbol_mut(&root_id).unwrap();
        sym.timeline.frame_count = 5;
        sym.timeline.layers[0].keyframes[0]
            .elements
            .push(make_merge_fill(
                "el-l0",
                10.0,
                20.0,
                30.0,
                30.0,
                [255, 0, 0, 255],
            ));
        let mut l1 = make_layer("layer-2", "Layer 2");
        l1.keyframes[0].elements.push(make_merge_fill(
            "el-l1",
            40.0,
            50.0,
            30.0,
            30.0,
            [0, 255, 0, 255],
        ));
        sym.timeline.layers.push(l1);
    }
    let state = JsflAuthoringState::for_project(&project);
    let sandbox = JsflSandbox::new();
    let res = sandbox
        .execute(
            &project,
            &state,
            "multi_layer.jsfl",
            r#"
            var doc = fl.getDocumentDOM();
            var tl = doc.getTimeline();
            doc.selectAll();
            doc.moveSelectionBy({x: 15, y: -5});
            tl.setSelectedLayers(0, true);
            tl.setSelectedLayers(1, false);
            tl.insertKeyframe(3);
            "#,
        )
        .expect("JSFL executes cleanly");

    let sym = res.project.symbol(&root_id).unwrap();
    let e0 = &sym.timeline.layers[0].keyframes[0].elements[0];
    let e1 = &sym.timeline.layers[1].keyframes[0].elements[0];
    assert!((e0.transform.x - 15.0).abs() < 1e-6);
    assert!((e0.transform.y - -5.0).abs() < 1e-6);
    assert!((e1.transform.x - 15.0).abs() < 1e-6);
    assert!((e1.transform.y - -5.0).abs() < 1e-6);
    assert!(
        sym.timeline.layers[0]
            .keyframes
            .iter()
            .any(|k| k.frame == 3)
    );
    assert!(
        sym.timeline.layers[1]
            .keyframes
            .iter()
            .any(|k| k.frame == 3)
    );
}

#[test]
fn t511_ed112_jsfl_frame_actionscript_span_and_reverse_frames_keep_script_ownership() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    project.symbol_mut(&root_id).unwrap().timeline.frame_count = 6;
    let state = JsflAuthoringState::for_project(&project);
    let sandbox = JsflSandbox::new();
    let res = sandbox
        .execute(
            &project,
            &state,
            "scripts_sync.jsfl",
            r#"
            var doc = fl.getDocumentDOM();
            var tl = doc.getTimeline();
            var layer0 = tl.layers[0];
            layer0.frames[3].actionScript = "stop();";
            var readBackMidSpan = layer0.frames[3].actionScript;
            tl.reverseFrames(0, 6);
            fl.trace(readBackMidSpan + "|" + layer0.frames[5].actionScript);
            "#,
        )
        .expect("JSFL script sync succeeds");
    assert_eq!(res.output_lines, vec!["stop();|stop();"]);
}

#[test]
fn t511_ed113_jsfl_strict_vs_abstract_equality_for_in_and_utf16_string_ops() {
    let project = Project::blank();
    let state = JsflAuthoringState::for_project(&project);
    let sandbox = JsflSandbox::new();
    let res = sandbox
        .execute(
            &project,
            &state,
            "lang_semantics.jsfl",
            r#"
            var eqTests = [
                null == undefined,
                null === undefined,
                "5" == 5,
                "5" === 5,
                false == 0,
                false === 0,
                "5" !== 5
            ];
            var arr = ["a", "b"];
            var inKeys = [];
            for (var k in arr) {
                inKeys.push(k);
            }
            var ofVals = [];
            for (var v of arr) {
                ofVals.push(v);
            }
            var emoji = "A😀B";
            fl.trace(eqTests.join(","));
            fl.trace(inKeys.join(",") + "|" + ofVals.join(","));
            fl.trace(emoji.length + "|" + emoji.charCodeAt(1) + "|" + emoji.slice(3) + "|" + emoji.indexOf("B"));
            "#,
        )
        .expect("JSFL semantics script succeeds");
    assert_eq!(res.output_lines[0], "true,false,true,false,true,false,true");
    assert_eq!(res.output_lines[1], "0,1|a,b");
    assert_eq!(res.output_lines[2], "4|55357|B|3");
}

#[test]
fn t511_ed114_jsfl_layer_frames_is_lazy_o1_on_huge_timelines() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    project.symbol_mut(&root_id).unwrap().timeline.frame_count = 250_000;
    let state = JsflAuthoringState::for_project(&project);
    let sandbox = JsflSandbox::new().with_limits(JsflLimits {
        max_heap_nodes: 256,
        ..JsflLimits::default()
    });
    let res = sandbox
        .execute(
            &project,
            &state,
            "lazy_frames.jsfl",
            r#"
            var tl = fl.getDocumentDOM().getTimeline();
            var frames = tl.layers[0].frames;
            fl.trace(frames.length + "|" + frames[0].duration + "|" + (frames[250000] === undefined));
            "#,
        )
        .expect("O(1) LayerFrames lookup must succeed within a tiny 256-item heap budget");
    assert_eq!(res.output_lines, vec!["250000|250000|true"]);
}

#[test]
fn t511_ed115_change_project_color_dedups_affected_o1_and_replaces_textbox_runs() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    {
        let kf = &mut project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0];
        for i in 0..600 {
            kf.elements.push(make_merge_fill(
                &format!("shape-{i}"),
                (i as f64) * 2.0,
                0.0,
                1.0,
                1.0,
                [220, 30, 40, 255],
            ));
        }
        let mut fmt = TextFormat {
            color: 0x112233,
            ..Default::default()
        };
        let mut opts = AuthoredTextFieldOptions::default();
        opts.format_runs.push(TextFormatRun {
            start: 0,
            end: 4,
            format: TextFormat {
                color: 0xDC1E28, // [220, 30, 40]
                ..Default::default()
            },
        });
        fmt.set_field_options(Some(opts));
        kf.elements.push(make_element(
            "rich-tb",
            ElementKind::TextBox {
                text: "TestBox".into(),
                width: 100.0,
                height: 30.0,
                format: fmt,
                word_wrap: false,
                multiline: false,
            },
            false,
        ));
    }
    project.upgrade_format_for_features();

    let report = change_project_color(
        &mut project,
        &ChangeColorOptions {
            from: [220, 30, 40, 255],
            to: [10, 180, 90, 255],
            match_rgb_only: false,
            preserve_slot_alpha: false,
            include_custom_swatches: false,
            target_symbol_ids: None,
            target_elements: None,
        },
    )
    .expect("batch color replacement succeeds");
    assert_eq!(report.replaced_fills, 600);
    assert_eq!(report.replaced_texts, 1);
    assert_eq!(report.affected_elements.len(), 601);
}

#[test]
fn t511_io73_bundled_video_assets_above_16_mib_decode_under_128_mib_bundle_budget() {
    let mut project = Project::blank();
    let big_video = vec![0x42u8; 17 * 1024 * 1024]; // 17 MiB > 16 MiB JSON resource limit
    let mut res = ResourceUnit::new_large("vid-big", "intro.mp4", "video/mp4", &big_video).unwrap();
    res.video_source = Some(ResourceVideoSource {
        deployment: timeline_video::VideoDeploymentMode::External,
        source_url_or_path: "media/intro.mp4".into(),
    });
    project.resources.push(res);
    project.symbols[0].timeline.layers[0].keyframes[0].video =
        Some(TimelineVideoSpan::external("vid-big", "media/intro.mp4"));

    let assets = try_collect_external_video_assets(&project).expect("17 MiB bundled video decodes");
    assert_eq!(assets.len(), 1);
    assert_eq!(assets[0].bytes.len(), big_video.len());
}

#[test]
fn t511_io74_truncated_avi_audio_chunk_returns_explicit_error_instead_of_silent_drop() {
    let mut jpeg_frame = Vec::new();
    image::RgbImage::from_pixel(8, 8, image::Rgb([100, 150, 200]))
        .write_to(&mut Cursor::new(&mut jpeg_frame), image::ImageFormat::Jpeg)
        .unwrap();
    let pcm = vec![0i16, 1000, -1000, 2000];
    let mut avi = build_minimal_mjpeg_avi(8, 8, 12, &[jpeg_frame], Some((&pcm, 22_050)));
    // Corrupt the `01wb` audio chunk length inside `movi` so it extends past the `movi` list end.
    let wb_pos = avi
        .windows(4)
        .rposition(|w| w == b"01wb")
        .expect("01wb audio chunk present");
    let huge_len = 0x00FF_FFFFu32.to_le_bytes();
    avi[wb_pos + 4..wb_pos + 8].copy_from_slice(&huge_len);

    let indexed = index_avi_container(&avi).expect("video frame index still parses");
    assert!(indexed.is_audio_truncated());
    assert!(
        indexed.extract_audio(&avi).is_err(),
        "extract_audio must fail explicitly on truncated audio chunk"
    );
    assert!(
        decode_avi_bytes(&avi).is_err(),
        "decode_avi_bytes must propagate truncated audio error"
    );
}

#[test]
fn t511_rt86_flv_append_bytes_waits_for_previous_tag_size_and_reset_begin_clears_metrics() {
    let mut stream = as3_net_sys::FlvStreamState::default();
    // Standard 9-byte FLV header + 4-byte PreviousTagSize0 = 13 bytes
    let header = b"FLV\x01\x05\x00\x00\x00\x09\x00\x00\x00\x00";
    stream.append_bytes(header);

    // Build two 5-byte video keyframe tags (each 11 + 5 + 4 = 20 bytes)
    let build_video_tag = |ts_ms: u32| -> Vec<u8> {
        let mut tag = Vec::with_capacity(20);
        tag.push(9); // video tag
        tag.extend_from_slice(&[0, 0, 5]); // data_size = 5
        tag.extend_from_slice(&[
            ((ts_ms >> 16) & 0xff) as u8,
            ((ts_ms >> 8) & 0xff) as u8,
            (ts_ms & 0xff) as u8,
            ((ts_ms >> 24) & 0xff) as u8,
        ]);
        tag.extend_from_slice(&[0, 0, 0]); // stream_id
        tag.extend_from_slice(&[0x13, 0x01, 0x40, 0x00, 0xf0]); // keyframe ScreenVideo 320x240
        tag.extend_from_slice(&16u32.to_be_bytes()); // PreviousTagSizeN = 16
        tag
    };
    let tag1 = build_video_tag(100);
    let tag2 = build_video_tag(200);

    // Split tag1 at 18 bytes (missing 2 bytes of PreviousTagSize1!)
    let r1 = stream.append_bytes(&tag1[..18]);
    assert_eq!(
        r1["decodedFrames"], 0,
        "tag missing trailing PreviousTagSizeN bytes must not be consumed prematurely"
    );
    let mut rest = Vec::new();
    rest.extend_from_slice(&tag1[18..]);
    rest.extend_from_slice(&tag2);
    let r2 = stream.append_bytes(&rest);
    assert_eq!(r2["decodedFrames"], 2);
    assert!((r2["timeSeconds"].as_f64().unwrap() - 0.2).abs() < 1e-6);

    stream.apply_action("resetBegin").unwrap();
    let r3 = stream.append_bytes(&[]);
    assert_eq!(r3["decodedFrames"], 0);
    assert_eq!(r3["timeSeconds"], 0.0);
    assert_eq!(r3["backBufferLength"], 0.0);
}

#[test]
fn t511_rt87_query_text_char_spans_runs_in_linear_work_without_quadratic_prefixes() {
    let k = 600usize;
    let field = TextFieldState {
        text: "AbcDef".repeat(k / 6),
        box_size: Some(TextBoxSize {
            width: 20_000.0,
            height: 100.0,
        }),
        ..TextFieldState::default()
    };
    let mut measured_char_total = 0usize;
    let res = query_text(
        &field,
        &TextQuery::CharBoundaries {
            char_index: (k - 1) as i64,
        },
        |strings, _fmt| {
            let mut out = Vec::with_capacity(strings.len());
            for s in strings {
                let c = s.chars().count();
                measured_char_total += c;
                out.push((c as f64) * 8.0);
            }
            Ok(out)
        },
    )
    .expect("CharBoundaries succeeds");
    assert_eq!(res["width"], serde_json::json!(8.0));
    assert!(
        measured_char_total < k * 8,
        "O(K) shaping must avoid O(K^2) prefix strings (got {measured_char_total} total chars for K={k})"
    );
}

#[test]
fn t511_rt88_net_group_close_evicts_closed_peer_from_surviving_neighbors() {
    let mut kernel = as3_net_sys::As3NetSysKernel::default();
    let g1: serde_json::Value = serde_json::from_str(
        &kernel
            .execute_json(r#"{"op":"netgroup_new","groupspec":"G:0101","peerID":"peer-A"}"#)
            .unwrap(),
    )
    .unwrap();
    let g2: serde_json::Value = serde_json::from_str(
        &kernel
            .execute_json(r#"{"op":"netgroup_new","groupspec":"G:0101","peerID":"peer-B"}"#)
            .unwrap(),
    )
    .unwrap();
    let id1 = g1["id"].as_u64().unwrap();
    let id2 = g2["id"].as_u64().unwrap();

    let snap_before: serde_json::Value = serde_json::from_str(
        &kernel
            .execute_json(&format!(
                r#"{{"op":"netgroup_op","id":{id1},"action":"snapshot"}}"#
            ))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(snap_before["neighborCount"], 1.0);

    kernel
        .execute_json(&format!(
            r#"{{"op":"netgroup_op","id":{id2},"action":"close"}}"#
        ))
        .unwrap();

    let snap_after: serde_json::Value = serde_json::from_str(
        &kernel
            .execute_json(&format!(
                r#"{{"op":"netgroup_op","id":{id1},"action":"snapshot"}}"#
            ))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(snap_after["neighborCount"], 0.0);

    let route_after: serde_json::Value = serde_json::from_str(
        &kernel
            .execute_json(&format!(
                r#"{{"op":"netgroup_op","id":{id1},"action":"route","sendMode":"all"}}"#
            ))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(route_after["result"], "noRoute");
}

#[test]
fn t511_rt89_collator_tailors_nordic_primary_letters_in_sorting_and_matching_modes() {
    let mut sv_sort = as3_net_sys::CollatorState::new("sv-SE", "sorting", "en-US").unwrap();
    assert_eq!(sv_sort.compare("z", "å"), -1);
    assert_eq!(sv_sort.compare("å", "ä"), -1);
    assert_eq!(sv_sort.compare("ä", "ö"), -1);
    // NFD `a + U+030A` equals NFC `å` and still sorts after `z`
    assert_eq!(sv_sort.compare("a\u{030A}", "å"), 0);
    assert_eq!(sv_sort.compare("z", "a\u{030A}"), -1);

    let mut sv_match = as3_net_sys::CollatorState::new("sv-SE", "matching", "en-US").unwrap();
    assert!(
        !sv_match.equals("a", "ä"),
        "in Swedish, ä is a distinct primary letter even when ignoreDiacritics=true"
    );
    assert!(!sv_match.equals("o", "ö"));

    let mut da_sort = as3_net_sys::CollatorState::new("da-DK", "sorting", "en-US").unwrap();
    assert_eq!(da_sort.compare("z", "æ"), -1);
    assert_eq!(da_sort.compare("æ", "ø"), -1);
    assert_eq!(da_sort.compare("ø", "å"), -1);
}

#[test]
fn t511_air01_sql_statement_failure_preserves_existing_rows_on_delete_and_insert() {
    let mut air = as3_air::AirRuntime::new("Demo", 800, 600, &[], 1000.0).unwrap();
    let conn = air.sql_open(None, "create", false, 4096, 1000.0).unwrap();
    air.sql_execute_json(
        conn,
        "CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT NOT NULL)",
        "",
        1000.0,
    )
    .unwrap();
    air.sql_execute_json(
        conn,
        "INSERT INTO items (id, name) VALUES (1, 'alpha'), (2, 'beta')",
        "",
        1000.0,
    )
    .unwrap();

    // Failing DELETE WHERE referencing unknown column must NOT wipe `tbl.rows`!
    assert!(
        air.sql_execute_json(conn, "DELETE FROM items WHERE missing_col = 1", "", 1001.0)
            .is_err()
    );
    // Failing multi-row INSERT inside BEGIN must roll back the first tuple of that statement too!
    air.sql_begin(conn, None).unwrap();
    assert!(
        air.sql_execute_json(
            conn,
            "INSERT INTO items (id, name) VALUES (3, 'ok'), (4, NULL)",
            "",
            1002.0,
        )
        .is_err()
    );
    air.sql_commit(conn, 1003.0).unwrap();

    let sel: serde_json::Value = serde_json::from_str(
        &air.sql_execute_json(conn, "SELECT id FROM items ORDER BY id", "", 1004.0)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(sel["rows"].as_array().unwrap().len(), 2);
}

#[test]
fn t511_air02_sql_multiple_connections_share_commits_and_enforce_write_locks() {
    let mut air = as3_air::AirRuntime::new("Demo", 800, 600, &[], 1000.0).unwrap();
    let c1 = air
        .sql_open(
            Some("app-storage:/shared.db"),
            "create",
            false,
            4096,
            1000.0,
        )
        .unwrap();
    let c2 = air
        .sql_open(
            Some("app-storage:/shared.db"),
            "update",
            false,
            4096,
            1000.0,
        )
        .unwrap();

    air.sql_execute_json(
        c1,
        "CREATE TABLE notes (id INTEGER PRIMARY KEY, body TEXT)",
        "",
        1001.0,
    )
    .unwrap();
    air.sql_execute_json(c1, "INSERT INTO notes VALUES (1, 'from-c1')", "", 1002.0)
        .unwrap();

    // Clean connection c2 immediately observes c1's committed table & row!
    let c2_read: serde_json::Value = serde_json::from_str(
        &air.sql_execute_json(c2, "SELECT body FROM notes", "", 1003.0)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(c2_read["rows"].as_array().unwrap().len(), 1);

    // Active uncommitted writer transaction on c1 blocks concurrent writes on c2 with #3119!
    air.sql_begin(c1, None).unwrap();
    air.sql_execute_json(c1, "INSERT INTO notes VALUES (2, 'in-tx')", "", 1004.0)
        .unwrap();
    let lock_err = air
        .sql_execute_json(c2, "INSERT INTO notes VALUES (3, 'conflict')", "", 1005.0)
        .unwrap_err();
    assert_eq!(lock_err.error_id, 3119);

    air.sql_rollback(c1).unwrap();
    // After c1 rolls back, c2 can write cleanly!
    air.sql_execute_json(
        c2,
        "INSERT INTO notes VALUES (3, 'after-unlock')",
        "",
        1006.0,
    )
    .unwrap();
}

#[test]
fn t511_air03_vfs_copy_and_move_reject_ancestor_overwrite_and_rollback_on_failure() {
    let mut fs = as3_air::AirFileSystem::new(&[], 1000.0).unwrap();
    fs.create_directory("app-storage:/parent/child", 1000.0)
        .unwrap();
    fs.write_bytes("app-storage:/parent/child/data.txt", b"keep-me", 1000.0)
        .unwrap();

    // Moving a child directory onto its own ancestor must fail without deleting either!
    assert!(
        fs.move_to(
            "app-storage:/parent/child",
            "app-storage:/parent",
            true,
            1001.0
        )
        .is_err()
    );
    assert_eq!(
        fs.read_bytes("app-storage:/parent/child/data.txt").unwrap(),
        b"keep-me"
    );

    // Overwriting an existing file when VFS total quota overflows must roll back destination!
    let near_limit = vec![0xAAu8; as3_air::MAX_AIR_FILE_BYTES];
    fs.write_bytes("app-storage:/big1.bin", &near_limit, 1002.0)
        .unwrap();
    fs.write_bytes("app-storage:/big2.bin", &near_limit, 1002.0)
        .unwrap();
    fs.write_bytes("app-storage:/big3.bin", &near_limit, 1002.0)
        .unwrap();
    fs.write_bytes(
        "app-storage:/big4.bin",
        &(vec![0xBBu8; as3_air::MAX_AIR_FILE_BYTES - 128]),
        1002.0,
    )
    .unwrap();
    fs.write_bytes("app-storage:/victim.txt", b"original-victim", 1002.0)
        .unwrap();

    // Copying 16 MiB `big1.bin` over `victim.txt` exceeds 64 MiB `MAX_AIR_TOTAL_BYTES` -> `victim.txt` survives!
    assert!(
        fs.copy_to(
            "app-storage:/big1.bin",
            "app-storage:/victim.txt",
            true,
            1003.0
        )
        .is_err()
    );
    assert_eq!(
        fs.read_bytes("app-storage:/victim.txt").unwrap(),
        b"original-victim"
    );
}

// ============================================================================
// Wave 2B: RT-70 .. RT-85
// ============================================================================

fn minimal_1x1_png(rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(&rgba, 1, 1, ExtendedColorType::Rgba8)
        .unwrap();
    out
}

fn minimal_mp4_header_bytes() -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&20u32.to_be_bytes());
    b.extend_from_slice(b"ftypisom");
    b.extend_from_slice(&0u32.to_be_bytes());
    b.extend_from_slice(b"isom");
    b
}

#[test]
fn t511_rt70_loader_unmount_preserves_preexisting_parent_ids_sharing_mount_prefix() {
    let mut host_project = Project::blank();
    host_project.format_version = 6;
    let png = minimal_1x1_png([10, 20, 30, 255]);
    // Pre-populate parent symbols and resources whose IDs deliberately collide with
    // `__nfpub_{seq}_s0` / `__nfpub_{seq}_r0` prefixes!
    for seq in 0..8 {
        host_project
            .symbols
            .push(make_clip_symbol(&format!("__nfpub_{seq}_s0"), "ParentKeep"));
        host_project.resources.push(
            ResourceUnit::from_bytes(
                format!("__nfpub_{seq}_r0"),
                format!("assets/parent_{seq}.png"),
                "image/png",
                &png,
            )
            .unwrap(),
        );
    }
    let preexisting_syms: HashSet<String> =
        host_project.symbols.iter().map(|s| s.id.clone()).collect();
    let preexisting_res: HashSet<String> = host_project
        .resources
        .iter()
        .map(|r| r.id.clone())
        .collect();

    let mut child_project = Project::blank();
    child_project.format_version = 6;
    child_project.resources.push(
        ResourceUnit::from_bytes("child_img", "assets/child.png", "image/png", &png).unwrap(),
    );

    let mut player = Player::new(&host_project);
    let loader = player.create_display(DynamicKind::Loader).unwrap();
    let mounted = player
        .loader_mount_project(&mut host_project, &loader, child_project, false)
        .unwrap();
    assert!(host_project.symbols.len() > preexisting_syms.len());
    assert!(host_project.resources.len() > preexisting_res.len());
    host_project.validate().unwrap();

    // Unload and prune retired child publication: ONLY child-inserted IDs may be deleted!
    player
        .loader_unload_published(&mut host_project, &loader, false, true)
        .unwrap();
    player.drain_retired_published_prefixes(&mut host_project);

    let remaining_syms: HashSet<String> =
        host_project.symbols.iter().map(|s| s.id.clone()).collect();
    let remaining_res: HashSet<String> = host_project
        .resources
        .iter()
        .map(|r| r.id.clone())
        .collect();
    assert_eq!(remaining_syms, preexisting_syms);
    assert_eq!(remaining_res, preexisting_res);
    assert!(mounted.prefix.starts_with("__nfpub_"));
}

#[test]
fn t511_rt71_promoted_child_movieclip_preserves_live_frame_and_stop_state() {
    let mut project = Project::blank();
    let mut child_sym = make_clip_symbol("child_sym", "Child");
    child_sym.timeline.frame_count = 6;
    for f in 1..6 {
        child_sym.timeline.layers[0].keyframes.push(Keyframe {
            frame: f,
            elements: vec![make_merge_fill(
                &format!("cf_{f}"),
                0.0,
                0.0,
                10.0,
                10.0,
                [255, 0, 0, 255],
            )],
            ..Default::default()
        });
    }
    project.symbols.push(child_sym);

    let root_id = project.root.clone();
    let root = project.symbol_mut(&root_id).unwrap();
    root.timeline.frame_count = 5;
    root.timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![Element {
                id: "child_inst".into(),
                name: "spinner".into(),
                kind: ElementKind::Instance {
                    symbol_id: "child_sym".into(),
                    playback: InstancePlayback::Independent,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
        // Authored span ends at frame 2: promoted clip must keep its live frame & play/stop state!
        Keyframe {
            frame: 2,
            elements: Vec::new(),
            ..Default::default()
        },
    ];

    // Case A: Promoted at frame 0, then seeks/stops at 0-based frame 3 (1-based 4) while still in authored span,
    // and then parent crosses frame 2 where authored span ends -> must stay stopped on 1-based frame 4!
    let mut player = Player::new(&project);
    let child_path = vec!["child_inst".to_owned()];
    let child_ref = player.object_ref(&child_path).unwrap();
    player.as2_swap_depth(&child_ref, 50).unwrap();
    player.tick(&project); // root frame 1 (authored span still active)
    assert!(player.object_control(&project, &child_ref, PlaybackCommand::GotoAndStop(3)));
    assert_eq!(
        player
            .object_metadata(&project, &child_ref)
            .unwrap()
            .scene_frame,
        4
    );
    assert!(
        !player
            .object_metadata(&project, &child_ref)
            .unwrap()
            .is_playing
    );

    // Tick across frame 2 (authored span expires -> handoff to `scoped` namespace) and frame 3:
    player.tick(&project);
    player.tick(&project);
    let meta_stopped = player.object_metadata(&project, &child_ref).unwrap();
    assert_eq!(meta_stopped.scene_frame, 4);
    assert!(!meta_stopped.is_playing);

    // Case B: Promoted at frame 0 while playing (and `GotoAndPlay` sets `programmatically_played = true`):
    // advances across span end at frame 2 without rolling back to promotion-time frame!
    let mut player2 = Player::new(&project);
    let child_ref2 = player2.object_ref(&child_path).unwrap();
    assert!(player2.object_control(&project, &child_ref2, PlaybackCommand::GotoAndPlay(1)));
    player2.as2_swap_depth(&child_ref2, 20).unwrap();
    player2.tick(&project); // root frame 1: child advances from 0-based 1 -> 2 (1-based frame 3)
    assert_eq!(
        player2
            .object_metadata(&project, &child_ref2)
            .unwrap()
            .scene_frame,
        3
    );
    player2.tick(&project); // root frame 2 (authored span expires!): child advances to 1-based frame 4
    let meta_after_handoff = player2.object_metadata(&project, &child_ref2).unwrap();
    assert_eq!(meta_after_handoff.scene_frame, 4);
    assert!(meta_after_handoff.is_playing);
    player2.tick(&project); // root frame 3: child advances to 1-based frame 5
    assert_eq!(
        player2
            .object_metadata(&project, &child_ref2)
            .unwrap()
            .scene_frame,
        5
    );
}

#[test]
fn t511_rt72_linked_child_timeline_video_commands_drain_through_parent_player() {
    let mut project = Project::blank();
    project.fps = 10;
    project.format_version = 12;
    project.resources.push(
        ResourceUnit::from_bytes(
            "vid_clip",
            "video/clip.mp4",
            "video/mp4",
            &minimal_mp4_header_bytes(),
        )
        .unwrap(),
    );

    let mut badge = make_clip_symbol("video_badge", "VideoBadge");
    badge.linkage_id = Some("VideoBadge".into());
    badge.timeline.frame_count = 4;
    badge.timeline.layers[0].keyframes[0] = Keyframe {
        frame: 0,
        elements: vec![Element {
            id: "vid_el".into(),
            name: "screen".into(),
            kind: ElementKind::Video {
                width: 160.0,
                height: 90.0,
            },
            ..Default::default()
        }],
        video: Some(TimelineVideoSpan {
            resource: "vid_clip".into(),
            sync: VideoSyncMode::Stream,
            muted: false,
            loop_video: false,
            start_offset_ms: 0,
            end_offset_ms: None,
            deployment: VideoDeploymentMode::Embedded,
            external_path: None,
            stream_url: None,
            cue_points: vec![VideoCuePoint {
                name: "intro".into(),
                time_ms: 0,
                kind: VideoCuePointKind::ActionScript,
                parameters: Vec::new(),
            }],
        }),
        ..Default::default()
    };
    project.symbols.push(badge);
    project.validate().unwrap();

    let mut player = Player::new(&project);
    let _ = player.drain_video_commands();
    let root_ref = player.object_ref(&[]).unwrap();
    let linked = player.create_linked(&project, "VideoBadge").unwrap();
    player
        .display_mutate(
            &project,
            DisplayMutation::Add {
                parent: root_ref.clone(),
                child: linked.clone(),
                index: None,
            },
        )
        .unwrap();

    let cmds = player.drain_video_commands();
    let start_cmd = cmds.iter().find_map(|c| match c {
        VideoCommand::SeekAndPresent {
            channel,
            target_path,
            resource,
            ..
        } => Some((channel.clone(), target_path.clone(), resource.clone())),
        _ => None,
    });
    let (started_channel, started_target_path, started_res) =
        start_cmd.expect("linked child VideoCommand::SeekAndPresent must drain through parent");
    assert_eq!(started_res, "vid_clip");
    // Encoded `__nflink__` target_path resolves back to the live linked Video ObjectRef!
    let resolved_vid_ref = player
        .object_ref(&started_target_path)
        .expect("linked video target_path resolves via Player::object_ref");
    assert!(player.object_alive(&resolved_vid_ref));
    assert!(cmds.iter().any(|c| matches!(
        c,
        VideoCommand::CuePointTriggered { cue_point, .. } if cue_point.name == "intro"
    )));

    // Retiring the linked instance stops and drains its scoped video channel cleanly!
    player.as2_remove_subtree(&linked).unwrap();
    let stop_cmds = player.drain_video_commands();
    assert!(stop_cmds.iter().any(|c| matches!(
        c,
        VideoCommand::StopChannel { channel } if channel == &started_channel
    )));

    // Also mount two separate published child `.nflash` projects with identical external video paths
    // (`assets/video/intro.mp4`): both drain distinct channels and rewritten `__nfpub/...` source paths!
    let mut child_proj = Project::blank();
    child_proj.format_version = 12;
    child_proj.resources.push(
        ResourceUnit::new_video_source(
            "ext_vid",
            "assets/video/intro.mp4",
            "video/mp4",
            VideoDeploymentMode::External,
            "assets/video/intro.mp4",
        )
        .unwrap(),
    );
    child_proj.symbols[0].timeline.layers[0].keyframes[0] = Keyframe {
        frame: 0,
        elements: vec![Element {
            id: "v_child".into(),
            name: "v_child".into(),
            kind: ElementKind::Video {
                width: 120.0,
                height: 80.0,
            },
            ..Default::default()
        }],
        video: Some(TimelineVideoSpan::external(
            "ext_vid",
            "assets/video/intro.mp4",
        )),
        ..Default::default()
    };
    child_proj.validate().unwrap();

    let mut host = Project::blank();
    let mut host_player = Player::new(&host);
    let _ = host_player.drain_video_commands();
    let host_root = host_player.object_ref(&[]).unwrap();
    let loader_a = host_player.create_display(DynamicKind::Loader).unwrap();
    let loader_b = host_player.create_display(DynamicKind::Loader).unwrap();
    for ldr in [&loader_a, &loader_b] {
        host_player
            .display_mutate(
                &host,
                DisplayMutation::Add {
                    parent: host_root.clone(),
                    child: ldr.clone(),
                    index: None,
                },
            )
            .unwrap();
    }
    let mount_a = host_player
        .loader_mount_project(&mut host, &loader_a, child_proj.clone(), false)
        .unwrap();
    let mount_b = host_player
        .loader_mount_project(&mut host, &loader_b, child_proj, false)
        .unwrap();
    let mounted_cmds = host_player.drain_video_commands();
    let mut seen_channels = HashSet::new();
    let mut seen_urls = HashSet::new();
    for cmd in &mounted_cmds {
        if let VideoCommand::SeekAndPresent {
            channel,
            target_path,
            source: Some(src),
            ..
        } = cmd
        {
            seen_channels.insert(channel.clone());
            seen_urls.insert(src.url_or_path.clone());
            assert!(src.url_or_path.starts_with("__nfpub/"));
            assert!(host_player.object_ref(target_path).is_some());
        }
    }
    assert_eq!(seen_channels.len(), 2);
    assert_eq!(seen_urls.len(), 2);
    assert!(
        seen_urls.contains(&mount_a.resource_path_map["assets/video/intro.mp4"])
            && seen_urls.contains(&mount_b.resource_path_map["assets/video/intro.mp4"])
    );
}

#[test]
fn t511_rt73_authored_element_kind_transition_clears_stale_text_state() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    let root = project.symbol_mut(&root_id).unwrap();
    root.timeline.frame_count = 3;
    root.timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![Element {
                id: "slot".into(),
                name: "banner".into(),
                kind: ElementKind::TextBox {
                    text: "Authored Frame 0".into(),
                    width: 120.0,
                    height: 30.0,
                    format: TextFormat::default(),
                    word_wrap: false,
                    multiline: false,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
        Keyframe {
            frame: 1,
            elements: vec![Element {
                id: "slot".into(),
                name: "banner".into(),
                kind: ElementKind::Path {
                    commands: rect_path_cmds(0.0, 0.0, 40.0, 40.0),
                    fill_rule: FillRule::NonZero,
                    fill: [255, 0, 0, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
        Keyframe {
            frame: 2,
            elements: vec![Element {
                id: "slot".into(),
                name: "banner".into(),
                kind: ElementKind::TextBox {
                    text: "Fresh Frame 2".into(),
                    width: 120.0,
                    height: 30.0,
                    format: TextFormat::default(),
                    word_wrap: false,
                    multiline: false,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
    ];

    let mut player = Player::new(&project);
    let slot_ref = player.object_ref(&["slot".to_owned()]).unwrap();
    assert!(player.object_set_text(&project, &slot_ref, "Mutated Ghost Text"));
    assert_eq!(
        player.object_text_info(&project, &slot_ref).unwrap().text,
        "Mutated Ghost Text"
    );

    // Frame 1 replaces `slot`'s kind with a Path: stale text state must be purged immediately!
    player.tick(&project);
    assert!(player.object_text_info(&project, &slot_ref).is_err());
    let snap_f1 = player.runtime_snapshot(&project);
    assert!(!snap_f1.draws.iter().any(|d| matches!(
        d.item.kind,
        RuntimeDrawKind::TextField { .. }
            | RuntimeDrawKind::Element(ElementKind::Text { .. } | ElementKind::TextBox { .. })
    )));

    // Frame 2 restores a TextBox under the same ID: must show "Fresh Frame 2", never "Mutated Ghost Text"!
    player.tick(&project);
    let slot_ref_f2 = player.object_ref(&["slot".to_owned()]).unwrap();
    assert_eq!(
        player
            .object_text_info(&project, &slot_ref_f2)
            .unwrap()
            .text,
        "Fresh Frame 2"
    );
}

#[test]
fn t511_rt74_authored_playback_short_target_names_do_not_panic_level_slice() {
    let mut project = Project::blank();
    project.symbols[0].timeline.scripts.push(FrameScript {
        frame: 0,
        layer: None,
        script: Script {
            language: ScriptLanguage::ActionScript1,
            source: r#"
                var a = 11;
                var _l = 22;
                var _lev = 33;
                var _level = 44;
                trace(eval(""));
                trace(eval("a"));
                trace(eval("_l"));
                trace(eval("_lev"));
                trace(eval("_level"));
                tellTarget("_l") {
                    stop();
                }
            "#
            .into(),
        },
    });
    let root_id = project.root.clone();
    let mut preview = AuthoredPlayback::with_live_scripts(&project, &root_id, 0, true);
    let traces = preview.drain_traces();
    assert_eq!(traces, vec!["undefined", "11", "22", "33", "44"]);
}

#[test]
fn t511_rt75_authored_playback_scene_transition_stops_active_sounds_and_videos() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    project.fps = 12;
    project.format_version = 12;
    project.resources.push(
        ResourceUnit::from_bytes(
            "sfx_a",
            "audio/sfx.mp3",
            "audio/mpeg",
            b"ID3\x03\x00\x00\x00\x00\x00\x00",
        )
        .unwrap(),
    );
    project.resources.push(
        ResourceUnit::from_bytes(
            "vid_a",
            "video/a.mp4",
            "video/mp4",
            &minimal_mp4_header_bytes(),
        )
        .unwrap(),
    );

    let scene2 = make_clip_symbol("scene_2", "Scene 2");
    project.symbols.push(scene2);
    project.scenes = vec![root_id.clone(), "scene_2".into()];

    let root = project.symbol_mut(&root_id).unwrap();
    root.name = "Scene 1".into();
    root.timeline.frame_count = 2;
    root.timeline.layers[0].keyframes[0] = Keyframe {
        frame: 0,
        elements: vec![Element {
            id: "v1".into(),
            name: "v1".into(),
            kind: ElementKind::Video {
                width: 100.0,
                height: 80.0,
            },
            ..Default::default()
        }],
        sound: Some(FrameSound::new("sfx_a")),
        video: Some(TimelineVideoSpan::embedded("vid_a")),
        ..Default::default()
    };
    root.timeline.scripts.push(FrameScript {
        frame: 1,
        layer: None,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: "nextScene();".into(),
        },
    });
    project.validate().unwrap();

    let mut preview = AuthoredPlayback::with_live_scripts(&project, &root_id, 0, true);
    preview.set_play_all_scenes(true);
    let initial_sounds = preview.drain_sound_commands();
    let initial_videos = preview.drain_video_commands();
    assert!(!initial_sounds.is_empty());
    assert!(!initial_videos.is_empty());

    // Advancing to frame 1 triggers `nextScene()` -> switches root symbol to `scene_2`.
    preview.tick(&project);
    assert_eq!(preview.symbol(), "scene_2");
    let transition_sounds = preview.drain_sound_commands();
    let transition_videos = preview.drain_video_commands();
    assert!(
        transition_sounds
            .iter()
            .any(|c| matches!(c, SoundCommand::StopAll))
    );
    assert!(
        transition_videos
            .iter()
            .any(|c| matches!(c, VideoCommand::StopAll))
    );
}

#[test]
fn t511_rt76_authored_playback_placement_script_vars_reset_across_instance_replacement() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    project
        .symbols
        .push(make_clip_symbol("actor_sym", "ActorSym"));
    let root = project.symbol_mut(&root_id).unwrap();
    root.timeline.frame_count = 3;
    root.timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![Element {
                id: "actor_v1".into(),
                name: "hero".into(),
                kind: ElementKind::Instance {
                    symbol_id: "actor_sym".into(),
                    playback: InstancePlayback::Independent,
                },
                scripts: vec![ObjectScript {
                    event: ObjectEvent::Load,
                    script: Script {
                        language: ScriptLanguage::ActionScript2,
                        source: "onClipEvent(load) { secret = 777; trace('v1:' + secret); }".into(),
                    },
                }],
                ..Default::default()
            }],
            ..Default::default()
        },
        Keyframe {
            frame: 1,
            elements: Vec::new(),
            ..Default::default()
        },
        Keyframe {
            frame: 2,
            elements: vec![Element {
                // Deliberately reuse the SAME element ID after leaving timeline on frame 1 so `path == ["actor_v1"]`,
                // proving lifetime scoping purges retired placement variables!
                id: "actor_v1".into(),
                name: "hero".into(),
                kind: ElementKind::Instance {
                    symbol_id: "actor_sym".into(),
                    playback: InstancePlayback::Independent,
                },
                scripts: vec![ObjectScript {
                    event: ObjectEvent::Load,
                    script: Script {
                        language: ScriptLanguage::ActionScript2,
                        source: "onClipEvent(load) { trace('v2:' + secret); }".into(),
                    },
                }],
                ..Default::default()
            }],
            ..Default::default()
        },
    ];

    let mut preview = AuthoredPlayback::with_live_scripts(&project, &root_id, 0, true);
    assert_eq!(preview.drain_traces(), vec!["v1:777"]);
    preview.tick(&project); // Frame 1: blank -> retires `actor_v1` lifetime 1
    assert!(preview.drain_traces().is_empty());
    preview.tick(&project); // Frame 2: new `actor_v1` lifetime 2 -> `secret` must be undefined!
    assert_eq!(preview.drain_traces(), vec!["v2:undefined"]);
}

#[test]
fn t511_rt77_authored_playback_large_commented_script_splits_in_linear_time() {
    let mut src = String::from("var total = 0;\n");
    for i in 0..2_000 {
        src.push_str(&format!(
            "/* block comment {i} */ if (1) {{ total = total + 1; }} else {{ total = total - 1; }} // trailing {i}\n"
        ));
    }
    src.push_str("trace(total);\n");

    let mut project = Project::blank();
    let root_id = project.root.clone();
    project.symbols[0].timeline.scripts.push(FrameScript {
        frame: 0,
        layer: None,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: src,
        },
    });

    let started = std::time::Instant::now();
    let mut preview = AuthoredPlayback::with_live_scripts(&project, &root_id, 0, true);
    let elapsed = started.elapsed();
    assert_eq!(preview.drain_traces(), vec!["2000"]);
    assert!(
        elapsed < std::time::Duration::from_secs(2),
        "expected O(L) statement splitting, took {elapsed:?}"
    );
}

#[test]
fn t511_rt78_pixel_pipeline_snapshot_rasterizer_caches_bitmaps_clips_and_paths() {
    let mut project = Project::blank();
    let root_id = project.root.clone();
    let png = minimal_1x1_png([20, 180, 90, 255]);
    project
        .resources
        .push(ResourceUnit::from_bytes("tile_png", "assets/tile.png", "image/png", &png).unwrap());
    let root = project.symbol_mut(&root_id).unwrap();
    root.timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "bmp1".into(),
            name: "bmp1".into(),
            transform: Transform {
                scale_x: 64.0,
                scale_y: 64.0,
                ..Default::default()
            },
            kind: ElementKind::Bitmap {
                resource_id: "tile_png".into(),
                width: 1,
                height: 1,
                smoothing: false,
            },
            ..Default::default()
        },
        Element {
            id: "curve1".into(),
            name: "curve1".into(),
            kind: ElementKind::Path {
                commands: vec![
                    PathCommand::MoveTo { x: 4.0, y: 4.0 },
                    PathCommand::CubicTo {
                        cx1: 30.0,
                        cy1: 4.0,
                        cx2: 34.0,
                        cy2: 60.0,
                        x: 60.0,
                        y: 60.0,
                    },
                ],
                fill_rule: FillRule::NonZero,
                fill: [0, 0, 0, 0],
                stroke: [220, 40, 60, 255],
                stroke_width: 6.0,
            },
            ..Default::default()
        },
    ];

    let mut player = Player::new(&project);
    // Also draw a runtime `BeginBitmapFill` vector rectangle to exercise `PreparedBitmapSampler`!
    let root_ref = player.object_ref(&[]).unwrap();
    let sp = player.create_display(DynamicKind::Sprite).unwrap();
    player
        .display_mutate(
            &project,
            DisplayMutation::Add {
                parent: root_ref,
                child: sp.clone(),
                index: None,
            },
        )
        .unwrap();
    let dyn_bmp = player.bitmap_create(2, 2, true, 0xFF1020FA).unwrap();
    player
        .graphics_apply(
            &sp,
            &[
                GraphicsOp::BeginBitmapFill {
                    bitmap: BitmapFillSpec {
                        pixel_ref: dyn_bmp,
                        matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                        repeat: true,
                        smoothing: false,
                    },
                },
                GraphicsOp::DrawRect {
                    x: 4.0,
                    y: 44.0,
                    width: 16.0,
                    height: 16.0,
                },
                GraphicsOp::EndFill,
            ],
        )
        .unwrap();

    let rgba = player.render_snapshot_rgba(&project, 64, 64).unwrap();
    assert_eq!(rgba.len(), 64 * 64 * 4);
    // Corner (50, 10) hits the cached green bitmap, midpoint (32, 32) hits the stroked cubic curve,
    // and (10, 50) hits the `BeginBitmapFill` sprite (`0xFF1020FA` -> R=0x10, G=0x20, B=0xFA, A=0xFF)!
    let bg_off = (10 * 64 + 50) * 4;
    assert_eq!(&rgba[bg_off..bg_off + 4], &[20, 180, 90, 255]);
    let curve_off = (32 * 64 + 32) * 4;
    assert_eq!(&rgba[curve_off..curve_off + 4], &[220, 40, 60, 255]);
    let bfill_off = (50 * 64 + 10) * 4;
    assert_eq!(&rgba[bfill_off..bfill_off + 4], &[0x10, 0x20, 0xFA, 0xFF]);
}

#[test]
fn t511_rt79_pixel_pipeline_deep_nested_filtered_groups_clip_to_tight_bounds() {
    let project = Project::blank();
    let mut player = Player::new(&project);
    let root_ref = player.object_ref(&[]).unwrap();

    // Build a 24-deep nested Sprite chain on a 1024x1024 render target:
    // without tight child bounds, 24 simultaneous 1024x1024*4 canvases + filter buffers would exceed 128 MiB!
    let blur: FilterSpec = serde_json::from_value(serde_json::json!({
        "type": "blur",
        "blur_x": 4.0,
        "blur_y": 4.0,
        "quality": 1
    }))
    .unwrap();
    let mut parent = root_ref.clone();
    for _ in 0..24 {
        let sp = player.create_display(DynamicKind::Sprite).unwrap();
        player
            .display_mutate(
                &project,
                DisplayMutation::Add {
                    parent: parent.clone(),
                    child: sp.clone(),
                    index: None,
                },
            )
            .unwrap();
        player
            .object_set_filters(&sp, std::slice::from_ref(&blur))
            .unwrap();
        parent = sp;
    }
    player
        .graphics_apply(
            &parent,
            &[
                GraphicsOp::BeginFill {
                    color: 0xFF0000,
                    alpha: 1.0,
                },
                GraphicsOp::MoveTo { x: 100.0, y: 100.0 },
                GraphicsOp::LineTo { x: 116.0, y: 100.0 },
                GraphicsOp::LineTo { x: 116.0, y: 116.0 },
                GraphicsOp::LineTo { x: 100.0, y: 116.0 },
                GraphicsOp::LineTo { x: 100.0, y: 100.0 },
                GraphicsOp::EndFill,
            ],
        )
        .unwrap();

    let snap = player.runtime_snapshot(&project);
    assert_eq!(snap.filter_groups.len(), 24);
    let rgba = player
        .render_runtime_snapshot_rgba(&project, &snap, 1024, 1024)
        .expect(
            "24-deep small filtered sprites must fit comfortably within 128 MiB working budget",
        );
    let center = (108 * 1024 + 108) * 4;
    assert!(
        rgba[center + 3] > 0 && rgba[center] > 100,
        "center pixel at (108, 108) must contain blurred red fill, got {:?}",
        &rgba[center..center + 4]
    );

    // Conversely, a 40-deep nested full-canvas (`opaque_background`) filter chain on 1024x1024
    // (`40 * 4 MiB = 160 MiB > 128 MiB`) is deterministically rejected by `RasterWorkingBudget`!
    let mut over_snap = snap;
    for fg in &mut over_snap.filter_groups {
        fg.opaque_background = Some([10, 20, 30, 255]);
    }
    while over_snap.filter_groups.len() < 40 {
        let mut extra = over_snap.filter_groups.last().unwrap().clone();
        let prev_id = extra.id.clone();
        let next_id = format!("extra_fg_{}", over_snap.filter_groups.len());
        extra.id = next_id.clone();
        extra.parent_id = Some(prev_id);
        extra.opaque_background = Some([10, 20, 30, 255]);
        over_snap.filter_groups.push(extra);
        over_snap.draws[0].filter_id = Some(next_id);
    }
    assert!(
        player
            .render_runtime_snapshot_rgba(&project, &over_snap, 1024, 1024)
            .is_err()
    );
}

#[test]
fn t511_rt80_video_loop_wrap_emits_tail_and_head_cue_points_in_forward_order() {
    let cues = vec![
        VideoCuePoint {
            name: "head".into(),
            time_ms: 100,
            kind: VideoCuePointKind::Navigation,
            parameters: Vec::new(),
        },
        VideoCuePoint {
            name: "mid".into(),
            time_ms: 250,
            kind: VideoCuePointKind::Event,
            parameters: Vec::new(),
        },
        VideoCuePoint {
            name: "tail".into(),
            time_ms: 480,
            kind: VideoCuePointKind::ActionScript,
            parameters: Vec::new(),
        },
    ];

    // Forward loop wrap from 450 ms -> 150 ms across [100, 500] must emit `tail` (480) then `head` (100), NEVER `mid` (250)!
    let wrapped = collect_crossed_cue_points_wrapped(&cues, 450, 150, Some((100, 500)), true);
    let names: Vec<&str> = wrapped.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["tail", "head"]);
    // Stationary `prev == curr` without wrap must never re-fire cue `100`!
    assert!(collect_crossed_cue_points_wrapped(&cues, 100, 100, None, false).is_empty());

    // 1. Verify end-to-end through `Player::tick` on a looping trimmed `Stream` video span!
    let mut project = Project::blank();
    project.fps = 10; // 100 ms per frame
    project.format_version = 12;
    project.resources.push(
        ResourceUnit::from_bytes(
            "loop_vid",
            "video/loop.mp4",
            "video/mp4",
            &minimal_mp4_header_bytes(),
        )
        .unwrap(),
    );
    let span_cues = vec![
        VideoCuePoint {
            name: "head".into(),
            time_ms: 100,
            kind: VideoCuePointKind::ActionScript,
            parameters: Vec::new(),
        },
        VideoCuePoint {
            name: "mid".into(),
            time_ms: 200,
            kind: VideoCuePointKind::ActionScript,
            parameters: Vec::new(),
        },
        VideoCuePoint {
            name: "tail".into(),
            time_ms: 320,
            kind: VideoCuePointKind::ActionScript,
            parameters: Vec::new(),
        },
    ];
    let root_id = project.root.clone();
    let root = project.symbol_mut(&root_id).unwrap();
    root.timeline.frame_count = 6;
    root.timeline.layers[0].keyframes[0] = Keyframe {
        frame: 0,
        elements: vec![Element {
            id: "v_loop".into(),
            name: "v_loop".into(),
            kind: ElementKind::Video {
                width: 160.0,
                height: 90.0,
            },
            ..Default::default()
        }],
        video: Some(TimelineVideoSpan {
            resource: "loop_vid".into(),
            sync: VideoSyncMode::Stream,
            muted: false,
            loop_video: true,
            start_offset_ms: 100,
            end_offset_ms: Some(350), // trim_len = 250 ms
            deployment: VideoDeploymentMode::Embedded,
            external_path: None,
            stream_url: None,
            cue_points: span_cues.clone(),
        }),
        ..Default::default()
    };
    project.validate().unwrap();

    let mut player = Player::new(&project);
    // Frame 0 (100 ms): fires initial "head"
    let f0_cues: Vec<String> = player
        .drain_video_commands()
        .into_iter()
        .filter_map(|c| match c {
            VideoCommand::CuePointTriggered { cue_point, .. } => Some(cue_point.name),
            _ => None,
        })
        .collect();
    assert_eq!(f0_cues, vec!["head"]);

    // Stationary `sync_timeline_videos` at frame 0 must NOT re-fire "head"!
    player.sync_timeline_videos(&project);
    assert!(
        player
            .drain_video_commands()
            .into_iter()
            .all(|c| !matches!(c, VideoCommand::CuePointTriggered { .. }))
    );

    player.tick(&project); // Frame 1 (200 ms): fires "mid"
    let f1_cues: Vec<String> = player
        .drain_video_commands()
        .into_iter()
        .filter_map(|c| match c {
            VideoCommand::CuePointTriggered { cue_point, .. } => Some(cue_point.name),
            _ => None,
        })
        .collect();
    assert_eq!(f1_cues, vec!["mid"]);

    player.tick(&project); // Frame 2: elapsed 200 ms -> 100 + 200 = 300 ms (no cue between 200..=300)
    assert!(
        player
            .drain_video_commands()
            .into_iter()
            .all(|c| !matches!(c, VideoCommand::CuePointTriggered { .. }))
    );

    player.tick(&project); // Frame 3: elapsed 300 ms % 250 = 50 -> wraps from 300 ms through 350 ms to 150 ms!
    let f3_cues: Vec<String> = player
        .drain_video_commands()
        .into_iter()
        .filter_map(|c| match c {
            VideoCommand::CuePointTriggered { cue_point, .. } => Some(cue_point.name),
            _ => None,
        })
        .collect();
    assert_eq!(f3_cues, vec!["tail", "head"]);

    // 2. Verify `Event` video independent advancing clock emits cues even after timeline leaves keyframe 0!
    let root_ev = project.symbol_mut(&root_id).unwrap();
    root_ev.timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![Element {
                id: "v_ev".into(),
                name: "v_ev".into(),
                kind: ElementKind::Video {
                    width: 160.0,
                    height: 90.0,
                },
                ..Default::default()
            }],
            video: Some(TimelineVideoSpan {
                resource: "loop_vid".into(),
                sync: VideoSyncMode::Event,
                muted: false,
                loop_video: true,
                start_offset_ms: 100,
                end_offset_ms: Some(350),
                deployment: VideoDeploymentMode::Embedded,
                external_path: None,
                stream_url: None,
                cue_points: span_cues,
            }),
            ..Default::default()
        },
        Keyframe {
            frame: 1,
            elements: Vec::new(),
            ..Default::default()
        },
        Keyframe {
            frame: 4,
            elements: Vec::new(),
            video: Some(TimelineVideoSpan {
                resource: "loop_vid".into(),
                sync: VideoSyncMode::Stop,
                ..Default::default()
            }),
            ..Default::default()
        },
    ];
    project.validate().unwrap();

    let mut ev_player = Player::new(&project);
    let drain_cues = |p: &mut Player| -> Vec<String> {
        p.drain_video_commands()
            .into_iter()
            .filter_map(|c| match c {
                VideoCommand::CuePointTriggered { cue_point, .. } => Some(cue_point.name),
                _ => None,
            })
            .collect()
    };
    assert_eq!(drain_cues(&mut ev_player), vec!["head"]);
    ev_player.tick(&project); // Frame 1 (blank keyframe, Event clock @ 200 ms): "mid"
    assert_eq!(drain_cues(&mut ev_player), vec!["mid"]);
    ev_player.tick(&project); // Frame 2 (Event clock @ 300 ms): none
    assert!(drain_cues(&mut ev_player).is_empty());
    ev_player.tick(&project); // Frame 3 (Event clock wraps 300 -> 350 -> 150 ms): ["tail", "head"]
    assert_eq!(drain_cues(&mut ev_player), vec!["tail", "head"]);
    ev_player.tick(&project); // Frame 4 (Stop span): stops Event clock cleanly without firing "mid"!
    assert!(drain_cues(&mut ev_player).is_empty());
}

#[test]
fn t511_rt81_displacement_filter_executes_directly_from_bitmapdata_without_json_expansion() {
    let project = Project::blank();
    let mut player = Player::new(&project);
    // Map: R=255 (+0.5 * scale_x = +4 px shift), G=128 (0 shift).
    // With `set_pixels(..., little = false)` ARGB = 0xFFFF8080 -> R=255, G=128, B=128, A=255.
    let map_ref = player.bitmap_create(64, 64, false, 0xFFFF8080).unwrap();
    let disp_spec: FilterSpec = serde_json::from_value(serde_json::json!({
        "type": "displacement",
        "map_bitmap": map_ref,
        "map_point": [0, 0],
        "component_x": 1,
        "component_y": 2,
        "scale_x": 8.0,
        "scale_y": 0.0,
        "mode": "clamp",
        "color": 0,
        "alpha": 0.0
    }))
    .unwrap();
    assert!(
        disp_spec.as_displacement().unwrap().map_rgba.is_empty(),
        "compact displacement FilterSpec stores PixelRef without inline RGBA bytes"
    );

    // Source image: vertical white stripe at x = 24, black elsewhere.
    let mut src_rgba = vec![0u8; 64 * 64 * 4];
    for y in 0..64 {
        for x in 0..64 {
            let off = (y * 64 + x) * 4;
            if x == 24 {
                src_rgba[off..off + 4].copy_from_slice(&[255, 255, 255, 255]);
            } else {
                src_rgba[off..off + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
    }

    // With R=255, dx = ((255 - 128) * 8.0) / 256.0 = +3.96875 -> floor(21 + 3.96875) = 24!
    let out = player
        .filter_rgba(64, 64, &src_rgba, std::slice::from_ref(&disp_spec))
        .unwrap();
    let shifted_off = (10 * 64 + 21) * 4;
    assert!(
        out[shifted_off] > 200,
        "expected displaced white stripe at x=21, got {:?}",
        &out[shifted_off..shifted_off + 4]
    );

    // Also verify `Player::bitmap_apply_filter` uses the zero-JSON `RuntimeFilter::Displacement` fast path!
    let src_bmp = player.bitmap_create(64, 64, true, 0xFF000000).unwrap();
    for y in 0..64 {
        player
            .bitmap_set_pixel(&src_bmp, 24, y, 0xFFFFFFFF, true)
            .unwrap();
    }
    let dst_bmp = player.bitmap_create(64, 64, true, 0xFF000000).unwrap();
    player
        .bitmap_apply_filter(
            &dst_bmp,
            &src_bmp,
            BitmapRect {
                x: 0,
                y: 0,
                width: 64,
                height: 64,
            },
            0,
            0,
            &disp_spec,
        )
        .unwrap();
    let shifted_px = player.bitmap_get_pixel(&dst_bmp, 21, 10, true).unwrap();
    assert!(((shifted_px >> 16) & 0xFF) > 200);
}

#[test]
fn t511_rt82_stage3d_rejects_disposed_bound_vertex_buffer_and_oob_indices() {
    let mut arena = Stage3dArena::default();
    let ctx = arena.create_context("software", "baseline").unwrap();
    arena.configure_back_buffer(ctx, 64, 64, 0, true).unwrap();
    arena.clear(ctx, 0.0, 0.0, 0.0, 1.0, 1.0, 0, 7).unwrap();

    let vb = arena.create_vertex_buffer(ctx, 3, 3, "staticDraw").unwrap();
    arena
        .upload_vertex_buffer(vb, &[-0.5, -0.5, 0.5, 0.5, -0.5, 0.5, 0.0, 0.5, 0.5], 0, 3)
        .unwrap();
    arena
        .set_state_cmd(
            ctx,
            "setVertexBufferAt",
            &serde_json::json!({ "index": 0, "bufferId": vb, "bufferOffset": 0, "format": "float3" }),
        )
        .unwrap();

    // 1. Out-of-bounds vertex index 4 (>= num_vertices 3) must fail with RangeError, not silently draw [0,0,0,1]!
    let ib_oob = arena.create_index_buffer(ctx, 3, "staticDraw").unwrap();
    arena.upload_index_buffer(ib_oob, &[0, 1, 4], 0, 3).unwrap();
    assert!(matches!(
        arena.draw_triangles(ctx, ib_oob, 0, 1),
        Err(Fte3dError::Range(_))
    ));

    // 2. Valid indices succeed; then disposing `vb` while still bound in stream 0 zeroes `num_vertices`
    //    and fails cleanly with IllegalOperationError instead of panicking on `vb.data[base]`!
    let ib_ok = arena.create_index_buffer(ctx, 3, "staticDraw").unwrap();
    arena.upload_index_buffer(ib_ok, &[0, 1, 2], 0, 3).unwrap();
    arena.draw_triangles(ctx, ib_ok, 0, 1).unwrap();

    arena.dispose_vertex_buffer(vb);
    assert_eq!(arena.vertex_buffers[&vb].1.num_vertices, 0);
    assert!(matches!(
        arena.draw_triangles(ctx, ib_ok, 0, 1),
        Err(Fte3dError::IllegalOperation(_))
    ));
}

#[test]
fn t511_rt83_stage3d_inline_depth_stencil_blend_and_rtt_feedback_guard() {
    let mut arena = Stage3dArena::default();
    let ctx = arena.create_context("software", "baseline").unwrap();
    arena.configure_back_buffer(ctx, 64, 64, 0, true).unwrap();
    arena.clear(ctx, 0.0, 0.0, 0.0, 1.0, 1.0, 0, 7).unwrap();

    // Triangle 1 (farther z=0.8, solid blue) + Triangle 2 (nearer z=0.2, 50% alpha red blended over blue).
    let vb = arena.create_vertex_buffer(ctx, 6, 7, "staticDraw").unwrap();
    #[rustfmt::skip]
    let verts: [f32; 42] = [
        -0.8, -0.8, 0.8,  0.0, 0.0, 1.0, 1.0,
         0.8, -0.8, 0.8,  0.0, 0.0, 1.0, 1.0,
         0.0,  0.8, 0.8,  0.0, 0.0, 1.0, 1.0,
        -0.8, -0.8, 0.2,  1.0, 0.0, 0.0, 0.5,
         0.8, -0.8, 0.2,  1.0, 0.0, 0.0, 0.5,
         0.0,  0.8, 0.2,  1.0, 0.0, 0.0, 0.5,
    ];
    arena.upload_vertex_buffer(vb, &verts, 0, 6).unwrap();
    arena
        .set_state_cmd(
            ctx,
            "setVertexBufferAt",
            &serde_json::json!({ "index": 0, "bufferId": vb, "bufferOffset": 0, "format": "float3" }),
        )
        .unwrap();
    arena
        .set_state_cmd(
            ctx,
            "setVertexBufferAt",
            &serde_json::json!({ "index": 1, "bufferId": vb, "bufferOffset": 3, "format": "float4" }),
        )
        .unwrap();
    arena
        .set_state_cmd(
            ctx,
            "setBlendFactors",
            &serde_json::json!({ "source": "sourceAlpha", "destination": "oneMinusSourceAlpha" }),
        )
        .unwrap();
    let ib = arena.create_index_buffer(ctx, 6, "staticDraw").unwrap();
    arena
        .upload_index_buffer(ib, &[0, 1, 2, 3, 4, 5], 0, 6)
        .unwrap();

    // Render into RTT texture with depth+stencil enabled:
    let rtt_tex = arena
        .create_texture(ctx, as3_fte_3d::TextureKind::TwoD, 64, 64, "bgra", true)
        .unwrap();
    arena
        .set_state_cmd(
            ctx,
            "setRenderToTexture",
            &serde_json::json!({ "textureId": rtt_tex, "enableDepthAndStencil": true, "surfaceSelector": 0 }),
        )
        .unwrap();
    arena.clear(ctx, 0.0, 0.0, 0.0, 1.0, 1.0, 0, 7).unwrap();
    arena.draw_triangles(ctx, ib, 0, 2).unwrap();

    // Center pixel of RTT face 0 must be 50% red blended over 100% blue -> ~[128, 0, 128, 191]!
    let center = (32 * 64 + 32) * 4;
    let px = &arena.textures[&rtt_tex].1.faces[0][center..center + 4];
    assert!(
        (px[0] as i32 - 128).abs() <= 2 && px[1] == 0 && (px[2] as i32 - 128).abs() <= 2,
        "expected blended purple [~128, 0, ~128, _], got {px:?}"
    );

    // Binding `rtt_tex` simultaneously in sampler slot 0 must fail cleanly without losing `faces[0]`!
    arena
        .set_state_cmd(
            ctx,
            "setTextureAt",
            &serde_json::json!({ "sampler": 0, "textureId": rtt_tex }),
        )
        .unwrap();
    assert!(matches!(
        arena.draw_triangles(ctx, ib, 0, 1),
        Err(Fte3dError::IllegalOperation(_))
    ));
    assert_eq!(arena.textures[&rtt_tex].1.faces[0].len(), 64 * 64 * 4);
}

#[test]
fn t511_rt84_pixel_bender_enforces_input_and_ops_budgets_and_preserves_eval() {
    // Build a binary `.pbj` kernel with 64 LoadConst instructions:
    let mut pbj = Vec::new();
    pbj.push(0xA5);
    pbj.extend_from_slice(&1i32.to_le_bytes());
    pbj.push(0xA4);
    pbj.extend_from_slice(&(6u16).to_le_bytes());
    pbj.extend_from_slice(b"HeavyK");
    pbj.push(0xA3);
    pbj.extend_from_slice(&[0, 4]);
    pbj.extend_from_slice(b"src\0");
    pbj.push(0xA1);
    pbj.extend_from_slice(&[2, 0x04]);
    pbj.extend_from_slice(&1u16.to_le_bytes());
    pbj.push(0x0F);
    pbj.extend_from_slice(b"dst\0");
    for _ in 0..64 {
        pbj.push(0x32); // loadFloat r1.rgba = 0.75
        pbj.extend_from_slice(&1u16.to_le_bytes());
        pbj.push(0xF0);
        pbj.extend_from_slice(&0.75f32.to_bits().to_be_bytes());
    }
    let pbj_b64 = base64::engine::general_purpose::STANDARD.encode(&pbj);

    // 1. 2048 x 1024 = 2,097,152 pixels (<= MAX_SHADER_PIXELS 4M), * 64 ops = 134,217,728 > MAX_SHADER_TOTAL_OPS (64M)!
    let ops_over = as3_fte_3d::ShaderEvalRequest {
        bytecode_base64: pbj_b64.clone(),
        precision_hint: "full".into(),
        width: 2048,
        height: 1024,
        inputs: vec![as3_fte_3d::ShaderRuntimeInput {
            name: "src".into(),
            width: 1,
            height: 1,
            channels: 4,
            floats: vec![1.0; 4],
            rgba_base64: None,
        }],
        parameters: BTreeMap::new(),
    };
    assert!(matches!(
        as3_fte_3d::evaluate_shader(&ops_over),
        Err(Fte3dError::Range(_))
    ));

    // 2. Oversized ShaderInput dimensions (`width = u32::MAX, height = 2`) fail cleanly before allocation!
    let input_over = as3_fte_3d::ShaderEvalRequest {
        bytecode_base64: pbj_b64.clone(),
        precision_hint: "full".into(),
        width: 4,
        height: 4,
        inputs: vec![as3_fte_3d::ShaderRuntimeInput {
            name: "src".into(),
            width: u32::MAX,
            height: 2,
            channels: 4,
            floats: Vec::new(),
            rgba_base64: None,
        }],
        parameters: BTreeMap::new(),
    };
    assert!(matches!(
        as3_fte_3d::evaluate_shader(&input_over),
        Err(Fte3dError::Range(_))
    ));

    // 3. Normal 8x8 evaluation with hoisted registers succeeds and produces exact 0.75 output!
    let ok_req = as3_fte_3d::ShaderEvalRequest {
        bytecode_base64: pbj_b64,
        precision_hint: "full".into(),
        width: 8,
        height: 8,
        inputs: vec![as3_fte_3d::ShaderRuntimeInput {
            name: "src".into(),
            width: 2,
            height: 2,
            channels: 4,
            floats: vec![0.25; 16],
            rgba_base64: None,
        }],
        parameters: BTreeMap::new(),
    };
    let res = as3_fte_3d::evaluate_shader(&ok_req).unwrap();
    assert_eq!(res.floats.len(), 8 * 8 * 4);
    assert!(res.floats.iter().all(|&v| (v - 0.75).abs() < 1e-6));
}

#[test]
fn t511_rt85_mp3_decoder_decodes_real_asymmetric_frames_and_supports_seek_extract() {
    // Real MPEG-1 Layer III 128 kbps 44.1 kHz independent-stereo stream:
    // - Frames 0..2304: silence on both channels
    // - Frames 2304..4608: Left = asymmetric 3:1 duty-cycle pulse (+0.75 for 32 samples, -0.25 for 96 samples), Right = 0.0 silence
    // - Frames 4608..6912: silence on both channels
    const REAL_ASYMMETRIC_MP3_B64: &str = concat!(
        "SUQzBAAAAAAAIlRTU0UAAAAOAAADTGF2ZjYzLjEuMTAyAAAAAAAAAAAAAAD/+5AEAA/wAABpAAAA",
        "CAAADSAAAAEAAAGkAAAAIAAANIAAAARMQU1FNC4wVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVUCCQCAQCAQCAQCAQCATwMyVAkT3cLnANqh8DHgw3/zMlPxcAHIhc3/",
        "jJrKA4P/BtuIJkTkx/+QQLmxZZPqJj//IgGqxmzdRME5//+IJkHN1EwTgncg5v///6iYJwWWT6ai",
        "YJwZsn/////3UTBODNk+6iYKhBzd1ExgMBicDgMBgMD/+5IEQI/wAABpAAAACAAADSAAAAEAAAGk",
        "FAAAIAAANIKAAARgMBgKAYGGBCmkloonuT7lGDnHShnqoEtJJPJJOY8MSSGCJgn0N/DHgYIhMgds",
        "5OTWTwGGi4gHxkFgG5iiSj6aj6AGIcTgGAAJIG+NTgGCRyGirSUB0VAwBpAd8BhNDEDQD4Gxs2Dp",
        "7OhuAAngDg+BADMIw4DBaEQCIAwNU5HlOvZTq3BqcgDcSAwDIMqADAuC4N/A0ti0AFKRde26t4Gy",
        "UBAGKRKQGAUDwWVAaIwvAYCRxAa2QDAYUkLAJAk6/fdXvgBACAz7gKAwIiKA1OgEAwAHmCEBAGAU",
        "AwGdMD4GBcGgGmsAgGCc4Hf7+/3iEAN+Ax8gnAUAWAopYDBWOoSgDaQGOkH4GAcEYDCagMII2BGg",
        "BIAgMbYUf////yPDghNzKkxBTUU0LjCqqqqqqoQDAwJQBAAATRBgKCVUhxPxdvVzEsQkMXSa0/xg",
        "iv7Ff0XTES0eAF67GQC0FkSyReAJcepr6LBVXpBiDiNkkgqaLethKXpCGE6NlJCTot62//uSBP+A",
        "A8FmXW5SQAQAAA0gwAAAJUGhf7n7MBAAADSDAAAAGS9Q1DKSpDHRb7EF6hqG5KkO9FvsRnx+G5Ko",
        "f1/sRnycQkqh/X/KD5OISWV/5QfMiEllf+UHzhCfJv+UOohPk3gAQAABBRmae5gwp79BhASliCQK",
        "YAgkjay6SmSNSqHLHEJTFzgb0C5CcHIBLAccYpHQDBHC41pmRcA4RFDQmAgII2OuZhfA4aNzMvhb",
        "InEDANYKMtzMOgUh6ZfDpi4yAiAoy3MxGCCHrNxBxoyArAqS3TFCIIetMT8aVC6GEt0xdIIetMW5",
        "DH4YSaaYvkEPWmMJDI4YSaaYzyDetMb6GUhipppjPIN63G22ZDFTTTGOQb1uO9q0hipppjlCKkxB",
        "TUU0LjCqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqoAAIAAEEADzrU/OvSMYIPJPLDYrelR",
        "sVvRCyMeSMmX8yBbzEoy/EDgYG4GAHChFAZoBohFAZoBgAhIG6wZDwbHRFMGx4RQZBQAyhhIGCF0",
        "8OVBghdDDlg1cKHJyP/7kgTnAfSCalh3ZaAAAAANIOAAAReBqVaVqYAIAAA0goAABGqRdBlQ/fEG",
        "i6DKh+mIOE3BloS8nFhto/B5xPeJ9LA/B5xPGJ+LBAhZQ1TRYpUnhFxa8W04JqL+IuLRi3HBNReR",
        "cwzposXCbDNDpQjZUKsbuN5YxRqxtKFWNzG+sYo1ljhNxmh0ssdpfHEOTjwdGKPnHYdGKOnHZj2d",
        "GKPrHedG+OrHeyx2l8gw5LLJEmyDEBrJYsjfHT////LI3x1f///ybIkQGBlAIQUqpUxBhChDhYmc",
        "tqqgq1Wq1Wq1Wq0kSJAwCCkvOvMyRIkSNVRxJIKhtYKgqCodBoGh4byoKywNLBbWCssDRUN9GHSo",
        "b/lQ3/Kgt/Kgt/EoLfxKC1VMQU1FNC4wVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVX/+5IE7QAIBIPWRmpAAAAADSDAAAAK9FVP",
        "HPMAAAAANIOAAARVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVTEFNRTQuMFVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV//uSBECP8AAAaQAAAAgA",
        "AA0gAAABAAABpAAAACAAADSAAAAEVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVUxBTUU0LjBVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVf/7kgRAj/AAAGkAAAAI",
        "AAANIAAAAQAAAaQAAAAgAAA0gAAABFVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVV",
        "VVVVVVU="
    );
    let mp3_bytes = base64::engine::general_purpose::STANDARD
        .decode(REAL_ASYMMETRIC_MP3_B64)
        .unwrap();

    let decoded = as3_sound_media::decode_compressed_to_canonical(&mp3_bytes).unwrap();
    assert!(
        decoded.meta.sample_frames_44k >= 4608,
        "expected >= 4608 gapless decoded frames, got {}",
        decoded.meta.sample_frames_44k
    );

    // 1. Seek into leading silence (`startPosition = 256`, `length = 512` frames): both L and R near 0.0!
    let (quiet_le, quiet_meta) =
        as3_sound_media::extract_canonical_f32(&decoded.pcm_le_f32, 512.0, 256.0, 0, true).unwrap();
    assert_eq!(quiet_meta.frames_extracted, 512);
    assert_eq!(quiet_meta.next_cursor, 768);
    let quiet_max = quiet_le
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| f32::from_le_bytes(c).abs())
        .fold(0.0_f32, f32::max);
    assert!(
        quiet_max < 0.02,
        "leading MP3 silence must decode near 0.0, got {quiet_max}"
    );

    // 2. Seek into active 3:1 pulse (`startPosition = 3200`, `length = 1024` frames):
    //    Left channel must be strongly asymmetric (`max_l > 1.6 * |min_l|`), NOT a symmetric sine wave,
    //    and Right channel must remain silent (`max_abs_r < 0.02`)!
    let (pulse_le, pulse_meta) =
        as3_sound_media::extract_canonical_f32(&decoded.pcm_le_f32, 1024.0, 3200.0, 0, true)
            .unwrap();
    assert_eq!(pulse_meta.frames_extracted, 1024);
    assert_eq!(pulse_meta.next_cursor, 4224);
    let mut max_l = f32::NEG_INFINITY;
    let mut min_l = f32::INFINITY;
    let mut max_abs_r = 0.0_f32;
    for frame in pulse_le.as_chunks::<8>().0 {
        let l = f32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]);
        let r = f32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]);
        max_l = max_l.max(l);
        min_l = min_l.min(l);
        max_abs_r = max_abs_r.max(r.abs());
    }
    assert!(
        max_l > 0.55 && min_l > -0.45 && max_l > min_l.abs() * 1.5,
        "expected real asymmetric 3:1 pulse on Left (max_l={max_l}, min_l={min_l}), not a symmetric sine wave!"
    );
    assert!(
        max_abs_r < 0.02,
        "expected silent Right channel (< 0.02), got {max_abs_r}"
    );

    // 3. Sequential cursor extraction (`startPosition = -1.0` from `pulse_meta.next_cursor` into trailing silence):
    let (_, tail_meta) = as3_sound_media::extract_canonical_f32(
        &decoded.pcm_le_f32,
        256.0,
        -1.0,
        pulse_meta.next_cursor,
        true,
    )
    .unwrap();
    assert_eq!(tail_meta.next_cursor, 4480);
}

#[test]
fn t511_ed66_keyframe_and_timeline_remap_all_ids_cover_blend_ik_and_accessibility() {
    let mut project = Project::blank();
    project.format_version = 16;
    let png = minimal_1x1_png([100, 150, 200, 255]);
    project
        .resources
        .push(ResourceUnit::from_bytes("res_bmp", "bitmaps/fill.png", "image/png", &png).unwrap());
    project
        .symbols
        .push(make_clip_symbol("sym_actor", "ActorSym"));

    let kf = Keyframe {
        frame: 0,
        elements: vec![
            make_merge_fill("shape_a", 0.0, 0.0, 20.0, 20.0, [255, 0, 0, 255]),
            make_merge_fill("shape_b", 60.0, 0.0, 20.0, 20.0, [0, 0, 255, 255]),
            Element {
                id: "bone_el_1".into(),
                name: "b1".into(),
                kind: ElementKind::Instance {
                    symbol_id: "sym_actor".into(),
                    playback: InstancePlayback::Independent,
                },
                ..Default::default()
            },
            Element {
                id: "bone_el_2".into(),
                name: "b2".into(),
                kind: ElementKind::Instance {
                    symbol_id: "sym_actor".into(),
                    playback: InstancePlayback::Independent,
                },
                ..Default::default()
            },
        ],
        bitmap_fills: vec![AuthoredBitmapFill {
            element_id: "shape_a".into(),
            resource_id: "res_bmp".into(),
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            repeat: true,
            smoothing: false,
        }],
        asset_warps: vec![AssetWarpRig {
            element_id: "shape_a".into(),
            pins: vec![WarpPin {
                id: "pin_1".into(),
                kind: WarpPinKind::Open,
                rest_pos: [10.0, 10.0],
                pos: [12.0, 10.0],
                rotation: 0.0,
                stiffness: 1.0,
            }],
            envelop_subdivisions: 4,
        }],
        element_parents: vec![ElementParentLink {
            child_id: "bone_el_2".into(),
            parent_id: "bone_el_1".into(),
        }],
        controller_elements: vec!["bone_el_1".into()],
        ik_armatures: vec![IkArmature {
            id: "arm_1".into(),
            name: "Arm 1".into(),
            bones: vec![
                IkBone {
                    id: "bone_1".into(),
                    element_id: "bone_el_1".into(),
                    parent_bone_id: None,
                    length: 30.0,
                    min_angle: None,
                    max_angle: None,
                    stiffness: 0.5,
                },
                IkBone {
                    id: "bone_2".into(),
                    element_id: "bone_el_2".into(),
                    parent_bone_id: Some("bone_1".into()),
                    length: 25.0,
                    min_angle: Some(-45.0),
                    max_angle: Some(45.0),
                    stiffness: 0.5,
                },
            ],
            effector_bone_id: "bone_2".into(),
            target_pos: [55.0, 0.0],
            pole_pos: None,
        }],
        ik_joint_specs: vec![IkJointSpec {
            bone_id: "bone_2".into(),
            constrain_rotation: true,
            min_angle_deg: -45.0,
            max_angle_deg: 45.0,
            ..Default::default()
        }],
        ik_skins: vec![IkShapeSkin {
            shape_element_id: "shape_a".into(),
            armature_id: "arm_1".into(),
            rest_bones: vec![
                ("bone_1".into(), [0.0, 0.0], 0.0),
                ("bone_2".into(), [30.0, 0.0], 0.0),
            ],
            rest_points: vec![[0.0, 0.0]],
            bindings: vec![IkVertexBinding {
                vertex_index: 0,
                weights: vec![
                    IkBoneWeight {
                        bone_id: "bone_1".into(),
                        weight: 0.6,
                    },
                    IkBoneWeight {
                        bone_id: "bone_2".into(),
                        weight: 0.4,
                    },
                ],
            }],
        }],
        extended_accessibility: vec![ExtendedAccessibility {
            element_id: "shape_a".into(),
            aria_labelled_by: Some("shape_b".into()),
            aria_described_by: Some("bone_el_1".into()),
            aria_controls: vec!["bone_el_2".into()],
            ..Default::default()
        }],
        vector_effects: vec![ElementVectorEffects {
            element_id: "shape_a".into(),
            vector_blend: Some(VectorBlendSpec {
                target_element_id: "shape_b".into(),
                spacing: VectorBlendSpacing::SpecifiedSteps(3),
                align_to_path: false,
                spine: None,
            }),
            ..Default::default()
        }],
        property_expressions: vec![PropertyExpression {
            property: TweenProperty::X,
            expression: "value + sin(time) * 5".into(),
            ..Default::default()
        }],
        ..Default::default()
    };

    // 1. Direct `Keyframe::remap_all_ids` + `prune_stale_side_tables` must preserve every side-table entry!
    let mut remapped_kf = kf.clone();
    let elem_map: std::collections::HashMap<Id, Id> = [
        ("shape_a", "shape_a_dup"),
        ("shape_b", "shape_b_dup"),
        ("bone_el_1", "bone_el_1_dup"),
        ("bone_el_2", "bone_el_2_dup"),
        ("arm_1", "arm_1_dup"),
        ("bone_1", "bone_1_dup"),
        ("bone_2", "bone_2_dup"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect();
    remapped_kf.remap_all_ids(&elem_map, None, None);
    remapped_kf.prune_element_side_tables();

    assert_eq!(remapped_kf.vector_effects.len(), 1);
    assert_eq!(remapped_kf.vector_effects[0].element_id, "shape_a_dup");
    assert_eq!(
        remapped_kf.vector_effects[0]
            .vector_blend
            .as_ref()
            .unwrap()
            .target_element_id,
        "shape_b_dup"
    );
    assert_eq!(remapped_kf.ik_armatures[0].id, "arm_1_dup");
    assert_eq!(remapped_kf.ik_armatures[0].effector_bone_id, "bone_2_dup");
    assert_eq!(remapped_kf.ik_armatures[0].bones[0].id, "bone_1_dup");
    assert_eq!(
        remapped_kf.ik_armatures[0].bones[0].element_id,
        "bone_el_1_dup"
    );
    assert_eq!(remapped_kf.ik_armatures[0].bones[1].id, "bone_2_dup");
    assert_eq!(
        remapped_kf.ik_armatures[0].bones[1].element_id,
        "bone_el_2_dup"
    );
    assert_eq!(
        remapped_kf.ik_armatures[0].bones[1]
            .parent_bone_id
            .as_deref(),
        Some("bone_1_dup")
    );
    assert_eq!(remapped_kf.ik_joint_specs.len(), 1);
    assert_eq!(remapped_kf.ik_joint_specs[0].bone_id, "bone_2_dup");
    assert_eq!(remapped_kf.ik_skins.len(), 1);
    assert_eq!(remapped_kf.ik_skins[0].shape_element_id, "shape_a_dup");
    assert_eq!(remapped_kf.ik_skins[0].armature_id, "arm_1_dup");
    assert_eq!(remapped_kf.ik_skins[0].rest_bones[0].0, "bone_1_dup");
    assert_eq!(remapped_kf.ik_skins[0].rest_bones[1].0, "bone_2_dup");
    assert_eq!(
        remapped_kf.ik_skins[0].bindings[0].weights[0].bone_id,
        "bone_1_dup"
    );
    assert_eq!(
        remapped_kf.ik_skins[0].bindings[0].weights[1].bone_id,
        "bone_2_dup"
    );
    assert_eq!(
        remapped_kf.extended_accessibility[0]
            .aria_labelled_by
            .as_deref(),
        Some("shape_b_dup")
    );
    assert_eq!(
        remapped_kf.extended_accessibility[0]
            .aria_described_by
            .as_deref(),
        Some("bone_el_1_dup")
    );
    assert_eq!(
        remapped_kf.extended_accessibility[0].aria_controls,
        vec!["bone_el_2_dup".to_owned()]
    );
    assert_eq!(remapped_kf.property_expressions.len(), 1);

    // 2. End-to-end `Timeline::remap_internal_ids` when duplicating a layer on a live Project validates cleanly!
    let root_id = project.root.clone();
    let root = project.symbol_mut(&root_id).unwrap();
    root.timeline.layers[0].keyframes = vec![kf];
    let mut dup_tl = Timeline {
        frame_count: 1,
        layers: vec![root.timeline.layers[0].clone()],
        scripts: Vec::new(),
        guides: Vec::new(),
    };
    let mut seq = 0u32;
    dup_tl.remap_internal_ids(
        |prefix| {
            seq += 1;
            format!("{prefix}_dup_{seq}")
        },
        None,
        None,
    );
    let mut dup_layer = dup_tl.layers.pop().unwrap();
    dup_layer.keyframes[0].prune_element_side_tables();
    assert_ne!(dup_layer.keyframes[0].ik_armatures[0].id, "arm_1");
    assert_eq!(
        dup_layer.keyframes[0].ik_skins[0].armature_id,
        dup_layer.keyframes[0].ik_armatures[0].id
    );
    assert_eq!(
        dup_layer.keyframes[0].ik_joint_specs[0].bone_id,
        dup_layer.keyframes[0].ik_armatures[0].bones[1].id
    );
    root.timeline.layers.push(dup_layer);
    project.validate().unwrap();
}
