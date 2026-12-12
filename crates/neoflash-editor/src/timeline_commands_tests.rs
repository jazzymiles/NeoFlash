//! Timeline commands: tweens, motion guides, keyframe conversion, scenes and playback options.
use crate::app::Editor;
use eframe::egui;
use neoflash_core::*;

fn element(id: &str, kind: ElementKind, x: f64) -> Element {
    Element {
        id: id.into(),
        name: id.into(),
        transform: Transform {
            x,
            ..Transform::default()
        },
        kind,
        scripts: vec![],
        accessibility: None,
        ..Element::default()
    }
}

fn rectangle() -> ElementKind {
    ElementKind::Rectangle {
        width: 20.,
        height: 10.,
        fill: [0, 0, 0, 255],
        stroke: [0, 0, 0, 0],
        stroke_width: 0.,
    }
}

/// Root with 20 frames; layer 0 holds `first` at frame 0 and `second` at frame 10.
fn editor_with(first: Vec<Element>, second: Vec<Element>) -> Editor {
    let mut project = Project::blank();
    let timeline = &mut project.symbols[0].timeline;
    timeline.frame_count = 20;
    timeline.layers[0].keyframes = vec![
        Keyframe {
            elements: first,
            ..Default::default()
        },
        Keyframe {
            frame: 10,
            elements: second,
            ..Default::default()
        },
    ];
    Editor::from_project(&egui::Context::default(), project)
}

fn clip_editor() -> Editor {
    let mut editor = editor_with(vec![], vec![]);
    let mut child = editor.project.symbols[0].clone();
    child.id = "child".into();
    child.name = "Clip".into();
    child.timeline.layers[0].id = "child-layer".into();
    child.timeline.layers[0].keyframes.truncate(1);
    editor.project.symbols.push(child);
    let instance = ElementKind::Instance {
        symbol_id: "child".into(),
        playback: InstancePlayback::Independent,
    };
    editor.project.symbols[0].timeline.layers[0].keyframes[0].elements =
        vec![element("clip", instance, 0.)];
    editor.project.format_version = 4;
    editor.project.validate().unwrap();
    editor
}

fn undo_restores(editor: &mut Editor, before: &Project) {
    editor.undo();
    assert_eq!(
        &editor.project, before,
        "one Undo step restores the document"
    );
}

#[test]
fn tween_kinds_switch_and_remove_with_one_undo_each() {
    let mut editor = editor_with(
        vec![element("a", rectangle(), 0.)],
        vec![element("b", rectangle(), 100.)],
    );
    let before = editor.project.clone();
    editor.toggle_tween(TweenKind::Shape);
    assert_eq!(editor.current_tween(), Some(TweenKind::Shape));
    assert!(editor.project.format_version >= 6);
    editor.project.validate().unwrap();
    // A shape tween morphs shapes with different identities.
    let mid = sample_layer(&editor.symbol().timeline.layers[0], 5);
    assert_eq!(mid.len(), 1);
    assert!(matches!(mid[0].kind, ElementKind::Path { .. }));
    undo_restores(&mut editor, &before);
    editor.toggle_tween(TweenKind::Classic);
    assert_eq!(editor.current_tween(), Some(TweenKind::Classic));
    editor.toggle_tween(TweenKind::Classic);
    assert_eq!(editor.current_tween(), None);
}

#[test]
fn shape_and_motion_tweens_explain_unsuitable_content() {
    let mut editor = editor_with(vec![], vec![]);
    let before = editor.project.clone();
    editor.toggle_tween(TweenKind::Shape);
    assert_eq!(editor.project, before);
    assert!(editor.status.contains("Shape tweens need shapes"));
    editor.toggle_tween(TweenKind::Motion);
    assert_eq!(editor.project, before);
    assert!(editor.status.contains("motion tween needs at least one"));
}

#[test]
fn motion_tween_keys_only_the_properties_an_edit_changes() {
    let mut editor = clip_editor();
    editor.toggle_tween(TweenKind::Motion);
    assert_eq!(editor.current_tween(), Some(TweenKind::Motion));
    // Moving the clip at frame 5 creates a ◆ key that keys X only.
    editor.frame = 5;
    editor.select_single_id("clip".into());
    editor.transact(|s| {
        s.ensure_selected_key();
        s.selected_element_mut().unwrap().transform.x = 50.;
    });
    let layer = &editor.symbol().timeline.layers[0];
    let key = layer.keyframes.iter().find(|k| k.frame == 5).unwrap();
    assert_eq!(key.keyed_properties, Some(vec![TweenProperty::X]));
    assert_eq!(key.motion_key_properties_for("clip"), &[TweenProperty::X]);
    assert_eq!(sample_layer(layer, 2)[0].transform.x, 20.);
    assert_eq!(sample_layer(layer, 9)[0].transform.x, 50.);
    // F6 inside the span keys every property.
    editor.frame = 7;
    editor.make_key(false);
    let key = editor.symbol().timeline.layers[0]
        .keyframes
        .iter()
        .find(|k| k.frame == 7)
        .unwrap();
    assert_eq!(
        key.keyed_properties.as_ref().unwrap().len(),
        TweenProperty::ALL.len()
    );
    assert_eq!(key.motion_keys.as_ref().unwrap().len(), 1);
    assert_eq!(key.motion_key_properties_for("clip"), TweenProperty::ALL);
    editor.project.validate().unwrap();
    // Removing the motion tween drops its ◆ keys.
    editor.frame = 3;
    editor.toggle_tween(TweenKind::Motion);
    assert!(
        editor.symbol().timeline.layers[0]
            .keyframes
            .iter()
            .all(|k| k.keyed_properties.is_none())
    );
}

#[test]
fn motion_property_keys_and_roving_are_scoped_to_the_selected_object() {
    let mut editor = clip_editor();
    let second = Element {
        id: "satellite".into(),
        name: "satellite".into(),
        transform: Transform {
            x: 200.0,
            ..Transform::default()
        },
        kind: editor.symbol().timeline.layers[0].keyframes[0].elements[0]
            .kind
            .clone(),
        ..Element::default()
    };
    editor.symbol_mut().timeline.layers[0].keyframes[0]
        .elements
        .push(second);
    editor.toggle_tween(TweenKind::Motion);

    editor.frame = 4;
    editor.select_single_id("clip".into());
    editor.transact(|s| {
        s.ensure_selected_key();
        s.selected_element_mut().unwrap().transform.x = 80.0;
    });
    let after_clip = editor.project.clone();

    editor.frame = 6;
    editor.select_single_id("satellite".into());
    editor.transact(|s| {
        s.ensure_selected_key();
        s.selected_element_mut().unwrap().transform.rotation = 45.0;
    });
    let layer = &editor.symbol().timeline.layers[0];
    let clip_key = layer.keyframes.iter().find(|key| key.frame == 4).unwrap();
    let satellite_key = layer.keyframes.iter().find(|key| key.frame == 6).unwrap();
    assert_eq!(
        clip_key.motion_key_properties_for("clip"),
        &[TweenProperty::X]
    );
    assert!(clip_key.motion_key_properties_for("satellite").is_empty());
    assert_eq!(
        satellite_key.motion_key_properties_for("satellite"),
        &[TweenProperty::Rotation]
    );
    assert!(satellite_key.motion_key_properties_for("clip").is_empty());
    assert_eq!(sample_layer(layer, 6)[0].transform.x, 80.0);
    assert_eq!(sample_layer(layer, 6)[1].transform.x, 200.0);
    editor.project.validate().unwrap();
    assert!(editor.project.format_version >= 10);

    editor.undo();
    assert_eq!(
        editor.project, after_clip,
        "one Undo removes only the second edit"
    );

    editor.frame = 4;
    editor.select_single_id("clip".into());
    assert!(editor.toggle_roving_keyframe());
    let key = editor.symbol().timeline.layers[0]
        .keyframes
        .iter()
        .find(|key| key.frame == 4)
        .unwrap();
    assert!(key.motion_key_roving_for("clip"));
    assert!(!key.motion_key_roving_for("satellite"));
    editor.project.validate().unwrap();

    editor.frame = 8;
    editor.make_key(false);
    let key = editor.symbol().timeline.layers[0]
        .keyframes
        .iter()
        .find(|key| key.frame == 8)
        .unwrap();
    assert_eq!(key.motion_key_properties_for("clip"), TweenProperty::ALL);
    assert_eq!(
        key.motion_key_properties_for("satellite"),
        TweenProperty::ALL
    );
}

#[test]
fn add_motion_guide_creates_a_guide_above_the_layer() {
    let mut editor = editor_with(vec![element("a", rectangle(), 0.)], vec![]);
    let before = editor.project.clone();
    assert!(editor.can_add_motion_guide_to(0));
    editor.add_motion_guide();
    let timeline = &editor.symbol().timeline;
    assert_eq!(timeline.layers.len(), 2);
    assert_eq!(timeline.layers[1].properties.role, LayerRole::Guide);
    assert_eq!(timeline.layers[1].name, "Guide: Layer 1");
    assert_eq!(
        timeline.layers[0].properties.motion_guide.as_ref(),
        Some(&timeline.layers[1].id)
    );
    assert_eq!(
        editor.layer, 1,
        "the guide is selected for drawing the path"
    );
    assert_eq!(
        crate::layer_controls::layer_kind(timeline, &timeline.layers[1]),
        neoflash_ui::components::timeline::LayerKind::MotionGuide
    );
    editor.project.validate().unwrap();
    assert!(
        !editor.can_add_motion_guide_to(1),
        "a guide layer cannot be guided"
    );
    // A guided, locked layer can get a new guide; it replaces the old link.
    editor.symbol_mut().timeline.layers[0].locked = true;
    assert!(editor.can_add_motion_guide_to(0));
    editor.layer = 0;
    editor.add_motion_guide();
    let timeline = &editor.symbol().timeline;
    assert_eq!(timeline.layers.len(), 3);
    assert_eq!(
        timeline.layers[0].properties.motion_guide.as_ref(),
        Some(&timeline.layers[1].id)
    );
    editor.project.validate().unwrap();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn clear_and_convert_keyframes() {
    let mut editor = editor_with(
        vec![element("a", rectangle(), 0.)],
        vec![element("a", rectangle(), 100.)],
    );
    editor.frame = 10;
    editor.clear_keyframe();
    let layer = &editor.symbol().timeline.layers[0];
    assert_eq!(layer.keyframes.len(), 1);
    assert_eq!(
        sample_layer(layer, 12)[0].transform.x,
        0.,
        "frame holds the previous key"
    );
    editor.frame = 4;
    editor.convert_to_keyframes(true);
    let layer = &editor.symbol().timeline.layers[0];
    assert!(sample_layer(layer, 4).is_empty());
    assert_eq!(sample_layer(layer, 5)[0].transform.x, 0.);
}

#[test]
fn scenes_are_created_switched_and_hidden_from_the_library() {
    let mut editor = editor_with(vec![], vec![]);
    let root = editor.project.root.clone();
    editor.new_scene();
    let scenes = editor.scene_list();
    assert_eq!(scenes.len(), 2);
    assert_eq!(scenes[1].1, "Scene 2");
    assert_eq!(editor.current_scene(), scenes[1].0);
    assert_eq!(editor.symbol_id(), scenes[1].0);
    editor.project.validate().unwrap();
    assert!(editor.project.is_scene(&scenes[1].0));
    editor.switch_scene(&root);
    assert_eq!(editor.symbol_id(), root);
    // Deleting the first scene makes the next one the root timeline.
    editor.delete_scene();
    assert_eq!(editor.project.root, scenes[1].0);
    assert!(editor.project.scenes.is_empty());
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.scene_list().len(), 2);
}

#[test]
fn loop_off_stops_on_the_last_frame_and_play_all_scenes_continues() {
    let mut editor = editor_with(vec![], vec![]);
    editor.workspace.timeline.loop_playback = false;
    editor.frame = 18;
    editor.set_playing(true);
    for _ in 0..3 {
        let before = editor.frame;
        editor.tick_authored_preview();
        editor.after_playback_tick(before);
    }
    assert!(!editor.playing);
    assert_eq!(editor.frame, 19);
    // Play again from the last frame restarts at the first.
    editor.set_playing(true);
    assert_eq!(editor.frame, 0);
    editor.set_playing(false);

    editor.new_scene();
    let second = editor.current_scene().to_owned();
    let root = editor.project.root.clone();
    editor.switch_scene(&root);
    editor.timeline_edit.play_all_scenes = true;
    editor.workspace.timeline.loop_playback = true;
    editor.frame = 19;
    editor.set_playing(true);
    let before = editor.frame;
    editor.tick_authored_preview();
    editor.after_playback_tick(before);
    assert_eq!(editor.current_scene(), second);
    assert!(editor.playing);

    // Play all scenes is independent of looping: retain the last frame of the first
    // scene, enter the second on the next tick, then stop at the final scene's end.
    editor.set_playing(false);
    editor.switch_scene(&root);
    editor.workspace.timeline.loop_playback = false;
    editor.frame = 18;
    editor.set_playing(true);
    let before = editor.frame;
    editor.tick_authored_preview();
    editor.after_playback_tick(before);
    assert_eq!(
        (editor.current_scene(), editor.frame, editor.playing),
        (root.as_str(), 19, true)
    );
    let before = editor.frame;
    editor.tick_authored_preview();
    editor.after_playback_tick(before);
    assert_eq!(
        (editor.current_scene(), editor.frame, editor.playing),
        (second.as_str(), 0, true)
    );
    for _ in 0..30 {
        if !editor.playing {
            break;
        }
        let before = editor.frame;
        editor.tick_authored_preview();
        editor.after_playback_tick(before);
    }
    assert_eq!(
        (editor.current_scene(), editor.frame, editor.playing),
        (second.as_str(), 19, false)
    );
    editor.project.validate().unwrap();
}

#[test]
fn grouping_objects_on_other_frames_is_safe_and_actionable() {
    let mut editor = editor_with(
        vec![],
        vec![
            element("first", rectangle(), 0.),
            element("second", rectangle(), 30.),
        ],
    );
    editor.frame = 9;
    editor.timeline_edit.edit_multiple = true;
    editor.select_all();
    assert_eq!(editor.selection.targets.len(), 2);
    let before = editor.project.clone();
    editor.group_selection();
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());
    assert!(editor.status.contains("current keyframe"));
    editor.project.validate().unwrap();

    // Following the diagnostic works: grouping those objects on their keyframe is
    // still a single undoable operation with the multi-frame view enabled.
    editor.frame = 10;
    editor.select_all();
    editor.group_selection();
    assert_eq!(
        editor.symbol().timeline.layers[0].properties.groups.len(),
        1
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before);
}

#[test]
fn snap_playhead_and_short_rows() {
    let mut editor = editor_with(vec![], vec![]);
    // Key at 10; 8 pt cells: x = 10 * 8 = 80 .. 88, snapping within 4 pt.
    assert_eq!(editor.snap_scrub_frame(9, 77., 0., 8.), 10);
    assert_eq!(editor.snap_scrub_frame(8, 70., 0., 8.), 8);
    assert_eq!(
        editor.workspace.timeline.row_height(),
        neoflash_ui::metrics::LAYER_ROW
    );
    editor.workspace.timeline.short_rows = true;
    assert_eq!(
        editor.workspace.timeline.row_height(),
        neoflash_ui::metrics::LAYER_ROW_SHORT
    );
    // Saved workspace preferences without the timeline block still load.
    let prefs: crate::workspace::WorkspacePrefs = serde_json::from_str("{}").unwrap();
    assert!(prefs.timeline.loop_playback);
}

#[test]
fn edit_multiple_frames_moves_objects_on_every_keyframe_in_range() {
    let mut editor = editor_with(
        vec![element("a", rectangle(), 0.)],
        vec![element("a", rectangle(), 100.)],
    );
    editor.timeline_edit.edit_multiple = true;
    editor.onion_before = 0;
    editor.onion_after = 15;
    assert_eq!(editor.edit_multiple_key_frames(), [0, 10]);
    editor.history.begin(&editor.project);
    editor.symbol_mut().timeline.layers[0].keyframes[0].elements[0]
        .transform
        .x = 5.;
    editor.move_on_other_keyframes(&[("a".into(), [5., 0.])]);
    editor.commit_history();
    let layer = &editor.symbol().timeline.layers[0];
    assert_eq!(layer.keyframes[1].elements[0].transform.x, 105.);
    editor.undo();
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[1].elements[0]
            .transform
            .x,
        100.
    );
}

#[test]
fn reverse_frames_from_the_editor() {
    let mut editor = editor_with(
        vec![element("a", rectangle(), 0.)],
        vec![element("a", rectangle(), 100.)],
    );
    let layer = editor.symbol().timeline.layers[0].id.clone();
    editor.select_frame_range(FrameRange {
        layers: vec![layer],
        start: 0,
        end: 10,
    });
    assert!(editor.can_reverse_frames());
    editor.reverse_frames();
    let layer = &editor.symbol().timeline.layers[0];
    assert_eq!(sample_layer(layer, 0)[0].transform.x, 100.);
    assert_eq!(sample_layer(layer, 10)[0].transform.x, 0.);
}

fn test_wav(samples: usize, amp: i16) -> Vec<u8> {
    let data: Vec<u8> = (0..samples)
        .flat_map(|i| (((i % 16) as i16 - 8) * amp).to_le_bytes())
        .collect();
    let mut bytes = b"RIFF".to_vec();
    bytes.extend((36 + data.len() as u32).to_le_bytes());
    bytes.extend(b"WAVEfmt ");
    for value in [16u32, 1 | (1 << 16), 8000, 16000, 2 | (16 << 16)] {
        bytes.extend(value.to_le_bytes());
    }
    bytes.extend(b"data");
    bytes.extend((data.len() as u32).to_le_bytes());
    bytes.extend(data);
    bytes
}

#[test]
fn sound_properties_modal_cancel_rename_replace_and_undo() {
    use crate::panels::sound_properties::{
        has_sound_properties_dialog, set_sound_properties_draft_name, sound_properties_draft,
    };

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let original_wav = test_wav(2400, 512);
    project.resources.push(
        ResourceUnit::from_bytes("beep", "audio/beep.wav", "audio/wav", &original_wav).unwrap(),
    );
    project.symbols[0].timeline.layers[0].keyframes[0].sound = Some(FrameSound::new("beep"));
    project.format_version = 6;
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    // Open Sound properties and exercise full modal UI rendering.
    editor.open_sound_properties(&ctx, Some("beep".into()));
    assert!(has_sound_properties_dialog(&ctx));
    assert!(editor.has_modal_dialog_in(&ctx));
    assert_eq!(
        sound_properties_draft(&ctx).unwrap().resource_id,
        "beep".to_owned()
    );
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        editor.sound_properties_dialog(ctx);
    });

    // Mutate draft name + bytes, then Cancel: 0 Undo steps, project untouched.
    set_sound_properties_draft_name(&ctx, "audio/discarded.wav");
    editor
        .replace_sound_properties_draft_bytes(
            &ctx,
            "audio/discarded.wav",
            "audio/wav",
            &test_wav(800, 256),
        )
        .unwrap();
    editor.cancel_sound_properties(&ctx);
    assert!(!has_sound_properties_dialog(&ctx));
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());

    // Re-open (resolving via active frame sound), replace bytes + rename, then Confirm (OK):
    // preserves resource ID + FrameSound link in 1 Undo step.
    let replacement_wav = test_wav(4800, 768);
    editor.open_sound_properties(&ctx, None);
    assert!(has_sound_properties_dialog(&ctx));
    editor
        .replace_sound_properties_draft_bytes(
            &ctx,
            "audio/chime.wav",
            "audio/wav",
            &replacement_wav,
        )
        .unwrap();
    editor.confirm_sound_properties(&ctx).unwrap();
    assert!(!has_sound_properties_dialog(&ctx));
    assert_eq!(editor.project.resources.len(), 1);
    assert_eq!(editor.project.resources[0].id, "beep");
    assert_eq!(editor.project.resources[0].path, "audio/chime.wav");
    assert_eq!(
        editor.project.resources[0].decoded_bytes().unwrap(),
        replacement_wav
    );
    assert_eq!(editor.frame_sound().unwrap().1.resource, "beep");
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // Direct headless replacement helper also commits in 1 Undo step and validates.
    editor
        .replace_sound_resource_bytes("beep", "audio/ping.wav", "audio/wav", &replacement_wav)
        .unwrap();
    assert_eq!(editor.project.resources[0].path, "audio/ping.wav");
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}

#[test]
fn layer_properties_modal_cancel_roles_outline_height_and_undo() {
    use crate::panels::layer_properties::{
        LayerHeightChoice, LayerTypeChoice, edit_layer_properties_draft,
        has_layer_properties_dialog, layer_properties_draft,
    };
    use crate::workspace::FramePreview;

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 4;
    project.symbols[0].timeline.frame_count = 20;
    project.symbols[0].timeline.layers[0].keyframes = vec![Keyframe {
        elements: vec![element("a", rectangle(), 0.)],
        ..Default::default()
    }];
    let mut guide = project.symbols[0].timeline.layers[0].clone();
    guide.id = "guide-layer".into();
    guide.name = "Path Guide".into();
    guide.keyframes = vec![Keyframe::default()];
    guide.properties.role = LayerRole::Guide;
    let mut empty = project.symbols[0].timeline.layers[0].clone();
    empty.id = "empty-layer".into();
    empty.name = "Empty".into();
    empty.keyframes = vec![Keyframe::default()];
    project.symbols[0].timeline.layers.push(guide);
    project.symbols[0].timeline.layers.push(empty);
    project.validate().unwrap();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    // Open Layer properties and render one UI pass, then Cancel -> 0 Undo steps.
    editor.open_layer_properties(&ctx, 0);
    assert!(has_layer_properties_dialog(&ctx));
    assert!(editor.has_modal_dialog_in(&ctx));
    assert_eq!(
        layer_properties_draft(&ctx).unwrap().kind,
        LayerTypeChoice::Normal
    );
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        editor.layer_properties_dialog(ctx);
    });
    edit_layer_properties_draft(&ctx, |d| {
        d.name = "Discarded".into();
        d.visible = false;
    });
    editor.cancel_layer_properties(&ctx);
    assert!(!has_layer_properties_dialog(&ctx));
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());

    // Keeping the generated default must not create a stored override or an Undo step.
    editor.open_layer_properties(&ctx, 0);
    let default_outline = layer_properties_draft(&ctx).unwrap().outline_color;
    edit_layer_properties_draft(&ctx, |d| d.outline_color = default_outline);
    editor.confirm_layer_properties(&ctx).unwrap();
    assert!(!has_layer_properties_dialog(&ctx));
    assert_eq!(
        editor.symbol().timeline.layers[0].properties.outline_color,
        None
    );
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());
    editor.project.validate().unwrap();

    // The default depends on the generated layer ID, so a fixed palette colour can equal it.
    // Change one channel to guarantee a distinct override regardless of test order.
    let custom_outline = [
        default_outline.r().wrapping_add(1),
        default_outline.g(),
        default_outline.b(),
    ];

    // Edit layer 0: rename, hide, lock, link as Guided, set outline colour + outline mode + 200% height.
    editor.open_layer_properties(&ctx, 0);
    edit_layer_properties_draft(&ctx, |d| {
        d.name = "Hero".into();
        d.visible = false;
        d.locked = true;
        d.kind = LayerTypeChoice::Guided;
        d.outline_color =
            egui::Color32::from_rgb(custom_outline[0], custom_outline[1], custom_outline[2]);
        d.outline = true;
        d.height = LayerHeightChoice::Preview200;
    });
    editor.confirm_layer_properties(&ctx).unwrap();
    assert!(!has_layer_properties_dialog(&ctx));
    let l0 = &editor.symbol().timeline.layers[0];
    assert_eq!(l0.name, "Hero");
    assert!(!l0.visible);
    assert!(l0.locked);
    assert_eq!(l0.properties.role, LayerRole::Normal);
    assert_eq!(l0.properties.motion_guide.as_deref(), Some("guide-layer"));
    assert_eq!(l0.properties.outline_color, Some(custom_outline));
    assert!(l0.properties.outline);
    assert!(editor.project.format_version >= 6);
    assert_ne!(editor.workspace.timeline.preview, FramePreview::Off);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // Non-empty layer 0 cannot become a Folder; empty layer 2 converts to Folder and back cleanly.
    editor.open_layer_properties(&ctx, 0);
    edit_layer_properties_draft(&ctx, |d| d.kind = LayerTypeChoice::Folder);
    assert!(editor.confirm_layer_properties(&ctx).is_err());
    editor.cancel_layer_properties(&ctx);
    assert_eq!(editor.project, before);

    editor.open_layer_properties(&ctx, 2);
    edit_layer_properties_draft(&ctx, |d| d.kind = LayerTypeChoice::Folder);
    editor.confirm_layer_properties(&ctx).unwrap();
    assert_eq!(
        editor.symbol().timeline.layers[2].properties.role,
        LayerRole::Folder
    );
    assert!(editor.symbol().timeline.layers[2].keyframes.is_empty());
    editor.project.validate().unwrap();

    editor.open_layer_properties(&ctx, 2);
    edit_layer_properties_draft(&ctx, |d| d.kind = LayerTypeChoice::Normal);
    editor.confirm_layer_properties(&ctx).unwrap();
    assert_eq!(
        editor.symbol().timeline.layers[2].properties.role,
        LayerRole::Normal
    );
    assert_eq!(editor.symbol().timeline.layers[2].keyframes.len(), 1);
    editor.project.validate().unwrap();
    editor.undo();
    undo_restores(&mut editor, &before);

    // Mask + Masked role conversion in 1 Undo step each.
    editor.open_layer_properties(&ctx, 1);
    edit_layer_properties_draft(&ctx, |d| d.kind = LayerTypeChoice::Mask);
    editor.confirm_layer_properties(&ctx).unwrap();
    assert_eq!(
        editor.symbol().timeline.layers[1].properties.role,
        LayerRole::Mask
    );
    editor.project.validate().unwrap();

    let after_mask = editor.project.clone();
    editor.open_layer_properties(&ctx, 0);
    edit_layer_properties_draft(&ctx, |d| d.kind = LayerTypeChoice::Masked);
    editor.confirm_layer_properties(&ctx).unwrap();
    assert_eq!(
        editor.symbol().timeline.layers[0]
            .properties
            .mask
            .as_deref(),
        Some("guide-layer")
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &after_mask);
    undo_restores(&mut editor, &before);
}

#[test]
fn symbols_popover_filters_large_library_navigates_scenes_and_in_place_stack() {
    use crate::panels::symbols_popover::{PopoverTarget, is_symbols_popover_open, popover_state};

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let scene_1 = editor.project.root.clone();
    editor.new_scene();
    let scene_2 = editor.current_scene().to_owned();
    editor.switch_scene(&scene_1);

    let template = editor.project.symbols[0].clone();
    let folders = ["", "Characters/Hero", "UI/Buttons", "FX/Sparks"];
    for i in 0..320 {
        let mut sym = template.clone();
        sym.id = format!("sym_{i:03}");
        sym.name = format!("Asset_{i:03}");
        sym.folder = folders[i % folders.len()].into();
        sym.kind = match i % 3 {
            0 => SymbolKind::MovieClip,
            1 => SymbolKind::Graphic,
            _ => SymbolKind::Button,
        };
        sym.timeline.layers[0].id = format!("sym_layer_{i:03}");
        sym.timeline.layers[0].keyframes.truncate(1);
        editor.project.symbols.push(sym);
    }
    editor.project.validate().unwrap();

    editor.open_symbols_popover(&ctx, None);
    assert!(is_symbols_popover_open(&ctx));

    // Single-pass instant search across >300 symbols and multiple scenes.
    let started = std::time::Instant::now();
    editor.set_symbols_popover_query(&ctx, "asset_042");
    let model = editor.build_symbols_popover_model(&popover_state(&ctx));
    assert!(
        started.elapsed() < std::time::Duration::from_millis(50),
        "filtering 320 symbols took {:?}",
        started.elapsed()
    );
    assert_eq!(
        model.flat_targets(),
        vec![PopoverTarget::Symbol("sym_042".into())]
    );

    // Scene navigation closes the popover and switches the active scene.
    editor.activate_symbols_popover_target(&ctx, PopoverTarget::Scene(scene_2.clone()), false);
    assert!(!is_symbols_popover_open(&ctx));
    assert_eq!(editor.current_scene(), scene_2);
    assert_eq!(editor.editing, vec![scene_2.clone()]);

    // Enter (`in_place = false`) opens [current_scene, symbol] and records Recent.
    editor.open_symbols_popover(&ctx, None);
    editor.activate_symbols_popover_target(&ctx, PopoverTarget::Symbol("sym_001".into()), false);
    assert_eq!(editor.editing, vec![scene_2.clone(), "sym_001".into()]);
    assert_eq!(popover_state(&ctx).recent_symbols[0], "sym_001");

    // Option+Enter refuses to invent a placement when the library symbol is not on this frame.
    editor.open_symbols_popover(&ctx, None);
    editor.activate_symbols_popover_target(&ctx, PopoverTarget::Symbol("sym_005".into()), true);
    assert_eq!(editor.editing, vec![scene_2.clone(), "sym_001".into()]);
    assert!(editor.status.contains("visible instance"));

    // With several placements, an explicit selected instance is required and its
    // exact layer/element identity is recorded.
    editor.add_element(
        ElementKind::Instance {
            symbol_id: "sym_002".into(),
            playback: InstancePlayback::Independent,
        },
        10.,
        20.,
    );
    editor.add_element(
        ElementKind::Instance {
            symbol_id: "sym_002".into(),
            playback: InstancePlayback::Independent,
        },
        30.,
        40.,
    );
    let exact = editor.selection.single().unwrap().clone();
    editor.clear_selection();
    editor.activate_symbols_popover_target(&ctx, PopoverTarget::Symbol("sym_002".into()), true);
    assert_eq!(
        editor.editing,
        vec![scene_2.clone(), "sym_001".into()],
        "ambiguous placements must not pick the first instance"
    );
    assert!(editor.status.contains("several visible placements"));
    editor.set_selection(vec![exact.clone()]);
    editor.activate_symbols_popover_target(&ctx, PopoverTarget::Symbol("sym_002".into()), true);
    assert!(matches!(
        &editor.edit_session.levels[2].entry,
        crate::symbol_edit::SymbolEditEntry::InPlace { target, .. } if target == &exact
    ));

    // Concrete nested placements build >4 breadcrumb levels and exercise overflow rendering.
    for id in ["sym_003", "sym_004"] {
        editor.add_element(
            ElementKind::Instance {
                symbol_id: id.into(),
                playback: InstancePlayback::Independent,
            },
            5.,
            6.,
        );
        editor.activate_symbols_popover_target(&ctx, PopoverTarget::Symbol(id.into()), true);
    }
    assert_eq!(editor.editing.len(), 5);
    editor.open_symbols_popover(&ctx, None);
    let canvas = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(960.0, 640.0));
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            editor.stage_chrome(ui, canvas);
        });
        editor.symbols_popover(ctx, canvas);
    });
}

#[test]
fn test_scene_isolates_current_scene_timeline_and_exports_clean_bundle() {
    let mut editor = editor_with(vec![element("s1_only_box", rectangle(), 10.)], vec![]);
    let scene_1 = editor.project.root.clone();
    editor.symbol_mut().timeline.layers[0].keyframes.truncate(1);
    editor.symbol_mut().timeline.frame_count = 5;
    editor.symbol_mut().timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::JavaScript,
            source: "this.sceneOneSentinel = 111;".into(),
        },
    });

    // Shared library symbol instantiated in Scene 2.
    let mut shared = editor.project.symbols[0].clone();
    shared.id = "shared_mc".into();
    shared.name = "SharedClip".into();
    shared.timeline.frame_count = 3;
    shared.timeline.scripts.clear();
    shared.timeline.layers[0].id = "shared_layer".into();
    shared.timeline.layers[0].keyframes = vec![Keyframe {
        elements: vec![element("shared_shape", rectangle(), 0.)],
        ..Default::default()
    }];
    editor.project.symbols.push(shared);

    editor.new_scene();
    let scene_2 = editor.current_scene().to_owned();
    editor.symbol_mut().timeline.frame_count = 12;
    editor.symbol_mut().timeline.layers[0].keyframes = vec![Keyframe {
        elements: vec![
            element("s2_only_box", rectangle(), 40.),
            element(
                "s2_shared_inst",
                ElementKind::Instance {
                    symbol_id: "shared_mc".into(),
                    playback: InstancePlayback::Independent,
                },
                80.,
            ),
        ],
        ..Default::default()
    }];
    editor.symbol_mut().timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::JavaScript,
            source: "this.sceneTwoSentinel = 222;".into(),
        },
    });
    editor.project.validate().unwrap();
    let authored_before = editor.project.clone();

    let single = editor.test_scene_project();
    assert_eq!(single.root, scene_2);
    assert!(single.scenes.is_empty());
    assert!(
        single.symbol(&scene_1).is_none(),
        "other scene symbols must be stripped so export compiles and flattens only the active scene"
    );
    assert_eq!(single.symbol(&scene_2).unwrap().timeline.frame_count, 12);
    assert!(
        single.symbol("shared_mc").is_some(),
        "library symbols remain available to the tested scene"
    );
    single.validate().unwrap();
    assert_eq!(
        editor.project, authored_before,
        "test_scene_project never mutates the authored document"
    );

    // Verify full HTML5 export succeeds on the isolated single-scene project and contains only Scene 2.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let scratch = std::env::temp_dir().join(format!("neoflash-test-scene-{stamp}"));
    let runtime_dir = scratch.join("pkg");
    let out_dir = scratch.join("out");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::write(
        runtime_dir.join("neoflash_web.js"),
        "var NeoFlashWasm = function() {};",
    )
    .unwrap();
    std::fs::write(
        runtime_dir.join("neoflash_web_bg.wasm"),
        b"\0asm\x01\x00\x00\x00",
    )
    .unwrap();

    let index_html = neoflash_export::export_project(&single, &out_dir, &runtime_dir).unwrap();
    assert!(index_html.exists());
    let bundle_js = std::fs::read_to_string(out_dir.join("bundle.js")).unwrap();
    let _ = std::fs::remove_dir_all(&scratch);

    assert!(bundle_js.contains("s2_only_box"));
    assert!(bundle_js.contains("sceneTwoSentinel"));
    assert!(bundle_js.contains("shared_mc"));
    assert!(!bundle_js.contains("s1_only_box"));
    assert!(!bundle_js.contains("sceneOneSentinel"));
}

