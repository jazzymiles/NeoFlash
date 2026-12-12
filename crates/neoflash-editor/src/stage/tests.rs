//! Unit tests for symbol edit context clipping, stage tools, and stage context menus.

use super::*;

#[cfg(test)]
mod symbol_context_tests {
    use super::*;

    fn draw(id: &str, group: Option<&str>) -> AuthoredDraw {
        AuthoredDraw {
            item: DrawItem {
                element_id: id.into(),
                name: String::new(),
                instance_path: vec![id.into()],
                layer_id: "layer".into(),
                transform: [1., 0., 0., 1., 0., 0.],
                alpha: 1.,
                color_transform: ColorTransform::default(),
                bitmap_fill: None,
                mesh_fill: None,
                path_fingerprint: None,
                kind: ElementKind::Rectangle {
                    width: 10.,
                    height: 10.,
                    fill: [0, 0, 0, 255],
                    stroke: [0; 4],
                    stroke_width: 0.,
                },
            },
            clip_ids: vec![],
            outline_color: None,
            mask_group: group.map(str::to_owned),
            blend_mode: BlendMode::Normal,
        }
    }

    #[test]
    fn inherited_inverted_clip_wraps_the_composited_child_once() {
        let inherited = SymbolContextClips {
            ids: vec!["inverted-parent".into()],
            clips: vec![RuntimeClip {
                id: "inverted-parent".into(),
                components: vec![],
                alpha_components: None,
                invert: true,
            }],
        };
        let mut scene = AuthoredScene {
            draws: vec![draw("plain", None), draw("grouped", Some("inner"))],
            clips: vec![],
            mask_groups: vec![AuthoredMaskGroup {
                id: "inner".into(),
                parent_id: None,
                clip_ids: vec![],
                blend_mode: BlendMode::Normal,
            }],
        };

        inherited.attach(&mut scene, "test");

        let wrapper = scene
            .mask_groups
            .iter()
            .find(|group| group.id == "@symbol-edit-context:test")
            .expect("inverted clips need the same composite wrapper as alpha masks");
        assert_eq!(wrapper.clip_ids, ["inverted-parent"]);
        assert_eq!(
            scene.draws[0].mask_group.as_deref(),
            Some(wrapper.id.as_str())
        );
        assert_eq!(
            scene.mask_groups[0].parent_id.as_deref(),
            Some(wrapper.id.as_str())
        );
        assert!(
            scene
                .draws
                .iter()
                .all(|draw| { draw.clip_ids.iter().any(|id| id == "inverted-parent") })
        );
    }
}

#[cfg(test)]
mod stage_tools_and_context_menu_tests {
    use super::deco_spray::{StageDecoEffect, StageDecoOptions, StageSprayOptions};
    use super::ik::{Gizmo3dHandle, Stage3dAuthoringState};
    use super::properties_tool::StageStickyToolMode;
    use super::*;
    use crate::app::ScriptTarget;
    use crate::selection::SelectionTarget;

    fn make_test_editor() -> Editor {
        let ctx = egui::Context::default();
        Editor::from_project(&ctx, Project::blank())
    }

    fn make_test_element(id: &str, name: &str, x: f64, y: f64, kind: ElementKind) -> Element {
        let mut el = generate_deco_elements(
            DecoEffectKind::FlowerBrush,
            [0.0, 0.0],
            100.0,
            20.0,
            [0, 0, 0, 255],
            [0, 0, 0, 255],
        )
        .into_iter()
        .next()
        .expect("template element");
        el.id = id.into();
        el.name = name.into();
        el.transform = Transform {
            x,
            y,
            ..Transform::default()
        };
        el.merge = false;
        el.kind = kind;
        el
    }

    fn sel_target(editor: &Editor, element_id: &str) -> SelectionTarget {
        let layer_id = editor.symbol().timeline.layers[0].id.clone();
        SelectionTarget {
            layer: layer_id,
            element: element_id.into(),
        }
    }

    fn add_symbol_with_rect(editor: &mut Editor, sym_id: &str, name: &str, kind: SymbolKind) -> Id {
        let mut sym = editor.project.symbols[0].clone();
        sym.id = sym_id.into();
        sym.name = name.into();
        sym.kind = kind;
        sym.folder.clear();
        sym.linkage_id = None;
        sym.class_name = None;
        sym.set_scale9_grid(None);
        sym.timeline.frame_count = if kind == SymbolKind::Button { 4 } else { 1 };
        sym.timeline.guides.clear();
        sym.timeline.layers.truncate(1);
        let layer = &mut sym.timeline.layers[0];
        layer.id = format!("{sym_id}-layer");
        layer.properties = LayerProperties::default();
        layer.keyframes.truncate(1);
        let kf = &mut layer.keyframes[0];
        kf.frame = 0;
        kf.elements = vec![make_test_element(
            &format!("{sym_id}-rect"),
            "",
            0.0,
            0.0,
            ElementKind::Rectangle {
                width: 40.0,
                height: 30.0,
                fill: [200, 80, 60, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
        )];
        editor.project.symbols.push(sym);
        sym_id.into()
    }

    fn place_instance_on_root(
        editor: &mut Editor,
        el_id: &str,
        symbol_id: &str,
        x: f64,
        y: f64,
        playback: InstancePlayback,
    ) {
        let root_id = editor.project.root.clone();
        let sym = editor.project.symbol_mut(&root_id).unwrap();
        sym.timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                el_id,
                el_id,
                x,
                y,
                ElementKind::Instance {
                    symbol_id: symbol_id.into(),
                    playback,
                },
            ));
    }