#[test]
fn edit_multiple_frames_selects_other_keyframe_only_objects_and_transforms_range_in_one_undo() {
    use crate::app::Tool;
    use crate::tests::{primary_button, rectangle_stage, stage_input_frame};

    let stage_drag =
        |editor: &mut Editor, ctx: &egui::Context, t: f64, from: egui::Pos2, to: egui::Pos2| {
            let mid = from.lerp(to, 0.5);
            stage_input_frame(
                editor,
                ctx,
                t,
                vec![egui::Event::PointerMoved(from), primary_button(from, true)],
            );
            stage_input_frame(editor, ctx, t + 0.02, vec![egui::Event::PointerMoved(mid)]);
            stage_input_frame(editor, ctx, t + 0.04, vec![egui::Event::PointerMoved(to)]);
            stage_input_frame(editor, ctx, t + 0.06, vec![primary_button(to, false)]);
            stage_input_frame(editor, ctx, t + 0.08, vec![]);
        };

    let rect_40x20 = || ElementKind::Rectangle {
        width: 40.,
        height: 20.,
        fill: [40, 120, 220, 255],
        stroke: [0, 0, 0, 0],
        stroke_width: 0.,
    };
    let placed = |id: &str, x: f64, y: f64| Element {
        id: id.into(),
        name: id.into(),
        transform: Transform {
            x,
            y,
            ..Transform::default()
        },
        kind: rect_40x20(),
        scripts: vec![],
        accessibility: None,
        ..Element::default()
    };

    let (mut editor, ctx, page) = rectangle_stage();
    {
        let timeline = &mut editor.symbol_mut().timeline;
        timeline.frame_count = 20;
        timeline.layers[0].keyframes = vec![
            Keyframe {
                frame: 0,
                elements: vec![placed("shared", 40., 40.)],
                ..Default::default()
            },
            Keyframe {
                frame: 4,
                elements: vec![placed("shared", 140., 40.)],
                ..Default::default()
            },
            Keyframe {
                frame: 8,
                elements: vec![placed("shared", 240., 40.), placed("only_on_8", 320., 120.)],
                ..Default::default()
            },
            Keyframe {
                frame: 16,
                elements: vec![placed("shared", 400., 40.)],
                ..Default::default()
            },
        ];
    }
    editor.project.validate().unwrap();
    editor.history = History::default();
    editor.frame = 0;
    editor.timeline_edit.edit_multiple = true;
    editor.onion_before = 0;
    editor.onion_after = 10; // Range 0..=10 includes keyframes 0, 4, 8 and excludes 16.
    editor.tool = Tool::Select;
    stage_input_frame(&mut editor, &ctx, 0.02, vec![]);

    let baseline = editor.project.clone();

    // 1. Click and drag "only_on_8" on stage while playhead is at frame 0 (where "only_on_8" does not exist).
    let pick_only_8 = page.min + egui::vec2(335., 130.);
    stage_drag(
        &mut editor,
        &ctx,
        0.1,
        pick_only_8,
        pick_only_8 + egui::vec2(25., -15.),
    );
    assert_eq!(
        editor.selection.single().map(|t| t.element.as_str()),
        Some("only_on_8")
    );
    assert_eq!(editor.selected_element().unwrap().id, "only_on_8");
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .len(),
        1,
        "editing an other-keyframe object must not duplicate it onto frame 0"
    );
    let moved_8 = editor.symbol().timeline.layers[0].keyframes[2]
        .elements
        .iter()
        .find(|e| e.id == "only_on_8")
        .unwrap();
    assert_eq!((moved_8.transform.x, moved_8.transform.y), (345., 105.));
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &baseline);

    // 2. Free Transform East-handle resize/scale across keyframes 0, 4, 8 in 1 Undo step (keyframe 16 untouched).
    editor.tool = Tool::Transform;
    let pick_shared = page.min + egui::vec2(55., 50.);
    stage_input_frame(
        &mut editor,
        &ctx,
        0.3,
        vec![
            egui::Event::PointerMoved(pick_shared),
            primary_button(pick_shared, true),
            primary_button(pick_shared, false),
        ],
    );
    stage_input_frame(&mut editor, &ctx, 0.32, vec![]);
    assert_eq!(
        editor.selection.single().map(|t| t.element.as_str()),
        Some("shared")
    );

    // East handle of (40..80, 40..60) is at (80, 50); drag to (120, 50) -> 2x horizontal size/scale.
    stage_drag(
        &mut editor,
        &ctx,
        0.4,
        page.min + egui::vec2(80., 50.),
        page.min + egui::vec2(120., 50.),
    );
    let kfs = &editor.symbol().timeline.layers[0].keyframes;
    let effective_width = |el: &Element| match &el.kind {
        ElementKind::Rectangle { width, .. } => width * el.transform.scale_x,
        other => panic!("unexpected element kind: {other:?}"),
    };
    assert!(
        (effective_width(&kfs[0].elements[0]) - 80.).abs() < 1e-4,
        "keyframe 0 width scaled to 80"
    );
    assert!(
        (effective_width(&kfs[1].elements[0]) - 80.).abs() < 1e-4,
        "keyframe 4 width scaled to 80"
    );
    assert!(
        (effective_width(&kfs[2].elements[0]) - 80.).abs() < 1e-4,
        "keyframe 8 width scaled to 80"
    );
    assert!(
        (effective_width(&kfs[3].elements[0]) - 40.).abs() < 1e-4,
        "keyframe 16 outside onion_range must stay untouched"
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &baseline);

    // 3. Free Transform outer-corner rotate across keyframes 0, 4, 8 in 1 Undo step.
    stage_input_frame(&mut editor, &ctx, 0.55, vec![]);
    stage_drag(
        &mut editor,
        &ctx,
        0.6,
        page.min + egui::vec2(88., 68.),
        page.min + egui::vec2(60., 88.),
    );
    let kfs = &editor.symbol().timeline.layers[0].keyframes;
    let rot_0 = kfs[0].elements[0].transform.rotation;
    assert!(
        rot_0.abs() > 5.,
        "expected non-trivial rotation, got {rot_0}"
    );
    assert!(
        (kfs[1].elements[0].transform.rotation - rot_0).abs() < 1e-4,
        "keyframe 4 receives the same rotation delta"
    );
    assert!(
        (kfs[2].elements[0].transform.rotation - rot_0).abs() < 1e-4,
        "keyframe 8 receives the same rotation delta"
    );
    assert_eq!(
        kfs[3].elements[0].transform.rotation, 0.,
        "keyframe 16 outside onion_range must not rotate"
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &baseline);

    // 4. Programmatic `scale_and_rotate_selected_in_edit_range` while parked on in-between frame 2
    // updates keyframes 0, 4, 8 without inserting a spurious keyframe at frame 2.
    editor.frame = 2;
    editor.onion_before = 2;
    editor.onion_after = 8; // Range 0..=10.
    editor.select_single_id("shared".into());
    editor.scale_and_rotate_selected_in_edit_range([1.5, 2.0], 30.0);
    let kfs = &editor.symbol().timeline.layers[0].keyframes;
    assert_eq!(
        kfs.iter().map(|k| k.frame).collect::<Vec<_>>(),
        vec![0, 4, 8, 16],
        "must not insert an in-between keyframe at frame 2"
    );
    for idx in [0, 1, 2] {
        let t = &kfs[idx].elements[0].transform;
        assert!((t.scale_x - 1.5).abs() < 1e-6);
        assert!((t.scale_y - 2.0).abs() < 1e-6);
        assert!((t.rotation - 30.0).abs() < 1e-6);
    }
    assert_eq!(kfs[3].elements[0].transform.scale_x, 1.0);
    assert_eq!(kfs[3].elements[0].transform.rotation, 0.0);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &baseline);
}

#[test]
fn edit_multiple_frames_dense_pointer_drag_respects_locked_hidden_cancel_and_undo() {
    use crate::app::Tool;
    use crate::selection::{Selection, SelectionTarget};
    use crate::tests::{primary_button, rectangle_stage, stage_input_frame};

    let (mut editor, ctx, page) = rectangle_stage();
    editor.stage_view.prefs.guides_snap = false;
    editor.stage_view.prefs.grid_snap = false;
    editor.stage_view.prefs.objects_snap = false;
    editor.stage_view.prefs.pixels_snap = false;

    let make_rect = |id: String, x: f64, y: f64| Element {
        id: id.clone(),
        name: id,
        transform: Transform {
            x,
            y,
            ..Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 20.,
            height: 20.,
            fill: [60, 140, 220, 255],
            stroke: [0; 4],
            stroke_width: 0.,
        },
        ..Element::default()
    };

    let dense_count = 1_500usize;
    let frame0_elems: Vec<Element> = (0..dense_count)
        .map(|i| make_rect(format!("dense-{i}"), 20.0, 20.0 + (i % 10) as f64))
        .collect();
    let frame3_elems: Vec<Element> = (0..dense_count)
        .map(|i| make_rect(format!("dense-{i}"), 120.0, 20.0 + (i % 10) as f64))
        .collect();

    let active_layer_id = editor.symbol().timeline.layers[0].id.clone();
    {
        let timeline = &mut editor.symbol_mut().timeline;
        timeline.frame_count = 10;
        timeline.layers[0].keyframes = vec![
            Keyframe {
                frame: 0,
                elements: frame0_elems,
                ..Default::default()
            },
            Keyframe {
                frame: 3,
                elements: frame3_elems,
                ..Default::default()
            },
        ];
        timeline.layers.push(Layer {
            id: "locked-layer".into(),
            name: "Locked".into(),
            visible: true,
            locked: true,
            properties: LayerProperties::default(),
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    elements: vec![make_rect("locked-el".into(), 20.0, 20.0)],
                    ..Default::default()
                },
                Keyframe {
                    frame: 3,
                    elements: vec![make_rect("locked-el".into(), 120.0, 20.0)],
                    ..Default::default()
                },
            ],
        });
        timeline.layers.push(Layer {
            id: "hidden-layer".into(),
            name: "Hidden".into(),
            visible: false,
            locked: false,
            properties: LayerProperties::default(),
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    elements: vec![make_rect("hidden-el".into(), 20.0, 20.0)],
                    ..Default::default()
                },
                Keyframe {
                    frame: 3,
                    elements: vec![make_rect("hidden-el".into(), 120.0, 20.0)],
                    ..Default::default()
                },
            ],
        });
    }
    editor.project.validate().unwrap();
    editor.history = History::default();
    editor.frame = 0;
    editor.timeline_edit.edit_multiple = true;
    editor.onion_before = 0;
    editor.onion_after = 5;
    editor.tool = Tool::Select;

    let targets: Vec<SelectionTarget> = (0..dense_count)
        .map(|i| SelectionTarget {
            layer: active_layer_id.clone(),
            element: format!("dense-{i}"),
        })
        .collect();
    editor.selection = Selection {
        symbol: editor.symbol_id().to_owned(),
        targets: targets.clone(),
    };
    stage_input_frame(&mut editor, &ctx, 0.01, vec![]);
    let baseline = editor.project.clone();

    // 1. Escape during active drag cancels both current-frame and other-keyframe edits.
    let from = page.min + egui::vec2(25.0, 25.0);
    let mid = from + egui::vec2(30.0, 10.0);
    stage_input_frame(
        &mut editor,
        &ctx,
        0.1,
        vec![egui::Event::PointerMoved(from), primary_button(from, true)],
    );
    stage_input_frame(
        &mut editor,
        &ctx,
        0.12,
        vec![egui::Event::PointerMoved(mid)],
    );
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[1].elements[dense_count - 1]
            .transform
            .x,
        150.0
    );
    editor.cancel_selection_gesture();
    stage_input_frame(&mut editor, &ctx, 0.16, vec![primary_button(mid, false)]);
    assert_eq!(editor.project, baseline);
    assert!(!editor.history.can_undo());

    // 2. Full drag updates all 1,500 placements on both keyframes in O(L + E), leaves locked/hidden untouched, and undoes in 1 step.
    editor.selection = Selection {
        symbol: editor.symbol_id().to_owned(),
        targets,
    };
    let to = from + egui::vec2(40.0, 15.0);
    stage_input_frame(
        &mut editor,
        &ctx,
        0.2,
        vec![egui::Event::PointerMoved(from), primary_button(from, true)],
    );
    stage_input_frame(&mut editor, &ctx, 0.22, vec![egui::Event::PointerMoved(to)]);
    stage_input_frame(&mut editor, &ctx, 0.24, vec![primary_button(to, false)]);
    stage_input_frame(&mut editor, &ctx, 0.26, vec![]);

    let layers = &editor.symbol().timeline.layers;
    assert_eq!(
        layers[0].keyframes[0].elements[dense_count - 1].transform.x,
        60.0
    );
    assert_eq!(
        layers[0].keyframes[1].elements[dense_count - 1].transform.x,
        160.0
    );
    assert_eq!(layers[1].keyframes[1].elements[0].transform.x, 120.0);
    assert_eq!(layers[2].keyframes[1].elements[0].transform.x, 120.0);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &baseline);
}

#[test]
fn multi_layer_paste_auto_creates_layers_and_shape_hints_swatches_bitmap_paste_and_sessions_work() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());

    // 1. Multi-layer frame copy & paste into a timeline with fewer destination layers auto-creates layers.
    editor.symbol_mut().timeline.layers.push(Layer {
        id: "layer-extra".into(),
        name: "Layer 2".into(),
        visible: true,
        locked: false,
        keyframes: vec![Keyframe::default()],
        properties: Default::default(),
    });
    assert_eq!(editor.symbol().timeline.layers.len(), 2);
    let l0 = editor.symbol().timeline.layers[0].id.clone();
    let l1 = editor.symbol().timeline.layers[1].id.clone();
    editor.select_frame_range(FrameRange {
        layers: vec![l1.clone(), l0.clone()],
        start: 0,
        end: 2,
    });
    assert!(editor.copy_frame_range(false));
    // Select the bottom row (`l0`) where only 1 destination layer exists from `first..`.
    let before_paste = editor.project.clone();
    editor.select_frame_range(FrameRange {
        layers: vec![l0.clone()],
        start: 3,
        end: 3,
    });
    editor.paste_frame_range();
    assert_eq!(
        editor.symbol().timeline.layers.len(),
        3,
        "missing destination layer should be auto-created"
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_paste);

    // 2. Shape hints (`add_shape_hint` / `remove_shape_hints`) on a shape tween span.
    let rect_el = |id: &str, x: f64, y: f64| Element {
        id: id.into(),
        transform: Transform {
            x,
            y,
            ..Default::default()
        },
        kind: ElementKind::Rectangle {
            width: 30.0,
            height: 20.0,
            fill: [255, 0, 0, 255],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Default::default()
    };
    editor.layer = 0;
    editor.frame = 0;
    editor.symbol_mut().timeline.frame_count = 10;
    editor.symbol_mut().timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Shape,
            elements: vec![rect_el("s1", 10.0, 10.0)],
            ..Default::default()
        },
        Keyframe {
            frame: 9,
            elements: vec![rect_el("s2", 80.0, 80.0)],
            ..Default::default()
        },
    ];
    editor.project.upgrade_format_for_features();
    editor.project.validate().unwrap();
    let before_hints = editor.project.clone();
    assert_eq!(editor.add_shape_hint(), Some('a'));
    assert_eq!(editor.add_shape_hint(), Some('b'));
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .shape_hints
            .len(),
        2
    );
    editor.project.validate().unwrap();
    assert!(editor.remove_shape_hints());
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .shape_hints
            .is_empty()
    );
    editor.project.validate().unwrap();
    editor.undo();
    editor.undo();
    editor.undo();
    assert_eq!(editor.project, before_hints);

    // 3. Document-level custom swatches (`add_active_swatch` / `delete_custom_swatch`).
    editor.fill = [12, 34, 56, 255];
    editor.add_active_swatch(&ctx);
    assert!(
        editor
            .project
            .custom_swatches()
            .contains(&[12, 34, 56, 255])
    );
    assert!(editor.document_swatch_colors().contains(&[12, 34, 56, 255]));
    editor.project.validate().unwrap();
    assert!(editor.delete_custom_swatch([12, 34, 56, 255]));
    assert!(
        !editor
            .project
            .custom_swatches()
            .contains(&[12, 34, 56, 255])
    );

    // 4. Bitmap paste (`paste_image_bytes` and `data:image/png;base64,...`).
    let mut png_buf = std::io::Cursor::new(Vec::new());
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 128, 255]));
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut png_buf, image::ImageFormat::Png)
        .unwrap();
    let png_bytes = png_buf.into_inner();
    let before_bmp = editor.project.clone();
    assert!(editor.paste_image_bytes(&ctx, &png_bytes, "image/png", true));
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_bmp);

    // 5. Variable-width pressure brush outline & timeline row virtualization range.
    let pts = vec![
        egui::pos2(0.0, 0.0),
        egui::pos2(20.0, 0.0),
        egui::pos2(40.0, 10.0),
    ];
    let outline = crate::authoring_tools::brush_outline_with_pressure(&pts, &[0.3, 0.8, 1.4], 12.0);
    assert!(outline.len() >= 6);
    let vis = crate::panels::timeline::visible_layer_row_range(100.0, 220.0, 0.0, 24.0, 50);
    assert!(vis.start >= 2 && vis.end <= 12);

    // 6. Named workspace presets and multi-document session tabs.
    assert!(editor.workspace.save_named_preset("My Studio"));
    assert!(editor.workspace.apply_named_preset("My Studio"));
    assert!(editor.workspace.delete_named_preset("My Studio"));
    assert_eq!(editor.session_count(), 1);
    let mut second = Project::blank();
    second.name = "Second Tab".into();
    let idx = editor.open_new_session_tab(&ctx, second, None);
    assert_eq!(idx, 1);
    assert_eq!(editor.session_count(), 2);
    assert_eq!(editor.project.name, "Second Tab");
    assert!(editor.switch_session_tab(&ctx, 0));
    assert_ne!(editor.project.name, "Second Tab");
    assert!(editor.close_session_tab(&ctx, 1));
    assert_eq!(editor.session_count(), 1);

    // 7. Group/multi-selection skew, gap closing modes, stroke-segment eraser mode, and external modification reload.
    editor.select_all();
    assert!(editor.skew_selection(&ctx, 15.0, 0.0));
    editor.project.validate().unwrap();
    for mode in [
        crate::authoring_tools::GapCloseMode::None,
        crate::authoring_tools::GapCloseMode::Small,
        crate::authoring_tools::GapCloseMode::Medium,
        crate::authoring_tools::GapCloseMode::Large,
    ] {
        editor.authoring_tools.gap_close = mode;
        assert!(editor.authoring_tools.gap_close.max_gap_px() >= 0.0);
    }
    editor.authoring_tools.eraser_mode = crate::authoring_tools::EraserMode::StrokeSegments;
    editor.sync_disk_mtime();
    assert!(!editor.check_external_modification());
    assert!(!editor.reload_external_modification(&ctx));
}

#[test]
fn layer_blend_mode_sync_timeline_first_frame_and_alt_drag_symbol_swap_with_undo() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());

    // 1. Layer blend mode via timeline command and via Filters panel when no object is selected.
    let before_blend = editor.project.clone();
    editor.clear_selection();
    assert_eq!(editor.layer_blend_mode(0), BlendMode::Normal);
    assert!(editor.set_layer_blend_mode(0, BlendMode::Multiply));
    assert_eq!(editor.layer_blend_mode(0), BlendMode::Multiply);
    assert_eq!(editor.project.format_version, 8);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_blend);

    editor.clear_selection();
    editor.set_selected_blend_mode(BlendMode::Screen);
    assert_eq!(editor.layer_blend_mode(0), BlendMode::Screen);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_blend);

    // 2. Layer timeline-sync (`sync_timeline`) toggle with Undo and format-8 validation.
    let before_sync = editor.project.clone();
    assert!(!editor.layer_sync_timeline(0));
    assert!(editor.set_layer_sync_timeline(0, true));
    assert!(editor.layer_sync_timeline(0));
    assert_eq!(editor.project.format_version, 8);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_sync);

    // 3. `set_selected_instance_first_frame` on a MovieClip and Graphic instance, plus AE-style
    // `swap_layer_or_selected_symbol` when the layer is selected (even with empty object selection).
    let make_mc_symbol = |id: &str, name: &str, frames: u32| Symbol {
        id: id.into(),
        name: name.into(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            frame_count: frames,
            layers: vec![Layer {
                id: format!("{id}-layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: format!("{id}-rect"),
                        transform: Transform::default(),
                        kind: ElementKind::Rectangle {
                            width: 30.0,
                            height: 30.0,
                            fill: [200, 100, 50, 255],
                            stroke: [0; 4],
                            stroke_width: 0.0,
                        },
                        ..Default::default()
                    }],
                    ..Default::default()
                }],
                properties: Default::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    };
    editor
        .project
        .symbols
        .push(make_mc_symbol("sym-a", "HeroA", 12));
    editor
        .project
        .symbols
        .push(make_mc_symbol("sym-b", "HeroB", 8));
    editor.symbol_mut().timeline.frame_count = 10;
    editor.symbol_mut().timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            tween: Some(Easing::Linear),
            elements: vec![Element {
                id: "hero-inst".into(),
                name: "hero".into(),
                transform: Transform {
                    x: 25.0,
                    y: 40.0,
                    ..Default::default()
                },
                blend_mode: BlendMode::Overlay,
                kind: ElementKind::Instance {
                    symbol_id: "sym-a".into(),
                    playback: InstancePlayback::Independent,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
        Keyframe {
            frame: 9,
            elements: vec![Element {
                id: "hero-inst".into(),
                name: "hero".into(),
                transform: Transform {
                    x: 125.0,
                    y: 40.0,
                    ..Default::default()
                },
                blend_mode: BlendMode::Overlay,
                kind: ElementKind::Instance {
                    symbol_id: "sym-a".into(),
                    playback: InstancePlayback::Independent,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
    ];
    editor.project.upgrade_format_for_features();
    editor.project.validate().unwrap();

    // Setting `First frame` to 7 (1-based) on the MovieClip instance switches playback to LoopFrom(6).
    let before_first = editor.project.clone();
    editor.frame = 0;
    editor.select_single_id("hero-inst".into());
    assert!(editor.set_selected_instance_first_frame(7));
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0].elements[0].kind,
        ElementKind::Instance {
            symbol_id: "sym-a".into(),
            playback: InstancePlayback::LoopFrom(6),
        }
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_first);

    // AE-style Alt-drag replacement on the selected layer (with no stage object selected) swaps
    // the instance symbol across all keyframes of that layer in one Undo step.
    let before_swap = editor.project.clone();
    editor.clear_selection();
    editor.layer = 0;
    editor.frame = 0;
    assert!(editor.can_swap_layer_symbol(0, "sym-b"));
    assert!(!editor.can_swap_layer_symbol(0, "sym-a"));
    assert!(editor.swap_layer_or_selected_symbol(0, "sym-b"));
    for kf in &editor.symbol().timeline.layers[0].keyframes {
        assert_eq!(
            kf.elements[0].kind,
            ElementKind::Instance {
                symbol_id: "sym-b".into(),
                playback: InstancePlayback::Independent,
            }
        );
        assert_eq!(kf.elements[0].name, "hero");
        assert_eq!(kf.elements[0].blend_mode, BlendMode::Overlay);
    }
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_swap);

    // Exporting the document or a Library symbol to Lottie JSON writes valid Bodymovin v5.7.14 JSON
    // without mutating the document or Undo history.
    let before_lottie = editor.project.clone();
    let dir = std::env::temp_dir().join(format!("neoflash-lottie-test-{}", std::process::id()));
    let movie_lottie = dir.join("scene.lottie.json");
    let sym_lottie = dir.join("sym-b.lottie.json");
    let movie_report = editor.export_lottie_to_path(&movie_lottie, None).unwrap();
    assert!(movie_report.bytes > 0);
    assert!(movie_report.layer_count >= 1);
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&movie_lottie).unwrap()).unwrap();
    assert_eq!(parsed["v"], neoflash_export::LOTTIE_VERSION);
    let sym_report = editor
        .export_lottie_to_path(&sym_lottie, Some("sym-b"))
        .unwrap();
    assert_eq!(sym_report.name, "HeroB");
    assert_eq!(sym_report.frame_count, 8);

    // Opening the R-043 `Export Lottie` modal preselects the symbol, disables background for symbol
    // exports, computes live compatibility estimates, and renders both the main dialog and the
    // compatibility notes modal without mutating the document or Undo history.
    editor.open_export_lottie(Some("sym-b"));
    let draft = editor.export_lottie.as_ref().unwrap();
    assert!(!draft.options.include_background);
    assert!(draft.preview_report.is_some());
    for theme in [neoflash_ui::Theme::Dark, neoflash_ui::Theme::Light] {
        neoflash_ui::theme::install(&ctx, theme);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            editor.export_lottie_modal(ctx);
        });
    }
    editor.export_lottie.as_mut().unwrap().show_notes_modal = true;
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        editor.export_lottie_modal(ctx);
    });
    editor.export_lottie = None;

    assert_eq!(editor.project, before_lottie);
    assert!(!editor.history.can_undo());
    let _ = std::fs::remove_dir_all(&dir);

    // R-040 & R-042 in `Layer properties`: editing `blend_mode` and `sync_timeline` in the draft
    // and confirming commits both in one `"Layer properties"` Undo step; inherited folder blend
    // mode is formatted as `"Blending: Inherited (<mode>)"`.
    let before_dialog = editor.project.clone();
    editor.open_layer_properties(&ctx, 0);
    crate::panels::layer_properties::edit_layer_properties_draft(&ctx, |draft| {
        draft.blend_mode = BlendMode::Screen;
        draft.sync_timeline = true;
    });
    editor.confirm_layer_properties(&ctx).unwrap();
    assert_eq!(editor.layer_blend_mode(0), BlendMode::Screen);
    assert!(editor.layer_sync_timeline(0));
    assert_eq!(
        crate::layer_controls::layer_blending_select_label(
            BlendMode::Normal,
            Some(BlendMode::Multiply)
        ),
        "Blending: Inherited (Multiply)"
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_dialog);

    // R-045 Layer Solo: transient view state filters Stage evaluation to soloed layers (and
    // propagates folder solo to children) without mutating `project`, `layer.visible`, or Undo.
    editor.symbol_mut().timeline.layers.push(Layer {
        id: "bg-layer".into(),
        name: "Background".into(),
        visible: true,
        locked: false,
        properties: Default::default(),
        keyframes: vec![Keyframe {
            frame: 0,
            elements: vec![Element {
                id: "bg-rect".into(),
                name: "bg".into(),
                kind: ElementKind::Rectangle {
                    width: 80.0,
                    height: 80.0,
                    fill: [10, 20, 30, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Default::default()
            }],
            ..Default::default()
        }],
    });
    editor.history = History::new(150);
    let before_solo = editor.project.clone();

    // If an object on a layer had an element-level blend mode override, setting the layer's
    // blend mode from the Timeline clears the element override so the layer mode takes effect.
    editor.select_single_id("bg-rect".into());
    assert!(editor.set_selected_blend_mode(BlendMode::Difference));
    assert_eq!(
        editor.symbol().timeline.layers[1].keyframes[0].elements[0].blend_mode,
        BlendMode::Difference
    );
    assert!(editor.set_layer_blend_mode(1, BlendMode::Overlay));
    assert_eq!(editor.layer_blend_mode(1), BlendMode::Overlay);
    assert_eq!(
        editor.symbol().timeline.layers[1].keyframes[0].elements[0].blend_mode,
        BlendMode::Normal
    );
    assert!(editor.current_authored_scene(true).has_blend_modes());
    editor.project.validate().unwrap();
    editor.undo();
    editor.undo();
    editor.clear_selection();
    editor.history = History::new(150);
    assert_eq!(editor.project, before_solo);

    assert!(!editor.has_any_solo_layers());
    assert_eq!(editor.current_authored_scene(true).draws.len(), 2);

    // Click solo on layer 0: only layer 0 renders on Stage; layer 1's `visible` flag stays true.
    assert!(editor.toggle_layer_solo(0, false));
    assert!(editor.has_any_solo_layers());
    assert!(editor.is_layer_effectively_soloed(0));
    assert!(!editor.is_layer_effectively_soloed(1));
    assert!(editor.symbol().timeline.layers[1].visible);
    let solo_scene = editor.current_authored_scene(true);
    assert_eq!(solo_scene.draws.len(), 1);
    assert_eq!(
        solo_scene.draws[0]
            .item
            .instance_path
            .first()
            .map(String::as_str),
        Some("hero-inst")
    );

    // Click solo on layer 1 too: both layers are now soloed.
    assert!(editor.toggle_layer_solo(1, false));
    assert!(editor.is_layer_effectively_soloed(0));
    assert!(editor.is_layer_effectively_soloed(1));
    assert_eq!(editor.current_authored_scene(true).draws.len(), 2);

    // ⌥-click solo on layer 1: exclusively solos layer 1; ⌥-clicking layer 1 again clears solo.
    assert!(editor.toggle_layer_solo(1, true));
    assert!(!editor.is_layer_effectively_soloed(0));
    assert!(editor.is_layer_effectively_soloed(1));
    assert!(editor.toggle_layer_solo(1, true));
    assert!(!editor.has_any_solo_layers());
    assert_eq!(editor.project, before_solo);
    assert!(!editor.history.can_undo());

    // Timeline UI renders the R-040 `Mode` cell and R-045 `Solo` toggle + header clear button.
    ctx.enable_accesskit();
    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        },
        |ctx| editor.timeline(ctx),
    );
    let labels: Vec<String> = out
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .filter_map(|(_, node)| node.label().map(str::to_owned))
        .collect();
    assert!(
        labels.iter().any(|l| l == "Clear solo on all layers"),
        "{labels:?}"
    );
    assert!(labels.iter().any(|l| l == "Solo layer"), "{labels:?}");
    assert!(
        labels.iter().any(|l| l == "Blend mode: Normal"),
        "{labels:?}"
    );
}

#[test]
fn mask_context_command_links_displayed_lower_sibling_and_roundtrips_with_one_undo() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 4;
    let original = project.symbols[0].timeline.layers[0].clone();
    let mut layers = Vec::new();
    for id in ["outside", "inside-bottom", "inside-top", "folder"] {
        let mut layer = original.clone();
        layer.id = id.into();
        layer.name = id.into();
        layer.keyframes[0].elements = vec![element(&format!("{id}-art"), rectangle(), 0.)];
        if id.starts_with("inside") {
            layer.properties.parent = Some("folder".into());
        }
        if id == "folder" {
            layer.properties.role = LayerRole::Folder;
            layer.keyframes.clear();
        }
        layers.push(layer);
    }
    project.symbols[0].timeline.layers = layers;
    project.validate().unwrap();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    editor.set_layer_role(2, LayerRole::Mask);
    let layers = &editor.symbol().timeline.layers;
    assert_eq!(layers[1].properties.mask.as_deref(), Some("inside-top"));
    assert!(
        layers[0].properties.mask.is_none(),
        "mask stays within its folder"
    );
    assert_eq!(
        crate::layer_controls::visible_layer_indices(&editor.symbol().timeline),
        [3, 2, 1, 0]
    );
    editor.project.validate().unwrap();
    let reopened = Project::from_json(&editor.project.to_json().unwrap()).unwrap();
    reopened.validate().unwrap();
    assert_eq!(reopened, editor.project);
    undo_restores(&mut editor, &before);
    assert!(!editor.history.can_undo());
    editor.set_layer_role(2, LayerRole::Mask);
    editor.project.format_version = 9;
    editor.symbol_mut().timeline.layers[2].properties.mask_mode = MaskMode::Alpha;
    editor.history = History::new(150);
    let alpha_before = editor.project.clone();
    editor.set_layer_role(2, LayerRole::Normal);
    assert_eq!(
        editor.symbol().timeline.layers[2].properties.mask_mode,
        MaskMode::Geometry
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &alpha_before);
    use crate::panels::layer_properties::{LayerTypeChoice, edit_layer_properties_draft};
    editor.open_layer_properties(&ctx, 2);
    edit_layer_properties_draft(&ctx, |draft| draft.kind = LayerTypeChoice::Normal);
    editor.confirm_layer_properties(&ctx).unwrap();
    assert_eq!(
        editor.symbol().timeline.layers[2].properties.mask_mode,
        MaskMode::Geometry
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &alpha_before);
    editor.project = before.clone();
    editor.history = History::new(150);
    // The bottom child has no eligible sibling below in its folder; unrelated root artwork stays free.
    editor.set_layer_role(1, LayerRole::Mask);
    assert!(
        editor
            .symbol()
            .timeline
            .layers
            .iter()
            .all(|l| l.properties.mask.is_none())
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}

#[test]
fn solo_hidden_layers_are_excluded_from_selection_and_edits_and_reconciled_on_toggle() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let mut l0 = project.symbols[0].timeline.layers[0].clone();
    l0.id = "l0".into();
    l0.name = "Bottom".into();
    l0.keyframes[0].elements = vec![element("bottom-box", rectangle(), 0.)];
    let mut l1 = l0.clone();
    l1.id = "l1".into();
    l1.name = "Top".into();
    l1.keyframes[0].elements = vec![element("top-box", rectangle(), 80.)];
    project.symbols[0].timeline.layers = vec![l0, l1];
    project.validate().unwrap();
    let before = project.clone();

    let mut editor = Editor::from_project(&ctx, project);
    editor.select_all();
    assert_eq!(editor.selection.targets.len(), 2);

    // Toggling Solo on the top layer immediately drops the non-soloed bottom layer from selection.
    editor.toggle_layer_solo(1, false);
    assert_eq!(editor.selection.targets.len(), 1);
    assert_eq!(editor.selection.targets[0].element, "top-box");

    // Select All while Solo is active selects only solo-visible artwork.
    editor.clear_selection();
    editor.select_all();
    assert_eq!(editor.selection.targets.len(), 1);
    assert_eq!(editor.selection.targets[0].element, "top-box");

    // Deleting selection while Solo is active removes only the solo-visible top-box; bottom-box survives.
    editor.delete_selected();
    editor.clear_all_solo_layers();
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .len(),
        1
    );
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0].elements[0].id,
        "bottom-box"
    );
    assert!(
        editor.symbol().timeline.layers[1].keyframes[0]
            .elements
            .is_empty()
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}