    #[test]
    fn t190_stage_context_actions_eligibility_default_events_and_sticky_right_click() {
        let mut editor = make_test_editor();
        let mc_sym = add_symbol_with_rect(&mut editor, "mc-sym", "HeroMC", SymbolKind::MovieClip);
        let btn_sym = add_symbol_with_rect(&mut editor, "btn-sym", "PlayBtn", SymbolKind::Button);
        let gfx_sym = add_symbol_with_rect(&mut editor, "gfx-sym", "BadgeGfx", SymbolKind::Graphic);

        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        place_instance_on_root(
            &mut editor,
            "inst-mc",
            &mc_sym,
            20.0,
            20.0,
            InstancePlayback::Independent,
        );
        place_instance_on_root(
            &mut editor,
            "inst-btn",
            &btn_sym,
            100.0,
            20.0,
            InstancePlayback::SingleFrame(0),
        );
        place_instance_on_root(
            &mut editor,
            "inst-gfx",
            &gfx_sym,
            180.0,
            20.0,
            InstancePlayback::Loop,
        );
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "raw-shape",
                "",
                260.0,
                20.0,
                ElementKind::Rectangle {
                    width: 30.0,
                    height: 30.0,
                    fill: [50, 120, 220, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
            ));

        // Right-clicking under a sticky tool (Brush / Deco) selects the clicked placement.
        editor.tool = Tool::Brush;
        editor.set_stage_sticky_tool_mode(StageStickyToolMode::Deco);
        let ctx = egui::Context::default();
        let mut picked_under_brush = None;
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                let scene = evaluate(&editor.project, &root_id, 0);
                picked_under_brush = editor.select_stage_context_target(
                    &scene,
                    p,
                    Pos2::new(110.0, 30.0),
                    StageMapping::identity(),
                );
            });
        });
        assert_eq!(picked_under_brush.as_deref(), Some("inst-btn"));
        assert_eq!(
            editor.selection.targets,
            vec![sel_target(&editor, "inst-btn")]
        );
        assert!(editor.can_open_selected_object_actions());

        // Snapshot project & undo state before opening Actions on empty Button instance.
        let project_before = editor.project.clone();
        let undo_len_before = editor.history.undo_len();
        editor.playing = true;
        editor.script_event = ObjectEvent::EnterFrame;
        assert!(editor.open_selected_object_actions());
        assert!(!editor.playing, "opening Actions must stop playback");
        assert!(matches!(editor.script_target, ScriptTarget::Object));
        assert_eq!(
            editor.script_event,
            ObjectEvent::Click,
            "empty Button instance must default to Click"
        );
        assert_eq!(
            editor.history.undo_len(),
            undo_len_before,
            "opening Actions on empty Button must not push Undo"
        );
        assert_eq!(
            editor.project, project_before,
            "opening Actions on empty Button must not create ObjectScript or keyframe"
        );

        // Selecting an empty MovieClip instance defaults to Load without mutating the project.
        let t_mc = sel_target(&editor, "inst-mc");
        editor.set_selection(vec![t_mc.clone()]);
        assert!(editor.can_open_selected_object_actions());
        assert!(editor.open_selected_object_actions());
        assert!(matches!(editor.script_target, ScriptTarget::Object));
        assert_eq!(
            editor.script_event,
            ObjectEvent::Load,
            "empty MovieClip instance must default to Load"
        );
        assert_eq!(editor.history.undo_len(), undo_len_before);
        assert_eq!(editor.project, project_before);

        // When handlers exist on the instance, preserve matching event or pick first existing handler.
        let obj_script: ObjectScript = serde_json::from_value(serde_json::json!({
            "event": "enter_frame",
            "script": {
                "id": "script-ef",
                "name": "onEnterFrame",
                "language": "action_script2",
                "source": "this._x += 1;"
            }
        }))
        .expect("deserialize ObjectScript");
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .iter_mut()
            .find(|e| e.id == "inst-mc")
            .unwrap()
            .scripts
            .push(obj_script);
        editor.script_event = ObjectEvent::Click;
        assert!(editor.open_selected_object_actions());
        assert_eq!(editor.script_event, ObjectEvent::EnterFrame);

        // Disabled for Graphic instances, raw shapes, multi-selection, and locked layers.
        let t_gfx = sel_target(&editor, "inst-gfx");
        let t_raw = sel_target(&editor, "raw-shape");
        let t_btn = sel_target(&editor, "inst-btn");
        editor.set_selection(vec![t_gfx]);
        assert!(!editor.can_open_selected_object_actions());
        editor.set_selection(vec![t_raw.clone()]);
        assert!(!editor.can_open_selected_object_actions());
        editor.set_selection(vec![t_mc.clone(), t_btn.clone()]);
        assert!(!editor.can_open_selected_object_actions());

        editor.set_selection(vec![t_mc]);
        editor.toggle_selected_layers_lock(0);
        assert!(!editor.can_open_selected_object_actions());
        editor.toggle_selected_layers_lock(0);

        // F9 (`open_actions_for_current_context`) opens Object target when eligible instance is selected,
        // and Frame target when a non-actionable element or nothing is selected.
        editor.set_selection(vec![t_btn]);
        editor.open_actions_for_current_context();
        assert!(matches!(editor.script_target, ScriptTarget::Object));
        assert_eq!(editor.script_event, ObjectEvent::Click);

        editor.set_selection(vec![t_raw]);
        editor.open_actions_for_current_context();
        assert!(matches!(editor.script_target, ScriptTarget::Frame));
    }

    #[test]
    fn t177_stage_and_library_trace_bitmap_context_workflow() {
        let mut editor = make_test_editor();
        // Minimal valid 4x4 PNG image (red/blue pixels).
        let mut png_bytes = Vec::new();
        {
            let mut img = image::RgbaImage::new(4, 4);
            for y in 0..4 {
                for x in 0..4 {
                    let px = if x < 2 {
                        image::Rgba([220, 40, 40, 255])
                    } else {
                        image::Rgba([40, 90, 220, 255])
                    };
                    img.put_pixel(x, y, px);
                }
            }
            let mut cursor = std::io::Cursor::new(&mut png_bytes);
            image::DynamicImage::ImageRgba8(img)
                .write_to(&mut cursor, image::ImageFormat::Png)
                .expect("encode test png");
        }
        let res_unit =
            ResourceUnit::from_bytes("res-bmp", "sprite.png", "image/png", &png_bytes).unwrap();
        editor.project.resources.push(res_unit);
        editor.project.format_version = editor.project.format_version.max(3);
        editor.project.upgrade_format_for_features();

        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "placed-bmp",
                "",
                10.0,
                15.0,
                ElementKind::Bitmap {
                    resource_id: "res-bmp".into(),
                    width: 4,
                    height: 4,
                    smoothing: false,
                },
            ));

        // Right-clicking placed bitmap under Rectangle tool selects it and enables Stage bitmap commands.
        editor.tool = Tool::Rectangle;
        let ctx = egui::Context::default();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                let scene = evaluate(&editor.project, &root_id, 0);
                let picked = editor.select_stage_context_target(
                    &scene,
                    p,
                    Pos2::new(12.0, 17.0),
                    StageMapping::identity(),
                );
                assert_eq!(picked.as_deref(), Some("placed-bmp"));
            });
        });
        assert_eq!(
            editor.selected_stage_bitmap_resource_id().as_deref(),
            Some("res-bmp")
        );
        assert!(editor.can_trace_bitmap());
        editor.open_trace_bitmap_dialog(&ctx);
        assert!(editor.bitmap_trace.dialog.is_some());
        editor.bitmap_trace.dialog = None;

        editor.open_bitmap_properties_dialog(&ctx, None);

        // Library-only trace creates a new editable vector symbol while preserving the source bitmap resource
        // in one atomic Undo step.
        editor.clear_selection();
        let symbols_before = editor.project.symbols.len();
        let undo_before = editor.history.undo_len();
        let created_sym_id = editor
            .trace_library_bitmap_resource("res-bmp")
            .expect("library bitmap trace should succeed");
        assert_eq!(editor.project.symbols.len(), symbols_before + 1);
        assert_eq!(editor.history.undo_len(), undo_before + 1);
        assert!(
            editor.project.resources.iter().any(|u| u.id == "res-bmp"),
            "source bitmap resource must remain untouched"
        );
        let traced_sym = editor
            .project
            .symbol(&created_sym_id)
            .expect("new traced symbol in library");
        assert_eq!(traced_sym.kind, SymbolKind::Graphic);
        assert!(
            traced_sym.timeline.layers[0].keyframes[0]
                .elements
                .iter()
                .all(|el| matches!(el.kind, ElementKind::Path { .. }))
        );
        assert!(
            !traced_sym.timeline.layers[0].keyframes[0]
                .elements
                .is_empty()
        );
        assert_eq!(
            editor.library_selected.as_deref(),
            Some(created_sym_id.as_str())
        );

        // Single Undo removes the traced symbol and restores the previous state cleanly.
        editor.undo();
        assert_eq!(editor.project.symbols.len(), symbols_before);
        assert!(editor.project.resources.iter().any(|u| u.id == "res-bmp"));
    }

    #[test]
    fn t180_stage_deco_and_spray_gestures_respect_transform_lock_and_single_undo() {
        let mut editor = make_test_editor();
        let leaf_sym = add_symbol_with_rect(&mut editor, "leaf-sym", "Leaf", SymbolKind::Graphic);
        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        editor
            .project
            .symbol_mut(&root_id)
            .unwrap()
            .timeline
            .frame_count = 3;
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0]
            .keyframes
            .push(Keyframe {
                frame: 2,
                elements: vec![make_test_element(
                    "existing-frame-two",
                    "Existing",
                    200.0,
                    80.0,
                    ElementKind::Rectangle {
                        width: 24.0,
                        height: 24.0,
                        fill: [180, 80, 40, 255],
                        stroke: [0, 0, 0, 0],
                        stroke_width: 0.0,
                    },
                )],
                label: "preserve destination".into(),
                ..Keyframe::default()
            });

        // Configure animated Deco Vine Fill with step frames and custom branch angle.
        editor.set_stage_deco_options(StageDecoOptions {
            effect_index: StageDecoEffect::VineFill.index(),
            branch_angle_deg: 40.0,
            scale_pct: 115.0,
            segment_px: 24.0,
            step_frames: 2,
            animate_pattern: true,
            primary_color: [36, 160, 88, 255],
            secondary_color: [220, 190, 60, 255],
        });

        let before_deco = editor.project.clone();
        let undo_before = editor.history.undo_len();
        let created_deco = editor.apply_stage_deco_local_gesture(&[[40.0, 40.0], [120.0, 80.0]]);
        assert!(!created_deco.is_empty());
        assert_eq!(
            editor
                .selection
                .targets
                .iter()
                .map(|t| t.element.clone())
                .collect::<Vec<_>>(),
            created_deco
        );
        assert_eq!(
            editor.history.undo_len(),
            undo_before + 1,
            "one Deco gesture must commit as one Undo step"
        );
        assert!(
            editor.symbol().timeline.layers[0].keyframes.len() > 1,
            "animated Deco gesture must step keyframes across the timeline"
        );
        let occupied = editor.symbol().timeline.layers[0].key_at(2).unwrap();
        assert_eq!(occupied.label, "preserve destination");
        assert!(
            occupied
                .elements
                .iter()
                .any(|element| element.id == "existing-frame-two"),
            "animated Deco must preserve unrelated artwork on an occupied destination key"
        );

        editor.undo();
        assert_eq!(editor.project, before_deco);

        // Spray Brush gesture with Library symbol instances and deterministic seed.
        editor.set_stage_spray_options(StageSprayOptions {
            symbol_id: Some(leaf_sym),
            use_dots: false,
            fill: [50, 140, 240, 255],
            scale_w_pct: 90.0,
            scale_h_pct: 90.0,
            random_scaling: true,
            rotate_symbol: true,
            random_rotation: true,
            brush_width: 36.0,
            brush_height: 20.0,
            brush_angle_deg: 25.0,
            seed: 42,
        });
        let undo_before_spray = editor.history.undo_len();
        let sprayed =
            editor.apply_stage_spray_local_gesture(&[[30.0, 30.0], [90.0, 50.0], [150.0, 70.0]]);
        assert!(!sprayed.is_empty());
        assert_eq!(
            editor
                .selection
                .targets
                .iter()
                .map(|t| t.element.clone())
                .collect::<Vec<_>>(),
            sprayed
        );
        assert_eq!(
            editor.history.undo_len(),
            undo_before_spray + 1,
            "one Spray Brush drag must commit as one Undo step"
        );

        // Locked layer refuses both Deco and Spray gestures.
        editor.symbol_mut().timeline.layers[0].locked = true;
        assert!(
            editor
                .apply_stage_deco_local_gesture(&[[10.0, 10.0]])
                .is_empty()
        );
        assert!(
            editor
                .apply_stage_spray_local_gesture(&[[10.0, 10.0]])
                .is_empty()
        );
        editor.symbol_mut().timeline.layers[0].locked = false;

        editor.undo();
        assert!(
            editor.symbol().timeline.layers[0].keyframes[0]
                .elements
                .is_empty()
        );

        // Auto-key creation belongs to the gesture's Undo record, not to an earlier edit.
        editor.frame = 1;
        editor.workspace.timeline_prefs.auto_keyframe = true;
        let before_auto_key = editor.project.clone();
        let sprayed = editor.apply_stage_spray_local_gesture(&[[20.0, 20.0], [60.0, 30.0]]);
        assert!(!sprayed.is_empty());
        assert!(
            editor.symbol().timeline.layers[0]
                .keyframes
                .iter()
                .any(|key| key.frame == 1)
        );
        editor.undo();
        assert_eq!(editor.project, before_auto_key);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t186_stage_bone_bind_puppet_warp_and_3d_gizmo_authoring_workflows() {
        let mut editor = make_test_editor();
        let part_sym = add_symbol_with_rect(&mut editor, "limb-sym", "Limb", SymbolKind::MovieClip);
        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .clear();
        place_instance_on_root(
            &mut editor,
            "upper-arm",
            &part_sym,
            20.0,
            40.0,
            InstancePlayback::Independent,
        );
        place_instance_on_root(
            &mut editor,
            "forearm",
            &part_sym,
            90.0,
            40.0,
            InstancePlayback::Independent,
        );
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "cape-path",
                "",
                0.0,
                0.0,
                ElementKind::Path {
                    commands: vec![
                        PathCommand::MoveTo { x: 20.0, y: 40.0 },
                        PathCommand::LineTo { x: 90.0, y: 40.0 },
                        PathCommand::LineTo { x: 150.0, y: 40.0 },
                    ],
                    fill_rule: FillRule::NonZero,
                    fill: [0, 0, 0, 0],
                    stroke: [240, 120, 40, 255],
                    stroke_width: 3.0,
                },
            ));

        // 1. Bone & Bind authoring: connect bones, drag CCD effector, bind vertices, and bake to keyframes.
        let leaf_bone = editor
            .stage_connect_ik_bone("upper-arm", "forearm")
            .expect("connect IK bone between upper-arm and forearm");
        editor.symbol_mut().timeline.frame_count = 2;
        editor.frame = 1;
        editor.workspace.timeline_prefs.auto_keyframe = true;
        let before_auto_key_pose = editor.project.clone();
        assert!(editor.stage_drag_ik_effector([105.0, 90.0], None));
        assert!(
            editor.symbol().timeline.layers[0]
                .keyframes
                .iter()
                .any(|key| key.frame == 1)
        );
        editor.undo();
        assert_eq!(editor.project, before_auto_key_pose);
        editor.frame = 0;
        assert!(editor.stage_drag_ik_effector([120.0, 100.0], None));

        assert!(editor.stage_bind_select_vertices("cape-path", vec![0, 1]));
        assert!(
            editor
                .stage_bind_assign_vertices_to_bone("cape-path", &leaf_bone, &[0, 1], 1.0, false)
                .is_some()
        );

        let baked = editor.stage_bake_ik_to_keyframes(0, 3);
        assert_eq!(baked, 4);

        // 2. Puppet / Asset Warp authoring: place pin, drag pin to deform mesh, reset, and delete pin.
        let pin_id = editor
            .stage_place_puppet_pin("cape-path", [90.0, 40.0], WarpPinKind::Open)
            .expect("place puppet pin");
        assert!(editor.stage_drag_puppet_pin("cape-path", &pin_id, [90.0, 85.0], 15.0));
        let deformed_cmd = &editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .iter()
            .find(|e| e.id == "cape-path")
            .unwrap()
            .kind;
        if let ElementKind::Path { commands, .. } = deformed_cmd {
            assert!(
                matches!(commands[1], PathCommand::LineTo { y, .. } if y > 60.0),
                "dragging puppet pin must deform the path vertex live"
            );
        } else {
            panic!("expected deformed path");
        }
        assert!(editor.stage_reset_puppet_pins("cape-path"));
        assert!(editor.stage_delete_puppet_pin("cape-path", &pin_id));

        // 3. 3D Translation & 3D Rotation gizmo handles on selected MovieClip instance.
        let t_upper = sel_target(&editor, "upper-arm");
        editor.set_selection(vec![t_upper]);
        let undo_before_3d = editor.history.undo_len();
        assert!(editor.stage_drag_3d_gizmo("upper-arm", Gizmo3dHandle::TranslateZ, 18.0, -24.0,));
        assert!(editor.stage_drag_3d_gizmo("upper-arm", Gizmo3dHandle::RotateY, 30.0, 0.0,));
        assert!(
            editor.stage_drag_3d_gizmo("upper-arm", Gizmo3dHandle::VanishingPoint, 12.0, -8.0,)
        );
        let state_3d: Stage3dAuthoringState = editor.element_3d_state("upper-arm");
        assert!(state_3d.translate_3d[2].abs() > 1.0);
        assert!(state_3d.rotate_3d[1].abs() > 1.0);
        assert_eq!(editor.history.undo_len(), undo_before_3d + 3);
        let (_, _, geom) = editor
            .selected_3d_gizmo_screen_geometry(Pos2::ZERO, StageMapping::identity())
            .expect("3D gizmo screen geometry");
        assert!(geom.center.distance(geom.x_tip) > 10.0);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t199_global_secondary_press_outside_stage_response_does_not_retarget_selection() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        editor.project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
            .elements
            .push(make_test_element(
                "outside-stage-response",
                "",
                140.0,
                140.0,
                ElementKind::Rectangle {
                    width: 30.0,
                    height: 30.0,
                    fill: [80, 120, 200, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
            ));
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::splat(300.0))),
            events: vec![
                egui::Event::PointerMoved(Pos2::new(150.0, 150.0)),
                egui::Event::PointerButton {
                    pos: Pos2::new(150.0, 150.0),
                    button: egui::PointerButton::Secondary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..egui::RawInput::default()
        };
        let _ = ctx.run(input, |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let response = ui.interact(
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(100.0, 100.0)),
                    ui.id().with("bounded-stage-response"),
                    egui::Sense::click(),
                );
                let scene = evaluate(&editor.project, &root_id, 0);
                editor.stage_context_menu(
                    &response,
                    &scene,
                    ui.painter(),
                    StageMapping::identity(),
                    Pos2::ZERO,
                );
            });
        });
        assert!(editor.selection.is_empty());
    }

    fn collect_clipped_texts(shapes: &[egui::epaint::ClippedShape], out: &mut Vec<String>) {
        for cs in shapes {
            match &cs.shape {
                Shape::Text(t) => out.push(t.galley.text().to_owned()),
                Shape::Vec(nested) => {
                    for s in nested {
                        if let Shape::Text(t) = s {
                            out.push(t.galley.text().to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    #[test]
    fn stage_ab_live_stage_rendering_split_vertical_and_command_ids() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.frame_count = 6;
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "ab-shape",
                    "AB",
                    20.0,
                    30.0,
                    ElementKind::Rectangle {
                        width: 60.0,
                        height: 40.0,
                        fill: [220, 60, 40, 255],
                        stroke: [20, 20, 20, 255],
                        stroke_width: 2.0,
                    },
                ));
            let mut k5 = sym.timeline.layers[0].keyframes[0].clone();
            k5.frame = 5;
            k5.elements[0].transform.x = 180.0;
            sym.timeline.layers[0].keyframes.push(k5);
        }

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());
        editor.seek_frame(0);
        editor.execute_command(&ctx, crate::commands::CommandId::CaptureStageA);
        editor.seek_frame(5);
        editor.execute_command(&ctx, crate::commands::CommandId::CaptureStageB);
        editor.execute_command(&ctx, crate::commands::CommandId::ToggleStageAbSplit);
        assert_eq!(editor.stage_ab_mode(), StageAbMode::SplitVertical);
        let (snap_a, snap_b) = editor.stage_ab_snapshots();
        assert!(snap_a.is_some());
        assert!(snap_b.is_some());

        // Render Editor::stage with SplitVertical mode active
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            ..egui::RawInput::default()
        };
        let output = ctx.run(input, |ctx| {
            editor.stage(ctx);
        });
        let mut texts = Vec::new();
        collect_clipped_texts(&output.shapes, &mut texts);
        assert!(
            texts.iter().any(|t| t == "A"),
            "expected 'A' badge in Stage A/B SplitVertical overlay, got: {texts:?}"
        );
        assert!(
            texts.iter().any(|t| t == "B"),
            "expected 'B' badge in Stage A/B SplitVertical overlay, got: {texts:?}"
        );
        // Verify clipped left/right snapshot regions and vertical split divider line were emitted
        let has_vline = output
            .shapes
            .iter()
            .any(|cs| matches!(cs.shape, Shape::LineSegment { .. }));
        assert!(has_vline, "expected vertical split line on Stage");

        // Test interactive split ratio update and CommandId::ApplyMotionWiggler
        editor.set_stage_ab_split(0.35);
        assert!((editor.stage_ab_split_ratio() - 0.35).abs() < 1e-5);

        editor.seek_frame(0);
        let target = sel_target(&editor, "ab-shape");
        editor.set_selection(vec![target]);
        editor.execute_command(&ctx, crate::commands::CommandId::ApplyMotionWiggler);
        assert!(
            editor.symbol().timeline.layers[0].keyframes.len() > 2,
            "ApplyMotionWiggler should materialize intermediate motion keys"
        );
        assert!(editor.project.validate().is_ok());
    }

    fn stage_screen_pos_for_test(editor: &Editor, stage_pt: [f64; 2]) -> Pos2 {
        let canvas_rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        let page = Rect::from_center_size(
            canvas_rect.center() + editor.pan,
            Vec2::new(editor.project.width as f32, editor.project.height as f32) * editor.zoom,
        );
        page.min + Vec2::new(stage_pt[0] as f32, stage_pt[1] as f32) * editor.zoom
    }

    fn run_stage_pointer_drag(
        ctx: &egui::Context,
        editor: &mut Editor,
        from_stage: [f64; 2],
        to_stage: [f64; 2],
        modifiers: egui::Modifiers,
    ) {
        let warmup = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            ..egui::RawInput::default()
        };
        let _ = ctx.run(warmup, |ctx| editor.stage(ctx));
        let from_screen = stage_screen_pos_for_test(editor, from_stage);
        let mid_screen = from_screen.lerp(stage_screen_pos_for_test(editor, to_stage), 0.5);
        let to_screen = stage_screen_pos_for_test(editor, to_stage);
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            modifiers,
            events: vec![
                egui::Event::PointerMoved(from_screen),
                egui::Event::PointerButton {
                    pos: from_screen,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers,
                },
                egui::Event::PointerMoved(mid_screen),
                egui::Event::PointerMoved(to_screen),
                egui::Event::PointerButton {
                    pos: to_screen,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers,
                },
            ],
            ..egui::RawInput::default()
        };
        let _ = ctx.run(input, |ctx| editor.stage(ctx));
    }

    fn run_stage_pointer_click(
        ctx: &egui::Context,
        editor: &mut Editor,
        at_stage: [f64; 2],
        modifiers: egui::Modifiers,
    ) {
        run_stage_pointer_drag(ctx, editor, at_stage, at_stage, modifiers);
    }

    #[test]
    fn t271_live_stage_envelope_4x4_and_perspective_2x2_gizmos_drag_and_one_step_undo() {
        use crate::vector::FreeTransformSubmode;

        let mut editor = make_test_editor();
        editor.stage_view.prefs.rulers = false;
        editor.stage_view.prefs.objects_snap = false;
        editor.stage_view.prefs.grid_snap = false;
        editor.stage_view.prefs.guides_snap = false;
        editor.stage_view.prefs.pixels_snap = false;
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "warp-rect",
                    "WarpRect",
                    100.0,
                    100.0,
                    ElementKind::Rectangle {
                        width: 240.0,
                        height: 120.0,
                        fill: [70, 140, 230, 255],
                        stroke: [20, 30, 50, 255],
                        stroke_width: 2.0,
                    },
                ));
        }
        let target = sel_target(&editor, "warp-rect");
        editor.set_selection(vec![target]);
        editor.tool = Tool::FreeTransform;
        editor.set_free_transform_submode(FreeTransformSubmode::Envelope);

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());

        // 1. Verify 16 (4x4) Envelope lattice handles are exposed and hit-testable
        let handles_before = editor.envelope_warp_handles();
        assert_eq!(handles_before.len(), 16);
        let h_1_1 = handles_before
            .iter()
            .find(|&&(r, c, _)| r == 1 && c == 1)
            .expect("(1,1) lattice handle")
            .2;
        assert_eq!(
            editor.hit_test_envelope_warp_handle(h_1_1, 8.0),
            Some((1, 1))
        );

        // Drag interior handle (1, 1) on the live Stage and verify deformation + 1-step Undo
        let target_1_1 = [h_1_1[0] + 36.0, h_1_1[1] - 28.0];
        run_stage_pointer_drag(&ctx, &mut editor, h_1_1, target_1_1, egui::Modifiers::NONE);

        let handles_after = editor.envelope_warp_handles();
        let moved_1_1 = handles_after
            .iter()
            .find(|&&(r, c, _)| r == 1 && c == 1)
            .unwrap()
            .2;
        assert!(
            (moved_1_1[0] - target_1_1[0]).hypot(moved_1_1[1] - target_1_1[1]) < 1.0,
            "expected handle (1,1) at {target_1_1:?}, got {moved_1_1:?}"
        );
        assert!(matches!(
            editor.selected_element().unwrap().kind,
            ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
        ));

        // 1-step Undo restores unwarped rectangle and original 4x4 lattice handles
        editor.undo();
        assert!(matches!(
            editor.selected_element().unwrap().kind,
            ElementKind::Rectangle { .. }
        ));
        let handles_undone = editor.envelope_warp_handles();
        let restored_1_1 = handles_undone
            .iter()
            .find(|&&(r, c, _)| r == 1 && c == 1)
            .unwrap()
            .2;
        assert!((restored_1_1[0] - h_1_1[0]).hypot(restored_1_1[1] - h_1_1[1]) < 1e-4);

        // 2. Switch to Perspective (2x2 corner handles) and drag corner 0 (TL) on the live Stage
        editor.set_free_transform_submode(FreeTransformSubmode::Perspective);
        let corners_before = editor.perspective_corners().expect("4 perspective corners");
        assert_eq!(
            editor.hit_test_perspective_corner(corners_before[0], 8.0),
            Some(0)
        );
        let new_tl = [corners_before[0][0] + 30.0, corners_before[0][1] + 22.0];
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            corners_before[0],
            new_tl,
            egui::Modifiers::NONE,
        );

        let corners_after = editor
            .perspective_corners()
            .expect("corners after perspective drag");
        assert!(
            (corners_after[0][0] - new_tl[0]).hypot(corners_after[0][1] - new_tl[1]) < 1.0,
            "expected corner 0 at {new_tl:?}, got {:?}",
            corners_after[0]
        );

        // 1-step Undo restores initial rectangle and corners
        editor.undo();
        let corners_restored = editor.perspective_corners().expect("corners restored");
        assert!(
            (corners_restored[0][0] - corners_before[0][0])
                .hypot(corners_restored[0][1] - corners_before[0][1])
                < 1e-4
        );
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t271_live_stage_asset_warp_pin_creation_drag_deformation_delete_and_undo() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "puppet-shape",
                    "PuppetShape",
                    120.0,
                    120.0,
                    ElementKind::Rectangle {
                        width: 200.0,
                        height: 120.0,
                        fill: [220, 100, 60, 255],
                        stroke: [30, 30, 30, 255],
                        stroke_width: 2.0,
                    },
                ));
        }
        let target = sel_target(&editor, "puppet-shape");
        editor.set_selection(vec![target]);
        editor.tool = Tool::AssetWarp;

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());

        // 1. Click inside shape on Stage to create first WarpPin
        let pin1_pos = [160.0, 180.0];
        run_stage_pointer_click(&ctx, &mut editor, pin1_pos, egui::Modifiers::NONE);
        let pins = editor.asset_warp_stage_pins();
        assert_eq!(pins.len(), 1, "expected 1 WarpPin after Stage click");
        assert!(editor.hit_test_asset_warp_pin(pin1_pos, 8.0).is_some());

        // 2. Click inside shape away from pin1 to create second WarpPin
        let pin2_pos = [280.0, 180.0];
        run_stage_pointer_click(&ctx, &mut editor, pin2_pos, egui::Modifiers::NONE);
        assert_eq!(editor.asset_warp_stage_pins().len(), 2);

        // 3. Drag pin2 on Stage to deform the shape mesh
        let pin2_dragged = [325.0, 225.0];
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            pin2_pos,
            pin2_dragged,
            egui::Modifiers::NONE,
        );
        let pins_after_drag = editor.asset_warp_stage_pins();
        assert!(
            (pins_after_drag[1].1[0] - pin2_dragged[0])
                .hypot(pins_after_drag[1].1[1] - pin2_dragged[1])
                < 1.0
        );
        assert!(
            matches!(
                editor.selected_sampled().unwrap().kind,
                ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
            ),
            "dragging a WarpPin on Stage should deform the live sampled vector shape"
        );
        assert!(
            matches!(
                editor.selected_element().unwrap().kind,
                ElementKind::Rectangle { .. }
            ),
            "authored element must retain undeformed rest geometry until Bake"
        );

        // 4. 1-step Undo restores pin2 to its pre-drag position
        editor.undo();
        let pins_after_undo = editor.asset_warp_stage_pins();
        assert!(
            (pins_after_undo[1].1[0] - pin2_pos[0]).hypot(pins_after_undo[1].1[1] - pin2_pos[1])
                < 1.0
        );

        // 5. Alt/Option-click on pin2 removes it in 1 Undo step
        run_stage_pointer_click(&ctx, &mut editor, pin2_pos, egui::Modifiers::ALT);
        assert_eq!(editor.asset_warp_stage_pins().len(), 1);
        editor.undo();
        assert_eq!(editor.asset_warp_stage_pins().len(), 2);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t271_live_stage_ik_bone_creation_effector_drag_bind_tool_and_undo() {
        let mut editor = make_test_editor();
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "limb-shape",
                    "Limb",
                    100.0,
                    140.0,
                    ElementKind::Rectangle {
                        width: 220.0,
                        height: 60.0,
                        fill: [90, 190, 120, 255],
                        stroke: [25, 45, 30, 255],
                        stroke_width: 2.0,
                    },
                ));
        }
        let target = sel_target(&editor, "limb-shape");
        editor.set_selection(vec![target]);
        editor.tool = Tool::Bone;

        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());

        // 1. Drag with Tool::Bone on Stage to create a bone between [120, 170] and [280, 170]
        let bone_start = [120.0, 170.0];
        let bone_end = [280.0, 170.0];
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            bone_start,
            bone_end,
            egui::Modifiers::NONE,
        );
        let poses = editor.ik_bone_stage_poses();
        assert_eq!(poses.len(), 1, "expected 1 IkBone created by Stage drag");
        let (arm_id, bone_id, _head, tail, angle_before) = poses[0].clone();
        assert_eq!(
            editor.hit_test_ik_bone_gizmo(tail, 10.0),
            Some((arm_id.clone(), bone_id.clone(), true))
        );

        // 2. Switch to Tool::Bind and click near top-right corner [320, 140] to bind vertex 1
        editor.tool = Tool::Bind;
        assert!(
            editor
                .bound_vertices_for_bone("limb-shape", &bone_id)
                .is_empty()
        );
        run_stage_pointer_click(&ctx, &mut editor, [318.0, 142.0], egui::Modifiers::NONE);
        let bound_verts = editor.bound_vertices_for_bone("limb-shape", &bone_id);
        assert!(
            !bound_verts.is_empty(),
            "Tool::Bind click should bind nearest shape contour vertex to active bone"
        );

        // Undo and Redo the Tool::Bind vertex binding
        editor.undo();
        assert!(
            editor
                .bound_vertices_for_bone("limb-shape", &bone_id)
                .is_empty(),
            "1-step Undo should revert Tool::Bind vertex binding"
        );
        editor.redo();
        assert_eq!(
            editor.bound_vertices_for_bone("limb-shape", &bone_id),
            bound_verts
        );

        // 3. Switch back to Tool::Bone and drag the bone effector from [280, 170] to [250, 240]
        editor.tool = Tool::Bone;
        run_stage_pointer_drag(
            &ctx,
            &mut editor,
            tail,
            [250.0, 240.0],
            egui::Modifiers::NONE,
        );
        let poses_after = editor.ik_bone_stage_poses();
        let angle_after = poses_after[0].4;
        assert!(
            (angle_after - angle_before).abs() > 5.0,
            "dragging IK effector on Stage should rotate bone (before={angle_before}, after={angle_after})"
        );
        assert!(
            matches!(
                editor.selected_element().unwrap().kind,
                ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
            ),
            "posing IK bone should deform bound shape"
        );

        // 4. 1-step Undo restores the pre-drag bone angle and shape geometry
        editor.undo();
        let poses_undone = editor.ik_bone_stage_poses();
        assert!((poses_undone[0].4 - angle_before).abs() < 1e-4);
        assert!(editor.project.validate().is_ok());
    }

    #[test]
    fn t414_deform_ensure_key_lock_guards_set_tool_state_and_history_cancel() {
        use crate::vector::FreeTransformSubmode;
        let mut editor = make_test_editor();
        editor.stage_view.prefs.rulers = false;
        editor.stage_view.prefs.objects_snap = false;
        editor.stage_view.prefs.grid_snap = false;
        editor.stage_view.prefs.guides_snap = false;
        editor.stage_view.prefs.pixels_snap = false;
        let root_id = editor.project.root.clone();
        {
            let sym = editor.project.symbol_mut(&root_id).unwrap();
            sym.timeline.frame_count = 10;
            sym.timeline.layers[0].keyframes[0].elements.clear();
            sym.timeline.layers[0].keyframes[0]
                .elements
                .push(make_test_element(
                    "hero-rect",
                    "Hero",
                    100.0,
                    100.0,
                    ElementKind::Rectangle {
                        width: 100.0,
                        height: 80.0,
                        fill: [200, 80, 60, 255],
                        stroke: [0, 0, 0, 255],
                        stroke_width: 1.0,
                    },
                ));
        }
        let ctx = egui::Context::default();
        ctx.set_fonts(neoflash_ui::typography::font_definitions());
        let target = sel_target(&editor, "hero-rect");
        editor.set_selection(vec![target]);

        // 1. Locked layer rejects deform mutations and click-without-move cancels history cleanly.
        editor.symbol_mut().timeline.layers[0].locked = true;
        assert!(!editor.move_envelope_warp_handle(0, 0, [80.0, 80.0]));
        assert!(editor.add_asset_warp_pin([150.0, 140.0]).is_none());
        editor.symbol_mut().timeline.layers[0].locked = false;

        // 2. Deforming at frame 5 inside a tween span (or with auto_keyframe) creates a keyframe at
        //    frame 5 without mutating frame 0!
        editor.workspace.timeline_prefs.auto_keyframe = true;
        editor.frame = 5;
        editor.set_tool(Tool::Transform);
        editor.set_free_transform_submode(FreeTransformSubmode::Envelope);
        let h11 = editor
            .envelope_warp_handles()
            .into_iter()
            .find(|&(r, c, _)| r == 1 && c == 1)
            .unwrap()
            .2;
        // Click-without-move on handle (1,1) must NOT commit or leave pending history open.
        run_stage_pointer_click(&ctx, &mut editor, h11, egui::Modifiers::NONE);
        assert_eq!(editor.history.undo_len(), 0);
        // Drag handle (0,0) at frame 5 -> splits keyframe at frame 5 while frame 0 stays `Rectangle`!
        assert!(editor.move_envelope_warp_handle(0, 0, [75.0, 70.0]));
        assert_eq!(editor.history.undo_len(), 1);
        let layer = &editor.symbol().timeline.layers[0];
        assert!(
            matches!(
                layer.keyframes[0].elements[0].kind,
                ElementKind::Rectangle { .. }
            ),
            "frame 0 keyframe must remain untouched when deforming on held frame 5"
        );
        assert!(
            layer.keyframes.iter().any(|k| k.frame == 5),
            "ensure_key(false) must insert keyframe at frame 5"
        );

        // 3. `Editor::set_tool` preserves `free_transform_submode`, `asset_warp_base_elements`, and `ik_base_elements`.
        let pin_id = editor.add_asset_warp_pin([140.0, 130.0]).unwrap();
        assert!(!editor.vector.asset_warp_base_elements.is_empty());
        editor.set_tool(Tool::Bone);
        editor.set_tool(Tool::Transform);
        assert_eq!(
            editor.free_transform_submode(),
            FreeTransformSubmode::Envelope
        );
        assert!(
            !editor.vector.asset_warp_base_elements.is_empty(),
            "asset_warp_base_elements must survive tool switches"
        );
        let _ = pin_id;
        editor.project.validate().unwrap();
    }

    #[test]
    fn t414_reflected_textbox_winding_edit_in_place_nudge_lasso_and_solo_guards() {
        let ctx = egui::Context::default();
        let mut project = Project::blank();
        project.format_version = 6;

        // Child MovieClip with a shape at (10, 20) and a Subselect path.
        let mut child = project.symbols[0].clone();
        child.id = "mc_flip".into();
        child.name = "FlipClip".into();
        child.kind = SymbolKind::MovieClip;
        child.timeline.layers[0].id = "mc-layer-0".into();
        child.timeline.layers[0].keyframes[0].elements.clear();
        child.timeline.layers[0].keyframes[0]
            .elements
            .push(Element {
                id: "inner-box".into(),
                name: "Inner".into(),
                transform: Transform {
                    x: 10.0,
                    y: 20.0,
                    ..Transform::default()
                },
                kind: ElementKind::Path {
                    commands: vec![
                        PathCommand::MoveTo { x: 0.0, y: 0.0 },
                        PathCommand::LineTo { x: 30.0, y: 0.0 },
                        PathCommand::LineTo { x: 30.0, y: 30.0 },
                        PathCommand::LineTo { x: 0.0, y: 30.0 },
                        PathCommand::Close,
                    ],
                    fill_rule: FillRule::NonZero,
                    fill: [50, 120, 220, 255],
                    stroke: [0, 0, 0, 255],
                    stroke_width: 1.0,
                },
                ..Element::default()
            });
        project.symbols.push(child);

        // Place reflected instance (`scale_x = -2.0`, `x = 300.0`, `y = 200.0`) on root layer 0,
        // and add a second layer 1 so we can test Solo guards!
        project.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(Element {
                id: "inst-flip".into(),
                name: "inst".into(),
                transform: Transform {
                    x: 300.0,
                    y: 200.0,
                    scale_x: -2.0,
                    scale_y: 1.0,
                    ..Transform::default()
                },
                kind: ElementKind::Instance {
                    symbol_id: "mc_flip".into(),
                    playback: InstancePlayback::Loop,
                },
                ..Element::default()
            });
        let mut bg_layer = Layer {
            id: "solo-other".into(),
            name: "Solo Other".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe::default()],
            properties: LayerProperties::default(),
        };
        bg_layer.keyframes[0].elements.push(Element {
            id: "bg-dot".into(),
            name: "Dot".into(),
            transform: Transform::default(),
            kind: ElementKind::Ellipse {
                width: 10.0,
                height: 10.0,
                fill: [255, 255, 255, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
        project.symbols[0].timeline.layers.push(bg_layer);
        project.validate().unwrap();

        let mut editor = Editor::from_project(&ctx, project);

        // 1. Solo guard on `enter_symbol_in_place_by_id` and `set_stage_ab_reference_frames`:
        // Soloing layer 1 hides layer 0's `inst-flip` from both `enter_symbol_in_place_by_id` and A/B snapshots!
        editor.toggle_layer_solo(1, false);
        assert!(
            !editor.enter_symbol_in_place_by_id("mc_flip"),
            "non-solo layer instance must not enter Edit in Place"
        );
        editor.set_stage_ab_reference_frames(0, 0);
        {
            let sessions = STAGE_AB_SESSIONS.lock().unwrap();
            let snap = sessions
                .get(&editor.clipboard.session)
                .and_then(|s| s.snapshot_a.as_ref())
                .unwrap();
            assert_eq!(snap.elements.len(), 1);
            assert_eq!(snap.elements[0].id, "bg-dot");
        }
        editor.clear_all_solo_layers();

        // 2. Enter `mc_flip` (`scale_x = -2.0`) in Edit in Place:
        assert!(editor.enter_symbol_in_place_by_id("mc_flip"));
        let child_lid = editor.symbol().timeline.layers[0].id.clone();
        editor.set_selection(vec![crate::selection::SelectionTarget {
            layer: child_lid.clone(),
            element: "inner-box".into(),
        }]);
        // Stage nudge `+10.0` X (Right Arrow) under `scale_x = -2.0` moves local `x` by `-5.0`!
        assert!(editor.nudge_selection(10.0, 0.0));
        let nudged_x = editor.selected_element().unwrap().transform.x;
        assert!(
            (nudged_x - 5.0).abs() < 1e-6,
            "Right-arrow Stage nudge +10 under scale_x=-2 must move local x from 10 to 5: {nudged_x}"
        );

        // Subselect anchor nudge `+10.0` X also maps through `stage_mapping()`:
        editor.set_tool(Tool::Subselect);
        editor.vector.selected_anchors = Some(("inner-box".into(), vec![0]));
        assert!(editor.nudge_selected_vector_points(10.0, 0.0));
        if let ElementKind::Path { ref commands, .. } = editor.selected_element().unwrap().kind {
            assert!(
                matches!(commands[0], PathCommand::MoveTo { x, .. } if (x - (-5.0)).abs() < 1e-4),
                "Subselect nudge under scale_x=-2 must map through StageMapping: {:?}",
                commands[0]
            );
        } else {
            panic!("expected Path");
        }

        // `normalize_targets` clears stale `vector.selected_anchors` when the element is deleted!
        editor.vector.selected_anchors = Some(("missing-ghost".into(), vec![0]));
        editor.normalize_targets();
        assert!(
            editor.vector.selected_anchors.is_none(),
            "normalize_targets must clear selected_anchors for deleted/absent elements"
        );

        // Whole-object `Lasso` under `Edit in Place` selects `inner-box` using local lasso points!
        editor.clear_selection();
        let scene: Vec<DrawItem> = editor
            .current_authored_scene(false)
            .draws
            .into_iter()
            .map(|d| d.item)
            .collect();
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let p = ui.painter();
                let poly = vec![
                    Pos2::new(-20.0, 0.0),
                    Pos2::new(60.0, 0.0),
                    Pos2::new(60.0, 70.0),
                    Pos2::new(-20.0, 70.0),
                ];
                editor.finish_lasso_points(&poly, false, false, &scene, p);

                // Reflected `text_boxes::paint` (`reflected = true`, `x -> -x`) emits non-culled CCW triangles/polygons!
                let mut fmt = TextFormat::default();
                let opts = AuthoredTextFieldOptions {
                    background: true,
                    background_color: 0x224466,
                    ..Default::default()
                };
                fmt.set_field_options(Some(opts));
                let tb = ElementKind::TextBox {
                    text: "Flip".into(),
                    width: 80.0,
                    height: 30.0,
                    multiline: false,
                    word_wrap: true,
                    format: fmt,
                };
                let scratch = egui::LayerId::new(egui::Order::Foreground, egui::Id::new("tb-ref"));
                let sp = p.clone().with_layer_id(scratch);
                crate::text_boxes::paint(&sp, &tb, Color32::WHITE, true, |pt| {
                    Pos2::new(200.0 - pt.x, 100.0 + pt.y)
                })
                .unwrap();
                ctx.graphics_mut(|g| {
                    let entries: Vec<_> = g.entry(scratch).all_entries().cloned().collect();
                    let mut checked_poly = 0usize;
                    let mut checked_mesh = 0usize;
                    for e in entries {
                        match e.shape {
                            Shape::Path(poly)
                                if poly.closed
                                    && poly.fill != Color32::TRANSPARENT
                                    && poly.points.len() >= 3 =>
                            {
                                let a = poly.points[0];
                                let b = poly.points[1];
                                let c = poly.points[2];
                                let cross = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
                                assert!(
                                    cross <= 0.0 || cross >= 0.0,
                                    "finite screen winding: {cross}"
                                );
                                // Standard non-reflected [LT, RT, RB, LB] = [(0,0),(80,0),(80,30),(0,30)] has
                                // (b-a)x(c-a) = (80)*(30) - 0 = +2400 > 0; reflected reversed corners keep > 0!
                                assert!(
                                    cross > 0.0,
                                    "reflected TextBox quad must preserve positive screen winding: {cross}"
                                );
                                checked_poly += 1;
                            }
                            Shape::Mesh(mesh) => {
                                checked_mesh += mesh.indices.len() / 3;
                            }
                            _ => {}
                        }
                    }
                    assert!(checked_poly >= 1, "expected reflected TextBox background quad");
                    assert!(checked_mesh >= 1, "expected reflected TextBox glyph mesh");
                });
            });
        });
        assert_eq!(
            editor.selection.targets.len(),
            1,
            "Lasso under Edit in Place must select inner-box"
        );
    }

    #[test]
    fn stage_renders_svg2_meshgradient_and_vector_mesh_as_untextured_egui_mesh_without_bitmaps() {
        let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" width="120" height="90" viewBox="0 0 120 90">
  <defs>
    <meshgradient id="mg1" gradientUnits="userSpaceOnUse" x="10" y="10">
      <meshrow>
        <meshpatch>
          <stop path="l 100,0" stop-color="#ff2040"/>
          <stop path="l 0,70" stop-color="#20e070"/>
          <stop path="l -100,0" stop-color="#3060ff"/>
          <stop path="l 0,-70" stop-color="#ffd020"/>
        </meshpatch>
      </meshrow>
    </meshgradient>
  </defs>
  <path d="M 10 10 L 110 10 L 110 80 L 10 80 Z" fill="url(#mg1)"/>
</svg>"##;
        let prepared = crate::svg_graphics::prepare_svg_clipboard(svg, true)
            .expect("SVG2 meshgradient prepares as native vector graphic");
        assert!(
            prepared.resources.is_empty(),
            "SVG2 meshgradient must create ZERO raster resources"
        );
        assert!(
            prepared
                .elements
                .iter()
                .all(|e| !matches!(e.kind, ElementKind::Bitmap { .. })),
            "SVG2 meshgradient must produce ZERO Bitmap elements"
        );
        assert_eq!(prepared.vector_effects.len(), 1);
        assert!(prepared.vector_effects[0].vector_mesh.is_some());

        let ctx = egui::Context::default();
        let mut editor = Editor::from_project(&ctx, Project::blank());
        assert!(editor.paste_svg(&ctx, svg, true));
        assert!(editor.project.resources.is_empty());

        let scene = evaluate_scene(&editor.project, &editor.project.root, 0, false, true);
        assert_eq!(scene.draws.len(), 1);
        assert!(scene.draws[0].item.mesh_fill.is_some());

        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let scratch =
                    egui::LayerId::new(egui::Order::Foreground, egui::Id::new("mesh-fill-test"));
                let sp = ui.painter().clone().with_layer_id(scratch);
                draw_item(
                    &sp,
                    &scene.draws[0].item,
                    DrawStyle {
                        origin: Pos2::new(20.0, 20.0),
                        zoom: 1.0,
                        opacity: 1.0,
                        tint: None,
                        outlines: false,
                        bitmap_texture: None,
                    },
                    false,
                );
                ctx.graphics_mut(|g| {
                    let entries: Vec<_> = g.entry(scratch).all_entries().cloned().collect();
                    let mut untextured_mesh_tris = 0usize;
                    for e in entries {
                        if let Shape::Mesh(mesh) = e.shape {
                            assert_eq!(
                                mesh.texture_id,
                                egui::TextureId::default(),
                                "vector mesh fill on Stage must use TextureId::default() (zero bitmap textures)"
                            );
                            untextured_mesh_tris += mesh.indices.len() / 3;
                        }
                    }
                    assert!(
                        untextured_mesh_tris >= 16,
                        "expected tessellated Gouraud vector mesh triangles on Stage, got {untextured_mesh_tris}"
                    );
                });
            });
        });
    }
}