#[test]
fn mask_luminance_and_invert_modes_and_compact_row_height_roundtrip_with_single_undo() {
    use crate::panels::layer_properties::{
        LayerHeightChoice, LayerTypeChoice, edit_layer_properties_draft,
    };
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let mut content = project.symbols[0].timeline.layers[0].clone();
    content.id = "content".into();
    content.name = "Content".into();
    content.keyframes[0].elements = vec![element("box", rectangle(), 0.)];
    let mut mask = content.clone();
    mask.id = "mask".into();
    mask.name = "Mask".into();
    mask.keyframes[0].elements = vec![element("mask-shape", rectangle(), 0.)];
    project.symbols[0].timeline.layers = vec![content, mask];
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    editor.set_layer_role(1, LayerRole::Mask);
    let after_role = editor.project.clone();

    editor.set_layer_mask_mode(1, MaskMode::Luminance);
    assert_eq!(
        editor.symbol().timeline.layers[1].properties.mask_mode,
        MaskMode::Luminance
    );
    assert_eq!(editor.project.format_version, 9);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &after_role);

    editor.set_layer_mask_invert(1, true);
    assert!(editor.symbol().timeline.layers[1].properties.mask_invert);
    assert_eq!(editor.project.format_version, 9);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &after_role);

    // Layer properties modal edits mask_mode, mask_invert and Compact layer height in one Undo step.
    editor.open_layer_properties(&ctx, 1);
    edit_layer_properties_draft(&ctx, |d| {
        d.kind = LayerTypeChoice::Mask;
        d.mask_mode = MaskMode::Luminance;
        d.mask_invert = true;
        d.height = LayerHeightChoice::Compact;
    });
    editor.confirm_layer_properties(&ctx).unwrap();
    let l1 = &editor.symbol().timeline.layers[1];
    assert_eq!(l1.properties.mask_mode, MaskMode::Luminance);
    assert!(l1.properties.mask_invert);
    assert!(editor.workspace.timeline.compact_rows);
    assert_eq!(
        editor.workspace.timeline.row_height(),
        crate::workspace::TimelineView::LAYER_ROW_COMPACT
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &after_role);

    // Inline mask row icons fit strictly inside the 64 pt Mode column (even on the shortest Compact rows)
    // without overlapping the Visibility eye toggle, and respond to real pointer clicks.
    use crate::tests::primary_button;
    ctx.enable_accesskit();
    editor.workspace.timeline.compact_rows = true;
    editor.workspace.timeline.preview = crate::workspace::FramePreview::Off;
    assert_eq!(
        editor.workspace.timeline.row_height(),
        neoflash_ui::metrics::LAYER_ROW_COMPACT
    );
    let mut time = 0.0;
    let mut render_tl = |editor: &mut Editor, events: Vec<egui::Event>| {
        time += 0.1;
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 480.0),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| editor.timeline(ctx),
        )
    };
    let find_rect = |out: &egui::FullOutput, label: &str| -> egui::Rect {
        let (_, node) = out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| node.label() == Some(label))
            .unwrap_or_else(|| panic!("expected node {label:?}"));
        let b = node.bounds().expect("bounds");
        egui::Rect::from_min_max(
            egui::pos2(b.x0 as f32, b.y0 as f32),
            egui::pos2(b.x1 as f32, b.y1 as f32),
        )
    };
    let out = render_tl(&mut editor, vec![]);
    let chan_rect = find_rect(&out, "Mask channel: Geometry");
    let inv_rect = find_rect(&out, "Invert mask");
    assert!(
        chan_rect.height() <= 16.0 && inv_rect.height() <= 16.0,
        "Compact 16 pt row must clamp inline mask icon height: chan={chan_rect:?}, inv={inv_rect:?}"
    );
    assert!(
        inv_rect.right() - chan_rect.left() <= 64.0 + 1e-3,
        "2 inline mask icons must fit strictly within the 64 pt Mode cell: chan={chan_rect:?}, inv={inv_rect:?}"
    );
    assert!(
        !out.shapes
            .iter()
            .any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == "Geo")),
        "R-049 drops the three-letter Geo/Alpha/Luma text label"
    );

    let click_pos =
        |editor: &mut Editor,
         render_tl: &mut dyn FnMut(&mut Editor, Vec<egui::Event>) -> egui::FullOutput,
         at: egui::Pos2| {
            render_tl(
                editor,
                vec![egui::Event::PointerMoved(at), primary_button(at, true)],
            );
            render_tl(editor, vec![primary_button(at, false)]);
            render_tl(editor, vec![])
        };
    // Click channel icon: Geometry -> Alpha -> Luminance -> Geometry.
    let chan_center = chan_rect.center();
    click_pos(&mut editor, &mut render_tl, chan_center);
    assert_eq!(
        editor.symbol().timeline.layers[1].properties.mask_mode,
        MaskMode::Alpha
    );
    click_pos(&mut editor, &mut render_tl, chan_center);
    assert_eq!(
        editor.symbol().timeline.layers[1].properties.mask_mode,
        MaskMode::Luminance
    );
    click_pos(&mut editor, &mut render_tl, chan_center);
    assert_eq!(
        editor.symbol().timeline.layers[1].properties.mask_mode,
        MaskMode::Geometry
    );
    // Click invert icon: false -> true.
    let inv_center = inv_rect.center();
    click_pos(&mut editor, &mut render_tl, inv_center);
    assert!(editor.symbol().timeline.layers[1].properties.mask_invert);
    editor.project.validate().unwrap();
}

#[test]
fn multi_row_layer_selection_and_drag_reparent_into_folders_commit_in_one_undo_step() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let mut l0 = project.symbols[0].timeline.layers[0].clone();
    l0.id = "l0".into();
    l0.name = "L0".into();
    l0.keyframes[0].elements = vec![element("e0", rectangle(), 0.)];
    let mut l1 = l0.clone();
    l1.id = "l1".into();
    l1.name = "L1".into();
    l1.keyframes[0].elements = vec![element("e1", rectangle(), 20.)];
    let mut folder = l0.clone();
    folder.id = "folder".into();
    folder.name = "Folder".into();
    folder.properties.role = LayerRole::Folder;
    folder.properties.collapsed = true;
    folder.keyframes.clear();
    project.symbols[0].timeline.layers = vec![l0, l1, folder];
    project.format_version = 4;
    project.validate().unwrap();
    let before = project.clone();

    let mut editor = Editor::from_project(&ctx, project);
    editor.select_layer_row(0, false, false);
    editor.select_layer_row(1, false, true);
    assert_eq!(editor.selected_layer_indices(), vec![0, 1]);
    assert!(editor.is_layer_row_selected(0));
    assert!(editor.is_layer_row_selected(1));

    // Batch visibility toggle on selected rows -> 1 Undo step.
    editor.toggle_selected_layers_visibility(0);
    assert!(!editor.symbol().timeline.layers[0].visible);
    assert!(!editor.symbol().timeline.layers[1].visible);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // Batch blend mode change on selected rows -> 1 Undo step.
    assert!(editor.set_layer_blend_mode(1, BlendMode::Multiply));
    assert_eq!(
        editor.symbol().timeline.layers[0].properties.blend_mode,
        BlendMode::Multiply
    );
    assert_eq!(
        editor.symbol().timeline.layers[1].properties.blend_mode,
        BlendMode::Multiply
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // Drag-reparent selected layers into `folder` -> uncollapses folder and reparents both in 1 Undo step.
    editor.reparent_timeline_layer_to_folder("l1", Some("folder"));
    let layers = &editor.symbol().timeline.layers;
    assert_eq!(layers[0].properties.parent.as_deref(), Some("folder"));
    assert_eq!(layers[1].properties.parent.as_deref(), Some("folder"));
    assert!(!layers[2].properties.collapsed);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // Drop single layer into folder via visual drop -> 1 Undo step.
    editor.select_layer_row(0, false, false);
    editor.drop_timeline_layer_visual("l0", Some("l1"), Some(Some("folder")));
    let l0_after = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .find(|l| l.id == "l0")
        .unwrap();
    assert_eq!(l0_after.properties.parent.as_deref(), Some("folder"));
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // Multi-selected boundary drop moves AND reparents all selected rows together in 1 Undo step.
    editor.select_layer_row(0, false, false);
    editor.select_layer_row(1, false, true);
    editor.drop_timeline_layer_visual("l0", None, Some(Some("folder")));
    for id in ["l0", "l1"] {
        let layer = editor
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|l| l.id == id)
            .unwrap();
        assert_eq!(
            layer.properties.parent.as_deref(),
            Some("folder"),
            "{id} should be reparented into folder"
        );
    }
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}

#[test]
fn t100_library_lifecycle_movie_explorer_and_smart_rename() {
    use crate::panels::find_replace::{
        CaseTransform, CollisionPolicy, RenameNamespace, RenameScope, SmartRenameOptions,
    };

    let mut project = Project::blank();
    project.symbols.push(Symbol {
        id: "unused-sym".into(),
        name: "UnusedHero".into(),
        folder: String::new(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![Layer {
                id: "ul".into(),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    project.symbols.push(Symbol {
        id: "used-sym".into(),
        name: "UsedBadge".into(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![Layer {
                id: "bl".into(),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "inst-1".into(),
            name: "hero_btn_old".into(),
            transform: Transform::default(),
            kind: ElementKind::Instance {
                symbol_id: "used-sym".into(),
                playback: InstancePlayback::Independent,
            },
            ..Element::default()
        });

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    let (unused_syms, _) = editor.select_unused_library_items();
    assert_eq!(unused_syms, vec!["unused-sym".to_owned()]);
    let (removed_syms, _) = editor.delete_unused_library_items();
    assert_eq!(removed_syms, 1);
    assert!(editor.project.symbol("unused-sym").is_none());
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // Movie Explorer actions: select instances on current frame & copy all text.
    assert_eq!(
        editor.select_symbol_instances_on_current_frame("used-sym"),
        1
    );
    assert!(!editor.copy_all_movie_explorer_text().is_empty());

    // Bulk Library folder move & symbol kind change.
    assert_eq!(
        editor.bulk_move_library_symbols(&["used-sym".into()], "Actors"),
        Ok(1)
    );
    assert_eq!(
        editor.bulk_set_symbol_kind(&["used-sym".into()], SymbolKind::Graphic),
        Ok(1)
    );
    editor.undo();
    undo_restores(&mut editor, &before);

    // Smart Rename 2.0 with regex capture groups and case transform.
    let opts = SmartRenameOptions {
        scope: RenameScope::ActiveSymbol,
        namespace: RenameNamespace::InstanceName,
        find: "^([a-z]+)_([a-z]+)_old$".into(),
        replace_template: "$1_$2_{n:02}".into(),
        regex: true,
        match_case: true,
        case_transform: CaseTransform::CamelCase,
        collision_policy: CollisionPolicy::AutoNumber,
        start_number: 1,
        step_number: 1,
    };
    let preview = editor.preview_smart_rename(&opts);
    assert_eq!(preview.renamed_count, 1);
    assert_eq!(preview.preview[0].after, "heroBtn01");

    let report = editor.apply_smart_rename(&opts);
    assert_eq!(report.renamed_count, 1);
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0].elements[0].name,
        "heroBtn01"
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}

#[test]
fn t103_history_command_steps_and_saved_command_replay() {
    use neoflash_core::AuthoringCommandStep;

    let mut project = Project::blank();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "box-1".into(),
            name: "Box".into(),
            transform: Transform::default(),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 30.0,
                fill: [200, 100, 50, 255],
                stroke: [0, 0, 0, 255],
                stroke_width: 1.0,
            },
            ..Element::default()
        });
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    editor.select_single_id("box-1".into());

    let applied = editor
        .execute_command_steps(
            "Move and tint",
            &[
                AuthoringCommandStep::Translate { dx: 15.0, dy: -5.0 },
                AuthoringCommandStep::SetAlpha { alpha: 0.5 },
            ],
        )
        .expect("execute steps");
    assert_eq!(applied, 2);
    let el = &editor.symbol().timeline.layers[0].keyframes[0].elements[0];
    assert!((el.transform.x - 15.0).abs() < 1e-6);
    assert!((el.transform.y - -5.0).abs() < 1e-6);
    assert!((el.transform.alpha - 0.5).abs() < 1e-6);

    let json = editor.copy_history_steps_json(&[0]).expect("step json");
    let saved = neoflash_core::SavedCommand::from_json(&json).expect("round-trip saved command");
    editor.run_saved_command(&saved).expect("run saved command");
    editor.repeat_last_command().expect("repeat last command");
    editor.project.validate().unwrap();
    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn history_selection_mutations_apply_to_every_selected_layer() {
    use crate::selection::SelectionTarget;
    use neoflash_core::AuthoringCommandStep;

    let mut project = Project::blank();
    let first_layer = project.symbols[0].timeline.layers[0].id.clone();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "first".into(),
            name: "First".into(),
            kind: ElementKind::Rectangle {
                width: 20.0,
                height: 20.0,
                fill: [255, 0, 0, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    let mut second = project.symbols[0].timeline.layers[0].clone();
    second.id = "second-layer".into();
    second.name = "Second".into();
    second.keyframes[0].elements[0].id = "second".into();
    second.keyframes[0].elements[0].name = "Second".into();
    project.symbols[0].timeline.layers.push(second);
    let before = project.clone();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let original_targets = vec![
        SelectionTarget {
            layer: first_layer,
            element: "first".into(),
        },
        SelectionTarget {
            layer: "second-layer".into(),
            element: "second".into(),
        },
    ];
    editor.set_selection(original_targets.clone());
    let applied = editor
        .execute_command_steps(
            "Duplicate both layers",
            &[AuthoringCommandStep::DuplicateSelection {
                offset_x: 4.0,
                offset_y: 6.0,
            }],
        )
        .expect("duplicate both layers");
    assert_eq!(applied, 2);
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .len(),
        2
    );
    assert_eq!(
        editor.symbol().timeline.layers[1].keyframes[0]
            .elements
            .len(),
        2
    );
    assert_eq!(editor.selection.targets.len(), 2);
    assert!(
        editor
            .selection
            .targets
            .iter()
            .all(|target| target.element != "first" && target.element != "second")
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before);

    editor.set_selection(original_targets);
    let applied = editor
        .execute_command_steps(
            "Delete both layers",
            &[AuthoringCommandStep::DeleteSelection],
        )
        .expect("delete both layers");
    assert_eq!(applied, 2);
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .is_empty()
    );
    assert!(
        editor.symbol().timeline.layers[1].keyframes[0]
            .elements
            .is_empty()
    );
    assert!(editor.selection.is_empty());
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before);
}

#[test]
fn history_replay_rejects_cross_layer_duplicate_ids_atomically() {
    use crate::selection::SelectionTarget;
    use neoflash_core::AuthoringCommandStep;

    let mut project = Project::blank();
    let first_layer = project.symbols[0].timeline.layers[0].id.clone();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "duplicate-import-id".into(),
            kind: ElementKind::Rectangle {
                width: 10.0,
                height: 10.0,
                fill: [255; 4],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    let mut unselected = project.symbols[0].timeline.layers[0].clone();
    unselected.id = "unselected-layer".into();
    unselected.name = "Imported duplicate ID".into();
    project.symbols[0].timeline.layers.push(unselected);
    assert!(
        project.validate().is_err(),
        "fixture must model corrupt import data"
    );

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project.clone());
    editor.set_selection(vec![SelectionTarget {
        layer: first_layer,
        element: "duplicate-import-id".into(),
    }]);
    assert!(
        editor
            .execute_command_steps(
                "Move selected layer only",
                &[AuthoringCommandStep::Translate { dx: 5.0, dy: 0.0 }],
            )
            .is_err()
    );
    assert_eq!(editor.project, project, "failed replay must be atomic");
    assert!(!editor.history.can_undo());
}

#[test]
fn t104_t105_curve_split_planar_bucket_brush_modes_and_variable_width() {
    use neoflash_core::{
        BrushPaintMode, StrokeProfilePreset, StrokeWidthProfile, apply_brush_stroke_with_mode,
        expand_variable_width_stroke, paint_bucket_planar_face, split_bezier_path_with_segments,
    };

    let curve = vec![
        PathCommand::MoveTo { x: 0.0, y: 0.0 },
        PathCommand::CubicTo {
            cx1: 30.0,
            cy1: 60.0,
            cx2: 70.0,
            cy2: 60.0,
            x: 100.0,
            y: 0.0,
        },
    ];
    let pieces = split_bezier_path_with_segments(&curve, &[([50.0, -20.0], [50.0, 80.0])]);
    assert_eq!(pieces.len(), 2);
    assert!(
        pieces[0]
            .iter()
            .any(|c| matches!(c, PathCommand::CubicTo { .. }))
    );

    let tapered = expand_variable_width_stroke(
        &curve,
        6.0,
        &StrokeWidthProfile::from_preset(StrokeProfilePreset::TaperBoth),
    );
    assert!(tapered.len() >= 4);

    // Planar Paint Bucket enclosed by 4 separate stroke lines.
    let mk_line = |id: &str, x0: f64, y0: f64, x1: f64, y1: f64| Element {
        id: id.into(),
        name: String::new(),
        transform: Transform::default(),
        merge: true,
        kind: ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: x0, y: y0 },
                PathCommand::LineTo { x: x1, y: y1 },
            ],
            fill_rule: FillRule::NonZero,
            fill: [0, 0, 0, 0],
            stroke: [0, 0, 0, 255],
            stroke_width: 2.0,
        },
        ..Element::default()
    };
    let lines = vec![
        mk_line("s1", 0.0, 0.0, 50.0, 0.0),
        mk_line("s2", 50.0, 0.0, 50.0, 50.0),
        mk_line("s3", 50.0, 50.0, 0.0, 50.0),
        mk_line("s4", 0.0, 50.0, 0.0, 0.0),
    ];
    let face = paint_bucket_planar_face(&lines, [25.0, 25.0], 2.0)
        .expect("bounded planar bucket")
        .expect("planar bucket face");
    assert!(face.len() >= 4);

    // Brush PaintBehind inserts behind existing elements.
    let mut els = vec![lines[0].clone()];
    let brush_el = Element {
        id: "b1".into(),
        name: String::new(),
        transform: Transform::default(),
        merge: true,
        kind: ElementKind::Rectangle {
            width: 20.0,
            height: 20.0,
            fill: [255, 0, 0, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        ..Element::default()
    };
    assert!(
        !apply_brush_stroke_with_mode(&mut els, brush_el, BrushPaintMode::PaintBehind, &[], None)
            .is_empty()
    );
    assert_eq!(els[0].id, "b1");
}

#[test]
fn t106_t107_rich_text_html_outlines_bitmap_properties_and_scale9() {
    use neoflash_core::{AuthoredTextFieldOptions, BitmapCompression, TextFormatPatch};

    let mut project = Project::blank();
    project.format_version = 3;
    let png_bytes: [u8; 68] = [
        0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, b'I', b'H', b'D',
        b'R', 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0B, b'I', b'D', b'A', b'T', 0x78, 0x9C, 0x63, 0x60,
        0x00, 0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0xE2, 0x26, 0x05, 0x9B, 0x00, 0x00, 0x00, 0x00,
        b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
    ];
    project.resources.push(
        ResourceUnit::from_bytes("bmp-1", "hero.png", "image/png", &png_bytes).expect("png unit"),
    );
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "tb-1".into(),
            name: String::new(),
            transform: Transform::default(),
            kind: ElementKind::TextBox {
                text: "Hello World".into(),
                width: 160.0,
                height: 40.0,
                format: TextFormat::default(),
                multiline: true,
                word_wrap: true,
            },
            ..Element::default()
        });

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    editor.select_single_id("tb-1".into());

    editor
        .set_selected_text_html("<b>Hello</b> <i>World</i>")
        .expect("set html");
    let html_out = editor.selected_text_to_html().expect("html out");
    assert!(html_out.contains("<b>Hello</b>"));

    editor
        .set_selected_text_field_options(AuthoredTextFieldOptions {
            max_chars: 32,
            border: true,
            ..AuthoredTextFieldOptions::default()
        })
        .expect("field options");

    editor
        .apply_selected_text_format_range(
            0,
            5,
            TextFormatPatch {
                size: Some(32.0),
                color: Some(0xff0000),
                underline: Some(true),
                ..TextFormatPatch::default()
            },
        )
        .expect("format range");

    let cmds = editor
        .convert_selected_text_to_outlines()
        .expect("convert to outlines");
    assert!(cmds > 0);
    let outlined: Vec<_> = editor
        .sampled_targets()
        .into_iter()
        .map(|(_, element)| element)
        .collect();
    assert_eq!(
        outlined
            .iter()
            .filter_map(|element| match &element.kind {
                ElementKind::Path { commands, .. } => Some(commands.len()),
                _ => None,
            })
            .sum::<usize>(),
        cmds
    );
    assert!(
        outlined.iter().all(|element| matches!(
            &element.kind,
            ElementKind::Path { commands, .. }
                if commands.iter().any(|command| matches!(
                    command,
                    PathCommand::QuadraticTo { .. } | PathCommand::CubicTo { .. }
                ))
        )),
        "outline conversion must retain curves from every selected font instead of synthetic boxes"
    );
    let fills: Vec<_> = outlined
        .iter()
        .filter_map(|element| match element.kind {
            ElementKind::Path { fill, .. } => Some(fill),
            _ => None,
        })
        .collect();
    assert!(
        fills.contains(&[255, 0, 0, 255]) && fills.contains(&[0, 0, 0, 255]),
        "mixed rich-text colors must remain separate editable paths"
    );
    editor.project.validate().unwrap();
    editor.undo();
    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);

    // Bitmap properties dialog, replace bytes, bitmap fill & 9-slice grid.
    editor.open_bitmap_properties(&ctx, Some("bmp-1".into()));
    assert!(crate::bitmaps::has_bitmap_properties_dialog(&ctx));
    crate::bitmaps::update_bitmap_properties_draft(&ctx, |draft| {
        draft.export.compression = BitmapCompression::PhotoJpeg;
        draft.export.use_imported_jpeg_data = false;
        draft.export.jpeg_quality = 75;
        draft.export_modified = true;
    });
    editor
        .confirm_bitmap_properties(&ctx)
        .expect("confirm bitmap properties");
    assert_eq!(
        editor.project.resources[0]
            .bitmap_export
            .unwrap()
            .jpeg_quality,
        75
    );
    editor
        .replace_bitmap_resource_bytes("bmp-1", "hero2.png", "image/png", &png_bytes, None)
        .expect("replace bitmap bytes");
    editor.select_single_id("tb-1".into());
    editor
        .set_selected_bitmap_fill("bmp-1".into(), [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], true, true)
        .expect("set bitmap fill");
    let root_id = editor.project.root.clone();
    editor
        .set_symbol_scale9_grid(&root_id, Some([10.0, 10.0, 80.0, 80.0]))
        .expect("set scale9 grid");
    editor.project.validate().unwrap();
    editor.undo();
    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn t108_t109_t111_classic_tween_rotate_roving_and_graphic_frame_picker() {
    use neoflash_core::InstancePropertyOverride;

    let mut project = Project::blank();
    project.symbols.push(Symbol {
        id: "mouth-sym".into(),
        name: "Mouth".into(),
        folder: String::new(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 4,
            layers: vec![Layer {
                id: "ml".into(),
                name: "Visemes".into(),
                visible: true,
                locked: false,
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        label: "Neutral".into(),
                        ..Keyframe::default()
                    },
                    Keyframe {
                        frame: 1,
                        label: "Ah".into(),
                        ..Keyframe::default()
                    },
                ],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    project.symbols[0].timeline.frame_count = 11;
    let inst = Element {
        id: "mouth-inst".into(),
        name: String::new(),
        transform: Transform::default(),
        kind: ElementKind::Instance {
            symbol_id: "mouth-sym".into(),
            playback: InstancePlayback::Loop,
        },
        ..Element::default()
    };
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![inst.clone()],
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Classic,
            ..Keyframe::default()
        },
        Keyframe {
            frame: 10,
            elements: vec![Element {
                transform: Transform {
                    x: 90.0,
                    ..Transform::default()
                },
                ..inst
            }],
            ..Keyframe::default()
        },
    ];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    assert!(editor.set_classic_tween_rotate(2, ClassicRotateDirection::Cw));
    assert!(editor.set_classic_tween_scale(false));
    assert!(editor.set_classic_tween_sync_symbols(true));
    let sampled = sample_layer(&editor.symbol().timeline.layers[0], 5);
    assert!((sampled[0].transform.rotation - 360.0).abs() < 1e-4);
    editor.project.validate().unwrap();
    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);

    // Graphic Frame Picker, Instance Overrides, Span Rename, Audio Scrubbing & Lip Sync.
    editor.select_single_id("mouth-inst".into());
    let entries = editor.graphic_frame_picker_entries();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[1].1, "Ah");
    assert!(editor.pick_graphic_frame(1));
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0].elements[0].kind,
        ElementKind::Instance {
            symbol_id: "mouth-sym".into(),
            playback: InstancePlayback::SingleFrame(1),
        }
    );
    assert!(
        editor.set_instance_property_override(InstancePropertyOverride {
            instance_id: "mouth-inst".into(),
            target_name: "label_txt".into(),
            text: Some("Hi".into()),
            color: None,
            visible: Some(true),
            frame: None,
        })
    );
    assert_eq!(editor.rename_instance_in_span("mouth_mc", true), 2);
    assert!(editor.scrub_timeline_audio_at_frame(0).is_empty());
    let _ = editor.toggle_roving_keyframe();
    let _ = editor.auto_lip_sync_selected_graphic(&[0, 1, 1, 1, 1, 1]);
    editor.project.validate().unwrap();
    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn t112_asset_warp_pins_tween_reset_and_bake() {
    let mut project = Project::blank();
    project.format_version = 9;
    project.symbols[0].timeline.frame_count = 11;
    let rect = Element {
        id: "warp-rect".into(),
        name: "warp_rect".into(),
        transform: Transform::default(),
        kind: ElementKind::Rectangle {
            width: 100.0,
            height: 40.0,
            fill: [40, 120, 220, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 2.0,
        },
        ..Element::default()
    };
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![rect.clone()],
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Classic,
            ..Keyframe::default()
        },
        Keyframe {
            frame: 10,
            elements: vec![rect],
            ..Keyframe::default()
        },
    ];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    let rig_start = AssetWarpRig {
        element_id: "warp-rect".into(),
        pins: vec![
            WarpPin {
                id: "pin-base".into(),
                kind: WarpPinKind::Fixed,
                rest_pos: [0.0, 20.0],
                pos: [0.0, 20.0],
                rotation: 0.0,
                stiffness: 1.0,
            },
            WarpPin {
                id: "pin-tip".into(),
                kind: WarpPinKind::Open,
                rest_pos: [100.0, 20.0],
                pos: [100.0, 60.0],
                rotation: 15.0,
                stiffness: 0.8,
            },
        ],
        envelop_subdivisions: 4,
    };
    assert!(editor.set_element_asset_warp(rig_start));
    editor.project.validate().unwrap();

    // Sampled element at frame 0 is deformed into a Path with displaced tip.
    let sampled0 = sample_layer(&editor.symbol().timeline.layers[0], 0);
    assert!(matches!(sampled0[0].kind, ElementKind::Path { .. }));

    // Reset returns pins to rest_pos; Undo restores the displaced warp rig.
    assert!(editor.reset_element_asset_warp("warp-rect"));
    let reset_sampled = sample_layer(&editor.symbol().timeline.layers[0], 0);
    assert!(matches!(
        reset_sampled[0].kind,
        ElementKind::Rectangle { .. }
    ));
    editor.undo();

    // Bake permanently expands the deformed contour into the element and removes the warp rig.
    assert!(editor.bake_element_asset_warp("warp-rect"));
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .asset_warp("warp-rect")
            .is_none()
    );
    assert!(matches!(
        editor.symbol().timeline.layers[0].keyframes[0].elements[0].kind,
        ElementKind::Path { .. }
    ));
    editor.project.validate().unwrap();

    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn t113_camera_depth_parallax_parenting_controllers_and_ik_bake() {
    let mut project = Project::blank();
    project.format_version = 9;
    project.symbols[0].timeline.frame_count = 11;
    let parent_el = Element {
        id: "ctrl-root".into(),
        name: "ctrl_root".into(),
        transform: Transform {
            x: 100.0,
            y: 50.0,
            rotation: 90.0,
            ..Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 20.0,
            height: 20.0,
            fill: [255, 0, 0, 255],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Element::default()
    };
    let child_el = Element {
        id: "child-arm".into(),
        name: "child_arm".into(),
        transform: Transform {
            x: 150.0,
            y: 50.0,
            ..Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 40.0,
            height: 10.0,
            fill: [0, 200, 100, 255],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Element::default()
    };
    project.symbols[0].timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![parent_el, child_el],
        ..Keyframe::default()
    }];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    // World-transform-preserving reparenting + cycle check.
    assert!(editor.reparent_element_preserving_world("child-arm", Some("ctrl-root")));
    assert!(
        !editor.reparent_element_preserving_world("ctrl-root", Some("child-arm")),
        "cycle must be rejected"
    );
    let sampled = sample_layer(&editor.symbol().timeline.layers[0], 0);
    let sampled_child = sampled.iter().find(|e| e.id == "child-arm").unwrap();
    assert!((sampled_child.transform.x - 150.0).abs() < 1e-4);
    assert!((sampled_child.transform.y - 50.0).abs() < 1e-4);

    // Controller flag hides element from published runtime scene while keeping parenting active.
    assert!(editor.set_element_controller_flag("ctrl-root", true));
    let scene = neoflash_core::evaluate_scene(&editor.project, "root", 0, false, false);
    assert!(!scene.draws.iter().any(|d| d.item.element_id == "ctrl-root"));

    // 2D camera pose + layer Z-depth parallax.
    assert!(editor.set_layer_z_depth(500.0));
    assert!(editor.set_keyframe_camera_pose(Some(CameraPose {
        x: 60.0,
        y: 0.0,
        zoom: 2.0,
        rotation: 0.0,
        focal_length: 500.0,
        color_transform: ColorTransform::default(),
    })));
    let cam = sample_timeline_camera(&editor.symbol().timeline, 0).unwrap();
    assert!((cam.x - 60.0).abs() < 1e-6);

    // Bounded IK armature + bake to normal keyframes.
    assert!(editor.set_keyframe_ik_armature(IkArmature {
        id: "arm-1".into(),
        name: "Arm".into(),
        bones: vec![
            IkBone {
                id: "b1".into(),
                element_id: "ctrl-root".into(),
                parent_bone_id: None,
                length: 50.0,
                min_angle: Some(-90.0),
                max_angle: Some(90.0),
                stiffness: 0.2,
            },
            IkBone {
                id: "b2".into(),
                element_id: "child-arm".into(),
                parent_bone_id: Some("b1".into()),
                length: 40.0,
                min_angle: Some(-120.0),
                max_angle: Some(120.0),
                stiffness: 0.1,
            },
        ],
        effector_bone_id: "b2".into(),
        target_pos: [140.0, 90.0],
        pole_pos: None,
    }));
    editor.project.validate().unwrap();
    assert!(editor.set_layer_attach_to_camera(true));
    assert!(
        editor.symbol().timeline.layers[0]
            .properties
            .attach_to_camera
    );
    assert_eq!(editor.bake_layer_ik_span(0, 2), 3);
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .ik_armatures
            .is_empty()
    );
    editor.project.validate().unwrap();

    for _ in 0..6 {
        editor.undo();
    }
    undo_restores(&mut editor, &before);
}

#[test]
fn t114_appearance_stack_modifiers_swatches_styles_and_text_bindings() {
    let mut project = Project::blank();
    project.format_version = 9;
    let shape = Element {
        id: "star-shape".into(),
        name: "star".into(),
        transform: Transform::default(),
        kind: ElementKind::Rectangle {
            width: 60.0,
            height: 60.0,
            fill: [200, 50, 50, 255],
            stroke: [20, 20, 20, 255],
            stroke_width: 2.0,
        },
        ..Element::default()
    };
    project.symbols[0].timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![shape],
        ..Keyframe::default()
    }];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    let app = ElementAppearance {
        element_id: "star-shape".into(),
        fill_swatch_id: Some("swatch-brand".into()),
        stroke_swatch_id: None,
        style_id: Some("style-badge".into()),
        entries: vec![
            AppearancePaintEntry::Fill {
                color: [200, 50, 50, 255],
                gradient: None,
                swatch_id: Some("swatch-brand".into()),
                offset: [0.0, 0.0],
                opacity: 1.0,
            },
            AppearancePaintEntry::Stroke {
                color: [10, 10, 10, 255],
                gradient: None,
                width: 3.0,
                swatch_id: None,
                offset_distance: 4.0,
                pattern_brush: Some(PatternBrushKind::DashPattern {
                    dash: 8.0,
                    gap: 4.0,
                }),
                opacity: 0.9,
            },
        ],
        modifiers: vec![
            VectorModifier::LiveCorners { radius: 6.0 },
            VectorModifier::OffsetContour { delta: 2.0 },
            VectorModifier::Mirror {
                axis_x: Some(80.0),
                axis_y: None,
            },
            VectorModifier::Repeater {
                copies: 2,
                offset_x: 30.0,
                offset_y: 0.0,
                scale_step: 1.0,
                rotation_step: 15.0,
            },
        ],
        text_binding: None,
    };
    assert!(editor.set_element_appearance(app));
    editor.project.validate().unwrap();
    assert_eq!(editor.apply_vector_style("style-badge"), 0);

    // Linked global swatch update propagates across both element and appearance entries.
    assert_eq!(
        editor.update_global_swatch("swatch-brand", [20, 180, 90, 255]),
        2
    );

    // Sampled layer expands the 2 appearance paint entries into 2 concrete elements.
    let sampled = sample_layer(&editor.symbol().timeline.layers[0], 0);
    assert_eq!(sampled.len(), 2);

    // Explicit Expand/Bake replaces the source element with the concrete expanded elements.
    let expanded_ids = editor.expand_element_appearance_command("star-shape");
    assert_eq!(expanded_ids.len(), 2);
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .len(),
        2
    );
    editor.project.validate().unwrap();

    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn t118_timeline_video_sync_cue_points_and_codec_diagnostics() {
    let mut project = Project::blank();
    project.format_version = 9;
    project.resources.push(
        ResourceUnit::from_bytes(
            "vid-1",
            "video/intro.mp4",
            "video/mp4",
            b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2avc1mp41",
        )
        .unwrap(),
    );
    project.validate().unwrap();
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    let span = TimelineVideoSpan {
        resource: "vid-1".into(),
        sync: VideoSyncMode::Stream,
        deployment: neoflash_core::VideoDeploymentMode::Embedded,
        external_path: None,
        stream_url: None,
        start_offset_ms: 100,
        end_offset_ms: None,
        loop_video: true,
        muted: false,
        cue_points: vec![VideoCuePoint {
            name: "intro_end".into(),
            time_ms: 500,
            kind: VideoCuePointKind::Navigation,
            parameters: vec![("target".into(), "main".into())],
        }],
    };
    assert!(editor.set_keyframe_video_span(Some(span.clone())));
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0].video,
        Some(span.clone())
    );
    let t_ms = neoflash_core::compute_frame_video_time_ms(0, 12, 24.0, 100, Some(2000), true);
    assert_eq!(t_ms, 600);
    let crossed = neoflash_core::collect_crossed_cue_points(&span.cue_points, 100, 600);
    assert_eq!(crossed.len(), 1);
    assert_eq!(crossed[0].name, "intro_end");
    editor.project.validate().unwrap();

    let valid = editor.project.clone();
    let mut missing = span.clone();
    missing.resource = "missing-video".into();
    assert!(!editor.set_keyframe_video_span(Some(missing)));
    assert_eq!(editor.project, valid, "invalid video edit must be atomic");

    undo_restores(&mut editor, &before);
}

#[test]
fn t115_t116_sequence_vector_import_and_publish_profiles_network_sim() {
    // T-115: High-fidelity SVG vector import with group-to-layer mapping.
    let svg = r##"<svg width="200" height="100" xmlns="http://www.w3.org/2000/svg">
        <g id="Background"><rect x="0" y="0" width="200" height="100" fill="#224466"/></g>
        <g id="Foreground"><circle cx="100" cy="50" r="25" fill="#ffcc00"/></g>
    </svg>"##;
    let (imported, report) = neoflash_import::import_svg_with_options(
        svg,
        "banner.svg",
        &neoflash_import::VectorImportOptions::default(),
    )
    .expect("import svg");
    imported.validate().unwrap();
    assert!(
        report
            .diagnostics
            .iter()
            .all(|d| !d.code.starts_with("error"))
    );

    // T-116: Publish profiles + custom HTML wrapper + network startup simulation reusing size_report.
    let mut profile = neoflash_export::PublishProfile::new(
        "Fast 3G Web",
        neoflash_export::ExportOptions::default(),
    );
    profile.network_profile.preset = neoflash_export::NetworkPreset::Fast3G;
    let dup = neoflash_export::duplicate_profile(&profile, Some("Fast 3G Copy"));
    let json = neoflash_export::export_profile_json(&dup).expect("export profile json");
    let roundtrip = neoflash_export::import_profile_json(&json).expect("import profile json");
    assert_eq!(roundtrip.name, "Fast 3G Copy");

    let sim = neoflash_export::simulate_network_startup(&imported, &roundtrip)
        .expect("simulate network startup");
    assert!(sim.initial_html_js_wasm_ms >= 0.0);
    assert!(!sim.frames.is_empty());
}

#[test]
fn t117_extended_accessibility_tree_auto_labeling_and_diagnostics() {
    let mut project = Project::blank();
    project.format_version = 9;
    let button_el = Element {
        id: "cta-btn".into(),
        name: String::new(),
        transform: Transform {
            x: 120.0,
            y: 80.0,
            ..Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: 140.0,
            height: 44.0,
            fill: [40, 120, 220, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        accessibility: None,
        ..Element::default()
    };
    let text_el = Element {
        id: "cta-label".into(),
        name: "label".into(),
        transform: Transform {
            x: 135.0,
            y: 92.0,
            ..Transform::default()
        },
        kind: ElementKind::Text {
            text: "Start Adventure".into(),
            font_family: "sans-serif".into(),
            font_size: 16.0,
            color: [255, 255, 255, 255],
        },
        ..Element::default()
    };
    project.symbols[0].timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![button_el, text_el],
        ..Keyframe::default()
    }];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    editor.set_document_accessibility_settings(DocumentAccessibility {
        auto_label: true,
        accessible: true,
        title: "Adventure Menu".into(),
        description: "Interactive title screen".into(),
        language: "en".into(),
        reading_order_top_down: true,
        focus_ring_visible: true,
    });
    assert!(
        editor.set_element_extended_accessibility(ExtendedAccessibility {
            element_id: "cta-btn".into(),
            role: ContentAccessibleRole::Button,
            shortcut: "Enter".into(),
            live: AccessibilityLivePoliteness::Polite,
            reading_order: Some(1),
            focus_group: Some("main-nav".into()),
            ..ExtendedAccessibility::default()
        })
    );
    editor.project.validate().unwrap();

    let tree = editor.resolve_current_accessibility_tree();
    let btn_node = tree.iter().find(|n| n.element_id == "cta-btn").unwrap();
    assert_eq!(btn_node.name, "Start Adventure");
    assert_eq!(btn_node.shortcut, "Enter");
    assert_eq!(btn_node.live, AccessibilityLivePoliteness::Polite);
    assert!(editor.validate_current_accessibility_tree().is_empty());

    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn t120_vector_effects_envelope_warp_mesh_perspective_and_expand() {
    let mut project = Project::blank();
    project.format_version = 9;
    let shape = Element {
        id: "warp-rect".into(),
        name: "Badge".into(),
        transform: Transform::default(),
        kind: ElementKind::Rectangle {
            width: 100.0,
            height: 50.0,
            fill: [220, 60, 40, 255],
            stroke: [20, 20, 20, 255],
            stroke_width: 2.0,
        },
        ..Element::default()
    };
    project.symbols[0].timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![shape],
        ..Keyframe::default()
    }];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    editor.set_timeline_perspective_grid(Some(PerspectiveGridSpec {
        enabled: true,
        active_plane: PerspectivePlane::RightGrid,
        ..PerspectiveGridSpec::default()
    }));
    assert_eq!(
        editor
            .symbol()
            .timeline
            .perspective_grid()
            .unwrap()
            .active_plane,
        PerspectivePlane::RightGrid
    );

    let veff = ElementVectorEffects {
        element_id: "warp-rect".into(),
        envelope_warp: Some(EnvelopeWarp {
            preset: EnvelopeWarpPreset::Arc,
            bend: 0.4,
            ..EnvelopeWarp::default()
        }),
        procedural_effects: vec![ProceduralVectorEffect::ZigZag {
            size: 3.0,
            ridges_per_segment: 2,
            smooth: true,
        }],
        vector_blend: None,
        freeform_gradient: None,
        gradient_mesh: Some(GradientMesh::new_grid(
            [0.0, 0.0, 100.0, 50.0],
            2,
            2,
            [80, 160, 240, 255],
        )),
        vector_mesh: None,
    };
    assert!(editor.set_element_vector_effects(veff));
    editor.project.validate().unwrap();

    let sampled = sample_layer(&editor.symbol().timeline.layers[0], 0);
    assert!(matches!(sampled[0].kind, ElementKind::Path { .. }));

    assert!(editor.expand_element_vector_effects_command("warp-rect"));
    let remaining_veff = editor.symbol().timeline.layers[0].keyframes[0]
        .vector_effects("warp-rect")
        .expect("gradient_mesh converts to vector_mesh when expanding envelope/procedural effects");
    assert!(remaining_veff.envelope_warp.is_none());
    assert!(remaining_veff.procedural_effects.is_empty());
    assert!(remaining_veff.gradient_mesh.is_none());
    assert!(remaining_veff.vector_mesh.is_some());
    assert!(matches!(
        editor.symbol().timeline.layers[0].keyframes[0].elements[0].kind,
        ElementKind::Path { .. }
    ));
    editor.project.validate().unwrap();

    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn t121_motion_expressions_sketch_wiggler_work_area_and_markers() {
    let mut project = Project::blank();
    project.format_version = 9;
    let actor = Element {
        id: "actor-1".into(),
        name: "Actor".into(),
        transform: Transform {
            x: 50.0,
            y: 50.0,
            ..Transform::default()
        },
        kind: ElementKind::Ellipse {
            width: 32.0,
            height: 32.0,
            fill: [50, 200, 100, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        ..Element::default()
    };
    project.symbols[0].timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![actor],
        ..Keyframe::default()
    }];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    assert!(editor.set_keyframe_property_expression(PropertyExpression {
        property: TweenProperty::X,
        expression: "value + 25".into(),
        enabled: true,
        ..PropertyExpression::default()
    }));
    let sampled_f0 = sample_layer(&editor.symbol().timeline.layers[0], 0);
    assert!((sampled_f0[0].transform.x - 75.0).abs() < 1e-6);

    let sketch = vec![
        MotionSketchSample {
            time_sec: 0.0,
            position: [50.0, 50.0],
        },
        MotionSketchSample {
            time_sec: 0.05,
            position: [80.0, 70.0],
        },
        MotionSketchSample {
            time_sec: 0.10,
            position: [120.0, 90.0],
        },
    ];
    assert!(editor.apply_motion_sketch_to_element("actor-1", &sketch, 0.5, 0.5) >= 2);
    assert_eq!(
        editor.apply_wiggler_to_element("actor-1", 0, 2, &WigglerConfig::default()),
        3
    );

    editor.set_timeline_work_area(Some(PreviewWorkArea {
        enabled: true,
        in_frame: 0,
        out_frame: 2,
        skip_nth_frame: 0,
    }));
    editor.set_timeline_markers(vec![TimelineMarker {
        id: "mk-1".into(),
        frame: 1,
        duration_frames: 2,
        name: "Beat".into(),
        comment: "Accent hit".into(),
        color_tag: Some("amber".into()),
        cue_point_parameters: std::collections::BTreeMap::new(),
    }]);
    let snap = editor.capture_stage_snapshot_ab("A");
    assert_eq!(snap.label, "A");
    assert!(!snap.elements.is_empty());
    editor.project.validate().unwrap();

    editor.undo();
    editor.undo();
    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn editor_sampling_uses_the_document_frame_rate() {
    let mut project = Project::blank();
    project.format_version = 9;
    project.fps = 30;
    project.symbols[0].timeline.frame_count = 61;
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "fps-actor".into(),
            name: "FPS actor".into(),
            kind: ElementKind::Rectangle {
                width: 10.0,
                height: 10.0,
                fill: [255; 4],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    project.symbols[0].timeline.layers[0].keyframes[0]
        .property_expressions
        .push(PropertyExpression {
            property: TweenProperty::X,
            expression: "time * 120".into(),
            enabled: true,
            ..PropertyExpression::default()
        });
    project.validate().expect("30 fps project validates");

    let ctx = egui::Context::default();
    let mut at_30 = Editor::from_project(&ctx, project.clone());
    at_30.frame = 30;
    at_30.select_single_id("fps-actor".into());
    assert!((at_30.selected_sampled().unwrap().transform.x - 120.0).abs() < 1e-6);
    assert!(
        (at_30.capture_stage_snapshot_ab("30 fps").elements[0]
            .transform
            .x
            - 120.0)
            .abs()
            < 1e-6
    );

    project.fps = 60;
    project.validate().expect("60 fps project validates");
    let mut at_60 = Editor::from_project(&ctx, project);
    at_60.frame = 30;
    at_60.select_single_id("fps-actor".into());
    assert!((at_60.selected_sampled().unwrap().transform.x - 60.0).abs() < 1e-6);
    assert!(
        (at_60.capture_stage_snapshot_ab("60 fps").elements[0]
            .transform
            .x
            - 60.0)
            .abs()
            < 1e-6
    );
}

#[test]
fn t122_palette_interchange_fxg_and_screens_migration_commands() {
    let project = Project::blank();
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    let act_bytes = neoflash_import::export_act_palette(&[GlobalSwatch {
        id: "act-1".into(),
        name: "Coral".into(),
        color: [250, 90, 70, 255],
    }]);
    assert_eq!(
        editor
            .import_act_palette_into_swatches(&act_bytes, "act")
            .unwrap(),
        1
    );

    let clr_bytes = neoflash_import::export_clr_palette(&[GlobalSwatch {
        id: "sw-1".into(),
        name: "Neon Mint".into(),
        color: [32, 240, 160, 255],
    }]);
    assert_eq!(
        editor
            .import_clr_palette_into_swatches(&clr_bytes, "clr")
            .unwrap(),
        1
    );

    let mut ase_bytes = Vec::new();
    ase_bytes.extend_from_slice(b"ASEF\x00\x01\x00\x00\x00\x00\x00\x01");
    let mut blk = Vec::new();
    blk.extend_from_slice(&2u16.to_be_bytes());
    blk.extend_from_slice(&(b'A' as u16).to_be_bytes());
    blk.extend_from_slice(&0u16.to_be_bytes());
    blk.extend_from_slice(b"GRAY");
    blk.extend_from_slice(&0.5f32.to_be_bytes());
    blk.extend_from_slice(&0u16.to_be_bytes());
    ase_bytes.extend_from_slice(&0x0001u16.to_be_bytes());
    ase_bytes.extend_from_slice(&(blk.len() as u32).to_be_bytes());
    ase_bytes.extend_from_slice(&blk);
    assert_eq!(
        editor.import_ase_palette_into_swatches(&ase_bytes).unwrap(),
        1
    );
    assert_eq!(editor.project.global_swatches().len(), 3);

    let fxg = r##"<Graphic version="2.0" xmlns="http://ns.adobe.com/fxg/2008">
        <Group id="FxgGroup">
            <Rect x="10" y="10" width="80" height="40">
                <fill><SolidColor color="#FF4422"/></fill>
            </Rect>
        </Group>
    </Graphic>"##;
    editor.import_fxg_xml_command(fxg, "card.fxg").unwrap();
    editor.project.validate().unwrap();

    let screens = r#"<screens><Slide name="SlideA"/><Form name="FormB"/></screens>"#;
    editor
        .import_flash_screens_xml_command(screens, "deck.xml")
        .unwrap();
    editor.project.validate().unwrap();

    editor.undo();
    editor.undo();
    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn create_tween_on_selected_range_spans_both_sides_of_interior_keyframe() {
    let mut editor = editor_with(
        vec![element("box", rectangle(), 10.0)],
        vec![element("box", rectangle(), 120.0)],
    );
    editor.symbol_mut().timeline.frame_count = 120;
    editor.symbol_mut().timeline.layers[0].keyframes[1].frame = 57;
    editor.symbol_mut().timeline.layers[0]
        .keyframes
        .push(Keyframe {
            frame: 119,
            elements: vec![element("box", rectangle(), 240.0)],
            ..Default::default()
        });
    let before = editor.project.clone();
    let layer_id = editor.symbol().timeline.layers[0].id.clone();

    // Select range 50..=61 across interior keyframe 57, playhead at 54
    editor.select_frame_range(FrameRange {
        layers: vec![layer_id],
        start: 50,
        end: 61,
    });
    editor.frame = 54;

    let expected_ease = editor.workspace.default_ease;
    editor.create_tween(TweenKind::Classic);
    let layer = &editor.symbol().timeline.layers[0];
    assert_eq!(layer.keyframes[0].tween, Some(expected_ease));
    assert_eq!(layer.keyframes[0].tween_kind, TweenKind::Classic);
    assert_eq!(layer.keyframes[1].tween, Some(expected_ease));
    assert_eq!(layer.keyframes[1].tween_kind, TweenKind::Classic);

    editor.remove_tween();
    let layer = &editor.symbol().timeline.layers[0];
    assert_eq!(layer.keyframes[0].tween, None);
    assert_eq!(layer.keyframes[1].tween, None);

    editor.undo();
    editor.undo();
    undo_restores(&mut editor, &before);
}

#[test]
fn live_timeline_preview_logs_traces_and_syncs_video_commands() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.output.clear();
    editor.set_playing(true);
    editor.sync_authored_preview();
    assert!(
        editor
            .output
            .iter()
            .any(|line| line.contains("[trace] NeoFlash: the stage is ready")),
        "expected demo trace in Output log, got: {:?}",
        editor.output
    );

    let root = editor.project.root.clone();
    let orbit_id = editor
        .project
        .symbol(&root)
        .unwrap()
        .timeline
        .layers
        .iter()
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .find(|e| e.name == "mainOrbit")
        .unwrap()
        .id
        .clone();
    editor.click_authored_preview(std::slice::from_ref(&orbit_id));
    assert!(
        editor
            .output
            .iter()
            .any(|line| line.contains("[trace] Orbit rotated")),
        "expected click trace in Output log, got: {:?}",
        editor.output
    );
    editor.set_playing(false);
}

#[test]
fn ik_bone_bind_puppet_warp_deco_spray_and_3d_commands_roundtrip_undo() {
    let mut editor = editor_with(
        vec![
            element("b1", rectangle(), 40.0),
            element(
                "mesh_path",
                ElementKind::Path {
                    commands: vec![
                        PathCommand::MoveTo { x: 40.0, y: 0.0 },
                        PathCommand::LineTo { x: 140.0, y: 0.0 },
                        PathCommand::LineTo { x: 140.0, y: 30.0 },
                        PathCommand::LineTo { x: 40.0, y: 30.0 },
                        PathCommand::Close,
                    ],
                    fill: [255, 120, 80, 255],
                    fill_rule: FillRule::NonZero,
                    stroke: [0, 0, 0, 255],
                    stroke_width: 1.0,
                },
                0.0,
            ),
        ],
        vec![element("b1", rectangle(), 120.0)],
    );
    let before = editor.project.clone();

    let arm = IkArmature {
        id: "arm_1".into(),
        name: "Arm".into(),
        bones: vec![IkBone {
            id: "bone_1".into(),
            element_id: "b1".into(),
            parent_bone_id: None,
            length: 80.0,
            min_angle: None,
            max_angle: None,
            stiffness: 1.0,
        }],
        effector_bone_id: "bone_1".into(),
        target_pos: [100.0, 60.0],
        pole_pos: None,
    };
    let spec = IkJointSpec {
        bone_id: "bone_1".into(),
        enable_rotation: true,
        ..Default::default()
    };
    assert!(editor.set_keyframe_ik_armature_with_specs(arm, vec![spec]));
    assert!(
        editor
            .bind_shape_to_armature_command("mesh_path", "arm_1")
            .is_some()
    );
    assert!(editor.apply_asset_warp_pins_command(
        "mesh_path",
        vec![WarpPin {
            id: "pin1".into(),
            kind: WarpPinKind::Open,
            rest_pos: [40.0, 0.0],
            pos: [55.0, 12.0],
            rotation: 10.0,
            stiffness: 1.0,
        }]
    ));
    assert!(editor.apply_3d_pose_to_element_command(
        "b1",
        Display3dPose {
            x: 40.0,
            y: 0.0,
            z: 80.0,
            rotation_x: 15.0,
            rotation_y: 25.0,
            rotation_z: 5.0,
            scale_x: 1.0,
            scale_y: 1.0,
            scale_z: 1.0,
        },
        480.0,
        [275.0, 200.0],
    ));
    assert!(editor.apply_deco_pattern_with_options(4, 25.0, 100.0, 8.0, 2, true) >= 5);
    let active_layer = &editor.symbol().timeline.layers[0];
    assert!(active_layer.keyframes.iter().any(|key| key.frame == 2));
    assert!(active_layer.keyframes.iter().any(|key| key.frame == 4));
    assert!(
        active_layer.keyframes[0]
            .elements
            .iter()
            .any(|element| element.name.starts_with("deco_flame_")
                && (element.transform.rotation - 25.0).abs() < 1.0e-9)
    );
    assert!(
        editor.apply_spray_brush_with_options(
            None, true, 100.0, 100.0, true, true, true, 32.0, 24.0, 15.0
        ) == 6
    );

    for _ in 0..6 {
        editor.undo();
    }
    undo_restores(&mut editor, &before);
}

#[test]
fn spray_brush_uses_the_requested_library_symbol_and_fails_closed_when_missing() {
    let mut editor = editor_with(vec![], vec![]);
    for (id, name) in [("first-symbol", "First"), ("target-symbol", "Target")] {
        let mut symbol = editor.project.symbols[0].clone();
        symbol.id = id.into();
        symbol.name = name.into();
        symbol.timeline.layers[0].id = format!("{id}-layer");
        symbol.timeline.layers[0].keyframes[0].elements.clear();
        editor.project.symbols.push(symbol);
    }
    editor.project.validate().expect("library setup validates");

    assert_eq!(
        editor.apply_spray_brush_with_options(
            Some("Target"),
            false,
            100.0,
            100.0,
            false,
            false,
            false,
            24.0,
            24.0,
            0.0,
        ),
        6
    );
    let placed = &editor.symbol().timeline.layers[0].keyframes[0].elements;
    assert!(placed.iter().all(|element| matches!(
        &element.kind,
        ElementKind::Instance { symbol_id, .. } if symbol_id == "target-symbol"
    )));
    let before_missing = editor.project.clone();
    assert_eq!(
        editor.apply_spray_brush_with_options(
            Some("Missing"),
            false,
            100.0,
            100.0,
            false,
            false,
            false,
            24.0,
            24.0,
            0.0,
        ),
        0
    );
    assert_eq!(editor.project, before_missing);
    assert!(editor.status.contains("was not found"));
}

#[test]
fn professional_library_scale9_donor_import_and_commands_extension_api_work() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());

    // 1. 9-slice guide nudging (`T-166`)
    let root_id = editor.project.root.clone();
    editor
        .set_symbol_scale9_grid(&root_id, Some([10.0, 10.0, 80.0, 60.0]))
        .expect("enable 9-slice");
    let nudged = editor
        .nudge_symbol_scale9_guide(&root_id, 1, 110.0)
        .expect("nudge right 9-slice guide");
    assert_eq!(nudged, [10.0, 10.0, 100.0, 60.0]);
    editor.undo();
    assert_eq!(
        editor.project.symbol(&root_id).unwrap().scale9_grid(),
        Some([10.0, 10.0, 80.0, 60.0])
    );

    // 2. External / Donor Library symbol import with transitive nested symbol (`T-166`)
    let mut donor = Project::blank();
    donor.name = "UIKit donor".into();
    donor.format_version = 4;
    let leaf_id = new_id("leaf_sym");
    let mut leaf = donor.symbols[0].clone();
    leaf.id = leaf_id.clone();
    leaf.name = "LeafBadge".into();
    leaf.folder = "UI/Badges".into();
    crate::panels::scene::refresh_timeline_ids(&mut leaf.timeline);
    donor.symbols.push(leaf);

    let card_id = new_id("card_sym");
    let mut card = donor.symbols[0].clone();
    card.id = card_id.clone();
    card.name = "HeroCard".into();
    card.folder = "UI".into();
    crate::panels::scene::refresh_timeline_ids(&mut card.timeline);
    card.timeline.layers[0].keyframes[0].elements.push(Element {
        id: new_id("inst"),
        name: "badge_inst".into(),
        kind: ElementKind::Instance {
            symbol_id: leaf_id.clone(),
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    });
    donor.symbols.push(card);
    donor.validate().expect("donor library validates");

    editor.open_external_library_project("UIKit.nflash", donor.clone());
    assert_eq!(editor.library_source_project().name, donor.name);
    assert!(editor.library_source_project().symbol(&card_id).is_some());
    assert!(editor.project.symbol(&card_id).is_none());
    let imported_id = editor
        .import_symbol_from_current_library_source(&card_id)
        .expect("import card with nested leaf");
    assert_eq!(imported_id, card_id);
    assert!(editor.project.symbol(&card_id).is_some());
    assert!(editor.project.symbol(&leaf_id).is_some());

    let mut tab_editor = Editor::from_project(&ctx, Project::blank());
    let donor_tab = tab_editor.open_new_session_tab(&ctx, donor.clone(), None);
    assert!(tab_editor.switch_session_tab(&ctx, 0));
    tab_editor.library_panel.source = crate::library::LibrarySource::Session(donor_tab);
    assert_eq!(tab_editor.library_source_project().name, donor.name);
    assert_eq!(
        tab_editor
            .import_symbol_from_current_library_source(&card_id)
            .expect("import from another open document tab"),
        card_id
    );
    assert!(tab_editor.project.symbol(&leaf_id).is_some());

    // 3. Save / Manage / Run Commands & Safe Extension API (`T-167`)
    editor.add_element(rectangle(), 20.0, 30.0);
    editor
        .execute_command_steps(
            "Move Step",
            &[AuthoringCommandStep::Translate { dx: 15.0, dy: -5.0 }],
        )
        .expect("execute translate step");
    let last_step_idx = editor.history.undo_len() - 1;
    let saved = editor
        .save_history_command("Nudge Right", &[last_step_idx])
        .expect("save history command");
    assert_eq!(saved.name, "Nudge Right");
    assert_eq!(editor.saved_commands().len(), 1);
    editor.undo();
    assert!(editor.saved_commands().is_empty());
    editor.redo();
    assert_eq!(editor.saved_commands()[0].name, "Nudge Right");
    editor
        .rename_saved_command("Nudge Right", "Slide Right")
        .expect("rename saved command");
    editor.undo();
    assert_eq!(editor.saved_commands()[0].name, "Nudge Right");
    editor.redo();
    assert_eq!(editor.saved_commands()[0].name, "Slide Right");
    assert_eq!(
        editor
            .run_saved_command_by_name("Slide Right")
            .expect("run saved command by name"),
        1
    );
    assert!(editor.delete_saved_command("Slide Right"));
    assert!(editor.saved_commands().is_empty());
    editor.undo();
    assert_eq!(editor.saved_commands()[0].name, "Slide Right");
    editor.redo();
    assert!(editor.saved_commands().is_empty());

    // Safe Extension Manifest: missing permission is rejected; granted permission runs cleanly
    let bad_manifest = AuthoringExtensionManifest {
        schema_version: 1,
        id: "neoflash.bad.ext".into(),
        name: "Bad Extension".into(),
        version: "1.0.0".into(),
        author: "NeoFlash".into(),
        permissions: vec![ExtensionPermission::StageTransform],
        commands: vec![SavedCommand {
            name: "Unauthorized Delete".into(),
            steps: vec![AuthoringCommandStep::DeleteSelection],
        }],
    };
    assert!(bad_manifest.validate().is_err());

    let good_manifest = AuthoringExtensionManifest {
        schema_version: 1,
        id: "neoflash.transform.pack".into(),
        name: "Transform Pack".into(),
        version: "1.0.0".into(),
        author: "NeoFlash".into(),
        permissions: vec![
            ExtensionPermission::StageTransform,
            ExtensionPermission::StyleMutation,
        ],
        commands: vec![SavedCommand {
            name: "Spin and Dim".into(),
            steps: vec![
                AuthoringCommandStep::Rotate { degrees: 45.0 },
                AuthoringCommandStep::SetAlpha { alpha: 0.75 },
            ],
        }],
    };
    let manifest_json = good_manifest.to_json().expect("serialize extension");
    editor
        .install_extension_manifest(&manifest_json)
        .expect("install valid extension");
    assert_eq!(editor.installed_extensions().len(), 1);
    editor.undo();
    assert!(editor.installed_extensions().is_empty());
    editor.redo();
    assert_eq!(editor.installed_extensions().len(), 1);
    assert_eq!(
        editor
            .run_extension_command("neoflash.transform.pack", "Spin and Dim")
            .expect("run extension command"),
        2
    );
    editor.project.validate().expect("project remains valid");
}

#[test]
fn corrupt_command_registries_fail_closed_without_overwriting_project_resources() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let corrupt = ResourceUnit::from_bytes(
        new_id("resource"),
        "commands/saved_commands.json",
        "application/json",
        br#"[{"name":"broken""#,
    )
    .expect("construct corrupt saved-command resource");
    let original = corrupt.decoded_bytes().expect("decode original bytes");
    editor.project.resources.push(corrupt);

    assert!(
        editor
            .register_saved_command(SavedCommand {
                name: "Must Not Replace".into(),
                steps: vec![AuthoringCommandStep::Translate { dx: 1.0, dy: 2.0 }],
            })
            .is_err()
    );
    let retained = editor
        .project
        .resources
        .iter()
        .find(|unit| {
            unit.path
                .eq_ignore_ascii_case("commands/saved_commands.json")
        })
        .expect("corrupt registry is retained")
        .decoded_bytes()
        .expect("decode retained bytes");
    assert_eq!(retained, original);
    assert!(editor.saved_commands().is_empty());
    assert!(
        editor
            .run_saved_command_by_name("Must Not Replace")
            .expect_err("corrupt registries must not look like an empty valid registry")
            .contains("Invalid saved-command registry")
    );
}

#[test]
fn donor_library_import_remaps_colliding_symbols_resources_layers_and_elements() {
    let ctx = egui::Context::default();
    let png = |rgba: [u8; 4]| {
        let image = image::RgbaImage::from_pixel(1, 1, image::Rgba(rgba));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encode PNG fixture");
        bytes.into_inner()
    };
    let destination_png = png([0, 0, 255, 255]);
    let donor_png = png([255, 0, 0, 255]);
    let mut destination = Project::blank();
    destination.format_version = 3;
    destination.resources.push(
        ResourceUnit::from_bytes(
            "shared-resource",
            "images/existing.bin",
            "image/png",
            &destination_png,
        )
        .expect("destination resource"),
    );
    destination.set_global_swatches(&[GlobalSwatch {
        id: "shared-swatch".into(),
        name: "Destination blue".into(),
        color: [0, 0, 255, 255],
    }]);
    destination.set_vector_styles(&[VectorStyle {
        id: "shared-style".into(),
        name: "Destination style".into(),
        fill: [0, 0, 255, 255],
        stroke: [0, 0, 0, 255],
        stroke_width: 1.0,
        modifiers: Vec::new(),
    }]);
    let mut existing = destination.symbols[0].clone();
    existing.id = "shared-symbol".into();
    existing.name = "Existing Symbol".into();
    existing.linkage_id = Some("shared.export".into());
    existing.class_name = Some("shared.ExportedSymbol".into());
    existing.timeline.layers[0].id = "shared-layer".into();
    existing.timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "shared-element".into(),
            name: "existing artwork".into(),
            kind: rectangle(),
            ..Element::default()
        },
        Element {
            id: "shared-target".into(),
            name: "existing blend target".into(),
            kind: rectangle(),
            ..Element::default()
        },
    ];
    destination.symbols.push(existing.clone());
    destination.validate().expect("destination validates");

    let mut donor = Project::blank();
    donor.format_version = 10;
    donor.resources.push(
        ResourceUnit::from_bytes(
            "shared-resource",
            "images/donor.bin",
            "image/png",
            &donor_png,
        )
        .expect("donor resource"),
    );
    donor.set_global_swatches(&[GlobalSwatch {
        id: "shared-swatch".into(),
        name: "Donor red".into(),
        color: [255, 0, 0, 255],
    }]);
    donor.set_vector_styles(&[VectorStyle {
        id: "shared-style".into(),
        name: "Donor style".into(),
        fill: [255, 0, 0, 255],
        stroke: [255, 255, 255, 255],
        stroke_width: 2.0,
        modifiers: Vec::new(),
    }]);
    let mut imported = donor.symbols[0].clone();
    imported.id = "shared-symbol".into();
    imported.name = "Donor Symbol".into();
    imported.linkage_id = Some("shared.export".into());
    imported.class_name = Some("shared.ExportedSymbol".into());
    imported.folder = "Imported".into();
    imported.timeline.layers[0].id = "shared-layer".into();
    imported.timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "shared-element".into(),
            name: "donor bitmap".into(),
            kind: ElementKind::Bitmap {
                resource_id: "shared-resource".into(),
                width: 1,
                height: 1,
                smoothing: true,
            },
            ..Element::default()
        },
        Element {
            id: "shared-target".into(),
            name: "donor blend target".into(),
            kind: rectangle(),
            ..Element::default()
        },
    ];
    imported.timeline.layers[0].keyframes[0].appearances = vec![ElementAppearance {
        element_id: "shared-element".into(),
        fill_swatch_id: Some("shared-swatch".into()),
        style_id: Some("shared-style".into()),
        entries: vec![AppearancePaintEntry::Fill {
            color: [255, 0, 0, 255],
            gradient: None,
            swatch_id: Some("shared-swatch".into()),
            offset: [0.0, 0.0],
            opacity: 1.0,
        }],
        ..ElementAppearance::default()
    }];
    imported.timeline.layers[0].keyframes[0].vector_effects = vec![ElementVectorEffects {
        element_id: "shared-element".into(),
        vector_blend: Some(VectorBlendSpec {
            target_element_id: "shared-target".into(),
            spacing: VectorBlendSpacing::SpecifiedSteps(3),
            align_to_path: false,
            spine: None,
        }),
        ..ElementVectorEffects::default()
    }];
    imported.timeline.frame_count = 3;
    imported.timeline.layers[0].keyframes[0].tween = Some(Easing::Linear);
    imported.timeline.layers[0].keyframes[0].tween_kind = TweenKind::Motion;
    let mut motion_track = MotionTrackOverride::new("shared-element");
    motion_track.easing = Some(Easing::EaseIn);
    imported.timeline.layers[0].keyframes[0].motion_tracks = vec![motion_track];
    let property_elements = imported.timeline.layers[0].keyframes[0].elements.clone();
    imported.timeline.layers[0].keyframes.push(Keyframe {
        frame: 1,
        elements: property_elements.clone(),
        tween: Some(Easing::Linear),
        tween_kind: TweenKind::Motion,
        keyed_properties: Some(vec![TweenProperty::X]),
        motion_keys: Some(vec![MotionPropertyKey {
            element_id: "shared-element".into(),
            properties: vec![TweenProperty::X],
            roving: false,
        }]),
        ..Default::default()
    });
    imported.timeline.layers[0].keyframes.push(Keyframe {
        frame: 2,
        elements: property_elements,
        ..Default::default()
    });
    donor.symbols.push(imported);
    donor.validate().expect("donor validates");

    let mut editor = Editor::from_project(&ctx, destination);
    let before = editor.project.clone();
    let imported_id = editor
        .import_symbol_from_donor_project(&donor, "shared-symbol")
        .expect("collision-free donor import");
    assert_ne!(imported_id, "shared-symbol");
    assert_eq!(
        editor.project.symbol("shared-symbol"),
        Some(&existing),
        "the existing symbol definition is never replaced"
    );
    let imported = editor
        .project
        .symbol(&imported_id)
        .expect("remapped donor symbol exists");
    assert_eq!(imported.name, "Donor Symbol");
    assert_ne!(imported.linkage_id.as_deref(), Some("shared.export"));
    assert_ne!(
        imported.class_name.as_deref(),
        Some("shared.ExportedSymbol")
    );
    assert_ne!(imported.timeline.layers[0].id, "shared-layer");
    let bitmap = &imported.timeline.layers[0].keyframes[0].elements[0];
    assert_ne!(bitmap.id, "shared-element");
    let ElementKind::Bitmap { resource_id, .. } = &bitmap.kind else {
        panic!("donor bitmap kind is retained")
    };
    let appearance = &imported.timeline.layers[0].keyframes[0].appearances[0];
    let effects = &imported.timeline.layers[0].keyframes[0].vector_effects[0];
    let imported_target_id = &imported.timeline.layers[0].keyframes[0].elements[1].id;
    assert_eq!(
        imported.timeline.layers[0].keyframes[0].motion_tracks[0].element_id,
        bitmap.id
    );
    assert_eq!(
        imported.timeline.layers[0].keyframes[1]
            .motion_keys
            .as_ref()
            .unwrap()[0]
            .element_id,
        bitmap.id
    );
    assert_ne!(imported_target_id, "shared-target");
    assert_eq!(
        effects
            .vector_blend
            .as_ref()
            .expect("imported vector blend")
            .target_element_id,
        *imported_target_id,
        "nested vector-blend targets follow the remapped donor element"
    );
    let imported_swatch_id = appearance
        .fill_swatch_id
        .as_deref()
        .expect("imported swatch link");
    let imported_style_id = appearance.style_id.as_deref().expect("imported style link");
    assert_ne!(imported_swatch_id, "shared-swatch");
    assert_ne!(imported_style_id, "shared-style");
    assert_eq!(
        editor
            .project
            .global_swatches()
            .iter()
            .find(|swatch| swatch.id == imported_swatch_id)
            .expect("remapped donor swatch")
            .color,
        [255, 0, 0, 255]
    );
    assert_eq!(
        editor
            .project
            .vector_styles()
            .iter()
            .find(|style| style.id == imported_style_id)
            .expect("remapped donor style")
            .fill,
        [255, 0, 0, 255]
    );
    assert_ne!(resource_id, "shared-resource");
    assert_eq!(
        editor
            .project
            .resources
            .iter()
            .find(|resource| resource.id == *resource_id)
            .expect("remapped donor resource exists")
            .decoded_bytes()
            .expect("decode donor bytes"),
        donor_png
    );
    assert_eq!(
        editor.project.resources[0]
            .decoded_bytes()
            .expect("decode destination bytes"),
        destination_png
    );
    editor
        .project
        .validate()
        .expect("combined project validates");
    editor.undo();
    assert_eq!(editor.project, before);
    editor.redo();
    assert!(editor.project.symbol(&imported_id).is_some());
}

#[test]
fn donor_library_metadata_collisions_follow_case_sensitive_runtime_identity() {
    let ctx = egui::Context::default();
    let mut destination = Project::blank();
    destination.format_version = 2;
    let mut existing = destination.symbols[0].clone();
    existing.id = "destination-case-symbol".into();
    existing.name = "Destination case symbol".into();
    existing.linkage_id = Some("Hero".into());
    existing.class_name = Some("pkg.Hero".into());
    existing.timeline.layers[0].id = "destination-case-layer".into();
    destination.symbols.push(existing);
    destination.validate().expect("destination validates");

    let mut donor = Project::blank();
    donor.format_version = 2;
    let mut imported = donor.symbols[0].clone();
    imported.id = "donor-case-symbol".into();
    imported.name = "Donor case symbol".into();
    imported.linkage_id = Some("hero".into());
    imported.class_name = Some("pkg.hero".into());
    imported.timeline.layers[0].id = "donor-case-layer".into();
    donor.symbols.push(imported);
    donor.validate().expect("donor validates");

    let mut editor = Editor::from_project(&ctx, destination);
    let imported_id = editor
        .import_symbol_from_donor_project(&donor, "donor-case-symbol")
        .expect("case-distinct metadata remains valid");
    let imported = editor
        .project
        .symbol(&imported_id)
        .expect("imported case-distinct symbol");
    assert_eq!(imported.linkage_id.as_deref(), Some("hero"));
    assert_eq!(imported.class_name.as_deref(), Some("pkg.hero"));
    editor
        .project
        .validate()
        .expect("combined project validates");
}