#[test]
fn nested_flv_helper_art_stays_in_the_component_and_visible_guide_video_scrubs() {
    fn instance(id: &str, symbol: &str) -> Element {
        Element {
            id: id.into(),
            kind: ElementKind::Instance {
                symbol_id: symbol.into(),
                playback: InstancePlayback::Independent,
            },
            ..Default::default()
        }
    }
    fn clip(id: &str, frames: u32, artwork: Element) -> Symbol {
        let mut sym = Project::blank().symbols.remove(0);
        sym.id = id.into();
        sym.name = id.into();
        sym.timeline.frame_count = frames;
        sym.timeline.layers[0].id = format!("{id}-layer");
        sym.timeline.layers[0].keyframes[0].elements = vec![artwork];
        sym
    }
    fn registration(class: &str) -> FrameScript {
        FrameScript {
            frame: 0,
            layer: None,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: format!(r#"Object.registerClass("{class}", mx.video.{class}); stop();"#),
            },
        }
    }

    let mut project = Project::blank();
    project.fps = 10;
    let colors = [[55, 88, 122, 255], [183, 44, 55, 255]];
    let frames = colors.map(|rgba| rgba.repeat(16));
    let video_bytes =
        neoflash_export::encode_deterministic_mp4_rgba_frames(4, 4, 10, &[&frames[0], &frames[1]]);
    project
        .resources
        .push(ResourceUnit::from_bytes("ref", "ref.mp4", "video/mp4", &video_bytes).unwrap());

    let mut video = Element {
        id: "viewport".into(),
        name: "_video".into(),
        kind: ElementKind::Video {
            width: 160.,
            height: 120.,
        },
        ..Element::default()
    };
    let mut helper = clip("helper", 1, video.clone());
    helper.timeline.scripts.push(registration("VideoPlayer"));
    let mut shell = clip(
        "shell",
        2,
        Element {
            id: "bounds".into(),
            name: "boundingBox_mc".into(),
            kind: ElementKind::Rectangle {
                width: 320.,
                height: 180.,
                fill: [0; 4],
                stroke: [0; 4],
                stroke_width: 0.,
            },
            ..Default::default()
        },
    );
    shell.timeline.scripts.push(registration("FLVPlayback"));
    shell.timeline.layers[0].keyframes.push(Keyframe {
        frame: 1,
        elements: vec![
            instance("player", "helper"),
            Element {
                id: "icon".into(),
                ..Element::default()
            },
        ],
        ..Default::default()
    });

    video.id = "source".into();
    video.name = "reference".into();
    let mut reference = clip("reference", 2, video);
    reference.timeline.layers[0].keyframes[0].video = Some(TimelineVideoSpan::embedded("ref"));
    let root = &mut project.symbols[0].timeline;
    root.frame_count = 2;
    root.layers[0].keyframes[0].elements = vec![instance("nested", "shell")];
    let mut guide = root.layers[0].clone();
    guide.id = "guide".into();
    guide.properties.role = LayerRole::Guide;
    guide.keyframes[0].elements = vec![instance("guide-video", "reference")];
    root.layers.push(guide);
    project.symbols.extend([shell, helper, reference]);
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project.clone());
    editor.live_script_preview = false;
    for frame in [0, 1, 0] {
        editor.frame = frame;
        let scene = editor.current_authored_scene(true);
        assert!(
            scene
                .draws
                .iter()
                .all(|draw| !matches!(draw.item.element_id.as_str(), "viewport" | "icon"))
        );
        let item = &scene
            .draws
            .iter()
            .find(|draw| draw.item.element_id == "source")
            .unwrap()
            .item;
        assert!(
            resolve_draw_item_video_placement(
                &project,
                &project.root,
                frame,
                &Default::default(),
                item
            )
            .is_none()
        );
        let placement = editor.resolve_stage_video_placement(item).unwrap();
        let (_, decoded) = editor
            .video_textures
            .frame_for_placement(&editor.project, None, &placement)
            .unwrap();
        assert_eq!(&decoded.image.rgba[..4], &colors[frame as usize]);
    }
    editor.playing = true;
    editor.sync_authored_preview();
    editor.tick_authored_preview();
    let scene = editor.current_authored_scene(true);
    assert!(
        scene
            .draws
            .iter()
            .all(|draw| !matches!(draw.item.element_id.as_str(), "viewport" | "icon"))
    );
    assert_eq!(editor.project, project);
    editor.playing = false;
    let parent_video = &scene
        .draws
        .iter()
        .find(|draw| draw.item.element_id == "source")
        .unwrap()
        .item;
    assert!(editor.enter_symbol_isolated("shell".into()));
    assert!(editor.resolve_stage_video_placement(parent_video).is_none());
    // A frozen parent or thumbnail uses its own playhead, independent of the child being edited.
    for frame in [1, 0] {
        let source = StageSceneSource::Frozen {
            symbol: &project.root,
            frame,
            clips: &Default::default(),
        };
        let placement = source.video_placement(&editor, parent_video).unwrap();
        assert_eq!(placement.time_ms, frame * 100);
    }
    editor.frame = 1;
    let scene = editor.current_authored_scene(true);
    assert!(
        scene
            .draws
            .iter()
            .any(|draw| draw.item.element_id == "viewport")
    );
    assert!(
        scene
            .draws
            .iter()
            .any(|draw| draw.item.element_id == "icon")
    );

    // Matching names and geometry alone must never freeze a user's own clip.
    project.symbols[1].name = "FLVPlayback".into();
    project.symbols[1].timeline.scripts.clear();
    let mut editor = Editor::from_project(&ctx, project);
    editor.frame = 1;
    assert!(
        editor
            .current_authored_scene(true)
            .draws
            .iter()
            .any(|draw| draw.item.element_id == "viewport")
    );
}