#[test]
fn modern_fla_save_reopen_and_direct_swf_playback_work() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());

    // Save a command so internal JSON resources are present in `project.resources`
    let _ = editor.register_saved_command(SavedCommand {
        name: "Test Macro".into(),
        steps: vec![AuthoringCommandStep::Translate { dx: 4.0, dy: 4.0 }],
    });

    let dir = std::env::temp_dir().join(format!("neoflash_t168_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let fla_path = dir.join("modern_roundtrip.fla");
    // The path exporter deliberately uses the output stem as the XFL marker filename.
    // Build the reference archive under a separate directory with the same basename so
    // this remains an exact comparison without assuming the in-memory API's project-name
    // marker (for this blank project, `Untitled.xfl`).
    let expected_dir = dir.join("expected");
    std::fs::create_dir_all(&expected_dir).expect("create expected export directory");
    let expected_path = expected_dir.join("modern_roundtrip.fla");
    let expected_report = neoflash_export::export_fla_with_profile(
        &editor.project,
        neoflash_export::FlaTargetProfile::AnimateCC,
        &neoflash_export::FlaExportOptions::default(),
        &expected_path,
    )
    .expect("modern Animate CC exporter accepts the project");
    assert!(!expected_report.has_blocking());
    let canonical_path = editor.path.clone();
    let canonical_snapshot = editor.saved_project.clone();
    let dirty_before_export = editor.dirty();
    assert!(
        dirty_before_export,
        "the saved command is an unsaved native edit"
    );
    assert!(editor.save_to_path(fla_path.clone()));
    assert!(fla_path.exists());
    assert_eq!(
        std::fs::read(&fla_path).unwrap(),
        std::fs::read(&expected_path).unwrap(),
        "Save As .fla must use the modern Animate CC exporter path"
    );
    assert_eq!(
        editor.path, canonical_path,
        "derived FLA export must not become the canonical document path"
    );
    assert_eq!(
        editor.saved_project, canonical_snapshot,
        "derived FLA export must not replace the native saved snapshot"
    );
    assert_eq!(
        editor.dirty(),
        dirty_before_export,
        "derived FLA export must not clear native unsaved state"
    );
    assert_eq!(
        editor.status,
        "Exported derived FLA (Adobe Animate CC (XFL 2.97))."
    );
    assert!(
        !editor
            .workspace
            .general
            .recent_files
            .iter()
            .any(|recent| recent == &fla_path),
        "derived exports must not be advertised as canonical recent projects"
    );

    // Inspect and reopen the saved `.fla` via `File ▸ Open…` (`try_open_path`)
    let report = neoflash_import::inspect(&fla_path).expect("inspect exported .fla");
    assert_eq!(report.format, neoflash_import::ImportFormat::XflArchive);
    assert!(report.can_import);

    let mut reopened = Editor::from_project(&ctx, Project::blank());
    assert!(reopened.try_open_path(fla_path.clone(), &ctx));
    reopened
        .project
        .validate()
        .expect("reopened .fla project validates");
    let _ = std::fs::remove_dir_all(&dir);

    // Build a minimal uncompressed FWS (SWF v7) with DoAction -> ActionTrace("swf-live-trace") + ShowFrame + End
    let mut swf: Vec<u8> = Vec::new();
    swf.extend_from_slice(b"FWS\x07");
    swf.extend_from_slice(&0u32.to_le_bytes()); // file length placeholder
    // RECT: Nbits=0 -> 1 byte (0x00)
    swf.push(0x00);
    // FrameRate: 24.0 (8.8 fixed point = 0x00, 0x18), FrameCount: 1 (0x01, 0x00)
    swf.extend_from_slice(&[0x00, 0x18, 0x01, 0x00]);
    // DoAction tag (code = 12): ActionPush string "swf-live-trace\0", ActionTrace (0x26), ActionEnd (0x00)
    let mut actions: Vec<u8> = Vec::new();
    let msg = b"swf-live-trace\0";
    actions.push(0x96); // ActionPush
    let push_len = (1 + msg.len()) as u16;
    actions.extend_from_slice(&push_len.to_le_bytes());
    actions.push(0x00); // Type 0 = string
    actions.extend_from_slice(msg);
    actions.push(0x26); // ActionTrace
    actions.push(0x00); // ActionEnd
    let tag_code_and_len = (12u16 << 6) | (actions.len() as u16);
    swf.extend_from_slice(&tag_code_and_len.to_le_bytes());
    swf.extend_from_slice(&actions);
    // ShowFrame tag (code = 1, len = 0) -> 0x0040
    swf.extend_from_slice(&((1u16 << 6).to_le_bytes()));
    // End tag (code = 0, len = 0) -> 0x0000
    swf.extend_from_slice(&[0x00, 0x00]);
    let total_len = swf.len() as u32;
    swf[4..8].copy_from_slice(&total_len.to_le_bytes());

    reopened.output.clear();
    let play_res = reopened
        .play_swf_bytes_in_editor(&swf, 2)
        .expect("play synthetic SWF in editor");
    assert_eq!(play_res.vm_kind, neoflash_import::SwfVmKind::Avm1);
    assert!(
        reopened
            .output
            .iter()
            .any(|line| line.contains("[trace] swf-live-trace")),
        "expected SWF trace in editor output, got {:?}",
        reopened.output
    );
}

#[test]
fn end_to_end_live_authoring_workflow_from_scratch_to_reopen() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());

    // 1. Vector drawing: Rectangle, Ellipse, and Pen/PaintedPath
    editor.add_element(rectangle(), 40.0, 40.0);
    let rect_id = editor.selection.targets[0].element.clone();
    editor.add_element(
        ElementKind::Ellipse {
            width: 64.0,
            height: 64.0,
            fill: [60, 140, 240, 255],
            stroke: [20, 40, 80, 255],
            stroke_width: 2.0,
        },
        140.0,
        40.0,
    );
    let oval_id = editor.selection.targets[0].element.clone();
    editor.add_element(
        ElementKind::PaintedPath {
            commands: vec![
                PathCommand::MoveTo { x: 0.0, y: 0.0 },
                PathCommand::LineTo { x: 80.0, y: 0.0 },
                PathCommand::LineTo { x: 80.0, y: 60.0 },
                PathCommand::LineTo { x: 0.0, y: 60.0 },
                PathCommand::Close,
            ],
            fill_rule: FillRule::NonZero,
            fill: [220, 120, 60, 255],
            stroke: [40, 20, 10, 255],
            fill_gradient: None,
            stroke_gradient: None,
            stroke_width: 2.0,
        },
        240.0,
        40.0,
    );
    let path_id = editor.selection.targets[0].element.clone();

    // 2. Text block with CS5 typography settings
    let mut fmt = neoflash_core::TextFormat {
        font: "Helvetica".into(),
        size: 22.0,
        ..neoflash_core::TextFormat::default()
    };
    let mut opts = fmt.field_options().unwrap_or_default();
    opts.ligatures = "common".into();
    opts.digit_width = "tabular".into();
    fmt.set_field_options(Some(opts));
    editor.add_element(
        ElementKind::TextBox {
            width: 200.0,
            height: 44.0,
            text: "Hello NeoFlash 123".into(),
            format: fmt,
            multiline: false,
            word_wrap: true,
        },
        40.0,
        140.0,
    );
    let text_id = editor.selection.targets[0].element.clone();
    assert!(!text_id.is_empty());

    // 3. Group & Convert to Symbol + Edit in Place
    let mut targets = Vec::new();
    targets.extend(editor.target_for_id(&rect_id));
    targets.extend(editor.target_for_id(&oval_id));
    editor.set_selection(targets);
    editor.group_selection();
    editor.convert_to_symbol();
    let mut draft = editor
        .symbol_conversion
        .take()
        .expect("symbol dialog opened");
    draft.name = "HeroBadge".into();
    draft.kind = SymbolKind::MovieClip;
    let bounds = egui::Rect::from_min_size(egui::pos2(40.0, 40.0), egui::vec2(164.0, 64.0));
    editor
        .commit_symbol_conversion(&draft, bounds)
        .expect("commit symbol conversion");
    let sym_id = editor
        .project
        .symbols
        .iter()
        .find(|s| s.name == "HeroBadge")
        .expect("created symbol")
        .id
        .clone();

    // Enter symbol in place, add a keyframe, exit back to root
    assert!(editor.enter_symbol_in_place_by_id(&sym_id));
    editor.frame = 5;
    editor.convert_to_keyframes(false);
    assert!(editor.leave_symbol_to_level(0));
    assert_eq!(editor.symbol_id(), editor.project.root);

    // 4. Keyframes and Tween on root timeline
    editor.frame = 0;
    editor.select_single_id(path_id);
    editor.frame = 10;
    editor.convert_to_keyframes(false);
    editor.frame = 0;
    editor.create_tween(TweenKind::Classic);

    // 5. Undo and Redo verification
    let snapshot_with_tween = editor.project.clone();
    editor.undo();
    assert_ne!(editor.project, snapshot_with_tween);
    editor.redo();
    assert_eq!(editor.project, snapshot_with_tween);

    // 6. Save to `.nflash` and reopen
    let dir = std::env::temp_dir().join(format!("neoflash_t169_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let nflash_path = dir.join("live_authoring_e2e.nflash");
    assert!(editor.save_to_path(nflash_path.clone()));

    let mut reopened = Editor::from_project(&ctx, Project::blank());
    assert!(reopened.try_open_path(nflash_path, &ctx));
    reopened
        .project
        .validate()
        .expect("reopened project validates");
    assert_eq!(reopened.project, snapshot_with_tween);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nested_orbit_direct_key_drag_moves_and_copies_frame_script_atomically() {
    let ctx = egui::Context::default();
    let nested_orbit = Project::from_json(include_str!(
        "../../../examples/animation/nested-orbit.nflash"
    ))
    .unwrap();
    let mut editor = Editor::from_project(&ctx, nested_orbit);
    let root = editor.project.root.clone();

    // Layer 2 is "Orbit instances" (the top visible row in Scene 1).
    assert_eq!(editor.symbol().timeline.layers[2].name, "Orbit instances");
    assert!(!editor.timeline_edit.include_scripts);
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(0), Some(2));
    assert!(editor.symbol().timeline.key_carries_frame_script(2, 0));
    assert!(!editor.symbol().timeline.key_carries_frame_script(1, 0));
    assert!(!editor.symbol().timeline.key_carries_frame_script(0, 0));

    // Create a Motion Tween on "Orbit instances" at frame 1 (0).
    editor.layer = 2;
    editor.frame = 0;
    editor.clear_timeline_frame_selection();
    editor.create_tween(TweenKind::Motion);
    assert_eq!(
        editor.symbol().timeline.layers[2].keyframes[0].tween_kind,
        TweenKind::Motion
    );
    assert!(
        editor.symbol().timeline.layers[2].keyframes[0]
            .tween
            .is_some()
    );
    let after_tween = editor.project.clone();

    // Drag/move the action-bearing keyframe on "Orbit instances" from frame 1 (0) to frame 14 (13)
    // while rectangular `include_scripts` is off (`false`).
    editor.frame = 13;
    assert!(editor.move_key(2, 0, 13, false));
    assert_eq!(editor.frame, 13);
    assert_eq!(
        editor.symbol().timeline.layers[2]
            .keyframes
            .iter()
            .map(|k| k.frame)
            .collect::<Vec<_>>(),
        vec![13]
    );
    assert_eq!(
        editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .map(|s| s.frame)
            .collect::<Vec<_>>(),
        vec![13]
    );
    // Source frame 1 (0) has no script and no orphan ruler `a`; destination frame 14 (13) has the `a` marker on Orbit instances.
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(0), None);
    assert!(!editor.symbol().timeline.has_frame_script(0));
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(13), Some(2));
    editor.project.validate().unwrap();

    // Authored preview executes the frame script trace only when reaching frame 14 (13), not on frame 1 (0).
    editor.frame = 0;
    editor.output.clear();
    editor.set_playing(true);
    editor.sync_authored_preview();
    assert!(
        !editor
            .output
            .iter()
            .any(|line| line.contains("NeoFlash: the stage is ready")),
        "frame 1 (0) must not execute the moved script: {:?}",
        editor.output
    );
    for next_frame in 1..=13 {
        editor.frame = next_frame;
        editor.sync_authored_preview();
        if next_frame < 13 {
            assert!(
                !editor
                    .output
                    .iter()
                    .any(|line| line.contains("NeoFlash: the stage is ready")),
                "frame {} must not execute the moved script early: {:?}",
                next_frame + 1,
                editor.output
            );
        }
    }
    assert!(
        editor
            .output
            .iter()
            .any(|line| line.contains("NeoFlash: the stage is ready")),
        "frame 14 (13) must execute the moved script: {:?}",
        editor.output
    );
    editor.set_playing(false);

    // Save and reopen retains both moved keyframe and FrameScript.
    let after_move = editor.project.clone();
    let dir = std::env::temp_dir().join(format!("neoflash_t183_{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("nested-orbit-moved.nflash");
    assert!(editor.save_to_path(path.clone()));
    let mut reopened = Editor::from_project(&ctx, Project::blank());
    assert!(reopened.try_open_path(path, &ctx));
    reopened.project.validate().unwrap();
    assert_eq!(reopened.project, after_move);
    let _ = std::fs::remove_dir_all(&dir);

    // One Undo / Redo restores both keyframe and FrameScript atomically.
    editor.undo();
    assert_eq!(editor.project, after_tween);
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(0), Some(2));
    editor.redo();
    assert_eq!(editor.project, after_move);
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(13), Some(2));
    editor.undo();
    assert_eq!(editor.project, after_tween);

    // Option-drag (`copy = true`) duplicates both the keyframe and the FrameScript to frame 14 (13).
    assert!(editor.move_key(2, 0, 13, true));
    assert_eq!(
        editor.symbol().timeline.layers[2]
            .keyframes
            .iter()
            .map(|k| k.frame)
            .collect::<Vec<_>>(),
        vec![0, 13]
    );
    assert_eq!(
        editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .map(|s| s.frame)
            .collect::<Vec<_>>(),
        vec![0, 13]
    );
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(0), Some(2));
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(13), Some(2));
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, after_tween);

    // Moving another layer's keyframe at the same global frame (e.g. Accents layer 1 or Typography layer 0)
    // must NOT steal or duplicate the FrameScript even when `include_scripts` is enabled.
    editor.timeline_edit.include_scripts = true;
    assert!(editor.move_key(1, 0, 13, false));
    assert_eq!(
        editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .map(|s| s.frame)
            .collect::<Vec<_>>(),
        vec![0],
        "moving non-bearing layer keyframe must not steal the FrameScript"
    );
    assert_eq!(editor.symbol().timeline.action_layer_for_frame(0), Some(2));
    editor.undo();
    assert_eq!(editor.project, after_tween);
    editor.timeline_edit.include_scripts = false;

    // Destination key collision (frame 15 / index 14) and script collision refuse the whole gesture
    // without losing code, keys, markers, playhead, or history.
    editor.project.symbol_mut(&root).unwrap().timeline.layers[2]
        .keyframes
        .push(Keyframe {
            frame: 14,
            ..Keyframe::default()
        });
    let with_dest_key = editor.project.clone();
    editor.frame = 14;
    assert!(!editor.move_key(2, 0, 14, false));
    assert_eq!(
        editor.frame, 0,
        "refused key drag restores playhead to source keyframe"
    );
    assert_eq!(editor.project, with_dest_key);
    editor.project = after_tween.clone();

    let orbit_layer_id = editor.symbol().timeline.layers[2].id.clone();
    editor.project.format_version = 13;
    editor
        .project
        .symbol_mut(&root)
        .unwrap()
        .timeline
        .scripts
        .push(FrameScript {
            layer: Some(orbit_layer_id.clone()),
            frame: 13,
            script: Script {
                language: ScriptLanguage::JavaScript,
                source: "this.stop();".into(),
            },
        });
    let with_dest_script = editor.project.clone();
    editor.frame = 13;
    assert!(!editor.move_key(2, 0, 13, false));
    assert_eq!(
        editor.frame, 0,
        "refused script collision restores playhead to source keyframe"
    );
    assert_eq!(editor.project, with_dest_script);

    // A script owned by a neighboring layer at the destination is not a collision. Both scripts
    // may execute on the same timeline frame while retaining independent authoring rows.
    editor.project = after_tween.clone();
    editor.project.format_version = 13;
    let accents_layer_id = editor.symbol().timeline.layers[1].id.clone();
    editor.project.symbol_mut(&root).unwrap().timeline.layers[1]
        .keyframes
        .push(Keyframe {
            frame: 13,
            ..Keyframe::default()
        });
    editor
        .project
        .symbol_mut(&root)
        .unwrap()
        .timeline
        .scripts
        .push(FrameScript {
            layer: Some(accents_layer_id.clone()),
            frame: 13,
            script: Script {
                language: ScriptLanguage::JavaScript,
                source: "trace(\"accent destination\");".into(),
            },
        });
    editor.frame = 13;
    assert!(editor.move_key(2, 0, 13, false));
    assert!(editor.symbol().timeline.key_carries_frame_script(1, 13));
    assert!(editor.symbol().timeline.key_carries_frame_script(2, 13));
    assert_eq!(
        editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .filter(|script| script.frame == 13)
            .map(|script| script.layer.as_deref())
            .collect::<std::collections::HashSet<_>>(),
        std::collections::HashSet::from([
            Some(accents_layer_id.as_str()),
            Some(orbit_layer_id.as_str()),
        ])
    );
    editor.project.validate().unwrap();
}

#[test]
fn empty_actions_targets_have_no_placeholder_hint_and_do_not_create_scripts_until_typed() {
    fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.job.text.clone()),
            egui::Shape::Vec(shapes) => {
                for s in shapes {
                    collect_texts(s, out);
                }
            }
            _ => {}
        }
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.show_panel(crate::workspace::PanelId::Actions);

    // Move to Frame 2 (index 1), which has no FrameScript in `Project::demo()`.
    editor.frame = 1;
    editor.script_target = crate::app::ScriptTarget::Frame;
    let baseline = editor.project.clone();
    assert!(!editor.dirty());
    assert!(!editor.history.can_undo());

    let render = |editor: &mut Editor| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400., 420.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.actions_contents(ui));
            },
        )
    };

    let output = render(&mut editor);
    let mut painted_texts = Vec::new();
    for clipped in &output.shapes {
        collect_texts(&clipped.shape, &mut painted_texts);
    }
    assert!(
        !painted_texts
            .iter()
            .any(|t| t.contains("this.stop()") || t.contains("gotoAndPlay")),
        "empty Frame Actions target must not paint fake this.stop()/gotoAndPlay hint: {painted_texts:?}"
    );
    assert_eq!(editor.project, baseline);
    assert!(!editor.dirty());
    assert!(!editor.history.can_undo());

    // Re-rendering an empty target does not create a script, split a keyframe, dirty the project,
    // or add an Undo step (`R-102` locks new scripts to the project's script language).
    assert_eq!(
        editor.project.effective_script_language(),
        ScriptLanguage::JavaScript
    );
    let _ = render(&mut editor);
    assert_eq!(editor.project, baseline);
    assert!(!editor.dirty());
    assert!(!editor.history.can_undo());

    // Switching the project script language to ActionScript 3.0 still keeps empty Frame 2 free of
    // any FrameScript until real code is typed.
    editor.set_project_script_language(ScriptLanguage::ActionScript3);
    let _ = render(&mut editor);
    assert!(
        !editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .any(|s| s.frame == 1)
    );

    // Typing real code creates the FrameScript in the project's script language (ActionScript3).
    editor.actions_ui.pending = Some(crate::code_tools::CodeCommand::Insert {
        text: "trace(\"hello\");".into(),
        caret: 15,
        import: None,
    });
    let _ = render(&mut editor);
    let created = editor
        .symbol()
        .timeline
        .scripts
        .iter()
        .find(|s| s.frame == 1)
        .expect("typing real code creates FrameScript");
    assert_eq!(created.script.language, ScriptLanguage::ActionScript3);
    assert_eq!(created.script.source, "trace(\"hello\");");
    assert!(editor.dirty());
    assert!(editor.history.can_undo());

    // Deleting the last real code removes the FrameScript entry completely even when language != JavaScript.
    let editor_id = editor.actions_editor_id();
    let mut state = egui::text_edit::TextEditState::default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new(15),
        )));
    state.store(&ctx, editor_id);
    editor.actions_ui.pending = Some(crate::code_tools::CodeCommand::Insert {
        text: String::new(),
        caret: 0,
        import: None,
    });
    let _ = render(&mut editor);
    assert!(
        !editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .any(|s| s.frame == 1),
        "clearing the last real code must remove the FrameScript entry"
    );
}

#[test]
fn layer_owned_frame_scripts_stay_independent_across_actions_move_copy_and_json() {
    use crate::app::ScriptTarget;
    use crate::panels::actions_sidebar::ScriptLocation;

    fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.job.text.clone()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    collect_texts(shape, out);
                }
            }
            _ => {}
        }
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut project = Project::blank();
    project.format_version = 13;
    project.script_language = Some(ScriptLanguage::ActionScript3);
    let root = project.root.clone();
    {
        let timeline = &mut project.symbol_mut(&root).unwrap().timeline;
        timeline.frame_count = 6;
        timeline.layers = vec![
            Layer {
                id: "layer_background".into(),
                name: "Background actions".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            },
            Layer {
                id: "layer_character".into(),
                name: "Character actions".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            },
        ];
        timeline.scripts = vec![
            FrameScript {
                layer: Some("layer_background".into()),
                frame: 0,
                script: Script {
                    language: ScriptLanguage::ActionScript3,
                    source: "var brokenBackground = ;".into(),
                },
            },
            FrameScript {
                layer: Some("layer_character".into()),
                frame: 0,
                script: Script {
                    language: ScriptLanguage::ActionScript3,
                    source: "var brokenCharacter = ;".into(),
                },
            },
        ];
    }
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    editor.show_panel(crate::workspace::PanelId::Actions);
    editor.script_target = ScriptTarget::Frame;
    editor.frame = 0;
    let render = |editor: &mut Editor| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400., 520.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.actions_contents(ui));
            },
        )
    };
    let painted_text = |output: &egui::FullOutput| {
        let mut texts = Vec::new();
        for clipped in &output.shapes {
            collect_texts(&clipped.shape, &mut texts);
        }
        texts.join("\n")
    };

    // Both same-frame scripts have their own row marker and contextual Actions target.
    assert!(editor.symbol().timeline.key_carries_frame_script(0, 0));
    assert!(editor.symbol().timeline.key_carries_frame_script(1, 0));
    assert_eq!(
        editor.current_script_location(),
        Some(ScriptLocation::Frame {
            symbol: root.clone(),
            layer: Some("layer_background".into()),
            frame: 0,
        })
    );
    let background_editor_id = editor.actions_editor_id();
    let background_text = painted_text(&render(&mut editor));
    assert!(background_text.contains("var brokenBackground = ;"));
    assert!(background_text.contains("Background actions : Frame 1"));
    assert!(background_text.contains("Character actions : Frame 1"));

    editor.layer = 1;
    assert_ne!(background_editor_id, editor.actions_editor_id());
    assert_eq!(
        editor.current_script_location(),
        Some(ScriptLocation::Frame {
            symbol: root.clone(),
            layer: Some("layer_character".into()),
            frame: 0,
        })
    );
    let character_text = painted_text(&render(&mut editor));
    assert!(character_text.contains("var brokenCharacter = ;"));

    // Compiler diagnostics retain both layer-aware locations even though the scripts share a frame.
    editor.refresh_compiler_diagnostics();
    for layer in ["layer_background", "layer_character"] {
        let location = ScriptLocation::Frame {
            symbol: root.clone(),
            layer: Some(layer.into()),
            frame: 0,
        };
        assert!(
            editor
                .compiler_errors
                .items
                .iter()
                .any(|item| item.is_error && item.script == Some(location.clone())),
            "missing diagnostic for {location:?}: {:#?}",
            editor.compiler_errors.items
        );
    }

    // Editing Background through the real Actions text command cannot overwrite Character.
    editor.layer = 0;
    let _ = render(&mut editor);
    let mut state = egui::text_edit::TextEditState::default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new("var brokenBackground = ;".chars().count()),
        )));
    state.store(&ctx, editor.actions_editor_id());
    let edited_background = "trace(\"background edited\");";
    editor.actions_ui.pending = Some(crate::code_tools::CodeCommand::Insert {
        text: edited_background.into(),
        caret: edited_background.chars().count(),
        import: None,
    });
    let _ = render(&mut editor);
    assert_eq!(
        editor
            .symbol()
            .timeline
            .frame_script_for_layer(0, 0)
            .unwrap()
            .script
            .source,
        edited_background
    );
    assert_eq!(
        editor
            .symbol()
            .timeline
            .frame_script_for_layer(1, 0)
            .unwrap()
            .script
            .source,
        "var brokenCharacter = ;"
    );
    editor.project.validate().unwrap();
    let after_background_edit = editor.project.clone();

    // Deleting Character through its own Actions editor removes only that layer's script; Undo
    // restores the exact two-script document in one step.
    editor.layer = 1;
    let _ = render(&mut editor);
    let mut state = egui::text_edit::TextEditState::default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(0),
            egui::text::CCursor::new("var brokenCharacter = ;".chars().count()),
        )));
    state.store(&ctx, editor.actions_editor_id());
    editor.actions_ui.pending = Some(crate::code_tools::CodeCommand::Insert {
        text: String::new(),
        caret: 0,
        import: None,
    });
    let _ = render(&mut editor);
    assert!(
        editor
            .symbol()
            .timeline
            .frame_script_for_layer(1, 0)
            .is_none()
    );
    assert_eq!(
        editor
            .symbol()
            .timeline
            .frame_script_for_layer(0, 0)
            .unwrap()
            .script
            .source,
        edited_background
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, after_background_edit);
    editor.project.validate().unwrap();

    // Moving one key carries only its owned script; the neighboring layer's same-frame script
    // stays put. One Undo restores both key and script atomically.
    editor.frame = 2;
    assert!(editor.move_key(0, 0, 2, false));
    assert!(editor.symbol().timeline.key_carries_frame_script(0, 2));
    assert!(editor.symbol().timeline.key_carries_frame_script(1, 0));
    assert!(
        editor
            .symbol()
            .timeline
            .frame_script_for_layer(0, 0)
            .is_none()
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, after_background_edit);

    // Option-drag/copy duplicates only Character's owned script and leaves Background untouched.
    editor.frame = 3;
    assert!(editor.move_key(1, 0, 3, true));
    assert!(editor.symbol().timeline.key_carries_frame_script(0, 0));
    assert!(editor.symbol().timeline.key_carries_frame_script(1, 0));
    assert!(editor.symbol().timeline.key_carries_frame_script(1, 3));
    assert_eq!(
        editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .filter(|script| script.layer.as_deref() == Some("layer_background"))
            .count(),
        1
    );
    assert_eq!(
        editor
            .symbol()
            .timeline
            .scripts
            .iter()
            .filter(|script| script.layer.as_deref() == Some("layer_character"))
            .count(),
        2
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, after_background_edit);

    // Native JSON and the editor's `.nflash` save/reopen path preserve both owners.
    let json = editor.project.to_json().unwrap();
    let from_json = Project::from_json(&json).unwrap();
    assert_eq!(from_json, after_background_edit);
    from_json.validate().unwrap();

    let dir = std::env::temp_dir().join(format!(
        "neoflash_layer_actions_{}_{}",
        std::process::id(),
        root
    ));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("two-layer-frame-scripts.nflash");
    assert!(editor.save_to_path(path.clone()));
    let mut reopened = Editor::from_project(&ctx, Project::blank());
    assert!(reopened.try_open_path(path, &ctx));
    reopened.project.validate().unwrap();
    assert_eq!(reopened.project, after_background_edit);
    assert!(reopened.symbol().timeline.key_carries_frame_script(0, 0));
    assert!(reopened.symbol().timeline.key_carries_frame_script(1, 0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn actions_creation_on_an_exposure_frame_adds_an_ordinary_key_to_the_selected_layer() {
    use crate::app::ScriptTarget;

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let root = project.root.clone();
    {
        let timeline = &mut project.symbol_mut(&root).unwrap().timeline;
        timeline.frame_count = 5;
        timeline.layers[0].id = "lower".into();
        timeline.layers[0].name = "Lower".into();
        timeline.layers.push(Layer {
            id: "selected".into(),
            name: "Selected".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe::default()],
            properties: LayerProperties::default(),
        });
    }
    project.validate().unwrap();
    let baseline = project.clone();

    let mut editor = Editor::from_project(&ctx, project);
    editor.layer = 1;
    editor.frame = 3;
    editor.script_target = ScriptTarget::Frame;
    let render = |editor: &mut Editor| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000., 420.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.actions_contents(ui));
            },
        )
    };

    let _ = render(&mut editor);
    let source = "this.stop();";
    editor.actions_ui.pending = Some(crate::code_tools::CodeCommand::Insert {
        text: source.into(),
        caret: source.chars().count(),
        import: None,
    });
    let _ = render(&mut editor);

    assert_eq!(
        editor.symbol().timeline.layers[0]
            .keyframes
            .iter()
            .map(|key| key.frame)
            .collect::<Vec<_>>(),
        vec![0],
        "the neighboring layer must not be split"
    );
    assert_eq!(
        editor.symbol().timeline.layers[1]
            .keyframes
            .iter()
            .map(|key| key.frame)
            .collect::<Vec<_>>(),
        vec![0, 3]
    );
    let created_key = editor.symbol().timeline.layers[1]
        .keyframes
        .iter()
        .find(|key| key.frame == 3)
        .unwrap();
    assert!(created_key.keyed_properties.is_none());
    assert!(created_key.motion_keys.is_none());
    let created_script = editor
        .symbol()
        .timeline
        .frame_script_for_layer(1, 3)
        .unwrap();
    assert_eq!(created_script.layer.as_deref(), Some("selected"));
    assert_eq!(created_script.script.source, source);
    assert!(editor.symbol().timeline.key_carries_frame_script(1, 3));
    assert!(editor.project.format_version >= 13);
    editor.project.validate().unwrap();

    editor.undo();
    assert_eq!(editor.project, baseline);
    editor.project.validate().unwrap();
}

#[test]
fn actions_creation_inside_motion_preserves_animation_and_owns_an_ordinary_key() {
    use crate::app::ScriptTarget;

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 11;
    let layer_id = project.symbols[0].timeline.layers[0].id.clone();
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![element("moving", rectangle(), 0.0)],
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Motion,
            ..Default::default()
        },
        Keyframe {
            frame: 10,
            elements: vec![element("moving", rectangle(), 100.0)],
            ..Default::default()
        },
    ];
    project.upgrade_format_for_features();
    project.validate().unwrap();
    let baseline = project.clone();
    let poses_before: Vec<_> = (0..=10)
        .map(|frame| sample_layer(&project.symbols[0].timeline.layers[0], frame))
        .collect();

    let mut editor = Editor::from_project(&ctx, project);
    editor.frame = 5;
    editor.script_target = ScriptTarget::Frame;
    let render = |editor: &mut Editor| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000., 420.),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.actions_contents(ui));
            },
        )
    };
    let _ = render(&mut editor);
    let source = "trace('motion action');";
    editor.actions_ui.pending = Some(crate::code_tools::CodeCommand::Insert {
        text: source.into(),
        caret: source.chars().count(),
        import: None,
    });
    let _ = render(&mut editor);

    let timeline = &editor.symbol().timeline;
    let action_key = timeline.layers[0]
        .keyframes
        .iter()
        .find(|key| key.frame == 5)
        .expect("Actions creates a physical key at the selected motion frame");
    assert!(action_key.keyed_properties.is_none());
    assert!(action_key.motion_keys.is_none());
    assert!(timeline.key_carries_frame_script(0, 5));
    assert_eq!(
        timeline.frame_script_for_layer(0, 5).unwrap().layer,
        Some(layer_id)
    );
    let poses_after: Vec<_> = (0..=10)
        .map(|frame| sample_layer(&timeline.layers[0], frame))
        .collect();
    assert_eq!(poses_after, poses_before);
    editor.project.validate().unwrap();

    editor.undo();
    assert_eq!(editor.project, baseline);
    editor.project.validate().unwrap();
}

#[test]
fn t196_distribute_to_keyframes_and_toonmonkey_tween2keys_and_graphic_utilities() {
    let mut project = Project::blank();
    project.symbols.push(Symbol {
        id: "viseme-sym".into(),
        name: "VisemeChart".into(),
        folder: String::new(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 6,
            layers: vec![Layer {
                id: "vl".into(),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    project.symbols.push(Symbol {
        id: "alt-sym".into(),
        name: "AltGraphic".into(),
        folder: String::new(),
        kind: SymbolKind::Graphic,
        timeline: Timeline {
            frame_count: 4,
            layers: vec![Layer {
                id: "al".into(),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });

    let el1 = Element {
        id: "item-1".into(),
        name: "item_1".into(),
        transform: Transform {
            x: 10.0,
            ..Transform::default()
        },
        kind: ElementKind::Instance {
            symbol_id: "viseme-sym".into(),
            playback: InstancePlayback::LoopFrom(1),
        },
        ..Element::default()
    };
    let el2 = Element {
        id: "item-2".into(),
        name: "item_2".into(),
        transform: Transform {
            x: 50.0,
            ..Transform::default()
        },
        kind: ElementKind::Instance {
            symbol_id: "viseme-sym".into(),
            playback: InstancePlayback::Loop,
        },
        ..Element::default()
    };
    let el3 = Element {
        id: "item-3".into(),
        name: "item_3".into(),
        transform: Transform {
            x: 90.0,
            ..Transform::default()
        },
        kind: ElementKind::Instance {
            symbol_id: "viseme-sym".into(),
            playback: InstancePlayback::Loop,
        },
        ..Element::default()
    };
    project.symbols[0].timeline.frame_count = 1;
    project.symbols[0].timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![el1, el2, el3],
        ..Keyframe::default()
    }];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    // 1. Distribute to Keyframes: places 3 selected elements on frames 0, 1, 2 and extends frame_count.
    editor.select_all();
    assert!(editor.can_distribute_to_keyframes());
    assert!(editor.distribute_selection_to_keyframes());
    assert_eq!(editor.symbol().timeline.frame_count, 3);
    let kfs = &editor.symbol().timeline.layers[0].keyframes;
    assert_eq!(kfs.len(), 3);
    assert_eq!(kfs[0].frame, 0);
    assert_eq!(kfs[0].elements.len(), 1);
    assert_eq!(kfs[0].elements[0].id, "item-1");
    assert_eq!(kfs[1].frame, 1);
    assert_eq!(kfs[1].elements.len(), 1);
    assert_eq!(kfs[1].elements[0].id, "item-2");
    assert_eq!(kfs[2].frame, 2);
    assert_eq!(kfs[2].elements.len(), 1);
    assert_eq!(kfs[2].elements[0].id, "item-3");
    editor.project.validate().unwrap();

    // Swap Multiple Symbols across all keyframes on the layer in one Undo step.
    editor.frame = 0;
    editor.select_single_id("item-1".into());
    assert_eq!(
        editor.swap_symbol_across_selection_or_range("alt-sym", true),
        3
    );
    for kf in &editor.symbol().timeline.layers[0].keyframes {
        assert!(matches!(
            &kf.elements[0].kind,
            ElementKind::Instance { symbol_id, .. } if symbol_id == "alt-sym"
        ));
    }
    editor.project.validate().unwrap();
    editor.undo();
    undo_restores(&mut editor, &before);

    // 2. Enter Graphic at Current Frame & Set Graphic Playback (SingleFrame locked to synced frame).
    editor.symbol_mut().timeline.frame_count = 10;
    editor.frame = 3; // key_start = 0, elapsed = 3, LoopFrom(1) on 6-frame graphic -> synced frame = (1 + 3) % 6 = 4
    let before_playback = editor.project.clone();
    editor.select_single_id("item-1".into());
    assert!(editor.can_enter_graphic_at_current_frame());
    assert!(editor.enter_graphic_at_current_frame());
    assert_eq!(editor.symbol_id(), "viseme-sym");
    assert_eq!(editor.frame, 4);
    let root_id = editor.project.root.clone();
    editor.switch_scene(&root_id);
    editor.frame = 3;

    editor.select_single_id("item-1".into());
    assert!(editor.set_selected_graphic_playback(InstancePlayback::SingleFrame(0), true));
    let key3 = editor.symbol().timeline.layers[0].key_at(3).unwrap();
    assert_eq!(
        key3.elements
            .iter()
            .find(|e| e.id == "item-1")
            .unwrap()
            .kind,
        ElementKind::Instance {
            symbol_id: "viseme-sym".into(),
            playback: InstancePlayback::SingleFrame(4),
        }
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before_playback);

    // 3. Tween2Keys (On 2s) and Convert to Keyframes Advanced (step 2, keep ease).
    let mut tween_project = Project::blank();
    tween_project.symbols[0].timeline.frame_count = 20;
    tween_project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![element("a", rectangle(), 0.)],
            tween: Some(Easing::Linear),
            ..Default::default()
        },
        Keyframe {
            frame: 10,
            elements: vec![element("a", rectangle(), 100.)],
            ..Default::default()
        },
    ];
    let mut tween_editor = Editor::from_project(&ctx, tween_project);
    tween_editor.set_tween_easing(&tween_editor.tween_span().unwrap(), Easing::EaseInOut);
    let before_tween2keys = tween_editor.project.clone();
    assert!(tween_editor.tween_to_keys_on_twos());
    let frames_2s: Vec<u32> = tween_editor.symbol().timeline.layers[0]
        .keyframes
        .iter()
        .map(|k| k.frame)
        .collect();
    assert_eq!(frames_2s, vec![0, 2, 4, 6, 8, 10]);
    assert!(
        tween_editor.symbol().timeline.layers[0]
            .keyframes
            .iter()
            .all(|k| k.tween.is_none() && k.keyed_properties.is_none()),
        "Tween2Keys must strip tween metadata so animation plays on 2s"
    );
    tween_editor.project.validate().unwrap();
    undo_restores(&mut tween_editor, &before_tween2keys);

    assert!(tween_editor.convert_to_keyframes_stepped(2, false));
    let kept_ease_kfs = &tween_editor.symbol().timeline.layers[0].keyframes;
    assert_eq!(
        kept_ease_kfs.iter().map(|k| k.frame).collect::<Vec<_>>(),
        vec![0, 2, 4, 6, 8, 10]
    );
    assert_eq!(kept_ease_kfs[0].tween, Some(Easing::EaseInOut));
    assert_eq!(kept_ease_kfs[1].tween, Some(Easing::EaseInOut));
    assert_eq!(kept_ease_kfs[5].tween, None);
    tween_editor.project.validate().unwrap();
    undo_restores(&mut tween_editor, &before_tween2keys);
}

#[test]
fn t199_distribute_is_single_layer_and_preserves_occupied_destination() {
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 3;
    project.symbols[0].timeline.layers = vec![
        Layer {
            id: "source-layer".into(),
            name: "Source".into(),
            visible: true,
            locked: false,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    elements: vec![
                        element("first", rectangle(), 0.0),
                        element("second", rectangle(), 20.0),
                    ],
                    ..Keyframe::default()
                },
                Keyframe {
                    frame: 1,
                    elements: vec![element("destination-art", rectangle(), 40.0)],
                    label: "occupied".into(),
                    ..Keyframe::default()
                },
            ],
            properties: LayerProperties::default(),
        },
        Layer {
            id: "other-layer".into(),
            name: "Other".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                elements: vec![element("other", rectangle(), 80.0)],
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        },
    ];
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);

    editor.set_selection(vec![
        crate::selection::SelectionTarget {
            layer: "source-layer".into(),
            element: "first".into(),
        },
        crate::selection::SelectionTarget {
            layer: "other-layer".into(),
            element: "other".into(),
        },
    ]);
    let before_cross_layer = editor.project.clone();
    assert!(!editor.can_distribute_to_keyframes());
    assert!(!editor.distribute_selection_to_keyframes());
    assert_eq!(editor.project, before_cross_layer);

    editor.set_selection(vec![
        crate::selection::SelectionTarget {
            layer: "source-layer".into(),
            element: "first".into(),
        },
        crate::selection::SelectionTarget {
            layer: "source-layer".into(),
            element: "second".into(),
        },
    ]);
    let before_distribute = editor.project.clone();
    assert!(editor.distribute_selection_to_keyframes());
    let destination = editor.symbol().timeline.layers[0].key_at(1).unwrap();
    assert_eq!(destination.label, "occupied");
    assert_eq!(
        destination
            .elements
            .iter()
            .map(|element| element.id.as_str())
            .collect::<Vec<_>>(),
        vec!["destination-art", "second"]
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before_distribute);
    editor.project.validate().unwrap();
}

#[test]
fn t199_stepped_keys_preserve_exact_metadata_without_cloning_it_to_generated_frames() {
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 5;
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![element("animated", rectangle(), 0.0)],
            tween: Some(Easing::EaseInOut),
            label: "authored start".into(),
            camera: Some(CameraPose {
                x: 12.0,
                ..CameraPose::default()
            }),
            perspective_grid: Some(PerspectiveGridSpec {
                enabled: true,
                ..PerspectiveGridSpec::default()
            }),
            work_area: Some(PreviewWorkArea {
                enabled: true,
                in_frame: 0,
                out_frame: 4,
                skip_nth_frame: 1,
            }),
            markers: vec![TimelineMarker {
                id: "marker-start".into(),
                frame: 0,
                duration_frames: 2,
                name: "Beat".into(),
                comment: "Keep me".into(),
                color_tag: Some("blue".into()),
                cue_point_parameters: Default::default(),
            }],
            filters: vec![FilterSpec::Blur {
                blur_x: 4.0,
                blur_y: 2.0,
                quality: 1,
            }],
            ..Keyframe::default()
        },
        Keyframe {
            frame: 4,
            elements: vec![element("animated", rectangle(), 100.0)],
            label: "authored end".into(),
            camera: Some(CameraPose {
                y: 8.0,
                ..CameraPose::default()
            }),
            ..Keyframe::default()
        },
    ];
    project.upgrade_format_for_features();
    project.validate().unwrap();
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    assert!(editor.tween_to_keys_on_twos());
    let layer = &editor.symbol().timeline.layers[0];
    let start = layer.keyframes.iter().find(|key| key.frame == 0).unwrap();
    assert_eq!(start.label, "authored start");
    assert_eq!(
        start.camera,
        before.symbols[0].timeline.layers[0].keyframes[0].camera
    );
    assert_eq!(
        start.perspective_grid,
        before.symbols[0].timeline.layers[0].keyframes[0].perspective_grid
    );
    assert_eq!(
        start.work_area,
        before.symbols[0].timeline.layers[0].keyframes[0].work_area
    );
    assert_eq!(
        start.markers,
        before.symbols[0].timeline.layers[0].keyframes[0].markers
    );
    assert!(
        start.filters.is_empty(),
        "ED-60: keyframe filters already baked onto start.elements must be cleared so evaluation never applies them twice"
    );
    assert_eq!(
        sample_layer(layer, 0)[0].filters,
        before.symbols[0].timeline.layers[0].keyframes[0].filters
    );
    assert!(start.tween.is_none());

    let generated = layer.keyframes.iter().find(|key| key.frame == 2).unwrap();
    assert!(generated.label.is_empty());
    assert!(generated.camera.is_none());
    assert!(generated.perspective_grid.is_none());
    assert!(generated.work_area.is_none());
    assert!(generated.markers.is_empty());
    assert!(generated.filters.is_empty());

    let end = layer.keyframes.iter().find(|key| key.frame == 4).unwrap();
    assert_eq!(end.label, "authored end");
    assert_eq!(
        end.camera,
        before.symbols[0].timeline.layers[0].keyframes[1].camera
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before);
}

#[test]
fn t199_empty_layer_cleanup_preserves_all_semantic_keyframe_content() {
    let mut project = Project::blank();
    project.resources.push(
        ResourceUnit::from_bytes(
            "video-resource",
            "video/clip.mp4",
            "video/mp4",
            b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2avc1mp41",
        )
        .unwrap(),
    );
    project.symbols[0].timeline.layers = vec![
        Layer {
            id: "video-layer".into(),
            name: "Video".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                video: Some(TimelineVideoSpan {
                    resource: "video-resource".into(),
                    sync: VideoSyncMode::Stream,
                    deployment: VideoDeploymentMode::Embedded,
                    external_path: None,
                    stream_url: None,
                    start_offset_ms: 0,
                    end_offset_ms: None,
                    loop_video: false,
                    muted: false,
                    cue_points: Vec::new(),
                }),
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        },
        Layer {
            id: "metadata-layer".into(),
            name: "Metadata".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                camera: Some(CameraPose::default()),
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        },
        Layer {
            id: "empty-layer".into(),
            name: "Empty".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe::default()],
            properties: LayerProperties::default(),
        },
    ];
    project.upgrade_format_for_features();
    project.validate().unwrap();
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    assert_eq!(editor.delete_empty_layers(), 1);
    let ids = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .map(|layer| layer.id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(ids, vec!["video-layer", "metadata-layer"]);
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before);
}

#[test]
fn t199_actions_helper_does_not_repurpose_content_and_uses_document_language() {
    let mut project = Project::blank();
    project.sources.push(SourceUnit {
        id: "as2-main".into(),
        path: "Main.as".into(),
        language: ScriptLanguage::ActionScript2,
        source: String::new(),
    });
    project.symbols[0].timeline.frame_count = 2;
    project.symbols[0].timeline.layers[0].name = "actions".into();
    project.symbols[0].timeline.layers[0].visible = false;
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(element("real-art", rectangle(), 0.0));
    project.upgrade_format_for_features();
    project.format_version = project.format_version.max(2);
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    assert!(editor.add_actions_and_stop_layer());
    let original = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .find(|layer| layer.id == before.symbols[0].timeline.layers[0].id)
        .unwrap();
    assert_eq!(original, &before.symbols[0].timeline.layers[0]);
    let action_layer = editor.symbol().timeline.layers.last().unwrap();
    assert_eq!(action_layer.name, "actions 2");
    assert!(action_layer.locked && action_layer.visible);
    assert_eq!(
        editor.symbol().timeline.scripts[0].script.language,
        ScriptLanguage::ActionScript2
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before);
}

#[test]
fn t196_putney_copy_apply_ease_pixel_snap_reverse_order_and_layer_cleanup() {
    let mut project = Project::blank();
    project.symbols.push(Symbol {
        id: "hero-sym".into(),
        name: "HeroCharacter".into(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            frame_count: 1,
            layers: vec![Layer {
                id: "hl".into(),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe::default()],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });

    let custom_ease = Easing::CubicBezier {
        x1: 0.2,
        y1: 0.8,
        x2: 0.3,
        y2: 1.0,
    };
    let inst_a = Element {
        id: "hero-inst".into(),
        name: String::new(),
        transform: Transform {
            x: 12.34,
            y: 56.78,
            ..Transform::default()
        },
        kind: ElementKind::Instance {
            symbol_id: "hero-sym".into(),
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    };
    let raw_path = Element {
        id: "raw-path".into(),
        name: "ground_line".into(),
        transform: Transform::default(),
        kind: ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: 1.2, y: 3.7 },
                PathCommand::LineTo { x: 10.6, y: 20.1 },
            ],
            fill_rule: FillRule::NonZero,
            fill: [0; 4],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        ..Element::default()
    };
    let top_rect = Element {
        id: "top-rect".into(),
        name: "badge".into(),
        transform: Transform {
            x: 99.6,
            y: -4.2,
            ..Transform::default()
        },
        kind: rectangle(),
        ..Element::default()
    };

    project.symbols[0].timeline.frame_count = 11;
    project.symbols[0].timeline.layers = vec![
        Layer {
            id: "layer-1".into(),
            name: "Layer 1".into(),
            visible: true,
            locked: false,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    elements: vec![inst_a.clone(), raw_path, top_rect],
                    tween: Some(custom_ease),
                    tween_kind: TweenKind::Classic,
                    ..Keyframe::default()
                },
                Keyframe {
                    frame: 10,
                    elements: vec![inst_a.clone()],
                    ..Keyframe::default()
                },
            ],
            properties: LayerProperties::default(),
        },
        Layer {
            id: "layer-2".into(),
            name: "Layer 2".into(),
            visible: true,
            locked: false,
            keyframes: vec![
                Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "second-el".into(),
                        name: "PropsBox".into(),
                        transform: Transform::default(),
                        kind: rectangle(),
                        ..Element::default()
                    }],
                    tween: Some(Easing::Linear),
                    tween_kind: TweenKind::Classic,
                    ..Keyframe::default()
                },
                Keyframe {
                    frame: 10,
                    elements: vec![Element {
                        id: "second-el".into(),
                        name: "PropsBox".into(),
                        transform: Transform {
                            x: 40.0,
                            ..Transform::default()
                        },
                        kind: rectangle(),
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                },
            ],
            properties: LayerProperties::default(),
        },
        Layer {
            id: "layer-empty".into(),
            name: "Layer 3".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe::default()],
            properties: LayerProperties::default(),
        },
    ];

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();

    // 1. Copy Ease from Layer 1 and Apply Ease to Layer 2.
    editor.layer = 0;
    editor.frame = 0;
    assert!(editor.copy_active_keyframe_ease());
    editor.layer = 1;
    assert_eq!(editor.apply_copied_ease_to_selection(), 1);
    assert_eq!(
        editor.symbol().timeline.layers[1].keyframes[0].tween,
        Some(custom_ease)
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // 2. Pixel Snap rounds transform.x/y and raw path vertices with zero transform.
    editor.layer = 0;
    editor.frame = 0;
    editor.clear_selection();
    assert_eq!(editor.pixel_snap_selection(), 4);
    let k0 = &editor.symbol().timeline.layers[0].keyframes[0];
    assert_eq!(k0.elements[0].transform.x, 12.0);
    assert_eq!(k0.elements[0].transform.y, 57.0);
    assert_eq!(
        k0.elements[1].kind,
        ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: 1.0, y: 4.0 },
                PathCommand::LineTo { x: 11.0, y: 20.0 },
            ],
            fill_rule: FillRule::NonZero,
            fill: [0; 4],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        }
    );
    assert_eq!(k0.elements[2].transform.x, 100.0);
    assert_eq!(k0.elements[2].transform.y, -4.0);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // 3. Reverse stacking order of selected elements on Layer 1.
    editor.set_selection(vec![
        crate::selection::SelectionTarget {
            layer: "layer-1".into(),
            element: "hero-inst".into(),
        },
        crate::selection::SelectionTarget {
            layer: "layer-1".into(),
            element: "top-rect".into(),
        },
    ]);
    assert!(editor.reverse_selected_elements_order());
    let ids: Vec<&str> = editor.symbol().timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .map(|e| e.id.as_str())
        .collect();
    assert_eq!(ids, vec!["top-rect", "raw-path", "hero-inst"]);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // 4. Delete empty layers, Rename layers from content, and Add actions & stop() layer.
    assert_eq!(editor.delete_empty_layers(), 1);
    assert_eq!(editor.symbol().timeline.layers.len(), 2);
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    assert_eq!(editor.rename_layers_from_content(), 2);
    assert_eq!(editor.symbol().timeline.layers[0].name, "HeroCharacter");
    assert_eq!(editor.symbol().timeline.layers[1].name, "PropsBox");
    assert_eq!(editor.symbol().timeline.layers[2].name, "Layer 3");
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    assert!(editor.add_actions_and_stop_layer());
    let top_layer = editor.symbol().timeline.layers.last().unwrap();
    assert_eq!(top_layer.name, "actions");
    assert!(top_layer.locked);
    let stop_script = editor
        .symbol()
        .timeline
        .scripts
        .iter()
        .find(|s| s.frame == 10)
        .expect("stop() script on last frame");
    assert_eq!(stop_script.script.source, "stop();");
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}

#[test]
fn selected_range_easing_updates_every_editable_tween_start_in_one_undo() {
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 40;
    let make_layer = |id: &str, visible: bool, locked: bool| Layer {
        id: id.into(),
        name: id.into(),
        visible,
        locked,
        keyframes: [0, 10, 20, 30]
            .into_iter()
            .map(|frame| Keyframe {
                frame,
                elements: vec![element(&format!("{id}-item"), rectangle(), frame as f64)],
                tween: Some(Easing::EaseIn),
                ..Keyframe::default()
            })
            .collect(),
        properties: LayerProperties::default(),
    };
    project.symbols[0].timeline.layers = vec![
        make_layer("first", true, false),
        make_layer("second", true, false),
        make_layer("locked", true, true),
        make_layer("hidden", false, false),
    ];
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    editor.select_frame_range(FrameRange {
        layers: vec![
            "first".into(),
            "second".into(),
            "locked".into(),
            "hidden".into(),
        ],
        start: 0,
        end: 25,
    });

    assert_eq!(editor.set_selected_tween_ease(Easing::EaseOut, None), 6);
    for layer in &editor.symbol().timeline.layers[..2] {
        assert!(
            layer
                .keyframes
                .iter()
                .filter(|key| key.frame <= 20)
                .all(|key| key.tween == Some(Easing::EaseOut))
        );
        assert_eq!(layer.keyframes[3].tween, Some(Easing::EaseIn));
    }
    for layer in &editor.symbol().timeline.layers[2..] {
        assert!(
            layer
                .keyframes
                .iter()
                .all(|key| key.tween == Some(Easing::EaseIn))
        );
    }
    editor.project.validate().unwrap();
    let reopened = Project::from_json(&editor.project.to_json().unwrap()).unwrap();
    assert_eq!(reopened, editor.project);
    undo_restores(&mut editor, &before);
}

#[test]
fn selected_range_base_easing_preserves_explicit_motion_object_curves() {
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 12;
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![element("clip", rectangle(), 0.0)],
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Motion,
            motion_tracks: vec![MotionTrackOverride {
                element_id: "clip".into(),
                easing: Some(Easing::EaseIn),
                property_eases: Some(vec![(TweenProperty::X, Easing::Bounce)]),
                ..MotionTrackOverride::new("clip")
            }],
            ..Keyframe::default()
        },
        Keyframe {
            frame: 10,
            elements: vec![element("clip", rectangle(), 100.0)],
            ..Keyframe::default()
        },
    ];
    let layer_id = project.symbols[0].timeline.layers[0].id.clone();
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    editor.select_frame_range(FrameRange {
        layers: vec![layer_id],
        start: 0,
        end: 5,
    });
    assert_eq!(editor.set_selected_tween_ease(Easing::EaseOut, None), 1);
    let start = &editor.symbol().timeline.layers[0].keyframes[0];
    assert_eq!(start.tween, Some(Easing::EaseOut));
    assert_eq!(
        start.motion_easing_for("clip"),
        Easing::EaseIn,
        "a range-level base edit must not overwrite an explicit object track"
    );
    assert_eq!(
        start.motion_property_ease_for("clip", TweenProperty::X),
        Easing::Bounce,
        "a base-ease edit must preserve explicit per-property curves"
    );
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}

#[test]
fn selected_range_motion_easing_updates_one_object_across_spans_only() {
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 35;
    project.symbols[0].timeline.layers[0].keyframes = [0, 10, 20, 30]
        .into_iter()
        .map(|frame| Keyframe {
            frame,
            elements: vec![
                element("clip", rectangle(), frame as f64),
                element("sibling", rectangle(), frame as f64 + 100.0),
            ],
            tween: (frame < 30).then_some(Easing::Linear),
            tween_kind: TweenKind::Motion,
            motion_tracks: if frame < 30 {
                vec![
                    MotionTrackOverride {
                        element_id: "clip".into(),
                        easing: Some(Easing::EaseIn),
                        property_eases: Some(vec![(TweenProperty::X, Easing::Bounce)]),
                        ..MotionTrackOverride::new("clip")
                    },
                    MotionTrackOverride {
                        element_id: "sibling".into(),
                        easing: Some(Easing::Elastic),
                        ..MotionTrackOverride::new("sibling")
                    },
                ]
            } else {
                vec![]
            },
            ..Keyframe::default()
        })
        .collect();
    let layer_id = project.symbols[0].timeline.layers[0].id.clone();
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    editor.select_single_id("clip".into());
    editor.select_frame_range(FrameRange {
        layers: vec![layer_id],
        start: 0,
        end: 15,
    });
    let span = editor.motion_tween_span().expect("selected Motion span");
    assert_eq!(
        editor.set_selected_motion_tween_ease(&span, Easing::EaseOut, None),
        2
    );

    let layer = &editor.symbol().timeline.layers[0];
    for key in &layer.keyframes[..2] {
        assert_eq!(key.motion_easing_for("clip"), Easing::EaseOut);
        assert_eq!(key.motion_easing_for("sibling"), Easing::Elastic);
        assert_eq!(
            key.motion_property_ease_for("clip", TweenProperty::X),
            Easing::Bounce
        );
    }
    assert_eq!(layer.keyframes[2].motion_easing_for("clip"), Easing::EaseIn);
    editor.project.validate().unwrap();
    let reopened = Project::from_json(&editor.project.to_json().unwrap()).unwrap();
    assert_eq!(reopened, editor.project);
    undo_restores(&mut editor, &before);
}

#[test]
fn t201_native_stage_video_decoding_play_pause_scrub_trims_and_portable_external_save_reopen() {
    use neoflash_core::timeline_video::{TimelineVideoSpan, VideoSyncMode};
    use neoflash_export::encode_deterministic_mp4_rgba_frames;

    let w = 8u32;
    let h = 8u32;
    let colors: [[u8; 4]; 4] = [
        [255, 0, 0, 255],
        [0, 255, 0, 255],
        [0, 0, 255, 255],
        [255, 255, 0, 255],
    ];
    let raw_frames: Vec<Vec<u8>> = colors
        .into_iter()
        .map(|c| {
            let mut buf = Vec::with_capacity((w * h * 4) as usize);
            for _ in 0..(w * h) {
                buf.extend_from_slice(&c);
            }
            buf
        })
        .collect();
    let frame_refs: Vec<&[u8]> = raw_frames.iter().map(Vec::as_slice).collect();
    let mp4_bytes = encode_deterministic_mp4_rgba_frames(w, h, 10, &frame_refs);

    let mut project = Project::blank();
    project.fps = 10;
    project.resources.push(
        ResourceUnit::from_bytes("vid_1", "clips/four.mp4", "video/mp4", &mp4_bytes)
            .expect("video resource"),
    );
    let root_id = project.root.clone();
    {
        let root = project.symbol_mut(&root_id).unwrap();
        root.timeline.frame_count = 4;
        let kf = &mut root.timeline.layers[0].keyframes[0];
        kf.frame = 0;
        kf.video = Some(TimelineVideoSpan::embedded("vid_1"));
        kf.elements = vec![Element {
            id: "stage_video".into(),
            name: "video_mc".into(),
            transform: Transform {
                x: 12.0,
                y: 16.0,
                scale_x: 2.0,
                scale_y: 2.0,
                ..Transform::default()
            },
            kind: ElementKind::Video {
                width: 8.0,
                height: 8.0,
            },
            ..Element::default()
        }];
    }
    project.upgrade_format_for_features();
    project.validate().expect("valid project");

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);

    // 1. Scrubbing frames 0..4 resolves distinct decoded RGBA frames on the native Stage.
    for (frame_idx, expected_color) in colors.into_iter().enumerate() {
        editor.frame = frame_idx as u32;
        editor
            .video_textures
            .begin_frame(&editor.project, None, editor.history.revision());
        let scene = editor.current_authored_scene(true);
        let draw = &scene.draws[0];
        let placement = editor
            .resolve_stage_video_placement(&draw.item)
            .expect("resolved video placement");
        let (decoded_idx, decoded_frame) = editor
            .video_textures
            .frame_for_placement(&editor.project, None, &placement)
            .expect("decoded frame");
        assert_eq!(decoded_idx, frame_idx);
        assert_eq!(&decoded_frame.image.rgba[0..4], &expected_color);
        let tex_id = editor
            .video_textures
            .texture_for_placement(
                &ctx,
                &editor.project,
                None,
                &placement,
                draw.item.color_transform,
            )
            .expect("uploaded stage texture");
        let (color_img, _) = editor
            .video_textures
            .image(tex_id)
            .expect("cached ColorImage");
        assert_eq!(color_img.pixels[0].to_array(), expected_color);
    }

    // 2. Play -> tick -> Pause with Event sync. Event video keeps running independently;
    // the later Stop keyframe still stops and retains its last presented frame.
    {
        let root = editor.project.symbol_mut(&root_id).unwrap();
        let el = root.timeline.layers[0].keyframes[0].elements[0].clone();
        let mut ev_span = TimelineVideoSpan::embedded("vid_1");
        ev_span.sync = VideoSyncMode::Event;
        ev_span.start_offset_ms = 100;
        ev_span.end_offset_ms = Some(300);
        ev_span.loop_video = false;
        root.timeline.layers[0].keyframes[0].video = Some(ev_span);
        let mut stop_span = TimelineVideoSpan::embedded("vid_1");
        stop_span.sync = VideoSyncMode::Stop;
        root.timeline.layers[0].keyframes.push(Keyframe {
            frame: 2,
            elements: vec![el],
            video: Some(stop_span),
            ..Keyframe::default()
        });
    }
    editor.frame = 0;
    editor.playing = true;
    editor.pump_timeline_video();
    let scene_f0 = editor.current_authored_scene(true);
    let p0 = editor
        .resolve_stage_video_placement(&scene_f0.draws[0].item)
        .expect("placement at f0");
    assert_eq!(p0.time_ms, 100);
    assert!(p0.playing);

    // Tick once to frame 1 (Event stream advances by 100ms -> 200ms = Blue):
    editor.tick_authored_preview();
    assert_eq!(editor.frame, 1);
    // Pause transport and verify the independent Event stream remains active on Stage:
    editor.playing = false;
    editor.pump_timeline_video();
    let scene_paused = editor.current_authored_scene(true);
    let p_paused = editor
        .resolve_stage_video_placement(&scene_paused.draws[0].item)
        .expect("retained paused placement");
    assert!(p_paused.playing);
    assert!(p_paused.time_ms >= 200);
    let paused_time_ms = p_paused.time_ms;
    let (_, paused_frame) = editor
        .video_textures
        .frame_for_placement(&editor.project, None, &p_paused)
        .expect("decoded paused frame");
    assert_eq!(&paused_frame.image.rgba[0..4], &[0, 0, 255, 255]);

    // Resume and tick onto frame 2 (Stop keyframe retains Blue at 200ms and marks stopped):
    editor.playing = true;
    editor.tick_authored_preview();
    assert_eq!(editor.frame, 2);
    let scene_stop = editor.current_authored_scene(true);
    let p_stop = editor
        .resolve_stage_video_placement(&scene_stop.draws[0].item)
        .expect("retained stopped placement");
    assert!(p_stop.stopped);
    assert!(!p_stop.playing);
    assert_eq!(p_stop.time_ms, paused_time_ms);

    // 3. External video deployment preserves path portability across save/reopen:
    let dir = std::env::temp_dir().join(format!("neoflash-t201-editor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("media")).unwrap();
    let rel_path = "media/portable.mp4";
    std::fs::write(dir.join(rel_path), &mp4_bytes).unwrap();

    editor.playing = false;
    editor.reset_authored_preview();
    editor.project.resources[0] =
        ResourceUnit::from_bytes("vid_1", rel_path, "video/mp4", &[]).unwrap();
    {
        let root = editor.project.symbol_mut(&root_id).unwrap();
        root.timeline.layers[0].keyframes.truncate(1);
        let ext_span = TimelineVideoSpan::external("vid_1", rel_path);
        root.timeline.layers[0].keyframes[0].video = Some(ext_span);
    }
    editor.project.upgrade_format_for_features();
    let project_file = dir.join("portable_video.nflash");
    let json_text = editor.project.to_json().expect("serialize project");
    assert!(
        !json_text.contains(&dir.to_string_lossy().to_string()),
        "serialized .nflash must remain 100% path-portable"
    );
    std::fs::write(&project_file, &json_text).unwrap();

    let reopened_project = Project::from_json(&std::fs::read_to_string(&project_file).unwrap())
        .expect("reopen project");
    let mut reopened = Editor::from_project(&ctx, reopened_project);
    // Imported FLA/XFL/SWF documents keep their source in `import_source` until the first native
    // Save As. External media must still resolve beside that tracked source.
    reopened.path = None;
    reopened.import_source = Some(project_file);
    reopened.frame = 2;
    let base_dir = reopened
        .tracked_disk_path()
        .and_then(std::path::Path::parent)
        .map(std::path::Path::to_path_buf);
    reopened.video_textures.begin_frame(
        &reopened.project,
        base_dir.as_deref(),
        reopened.history.revision(),
    );
    let reopened_scene = reopened.current_authored_scene(true);
    let reopened_placement = reopened
        .resolve_stage_video_placement(&reopened_scene.draws[0].item)
        .expect("reopened placement");
    let (reopened_idx, reopened_frame) = reopened
        .video_textures
        .frame_for_placement(&reopened.project, base_dir.as_deref(), &reopened_placement)
        .expect("decode external video relative to reopened project dir");
    assert_eq!(reopened_idx, 2);
    assert_eq!(&reopened_frame.image.rgba[0..4], &[0, 0, 255, 255]);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t204_swf_runtime_display_list_projects_onto_stage_across_seek_step_restart_and_save_reopen() {
    let swf_tag = |out: &mut Vec<u8>, code: u16, payload: &[u8]| {
        if payload.len() < 0x3f {
            let hdr = (code << 6) | (payload.len() as u16);
            out.extend_from_slice(&hdr.to_le_bytes());
        } else {
            let hdr = (code << 6) | 0x3f;
            out.extend_from_slice(&hdr.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        }
        out.extend_from_slice(payload);
    };
    let build_swf = |version: u8, frame_count: u16, tags: &[u8]| -> Vec<u8> {
        // RECT (0..8000, 0..6000 twips = 400x300 px), nbits = 15 -> 9 bytes:
        // 01111_000 (0x78), 0x00, 0x03, 0xE8, 0x00, 0x00, 0x0B, 0xB8, 0x00
        let rect = [0x78, 0x00, 0x03, 0xE8, 0x00, 0x00, 0x0B, 0xB8, 0x00];
        let mut body = Vec::new();
        body.extend_from_slice(&rect);
        body.extend_from_slice(&[0x00, 24]); // 24 fps
        body.extend_from_slice(&frame_count.to_le_bytes());
        body.extend_from_slice(tags);
        body.extend_from_slice(&0_u16.to_le_bytes()); // End tag
        let file_len = (8 + body.len()) as u32;
        let mut out = vec![b'F', b'W', b'S', version];
        out.extend_from_slice(&file_len.to_le_bytes());
        out.extend_from_slice(&body);
        out
    };
    // Minimal DefineShape (id = 1): 20x20px (400x400 twips) red square
    let shape1_payload: Vec<u8> = vec![
        0x01, 0x00, // shape_id = 1
        0x70, 0x00, 0x0C, 0x80, 0x00, 0x01, 0x90,
        0x00, // bounds 0..400, 0..400 twips (nbits=14)
        0x01, // 1 fill style
        0x00, 0xFF, 0x20, 0x20, // solid RGB red
        0x00, // 0 line styles
        0x10, // num_fill_bits=1, num_line_bits=0
        0x14, 0x25, 0x9F, 0x20, 0x32, 0x02, 0x58, 0xCF, 0xFF, 0x9C, 0xE6, 0x7F, 0x00,
    ];
    let translate_zero_matrix = [0x00_u8]; // has_scale=0, has_rotate=0, n_translate_bits=0

    let push_set_prop = |buf: &mut Vec<u8>, target: &str, prop_idx: i32, val: i32| {
        buf.push(0x96); // ActionPush
        let mut p = Vec::new();
        p.push(0x00);
        p.extend_from_slice(target.as_bytes());
        p.push(0);
        p.push(0x07);
        p.extend_from_slice(&prop_idx.to_le_bytes());
        p.push(0x07);
        p.extend_from_slice(&val.to_le_bytes());
        buf.extend_from_slice(&(p.len() as u16).to_le_bytes());
        buf.extend_from_slice(&p);
        buf.push(0x23); // ActionSetProperty
    };
    let push_trace = |buf: &mut Vec<u8>, msg: &str| {
        buf.push(0x96);
        let mut p = Vec::new();
        p.push(0x00);
        p.extend_from_slice(msg.as_bytes());
        p.push(0);
        buf.extend_from_slice(&(p.len() as u16).to_le_bytes());
        buf.extend_from_slice(&p);
        buf.push(0x26); // ActionTrace
    };

    // --- Fixture 1: Bounded AVM1 SWF (3 frames, mask clip_depth, PlaceObject3 filter+blend, nested sprite, SetProperty) ---
    let mut avm1_tags = Vec::new();
    swf_tag(&mut avm1_tags, 2, &shape1_payload);

    // DefineSprite 2 (1 frame placing shape 1 at (0,0)):
    let mut sprite2 = Vec::new();
    sprite2.extend_from_slice(&2_u16.to_le_bytes());
    sprite2.extend_from_slice(&1_u16.to_le_bytes());
    let mut po2_inner = vec![0x06]; // HasMatrix | HasCharacter
    po2_inner.extend_from_slice(&1_u16.to_le_bytes());
    po2_inner.extend_from_slice(&1_u16.to_le_bytes());
    po2_inner.extend_from_slice(&translate_zero_matrix);
    swf_tag(&mut sprite2, 26, &po2_inner);
    swf_tag(&mut sprite2, 1, &[]);
    swf_tag(&mut sprite2, 0, &[]);
    swf_tag(&mut avm1_tags, 39, &sprite2);

    // Frame 0: PlaceObject2 mask shape 1 at depth 1 with clip_depth = 2
    let mut po2_mask = vec![0x46]; // HasClipDepth | HasMatrix | HasCharacter
    po2_mask.extend_from_slice(&1_u16.to_le_bytes());
    po2_mask.extend_from_slice(&1_u16.to_le_bytes());
    po2_mask.extend_from_slice(&translate_zero_matrix);
    po2_mask.extend_from_slice(&2_u16.to_le_bytes());
    swf_tag(&mut avm1_tags, 26, &po2_mask);

    // Frame 0: PlaceObject3 sprite 2 ("actor") at depth 2 with BlurFilter + BlendMode::Multiply
    let mut po3_actor = vec![0x26, 0x03]; // HasName|HasMatrix|HasCharacter, HasBlendMode|HasFilterList
    po3_actor.extend_from_slice(&2_u16.to_le_bytes());
    po3_actor.extend_from_slice(&2_u16.to_le_bytes());
    po3_actor.extend_from_slice(&translate_zero_matrix);
    po3_actor.extend_from_slice(b"actor\0");
    po3_actor.push(1); // 1 filter
    po3_actor.push(1); // BlurFilter
    po3_actor.extend_from_slice(&((4i32 << 16).to_le_bytes()));
    po3_actor.extend_from_slice(&((6i32 << 16).to_le_bytes()));
    po3_actor.push(1 << 3);
    po3_actor.push(3); // BlendMode::Multiply
    swf_tag(&mut avm1_tags, 70, &po3_actor);

    // Frame 0 DoAction: actor._x = 75, actor._y = 95, actor._xscale = 200, actor._alpha = 40, trace("avm1_stage_f0")
    let mut act0 = Vec::new();
    push_set_prop(&mut act0, "actor", 0, 75);
    push_set_prop(&mut act0, "actor", 1, 95);
    push_set_prop(&mut act0, "actor", 2, 200);
    push_set_prop(&mut act0, "actor", 6, 40);
    push_trace(&mut act0, "avm1_stage_f0");
    act0.push(0x00);
    swf_tag(&mut avm1_tags, 12, &act0);
    swf_tag(&mut avm1_tags, 1, &[]); // ShowFrame 0

    // Frame 1 DoAction: actor._visible = 0, trace("avm1_stage_f1")
    let mut act1 = Vec::new();
    push_set_prop(&mut act1, "actor", 7, 0);
    push_trace(&mut act1, "avm1_stage_f1");
    act1.push(0x00);
    swf_tag(&mut avm1_tags, 12, &act1);
    swf_tag(&mut avm1_tags, 1, &[]); // ShowFrame 1

    // Frame 2 DoAction: actor._visible = 1, actor._x = 180, actor._alpha = 100, unsupported opcode 0xFE, trace("avm1_stage_f2")
    let mut act2 = Vec::new();
    push_set_prop(&mut act2, "actor", 7, 1);
    push_set_prop(&mut act2, "actor", 0, 180);
    push_set_prop(&mut act2, "actor", 6, 100);
    act2.push(0xFE);
    push_trace(&mut act2, "avm1_stage_f2");
    act2.push(0x00);
    swf_tag(&mut avm1_tags, 12, &act2);
    swf_tag(&mut avm1_tags, 1, &[]); // ShowFrame 2

    let avm1_swf = build_swf(8, 3, &avm1_tags);
    let dir = std::env::temp_dir().join(format!("neoflash-t204-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let avm1_path = dir.join("avm1_fixture.swf");
    std::fs::write(&avm1_path, &avm1_swf).unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.open_path(avm1_path.clone(), &ctx);
    editor.project.validate().unwrap();
    assert!(editor.has_swf_bytecode_source());

    let authored_before = editor.project.clone();
    let saved_before = editor.saved_project.clone();
    let dirty_before = editor.dirty();
    assert!(!editor.history.can_undo());

    // Frame 0 on Stage reflects runtime DoAction mutations (_x=75, _y=95, _xscale=200, _alpha=40), mask clip, and Multiply blend:
    let scene0 = editor.current_authored_scene(true);
    assert_eq!(scene0.draws.len(), 1);
    assert!(!scene0.clips.is_empty());
    assert!(scene0.has_blend_modes());
    assert!((scene0.draws[0].item.transform[4] - 75.0).abs() < 1e-3);
    assert!((scene0.draws[0].item.transform[5] - 95.0).abs() < 1e-3);
    assert!((scene0.draws[0].item.transform[0] - 2.0).abs() < 1e-3);
    assert!((scene0.draws[0].item.alpha - 0.4).abs() < 1e-3);

    // Step forward to frame 1 (`step_swf_preview(1)`): actor._visible = false -> 0 draws on Stage
    let state1 = editor.step_swf_preview(1).expect("step to frame 1");
    assert_eq!(state1.frame, 1);
    assert_eq!(editor.frame, 1);
    let scene1 = editor.current_authored_scene(true);
    assert!(scene1.draws.is_empty());

    // Step forward to frame 2 (`seek_frame(2)`): actor._visible = true, _x = 180, _alpha = 100, unsupported diagnostic logged
    editor.seek_frame(2);
    assert_eq!(editor.frame, 2);
    let scene2 = editor.current_authored_scene(true);
    assert_eq!(scene2.draws.len(), 1);
    assert!((scene2.draws[0].item.transform[4] - 180.0).abs() < 1e-3);
    assert!((scene2.draws[0].item.alpha - 1.0).abs() < 1e-3);
    assert!(
        editor
            .output
            .iter()
            .any(|l| l.contains("[swf]") && l.contains("0xFE")),
        "expected explicit unsupported SWF opcode diagnostic in editor.output, got: {:?}",
        editor.output
    );

    // Restart to frame 0 (`restart_swf_preview()`): deterministically matches initial frame 0 scene
    editor.restart_swf_preview().expect("restart SWF preview");
    assert_eq!(editor.frame, 0);
    let scene0_restarted = editor.presented_authored_scene(true);
    assert_eq!(scene0_restarted.draws.len(), 1);
    assert_eq!(
        scene0_restarted.draws[0].item.transform,
        scene0.draws[0].item.transform
    );
    assert_eq!(
        scene0_restarted.draws[0].item.alpha,
        scene0.draws[0].item.alpha
    );

    // Authored project, saved_project, dirty(), and Undo history remain 100% untouched:
    assert_eq!(editor.project, authored_before);
    assert_eq!(editor.saved_project, saved_before);
    assert_eq!(editor.dirty(), dirty_before);
    assert!(!editor.history.can_undo());

    // Save to `.nflash` and reopen: SWF runtime projection remains available and deterministic while clean!
    let nflash_path = dir.join("avm1_saved.nflash");
    assert!(editor.save_to_path(nflash_path.clone()));
    assert!(!editor.dirty());

    let mut reopened = Editor::from_project(&ctx, Project::blank());
    reopened.open_path(nflash_path, &ctx);
    reopened.project.validate().unwrap();
    assert!(!reopened.dirty());
    assert!(reopened.has_swf_bytecode_source());
    reopened
        .seek_swf_preview(2)
        .expect("seek reopened SWF project to frame 2");
    let reopened_scene2 = reopened.current_authored_scene(true);
    assert_eq!(reopened_scene2.draws.len(), 1);
    assert!((reopened_scene2.draws[0].item.transform[4] - 180.0).abs() < 1e-3);
    assert!(
        !reopened.dirty(),
        "SWF preview seek on reopened .nflash must never dirty the project"
    );
    assert!(!reopened.history.can_undo());

    // --- Fixture 2: Bounded AVM2 SWF (2 frames, DoABC2 mutating child x/alpha + trace) ---
    let mut avm2_tags = Vec::new();
    swf_tag(&mut avm2_tags, 69, &[0x08, 0x00, 0x00, 0x00]); // FileAttributes AS3
    swf_tag(&mut avm2_tags, 2, &shape1_payload);
    let mut po2_card = vec![0x26]; // HasName | HasMatrix | HasCharacter
    po2_card.extend_from_slice(&1_u16.to_le_bytes());
    po2_card.extend_from_slice(&1_u16.to_le_bytes());
    po2_card.extend_from_slice(&translate_zero_matrix);
    po2_card.extend_from_slice(b"card\0");
    swf_tag(&mut avm2_tags, 26, &po2_card);

    let mut abc = Vec::new();
    abc.extend_from_slice(&0_u32.to_le_bytes());
    abc.push(0);
    abc.extend_from_slice(&16_u16.to_le_bytes());
    abc.extend_from_slice(&46_u16.to_le_bytes());
    abc.extend_from_slice(&[1, 1, 1, 6]); // ints, uints, doubles, 6 strings
    abc.push(0);
    abc.extend_from_slice(b"\x05trace\x0d_avm2_stage_0\x04card\x01x");
    abc.extend_from_slice(&[2, 0x16, 1, 1]); // namespaces + ns_set
    abc.push(4); // multinames: 1="trace", 2="card", 3="x"
    abc.extend_from_slice(&[0x07, 1, 2, 0x07, 1, 4, 0x07, 1, 5]);
    abc.extend_from_slice(&[1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 4, 1, 0, 1]);
    let avm2_code = [
        0x5D, 0x02, 0x66, 0x02, 0x24, 110, 0x61, 0x03, // card.x = 110
        0x5D, 0x01, 0x2C, 0x03, 0x4F, 0x01, 0x01, // trace("_avm2_stage_0")
        0x47,
    ];
    abc.push(avm2_code.len() as u8);
    abc.extend_from_slice(&avm2_code);
    abc.extend_from_slice(&[0, 0]);
    swf_tag(&mut avm2_tags, 82, &abc);
    swf_tag(&mut avm2_tags, 1, &[]); // ShowFrame 0

    // Frame 1: RemoveObject2 (tag 28) at depth 1
    swf_tag(&mut avm2_tags, 28, &1_u16.to_le_bytes());
    swf_tag(&mut avm2_tags, 1, &[]); // ShowFrame 1

    let avm2_swf = build_swf(10, 2, &avm2_tags);
    let avm2_path = dir.join("avm2_fixture.swf");
    std::fs::write(&avm2_path, &avm2_swf).unwrap();

    let mut avm2_editor = Editor::from_project(&ctx, Project::blank());
    avm2_editor.open_path(avm2_path, &ctx);
    let avm2_scene0 = avm2_editor.current_authored_scene(true);
    assert_eq!(avm2_scene0.draws.len(), 1);
    assert!((avm2_scene0.draws[0].item.transform[4] - 110.0).abs() < 1e-3);
    assert!(
        avm2_editor
            .output
            .iter()
            .any(|l| l.contains("[trace] _avm2_stage_0"))
    );

    // Step to frame 1 where RemoveObject2 removes depth 1 -> 0 draws on Stage:
    avm2_editor
        .step_swf_preview(1)
        .expect("step AVM2 SWF to frame 1");
    let avm2_scene1 = avm2_editor.current_authored_scene(true);
    assert!(avm2_scene1.draws.is_empty());

    // Step back to frame 0 -> card is back at x = 110:
    avm2_editor
        .step_swf_preview(-1)
        .expect("step AVM2 SWF back to frame 0");
    let avm2_scene0_back = avm2_editor.current_authored_scene(true);
    assert_eq!(avm2_scene0_back.draws.len(), 1);
    assert!((avm2_scene0_back.draws[0].item.transform[4] - 110.0).abs() < 1e-3);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t253_t217_video_edit_workspace_razor_linked_montage_trim_extract_audio_and_sync_async_preview() {
    use crate::commands::{CommandId, queue_command};
    use crate::panels::function_search::function_search_results;
    use crate::panels::import_video::update_import_video_draft;
    use crate::workspace::{FramePreview, WorkspaceTemplate};
    use image::{ImageFormat, Rgb, RgbImage};
    use neoflash_core::timeline_video::{VideoCuePoint, VideoCuePointKind, VideoSyncMode};
    use std::io::Cursor;

    let ctx = egui::Context::default();
    let mut proj = Project::blank();
    proj.fps = 10; // 1 frame = 100 ms
    let mut editor = Editor::from_project(&ctx, proj);

    // 1. Video edit workspace template docks montage panels and activates Layer frame previews.
    editor
        .workspace
        .apply_template(WorkspaceTemplate::VideoEdit);
    assert_eq!(editor.workspace.timeline.preview, FramePreview::Layer);
    assert!(
        function_search_results("razor").contains(&CommandId::ToolRazor),
        "Razor tool must be reachable from F1 Function Search"
    );
    assert!(
        function_search_results("split clip").contains(&CommandId::ModifyTimelineSplitClip),
        "Split clip at playhead must be reachable from F1 Function Search"
    );
    assert!(
        function_search_results("link video").contains(&CommandId::ModifyTimelineLinkTracks),
        "Link video & audio must be reachable from F1 Function Search"
    );

    // 2. Build a 6-frame (600 ms @ 10 fps) MJPEG + 16-bit PCM WAV AVI and import with explicit trim [100..500 ms].
    let dir = std::env::temp_dir().join(format!("nf-t253-montage-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let mut jpegs = Vec::new();
    for idx in 0..6u8 {
        let mut img = RgbImage::new(16, 16);
        for px in img.pixels_mut() {
            *px = Rgb([idx * 40, 120, 220]);
        }
        let mut buf = Vec::new();
        img.write_to(&mut Cursor::new(&mut buf), ImageFormat::Jpeg)
            .unwrap();
        jpegs.push(buf);
    }
    let pcm_samples: Vec<i16> = (0..4_800)
        .map(|i| (((i as f64 * 0.08).sin()) * 12_000.0) as i16)
        .collect();
    let avi_bytes =
        neoflash_core::build_minimal_mjpeg_avi(16, 16, 10, &jpegs, Some((&pcm_samples, 8_000)));
    let avi_path = dir.join("montage_clip.avi");
    std::fs::write(&avi_path, &avi_bytes).unwrap();

    editor.open_import_video(&ctx);
    update_import_video_draft(&ctx, |draft| {
        draft.file_path = avi_path.display().to_string();
        draft.in_time = "00:00.10".to_owned();
        draft.out_time = "00:00.50".to_owned();
        draft.deployment = 0; // Embedded -> Stream
    });
    let vid_res_id = editor
        .confirm_import_video(&ctx)
        .expect("import trimmed AVI succeeds");
    editor
        .project
        .validate()
        .expect("valid after trimmed import");

    let (_, imported_span) = editor.frame_video().expect("video span on frame 0");
    assert_eq!(imported_span.resource, vid_res_id);
    assert_eq!(imported_span.sync, VideoSyncMode::Stream);
    assert_eq!(imported_span.start_offset_ms, 100);
    assert_eq!(imported_span.end_offset_ms, Some(500));
    assert!(!imported_span.muted);

    let mut preview = Editor::from_project(&ctx, editor.project.clone());
    preview.set_playing(true);
    preview.pump_timeline_video();
    preview.pump_timeline_audio();
    assert!(preview.timeline_audio.history.iter().any(|cmd| matches!(
        cmd, neoflash_core::SoundCommand::StreamStart { resource, in_point: Some(start), out_point: Some(end), .. }
        if resource == &vid_res_id && *start == 0.1 && *end == 0.5
    )));
    let opts = neoflash_export::AudioExportOptions {
        normalize: false,
        ..Default::default()
    };
    let embedded_mix = neoflash_export::render_project_audio_mix(&editor.project, &opts).unwrap();
    assert!(embedded_mix.frames.iter().any(|p| p[0].abs() > 0.3));
    // 3. Extract embedded audio into a linked audio layer in one Undo step.
    let audio_res_id = editor
        .extract_active_video_audio_track()
        .expect("extract AVI audio into linked track");
    let linked_mix = neoflash_export::render_project_audio_mix(&editor.project, &opts).unwrap();
    assert_eq!(
        embedded_mix.frames, linked_mix.frames,
        "linked audio must replace the embedded channel without changing its trim, level or timing"
    );

    assert_eq!(editor.history.undo_label(), Some("Extract video audio"));
    editor
        .project
        .validate()
        .expect("valid after audio extraction");
    assert_eq!(editor.project.format_version, 12);

    let video_layer_idx = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.keyframes.iter().any(|k| k.video.is_some()))
        .unwrap();
    let audio_layer_idx = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.keyframes.iter().any(|k| k.sound.is_some()))
        .unwrap();
    let video_layer_id = editor.symbol().timeline.layers[video_layer_idx].id.clone();
    let audio_layer_id = editor.symbol().timeline.layers[audio_layer_idx].id.clone();
    assert_eq!(
        editor.symbol().timeline.layers[video_layer_idx]
            .properties
            .linked_layer
            .as_deref(),
        Some(audio_layer_id.as_str())
    );
    assert_eq!(
        editor.symbol().timeline.layers[audio_layer_idx]
            .properties
            .linked_layer
            .as_deref(),
        Some(video_layer_id.as_str())
    );
    let extracted_sound = editor.symbol().timeline.layers[audio_layer_idx].keyframes[0]
        .sound
        .as_ref()
        .unwrap();
    assert_eq!(extracted_sound.resource, audio_res_id);
    assert_eq!(extracted_sound.sync, neoflash_core::SoundSync::Stream);
    assert_eq!(extracted_sound.in_point, Some(0.1));
    assert_eq!(extracted_sound.out_point, Some(0.5));

    // Add two cue points on the video span and render Properties ▸ Video cleanly.
    editor.layer = video_layer_idx;
    editor.frame = 0;
    let (_, mut with_cues) = editor.frame_video().unwrap();
    assert!(
        with_cues.muted,
        "extracting audio mutes video span to prevent double audio"
    );
    with_cues.cue_points = vec![
        VideoCuePoint {
            name: "cue_early".into(),
            time_ms: 150,
            kind: VideoCuePointKind::Event,
            parameters: vec![],
        },
        VideoCuePoint {
            name: "cue_late".into(),
            time_ms: 350,
            kind: VideoCuePointKind::Event,
            parameters: vec![],
        },
    ];
    assert!(editor.set_keyframe_video_span(Some(with_cues)));

    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.frame_video_section(ui);
            });
        },
    );

    // 4. Activate Razor tool (C) via palette command and split at frame 2 (200 ms elapsed -> 300 ms source boundary).
    queue_command(&ctx, CommandId::ToolRazor);
    editor.shortcuts(&ctx);
    assert_eq!(editor.tool, crate::app::Tool::Razor);

    editor.layer = video_layer_idx;
    editor.frame = 2;
    editor.clear_timeline_frame_selection();
    let undo_before_split = editor.history.undo_len();
    assert!(editor.split_clip_at_playhead());
    assert_eq!(
        editor.history.undo_len(),
        undo_before_split + 1,
        "linked Razor split must commit as one Undo step"
    );
    editor
        .project
        .validate()
        .expect("valid after linked Razor split");

    let v_layer = &editor.symbol().timeline.layers[video_layer_idx];
    let left_v = v_layer
        .keyframes
        .iter()
        .find(|k| k.frame == 0)
        .unwrap()
        .video
        .as_ref()
        .unwrap();
    let right_v = v_layer
        .keyframes
        .iter()
        .find(|k| k.frame == 2)
        .unwrap()
        .video
        .as_ref()
        .unwrap();
    assert_eq!(left_v.start_offset_ms, 100);
    assert_eq!(left_v.end_offset_ms, Some(300));
    assert_eq!(left_v.cue_points.len(), 1);
    assert_eq!(left_v.cue_points[0].name, "cue_early");
    assert_eq!(right_v.start_offset_ms, 300);
    assert_eq!(right_v.end_offset_ms, Some(500));
    assert_eq!(right_v.cue_points.len(), 1);
    assert_eq!(right_v.cue_points[0].name, "cue_late");

    let a_layer = &editor.symbol().timeline.layers[audio_layer_idx];
    let left_s = a_layer
        .keyframes
        .iter()
        .find(|k| k.frame == 0)
        .unwrap()
        .sound
        .as_ref()
        .unwrap();
    let right_s = a_layer
        .keyframes
        .iter()
        .find(|k| k.frame == 2)
        .unwrap()
        .sound
        .as_ref()
        .unwrap();
    assert!((left_s.in_point.unwrap() - 0.1).abs() < 1e-6);
    assert!((left_s.out_point.unwrap() - 0.3).abs() < 1e-6);
    assert!((right_s.in_point.unwrap() - 0.3).abs() < 1e-6);
    assert!((right_s.out_point.unwrap() - 0.5).abs() < 1e-6);

    // 5. Unlink tracks -> splitting video at frame 3 leaves unlinked audio untouched.
    assert!(editor.can_unlink_av_layers());
    assert!(editor.unlink_active_layers());
    assert!(!editor.can_unlink_av_layers());
    assert!(editor.can_link_av_layers());

    editor.layer = video_layer_idx;
    editor.frame = 3;
    editor.clear_timeline_frame_selection();
    assert!(editor.split_clip_at_playhead());
    assert!(
        editor.symbol().timeline.layers[video_layer_idx]
            .keyframes
            .iter()
            .any(|k| k.frame == 3),
        "video layer split at frame 3"
    );
    assert!(
        !editor.symbol().timeline.layers[audio_layer_idx]
            .keyframes
            .iter()
            .any(|k| k.frame == 3),
        "unlinked audio layer must not split when video is cut independently"
    );

    // Relink and verify ripple insert shifts both linked tracks together.
    assert!(editor.link_layers(&video_layer_id, &audio_layer_id));
    editor.layer = video_layer_idx;
    editor.frame = 0;
    editor.clear_timeline_frame_selection();
    editor.insert_frame();
    assert!(
        editor.symbol().timeline.layers[video_layer_idx]
            .keyframes
            .iter()
            .any(|k| k.frame == 3)
            && editor.symbol().timeline.layers[audio_layer_idx]
                .keyframes
                .iter()
                .any(|k| k.frame == 3),
        "ripple insert on linked video track must also shift linked audio track"
    );
    editor
        .project
        .validate()
        .expect("valid after linked ripple insert");

    // 6. Save/reopen round-trip preserves format-12 linked_layer + trimmed video/audio spans.
    let saved_json = editor.project.to_json().expect("serialize montage project");
    let reopened = Project::from_json(&saved_json).expect("reopen montage project");
    reopened
        .validate()
        .expect("reopened montage project validates");
    assert_eq!(reopened, editor.project);

    // 7. Event-mode video mid-span Razor cut rejects atomically without mutating document.
    editor.layer = video_layer_idx;
    editor.frame = 0;
    let (_, mut ev_span) = editor.frame_video().unwrap();
    ev_span.sync = VideoSyncMode::Event;
    assert!(editor.set_keyframe_video_span(Some(ev_span)));
    let before_event_cut = editor.project.clone();
    editor.frame = 1;
    editor.clear_timeline_frame_selection();
    assert!(
        !editor.split_clip_at_playhead(),
        "Event-mode video mid-span split must reject atomically"
    );
    assert_eq!(editor.project, before_event_cut);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t226_advanced_stage_tools_f1_shortcuts_contextual_properties_and_live_gestures() {
    use crate::commands::{CommandId, queue_command};
    use crate::panels::function_search::function_search_results;
    use neoflash_core::{
        AssetWarpRig, Element, ElementKind, Keyframe, Layer, LayerProperties, Symbol, SymbolKind,
        Transform, WarpPin, WarpPinKind,
    };

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let child_sym_id = "leaf_mc".to_owned();
    project.symbols.push(Symbol {
        id: child_sym_id.clone(),
        name: "leaf_mc".into(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        timeline: neoflash_core::Timeline {
            frame_count: 1,
            layers: vec![Layer {
                id: "leaf-l1".into(),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "leaf-dot".into(),
                        name: String::new(),
                        transform: Transform::default(),
                        kind: ElementKind::Ellipse {
                            width: 12.0,
                            height: 6.0,
                            fill: [40, 200, 90, 255],
                            stroke: [0, 0, 0, 0],
                            stroke_width: 0.0,
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    let mut editor = Editor::from_project(&ctx, project);

    // 1. Verify F1 Function Search and palette/shortcut activation for every advanced Stage tool.
    for (query, cmd, expected_tool) in [
        ("deco", CommandId::ToolDeco, crate::app::Tool::Deco),
        (
            "spray brush",
            CommandId::ToolSprayBrush,
            crate::app::Tool::SprayBrush,
        ),
        ("bone", CommandId::ToolBone, crate::app::Tool::Bone),
        ("bind", CommandId::ToolBind, crate::app::Tool::Bind),
        (
            "asset warp",
            CommandId::ToolAssetWarp,
            crate::app::Tool::AssetWarp,
        ),
        (
            "3d translation",
            CommandId::ToolTranslate3D,
            crate::app::Tool::Translate3D,
        ),
        (
            "3d rotation",
            CommandId::ToolRotate3D,
            crate::app::Tool::Rotate3D,
        ),
    ] {
        let hits = function_search_results(query);
        assert!(
            hits.contains(&cmd),
            "F1 search for '{query}' must return {cmd:?} (got {hits:?})"
        );
        queue_command(&ctx, cmd);
        editor.shortcuts(&ctx);
        assert_eq!(editor.tool, expected_tool);

        // Render contextual Properties without selection -> zero panic, zero unintended mutation.
        let before = editor.project.clone();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    editor.properties(ui, ctx);
                });
            },
        );
        assert_eq!(
            editor.project, before,
            "rendering contextual Properties for {expected_tool:?} must not mutate document"
        );
    }

    // 2. Deco tool Stage gesture + 1 Undo.
    editor.set_tool(crate::app::Tool::Deco);
    let before_deco = editor.project.clone();
    let deco_ids = editor.apply_stage_deco_local_gesture(&[[60.0, 60.0], [140.0, 100.0]]);
    assert!(!deco_ids.is_empty());
    editor.project.validate().expect("valid after Deco gesture");
    editor.undo();
    assert_eq!(editor.project, before_deco);

    // 3. Spray Brush Stage gesture (synced with leaf_mc via Properties) + 1 Undo.
    editor.set_tool(crate::app::Tool::SprayBrush);
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.properties(ui, ctx);
            });
        },
    );
    let before_spray = editor.project.clone();
    let spray_ids =
        editor.apply_stage_spray_local_gesture(&[[50.0, 50.0], [110.0, 70.0], [170.0, 90.0]]);
    assert!(!spray_ids.is_empty());
    editor
        .project
        .validate()
        .expect("valid after Spray Brush gesture");
    editor.undo();
    assert_eq!(editor.project, before_spray);

    // 4. Asset Warp + 3D Translation/Rotation inspectors with selected elements + 1 Undo.
    {
        let root = editor.symbol_mut();
        root.timeline.layers[0].keyframes[0].elements.push(Element {
            id: "warp-shape".into(),
            name: String::new(),
            transform: Transform {
                x: 80.0,
                y: 80.0,
                ..Transform::default()
            },
            kind: ElementKind::Rectangle {
                width: 120.0,
                height: 60.0,
                fill: [240, 120, 40, 255],
                stroke: [0, 0, 0, 255],
                stroke_width: 2.0,
            },
            ..Element::default()
        });
        root.timeline.layers[0].keyframes[0].elements.push(Element {
            id: "mc-inst".into(),
            name: "hero_mc".into(),
            transform: Transform {
                x: 220.0,
                y: 150.0,
                ..Transform::default()
            },
            kind: ElementKind::Instance {
                symbol_id: child_sym_id,
                playback: neoflash_core::InstancePlayback::Loop,
            },
            ..Element::default()
        });
    }
    editor.select_single_id("warp-shape".into());
    editor.set_tool(crate::app::Tool::AssetWarp);
    let rig = AssetWarpRig {
        element_id: "warp-shape".into(),
        pins: vec![
            WarpPin {
                id: "p1".into(),
                kind: WarpPinKind::Fixed,
                rest_pos: [10.0, 30.0],
                pos: [10.0, 30.0],
                rotation: 0.0,
                stiffness: 1.0,
            },
            WarpPin {
                id: "p2".into(),
                kind: WarpPinKind::Open,
                rest_pos: [110.0, 30.0],
                pos: [115.0, 48.0],
                rotation: 0.0,
                stiffness: 1.0,
            },
        ],
        envelop_subdivisions: 2,
    };
    assert!(editor.set_element_asset_warp(rig));
    editor.project.validate().expect("valid after asset warp");

    editor.select_single_id("mc-inst".into());
    editor.set_tool(crate::app::Tool::Rotate3D);
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 800.0),
            )),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.properties(ui, ctx);
            });
        },
    );
    editor.project.validate().expect("valid after 3D inspector");
}

#[test]
fn t222_t223_complete_readme_non_script_journey_and_single_level_empty_stage_exit() {
    use neoflash_core::{
        Easing, Element, ElementKind, InstancePlayback, Keyframe, Layer, LayerProperties, Symbol,
        SymbolKind, Transform, TweenKind,
    };

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.name = "README Journey".into();
    let inner_id = "inner_sym".to_owned();
    let outer_id = "outer_sym".to_owned();
    project.symbols.push(Symbol {
        id: inner_id.clone(),
        name: "InnerBadge".into(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        timeline: neoflash_core::Timeline {
            frame_count: 12,
            layers: vec![Layer {
                id: "in-l1".into(),
                name: "Badge".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "in-rect".into(),
                        name: String::new(),
                        transform: Transform {
                            x: 10.0,
                            y: 10.0,
                            ..Transform::default()
                        },
                        kind: ElementKind::Rectangle {
                            width: 40.0,
                            height: 40.0,
                            fill: [64, 156, 255, 255],
                            stroke: [255, 255, 255, 255],
                            stroke_width: 2.0,
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    project.symbols.push(Symbol {
        id: outer_id.clone(),
        name: "OuterCard".into(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        timeline: neoflash_core::Timeline {
            frame_count: 12,
            layers: vec![Layer {
                id: "out-l1".into(),
                name: "Nested".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: "inner-inst".into(),
                        name: "badge".into(),
                        transform: Transform {
                            x: 20.0,
                            y: 20.0,
                            ..Transform::default()
                        },
                        kind: ElementKind::Instance {
                            symbol_id: inner_id.clone(),
                            playback: InstancePlayback::Loop,
                        },
                        ..Element::default()
                    }],
                    ..Keyframe::default()
                }],
                properties: LayerProperties::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
        class_name: None,
        linkage_id: None,
    });
    {
        let root_id = project.root.clone();
        let root = project.symbol_mut(&root_id).unwrap();
        root.timeline.frame_count = 24;
        root.timeline.layers[0].keyframes[0].elements.push(Element {
            id: "outer-inst".into(),
            name: "card".into(),
            transform: Transform {
                x: 100.0,
                y: 80.0,
                ..Transform::default()
            },
            kind: ElementKind::Instance {
                symbol_id: outer_id.clone(),
                playback: InstancePlayback::Loop,
            },
            ..Element::default()
        });
        root.timeline.layers[0].keyframes[0].tween = Some(Easing::EaseInOut);
        root.timeline.layers[0].keyframes[0].tween_kind = TweenKind::Classic;
        root.timeline.layers[0].keyframes.push(Keyframe {
            frame: 12,
            elements: vec![Element {
                id: "outer-inst".into(),
                name: "card".into(),
                transform: Transform {
                    x: 260.0,
                    y: 140.0,
                    ..Transform::default()
                },
                kind: ElementKind::Instance {
                    symbol_id: outer_id.clone(),
                    playback: InstancePlayback::Loop,
                },
                ..Element::default()
            }],
            ..Keyframe::default()
        });
    }

    let mut editor = Editor::from_project(&ctx, project);
    let scene0 = editor.current_scene().to_owned();
    editor.new_scene();
    editor.switch_scene(&scene0);
    assert_eq!(editor.project.scenes.len(), 2);

    // Enter two nested Edit-in-Place levels: Scene 1 -> OuterCard -> InnerBadge (depth == 3).
    editor.select_single_id("outer-inst".into());
    assert!(editor.enter_selected_symbol_in_place());
    assert_eq!(editor.edit_depth(), 2);
    assert_eq!(editor.symbol_id(), outer_id);

    editor.select_single_id("inner-inst".into());
    assert!(editor.enter_selected_symbol_in_place());
    assert_eq!(editor.edit_depth(), 3);
    assert_eq!(editor.symbol_id(), inner_id);

    // Simulate a clean empty-Stage double-click under Tool::Select -> MUST exit exactly ONE level
    // (InnerBadge -> OuterCard, depth 3 -> 2), never jump straight to root!
    editor.set_tool(crate::app::Tool::Select);
    let empty_pos = egui::pos2(780.0, 560.0);
    let _ = crate::tests::stage_input_frame(&mut editor, &ctx, 1.0, vec![]);
    let run_stage_click = |editor: &mut Editor, time: f64, pos: egui::Pos2, pressed: bool| {
        let events = if pressed {
            vec![
                egui::Event::PointerMoved(pos),
                crate::tests::primary_button(pos, true),
            ]
        } else {
            vec![crate::tests::primary_button(pos, false)]
        };
        let _ = crate::tests::stage_input_frame(editor, &ctx, time, events);
    };
    run_stage_click(&mut editor, 1.05, empty_pos, true);
    run_stage_click(&mut editor, 1.08, empty_pos, false);
    assert_eq!(
        editor.edit_depth(),
        3,
        "single empty click stays in InnerBadge"
    );

    run_stage_click(&mut editor, 1.20, empty_pos, true);
    run_stage_click(&mut editor, 1.23, empty_pos, false);
    assert_eq!(
        editor.edit_depth(),
        2,
        "double-clicking empty Stage must exit one level to OuterCard, never jump straight to root"
    );
    assert_eq!(editor.symbol_id(), outer_id);

    // Second empty-Stage double-click exits OuterCard -> Scene 1 (depth 2 -> 1).
    run_stage_click(&mut editor, 2.00, empty_pos, true);
    run_stage_click(&mut editor, 2.03, empty_pos, false);
    run_stage_click(&mut editor, 2.15, empty_pos, true);
    run_stage_click(&mut editor, 2.18, empty_pos, false);
    assert_eq!(editor.edit_depth(), 1);

    // Save/reopen + verify HTML5, Native Banner, SVG and After Effects exports succeed cleanly.
    editor.project.upgrade_format_for_features();
    editor
        .project
        .validate()
        .expect("valid README journey project");
    let json = editor.project.to_json().unwrap();
    let reopened = Project::from_json(&json).unwrap();
    assert_eq!(reopened, editor.project);

    let dir = std::env::temp_dir().join(format!("nf-t222-journey-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let web_runtime =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/web-runtime");
    neoflash_export::export_project(&reopened, &dir.join("html5"), &web_runtime)
        .expect("HTML5 export");
    let banner = neoflash_export::banner::export_native_banner_html(
        &reopened,
        dir.join("banner.html"),
        &neoflash_export::banner::BannerOptions::default(),
    )
    .expect("zero-WASM native HTML5 banner export");
    assert!(banner.raw_bytes > 100);
    let svg = neoflash_export::svg::export_project_svg(
        &reopened,
        dir.join("frame6.svg"),
        &neoflash_export::svg::SvgOptions {
            frame: 6,
            ..Default::default()
        },
    )
    .expect("SVG frame 6");
    assert_eq!(svg.frame_count, 1);
    let aep = neoflash_export::aep::export_project_aep(
        &reopened,
        dir.join("journey.jsx"),
        &neoflash_export::aep::AepOptions::default(),
    )
    .expect("After Effects export");
    assert!(aep.output_path.exists());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t259_montage_locked_folder_unlink_and_delete_cleanup_preserve_valid_linked_layers() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let mut layer2 = editor.symbol().timeline.layers[0].clone();
    layer2.id = new_id("lyr");
    layer2.name = "Layer 2".into();
    editor.symbol_mut().timeline.layers.push(layer2);
    for layer_idx in [0, 1] {
        editor.layer = layer_idx;
        editor.frame = 0;
        for _ in 0..19 {
            editor.insert_frame();
        }
    }
    let l0 = editor.symbol().timeline.layers[0].id.clone();
    let l1 = editor.symbol().timeline.layers[1].id.clone();
    assert!(editor.link_layers(&l0, &l1));
    editor.project.validate().expect("linked layers valid");

    // Put layer 1 inside a locked folder: unlink must refuse when either endpoint is effectively locked.
    editor.insert_layer_folder(0);
    let folder_idx = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.properties.role == LayerRole::Folder)
        .unwrap();
    let folder_id = editor.symbol().timeline.layers[folder_idx].id.clone();
    editor.symbol_mut().timeline.layers[folder_idx].locked = true;
    let l1_idx = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.id == l1)
        .unwrap();
    editor.symbol_mut().timeline.layers[l1_idx]
        .properties
        .parent = Some(folder_id.clone());

    editor.layer = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.id == l0)
        .unwrap();
    assert!(
        !editor.can_unlink_av_layers() && !editor.unlink_active_layers(),
        "effective folder lock on linked partner must block partial unlink"
    );
    editor.project.validate().expect("still valid when blocked");

    // Unlock folder, split untweened span at frame 8 cleanly without spurious frame-7 keyframe.
    let folder_idx = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.id == folder_id)
        .unwrap();
    editor.symbol_mut().timeline.layers[folder_idx].locked = false;
    assert!(editor.split_clip_at(vec![l0.clone()], 8));
    let l0_after = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .find(|l| l.id == l0)
        .unwrap();
    let kf_frames: Vec<u32> = l0_after.keyframes.iter().map(|k| k.frame).collect();
    assert_eq!(
        kf_frames,
        vec![0, 8],
        "untweened split must not create a spurious at-1 keyframe"
    );

    // Deleting one linked layer clears the partner's linked_layer so project.validate() passes.
    let l1_idx = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.id == l1)
        .unwrap();
    editor.delete_timeline_layer(l1_idx);
    editor
        .project
        .validate()
        .expect("deleting linked partner must clear dangling linked_layer");
}

#[test]
fn t318_undo_new_edit_clears_redo_and_element_deletion_prunes_keyframe_side_tables() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 10;

    // Add a child symbol so we can attach an InstancePropertyOverride to a placed instance.
    let mut child = project.symbols[0].clone();
    child.id = "sym-card".into();
    child.name = "Card".into();
    child.timeline.layers[0].id = "card-layer".into();
    child.timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![Element {
            id: "card-label".into(),
            name: "title_txt".into(),
            kind: ElementKind::Text {
                text: "Hello".into(),
                font_family: "Inter".into(),
                font_size: 16.0,
                color: [255, 255, 255, 255],
            },
            ..Element::default()
        }],
        ..Default::default()
    }];
    project.symbols.push(child);

    let root_id = project.root.clone();
    let layer_id = project.symbol(&root_id).unwrap().timeline.layers[0]
        .id
        .clone();
    {
        let tl = &mut project.symbol_mut(&root_id).unwrap().timeline;
        tl.frame_count = 10;
        tl.layers[0].properties.groups = vec![AuthoringGroup {
            id: "grp-ab".into(),
            name: "Pair".into(),
            members: vec!["el-victim".into(), "el-partner".into()],
        }];
        let kf = &mut tl.layers[0].keyframes[0];
        kf.tween = Some(Easing::Linear);
        kf.tween_kind = TweenKind::Motion;
        kf.elements = vec![
            Element {
                id: "el-victim".into(),
                name: "victim_mc".into(),
                kind: ElementKind::Instance {
                    symbol_id: "sym-card".into(),
                    playback: InstancePlayback::Independent,
                },
                ..Element::default()
            },
            Element {
                id: "el-partner".into(),
                name: "partner_rect".into(),
                kind: ElementKind::Rectangle {
                    width: 20.0,
                    height: 20.0,
                    fill: [200, 90, 90, 255],
                    stroke: [0; 4],
                    stroke_width: 0.0,
                },
                ..Element::default()
            },
            Element {
                id: "el-survivor".into(),
                name: "survivor_shape".into(),
                kind: ElementKind::Path {
                    commands: rectangle_path_commands(30.0, 30.0, RectangleOptions::default()),
                    fill: [80, 140, 240, 255],
                    stroke: [0; 4],
                    stroke_width: 0.0,
                    fill_rule: FillRule::NonZero,
                },
                ..Element::default()
            },
        ];
        kf.instance_overrides.push(InstancePropertyOverride {
            instance_id: "el-victim".into(),
            target_name: "title_txt".into(),
            text: Some("Override".into()),
            color: None,
            visible: None,
            frame: None,
        });
        kf.asset_warps.push(AssetWarpRig {
            element_id: "el-victim".into(),
            pins: vec![WarpPin {
                id: "pin-0".into(),
                kind: WarpPinKind::default(),
                rest_pos: [5.0, 5.0],
                pos: [8.0, 6.0],
                rotation: 0.0,
                stiffness: 1.0,
            }],
            envelop_subdivisions: 4,
        });
        kf.element_parents.push(ElementParentLink {
            child_id: "el-survivor".into(),
            parent_id: "el-victim".into(),
        });
        kf.vector_effects.push(ElementVectorEffects {
            element_id: "el-survivor".into(),
            envelope_warp: None,
            procedural_effects: Vec::new(),
            vector_blend: Some(VectorBlendSpec {
                target_element_id: "el-victim".into(),
                spacing: VectorBlendSpacing::SpecifiedSteps(4),
                align_to_path: false,
                spine: None,
            }),
            freeform_gradient: None,
            gradient_mesh: None,
            vector_mesh: None,
        });
    }
    project.upgrade_format_for_features();
    project
        .validate()
        .expect("initial side-table fixture must validate");

    let mut editor = Editor::from_project(&ctx, project);
    editor.set_selection(vec![crate::selection::SelectionTarget {
        layer: layer_id,
        element: "el-victim".into(),
    }]);
    editor.delete_selected();
    editor
        .project
        .validate()
        .expect("deleting element must prune orphan side-table refs and keep project valid");

    let kf_after = &editor.symbol().timeline.layers[0].keyframes[0];
    assert_eq!(kf_after.elements.len(), 1);
    assert_eq!(kf_after.elements[0].id, "el-survivor");
    assert!(kf_after.instance_overrides.is_empty());
    assert!(kf_after.asset_warps.is_empty());
    assert!(kf_after.element_parents.is_empty());
    assert!(
        kf_after.vector_effects.is_empty(),
        "empty ElementVectorEffects after clearing dangling blend target must be pruned"
    );
    assert!(
        editor.symbol().timeline.layers[0]
            .properties
            .groups
            .is_empty(),
        "deleting grouped members must prune empty AuthoringGroup"
    );

    // Undo restores everything cleanly (`can_redo() == true`), then a new edit clears the Redo stack!
    assert!(editor.history.can_undo());
    editor.undo();
    editor.project.validate().unwrap();
    assert!(editor.history.can_redo());
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .len(),
        3
    );

    editor.transact_named("Branching edit clears Redo", |ed| {
        ed.project.name = "Branched History".into();
    });
    assert!(
        !editor.history.can_redo(),
        "committing a new edit after Undo must clear the Redo stack"
    );
    editor.project.validate().unwrap();
    editor.undo();
    editor.project.validate().unwrap();
    editor.redo();
    editor.project.validate().unwrap();
    assert_eq!(editor.project.name, "Branched History");
}

#[test]
fn t399_editor_reverse_frames_preserves_nonlinear_property_eases_cw_ccw_and_motion_spans_with_single_undo()
 {
    let mut project = Project::blank();
    let tl = &mut project.symbols[0].timeline;
    tl.frame_count = 13;
    let classic_id: Id = "classic-layer".into();
    let motion_id: Id = "motion-layer".into();

    let mut c0 = Keyframe {
        frame: 0,
        elements: vec![element("wheel", rectangle(), 20.0)],
        tween: Some(Easing::Flash {
            acceleration: -75.0,
        }),
        classic_rotate_dir: ClassicRotateDirection::Cw,
        classic_rotate_turns: 1,
        tween_scale: false,
        ..Default::default()
    };
    c0.elements[0].transform.rotation = 10.0;
    c0.elements[0].transform.scale_x = 1.75;
    let mut c12 = Keyframe {
        frame: 12,
        elements: vec![element("wheel", rectangle(), 200.0)],
        ..Default::default()
    };
    c12.elements[0].transform.rotation = 100.0;
    c12.elements[0].transform.scale_x = 0.5;

    let mut m0 = Keyframe {
        frame: 0,
        elements: vec![element("glider", rectangle(), 0.0)],
        tween: Some(Easing::EaseIn),
        tween_kind: TweenKind::Motion,
        property_eases: vec![
            (
                TweenProperty::X,
                Easing::CubicBezier {
                    x1: 0.3,
                    y1: 1.35,
                    x2: 0.7,
                    y2: -0.25,
                },
            ),
            (TweenProperty::ScaleY, Easing::EaseOut),
        ],
        ..Default::default()
    };
    let mut track = MotionTrackOverride::new("glider");
    track.orient_to_path = Some(true);
    track.property_eases = Some(vec![
        (TweenProperty::X, Easing::EaseInOut),
        (TweenProperty::Y, Easing::EaseInOut),
    ]);
    track.motion_path = Some(MotionPathOverride::Path {
        commands: vec![
            PathCommand::MoveTo { x: 0.0, y: 0.0 },
            PathCommand::CubicTo {
                cx1: 40.0,
                cy1: 140.0,
                cx2: 140.0,
                cy2: -60.0,
                x: 180.0,
                y: 40.0,
            },
        ],
    });
    m0.motion_tracks = vec![track];

    let mut m12 = Keyframe {
        frame: 12,
        elements: vec![element("glider", rectangle(), 180.0)],
        keyed_properties: Some(vec![
            TweenProperty::X,
            TweenProperty::Y,
            TweenProperty::ScaleY,
        ]),
        motion_keys: Some(vec![MotionPropertyKey {
            element_id: "glider".into(),
            properties: vec![TweenProperty::X, TweenProperty::Y, TweenProperty::ScaleY],
            roving: false,
        }]),
        ..Default::default()
    };
    m12.elements[0].transform.y = 40.0;
    m12.elements[0].transform.scale_y = 2.0;

    tl.layers = vec![
        Layer {
            id: classic_id.clone(),
            name: "Classic".into(),
            visible: true,
            locked: false,
            keyframes: vec![c0, c12],
            properties: LayerProperties::default(),
        },
        Layer {
            id: motion_id.clone(),
            name: "Motion".into(),
            visible: true,
            locked: false,
            keyframes: vec![m0, m12],
            properties: LayerProperties::default(),
        },
    ];
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let mut editor = Editor::from_project(&egui::Context::default(), project);
    editor.clear_history();
    let before = editor.project.clone();

    editor.select_frame_range(FrameRange {
        layers: vec![classic_id.clone(), motion_id.clone()],
        start: 0,
        end: 12,
    });
    editor.reverse_frames();
    editor.project.validate().unwrap();

    let rev_classic = &editor.symbol().timeline.layers[0];
    let rev_motion = &editor.symbol().timeline.layers[1];
    assert_eq!(rev_classic.keyframes.len(), 2);
    assert_eq!(
        rev_classic.keyframes[0].tween,
        Some(Easing::Flash { acceleration: 75.0 })
    );
    assert_eq!(
        rev_classic.keyframes[0].classic_rotate_dir,
        ClassicRotateDirection::Ccw
    );
    assert_eq!(rev_classic.keyframes[0].classic_rotate_turns, 1);
    assert!(!rev_classic.keyframes[0].tween_scale);

    assert_eq!(rev_motion.keyframes.len(), 2);
    assert_eq!(rev_motion.keyframes[0].tween_kind, TweenKind::Motion);
    assert_eq!(rev_motion.keyframes[0].tween, Some(Easing::EaseOut));
    assert!(matches!(
        rev_motion.keyframes[0]
            .motion_track("glider")
            .and_then(|t| t.motion_path.as_ref()),
        Some(MotionPathOverride::Path { commands })
            if commands.iter().any(|c| matches!(c, PathCommand::CubicTo { .. }))
    ));

    for k in 0..=12 {
        let orig_c = sample_layer(&before.symbols[0].timeline.layers[0], 12 - k)[0].transform;
        let cur_c = sample_layer(rev_classic, k)[0].transform;
        assert!((orig_c.x - cur_c.x).abs() < 1e-6);
        let r0 = orig_c.rotation.to_radians();
        let r1 = cur_c.rotation.to_radians();
        assert!((r0.cos() - r1.cos()).abs() < 1e-6 && (r0.sin() - r1.sin()).abs() < 1e-6);

        let orig_m = sample_layer(&before.symbols[0].timeline.layers[1], 12 - k)[0].transform;
        let cur_m = sample_layer(rev_motion, k)[0].transform;
        assert!(
            (orig_m.x - cur_m.x).abs() < 1e-6
                && (orig_m.y - cur_m.y).abs() < 1e-6
                && (orig_m.scale_y - cur_m.scale_y).abs() < 1e-6
                && (orig_m.rotation - cur_m.rotation).abs() < 1e-6
        );
    }

    // Reversing a second time restores original poses, CW direction, and EaseIn!
    editor.select_frame_range(FrameRange {
        layers: vec![classic_id.clone(), motion_id.clone()],
        start: 0,
        end: 12,
    });
    editor.reverse_frames();
    editor.project.validate().unwrap();
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0].classic_rotate_dir,
        ClassicRotateDirection::Cw
    );
    assert_eq!(
        editor.symbol().timeline.layers[1].keyframes[0].tween,
        Some(Easing::EaseIn)
    );
    for f in 0..=12 {
        let p0 = sample_layer(&before.symbols[0].timeline.layers[1], f)[0].transform;
        let p2 = sample_layer(&editor.symbol().timeline.layers[1], f)[0].transform;
        assert!((p0.x - p2.x).abs() < 1e-6 && (p0.y - p2.y).abs() < 1e-6);
    }

    // Undo twice (one per Reverse) restores exact `before`!
    editor.undo();
    editor.undo();
    assert_eq!(editor.project, before);
}

#[test]
fn solo_hidden_layers_block_stage_selection_select_all_drawing_erasing_and_paste() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 6;
    project.symbols[0].timeline.frame_count = 5;

    let mut bg = project.symbols[0].timeline.layers[0].clone();
    bg.id = "bg".into();
    bg.name = "Background".into();
    bg.keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![Element {
            id: "bg-shape".into(),
            name: "bg-shape".into(),
            transform: Transform {
                x: 20.0,
                y: 20.0,
                ..Default::default()
            },
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 40.0,
                fill: [200, 40, 40, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Default::default()
        }],
        ..Default::default()
    }];

    let mut fg = bg.clone();
    fg.id = "fg".into();
    fg.name = "Foreground".into();
    fg.keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![Element {
            id: "fg-shape".into(),
            name: "fg-shape".into(),
            transform: Transform {
                x: 140.0,
                y: 20.0,
                ..Default::default()
            },
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 40.0,
                fill: [40, 120, 220, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Default::default()
        }],
        ..Default::default()
    }];
    project.symbols[0].timeline.layers = vec![bg, fg];
    project.validate().unwrap();
    let before = project.clone();

    let mut editor = Editor::from_project(&ctx, project);
    editor.clear_history();

    // Without Solo, Select All picks both layers' objects.
    editor.select_all();
    assert_eq!(editor.selection.len(), 2);

    // Copy a valid NeoFlash clipboard payload from the foreground object before toggling Solo.
    editor.select_single_id("fg-shape".into());
    let mut copied_payload = String::new();
    let copy_out = ctx.run(egui::RawInput::default(), |ctx| {
        editor.copy_selection(ctx, false);
    });
    for cmd in &copy_out.platform_output.commands {
        if let egui::OutputCommand::CopyText(text) = cmd {
            copied_payload = text.clone();
        }
    }
    assert!(!copied_payload.is_empty(), "expected copied object payload");

    // Re-select both layers, then toggle Solo on Foreground (layer 1):
    // existing Stage selection on solo-hidden Background (layer 0) MUST be pruned immediately!
    editor.select_all();
    assert_eq!(editor.selection.len(), 2);
    assert!(editor.toggle_layer_solo(1, false));
    assert_eq!(
        editor
            .selection
            .targets
            .iter()
            .map(|t| t.element.as_str())
            .collect::<Vec<_>>(),
        vec!["fg-shape"],
        "toggling Solo prunes Stage selection from solo-hidden layers"
    );

    // Select All while Solo is active excludes solo-hidden layers.
    editor.clear_selection();
    editor.select_all();
    assert_eq!(
        editor
            .selection
            .targets
            .iter()
            .map(|t| t.element.as_str())
            .collect::<Vec<_>>(),
        vec!["fg-shape"]
    );

    // Click hit-testing on Stage at Background's rect (40, 40) is blocked; Foreground (160, 40) hits.
    let presented = editor.current_authored_scene(true);
    let scene: Vec<_> = presented.draws.into_iter().map(|d| d.item).collect();
    let painter = ctx.layer_painter(egui::LayerId::background());
    let mapping = crate::stage_mapping::StageMapping::identity();
    assert!(
        editor
            .pick_placement(&scene, &painter, egui::pos2(40.0, 40.0), mapping)
            .is_none(),
        "solo-hidden layer must not hit-test on Stage"
    );
    assert_eq!(
        editor
            .pick_placement(&scene, &painter, egui::pos2(160.0, 40.0), mapping)
            .map(|t| t.element),
        Some("fg-shape".into())
    );

    // Active layer set to solo-hidden Background (layer 0): non-editable for drawing, keys, and paste!
    editor.layer = 0;
    assert!(
        !editor.layer_editable(),
        "solo-hidden active layer must not be editable"
    );
    editor.add_element(rectangle(), 80.0, 80.0);
    editor.make_key(false);
    editor.paste_objects(&ctx, &copied_payload, true);
    assert!(
        !editor.try_pen_subdivide(egui::Pos2::ZERO, mapping, egui::pos2(20.0, 40.0)),
        "Pen subdivide must ignore solo-hidden layers"
    );
    assert_eq!(
        editor.project, before,
        "solo-hidden layer rejected drawing, keyframe, pen, and paste mutations"
    );
    assert!(!editor.history.can_undo());

    // Clearing Solo restores editability and Select All without touching saved visibility or Undo.
    editor.clear_all_solo_layers();
    assert!(editor.layer_editable());
    editor.select_all();
    assert_eq!(editor.selection.len(), 2);
    assert_eq!(editor.project, before);
}

#[test]
fn nested_folder_hide_others_and_lock_others_preserve_ancestors_and_descendants_with_undo() {
    let ctx = egui::Context::default();
    let mk_layer = |id: &str, name: &str, role: LayerRole, parent: Option<&str>| Layer {
        id: id.into(),
        name: name.into(),
        visible: true,
        locked: false,
        properties: LayerProperties {
            role,
            parent: parent.map(Into::into),
            ..Default::default()
        },
        keyframes: if role == LayerRole::Folder {
            vec![]
        } else {
            vec![Keyframe {
                frame: 0,
                elements: vec![element(&format!("{id}-el"), rectangle(), 10.0)],
                ..Default::default()
            }]
        },
    };

    let mut project = Project::blank();
    project.format_version = 6;
    // Hierarchy:
    //   0: root-extra (Normal)
    //   1: other-child (Normal, parent = other-folder)
    //   2: other-folder (Folder)
    //   3: inner-sibling (Normal, parent = inner-folder)
    //   4: target-child (Normal, parent = inner-folder)
    //   5: inner-folder (Folder, parent = outer-folder)
    //   6: direct-sibling (Normal, parent = outer-folder)
    //   7: outer-folder (Folder)
    project.symbols[0].timeline.layers = vec![
        mk_layer("root-extra", "Root Extra", LayerRole::Normal, None),
        mk_layer(
            "other-child",
            "Other Child",
            LayerRole::Normal,
            Some("other-folder"),
        ),
        mk_layer("other-folder", "Other Folder", LayerRole::Folder, None),
        mk_layer(
            "inner-sibling",
            "Inner Sibling",
            LayerRole::Normal,
            Some("inner-folder"),
        ),
        mk_layer(
            "target-child",
            "Target Child",
            LayerRole::Normal,
            Some("inner-folder"),
        ),
        mk_layer(
            "inner-folder",
            "Inner Folder",
            LayerRole::Folder,
            Some("outer-folder"),
        ),
        mk_layer(
            "direct-sibling",
            "Direct Sibling",
            LayerRole::Normal,
            Some("outer-folder"),
        ),
        mk_layer("outer-folder", "Outer Folder", LayerRole::Folder, None),
    ];
    project.validate().unwrap();
    let before = project.clone();
    let mut editor = Editor::from_project(&ctx, project);
    editor.clear_history();

    // 1. Hide others / Lock others on nested `inner-folder` (idx 5):
    // keeps `outer-folder` (7) ancestor + `inner-folder` (5) + both descendants (3, 4);
    // hides/locks `direct-sibling` (6), `other-folder` (2), `other-child` (1), and `root-extra` (0).
    editor.hide_other_layers(5);
    {
        let tl = &editor.symbol().timeline;
        for kept in [3, 4, 5, 7] {
            assert!(tl.layers[kept].visible, "expected layer {kept} visible");
            assert!(
                layer_effectively_visible(tl, &tl.layers[kept]),
                "expected layer {kept} effectively visible"
            );
        }
        for hidden in [0, 1, 2, 6] {
            assert!(!tl.layers[hidden].visible, "expected layer {hidden} hidden");
        }
    }
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    editor.lock_other_layers(5);
    {
        let tl = &editor.symbol().timeline;
        for unlocked in [3, 4, 5, 7] {
            assert!(
                !layer_effectively_locked(tl, &tl.layers[unlocked]),
                "expected layer {unlocked} effectively unlocked"
            );
        }
        for locked in [0, 1, 6] {
            assert!(tl.layers[locked].locked, "expected layer {locked} locked");
            assert!(layer_effectively_locked(tl, &tl.layers[locked]));
        }
    }
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);

    // 2. Hide others / Lock others on deep child `target-child` (idx 4), even when its ancestor
    // folders were previously hidden or locked!
    editor.transact(|s| {
        let layers = &mut s.symbol_mut().timeline.layers;
        layers[7].visible = false;
        layers[7].locked = true;
        layers[5].visible = false;
        layers[5].locked = true;
    });
    let pre_child_state = editor.project.clone();

    editor.hide_other_layers(4);
    {
        let tl = &editor.symbol().timeline;
        for kept in [4, 5, 7] {
            assert!(tl.layers[kept].visible);
        }
        assert!(
            layer_effectively_visible(tl, &tl.layers[4]),
            "child inside nested folders stays effectively visible after Hide others"
        );
        for hidden in [0, 1, 2, 3, 6] {
            assert!(!tl.layers[hidden].visible);
        }
    }
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &pre_child_state);

    editor.lock_other_layers(4);
    {
        let tl = &editor.symbol().timeline;
        assert!(!tl.layers[4].locked);
        assert!(!tl.layers[5].locked);
        assert!(!tl.layers[7].locked);
        assert!(
            !layer_effectively_locked(tl, &tl.layers[4]),
            "child inside nested folders stays effectively unlocked after Lock others"
        );
        for locked in [0, 1, 3, 6] {
            assert!(tl.layers[locked].locked);
        }
    }
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &pre_child_state);
    undo_restores(&mut editor, &before);
}

#[test]
fn t511_ed02_ed10_ed60_ed63_video_source_baseline_stepped_and_motion_keys() {
    let ctx = egui::Context::default();
    let mk_rect = |id: &str, x: f64, y: f64| Element {
        id: id.into(),
        transform: Transform {
            x,
            y,
            ..Default::default()
        },
        kind: ElementKind::Rectangle {
            width: 20.0,
            height: 20.0,
            fill: [100, 150, 200, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        ..Default::default()
    };

    const TINY_PNG: &[u8] = &[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F,
        0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00,
        0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00, 0x00, 0x00, 0x49,
        0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
    ];

    // ED-02: Deleting the last TimelineVideoSpan preserves Progressive/External source on ResourceUnit.
    let mut vid_project = Project::blank();
    let mut vres =
        ResourceUnit::from_bytes("vid-prog", "media/intro.mp4", "video/mp4", b"x").unwrap();
    vres.data_base64 = "".into();
    vid_project.resources.push(vres);
    vid_project.symbols[0].timeline.layers[0].keyframes[0].video = Some(TimelineVideoSpan {
        resource: "vid-prog".into(),
        sync: VideoSyncMode::Stream,
        deployment: VideoDeploymentMode::Progressive,
        external_path: None,
        stream_url: Some("https://cdn.example.com/intro.mp4".into()),
        start_offset_ms: 0,
        end_offset_ms: None,
        loop_video: false,
        muted: false,
        cue_points: Vec::new(),
    });
    vid_project.upgrade_format_for_features();
    vid_project.validate().unwrap();
    let mut vid_editor = Editor::from_project(&ctx, vid_project);
    let before_vid = vid_editor.project.clone();
    assert!(vid_editor.set_keyframe_video_span(None));
    assert!(
        vid_editor.symbol().timeline.layers[0].keyframes[0]
            .video
            .is_none()
    );
    let res = vid_editor
        .project
        .resources
        .iter()
        .find(|r| r.id == "vid-prog")
        .unwrap();
    assert_eq!(
        res.video_source,
        Some(ResourceVideoSource {
            deployment: VideoDeploymentMode::Progressive,
            source_url_or_path: "https://cdn.example.com/intro.mp4".into(),
        })
    );
    vid_editor.project.validate().unwrap();
    undo_restores(&mut vid_editor, &before_vid);

    // ED-60: Stepped keyframe conversion clears already-baked filters/expressions and carries bitmap_fills.
    let mut step_project = Project::blank();
    step_project.format_version = 9;
    step_project
        .resources
        .push(ResourceUnit::from_bytes("bmp-1", "tex.png", "image/png", TINY_PNG).unwrap());
    let tl = &mut step_project.symbols[0].timeline;
    tl.frame_count = 5;
    tl.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![Element {
                filters: vec![FilterSpec::Blur {
                    blur_x: 4.0,
                    blur_y: 4.0,
                    quality: 1,
                }],
                ..mk_rect("box", 10.0, 20.0)
            }],
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Classic,
            filters: vec![FilterSpec::Blur {
                blur_x: 6.0,
                blur_y: 6.0,
                quality: 1,
            }],
            bitmap_fills: vec![AuthoredBitmapFill {
                element_id: "box".into(),
                resource_id: "bmp-1".into(),
                matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
                repeat: true,
                smoothing: false,
            }],
            property_expressions: vec![PropertyExpression {
                property: TweenProperty::X,
                expression: "value + 5".into(),
                enabled: true,
                ..PropertyExpression::default()
            }],
            ..Default::default()
        },
        Keyframe {
            frame: 4,
            elements: vec![mk_rect("box", 90.0, 20.0)],
            ..Default::default()
        },
    ];
    step_project.upgrade_format_for_features();
    step_project.validate().unwrap();
    let mut step_editor = Editor::from_project(&ctx, step_project);
    let lid = step_editor.symbol().timeline.layers[0].id.clone();
    step_editor.select_frame_range(FrameRange {
        layers: vec![lid],
        start: 0,
        end: 3,
    });
    assert!(step_editor.convert_to_keyframes_stepped(2, true));
    for f in [0u32, 2u32] {
        let kf = step_editor.symbol().timeline.layers[0]
            .keyframes
            .iter()
            .find(|k| k.frame == f)
            .unwrap();
        assert!(
            kf.filters.is_empty(),
            "frame filters already baked onto elements must not double-apply at frame {f}"
        );
        assert!(
            kf.property_expressions.is_empty(),
            "property_expressions already baked must be cleared at frame {f}"
        );
        assert_eq!(
            kf.bitmap_fills.len(),
            1,
            "active bitmap_fills must carry onto stepped keyframe at frame {f}"
        );
    }
    step_editor.project.validate().unwrap();

    // ED-10 & ED-63: CommitBaseline skips unchanged symbols while O(N) motion property key diffing keys changed properties.
    let mut mot_project = Project::blank();
    let untouched_sym = Symbol {
        id: "untouched-sym".into(),
        name: "Untouched".into(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        timeline: Timeline {
            guides: Vec::new(),
            frame_count: 4,
            layers: vec![Layer {
                id: "u-layer".into(),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![mk_rect("u-rect", 5.0, 5.0)],
                    ..Default::default()
                }],
            }],
            scripts: Vec::new(),
        },
        class_name: None,
        linkage_id: None,
    };
    mot_project.symbols.push(untouched_sym.clone());
    mot_project.symbols[0].timeline.frame_count = 5;
    mot_project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![mk_rect("m1", 0.0, 0.0), mk_rect("m2", 10.0, 20.0)],
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Motion,
            ..Default::default()
        },
        Keyframe {
            frame: 2,
            elements: vec![mk_rect("m1", 0.0, 0.0), mk_rect("m2", 10.0, 20.0)],
            tween: Some(Easing::Linear),
            tween_kind: TweenKind::Motion,
            keyed_properties: Some(Vec::new()),
            ..Default::default()
        },
    ];
    mot_project.upgrade_format_for_features();
    mot_project.validate().unwrap();
    let mut mot_editor = Editor::from_project(&ctx, mot_project);
    mot_editor.transact(|ed| {
        ed.symbol_mut().timeline.layers[0].keyframes[1].elements[1]
            .transform
            .y = 75.0;
    });
    let kf2 = &mot_editor.symbol().timeline.layers[0].keyframes[1];
    assert_eq!(kf2.motion_key_properties_for("m2"), &[TweenProperty::Y]);
    assert!(kf2.motion_key_properties_for("m1").is_empty());
    assert_eq!(
        mot_editor.project.symbol("untouched-sym").unwrap(),
        &untouched_sym
    );
    mot_editor.project.validate().unwrap();
}

#[test]
fn t535_edit_clear_targets_whole_exposures_and_keeps_clear_frames_and_stage_distinct() {
    use crate::commands::CommandId;
    fn press(editor: &mut Editor, ctx: &egui::Context, key: egui::Key, modifiers: egui::Modifiers) {
        let _ = ctx.run(
            egui::RawInput {
                modifiers,
                events: vec![egui::Event::Key {
                    key,
                    physical_key: Some(key),
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |ctx| editor.shortcuts(ctx),
        );
    }
    let ctx = egui::Context::default();
    let mut editor = editor_with(
        vec![
            element("a", rectangle(), 0.),
            element("b", rectangle(), 20.),
        ],
        vec![element("next", rectangle(), 100.)],
    );
    let id = editor.symbol().timeline.layers[0].id.clone();
    editor
        .project
        .resources
        .push(ResourceUnit::from_bytes("sound", "beep.wav", "audio/wav", b"fixture").unwrap());
    let timeline = &mut editor.symbol_mut().timeline;
    let key = &mut timeline.layers[0].keyframes[0];
    key.label = "keep".into();
    key.sound = Some(FrameSound::new("sound"));
    key.controller_elements.push("a".into());
    timeline.scripts.push(FrameScript {
        frame: 0,
        layer: Some(id.clone()),
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: "stop();".into(),
        },
    });
    let mut second_layer = timeline.layers[0].clone();
    second_layer.id = "other".into();
    second_layer.name = "Other".into();
    second_layer.keyframes = vec![Keyframe {
        elements: vec![element("other-art", rectangle(), 10.)],
        ..Default::default()
    }];
    timeline.layers.push(second_layer);
    editor.project.upgrade_format_for_features();
    editor.project.validate().unwrap();
    let before = editor.project.clone();
    editor.frame = 4;
    editor.timeline_edit.include_scripts = true;
    let range = FrameRange {
        layers: vec![id.clone()],
        start: 4,
        end: 4,
    };

    for action in [Some(egui::Key::Delete), Some(egui::Key::Backspace), None] {
        editor.workspace.timeline_prefs.auto_keyframe = action == Some(egui::Key::Backspace);
        editor.select_frame_range(range.clone());
        assert!(
            editor
                .command_menu_state(Some(&ctx), CommandId::EditClear)
                .enabled
        );
        if let Some(key) = action {
            press(&mut editor, &ctx, key, egui::Modifiers::NONE);
        } else {
            assert!(editor.execute_menu_command(&ctx, CommandId::EditClear));
        }
        let mut expected = before.clone();
        let cleared = &mut expected.symbols[0].timeline.layers[0].keyframes[0];
        cleared.elements.clear();
        cleared.controller_elements.clear();
        assert_eq!(editor.project, expected);
        assert_eq!(editor.frame, 4);
        assert!(
            !editor
                .command_menu_state(Some(&ctx), CommandId::EditClear)
                .enabled
        );
        editor.project.validate().unwrap();
        undo_restores(&mut editor, &before);
    }

    // Alt-Backspace still blanks only the selected cells, splitting the held artwork.
    editor.select_frame_range(range.clone());
    press(
        &mut editor,
        &ctx,
        egui::Key::Backspace,
        egui::Modifiers::ALT,
    );
    let layer = &editor.symbol().timeline.layers[0];
    assert_eq!(sample_layer(layer, 3).len(), 2);
    assert!(sample_layer(layer, 4).is_empty());
    assert_eq!(sample_layer(layer, 5).len(), 2);
    undo_restores(&mut editor, &before);

    // Stage focus wins over a remembered, inactive Timeline selection.
    for auto_keyframe in [false, true] {
        editor.workspace.timeline_prefs.auto_keyframe = auto_keyframe;
        editor.timeline_edit.focused = false;
        editor.select_single_id("a".into());
        press(&mut editor, &ctx, egui::Key::Delete, egui::Modifiers::NONE);
        let layer = &editor.symbol().timeline.layers[0];
        assert_eq!(
            sample_layer(layer, 3).len(),
            if auto_keyframe { 2 } else { 1 }
        );
        assert_eq!(sample_layer(layer, 4).len(), 1);
        assert_eq!(sample_layer(layer, 4)[0].id, "b");
        editor.project.validate().unwrap();
        undo_restores(&mut editor, &before);
    }

    // A selected locked exposure cannot redirect deletion to a different layer.
    editor.symbol_mut().timeline.layers[0].locked = true;
    editor.select_frame_range(range);
    let locked = editor.project.clone();
    assert!(!editor.execute_menu_command(&ctx, CommandId::EditClear));
    press(&mut editor, &ctx, egui::Key::Delete, egui::Modifiers::NONE);
    assert_eq!(editor.project, locked);
}

#[test]
fn t535_edit_clear_removes_motion_poses_even_when_art_is_also_selected() {
    let mut editor = clip_editor();
    editor.toggle_tween(TweenKind::Motion);
    editor.frame = 5;
    editor.select_single_id("clip".into());
    editor.transact(|e| {
        e.ensure_selected_key();
        e.selected_element_mut().unwrap().transform.x = 50.;
    });
    let before = editor.project.clone();
    let id = editor.symbol().timeline.layers[0].id.clone();
    editor.select_frame_range(FrameRange {
        layers: vec![id],
        start: 5,
        end: 5,
    });
    assert!(!editor.selection.is_empty());
    editor.edit_clear();
    let layer = &editor.symbol().timeline.layers[0];
    assert_eq!(layer.keyframes.len(), 2);
    assert!(layer.keyframes[0].tween.is_none());
    assert_eq!(
        layer.keyframes[1],
        before.symbols[0].timeline.layers[0].keyframes[2]
    );
    assert!((0..10).all(|frame| sample_layer(layer, frame).is_empty()));
    editor.project.validate().unwrap();
    undo_restores(&mut editor, &before);
}
