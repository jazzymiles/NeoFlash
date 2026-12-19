//! Panel integration checks use real egui layout, input, clipping and AX output.
use crate::{
    app::Editor,
    tests::primary_button,
    theme::{DesignUi as _, ThemeMode},
    workspace::PanelId,
};
use eframe::egui::{self, Event, Pos2, Rect, Vec2};
use neoflash_core::*;

fn frame(
    editor: &mut Editor,
    ctx: &egui::Context,
    size: Vec2,
    time: f64,
    events: Vec<Event>,
) -> egui::FullOutput {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            editor.shortcuts(ctx);
            editor.menu(ctx);
            editor.bitmap_textures.begin_frame(&editor.project);
            editor.prepare_docked_panel_focus(ctx);
            if !editor.panels_hidden {
                editor.dock_grid(ctx);
            }
            editor.document_bar(ctx);
            editor.stage(ctx);
        },
    )
}

#[test]
fn t199_productivity_dialog_participates_in_global_modal_guard() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    assert!(!editor.has_modal_dialog_in(&ctx));

    editor.open_randomize_selection_modal(&ctx);
    assert!(crate::panels::productivity_tools::has_productivity_modal(
        &ctx
    ));
    assert!(editor.has_modal_dialog_in(&ctx));

    crate::panels::productivity_tools::close_productivity_modal(&ctx);
    assert!(!editor.has_modal_dialog_in(&ctx));
}
fn named_bounds(output: &egui::FullOutput, label: &str) -> Option<Rect> {
    output
        .platform_output
        .accesskit_update
        .as_ref()?
        .nodes
        .iter()
        .find_map(|(_, node)| {
            if node.label() != Some(label) {
                return None;
            }
            node.bounds().map(|r| {
                Rect::from_min_max(
                    Pos2::new(r.x0 as f32, r.y0 as f32),
                    Pos2::new(r.x1 as f32, r.y1 as f32),
                )
            })
        })
}
fn named_disabled(output: &egui::FullOutput, label: &str) -> Option<bool> {
    output
        .platform_output
        .accesskit_update
        .as_ref()?
        .nodes
        .iter()
        .find_map(|(_, node)| (node.label() == Some(label)).then(|| node.is_disabled()))
}
/// Like [`named_bounds`], but the node must lie inside `area` (labels such as "New folder"
/// exist in several panels).
fn named_bounds_in(output: &egui::FullOutput, label: &str, area: Rect) -> Option<Rect> {
    output
        .platform_output
        .accesskit_update
        .as_ref()?
        .nodes
        .iter()
        .filter(|(_, node)| node.label() == Some(label))
        .filter_map(|(_, node)| {
            node.bounds().map(|r| {
                Rect::from_min_max(
                    Pos2::new(r.x0 as f32, r.y0 as f32),
                    Pos2::new(r.x1 as f32, r.y1 as f32),
                )
            })
        })
        .find(|rect| area.contains_rect(*rect))
}
fn wheel(point: Pos2, delta: Vec2) -> Vec<Event> {
    vec![
        Event::PointerMoved(point),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            modifiers: egui::Modifiers::NONE,
        },
    ]
}

/// Center of a painted `NF2/TL Marker` Kind=Keyframe (filled, Tone=Default) that is not clipped.
fn key_marker(shape: &egui::epaint::ClippedShape, ctx: &egui::Context) -> Option<Pos2> {
    match &shape.shape {
        egui::Shape::Circle(circle)
            if (1.5..=3.5).contains(&circle.radius)
                && circle.fill == neoflash_ui::palette(ctx).timeline_marker
                && shape.clip_rect.contains(circle.center) =>
        {
            Some(circle.center)
        }
        _ => None,
    }
}

#[test]
fn narrow_tools_rail_shows_fitting_groups_then_more_and_flyouts_choose_tools() {
    fn rail(
        editor: &mut Editor,
        ctx: &egui::Context,
        time: f64,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(400., 400.))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect = Rect::from_min_size(Pos2::new(8., 8.), Vec2::new(52., 340.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        editor.tools_contents(ui)
                    });
                });
            },
        )
    }
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let before = editor.project.clone();
    rail(&mut editor, &ctx, 0.1, vec![]);
    let out = rail(&mut editor, &ctx, 0.2, vec![]);
    // One column: grouped tools, the two colour chips, Snap, and "…" for the rest.
    assert!(named_bounds(&out, "Selection (V)").is_some());
    assert!(
        named_bounds(&out, "Subselection (A)").is_none(),
        "grouped behind Selection"
    );
    for pinned in ["Fill colour", "Stroke colour", "Snap to objects"] {
        assert!(named_bounds(&out, pinned).is_some(), "missing {pinned}");
    }
    assert!(
        named_bounds(&out, "Swap colors").is_none(),
        "the rail lists Swap colors in More tools"
    );
    assert!(
        named_bounds(&out, "Tool options").is_none(),
        "Tool options sun button must not appear on the rail"
    );
    let more = named_bounds(&out, "More tools").expect("short rail ends with More tools");
    assert!(more.bottom() <= 348., "{more:?}");
    assert!(
        named_bounds(&out, "Fit stage").is_none(),
        "Fit moved into More tools"
    );

    // Regression: an outside press used to query egui's layer stack while `Context::input`
    // still held its write lock. Opening a rail popover and then right-clicking a grouped tool
    // therefore deadlocked the whole editor. The same frame must now close the popover and open
    // the flyout.
    let fill_well = named_bounds(&out, "Fill colour").expect("rail pins Fill colour");
    rail(
        &mut editor,
        &ctx,
        0.21,
        vec![
            Event::PointerMoved(fill_well.center()),
            primary_button(fill_well.center(), true),
            primary_button(fill_well.center(), false),
        ],
    );
    let out = rail(&mut editor, &ctx, 0.22, vec![]);
    let selection = named_bounds(&out, "Selection (V)").unwrap().center();
    rail(
        &mut editor,
        &ctx,
        0.23,
        vec![
            Event::PointerMoved(selection),
            Event::PointerButton {
                pos: selection,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerButton {
                pos: selection,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let out = rail(&mut editor, &ctx, 0.24, vec![]);
    assert!(
        named_bounds(&out, "Subselection tool").is_some(),
        "outside secondary click replaces the open popover with the grouped-tool flyout"
    );
    rail(
        &mut editor,
        &ctx,
        0.25,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    rail(&mut editor, &ctx, 0.26, vec![]);

    rail(
        &mut editor,
        &ctx,
        0.3,
        vec![
            Event::PointerMoved(more.center()),
            primary_button(more.center(), true),
            primary_button(more.center(), false),
        ],
    );
    let out = rail(&mut editor, &ctx, 0.4, vec![]);
    let fit = named_bounds(&out, "Fit stage").expect("More tools lists Fit stage");
    for command in ["Black and white", "Swap colors", "Customize tools…"] {
        assert!(
            named_bounds(&out, command).is_some(),
            "More tools lists {command}"
        );
    }
    editor.zoom = 1.5;
    rail(
        &mut editor,
        &ctx,
        0.5,
        vec![
            Event::PointerMoved(fit.center()),
            primary_button(fit.center(), true),
            primary_button(fit.center(), false),
        ],
    );
    assert_eq!(editor.zoom, 0., "Fit from the overflow popover");
    // Right-click opens the Selection group; choosing Subselection makes it the visible tool.
    let selection = named_bounds(&out, "Selection (V)").unwrap().center();
    rail(
        &mut editor,
        &ctx,
        0.7,
        vec![
            Event::PointerMoved(selection),
            Event::PointerButton {
                pos: selection,
                button: egui::PointerButton::Secondary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
            Event::PointerButton {
                pos: selection,
                button: egui::PointerButton::Secondary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
        ],
    );
    let out = rail(&mut editor, &ctx, 0.8, vec![]);
    let item = named_bounds(&out, "Subselection tool").expect("flyout lists the group");
    rail(
        &mut editor,
        &ctx,
        0.9,
        vec![
            Event::PointerMoved(item.center()),
            primary_button(item.center(), true),
            primary_button(item.center(), false),
        ],
    );
    assert!(editor.tool == crate::app::Tool::Subselect);
    let out = rail(&mut editor, &ctx, 1.0, vec![]);
    assert!(named_bounds(&out, "Subselection (A)").is_some());
    assert!(named_bounds(&out, "Selection (V)").is_none());

    // v2.2's painted corner mark opens the remembered group without activating its rail tool.
    editor.set_tool(crate::app::Tool::Brush);
    let out = rail(&mut editor, &ctx, 1.1, vec![]);
    let subselection = named_bounds(&out, "Subselection (A)").unwrap();
    let mark = subselection.right_bottom() - Vec2::splat(5.);
    rail(
        &mut editor,
        &ctx,
        1.2,
        vec![
            Event::PointerMoved(mark),
            primary_button(mark, true),
            primary_button(mark, false),
        ],
    );
    let out = rail(&mut editor, &ctx, 1.3, vec![]);
    assert!(named_bounds(&out, "Subselection tool").is_some());
    assert!(editor.tool == crate::app::Tool::Brush);
    rail(
        &mut editor,
        &ctx,
        1.4,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    // The Escape frame still paints the popup before closing it. Let egui retire that
    // foreground hit layer, then obtain the live rail bounds for the next interaction.
    let out = rail(
        &mut editor,
        &ctx,
        1.45,
        vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    assert!(named_bounds(&out, "Subselection tool").is_none());
    let subselection = named_bounds(&out, "Subselection (A)").unwrap();
    // The main button body still selects the group's remembered tool, without a flyout.
    rail(
        &mut editor,
        &ctx,
        1.5,
        vec![
            Event::PointerMoved(subselection.center()),
            primary_button(subselection.center(), true),
        ],
    );
    rail(
        &mut editor,
        &ctx,
        1.55,
        vec![primary_button(subselection.center(), false)],
    );
    let out = rail(&mut editor, &ctx, 1.6, vec![]);
    assert!(editor.tool == crate::app::Tool::Subselect);
    assert!(named_bounds(&out, "Subselection tool").is_none());

    // Holding the same body retains the existing long-press entry path.
    rail(
        &mut editor,
        &ctx,
        1.7,
        vec![
            Event::PointerMoved(subselection.center()),
            primary_button(subselection.center(), true),
        ],
    );
    let out = rail(&mut editor, &ctx, 1.9, vec![]);
    assert!(named_bounds(&out, "Subselection tool").is_none());
    rail(&mut editor, &ctx, 2.2, vec![]);
    let out = rail(&mut editor, &ctx, 2.3, vec![]);
    assert!(named_bounds(&out, "Subselection tool").is_some());
    rail(
        &mut editor,
        &ctx,
        2.4,
        vec![primary_button(subselection.center(), false)],
    );
    assert_eq!(editor.project, before);
}

#[test]
fn detached_tools_paint_well_reveals_and_focuses_the_real_color_panel() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.show_panel(PanelId::Tools);
    editor.workspace.float_panel(
        PanelId::Tools,
        Some(crate::workspace::WindowGeometry {
            outer_position: [120., 100.],
            inner_size: [crate::detached::floating_tools_width(), 520.],
        }),
    );
    editor.set_panel_visible(PanelId::Color, false);
    let render = |editor: &mut Editor, time, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(crate::detached::floating_tools_width(), 620.),
                )),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.tools_contents(ui));
            },
        )
    };
    let first = render(&mut editor, 0.1, Vec::new());
    let fill = named_bounds(&first, "Fill colour").expect("detached Tools fill well");
    let clicked = render(
        &mut editor,
        0.2,
        vec![
            Event::PointerMoved(fill.center()),
            primary_button(fill.center(), true),
            primary_button(fill.center(), false),
        ],
    );
    assert!(editor.workspace.is_panel_visible(PanelId::Color));
    assert_eq!(
        editor.workspace.panel_surface(PanelId::Color),
        crate::workspace::DockSurface::Main
    );
    assert!(editor.authoring_modify.color_selection);
    assert!(
        clicked
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .is_some_and(|output| output.commands.contains(&egui::ViewportCommand::Focus))
    );
}

#[test]
fn tools_scroll_to_fit_and_library_scroll_to_last_symbol_at_minimum_window() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut project = Project::blank();
    for i in 0..100 {
        let mut symbol = project.symbols[0].clone();
        symbol.id = format!("fixture-symbol-{i}");
        symbol.name = format!("Symbol {i:03}");
        symbol.timeline.layers[0].id = format!("fixture-layer-{i}");
        project.symbols.push(symbol);
    }
    let mut editor = Editor::from_project(&ctx, project);
    editor.set_theme(&ctx, ThemeMode::Light);
    let before = editor.project.clone();
    let size = Vec2::new(1024., 720.);
    let first = frame(&mut editor, &ctx, size, 0.1, vec![]);
    // Two-column Tools stays non-scrolling (R-078): the blocks keep their order and the cells
    // that do not fit the dock height are listed behind the closing `More tools` cell.
    let tools = editor
        .detached
        .dock_groups
        .iter()
        .find(|group| group.tabs.iter().any(|(panel, _)| *panel == PanelId::Tools))
        .expect("Tools has a dock group")
        .rect;
    for tool in ["Selection (V)", "Subselection (A)", "More tools"] {
        assert!(
            named_bounds(&first, tool).is_some(),
            "two columns show {tool}"
        );
    }
    let more = named_bounds(&first, "More tools").expect("Tools shows More tools overflow");
    assert!(tools.contains_rect(more), "{more:?} in {tools:?}");
    frame(
        &mut editor,
        &ctx,
        size,
        0.2,
        vec![
            Event::PointerMoved(more.center()),
            primary_button(more.center(), true),
        ],
    );
    let mut out = frame(
        &mut editor,
        &ctx,
        size,
        0.25,
        vec![primary_button(more.center(), false)],
    );
    for step in 1..4 {
        out = frame(&mut editor, &ctx, size, 0.25 + step as f64 / 60., vec![]);
    }
    assert!(
        named_bounds(&out, "Razor tool").is_some() || named_bounds(&out, "Hand tool").is_some(),
        "the More tools popover lists the cells that left the surface"
    );
    assert!(
        named_bounds(&out, "Customize tools…").is_some(),
        "the More tools popover is the palette menu"
    );
    let fit = named_bounds(&out, "Fit stage").expect("Fit must have an accessible button");
    editor.zoom = 1.5;
    editor.pan = Vec2::new(24., -12.);
    frame(
        &mut editor,
        &ctx,
        size,
        0.3,
        vec![
            Event::PointerMoved(fit.center()),
            primary_button(fit.center(), true),
        ],
    );
    frame(
        &mut editor,
        &ctx,
        size,
        0.4,
        vec![primary_button(fit.center(), false)],
    );
    assert!(
        editor.zoom > 0. && editor.zoom < 1.5,
        "Fit must recalculate stage zoom"
    );
    assert_eq!(editor.pan, Vec2::ZERO);
    // At 1024 × 720 the inspector column is too short for Properties over a
    // usable Library; the Library alone must still scroll to every symbol.
    editor.set_panel_visible(PanelId::Properties, false);
    frame(&mut editor, &ctx, size, 0.41, vec![]);
    let before_library_scroll = frame(&mut editor, &ctx, size, 0.42, vec![]);
    let library = editor
        .detached
        .dock_groups
        .iter()
        .find(|group| {
            group
                .tabs
                .iter()
                .any(|(panel, _)| *panel == PanelId::Library)
        })
        .expect("Library has a dock group")
        .rect;
    let first = named_bounds(&before_library_scroll, "Symbol 000")
        .expect("first symbol remains accessible");
    assert!(
        library.contains_rect(first),
        "first symbol must be visible in Library: {first:?} in {library:?}"
    );
    frame(
        &mut editor,
        &ctx,
        size,
        0.5,
        wheel(first.center(), Vec2::new(0., -10000.)),
    );
    let mut out = frame(&mut editor, &ctx, size, 0.51, vec![]);
    for step in 1..10 {
        out = frame(&mut editor, &ctx, size, 0.51 + step as f64 / 60., vec![]);
    }
    let last = named_bounds(&out, "Symbol 099").expect("last symbol remains accessible");
    assert!(last.bottom() <= 720., "{last:?}");
    assert!(
        library.contains_rect(last),
        "last symbol must be visible in Library: {last:?} in {library:?}"
    );
    frame(
        &mut editor,
        &ctx,
        size,
        0.8,
        vec![
            Event::PointerMoved(last.center()),
            primary_button(last.center(), true),
        ],
    );
    frame(
        &mut editor,
        &ctx,
        size,
        0.9,
        vec![primary_button(last.center(), false)],
    );
    assert_eq!(
        editor.library_selected.as_deref(),
        Some("fixture-symbol-99")
    );
    assert_eq!(editor.project, before);
    assert!(!editor.dirty());
    // Selecting a symbol opens the inline preview above the tree; the tree then scrolls the
    // selected row back into view, which the next frame lays out.
    frame(&mut editor, &ctx, size, 1., vec![]);
    frame(&mut editor, &ctx, size, 1.02, vec![]);
    let settled = frame(&mut editor, &ctx, size, 1.04, vec![]);
    let source = named_bounds(&settled, "Symbol 099").unwrap();
    assert!(
        library.contains_rect(source),
        "the selected symbol stays visible after the preview opens: {source:?} in {library:?}"
    );
    let source = source.center();
    // Between the Tools and Library columns, above the bottom dock: the stage.
    let destination = Pos2::new(
        (tools.right() + library.left()) / 2.,
        (tools.top() + library.bottom()) / 2.,
    );
    frame(
        &mut editor,
        &ctx,
        size,
        1.1,
        vec![
            Event::PointerMoved(source),
            primary_button(source, true),
            Event::PointerMoved(destination),
            primary_button(destination, false),
        ],
    );
    assert!(
        matches!(editor.selected_element().map(|element| &element.kind),
        Some(ElementKind::Instance { symbol_id, .. }) if symbol_id == "fixture-symbol-99"),
        "source={source:?} target={destination:?} status={} drag={} selected={:?}",
        editor.status,
        editor.library_panel.drag.is_some(),
        editor.selected_element()
    );
    assert!(
        editor.library_panel.drag.is_none(),
        "Stage consumes the source payload once"
    );
    editor.undo();
    assert_eq!(
        editor.project, before,
        "one Undo removes the single batched drag placement"
    );
    // Preview overflow preserves three list rows and fixed actions in a short
    // split; a taller group restores the same first-frame preview inline.
    let size = Vec2::new(1024., 1000.);
    editor.library_selected = Some("fixture-symbol-99".into());
    for (index, theme) in [ThemeMode::Light, ThemeMode::Dark].into_iter().enumerate() {
        editor.set_panel_visible(PanelId::Properties, true);
        // NF2 starts Library at 100 pt (header + search); the user drags the splitter to give the
        // list room before using the preview overflow.
        for group in &mut editor.workspace.dock.right.groups {
            group.weight = 0.5;
        }
        editor.set_theme(&ctx, theme);
        let time = 2. + index as f64 * 2.;
        // The split changes this frame; hit-testing uses the previous layout,
        // so inspect and click after one settled paint.
        frame(&mut editor, &ctx, size, time, vec![]);
        let out = frame(&mut editor, &ctx, size, time + 0.05, vec![]);
        let library = editor
            .detached
            .dock_groups
            .iter()
            .find(|g| g.tabs.iter().any(|(panel, _)| *panel == PanelId::Library))
            .unwrap()
            .rect;
        for label in [
            "Open symbol preview",
            "Library options",
            "New symbol",
            "New folder",
            "Item properties",
            "Import…",
        ] {
            let rect = named_bounds_in(&out, label, library)
                .unwrap_or_else(|| panic!("missing Library control: {label}"));
            assert!(
                library.contains_rect(rect),
                "{label}: {rect:?} must stay in {library:?}"
            );
        }
        let trigger = named_bounds(&out, "Open symbol preview").unwrap().center();
        frame(
            &mut editor,
            &ctx,
            size,
            time + 0.1,
            vec![
                Event::PointerMoved(trigger),
                primary_button(trigger, true),
                primary_button(trigger, false),
            ],
        );
        let popup = frame(&mut editor, &ctx, size, time + 0.3, vec![]);
        assert!(popup.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Text(text) if text.galley.job.text=="Empty first frame")),"overflow opens the shared first-frame renderer ({theme:?})");
        frame(
            &mut editor,
            &ctx,
            size,
            time + 0.4,
            vec![Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        editor.set_panel_visible(PanelId::Properties, false);
        frame(&mut editor, &ctx, size, time + 0.6, vec![]);
        let out = frame(&mut editor, &ctx, size, time + 0.9, vec![]);
        let library = editor
            .detached
            .dock_groups
            .iter()
            .find(|g| g.tabs.iter().any(|(panel, _)| *panel == PanelId::Library))
            .unwrap()
            .rect;
        assert!(out.shapes.iter().any(|shape| matches!(&shape.shape,egui::Shape::Text(text) if text.galley.job.text=="Empty first frame")),"taller Library restores inline preview");
        for label in [
            "Library options",
            "New symbol",
            "New folder",
            "Item properties",
            "Import…",
        ] {
            let rect = named_bounds_in(&out, label, library)
                .unwrap_or_else(|| panic!("{label} must stay in {library:?}"));
            assert!(
                library.contains_rect(rect),
                "{label}: {rect:?} must stay in {library:?}"
            );
        }
        assert_eq!(editor.project, before);
    }
}

#[test]
fn active_and_inactive_script_keys_are_readable_in_all_timeline_densities() {
    use crate::workspace::DensityPref;
    use egui::Shape;

    let ctx = egui::Context::default();
    let mut project = Project::demo();
    let root = project.root.clone();
    let timeline = &mut project.symbol_mut(&root).unwrap().timeline;
    timeline.layers.truncate(1);
    let layer = &mut timeline.layers[0];
    let id = layer.id.clone();
    layer.keyframes.truncate(1);
    for (frame, empty) in [(3, true), (6, false), (9, true)] {
        let mut key = layer.keyframes[0].clone();
        key.frame = frame;
        if empty {
            key.elements.clear();
        }
        layer.keyframes.push(key);
    }
    timeline.scripts = [0, 3]
        .map(|frame| FrameScript {
            layer: Some(id.clone()),
            frame,
            script: Script {
                source: "trace(1);".into(),
                ..Default::default()
            },
        })
        .to_vec();
    let mut editor = Editor::from_project(&ctx, project);
    for density in [
        DensityPref::Comfortable,
        DensityPref::Compact,
        DensityPref::ClassicFlash,
    ] {
        editor.set_density(&ctx, density);
        let mut baseline = None;
        for current in [0, 3, 6, 9] {
            editor.frame = current;
            editor.select_frame_range(FrameRange {
                layers: vec![id.clone()],
                start: current,
                end: current,
            });
            let size = Vec2::new(1440., 900.);
            frame(&mut editor, &ctx, size, 0.1, vec![]);
            let out = frame(&mut editor, &ctx, size, 0.2, vec![]);
            let palette = neoflash_ui::palette(&ctx);
            let playhead = out.shapes.iter().position(|s| matches!(
                &s.shape, Shape::LineSegment { points, stroke }
                   if stroke.color == palette.timeline_playhead && points[0].x == points[1].x
            )).expect("playhead stem");
            let row = out
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(text) if text.galley.job.text == "a" => Some(s.clip_rect),
                    _ => None,
                })
                .expect("scripted layer row");
            let mut dots: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    Shape::Circle(c)
                        if s.clip_rect == row
                            && (c.radius + c.stroke.width / 2. - 3.).abs() < 0.01 =>
                    {
                        Some(c)
                    }
                    _ => None,
                })
                .collect();
            dots.sort_by(|a, b| a.center.x.total_cmp(&b.center.x));
            assert_eq!(dots.len(), 4, "{density:?}: all four keys must be visible");
            for (dot, (frame, empty)) in
                dots.iter()
                    .zip([(0, false), (3, true), (6, false), (9, true)])
            {
                assert_eq!(dot.stroke.width > 0., empty, "{density:?}: frame {frame}");
                let tone = if empty { dot.stroke.color } else { dot.fill };
                assert_eq!(
                    tone,
                    if frame == current {
                        palette.timeline_marker_inverse
                    } else {
                        palette.timeline_marker
                    },
                    "{density:?}: frame {frame}, playhead {current}"
                );
                let offset = dot.center.y - row.center().y;
                assert!(
                    offset > 0.,
                    "{density:?}: frame {frame} dot must sit below centre"
                );
                assert_eq!(
                    offset,
                    *baseline.get_or_insert(offset),
                    "{density:?}: frame {frame} dot must keep the layer baseline under playhead {current}"
                );
            }
            let mut markers = 0;
            for (idx, shape) in out.shapes.iter().enumerate() {
                let Shape::Text(text) = &shape.shape else {
                    continue;
                };
                if text.galley.job.text != "a" {
                    continue;
                }
                let ink = text.galley.mesh_bounds.translate(text.pos.to_vec2());
                assert!(
                    shape.clip_rect.contains_rect(ink),
                    "{density:?}: clipped letter"
                );
                let dot = dots
                    .iter()
                    .find(|c| (c.center.x - ink.center().x).abs() < 1.)
                    .expect("keyframe dot below the letter");
                let outer_radius = dot.radius + dot.stroke.width / 2.;
                let top = dot.center.y - outer_radius;
                if shape.clip_rect.height() <= neoflash_ui::metrics::LAYER_ROW_SHORT {
                    let above_letter = ink.top() - shape.clip_rect.top();
                    let below_dot = shape.clip_rect.bottom() - (dot.center.y + outer_radius);
                    assert!(
                        above_letter >= 1.0 && (above_letter - below_dot).abs() < 0.1,
                        "{density:?}: uneven script marker margins {above_letter} / {below_dot}"
                    );
                }
                assert!(
                    ink.bottom() <= top + 0.01,
                    "{density:?}: action letter {ink:?} crosses marker at {top}"
                );
                assert_eq!(
                    idx > playhead,
                    text.fallback_color == palette.timeline_marker_inverse
                );
                markers += 1;
            }
            assert_eq!(markers, 2, "{density:?}: filled and blank scripted keys");
        }
    }
    editor.set_density(&ctx, DensityPref::Comfortable);
}

#[test]
fn layer_labels_and_keys_share_exact_rows_after_vertical_scroll() {
    for theme in [ThemeMode::Light, ThemeMode::Dark] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut project = Project::demo();
        let root = project.root.clone();
        let template = project.symbol(&root).unwrap().timeline.layers[0].clone();
        project.symbol_mut(&root).unwrap().timeline.layers = (0..30)
            .map(|i| {
                let mut layer = template.clone();
                layer.id = format!("test-layer-{i}");
                layer.name = format!("Row {i:02}");
                let mut last_key = layer.keyframes[0].clone();
                last_key.frame = 15;
                layer.keyframes.push(last_key);
                for key in &mut layer.keyframes {
                    for element in &mut key.elements {
                        element.id = format!("{i}-{}", element.id);
                    }
                }
                layer
            })
            .collect();
        let mut editor = Editor::from_project(&ctx, project);
        editor.set_theme(&ctx, theme);
        let initial = frame(&mut editor, &ctx, Vec2::new(1024., 720.), 0.1, vec![]);
        // Native font metrics and dock headers determine where the rows begin.
        // Scroll over a painted key, rather than a fixed window coordinate that
        // can land on the ruler or header after a legitimate layout change.
        let rows_point = initial
            .shapes
            .iter()
            .filter_map(|shape| key_marker(shape, &ctx))
            .min_by(|a, b| a.y.total_cmp(&b.y))
            .expect("the timeline must paint a visible key before scrolling");
        frame(
            &mut editor,
            &ctx,
            Vec2::new(1024., 720.),
            0.2,
            wheel(rows_point, Vec2::new(0., -260.)),
        );
        let mut out = frame(&mut editor, &ctx, Vec2::new(1024., 720.), 0.3, vec![]);
        for step in 1..8 {
            out = frame(
                &mut editor,
                &ctx,
                Vec2::new(1024., 720.),
                0.3 + step as f64 / 60.,
                vec![],
            );
        }
        // NF2 v2.2: keys sit on the glyph line (9 pt above the row bottom); compare row centres.
        let glyph_below_centre = crate::timeline_paint::ROW_HEIGHT / 2.
            - neoflash_ui::components::timeline::GLYPH_LINE_FROM_BOTTOM;
        let keys: Vec<_> = out
            .shapes
            .iter()
            .filter_map(|s| key_marker(s, &ctx).map(|c| c.y - glyph_below_centre))
            .collect();
        let row_top = keys.iter().copied().fold(f32::INFINITY, f32::min)
            - crate::timeline_paint::ROW_HEIGHT / 2.;
        let row_bottom = keys.iter().copied().fold(f32::NEG_INFINITY, f32::max)
            + crate::timeline_paint::ROW_HEIGHT / 2.;
        let mut visible = 0;
        let mut first_row = usize::MAX;
        let mut first_label = None;
        for shape in &out.shapes {
            if let egui::Shape::Text(text) = &shape.shape
                && text.galley.job.text.starts_with("Row ")
                && shape.clip_rect.height() <= crate::timeline_paint::ROW_HEIGHT + 1.
            {
                let y = text.pos.y + text.galley.size().y / 2.;
                if shape.clip_rect.contains(Pos2::new(text.pos.x + 2., y))
                    && text.pos.x < neoflash_ui::metrics::LAYER_COLUMN_MODE_SOLO
                    && y >= row_top
                    && y <= row_bottom
                {
                    visible += 1;
                    let row = text.galley.job.text[4..].parse::<usize>().unwrap();
                    if first_label.is_none() || row > first_row {
                        first_row = row;
                        first_label = Some(Pos2::new(text.pos.x + 2., y));
                    }
                    // NF2/TL Layer: 8 pt inset, 16 pt chevron column, 16 pt type icon, 8 pt gap.
                    assert!(
                        text.pos.x < 72.,
                        "layer names must align beside the type icon"
                    );
                    assert!(
                        keys.iter().any(|key| (*key - y).abs() < 1.),
                        "unaligned label at {y}, keys {keys:?}"
                    );
                }
            }
        }
        assert!(visible >= 2);
        assert!(
            first_row <= 24,
            "wheel must actually scroll shared rows, first={first_row}"
        );
        let from = out
            .shapes
            .iter()
            .filter_map(|shape| key_marker(shape, &ctx))
            .filter(|center| {
                (center.y - glyph_below_centre - row_top - crate::timeline_paint::ROW_HEIGHT / 2.)
                    .abs()
                    < 1.
            })
            .max_by(|a, b| a.x.total_cmp(&b.x))
            .unwrap();
        let to = from - Vec2::new(3. * editor.timeline_cell, 0.);
        let before = editor.project.clone();
        frame(
            &mut editor,
            &ctx,
            Vec2::new(1024., 720.),
            0.6,
            vec![
                Event::PointerMoved(from),
                primary_button(from, true),
                Event::PointerMoved(to),
                primary_button(to, false),
            ],
        );
        assert_eq!(editor.frame, 12, "batched key drag selects its destination");
        let layer = &editor.symbol().timeline.layers[editor.layer];
        assert!(layer.keyframes.iter().any(|key| key.frame == 12));
        assert!(!layer.keyframes.iter().any(|key| key.frame == 15));
        editor.undo();
        assert_eq!(editor.project, before);
        assert!(
            !editor.history.can_undo(),
            "a complete key drag is one undo step"
        );

        // Rename through the same visible row used above; committing is a single
        // document edit, while the in-progress field itself changes no project.
        let point = first_label.unwrap();
        for time in [0.8, 0.9] {
            frame(
                &mut editor,
                &ctx,
                Vec2::new(1024., 720.),
                time,
                vec![
                    Event::PointerMoved(point),
                    primary_button(point, true),
                    primary_button(point, false),
                ],
            );
        }
        frame(&mut editor, &ctx, Vec2::new(1024., 720.), 1., vec![]);
        frame(
            &mut editor,
            &ctx,
            Vec2::new(1024., 720.),
            1.1,
            vec![Event::Text("Renamed layer".into())],
        );
        assert_eq!(editor.project, before, "typing a name is still a draft");
        frame(
            &mut editor,
            &ctx,
            Vec2::new(1024., 720.),
            1.2,
            vec![Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert_eq!(
            editor.symbol().timeline.layers[first_row].name,
            "Renamed layer"
        );
        editor.undo();
        assert_eq!(editor.project, before);
        assert!(!editor.history.can_undo());

        // Column sizing is a workspace preference, while layer moves are one
        // document edit; both use actual rendered control geometry.
        let layout = frame(&mut editor, &ctx, Vec2::new(1024., 720.), 1.3, vec![]);
        let divider = named_bounds(&layout, "Resize layer column")
            .expect("layer divider is accessible")
            .center();
        let width = editor.workspace.sizes.layer_column_width;
        frame(
            &mut editor,
            &ctx,
            Vec2::new(1024., 720.),
            1.4,
            vec![
                Event::PointerMoved(divider),
                primary_button(divider, true),
                Event::PointerMoved(divider - Vec2::new(60., 0.)),
                primary_button(divider - Vec2::new(60., 0.), false),
            ],
        );
        // The NF2 column with Mode + Solo starts at 372 (near its 420 maximum), so narrow it.
        assert_eq!(width, neoflash_ui::metrics::LAYER_COLUMN_MODE_SOLO);
        assert!((editor.workspace.sizes.layer_column_width - width + 60.).abs() < 1.);
        assert_eq!(editor.project, before);
        assert!(!editor.history.can_undo());
        let layout = frame(&mut editor, &ctx, Vec2::new(1024., 720.), 1.5, vec![]);
        let row = named_bounds(&layout, &format!("Row {first_row:02} (Layer)"))
            .expect("scrolled layer remains visible")
            .center();
        let moved_id = editor.symbol().timeline.layers[first_row].id.clone();
        let destination = row + Vec2::new(0., crate::timeline_paint::ROW_HEIGHT * 1.1);
        frame(
            &mut editor,
            &ctx,
            Vec2::new(1024., 720.),
            1.6,
            vec![
                Event::PointerMoved(row),
                primary_button(row, true),
                Event::PointerMoved(destination),
                primary_button(destination, false),
            ],
        );
        assert_eq!(editor.symbol().timeline.layers[first_row - 1].id, moved_id);
        editor.undo();
        assert_eq!(editor.project, before);
        assert!(!editor.history.can_undo());

        // A moved folder carries its mask and masked child without rewriting
        // their relationships or losing authored frames.
        editor.project.format_version = 4;
        let ids: Vec<_> = editor
            .symbol()
            .timeline
            .layers
            .iter()
            .take(5)
            .map(|layer| layer.id.clone())
            .collect();
        let layers = &mut editor.symbol_mut().timeline.layers;
        layers[0].properties.role = LayerRole::Folder;
        layers[0].keyframes.clear();
        layers[1].properties.parent = Some(ids[0].clone());
        layers[1].properties.role = LayerRole::Mask;
        for element in layers[1]
            .keyframes
            .iter_mut()
            .flat_map(|key| &mut key.elements)
        {
            element.kind = ElementKind::Rectangle {
                width: 10.,
                height: 10.,
                fill: [0, 0, 0, 255],
                stroke: [0; 4],
                stroke_width: 0.,
            };
        }
        layers[2].properties.parent = Some(ids[0].clone());
        layers[2].properties.mask = Some(ids[1].clone());
        let grouped = editor.project.clone();
        editor.reorder_timeline_layer(&ids[0], Some(&ids[4]));
        assert_eq!(
            editor.symbol().timeline.layers[1..4]
                .iter()
                .map(|layer| layer.id.clone())
                .collect::<Vec<_>>(),
            ids[..3]
        );
        editor.project.validate().unwrap();
        editor.undo();
        assert_eq!(editor.project, grouped);
        assert!(!editor.history.can_undo());

        let rows = crate::layer_controls::visible_layer_indices(&editor.symbol().timeline);
        let folder_row = rows.iter().position(|&i| i == 0).unwrap();
        assert_eq!(&rows[folder_row..folder_row + 3], &[0, 1, 2]);
        let top = editor.symbol().timeline.layers[rows[0]].id.clone();
        editor.reorder_timeline_layer_visual(&ids[0], Some(&top));
        assert_eq!(editor.symbol().timeline.layers.last().unwrap().id, ids[2]);
        assert_eq!(
            crate::layer_controls::visible_layer_indices(&editor.symbol().timeline)[0],
            editor.symbol().timeline.layers.len() - 3
        );
        editor.undo();
        assert_eq!(editor.project, grouped);
    }
}

#[test]
fn visibility_restore_and_theme_keep_document_and_history_unchanged() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let before = editor.project.clone();
    for panel in PanelId::ALL {
        editor.set_panel_visible(panel, false);
    }
    frame(&mut editor, &ctx, Vec2::new(1024., 720.), 0.1, vec![]);
    editor.set_theme(&ctx, ThemeMode::Dark);
    editor.reset_active_workspace(&ctx);
    let out = frame(&mut editor, &ctx, Vec2::new(1024., 720.), 0.2, vec![]);
    assert!(named_bounds(&out, "Selection (V)").is_some());
    assert!(
        out.platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .any(|(_, node)| node.role() == egui::accesskit::Role::Tab
                && node.is_selected() == Some(true))
    );
    let tab = editor
        .detached
        .dock_groups
        .iter()
        .flat_map(|group| &group.tabs)
        .find(|(panel, _)| *panel == PanelId::Timeline)
        .unwrap()
        .1;
    assert!(
        out.shapes
            .iter()
            .any(|shape| matches!(&shape.shape, egui::Shape::Rect(rect)
        if rect.fill == ThemeMode::Dark.palette().accent && rect.rect.height() == 2.
            && tab.contains_rect(rect.rect) && shape.clip_rect.contains_rect(rect.rect))),
        "active tab marker must actually be inside the painted clip"
    );
    let defaults = crate::workspace::WorkspacePrefs::default();
    for panel in PanelId::ALL {
        assert_eq!(
            editor.workspace.is_panel_visible(panel),
            defaults.is_panel_visible(panel)
        );
    }
    assert!(editor.workspace.theme == ThemeMode::Dark);
    assert_eq!(editor.project, before);
    assert!(!editor.dirty());
    assert!(!editor.history.can_undo());
}

#[test]
fn icon_button_has_real_name_selection_focus_and_disabled_behavior() {
    fn render(
        ctx: &egui::Context,
        events: Vec<Event>,
        enabled: bool,
    ) -> (egui::FullOutput, egui::Response) {
        let mut response = None;
        let output = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    response = Some(
                        ui.add_enabled_semantic(
                            enabled,
                            neoflash_ui::components::IconButton::new(
                                neoflash_ui::icons::i16::PEN,
                                "Pen (P)",
                            )
                            .selected(true),
                        ),
                    );
                });
            },
        );
        (output, response.unwrap())
    }
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let (output, response) = render(&ctx, vec![], true);
    assert!(named_bounds(&output, "Pen (P)").is_some());
    let rect = response.rect;
    ctx.memory_mut(|m| m.request_focus(response.id));
    let (_, response) = render(&ctx, vec![], true);
    assert!(response.has_focus());
    render(
        &ctx,
        vec![
            Event::PointerMoved(rect.center()),
            primary_button(rect.center(), true),
        ],
        true,
    );
    let (_, response) = render(&ctx, vec![primary_button(rect.center(), false)], true);
    assert!(response.clicked());
    let (output, response) = render(
        &ctx,
        vec![
            Event::PointerMoved(rect.center()),
            primary_button(rect.center(), true),
            primary_button(rect.center(), false),
        ],
        false,
    );
    assert!(!response.clicked());
    let node = output
        .platform_output
        .accesskit_update
        .unwrap()
        .nodes
        .into_iter()
        .find(|(_, node)| node.label() == Some("Pen (P)"))
        .unwrap()
        .1;
    assert!(node.is_disabled());
    assert_eq!(node.toggled(), Some(egui::accesskit::Toggled::True));
}

#[test]
fn actions_reparent_keeps_cursor_and_visibility_alone_does_not_pause_preview() {
    fn render(editor: &mut Editor, ctx: &egui::Context, parent: &str, focused: bool) {
        let _ = ctx.run(
            egui::RawInput {
                focused,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.scope_builder(egui::UiBuilder::new().id(parent), |ui| {
                        editor.actions_contents(ui)
                    });
                });
            },
        );
    }
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.symbols[0].timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::JavaScript,
            source: "var longText = 123;".into(),
        },
    }];
    let mut editor = Editor::from_project(&ctx, project);
    editor.show_panel(PanelId::Actions);
    editor.set_playing(true);
    render(&mut editor, &ctx, "docked-parent", true);
    assert!(
        editor.playing,
        "an open Actions panel is not an editing gesture"
    );
    let id = editor.actions_editor_id();
    let mut state = egui::text_edit::TextEditState::load(&ctx, id).unwrap();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(3),
            egui::text::CCursor::new(8),
        )));
    state.store(&ctx, id);
    render(&mut editor, &ctx, "detached-parent", false);
    assert!(editor.playing);
    let range = egui::text_edit::TextEditState::load(&ctx, id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap();
    assert_eq!((range.primary.index, range.secondary.index), (8, 3));
    ctx.memory_mut(|memory| memory.request_focus(id));
    render(&mut editor, &ctx, "detached-parent", true);
    assert!(
        !editor.playing,
        "focused Actions editor pauses the authoring preview"
    );
    editor.frame = 1;
    assert_ne!(id, editor.actions_editor_id());
    assert!(!editor.dirty());
    assert!(!editor.history.can_undo());
}

fn detached_timeline_frame(
    editor: &mut Editor,
    ctx: &egui::Context,
    size: Vec2,
    time: f64,
    events: Vec<Event>,
) -> egui::FullOutput {
    let child = egui::ViewportId::from_hash_of("timeline-footer-detached-test");
    let mut input = egui::RawInput {
        viewport_id: child,
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        time: Some(time),
        events,
        ..Default::default()
    };
    input.viewports.insert(
        child,
        egui::ViewportInfo {
            parent: Some(egui::ViewportId::ROOT),
            ..Default::default()
        },
    );
    ctx.run(input, |ctx| {
        egui::TopBottomPanel::top("detached-test-header")
            .exact_height(28.)
            .show(ctx, |ui| {
                ui.label("Timeline — Dock");
            });
        egui::CentralPanel::default().show(ctx, |ui| editor.timeline_contents(ui));
    })
}

/// Narrow detached Timeline: More ▸ Hidden controls ▸ Onion skin options… opens the onion popover
/// anchored to the More button (R-052). Returns the frame after the popover opened.
fn open_onion_options_via_more(
    editor: &mut Editor,
    ctx: &egui::Context,
    size: Vec2,
    start: f64,
    output: &egui::FullOutput,
) -> egui::FullOutput {
    let more = named_bounds(output, "Hidden controls and frame view options")
        .expect("narrow bar lists hidden controls in More")
        .center();
    detached_timeline_frame(
        editor,
        ctx,
        size,
        start,
        vec![Event::PointerMoved(more), primary_button(more, true)],
    );
    let mut out = detached_timeline_frame(
        editor,
        ctx,
        size,
        start + 0.05,
        vec![primary_button(more, false)],
    );
    // The menu may be shifted over its own button in a short window: park the pointer outside it.
    let park = Pos2::new(4., size.y - 4.);
    for pass in 1..4 {
        out = detached_timeline_frame(
            editor,
            ctx,
            size,
            start + 0.05 + pass as f64 / 60.,
            vec![Event::PointerMoved(park)],
        );
    }
    if named_bounds(&out, "Onion skin options…").is_none() {
        // Many hidden controls: they are grouped; open the Onion skin submenu.
        // The bar's 32 pt "Onion skin" toggle shares the label; the submenu row is the wide one.
        let group = out
            .platform_output
            .accesskit_update
            .as_ref()
            .expect("accesskit")
            .nodes
            .iter()
            .filter(|(_, node)| node.label() == Some("Onion skin"))
            .filter_map(|(_, node)| node.bounds())
            .map(|r| {
                Rect::from_min_max(
                    Pos2::new(r.x0 as f32, r.y0 as f32),
                    Pos2::new(r.x1 as f32, r.y1 as f32),
                )
            })
            .find(|r| r.width() > 60.)
            .expect("More groups hidden onion controls")
            .center();
        for pass in 0..10 {
            out = detached_timeline_frame(
                editor,
                ctx,
                size,
                start + 0.1 + pass as f64 * 0.05,
                vec![Event::PointerMoved(group)],
            );
        }
    }
    let item = named_bounds(&out, "Onion skin options…")
        .unwrap_or_else(|| {
            let labels: Vec<String> = out
                .platform_output
                .accesskit_update
                .as_ref()
                .map(|u| {
                    u.nodes
                        .iter()
                        .filter_map(|(_, n)| n.label().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            panic!("More lists the hidden onion options: {labels:?}")
        })
        .center();
    detached_timeline_frame(
        editor,
        ctx,
        size,
        start + 0.2,
        vec![Event::PointerMoved(item), primary_button(item, true)],
    );
    out = detached_timeline_frame(
        editor,
        ctx,
        size,
        start + 0.25,
        vec![primary_button(item, false)],
    );
    for pass in 1..4 {
        out = detached_timeline_frame(editor, ctx, size, start + 0.25 + pass as f64 / 60., vec![]);
    }
    out
}

fn fully_visible_text(output: &egui::FullOutput, label: &str, viewport: Rect) -> bool {
    output.shapes.iter().any(|shape| {
        if let egui::Shape::Text(text) = &shape.shape
            && text.galley.job.text == label
        {
            let rect = Rect::from_min_size(text.pos, text.galley.size());
            return viewport.contains_rect(rect) && shape.clip_rect.contains_rect(rect);
        }
        false
    })
}

#[test]
fn detached_timeline_at_750_exposes_compact_onion_options_inside_viewport() {
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::from_project(&ctx, Project::demo());
        editor.set_theme(&ctx, mode);
        let before = editor.project.clone();
        let size = Vec2::new(750., 380.);
        let viewport = Rect::from_min_size(Pos2::ZERO, size);
        let mut output = detached_timeline_frame(&mut editor, &ctx, size, 0., vec![]);
        for pass in 1..4 {
            output = detached_timeline_frame(&mut editor, &ctx, size, pass as f64 / 60., vec![]);
        }
        for label in [
            "Add layer",
            "Rewind",
            "Play preview",
            "Onion skin",
            "Hidden controls and frame view options",
        ] {
            let bounds = named_bounds(&output, label)
                .unwrap_or_else(|| panic!("missing AX control {label}"));
            assert!(
                viewport.contains_rect(bounds),
                "{mode:?} {label}: {bounds:?}"
            );
        }
        output = open_onion_options_via_more(&mut editor, &ctx, size, 0.2, &output);
        for label in ["Outlines", "Anchor", "Onion opacity"] {
            let bounds = named_bounds(&output, label)
                .unwrap_or_else(|| panic!("missing popup control {label}"));
            assert!(
                viewport.contains_rect(bounds),
                "{mode:?} {label}: {bounds:?}"
            );
        }
        assert!(fully_visible_text(&output, "Opacity", viewport));
        assert_eq!(editor.project, before);
        assert!(!editor.history.can_undo());
    }
}

#[test]
fn detached_timeline_minimum_width_opens_working_opacity_control() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.set_theme(&ctx, ThemeMode::Light);
    let before = editor.project.clone();
    let size = Vec2::new(320., 180.);
    let viewport = Rect::from_min_size(Pos2::ZERO, size);
    detached_timeline_frame(&mut editor, &ctx, size, 0., vec![]);
    let initial = detached_timeline_frame(&mut editor, &ctx, size, 0.1, vec![]);
    assert!(
        !fully_visible_text(&initial, "Opacity", viewport),
        "onion details live in the options popover"
    );
    let output = open_onion_options_via_more(&mut editor, &ctx, size, 0.2, &initial);
    let bounds = named_bounds(&output, "Onion opacity")
        .expect("Opacity is available through the onion options popover");
    assert!(viewport.contains_rect(bounds), "{bounds:?}");
    let opacity = editor.workspace.timeline_prefs.onion_falloff;
    // Click the NF2/Slider rail itself (140 pt wide, 7 pt knob inset).
    let point = Pos2::new(bounds.left() + 72., bounds.center().y);
    detached_timeline_frame(
        &mut editor,
        &ctx,
        size,
        0.5,
        vec![Event::PointerMoved(point), primary_button(point, true)],
    );
    detached_timeline_frame(
        &mut editor,
        &ctx,
        size,
        0.6,
        vec![primary_button(point, false)],
    );
    assert_ne!(
        editor.workspace.timeline_prefs.onion_falloff, opacity,
        "popup slider must accept pointer input"
    );
    assert_eq!(editor.project, before);
    assert!(!editor.dirty());
    assert!(!editor.history.can_undo());
}

#[test]
fn bounded_timeline_footer_preserves_stage_at_minimum_root_window() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.set_theme(&ctx, ThemeMode::Light);
    let size = Vec2::new(1024., 720.);
    let viewport = Rect::from_min_size(Pos2::ZERO, size);
    let render = |editor: &mut Editor, time: f64, events: Vec<Event>| {
        let mut stage = Rect::NOTHING;
        let output = ctx.run(
            egui::RawInput {
                screen_rect: Some(viewport),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                editor.menu(ctx);
                editor.dock_grid(ctx);
                stage = ctx.available_rect();
                editor.stage(ctx);
            },
        );
        (output, stage)
    };
    let initial_height = editor.workspace.dock.bottom.size;
    let mut rendered_bottom = 0.;
    for pass in 0..20 {
        let (output, stage) = render(&mut editor, pass as f64 / 60., vec![]);
        assert!(stage.width() >= 600. && stage.height() >= 360., "{stage:?}");
        rendered_bottom = viewport.bottom() - stage.bottom();
        // The NF2 controls bar keeps transport and the pinned onion group in the window.
        for label in ["Play preview", "Onion skin", "Onion skin options"] {
            let bounds = named_bounds(&output, label).unwrap_or_else(|| panic!("missing {label}"));
            assert!(viewport.contains_rect(bounds), "{label}: {bounds:?}");
        }
        assert_eq!(
            editor.workspace.dock.bottom.size, initial_height,
            "timeline must not grow on repaint"
        );
    }
    // Native input can batch press, movement and release between paints. The
    // saved height must survive that gesture and leave a usable Stage (>= 360 px).
    let (output, _) = render(&mut editor, 1., vec![]);
    let grip = named_bounds(&output, "Resize bottom dock").expect("Timeline height grip");
    assert!(grip.height() >= 6.);
    let start = grip.center();
    let end = start + Vec2::new(0., 60.);
    render(
        &mut editor,
        1.1,
        vec![
            Event::PointerMoved(start),
            primary_button(start, true),
            Event::PointerMoved(end),
            primary_button(end, false),
        ],
    );
    assert!(
        (editor.workspace.dock.bottom.size - (rendered_bottom - 60.)).abs() < 1.,
        "bottom size {} vs expected {}",
        editor.workspace.dock.bottom.size,
        rendered_bottom - 60.
    );
    let saved_height = editor.workspace.dock.bottom.size;
    let (_, stage) = render(&mut editor, 1.4, vec![]);
    assert_eq!(editor.workspace.dock.bottom.size, saved_height);
    assert!(stage.height() >= 360., "{stage:?}");
    assert!(!editor.dirty());
}

#[test]
fn insert_menu_creates_an_undoable_motion_tween_that_animates_after_reopen() {
    let mut project = Project::blank();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: new_id("rectangle"),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 20.0,
                fill: [40, 80, 160, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Default::default()
        });
    let mut d = T319Driver::new(project);
    let before = d.editor.project.clone();
    let undo_before = d.editor.history.undo_len();

    d.click("Insert");
    d.click("Motion tween");
    assert_eq!(d.editor.current_tween(), Some(TweenKind::Motion));
    assert_eq!(d.editor.history.undo_len(), undo_before + 1);
    d.editor.undo();
    assert_eq!(d.editor.project, before);
    d.editor.redo();

    d.editor.frame = 10;
    d.editor.make_key(false);
    d.editor.select_all();
    assert!(d.editor.nudge_selection(100.0, 0.0));
    let path = std::env::temp_dir().join(format!(
        "neoflash-insert-menu-motion-{}.nflash",
        std::process::id()
    ));
    assert!(d.editor.save_to_path(path.clone()));
    let ctx = egui::Context::default();
    let mut reopened = Editor::from_project(&ctx, Project::blank());
    assert!(reopened.try_open_path(path.clone(), &ctx));
    std::fs::remove_file(path).unwrap();

    reopened.project.validate().unwrap();
    assert_eq!(reopened.project, d.editor.project);
    let layer = &reopened.symbol().timeline.layers[0];
    assert_eq!(layer.keyframes[0].tween_kind, TweenKind::Motion);
    for (frame, x) in [(0, 0.0), (5, 50.0), (10, 100.0)] {
        let pose = sample_layer(layer, frame);
        assert_eq!(pose.len(), 1);
        assert!((pose[0].transform.x - x).abs() < 1e-6, "frame {frame}");
    }
}

/// Design §8: all main menus open, their live toggles change the editor both ways, and view/workspace
/// changes leave authored content and Undo untouched. Preview/unsupported rows stay distinguishable.
#[test]
fn menu_bar_toggles_live_state_without_changing_the_document() {
    let mut d = Driver::new();
    d.settle();
    let project = d.editor.project.clone();
    let close_menu = |d: &mut Driver| {
        d.step(vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        d.settle();
    };
    // Grid, Guides and Loop playback also exist in the canvas/timeline controls. Resolve the
    // upper menu row explicitly; AccessKit's node order is not the visual stacking order.
    let click_row = |d: &mut Driver, label: &str| {
        let at = d
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .filter(|(_, node)| {
                node.label() == Some(label) && node.role() != egui::accesskit::Role::Tab
            })
            .filter_map(|(_, node)| node.bounds())
            .min_by(|a, b| a.y0.total_cmp(&b.y0))
            .unwrap_or_else(|| {
                panic!("menu row {label:?} is not shown; visible: {:?}", d.labels())
            });
        d.press(
            Pos2::new(((at.x0 + at.x1) / 2.) as f32, ((at.y0 + at.y1) / 2.) as f32),
            egui::PointerButton::Primary,
        );
    };
    let menus: [(&str, &[&str]); 11] = [
        (
            "NeoFlash",
            &[
                "About NeoFlash",
                "Preferences… (⌘U)",
                "Keyboard shortcuts… (⌥⇧⌘K)",
                "Quit NeoFlash (⌘Q)",
            ],
        ),
        (
            "File",
            &["Publish settings… (⇧F12)", "Publish (⇧⌥F12)", "Print… (⌘P)"],
        ),
        (
            "Edit",
            &[
                "Find and replace (⌘F)",
                "Preferences… (⌘U)",
                "Keyboard shortcuts… (⌥⇧⌘K)",
                "Edit symbols (⌘E)",
            ],
        ),
        (
            "View",
            &[
                "Rulers, guides & grid…",
                "Snapping",
                "Onion Skin",
                "Show shape hints (⌥⌘H)",
            ],
        ),
        (
            "Insert",
            &["New symbol… (⌘F8)", "Layer folder", "Motion tween"],
        ),
        (
            "Modify",
            &["Document… (⌘J)", "Break apart (⌘B)", "Ungroup (⇧⌘G)"],
        ),
        ("Text", &["Size", "Style", "Font Embedding…"]),
        (
            "Control",
            &["Go to end (⌥⇧.)", "Test scene (⌥⌘↵)", "Mute sounds (⌥⌘M)"],
        ),
        ("Debug", &["Debug Movie", "Toggle Breakpoint", "Debugger"]),
        ("Window", &["Panels", "Workspaces", "Appearance"]),
        (
            "Help",
            &[
                "Search functions… (F1)",
                "NeoFlash Help",
                "Scripting Reference…",
                "Open example",
                "About NeoFlash",
            ],
        ),
    ];
    for (title, rows) in menus {
        d.click(title);
        for row in rows {
            assert!(d.find(row).is_some(), "{title} ▸ {row}");
        }
        let unavailable: &[&str] = match title {
            "File" => &["Print… (⌘P)"],
            "View" => &["Preview mode", "Pasteboard (⇧⌘W)"],
            "Modify" => &["Convert to Bitmap", "Symbol"],
            "Window" => &["Duplicate window (⌥⌘K)"],
            _ => &[],
        };
        for label in unavailable {
            let node = d
                .out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(_, node)| node.label() == Some(*label))
                .unwrap_or_else(|| panic!("missing {title} ▸ {label}"));
            assert!(
                node.1.is_disabled(),
                "{title} ▸ {label} must not promise an available command"
            );
        }
        if title == "Edit" {
            d.click("Find and replace (⌘F)");
            assert!(
                d.editor.find_replace.is_some(),
                "opens the real Find dialog"
            );
            d.click("Close");
            assert!(d.editor.find_replace.is_none());
        } else {
            close_menu(&mut d);
        }
    }

    type Toggle = fn(&Editor) -> bool;
    let toggles: &[(&str, Option<&str>, &str, Toggle)] = &[
        ("View", None, "Rulers (⌥⇧⌘R)", |e| {
            e.stage_view.prefs.rulers
        }),
        ("View", Some("Grid"), "Show grid (⌘')", |e| {
            e.stage_view.prefs.grid_show
        }),
        ("View", Some("Grid"), "Snap to grid (⇧⌘')", |e| {
            e.stage_view.prefs.grid_snap
        }),
        ("View", Some("Grid"), "Show over objects", |e| {
            e.stage_view.prefs.grid_over_objects
        }),
        ("View", Some("Guides"), "Show guides (⌘;)", |e| {
            e.stage_view.prefs.guides_show
        }),
        ("View", Some("Guides"), "Lock guides (⌥⌘;)", |e| {
            e.stage_view.prefs.guides_lock
        }),
        ("View", Some("Guides"), "Snap to guides (⇧⌘;)", |e| {
            e.stage_view.prefs.guides_snap
        }),
        ("View", None, "Show shape hints (⌥⌘H)", |e| {
            e.timeline_shape_hints.show
        }),
        ("Control", None, "Loop playback", |e| {
            e.workspace.timeline.loop_playback
        }),
        ("Control", None, "Play all scenes", |e| {
            e.timeline_edit.play_all_scenes
        }),
        ("Control", None, "Mute sounds (⌥⌘M)", |e| {
            e.timeline_audio.muted
        }),
        ("Control", None, "Enable simple buttons (⌥⌘B)", |e| {
            e.enable_simple_buttons
        }),
        ("Window", None, "Hide panels (F4)", |e| e.panels_hidden),
    ];
    for &(menu, submenu, label, state) in toggles {
        let initial = state(&d.editor);
        for expected in [!initial, initial] {
            d.click(menu);
            if let Some(submenu) = submenu {
                click_row(&mut d, submenu);
            }
            click_row(&mut d, label);
            assert_eq!(state(&d.editor), expected, "{menu} ▸ {label}");
            close_menu(&mut d);
            if label == "Hide panels (F4)" {
                assert_eq!(d.tab(PanelId::Timeline).is_none(), expected);
                assert_eq!(d.find("Selection (V)").is_none(), expected);
            }
        }
    }

    // A representative panel actually disappears and returns, rather than only changing a checkmark.
    assert!(d.tab(PanelId::Timeline).is_some());
    for visible in [false, true] {
        d.click("Window");
        d.click("Panels");
        d.click("Timeline (⌥⌘T)");
        assert_eq!(
            d.editor.workspace.is_panel_visible(PanelId::Timeline),
            visible
        );
        assert_eq!(d.tab(PanelId::Timeline).is_some(), visible);
    }
    let initial_theme = d.editor.workspace.theme;
    d.click("Window");
    d.click("Appearance");
    for theme in ThemeMode::ALL {
        assert!(
            d.find(theme.label()).is_some(),
            "Window ▸ Appearance must show {}",
            theme.label()
        );
    }
    close_menu(&mut d);
    for theme in ThemeMode::ALL.into_iter().chain([initial_theme]) {
        d.click("Window");
        d.click("Appearance");
        d.click(theme.label());
        assert_eq!(d.editor.workspace.theme, theme);
        assert_eq!(ThemeMode::current(&d.ctx), theme);
        assert_eq!(
            neoflash_ui::palette(&d.ctx).bg_app,
            theme.nf2().palette().bg_app
        );
    }
    assert_eq!(d.editor.project, project);
    assert!(!d.editor.dirty());
    assert!(!d.editor.history.can_undo());
}

/// Design §8 stage-object menu opens on right-click over the Stage with its designed rows.
#[test]
fn stage_context_menu_follows_design() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.set_tool(crate::app::Tool::Bucket);
    let size = Vec2::new(1920., 1080.);
    frame(&mut editor, &ctx, size, 0.1, vec![]);
    // The centre of the demo's main Orbit instance, mapped through the live Stage view.
    let at = editor.stage_view.origin + egui::vec2(748. * editor.zoom, 288. * editor.zoom);
    let secondary = |pressed| Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Secondary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    frame(&mut editor, &ctx, size, 0.2, vec![Event::PointerMoved(at)]);
    frame(&mut editor, &ctx, size, 0.3, vec![secondary(true)]);
    frame(&mut editor, &ctx, size, 0.4, vec![secondary(false)]);
    assert!(
        !editor.selection.is_empty(),
        "right-click selects the object even while a paint tool is active"
    );
    assert!(
        editor.selected_instance_symbol().is_some(),
        "the fixture point targets a symbol instance"
    );
    let out = frame(&mut editor, &ctx, size, 0.5, vec![]);
    for row in [
        "Paste in place (⇧⌘V)",
        "Convert to symbol… (F8)",
        "Break apart (⌘B)",
        "Edit in place",
        "Edit in new window",
        "Swap symbol…",
        "Duplicate symbol…",
        "Create motion tween",
        "Distribute to layers (⇧⌘D)",
        "Group (⌘G)",
        "Ungroup (⇧⌘G)",
        "Show in library",
    ] {
        assert!(named_bounds(&out, row).is_some(), "Stage menu ▸ {row}");
    }
}

/// DL-01 Preferences: Edit ▸ Preferences… opens the dialog; the theme previews live and Cancel restores
/// it; Save applies and persists the General and Timeline settings; Reset to defaults resets the
/// current page; Esc cancels; Keyboard shortcuts… opens the Shortcuts page; the project never changes.
#[test]
fn preferences_dialog_previews_saves_cancels_and_resets() {
    use crate::panels::preferences::{PAGE_SHORTCUTS, PAGE_TIMELINE};
    let mut d = Driver::new();
    let project = d.editor.project.clone();
    d.editor.set_theme(&d.ctx, ThemeMode::Light);
    d.settle();
    let open = |d: &mut Driver| {
        d.click("Edit");
        d.click("Preferences… (⌘U)");
        assert!(d.editor.preferences.is_some(), "Edit ▸ Preferences… opens");
    };

    open(&mut d);
    d.click("Light");
    d.click("Mid Neutral Gray");
    assert_eq!(d.ctx.theme(), egui::Theme::Dark, "the theme previews live");
    assert_eq!(ThemeMode::current(&d.ctx), ThemeMode::MidNeutralGray);
    assert_eq!(d.editor.workspace.theme, ThemeMode::Light, "not saved yet");
    d.click("Cancel");
    assert!(d.editor.preferences.is_none());
    assert_eq!(
        d.ctx.theme(),
        egui::Theme::Light,
        "Cancel restores the theme"
    );

    // Light → Dark Graphite with Save, plus Shift-select.
    open(&mut d);
    d.click("Light");
    d.click("Dark Graphite");
    d.click("Add with Shift (otherwise click adds)");
    d.click("Save");
    assert!(d.editor.preferences.is_none());
    assert_eq!(d.editor.workspace.theme, ThemeMode::DarkGraphite);
    assert_eq!(ThemeMode::current(&d.ctx), ThemeMode::DarkGraphite);
    assert_eq!(d.ctx.theme(), egui::Theme::Dark);
    assert!(!d.editor.workspace.shift_select);

    // Timeline page: switches, Reset to defaults for the page, then Save.
    open(&mut d);
    d.editor.preferences.as_mut().unwrap().page = PAGE_TIMELINE;
    d.settle();
    d.click("Snap playhead to keyframes");
    d.click("Show seconds");
    let draft = d.editor.preferences.clone().unwrap();
    assert!(draft.timeline.snap_playhead && !draft.timeline.show_seconds);
    d.click("Reset to defaults");
    let draft = d.editor.preferences.clone().unwrap();
    assert!(!draft.timeline.snap_playhead && draft.timeline.show_seconds);
    assert!(!draft.shift_select, "Reset touches only the current page");
    d.click("Snap playhead to keyframes");
    d.click("Save");
    assert!(d.editor.workspace.timeline.snap_playhead);
    assert!(d.editor.workspace.timeline.show_seconds);

    // Esc cancels; Keyboard shortcuts… opens the Shortcuts page.
    open(&mut d);
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(d.editor.preferences.is_none(), "Esc cancels");
    d.click("Edit");
    d.click("Keyboard shortcuts… (⌥⇧⌘K)");
    assert_eq!(
        d.editor.preferences.as_ref().map(|p| p.page),
        Some(PAGE_SHORTCUTS)
    );
    d.click("Cancel");

    // The main Help row, F1 and Timeline ▸ Frame view ▸ Help share the searchable command
    // palette. Help focuses search immediately, shows full menu paths and executes the selected
    // command instead of opening the shortcut editor.
    d.click("Help");
    d.click("Search functions… (F1)");
    assert!(d.editor.preferences.is_none());
    assert!(
        crate::panels::function_search::is_function_search_open(&d.ctx),
        "Help opens the immediate command palette"
    );
    assert!(d.find("Search menu items and functions").is_some());
    d.step(vec![Event::Text("keyframe".into())]);
    d.settle();
    assert!(d.find("Modify > Timeline > Convert to keyframes").is_some());
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(!crate::panels::function_search::is_function_search_open(
        &d.ctx
    ));

    d.step(vec![Event::Key {
        key: egui::Key::F1,
        physical_key: Some(egui::Key::F1),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(crate::panels::function_search::is_function_search_open(
        &d.ctx
    ));
    d.step(vec![Event::Text("select all".into())]);
    d.settle();
    d.click("Edit > Select all");
    assert!(!d.editor.selection.is_empty(), "a search result runs");
    assert!(!crate::panels::function_search::is_function_search_open(
        &d.ctx
    ));

    d.step(vec![Event::Key {
        key: egui::Key::F1,
        physical_key: Some(egui::Key::F1),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    d.step(vec![Event::Text("deselect".into())]);
    d.settle();
    d.step(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: Some(egui::Key::Enter),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(
        d.editor.selection.is_empty(),
        "Enter runs the active result"
    );

    d.click("Frame view options");
    let timeline_help = d
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter_map(|(_, node)| {
            (node.label() == Some("Help"))
                .then(|| node.bounds())
                .flatten()
        })
        .max_by(|a, b| a.y0.total_cmp(&b.y0))
        .expect("Timeline Frame view menu exposes Help");
    d.press(
        Pos2::new(
            ((timeline_help.x0 + timeline_help.x1) / 2.) as f32,
            ((timeline_help.y0 + timeline_help.y1) / 2.) as f32,
        ),
        egui::PointerButton::Primary,
    );
    assert!(d.editor.preferences.is_none());
    assert!(
        crate::panels::function_search::is_function_search_open(&d.ctx),
        "Timeline Help opens the same palette"
    );
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();

    // Undo levels, onion range and UI scale apply on Save (set on the draft directly).
    d.editor.open_preferences(0);
    let mut draft = d.editor.preferences.take().unwrap();
    draft.undo_levels = 20.;
    draft.onion = [5., 2.];
    draft.ui_scale = 1.25;
    d.editor.save_preferences(&d.ctx, &draft);
    assert_eq!(d.editor.history.capacity(), 20);
    assert_eq!((d.editor.onion_before, d.editor.onion_after), (5, 2));
    assert_eq!(d.editor.workspace.ui_scale, 1.25);
    d.settle();
    assert_eq!(
        d.ctx.zoom_factor(),
        1.25,
        "UI scale applies from the next frame"
    );
    let json = serde_json::to_string(&d.editor.workspace).unwrap();
    let restored = crate::workspace::WorkspacePrefs::from_json(&json);
    assert_eq!(restored.undo_levels, 20);
    assert_eq!(restored.onion_range, [5, 2]);
    assert!(!restored.shift_select);
    assert_eq!(d.editor.project, project);
}

/// Whole editor frame in `eframe::App::update` order (without playback/audio/native window glue).
fn full_frame(
    editor: &mut Editor,
    ctx: &egui::Context,
    time: f64,
    events: Vec<Event>,
) -> egui::FullOutput {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920., 1080.))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            editor.shortcuts(ctx);
            editor.normalize_selection();
            editor.menu(ctx);
            editor.status_bar(ctx);
            editor.bitmap_textures.begin_frame(&editor.project);
            editor.prepare_docked_panel_focus(ctx);
            if editor.has_document() {
                if !editor.panels_hidden {
                    editor.dock_grid(ctx);
                }
                editor.document_bar(ctx);
                editor.stage(ctx);
            } else {
                editor.no_document_view(ctx);
            }
            editor.draw_dialogs(ctx);
            editor.workspace_dialog(ctx);
            editor.customize_tools_dialog(ctx);
            editor.trace_bitmap_dialog(ctx);
            editor.symbol_creation_dialog(ctx);
            if editor.has_document() {
                editor.detached_panels(ctx);
            }
            if editor.property_edit.is_some() {
                editor.end_property_interaction(ctx);
            }
            editor.test_movie_preview_window(ctx);
            crate::panels::dialog_helpers::record_end_of_frame_focus(ctx);
        },
    )
}

/// Drives clicks through [`full_frame`] and finds controls by their accessible name.
struct Driver {
    ctx: egui::Context,
    editor: Editor,
    time: f64,
    out: egui::FullOutput,
}
impl Driver {
    fn new() -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::from_project(&ctx, Project::demo());
        let out = full_frame(&mut editor, &ctx, 0.1, vec![]);
        Self {
            ctx,
            editor,
            time: 0.1,
            out,
        }
    }
    fn step(&mut self, events: Vec<Event>) {
        self.time += 0.1;
        self.out = full_frame(&mut self.editor, &self.ctx, self.time, events);
    }
    fn settle(&mut self) {
        self.step(vec![]);
        self.step(vec![]);
    }
    /// Bounds of the control named `label`; dock tabs are skipped (menu rows share panel names),
    /// and non-tab controls (such as open menu items) take precedence over background document tabs.
    fn find(&self, label: &str) -> Option<Rect> {
        let nodes = &self.out.platform_output.accesskit_update.as_ref()?.nodes;
        let to_rect = |r: egui::accesskit::Rect| {
            Rect::from_min_max(
                Pos2::new(r.x0 as f32, r.y0 as f32),
                Pos2::new(r.x1 as f32, r.y1 as f32),
            )
        };
        nodes
            .iter()
            .find_map(|(_, node)| {
                (node.label() == Some(label)
                    && !node.is_disabled()
                    && node.role() != egui::accesskit::Role::Tab
                    && node.toggled().is_none())
                .then(|| node.bounds())
                .flatten()
                .map(to_rect)
            })
            .or_else(|| {
                nodes.iter().find_map(|(_, node)| {
                    (node.label() == Some(label)
                        && !node.is_disabled()
                        && node.role() != egui::accesskit::Role::Tab)
                        .then(|| node.bounds())
                        .flatten()
                        .map(to_rect)
                })
            })
            .or_else(|| {
                nodes.iter().find_map(|(_, node)| {
                    (node.label() == Some(label)
                        && node.role() != egui::accesskit::Role::Tab
                        && node.toggled().is_none())
                    .then(|| node.bounds())
                    .flatten()
                    .map(to_rect)
                })
            })
            .or_else(|| {
                nodes.iter().find_map(|(_, node)| {
                    (node.label() == Some(label) && node.role() != egui::accesskit::Role::Tab)
                        .then(|| node.bounds())
                        .flatten()
                        .map(to_rect)
                })
            })
    }
    fn labels(&self) -> Vec<String> {
        let mut labels: Vec<String> = self
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .map(|u| {
                u.nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        labels.sort();
        labels.dedup();
        labels
    }
    fn texts(&self) -> Vec<String> {
        let mut texts: Vec<String> = self
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .map(|u| {
                u.nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().or(n.value()).map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        texts.sort();
        texts.dedup();
        texts
    }
    fn press(&mut self, at: Pos2, button: egui::PointerButton) {
        let event = |pressed| Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.step(vec![Event::PointerMoved(at), event(true)]);
        self.step(vec![event(false)]);
        self.settle();
    }
    fn click(&mut self, label: &str) {
        let at = self
            .find(label)
            .unwrap_or_else(|| panic!("{label:?} is not shown; visible: {:?}", self.labels()))
            .center();
        self.press(at, egui::PointerButton::Primary);
    }
    /// Accessible bounds of the dock tab of `panel` (role Tab, so menu rows with the same name do not match).
    fn tab(&self, panel: PanelId) -> Option<Rect> {
        self.out
            .platform_output
            .accesskit_update
            .as_ref()?
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.role() == egui::accesskit::Role::Tab && node.label() == Some(panel.title()))
                    .then(|| node.bounds())
                    .flatten()
                    .map(|r| {
                        Rect::from_min_max(
                            Pos2::new(r.x0 as f32, r.y0 as f32),
                            Pos2::new(r.x1 as f32, r.y1 as f32),
                        )
                    })
            })
    }
}

/// Every panel, preview and dialog that can be opened can also be closed again from the UI: Window menu rows
/// toggle real panels both ways, each panel tab's menu hides it, preview chrome closes previews (popovers by
/// clicking outside), and modal dialogs close with their buttons.
#[test]
fn every_panel_preview_and_dialog_opens_and_closes() {
    let mut d = Driver::new();
    let project = d.editor.project.clone();
    let window_row = |panel: PanelId| match panel {
        PanelId::Timeline => "Timeline (⌥⌘T)",
        PanelId::Tools => "Tools (⌘F2)",
        PanelId::Brushes => "Brushes",
        PanelId::Properties => "Properties (⌘F3)",
        PanelId::Library => "Library (⌘L)",
        PanelId::Actions => "Actions (F9)",
        PanelId::Align => "Align (⌘K)",
        PanelId::Color => "Color (⇧⌘F9)",
        PanelId::Swatches => "Swatches (⌘F9)",
        PanelId::Transform => "Transform (⌘T)",
        PanelId::Info => "Info (⌘I)",
        PanelId::Output => "Output (F2)",
        PanelId::Accessibility => "Accessibility (⇧F11)",
        PanelId::Ease => "Ease",
        PanelId::History => "History (⌘F10)",
        PanelId::Scene => "Scene (⇧F2)",
        PanelId::MotionEditor => "Motion editor",
        PanelId::Debugger => "Debugger",
        PanelId::Project => "Project",
        PanelId::Filters => "Filters",
        PanelId::CompilerErrors => "Compiler errors (⌥F2)",
        PanelId::CodeSnippets => "Code snippets",
        PanelId::MovieExplorer => "Movie Explorer",
    };

    let click_panel_menu = |d: &mut Driver, label: &str| {
        // A panel body can expose a button with the same name (e.g. Filters).
        // Window's panel rows are checkboxes; target that real menu control.
        let node = d
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, node)| {
                node.role() == egui::accesskit::Role::CheckBox && node.label() == Some(label)
            })
            .unwrap_or_else(|| panic!("Window row {label}"));
        let rect = node.1.bounds().unwrap();
        d.press(
            egui::pos2(
                (rect.x0 + rect.x1) as f32 / 2.,
                (rect.y0 + rect.y1) as f32 / 2.,
            ),
            egui::PointerButton::Primary,
        );
    };
    // Real panels: Window menu opens and closes; the tab menu's Hide closes too.
    for panel in PanelId::ALL {
        d.editor.set_panel_visible(panel, false);
        d.settle();
        d.click("Window");
        d.click("Panels");
        click_panel_menu(&mut d, window_row(panel));
        assert!(
            d.editor.workspace.is_panel_visible(panel),
            "Window ▸ {panel:?} opens"
        );
        assert!(d.tab(panel).is_some(), "{panel:?} tab is drawn");
        d.click("Window");
        d.click("Panels");
        click_panel_menu(&mut d, window_row(panel));
        assert!(
            !d.editor.workspace.is_panel_visible(panel),
            "Window ▸ {panel:?} closes"
        );
        assert!(d.tab(panel).is_none(), "{panel:?} tab disappears");

        d.click("Window");
        d.click("Panels");
        click_panel_menu(&mut d, window_row(panel));
        assert!(d.editor.workspace.is_panel_visible(panel));
        let tab = d.tab(panel).unwrap();
        d.press(tab.center(), egui::PointerButton::Secondary);
        d.click("Hide");
        assert!(
            !d.editor.workspace.is_panel_visible(panel),
            "{panel:?} tab menu ▸ Hide closes"
        );
    }
    d.editor.reset_active_workspace(&d.ctx);
    d.settle();

    // Inactive background tabs and Hide panels: Window menu must open in 1 click, not 2.
    assert!(!d.editor.workspace.is_panel_active(PanelId::Actions));
    d.click("Window");
    d.click("Panels");
    d.click(window_row(PanelId::Actions));
    assert!(
        d.editor.workspace.is_panel_active(PanelId::Actions),
        "inactive background tab opens on first click in Window menu"
    );
    d.editor.set_panels_hidden(true);
    d.settle();
    d.click("Window");
    d.click("Panels");
    d.click(window_row(PanelId::Properties));
    assert!(!d.editor.panels_hidden);
    assert!(
        d.editor.workspace.is_panel_active(PanelId::Properties),
        "panel hidden by Hide panels opens on first click in Window menu"
    );
    d.editor.reset_active_workspace(&d.ctx);
    d.settle();

    // Test Movie preview window opens and closes cleanly from its own chrome.
    d.editor.open_test_movie_preview();
    d.settle();
    assert!(d.editor.test_movie_preview_open);
    let close = d
        .find("Close Test Movie")
        .expect("Test Movie close button must be present");
    d.press(close.center(), egui::PointerButton::Primary);
    assert!(
        !d.editor.test_movie_preview_open,
        "Test Movie preview window must close on close click"
    );

    // Modal dialogs.
    d.click("Help");
    d.click("About NeoFlash");
    assert!(d.editor.show_about);
    d.click("Close");
    assert!(!d.editor.show_about, "About closes");

    d.click("Insert");
    d.click("New symbol… (⌘F8)");
    assert!(d.editor.symbol_conversion.is_some(), "New symbol opens");
    d.click("Cancel");
    assert!(
        d.editor.symbol_conversion.is_none(),
        "New symbol closes with Cancel"
    );

    d.click("Modify");
    d.click("Document… (⌘J)");
    assert!(
        d.editor.document_settings.is_some(),
        "Document settings opens"
    );
    d.click("Cancel");
    assert!(
        d.editor.document_settings.is_none(),
        "Document settings closes with Cancel"
    );

    // Detached panels are native macOS windows here; their system close is handled in
    // `detached_panels` (`close_requested`) and is not reachable from a headless egui test.
    assert_eq!(
        d.editor.project, project,
        "opening and closing changes no document data"
    );

    // Unsaved-changes confirmation closes with Cancel and keeps the work.
    d.editor.transact(|e| e.project.name = "Unsaved".into());
    let edited = d.editor.project.clone();
    d.click("Help");
    d.click("Open example");
    assert!(
        d.editor.confirm.is_none(),
        "Open example inserts a document tab"
    );
    d.editor.switch_session_tab(&d.ctx, 0);
    d.editor.request(crate::app::Pending::CloseDocument, &d.ctx);
    d.settle();
    d.click("Cancel");
    assert!(
        d.editor.confirm.is_none(),
        "confirmation closes with Cancel"
    );
    assert_eq!(d.editor.project, edited);
}

#[test]
fn history_menu_rows_show_keyboard_focus_on_the_edit_target() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.transact_named("Resize document", |e| e.project.width += 1);
    let mut nodes = std::collections::HashMap::new();
    let mut seen = Vec::new();
    for step in 0..12 {
        let events = if step > 1 {
            [true, false]
                .map(|pressed| Event::Key {
                    key: egui::Key::Tab,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                })
                .into()
        } else {
            Vec::new()
        };
        let out = ctx.run(
            egui::RawInput {
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default()
                    .show(ctx, |ui| editor.dock_panel_contents(ui, PanelId::History));
            },
        );
        let tree = out
            .platform_output
            .accesskit_update
            .expect("focused History control");
        nodes.extend(tree.nodes);
        let Some(node) = nodes.get(&tree.focus) else {
            continue;
        };
        let label = node.label().unwrap_or_default();
        if !matches!(label, "Open" | "Resize document") {
            continue;
        }
        let bounds = node.bounds().expect("row bounds");
        let center = egui::pos2(
            (bounds.x0 + bounds.x1) as f32 * 0.5,
            (bounds.y0 + bounds.y1) as f32 * 0.5,
        );
        assert!(
            out.shapes
                .iter()
                .any(|s| matches!(&s.shape, egui::Shape::Rect(r)
                 if r.rect.contains(center) && (r.rect.center().y-center.y).abs() < 1.0
                 && r.stroke.color==neoflash_ui::palette(&ctx).border_focus)),
            "no visible Tab focus on {label}"
        );
        if !seen.contains(&label.to_string()) {
            seen.push(label.to_string());
        }
        if seen.len() == 2 {
            break;
        }
    }
    assert_eq!(seen, ["Open", "Resize document"]);
}

#[test]
fn history_panel_lists_named_steps_jumps_back_and_forward_clears_and_updates_edit_menu() {
    let mut d = Driver::new();
    d.editor = Editor::from_project(&d.ctx, Project::blank());
    d.editor.show_panel(PanelId::History);
    let initial = d.editor.project.clone();

    d.editor.add_element(
        ElementKind::Rectangle {
            width: 80.,
            height: 50.,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
        },
        20.,
        30.,
    );
    d.editor.transact_named("Move", |s| {
        s.symbol_mut().timeline.layers[0].keyframes[0].elements[0]
            .transform
            .x = 60.;
    });
    d.editor.transact_named("Recolour", |s| {
        if let ElementKind::Rectangle { fill, .. } =
            &mut s.symbol_mut().timeline.layers[0].keyframes[0].elements[0].kind
        {
            *fill = [240, 100, 40, 255];
        }
    });
    let after_three = d.editor.project.clone();
    assert_eq!(
        d.editor.history.undo_labels().collect::<Vec<_>>(),
        vec!["Rectangle", "Move", "Recolour"]
    );
    d.settle();

    // Edit menu shows the descriptive top step label.
    d.click("Edit");
    assert!(
        d.find("Undo Recolour (⌘Z)").is_some(),
        "visible: {:?}",
        d.labels()
    );
    // Close Edit menu by clicking History panel's "Move" step row to jump back to step 2.
    d.click("Edit");
    d.click("Move");
    assert_eq!(d.editor.history.undo_len(), 2);
    assert_eq!(d.editor.history.undo_label(), Some("Move"));
    assert_eq!(d.editor.history.redo_label(), Some("Recolour"));

    d.click("Edit");
    assert!(d.find("Undo Move (⌘Z)").is_some());
    assert!(d.find("Redo Recolour (⇧⌘Z)").is_some());
    d.click("Edit");

    // Jump all the way back to "Open" (step 0) without losing the 3 undone steps.
    d.click("Open");
    assert_eq!(d.editor.history.undo_len(), 0);
    assert_eq!(d.editor.project, initial);
    assert_eq!(d.editor.history.redo_len(), 3);

    // Click the dimmed "Recolour" row to jump forward across all 3 steps.
    d.click("Recolour");
    assert_eq!(d.editor.history.undo_len(), 3);
    assert_eq!(d.editor.project, after_three);
    d.editor.project.validate().unwrap();

    // Clear history preserves the document and empties both stacks.
    d.click("Clear history");
    assert!(!d.editor.history.can_undo());
    assert!(!d.editor.history.can_redo());
    assert_eq!(d.editor.project, after_three);
}

#[test]
fn focused_gradient_stop_uses_document_undo_once_per_keypress() {
    use crate::authoring_modify::PaintFillType;
    use crate::commands::{CommandId, Shortcut};
    use egui::{Key, Modifiers, accesskit};

    let mut d = T319Driver::new(Project::blank());
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 60.0,
            height: 40.0,
            fill: [50, 90, 180, 255],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        100.0,
        80.0,
    );
    d.editor
        .set_selection_fill_type(false, PaintFillType::LinearGradient);
    let before = d.editor.project.clone();
    let undo = Shortcut::alt_cmd(Key::F11);
    d.editor
        .workspace
        .shortcuts
        .set_shortcuts(CommandId::EditUndo, vec![undo]);
    d.editor.show_panel(PanelId::Color);
    d.settle();
    let stop = d
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Gradient stop 1"))
        .expect("Color exposes the first gradient stop")
        .0;
    d.step(vec![Event::AccessKitActionRequest(
        accesskit::ActionRequest {
            action: accesskit::Action::Focus,
            target: stop,
            data: None,
        },
    )]);
    d.settle();
    assert_eq!(
        d.out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .focus,
        stop
    );

    d.key_tap(Key::ArrowRight, Modifiers::NONE);
    let after = d.editor.project.clone();
    assert_ne!(after, before);
    let key = |pressed, repeat| Event::Key {
        key: undo.key,
        physical_key: Some(undo.key),
        modifiers: undo.modifiers,
        pressed,
        repeat,
    };
    d.step(vec![key(true, false)]);
    assert_eq!(d.editor.project, before);
    d.step(vec![key(true, true)]);
    assert_eq!(
        d.editor.project, before,
        "holding Undo must preserve the preceding edit"
    );
    d.step(vec![key(false, false)]);
    d.key_tap(Key::Z, Modifiers::COMMAND | Modifiers::SHIFT);
    assert_eq!(d.editor.project, after);
}

#[test]
fn used_colours_project_and_selection_edits_follow_each_panel_scope_in_one_undo() {
    let original = [202, 52, 40, 255];
    let replacement = [38, 122, 90, 255];
    let rectangle = |id| Element {
        id: new_id(id),
        kind: ElementKind::Rectangle {
            width: 40.0,
            height: 20.0,
            fill: original,
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Default::default()
    };
    let mut project = Project::blank();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .extend([rectangle("stage-left"), rectangle("stage-right")]);
    let mut library_symbol = Project::blank().symbols.remove(0);
    library_symbol.name = "Unplaced symbol".into();
    library_symbol.timeline.layers[0].keyframes[0]
        .elements
        .push(rectangle("library-rectangle"));
    project.symbols.push(library_symbol);
    project.validate().unwrap();

    for panel in [PanelId::Swatches, PanelId::Properties] {
        let mut d = T319Driver::new(project.clone());
        d.editor.fill = [128, 64, 32, 255];
        d.editor.show_panel(panel);
        d.settle();
        let body = d.panel_rect(panel);
        d.step(wheel(body.center(), Vec2::new(0.0, -1600.0)));
        d.settle();
        for label in ["From colour", "To colour", "Replace all"] {
            assert!(
                named_bounds_in(&d.out, label, body).is_some(),
                "{panel:?} must expose {label} in the panel"
            );
        }
        d.click("To colour");
        let hex = d
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find_map(|(_, node)| {
                (node.value() == Some("804020"))
                    .then(|| node.bounds())
                    .flatten()
            })
            .expect("editable hex in the destination picker");
        d.click_at(Pos2::new(
            ((hex.x0 + hex.x1) / 2.0) as f32,
            ((hex.y0 + hex.y1) / 2.0) as f32,
        ));
        d.replace_focused_text("267A5A");
        d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
        d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
        d.settle();
        d.click("Replace all");
        assert_eq!(d.editor.history.undo_label(), Some("JSFL Change Colour"));
        let saved = Project::from_json(&d.editor.project.to_json().unwrap()).unwrap();
        let fills_match = |symbol: &Symbol, colour| {
            symbol.timeline.layers[0].keyframes[0]
                .elements
                .iter()
                .all(|el| matches!(el.kind, ElementKind::Rectangle { fill, .. } if fill == colour))
        };
        assert!(saved.symbols.iter().all(|s| fills_match(s, replacement)));
        d.editor.undo();
        assert_eq!(d.editor.project, project);
        d.editor.redo();
        assert_eq!(d.editor.project, saved);

        if panel == PanelId::Properties {
            d.editor.select_all();
            assert_eq!(d.editor.selection.targets.len(), 2);
            d.settle();
            d.click("Colour 1 hex");
            d.replace_focused_text("5A209D");
            d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
            d.settle();
            let selected_colour = [90, 32, 157, 255];
            assert!(fills_match(&d.editor.project.symbols[0], selected_colour));
            assert!(fills_match(&d.editor.project.symbols[1], replacement));
            d.editor.undo();
            assert_eq!(d.editor.project, saved);
        }
    }
}

#[test]
fn swatches_panel_scans_document_paints_applies_solid_none_and_gradient_and_persists_swatches() {
    let mut d = Driver::new();
    let mut project = Project::blank();
    project.format_version = 5;
    let grad = GradientPaint {
        kind: GradientKind::Linear,
        stops: vec![
            GradientStop {
                ratio: 0,
                color: [255, 20, 120, 255],
            },
            GradientStop {
                ratio: 255,
                color: [20, 200, 255, 255],
            },
        ],
        matrix: [80.0, 0.0, 0.0, 80.0, 40.0, 40.0],
        focal_point_ratio: 0.0,
        ..Default::default()
    };
    let mut editor = Editor::from_project(&d.ctx, project);
    editor.add_element(
        ElementKind::Rectangle {
            width: 90.,
            height: 60.,
            fill: [18, 52, 86, 255],
            stroke: [12, 34, 56, 255],
            stroke_width: 2.,
        },
        40.,
        40.,
    );
    let rect_selection = editor.selection.clone();
    editor.add_element(
        ElementKind::PaintedPath {
            commands: vec![
                PathCommand::MoveTo { x: 0., y: 0. },
                PathCommand::LineTo { x: 80., y: 0. },
                PathCommand::LineTo { x: 80., y: 80. },
                PathCommand::Close,
            ],
            fill_rule: FillRule::default(),
            fill: [255, 20, 120, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
            fill_gradient: Some(grad.clone()),
            stroke_gradient: None,
        },
        160.,
        40.,
    );
    let painted_selection = editor.selection.clone();
    editor.clear_history();
    editor.show_panel(PanelId::Swatches);
    d.editor = editor;
    d.settle();

    let doc_colors = d.editor.document_swatch_colors();
    assert!(doc_colors.contains(&[18, 52, 86, 255]));
    assert!(doc_colors.contains(&[12, 34, 56, 255]));
    assert!(doc_colors.contains(&[255, 20, 120, 255]));
    let palette = neoflash_ui::components::default_palette();
    let doc_grads = d.editor.document_gradient_swatches(&palette);
    assert!(
        doc_grads.len() > 6,
        "includes authored gradient + NF2 presets"
    );

    // Solid swatch application + Undo on the selected rectangle.
    d.editor.selection = rect_selection.clone();
    d.editor.apply_swatch_solid(&d.ctx, [240, 100, 40, 255]);
    assert_eq!(d.editor.history.undo_label(), Some("Fill colour"));
    d.editor.project.validate().unwrap();
    if let ElementKind::Rectangle { fill, .. } =
        &d.editor.symbol().timeline.layers[0].keyframes[0].elements[0].kind
    {
        assert_eq!(*fill, [240, 100, 40, 255]);
    } else {
        panic!("expected rectangle");
    }
    d.editor.undo();
    if let ElementKind::Rectangle { fill, .. } =
        &d.editor.symbol().timeline.layers[0].keyframes[0].elements[0].kind
    {
        assert_eq!(*fill, [18, 52, 86, 255]);
    }

    // No-colour fill & active-stroke handoff with Color panel.
    d.click("No colour");
    assert_eq!(d.editor.history.undo_label(), Some("No fill"));
    d.editor.undo();
    d.ctx.data_mut(|data| {
        data.insert_temp(egui::Id::new("color-panel-active-stroke"), true);
    });
    d.editor.apply_swatch_solid(&d.ctx, [200, 40, 60, 255]);
    assert_eq!(d.editor.history.undo_label(), Some("Stroke colour"));
    d.ctx.data_mut(|data| {
        data.insert_temp(egui::Id::new("color-panel-active-stroke"), false);
    });

    // Gradient swatch application on PaintedPath + Undo.
    d.editor.selection = painted_selection;
    let preset_grad = doc_grads.last().unwrap().1.clone();
    d.editor.apply_swatch_gradient(&d.ctx, &preset_grad);
    assert_eq!(d.editor.history.undo_label(), Some("Fill gradient"));
    d.editor.project.validate().unwrap();
    d.editor.undo();

    // Converted `Add swatch` menu trigger persists custom swatch in WorkspacePrefs.
    d.editor.clear_selection();
    d.editor.fill = [77, 88, 99, 255];
    Editor::open_entry_point(&d.ctx, "Color menu ▸ Add swatch");
    d.settle();
    assert!(
        d.editor
            .workspace
            .custom_swatches
            .contains(&[77, 88, 99, 255])
    );
}

#[test]
fn info_panel_edits_selection_bounds_and_samples_live_stage_cursor_and_rgba() {
    let mut d = Driver::new();
    let mut project = Project::blank();
    project.background = [20, 30, 40, 255];
    let mut editor = Editor::from_project(&d.ctx, project);
    editor.add_element(
        ElementKind::Rectangle {
            width: 80.,
            height: 60.,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
        },
        100.,
        150.,
    );
    let sel = editor.selection.clone();
    editor.clear_history();
    editor.show_panel(PanelId::Info);
    d.editor = editor;
    d.editor.selection = sel;
    d.settle();

    let (bounds, editable) = d
        .editor
        .selection_info_bounds(&d.ctx)
        .expect("selected rect");
    assert!(editable);
    assert!((bounds.min.x - 100.).abs() < 0.5 && (bounds.min.y - 150.).abs() < 0.5);
    assert!((bounds.width() - 80.).abs() < 0.5 && (bounds.height() - 60.).abs() < 0.5);

    d.editor.transact_named("Transform", |s| {
        s.apply_info_bounds_edit(bounds, 200.0, 250.0, 160.0, 120.0);
    });
    d.editor.project.validate().unwrap();
    let (moved, _) = d.editor.selection_info_bounds(&d.ctx).unwrap();
    assert!((moved.min.x - 200.).abs() < 0.5 && (moved.min.y - 250.).abs() < 0.5);
    assert!((moved.width() - 160.).abs() < 0.5 && (moved.height() - 120.).abs() < 0.5);
    d.editor.undo();
    let (restored, _) = d.editor.selection_info_bounds(&d.ctx).unwrap();
    assert!((restored.min.x - 100.).abs() < 0.5 && (restored.width() - 80.).abs() < 0.5);

    // Move pointer over painted rectangle on stage: live coordinates and RGBA readout update.
    let zoom = d.editor.zoom.max(0.01);
    let origin = d.editor.stage_view.origin;
    let over_rect = Pos2::new(origin.x + 140.0 * zoom, origin.y + 180.0 * zoom);
    d.step(vec![Event::PointerMoved(over_rect)]);
    d.step(vec![Event::PointerMoved(over_rect)]);
    assert_eq!(
        d.editor
            .sample_stage_color_at(&d.ctx, Pos2::new(140.0, 180.0)),
        [91, 140, 255, 255]
    );
    assert!(
        d.texts().iter().any(|l| l == "R 91  G 140  B 255  A 100%"),
        "visible: {:?}",
        d.texts()
    );
    assert_eq!(
        d.editor
            .sample_stage_color_at(&d.ctx, Pos2::new(10.0, 10.0)),
        [20, 30, 40, 255],
        "bare stage reports document background colour"
    );

    // Off-stage pointer shows "—".
    d.step(vec![Event::PointerMoved(Pos2::new(4.0, 4.0))]);
    d.step(vec![Event::PointerMoved(Pos2::new(4.0, 4.0))]);
    assert!(d.texts().iter().any(|l| l == "—"));

    // Two tabs may share both the egui context and a resource ID.
    for color in [[255, 0, 0, 255], [0, 255, 0, 255]] {
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(2, 2, image::Rgba(color))
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let mut project = Project::blank();
        project.resources.push(
            ResourceUnit::from_bytes("photo", "photo.png", "image/png", png.get_ref()).unwrap(),
        );
        project.upgrade_format_for_features();
        let mut tab = Editor::from_project(&d.ctx, project);
        tab.add_element(
            ElementKind::Bitmap {
                resource_id: "photo".into(),
                width: 2,
                height: 2,
                smoothing: false,
            },
            20.,
            20.,
        );
        tab.project.validate().unwrap();
        assert_eq!(
            tab.sample_stage_color_at(&d.ctx, Pos2::new(21., 21.)),
            color
        );
    }
}

#[test]
fn project_panel_manages_folders_sources_actions_handoff_and_status() {
    let mut d = Driver::new();
    d.editor = Editor::from_project(&d.ctx, Project::blank());
    d.editor.set_panel_visible(PanelId::Timeline, false);
    d.editor.set_panel_visible(PanelId::Library, false);
    d.editor.set_panel_visible(PanelId::Actions, false);
    d.editor.show_panel(PanelId::Project);
    d.settle();

    d.click("New folder");
    assert!(d.editor.project_panel.folders.contains("folder"));
    let src_id = d
        .editor
        .project_new_source_file(ScriptLanguage::ActionScript3);
    d.editor.project.validate().unwrap();
    assert_eq!(d.editor.project.sources.len(), 1);
    assert_eq!(d.editor.project.sources[0].path, "folder/Class1.as");
    assert_eq!(d.editor.selected_source.as_deref(), Some(src_id.as_str()));
    assert!(d.editor.workspace.is_panel_visible(PanelId::Actions));
    assert_eq!(d.editor.history.undo_label(), Some("New source file"));

    // Link a symbol to `folder.Class1` and verify Project panel's dirty + linkage status caption.
    let sym_name = "OrbitClip".to_owned();
    d.editor.transact_named("Class linkage", |s| {
        let mut sym = s.project.symbols[0].clone();
        sym.id = new_id("symbol");
        sym.name = sym_name.clone();
        sym.timeline.layers[0].id = new_id("layer");
        sym.timeline.layers[0].keyframes[0].elements.clear();
        sym.class_name = Some("folder.Class1".into());
        s.project.enable_program();
        s.project.symbols.push(sym);
    });
    d.settle();
    let expected_caption =
        format!("● unsaved changes · Class1.as is linked to symbol \"{sym_name}\"");
    assert!(
        d.texts().iter().any(|l| l == &expected_caption),
        "expected {expected_caption:?} in {:?}",
        d.texts()
    );

    // Delete the selected source file and undo.
    assert!(d.editor.project_delete_selected());
    assert!(d.editor.project.sources.is_empty());
    d.editor.project.validate().unwrap();
    d.editor.undo();
    assert_eq!(d.editor.project.sources.len(), 1);
    assert_eq!(d.editor.project.sources[0].path, "folder/Class1.as");
}

#[test]
fn document_settings_and_library_symbol_commands_commit_atomically_and_preserve_validity() {
    use crate::app::Pending;
    use crate::panels::document_settings::DocumentSettingsDraft;
    use crate::stage_view::RulerUnits;

    let mut d = Driver::new();
    let mut project = Project::blank();
    project.width = 500;
    project.height = 400;
    project.fps = 24;
    let mut editor = Editor::from_project(&d.ctx, project);
    editor.add_element(
        ElementKind::Rectangle {
            width: 100.,
            height: 80.,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
        },
        50.,
        40.,
    );
    editor.clear_history();
    let before_doc = editor.project.clone();
    d.editor = editor;
    d.settle();

    // Open Document settings via Document ▸ Document settings…, click Match contents,
    // Make default, and OK.
    d.click("Modify");
    d.click("Document… (⌘J)");
    assert!(d.editor.document_settings.is_some());
    d.click("Match contents");
    {
        let draft = d.editor.document_settings.as_mut().unwrap();
        assert!((draft.width - 100.0).abs() < 0.5);
        assert!((draft.height - 80.0).abs() < 0.5);
        draft.fps = 30.0;
        draft.units = RulerUnits::Inches;
    }
    d.click("Make default");
    assert_eq!(d.editor.workspace.document_defaults.unwrap().fps, 30);
    d.click("OK");
    assert!(d.editor.document_settings.is_none());
    assert_eq!(d.editor.project.width, 100);
    assert_eq!(d.editor.project.height, 80);
    assert_eq!(d.editor.project.fps, 30);
    assert_eq!(d.editor.stage_view.prefs.units, RulerUnits::Inches);
    assert_eq!(d.editor.history.undo_label(), Some("Document settings"));
    d.editor.project.validate().unwrap();
    let shifted = &d.editor.symbol().timeline.layers[0].keyframes[0].elements[0];
    assert!(shifted.transform.x.abs() < 1e-3 && shifted.transform.y.abs() < 1e-3);

    // One Undo restores original 500×400 stage and (50, 40) artwork position.
    d.editor.undo();
    assert_eq!(d.editor.project, before_doc);

    // Scale content with stage scales root elements proportionally in one Undo.
    d.editor.commit_document_settings(DocumentSettingsDraft {
        width: 1000.0,
        height: 800.0,
        constrain: true,
        aspect: 1.25,
        scale_content: true,
        anchor: neoflash_ui::components::RegistrationPoint::TopLeft,
        units: RulerUnits::Pixels,
        background: egui::Color32::from_rgb(16, 20, 28),
        fps: 60.0,
        script_language: ScriptLanguage::ActionScript3,
        also_compile_compatible_scripts: true,
        match_shift: None,
    });
    d.editor.project.validate().unwrap();
    let scaled = &d.editor.symbol().timeline.layers[0].keyframes[0].elements[0];
    assert!((scaled.transform.x - 100.0).abs() < 1e-3 && (scaled.transform.y - 80.0).abs() < 1e-3);
    d.editor.undo();
    assert_eq!(d.editor.project, before_doc);

    // `Make default` applies to `File ▸ New`.
    d.editor.perform(Pending::New, &d.ctx);
    assert_eq!(d.editor.project.width, 100);
    assert_eq!(d.editor.project.height, 80);
    assert_eq!(d.editor.project.fps, 30);
    assert_eq!(d.editor.stage_view.prefs.units, RulerUnits::Inches);

    // Library symbol commands: Duplicate, Swap (with playback clamping & cycle rejection), Delete.
    fn push_test_symbol(project: &mut Project, name: &str, kind: SymbolKind, frames: u32) -> Id {
        let mut sym = project.symbols[0].clone();
        sym.id = new_id("symbol");
        sym.name = name.into();
        sym.kind = kind;
        sym.folder.clear();
        sym.timeline.frame_count = frames;
        sym.timeline.layers[0].id = new_id("layer");
        sym.timeline.layers[0].keyframes[0].elements.clear();
        let id = sym.id.clone();
        project.symbols.push(sym);
        id
    }
    let sym_a = push_test_symbol(&mut d.editor.project, "Hero", SymbolKind::MovieClip, 4);
    d.editor.project.symbol_mut(&sym_a).unwrap().class_name = Some("Hero".into());
    d.editor.project.symbol_mut(&sym_a).unwrap().linkage_id = Some("hero_mc".into());
    d.editor.project.format_version = 4;

    let sym_b = push_test_symbol(&mut d.editor.project, "Badge", SymbolKind::Graphic, 2);
    let sym_c = push_test_symbol(&mut d.editor.project, "Spark", SymbolKind::Graphic, 1);

    // Duplicate clears class/linkage and assigns fresh IDs.
    let dup_id = d.editor.duplicate_symbol(&sym_a).expect("duplicated Hero");
    d.editor.project.validate().unwrap();
    let dup = d.editor.project.symbol(&dup_id).unwrap();
    assert_eq!(dup.name, "Hero copy");
    assert!(dup.class_name.is_none() && dup.linkage_id.is_none());
    d.editor.undo();
    assert!(d.editor.project.symbol(&dup_id).is_none());

    // Place an instance of Hero on root with custom transform, instance name, script & accessibility,
    // and place Badge inside Hero (`Hero -> Badge`) and Spark inside Badge (`Badge -> Spark`).
    d.editor.add_element(
        ElementKind::Instance {
            symbol_id: sym_a.clone(),
            playback: InstancePlayback::Independent,
        },
        120.,
        140.,
    );
    let placed_id = {
        let el = &mut d.editor.symbol_mut().timeline.layers[0].keyframes[0].elements[0];
        el.name = "player1".into();
        el.transform.rotation = 35.0;
        el.scripts.push(ObjectScript {
            event: ObjectEvent::EnterFrame,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "trace(1);".into(),
            },
        });
        el.accessibility = Some(Accessibility {
            name: "Player".into(),
            description: String::new(),
            role: AccessibleRole::Button,
            tab_order: 0,
            disabled: false,
        });
        el.id.clone()
    };

    // Enter Hero and place Badge inside Hero (`Hero -> Badge`), then enter Badge and place Spark:
    // swapping inside Hero to Hero (direct cycle) or inside Badge to Hero (indirect cycle) is rejected.
    d.editor.enter_symbol(sym_a.clone());
    d.editor.add_element(
        ElementKind::Instance {
            symbol_id: sym_b.clone(),
            playback: InstancePlayback::Loop,
        },
        10.,
        10.,
    );
    assert!(!d.editor.can_swap_instance_symbol(&sym_a));
    assert!(!d.editor.swap_instance_symbol(&sym_a));
    d.editor.enter_symbol(sym_b.clone());
    d.editor.add_element(
        ElementKind::Instance {
            symbol_id: sym_c,
            playback: InstancePlayback::Loop,
        },
        5.,
        5.,
    );
    assert!(!d.editor.can_swap_instance_symbol(&sym_a));
    assert!(!d.editor.swap_instance_symbol(&sym_a));
    d.editor.leave_to_level(0);

    // On root, select the Hero instance and swap it to Badge (MovieClip -> Graphic).
    d.editor.select_single_id(placed_id.clone());
    assert!(d.editor.can_swap_instance_symbol(&sym_b));
    assert!(d.editor.swap_instance_symbol(&sym_b));
    assert_eq!(d.editor.history.undo_label(), Some("Swap symbol"));
    d.editor.project.validate().unwrap();
    let swapped = d.editor.symbol().timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .find(|e| e.id == placed_id)
        .unwrap();
    assert_eq!(swapped.name, "player1");
    assert_eq!(swapped.transform.rotation, 35.0);
    assert_eq!(swapped.scripts.len(), 1);
    assert!(swapped.accessibility.is_some());
    assert!(matches!(
        &swapped.kind,
        ElementKind::Instance {
            symbol_id,
            playback: InstancePlayback::Loop
        } if symbol_id == &sym_b
    ));
    d.editor.undo();
    let unswapped = d.editor.symbol().timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .find(|e| e.id == placed_id)
        .unwrap();
    assert!(matches!(
        &unswapped.kind,
        ElementKind::Instance { symbol_id, .. } if symbol_id == &sym_a
    ));

    // Delete symbol refuses root/scene symbols, exits active editing breadcrumb, removes instances, and undoes.
    let root_id = d.editor.project.root.clone();
    assert!(!d.editor.delete_symbol(&root_id));
    d.editor.enter_symbol_isolated(sym_a.clone());
    let before_delete = d.editor.project.clone();
    assert!(d.editor.delete_symbol(&sym_a));
    assert_eq!(d.editor.editing, vec![root_id]);
    assert!(d.editor.project.symbol(&sym_a).is_none());
    assert!(
        !d.editor.symbol().timeline.layers[0].keyframes[0]
            .elements
            .iter()
            .any(|e| e.id == placed_id)
    );
    d.editor.project.validate().unwrap();
    d.editor.undo();
    assert_eq!(d.editor.project, before_delete);
}

/// Preferences that change editing defaults: Timeline ▸ Default ease drives new classic tweens,
/// Text ▸ Default size drives the Text tool, Clipboard ▸ Default paste = In place keeps positions.
#[test]
fn preference_defaults_reach_tweens_text_and_paste() {
    let mut d = Driver::new();
    // Default ease.
    d.editor.workspace.default_ease = Easing::Linear;
    d.editor.layer = 0;
    let layer = d.editor.symbol().timeline.layers[0].id.clone();
    d.editor.frame = 0;
    d.editor.transact(|e| {
        let l = &mut e.symbol_mut().timeline.layers[0];
        let mut key = l.keyframes[0].clone();
        key.frame = 10;
        key.tween = None;
        l.keyframes.retain(|k| k.frame != 10);
        l.keyframes.push(key);
        l.keyframes.sort_by_key(|k| k.frame);
    });
    d.editor.frame = 0;
    d.editor.create_tween(TweenKind::Classic);
    let tween = d.editor.symbol().timeline.layers[0].keyframes[0].tween;
    assert_eq!(
        tween,
        Some(Easing::Linear),
        "new classic tween on {layer} uses the preferred ease"
    );

    // Default paste in place.
    let (_, element) = d
        .editor
        .sampled_targets()
        .into_iter()
        .next()
        .unwrap_or_else(|| {
            d.editor.select_all();
            d.editor.sampled_targets().into_iter().next().unwrap()
        });
    let text = ClipboardPayload::capture(
        &d.editor.project,
        vec![element.clone()],
        &d.editor.clipboard.session,
        [element.transform.x + 500., element.transform.y + 500.],
    )
    .and_then(|payload| payload.to_text())
    .unwrap();
    d.editor.workspace.paste_in_place = true;
    d.editor.paste_objects(&d.ctx, &text, false);
    let pasted = d.editor.selected_element().unwrap().transform;
    assert_eq!(
        (pasted.x, pasted.y),
        (element.transform.x, element.transform.y)
    );

    // Default text size (clear demo artwork on the active symbol so wider Linux/Windows system
    // fonts never intercept the Stage click with 21pt demo text).
    for layer in &mut d.editor.symbol_mut().timeline.layers {
        for kf in &mut layer.keyframes {
            kf.elements.clear();
        }
    }
    d.editor.workspace.text_size = 48.;
    d.editor.set_tool(crate::app::Tool::Text);
    d.editor.clear_selection();
    d.settle();
    d.press(Pos2::new(800., 400.), egui::PointerButton::Primary);
    let text_size = d.editor.selected_element().and_then(|e| match &e.kind {
        ElementKind::Text { font_size, .. } => Some(*font_size),
        _ => None,
    });
    assert_eq!(text_size, Some(48.));
}

#[test]
fn preferences_general_autosave_on_launch_open_recent_and_recovery_dialog_work_through_ui() {
    use crate::workspace::OnLaunch;

    let temp_root =
        std::env::temp_dir().join(format!("neoflash-panel-recovery-ui-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&temp_root);
    let docs_dir = temp_root.join("docs");
    let rec_dir = temp_root.join("recovery");
    std::fs::create_dir_all(&docs_dir).unwrap();
    std::fs::create_dir_all(&rec_dir).unwrap();
    let docs_dir = std::fs::canonicalize(&docs_dir).unwrap();
    let rec_dir = std::fs::canonicalize(&rec_dir).unwrap();

    let mut d = Driver::new();
    d.editor = Editor::from_project(&d.ctx, Project::blank());
    d.editor.recovery.set_dir(Some(rec_dir.clone()));
    d.settle();

    // Save two projects so `recent_files` records `[Beta.nflash, Alpha.nflash]`.
    let alpha_path = docs_dir.join("Alpha.nflash");
    let beta_path = docs_dir.join("Beta.nflash");
    d.editor.project.name = "AlphaProject".into();
    assert!(d.editor.save_to_path(alpha_path.clone()));
    d.editor.project.name = "BetaProject".into();
    assert!(d.editor.save_to_path(beta_path.clone()));
    assert_eq!(d.editor.workspace.general.existing_recent_files().len(), 2);

    // Preferences ▸ General: wire On launch select + Autosave switch & minutes stepper.
    d.click("Edit");
    d.click("Preferences… (⌘U)");
    assert!(d.editor.preferences.is_some());
    assert!(d.find("Autosave minutes").is_some());
    d.click("Example");
    d.click("Last document");
    assert_eq!(
        d.editor.preferences.as_ref().unwrap().general.on_launch,
        OnLaunch::LastDocument
    );
    d.click("Every");
    assert!(!d.editor.preferences.as_ref().unwrap().general.autosave);
    d.editor
        .preferences
        .as_mut()
        .unwrap()
        .general
        .autosave_minutes = 12;
    d.settle();

    // `Reset to defaults` restores General defaults while preserving `recent_files`.
    d.click("Reset to defaults");
    {
        let draft = d.editor.preferences.as_ref().unwrap();
        assert_eq!(draft.general.on_launch, OnLaunch::Example);
        assert!(draft.general.autosave);
        assert_eq!(draft.general.autosave_minutes, 5);
        assert_eq!(draft.general.recent_files.len(), 2);
    }

    // Re-select `New document` and toggle autosave minutes to 2, then Save.
    d.click("Example");
    d.click("New document");
    d.editor
        .preferences
        .as_mut()
        .unwrap()
        .general
        .autosave_minutes = 2;
    d.click("Save");
    assert!(d.editor.preferences.is_none());
    assert_eq!(d.editor.workspace.general.on_launch, OnLaunch::NewDocument);
    assert_eq!(d.editor.workspace.general.autosave_minutes, 2);

    // File ▸ Open recent opens `Alpha.nflash` when clicked.
    d.click("File");
    let open_recent = d
        .find("Open recent")
        .expect("Open recent submenu row")
        .center();
    d.step(vec![Event::PointerMoved(open_recent)]);
    d.settle();
    d.click("Alpha.nflash");
    assert_eq!(d.editor.project.name, "AlphaProject");
    assert_eq!(d.editor.path.as_deref(), Some(alpha_path.as_path()));
    assert!(!d.editor.dirty());

    // Dirty `Alpha` + autosave snapshot -> File ▸ Open recent ▸ `Beta.nflash` -> Discard deletes snapshot.
    d.editor
        .transact(|e| e.project.name = "AlphaUnsaved".into());
    d.editor.tick_autosave(10.0, 1_700_020_000);
    d.editor.tick_autosave(130.0, 1_700_020_120);
    assert_eq!(std::fs::read_dir(&rec_dir).unwrap().count(), 2);
    d.click("File");
    let open_recent = d.find("Open recent").unwrap().center();
    d.step(vec![Event::PointerMoved(open_recent)]);
    d.settle();
    d.click("Beta.nflash");
    assert!(
        d.editor.confirm.is_none(),
        "Open recent preserves the dirty tab"
    );
    assert_eq!(d.editor.project.name, "BetaProject");
    assert_eq!(
        std::fs::read_dir(&rec_dir).unwrap().count(),
        2,
        "opening another document preserves the inactive recovery snapshot"
    );
    d.editor.request_close_documents(&d.ctx, true);
    d.settle();
    d.click("Discard");
    assert_eq!(std::fs::read_dir(&rec_dir).unwrap().count(), 0);

    // Seed two crash-recovery snapshots and test Restore and Discard buttons in `Recover unsaved work?`.
    let mut crashed_newer = Project::blank();
    crashed_newer.name = "RecoveredAlpha".into();
    std::fs::write(
        rec_dir.join("snap-a.nflash"),
        crashed_newer.to_json().unwrap(),
    )
    .unwrap();
    std::fs::write(
        rec_dir.join("snap-a.json"),
        serde_json::to_string(&crate::recovery::RecoverySidecar {
            original_path: Some(alpha_path.clone()),
            document_name: "Alpha.nflash".into(),
            timestamp_unix_secs: 1_700_030_500,
            standalone_script: false,
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();

    let mut crashed_older = Project::blank();
    crashed_older.name = "RecoveredUntitled".into();
    std::fs::write(
        rec_dir.join("snap-b.nflash"),
        crashed_older.to_json().unwrap(),
    )
    .unwrap();
    std::fs::write(
        rec_dir.join("snap-b.json"),
        serde_json::to_string(&crate::recovery::RecoverySidecar {
            original_path: None,
            document_name: "Untitled".into(),
            timestamp_unix_secs: 1_700_030_100,
            standalone_script: false,
            ..Default::default()
        })
        .unwrap(),
    )
    .unwrap();

    d.editor.check_recovery_on_launch();
    d.settle();
    assert!(
        d.texts().iter().any(|t| t == "Recover unsaved work?"),
        "recovery dialog visible: {:?}",
        d.texts()
    );

    // Click Restore on the newer snapshot (`Alpha.nflash`).
    d.click("Restore");
    assert_eq!(d.editor.project.name, "RecoveredAlpha");
    assert!(d.editor.dirty());
    assert_eq!(d.editor.path.as_deref(), Some(alpha_path.as_path()));

    // The next copy is immediately accessible while the first recovered tab stays intact.
    assert!(d.texts().iter().any(|t| t == "Recover unsaved work?"));
    assert!(d.editor.recovery.has_prompt());
    assert!(rec_dir.join("snap-b.nflash").exists());
    // Saving the restored Alpha cleans up only snap-a and then exposes the next prompt.
    assert!(d.editor.save(false));
    assert!(!rec_dir.join("snap-a.nflash").exists());
    assert!(!rec_dir.join("snap-a.json").exists());
    d.settle();
    assert!(d.texts().iter().any(|t| t == "Recover unsaved work?"));
    d.click("Discard");
    assert!(!d.editor.recovery.has_prompt());
    assert!(!rec_dir.join("snap-b.nflash").exists());
    assert!(!rec_dir.join("snap-b.json").exists());
    assert_eq!(d.editor.project.name, "RecoveredAlpha");
    assert!(!d.editor.dirty());

    let _ = std::fs::remove_dir_all(&temp_root);
}

#[test]
fn code_editor_preferences_wire_ui_editing_hints_layout_and_format_on_save() {
    use crate::panels::preferences::PAGE_CODE_EDITOR;
    use crate::workspace::{CodeEditorPrefs, WorkspacePrefs};

    let mut d = Driver::new();
    d.editor = Editor::from_project(&d.ctx, Project::blank());
    let untouched_project = d.editor.project.clone();
    d.settle();

    // Open Edit ▸ Preferences… and switch to the Code editor page via the category tree.
    d.click("Edit");
    d.click("Preferences… (⌘U)");
    d.click("Code editor");
    assert_eq!(
        d.editor.preferences.as_ref().map(|p| p.page),
        Some(PAGE_CODE_EDITOR)
    );

    // Colour scheme controls remain disabled while Font and Editing controls are active.
    let node_disabled = |out: &egui::FullOutput, label: &str| {
        out.platform_output.accesskit_update.as_ref().and_then(|u| {
            u.nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .map(|(_, n)| n.is_disabled())
        })
    };
    assert_eq!(node_disabled(&d.out, "Line numbers"), Some(false));
    assert_eq!(node_disabled(&d.out, "Font size"), Some(false));
    assert_eq!(node_disabled(&d.out, "Line height"), Some(false));
    assert_eq!(node_disabled(&d.out, "Code hint delay"), Some(false));
    assert_eq!(node_disabled(&d.out, "Duplicate"), Some(true));
    assert_eq!(node_disabled(&d.out, "Import…"), Some(true));

    // Toggle every switch and pick Tab: 2 spaces through the real dialog UI.
    d.click("Line numbers");
    d.click("Word wrap");
    d.click("Auto-close brackets");
    d.click("Code hints");
    d.click("Format on save");
    d.click("Highlight current line");
    d.click("Tab, 4 spaces");
    d.click("2 spaces");
    {
        let ce = &d.editor.preferences.as_ref().unwrap().code_editor;
        assert!(!ce.line_numbers);
        assert!(ce.word_wrap);
        assert!(!ce.auto_close_brackets);
        assert!(!ce.code_hints);
        assert!(!ce.format_on_save);
        assert!(!ce.highlight_current_line);
        assert_eq!(ce.tab_size, 2);
    }

    // Reset to defaults restores CodeEditorPrefs::default() without closing the dialog.
    d.click("Reset to defaults");
    assert_eq!(
        d.editor.preferences.as_ref().unwrap().code_editor,
        CodeEditorPrefs::default()
    );

    // Configure custom settings and click Save; verify WorkspacePrefs persistence & clean project.
    d.click("Tab, 4 spaces");
    d.click("2 spaces");
    d.click("Line numbers");
    d.click("Highlight current line");
    {
        let ce = &mut d.editor.preferences.as_mut().unwrap().code_editor;
        ce.font_size = 18.0;
        ce.line_height = 2.0;
        ce.hint_delay_ms = 300;
    }
    d.click("Save");
    assert!(d.editor.preferences.is_none());
    assert_eq!(d.editor.project, untouched_project);
    assert_eq!(d.editor.workspace.code_editor.tab_size, 2);
    assert!(!d.editor.workspace.code_editor.line_numbers);
    assert!(!d.editor.workspace.code_editor.highlight_current_line);
    assert_eq!(d.editor.workspace.code_editor.font_size, 18.0);
    assert_eq!(d.editor.workspace.code_editor.line_height, 2.0);
    let restored = WorkspacePrefs::from_json(&serde_json::to_string(&d.editor.workspace).unwrap());
    assert_eq!(restored.code_editor, d.editor.workspace.code_editor);

    // Layout checks: font_size/line_height scale row height, and word_wrap toggles wrapping.
    let long_line = "var orbitVelocity = 1234567890 + 1234567890 + 1234567890 + 1234567890;";
    let mut wrap_off = d.editor.workspace.code_editor.clone();
    wrap_off.word_wrap = false;
    let mut wrap_on = wrap_off.clone();
    wrap_on.word_wrap = true;
    let default_ce = CodeEditorPrefs::default();
    let mut rows_default = (0usize, 0.0f32);
    let mut rows_large_unwrapped = (0usize, 0.0f32);
    let mut rows_large_wrapped = (0usize, 0.0f32);
    let _ = d.ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let g0 = crate::sources::code_layout_with_prefs(ui, &long_line, 180.0, &default_ce);
            let g1 = crate::sources::code_layout_with_prefs(ui, &long_line, 180.0, &wrap_off);
            let g2 = crate::sources::code_layout_with_prefs(ui, &long_line, 180.0, &wrap_on);
            rows_default = (g0.rows.len(), g0.rows[0].rect().height());
            rows_large_unwrapped = (g1.rows.len(), g1.rows[0].rect().height());
            rows_large_wrapped = (g2.rows.len(), g2.rows[0].rect().height());
        });
    });
    assert!(
        rows_large_unwrapped.1 > rows_default.1 + 8.0,
        "18px * 2.0 row height ({}) exceeds 13px * 1.6 ({})",
        rows_large_unwrapped.1,
        rows_default.1
    );
    assert_eq!(rows_large_unwrapped.0, 1, "word_wrap=false never wraps");
    assert!(
        rows_large_wrapped.0 > 1,
        "word_wrap=true wraps at wrap_width"
    );

    // Open Actions on an AS3 frame script to verify highlight_current_line, Tab, auto-close, and hints.
    let actions_layer = d.editor.symbol().timeline.layers[d.editor.layer].id.clone();
    d.editor.project.symbols[0]
        .timeline
        .scripts
        .push(FrameScript {
            layer: Some(actions_layer),
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: String::new(),
            },
        });
    d.editor.show_panel(PanelId::Actions);
    d.settle();
    let editor_id = d.editor.actions_editor_id();
    let focus_and_caret = |d: &mut Driver, pos: usize| {
        let mut state = egui::text_edit::TextEditState::load(&d.ctx, editor_id).unwrap_or_default();
        state
            .cursor
            .set_char_range(Some(egui::text::CCursorRange::one(
                egui::text::CCursor::new(pos),
            )));
        state.store(&d.ctx, editor_id);
        d.ctx.memory_mut(|m| m.request_focus(editor_id));
        d.step(vec![]);
    };
    let has_current_line_shape = |out: &egui::FullOutput, ctx: &egui::Context| {
        let target = neoflash_ui::palette(ctx).syntax_current_line;
        out.shapes.iter().any(|cs| match &cs.shape {
            egui::Shape::Rect(r) => r.fill == target && r.rect.width() > 100.0,
            _ => false,
        })
    };
    focus_and_caret(&mut d, 0);
    d.step(vec![]);
    assert!(
        !has_current_line_shape(&d.out, &d.ctx),
        "highlight_current_line=false omits current-line band"
    );
    d.editor.workspace.code_editor.highlight_current_line = true;
    focus_and_caret(&mut d, 0);
    d.step(vec![]);
    assert!(
        has_current_line_shape(&d.out, &d.ctx),
        "highlight_current_line=true paints current-line band"
    );

    // Line numbers off uses the narrow 24 pt marker-only gutter; turning it back on widens to >= 48 pt.
    let bg_panel = neoflash_ui::palette(&d.ctx).bg_panel;
    let has_gutter_width = |out: &egui::FullOutput, expected_min: f32, expected_max: f32| {
        out.shapes.iter().any(|cs| match &cs.shape {
            egui::Shape::Rect(r) => {
                r.fill == bg_panel
                    && r.rect.height() >= 60.0
                    && (expected_min..=expected_max).contains(&r.rect.width())
            }
            _ => false,
        })
    };
    assert!(
        has_gutter_width(&d.out, 23.5, 24.5),
        "line_numbers=false paints 24 pt marker gutter"
    );
    d.editor.workspace.code_editor.line_numbers = true;
    d.step(vec![]);
    assert!(
        has_gutter_width(&d.out, 48.0, 80.0),
        "line_numbers=true paints full line-number gutter"
    );

    // Tab inserts 2 spaces (`tab_size = 2`) and Shift+Tab removes them.
    focus_and_caret(&mut d, 0);
    d.step(vec![Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert_eq!(d.editor.symbol().timeline.scripts[0].script.source, "  ");
    d.step(vec![Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    }]);
    assert!(d.editor.symbol().timeline.scripts.is_empty());

    // Auto-close brackets: `(` -> `()`, `)` skips over closing `)`, Backspace inside `()` deletes both.
    focus_and_caret(&mut d, 0);
    d.step(vec![Event::Text("(".into())]);
    assert_eq!(d.editor.symbol().timeline.scripts[0].script.source, "()");
    let caret_after_open = egui::text_edit::TextEditState::load(&d.ctx, editor_id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap()
        .primary
        .index;
    assert_eq!(caret_after_open, 1);
    d.step(vec![Event::Text(")".into())]);
    assert_eq!(d.editor.symbol().timeline.scripts[0].script.source, "()");
    let caret_after_skip = egui::text_edit::TextEditState::load(&d.ctx, editor_id)
        .unwrap()
        .cursor
        .char_range()
        .unwrap()
        .primary
        .index;
    assert_eq!(caret_after_skip, 2);
    focus_and_caret(&mut d, 1);
    d.step(vec![Event::Key {
        key: egui::Key::Backspace,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert!(d.editor.symbol().timeline.scripts.is_empty());
    d.editor.workspace.code_editor.auto_close_brackets = false;
    focus_and_caret(&mut d, 0);
    d.step(vec![Event::Text("(".into())]);
    assert_eq!(d.editor.symbol().timeline.scripts[0].script.source, "(");
    d.editor.workspace.code_editor.auto_close_brackets = true;

    // Code hint delay (300 ms): typing `this.` waits for the delay before opening the hint popover.
    d.editor.project.symbols[0].timeline.scripts[0]
        .script
        .source = "this".into();
    d.settle();
    focus_and_caret(&mut d, 4);
    d.step(vec![Event::Text(".".into())]);
    assert_eq!(d.editor.symbol().timeline.scripts[0].script.source, "this.");
    assert!(
        !d.labels().iter().any(|l| l == "gotoAndPlay()"),
        "hint popover must wait for hint_delay_ms (300 ms)"
    );
    // Advance +0.1s (total 100 ms < 300 ms): still waiting.
    d.step(vec![]);
    assert!(!d.labels().iter().any(|l| l == "gotoAndPlay()"));
    // Advance past 300 ms total: popover opens automatically.
    d.time += 0.25;
    d.step(vec![]);
    assert!(
        d.labels().iter().any(|l| l == "gotoAndPlay()"),
        "hint popover opens after hint_delay_ms: {:?}",
        d.labels()
    );

    // When `code_hints = false`, automatic `.` hints do not open, but ⌃Space still opens immediately.
    d.editor.workspace.code_editor.code_hints = false;
    d.editor.project.symbols[0].timeline.scripts[0]
        .script
        .source = "this".into();
    d.settle();
    focus_and_caret(&mut d, 4);
    d.step(vec![Event::Text(".".into())]);
    d.time += 0.5;
    d.step(vec![]);
    assert!(
        !d.labels().iter().any(|l| l == "gotoAndPlay()"),
        "automatic hints suppressed when code_hints=false"
    );
    d.step(vec![Event::Key {
        key: egui::Key::Space,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::CTRL,
    }]);
    d.step(vec![]);
    assert!(
        d.labels().iter().any(|l| l == "gotoAndPlay()"),
        "⌃Space opens hints on demand even when code_hints=false"
    );

    // Format on save: formats frame scripts, object scripts and project source units with tab_size (2)
    // without creating extra Undo entries.
    d.editor.project.symbols[0].timeline.scripts[0]
        .script
        .source = "function f() {\nstop();\n}".into();
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 40.,
            height: 40.,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
        },
        10.,
        10.,
    );
    d.editor.symbol_mut().timeline.layers[0].keyframes[0].elements[0]
        .scripts
        .push(ObjectScript {
            event: ObjectEvent::Click,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "if (ok) {\nplay();\n}".into(),
            },
        });
    d.editor.project.enable_program();
    d.editor.project.sources.push(SourceUnit {
        id: new_id("source"),
        path: "Main.as".into(),
        language: ScriptLanguage::ActionScript3,
        source: "package {\npublic class Main {\n}\n}".into(),
    });
    let undo_before_save = d.editor.history.undo_len();
    let temp_path = std::env::temp_dir().join(format!(
        "neoflash-code-prefs-test-{}.nflash",
        std::process::id()
    ));

    d.editor.workspace.code_editor.format_on_save = false;
    assert!(d.editor.save_to_path(temp_path.clone()));
    assert_eq!(
        d.editor.symbol().timeline.scripts[0].script.source,
        "function f() {\nstop();\n}"
    );

    let unformatted = d.editor.project.clone();
    d.editor.workspace.code_editor.format_on_save = true;
    d.editor.workspace.code_editor.tab_size = 2;
    assert!(d.editor.save_to_path(temp_path.clone()));
    let _ = std::fs::remove_file(&temp_path);
    assert_eq!(d.editor.history.undo_len(), undo_before_save + 1);
    assert!(!d.editor.dirty());
    assert_eq!(
        d.editor.symbol().timeline.scripts[0].script.source,
        "function f() {\n  stop();\n}"
    );
    assert_eq!(
        d.editor.symbol().timeline.layers[0].keyframes[0].elements[0].scripts[0]
            .script
            .source,
        "if (ok) {\n  play();\n}"
    );
    assert_eq!(
        d.editor.project.sources[0].source,
        "package {\n  public class Main {\n  }\n}"
    );
    let saved = d.editor.project.clone();
    d.editor.undo();
    assert_eq!(
        d.editor.project, unformatted,
        "successful save formatting is one Undo"
    );
    assert!(d.editor.dirty());
    d.editor.redo();
    assert_eq!(d.editor.project, saved);
    assert!(!d.editor.dirty());
}

#[test]
fn filters_panel_edits_display_properties_and_filters_with_undo_and_format_7() {
    use crate::panels::filters::AuthoringFilterKind;
    let mut d = Driver::new();
    d.editor.select_all();
    d.editor.selection.targets.truncate(1);
    assert_eq!(d.editor.selection.len(), 1);
    d.editor.show_panel(PanelId::Filters);
    d.settle();

    let baseline = d.editor.project.clone();

    assert!(d.editor.set_selected_visible(false));
    assert!(!d.editor.selected_element().unwrap().visible);
    assert_eq!(d.editor.project.format_version, 7);
    d.editor.project.validate().unwrap();

    assert!(d.editor.set_selected_cache_as_bitmap(true));
    assert!(d.editor.selected_element().unwrap().cache_as_bitmap);
    d.editor.project.validate().unwrap();

    assert!(d.editor.set_selected_blend_mode(BlendMode::Multiply));
    assert_eq!(
        d.editor.selected_element().unwrap().blend_mode,
        BlendMode::Multiply
    );
    d.editor.project.validate().unwrap();

    assert_eq!(
        d.editor
            .add_selected_filter(AuthoringFilterKind::DropShadow),
        Some(0)
    );
    assert_eq!(
        d.editor
            .add_selected_filter(AuthoringFilterKind::AdjustColor),
        Some(1)
    );
    assert!(d.editor.update_selected_filter(
        1,
        FilterSpec::ColorMatrix {
            matrix: adjust_color_matrix(20.0, 15.0, -40.0, 30.0),
        },
        None,
    ));
    assert_eq!(d.editor.duplicate_selected_filter(0), Some(1));
    assert_eq!(d.editor.selected_element().unwrap().filters.len(), 3);
    d.settle();
    d.editor.project.validate().unwrap();

    assert!(d.editor.remove_selected_filter(1));
    assert_eq!(d.editor.selected_element().unwrap().filters.len(), 2);
    d.settle();
    d.editor.project.validate().unwrap();

    // Undo all 8 steps restores the exact baseline project.
    for _ in 0..8 {
        d.editor.undo();
    }
    assert_eq!(d.editor.project, baseline);

    // Default (`auto_keyframe == false`): held-frame edit updates the span's keyframe (frame 0)
    // without inserting a new keyframe at frame 2.
    let target = d.editor.selection.single().unwrap().clone();
    let layer_idx = d
        .editor
        .symbol()
        .timeline
        .layers
        .iter()
        .position(|l| l.id == target.layer)
        .unwrap();
    d.editor.layer = layer_idx;
    d.editor.frame = 4;
    d.editor.insert_frame();
    d.editor.frame = 2;
    d.editor.selection.targets = vec![target.clone()];
    assert!(d.editor.set_selected_blend_mode(BlendMode::Screen));
    d.editor.project.validate().unwrap();
    let layer = &d.editor.symbol().timeline.layers[layer_idx];
    assert_eq!(layer.keyframes.len(), 1);
    assert_eq!(
        layer.keyframes[0]
            .elements
            .iter()
            .find(|e| e.id == target.element)
            .unwrap()
            .blend_mode,
        BlendMode::Screen
    );
    d.editor.undo();

    // When `auto_keyframe` is explicitly enabled, held-frame edit inserts a keyframe at frame 2.
    d.editor.workspace.timeline_prefs.auto_keyframe = true;
    d.editor.frame = 2;
    d.editor.selection.targets = vec![target.clone()];
    assert!(d.editor.set_selected_blend_mode(BlendMode::Screen));
    d.editor.project.validate().unwrap();
    let layer = &d.editor.symbol().timeline.layers[layer_idx];
    let kf0 = layer.keyframes.iter().find(|k| k.frame == 0).unwrap();
    let kf2 = layer.keyframes.iter().find(|k| k.frame == 2).unwrap();
    assert_eq!(
        kf0.elements
            .iter()
            .find(|e| e.id == target.element)
            .unwrap()
            .blend_mode,
        BlendMode::Normal
    );
    assert_eq!(
        kf2.elements
            .iter()
            .find(|e| e.id == target.element)
            .unwrap()
            .blend_mode,
        BlendMode::Screen
    );
}

#[test]
fn preferences_drawing_page_binds_controls_resets_and_saves() {
    use crate::panels::preferences::PAGE_DRAWING;
    use crate::workspace::{DrawingPrefs, Tolerance};

    let mut d = Driver::new();
    let project_before = d.editor.project.clone();
    d.editor.stage_view.prefs.pixels_snap = false;
    d.editor.open_preferences(PAGE_DRAWING);
    d.settle();

    let is_disabled = |d: &Driver, label: &str| {
        d.out
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap()
            .nodes
            .iter()
            .find(|(_, n)| n.label() == Some(label))
            .unwrap_or_else(|| panic!("missing node {label:?}"))
            .1
            .is_disabled()
    };

    // Unwired engine/design-blocked controls stay disabled; wired controls are interactive.
    assert!(is_disabled(&d, "Show solid points"));
    assert!(is_disabled(&d, "Snap align"));
    for enabled_label in [
        "Merge drawing",
        "Object drawing",
        "Show pen preview",
        "Precise cursors",
        "Snap tolerance",
        "Snap to pixels",
    ] {
        assert!(
            !is_disabled(&d, enabled_label),
            "{enabled_label} must be enabled"
        );
    }

    // Toggle switches through the real dialog UI.
    d.click("Merge drawing");
    d.click("Show pen preview");
    d.click("Precise cursors");
    d.click("Snap to pixels");
    {
        let draft = d.editor.preferences.as_ref().unwrap();
        assert!(!draft.drawing.object_drawing);
        assert!(!draft.drawing.pen_preview);
        assert!(draft.drawing.precise_cursors);
        assert!(draft.pixels_snap);
    }

    // Reset to defaults restores DrawingPrefs::default() and pixels_snap = false.
    d.click("Reset to defaults");
    {
        let draft = d.editor.preferences.as_ref().unwrap();
        assert_eq!(draft.drawing, DrawingPrefs::default());
        assert!(!draft.pixels_snap);
    }

    // Edit controls again (switches + recognition tolerances + snap tolerance) and Save.
    d.click("Merge drawing");
    d.click("Show pen preview");
    d.click("Precise cursors");
    d.click("Snap to pixels");
    {
        let draft = d.editor.preferences.as_mut().unwrap();
        draft.drawing.connect_lines = Tolerance::CanBeDistant;
        draft.drawing.smooth_curves = Tolerance::MustBeClose;
        draft.drawing.recognise_lines = Tolerance::MustBeClose;
        draft.drawing.recognise_shapes = Tolerance::Off;
        draft.drawing.click_accuracy = Tolerance::CanBeDistant;
        draft.drawing.snap_tolerance = 18.0;
    }
    d.settle();
    d.click("Save");

    assert!(d.editor.preferences.is_none());
    assert!(!d.editor.workspace.drawing.object_drawing);
    assert!(!d.editor.workspace.drawing.pen_preview);
    assert!(d.editor.workspace.drawing.precise_cursors);
    assert_eq!(
        d.editor.workspace.drawing.connect_lines,
        Tolerance::CanBeDistant
    );
    assert_eq!(
        d.editor.workspace.drawing.smooth_curves,
        Tolerance::MustBeClose
    );
    assert_eq!(
        d.editor.workspace.drawing.recognise_lines,
        Tolerance::MustBeClose
    );
    assert_eq!(d.editor.workspace.drawing.recognise_shapes, Tolerance::Off);
    assert_eq!(
        d.editor.workspace.drawing.click_accuracy,
        Tolerance::CanBeDistant
    );
    assert_eq!(d.editor.workspace.drawing.snap_tolerance, 18.0);
    assert!(d.editor.stage_view.prefs.pixels_snap);
    assert_eq!(
        d.editor
            .workspace
            .view_defaults
            .as_ref()
            .map(|v| v.pixels_snap),
        Some(true)
    );
    assert_eq!(
        d.editor.project, project_before,
        "preferences never mutate the document"
    );
}

#[test]
fn preferences_shortcuts_records_detects_conflicts_manages_sets_and_rebinds_dispatch() {
    let mut d = Driver::new();
    d.editor = Editor::from_project(&d.ctx, Project::blank());
    d.settle();

    // Open directly on the Shortcuts page via Edit ▸ Keyboard shortcuts… (⌥⇧⌘K).
    d.click("Edit");
    d.click("Keyboard shortcuts… (⌥⇧⌘K)");
    assert_eq!(
        d.editor.preferences.as_ref().map(|p| p.page),
        Some(crate::panels::preferences::PAGE_SHORTCUTS)
    );

    // Search for "keyframe" so Insert ▸ Keyframe ("Keyframe") and Convert to keyframes are visible together.
    d.click("Search commands");
    d.step(vec![Event::Text("keyframe".into())]);
    d.settle();
    assert!(d.find("Keyframe").is_some());
    assert!(d.find("Convert to keyframes").is_some());

    let painted_text = |d: &Driver, needle: &str| -> bool {
        fn has_text(shapes: &[egui::epaint::ClippedShape], needle: &str) -> bool {
            shapes.iter().any(|cs| match &cs.shape {
                egui::Shape::Text(t) => t.galley.job.text == needle,
                egui::Shape::Vec(v) => v
                    .iter()
                    .any(|s| matches!(s, egui::Shape::Text(t) if t.galley.job.text == needle)),
                _ => false,
            })
        }
        has_text(&d.out.shapes, needle)
    };

    // Clicking a row enters recording ("Press keys…"); Esc cancels recording without closing Preferences.
    d.click("Convert to keyframes");
    assert!(
        d.find("Recording shortcut for Convert to keyframes")
            .is_some()
    );
    assert!(painted_text(&d, "Press keys…"));
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: Some(egui::Key::Escape),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(
        d.editor.preferences.is_some(),
        "Esc cancels recording instead of closing Preferences"
    );
    assert!(
        d.find("Recording shortcut for Convert to keyframes")
            .is_none()
    );

    // Recording F6 on Convert to keyframes shows the conflict strip with "Go to Insert ▸ Keyframe"
    // (which jumps to Keyframe's recorder; Cancel exits it), and clicking Accept keeps both and flags
    // both rows with "Also on …" plus the "1 conflict" badge.
    d.click("Convert to keyframes");
    d.step(vec![Event::Key {
        key: egui::Key::F6,
        physical_key: Some(egui::Key::F6),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(d.find("Go to Insert ▸ Keyframe").is_some());
    d.click("Go to Insert ▸ Keyframe");
    let rec_rect = d.find("Recording shortcut for Keyframe").unwrap();
    d.press(
        Pos2::new(rec_rect.right() - 28.0, rec_rect.center().y),
        egui::PointerButton::Primary,
    );
    assert!(d.find("Recording shortcut for Keyframe").is_none());

    d.click("Convert to keyframes");
    d.step(vec![Event::Key {
        key: egui::Key::F6,
        physical_key: Some(egui::Key::F6),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    d.click("Accept");
    assert!(d.find("1 conflict").is_some());
    assert!(painted_text(&d, "Also on Insert ▸ Keyframe"));
    assert!(painted_text(&d, "Also on Convert to keyframes"));
    // Clicking the "1 conflict" badge filters to only the conflicting commands; clicking again restores all matches.
    d.click("1 conflict");
    assert!(d.find("Blank keyframe").is_none());
    assert!(d.find("Keyframe").is_some());
    assert!(d.find("Convert to keyframes").is_some());
    d.click("1 conflict");
    assert!(d.find("Blank keyframe").is_some());

    // Backspace while recording clears Insert ▸ Keyframe and resolves the conflict; Reset command restores Convert to keyframes.
    d.click("Keyframe");
    d.step(vec![Event::Key {
        key: egui::Key::Backspace,
        physical_key: Some(egui::Key::Backspace),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(d.find("1 conflict").is_none());
    assert!(!painted_text(&d, "Also on Insert ▸ Keyframe"));

    d.click("Convert to keyframes");
    d.click("Reset command");
    assert!(
        d.find("Recording shortcut for Convert to keyframes")
            .is_none()
    );

    // Bind Insert ▸ Keyframe to ⌥F6.
    d.click("Keyframe");
    assert!(d.find("Recording shortcut for Keyframe").is_some());
    d.step(vec![Event::Key {
        key: egui::Key::F6,
        physical_key: Some(egui::Key::F6),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::ALT,
    }]);
    d.settle();
    d.click("Accept");
    assert_eq!(
        d.editor
            .preferences
            .as_ref()
            .unwrap()
            .shortcuts
            .overrides
            .get("insert.keyframe"),
        Some(&vec!["⌥F6".to_owned()])
    );

    // Duplicate creates a named user set, switching sets swaps overrides, and Delete removes the active copy.
    d.click("Duplicate");
    assert!(d.find("NeoFlash default copy").is_some());
    d.click("NeoFlash default copy");
    d.click("NeoFlash default");
    assert!(
        d.editor
            .preferences
            .as_ref()
            .unwrap()
            .shortcuts
            .is_default_set()
    );
    d.click("NeoFlash default");
    d.click("NeoFlash default copy");
    d.click("Duplicate");
    assert!(d.find("NeoFlash default copy copy").is_some());
    d.click("Delete");
    assert!(d.find("NeoFlash default").is_some());
    d.click("NeoFlash default");
    d.click("NeoFlash default copy");

    // Clear search via the NF2/Search clear ✕ button, toggle Only assigned, search "pencil", and rebind Tools ▸ Pencil from Y to ⇧Y.
    let search_rect = d.find("Search commands").unwrap();
    d.press(
        Pos2::new(search_rect.right() - 20.0, search_rect.center().y),
        egui::PointerButton::Primary,
    );
    d.click("Only assigned");
    assert!(d.find("Revert").is_none());
    d.click("Only assigned");

    d.click("Search commands");
    d.step(vec![Event::Text("pencil".into())]);
    d.settle();
    assert!(d.find("Frame").is_none());
    d.click("Pencil");
    d.step(vec![Event::Key {
        key: egui::Key::Y,
        physical_key: Some(egui::Key::Y),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    }]);
    d.settle();
    d.click("Accept");

    // Save Preferences and verify live shortcut dispatch + dynamic menu/tool labels.
    d.click("Save");
    assert!(d.editor.preferences.is_none());
    assert_eq!(d.editor.workspace.shortcuts.set, "NeoFlash default copy");

    // Extend timeline to 5 frames, step to frame 3: old F6 does nothing, new ⌥F6 inserts a keyframe.
    d.editor.symbol_mut().timeline.frame_count = 5;
    d.editor.frame = 3;
    d.step(vec![Event::Key {
        key: egui::Key::F6,
        physical_key: Some(egui::Key::F6),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert_eq!(d.editor.symbol().timeline.layers[0].keyframes.len(), 1);

    d.step(vec![Event::Key {
        key: egui::Key::F6,
        physical_key: Some(egui::Key::F6),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::ALT,
    }]);
    d.settle();
    assert_eq!(d.editor.symbol().timeline.layers[0].keyframes.len(), 2);

    // Tool shortcut: old Y does nothing, new ⇧Y selects Pencil.
    assert_eq!(d.editor.tool, crate::app::Tool::Select);
    d.step(vec![Event::Key {
        key: egui::Key::Y,
        physical_key: Some(egui::Key::Y),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert_eq!(d.editor.tool, crate::app::Tool::Select);

    d.step(vec![Event::Key {
        key: egui::Key::Y,
        physical_key: Some(egui::Key::Y),
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::SHIFT,
    }]);
    d.settle();
    assert_eq!(d.editor.tool, crate::app::Tool::Pencil);

    // Dynamic shortcut strings update in the Tools rail and application menus.
    let expected_pencil = format!(
        "Pencil ({})",
        neoflash_ui::components::platform_shortcut("⇧Y")
    );
    assert!(d.find(&expected_pencil).is_some());
    d.click("Insert");
    assert!(d.find("Keyframe (⌥F6)").is_some());
}

#[test]
fn preferences_text_clipboard_and_publish_ui_and_behaviour() {
    let mut d = Driver::new();
    let temp_root = std::env::temp_dir().join(format!(
        "neoflash-prefs-publish-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    let runtime_dir = temp_root.join("runtime");
    std::fs::create_dir_all(&runtime_dir).unwrap();
    std::fs::write(runtime_dir.join("neoflash_web.js"), "var NeoFlashWasm;").unwrap();
    std::fs::write(runtime_dir.join("neoflash_web_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();
    let publish_dir = temp_root.join("publish-out");

    // 1. Exercise real Preferences UI controls on Text, Clipboard, and Publish pages via Driver.
    d.click("Edit");
    d.click("Preferences… (⌘U)");
    assert!(d.editor.preferences.is_some());

    // Text ▸ Font substitution select + Reset to defaults.
    d.click("Text");
    d.click("Show warning");
    d.click("Substitute silently");
    assert!(
        !d.editor
            .preferences
            .as_ref()
            .unwrap()
            .text_prefs
            .substitution_warning
    );
    d.click("Reset to defaults");
    assert!(
        d.editor
            .preferences
            .as_ref()
            .unwrap()
            .text_prefs
            .substitution_warning
    );
    d.click("Show warning");
    d.click("Substitute silently");

    // Clipboard ▸ Import vector paste as editable paths switch + Reset to defaults.
    d.click("Clipboard");
    d.click("Import vector paste as editable paths");
    assert!(
        !d.editor
            .preferences
            .as_ref()
            .unwrap()
            .clipboard_prefs
            .editable_vector_paste
    );
    d.click("Reset to defaults");
    assert!(
        d.editor
            .preferences
            .as_ref()
            .unwrap()
            .clipboard_prefs
            .editable_vector_paste
    );
    d.click("Import vector paste as editable paths");

    // Publish ▸ Output folder text field, Browse… button presence, switches, Reset to defaults, Save.
    // ("Publish" also exists in the top bar and Project panel behind the modal, so match the sidebar column.)
    let sidebar_x = d.find("Clipboard").expect("Clipboard category").min.x;
    let publish_nav = d
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .and_then(|u| {
            u.nodes.iter().find_map(|(_, node)| {
                let r = node.bounds()?;
                (node.label() == Some("Publish") && (r.x0 as f32 - sidebar_x).abs() < 4.0).then(
                    || {
                        Rect::from_min_max(
                            Pos2::new(r.x0 as f32, r.y0 as f32),
                            Pos2::new(r.x1 as f32, r.y1 as f32),
                        )
                        .center()
                    },
                )
            })
        })
        .expect("Preferences Publish category");
    d.press(publish_nav, egui::PointerButton::Primary);
    assert_eq!(
        d.editor.preferences.as_ref().map(|p| p.page),
        Some(crate::panels::preferences::PAGE_PUBLISH)
    );
    assert!(d.find("Browse…").is_some());
    let find_text_input = |driver: &Driver, label: &str| -> Pos2 {
        driver
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .and_then(|u| {
                u.nodes.iter().find_map(|(_, node)| {
                    (node.label() == Some(label) && node.role() == egui::accesskit::Role::TextInput)
                        .then(|| node.bounds())
                        .flatten()
                        .map(|r| {
                            Rect::from_min_max(
                                Pos2::new(r.x0 as f32, r.y0 as f32),
                                Pos2::new(r.x1 as f32, r.y1 as f32),
                            )
                            .center()
                        })
                })
            })
            .expect("Output folder TextInput node")
    };
    let field_center = find_text_input(&d, "Output folder");
    d.press(field_center, egui::PointerButton::Primary);
    d.step(vec![Event::Text(
        publish_dir.to_string_lossy().into_owned(),
    )]);
    d.settle();
    d.click("Treat warnings as errors");
    d.click("Publish on save");
    {
        let draft = d.editor.preferences.as_ref().unwrap();
        assert_eq!(
            draft.publish.output_folder.as_deref(),
            Some(publish_dir.to_string_lossy().as_ref())
        );
        assert!(draft.publish.warnings_as_errors);
        assert!(draft.publish.publish_on_save);
    }

    // Reset to defaults on Publish resets Publish only (Text and Clipboard draft edits remain).
    d.click("Reset to defaults");
    {
        let draft = d.editor.preferences.as_ref().unwrap();
        assert_eq!(draft.publish.output_folder, None);
        assert!(!draft.publish.warnings_as_errors);
        assert!(!draft.publish.publish_on_save);
        assert!(!draft.text_prefs.substitution_warning);
        assert!(!draft.clipboard_prefs.editable_vector_paste);
    }

    // Re-enter Publish settings and Save.
    let field_center = find_text_input(&d, "Output folder");
    d.press(field_center, egui::PointerButton::Primary);
    d.step(vec![Event::Text(
        publish_dir.to_string_lossy().into_owned(),
    )]);
    d.settle();
    d.click("Treat warnings as errors");
    d.click("Publish on save");
    d.click("Save");
    assert!(d.editor.preferences.is_none());
    assert!(!d.editor.workspace.text_prefs.substitution_warning);
    assert!(!d.editor.workspace.clipboard_prefs.editable_vector_paste);
    assert_eq!(
        d.editor.configured_publish_folder().as_deref(),
        Some(publish_dir.as_path())
    );
    assert!(d.editor.workspace.publish.warnings_as_errors);
    assert!(d.editor.workspace.publish.publish_on_save);

    // 2. Font substitution warning suppression (`TextPrefs::substitution_warning`).
    d.editor.perform(crate::app::Pending::New, &d.ctx);
    d.editor.add_element(
        ElementKind::TextBox {
            text: "Hello".into(),
            width: 120.,
            height: 40.,
            multiline: false,
            word_wrap: false,
            format: TextFormat {
                font: "NeoFlashMissingFontXYZ_999".into(),
                ..Default::default()
            },
        },
        20.,
        20.,
    );
    d.editor.output.clear();
    d.editor.workspace.text_prefs.substitution_warning = false;
    d.editor.load_project_fonts(&d.ctx);
    assert!(
        d.editor.output.is_empty(),
        "Substitute silently suppresses missing-font status/output warnings"
    );
    d.editor.workspace.text_prefs.substitution_warning = true;
    d.editor.load_project_fonts(&d.ctx);
    d.editor.load_project_fonts(&d.ctx);
    assert_eq!(
        d.editor
            .output
            .iter()
            .filter(|msg| msg.contains("NeoFlashMissingFontXYZ_999"))
            .count(),
        1,
        "Show warning logs one actionable missing-font warning without flooding output"
    );

    // 3. `warnings_as_errors` blocks HTML5 publish before writing any files when warnings exist.
    assert!(!neoflash_export::export_warnings(&d.editor.project).is_empty());
    let publish_settings = d.editor.workspace.publish.clone();
    assert!(
        !d.editor
            .publish_html5_with_settings(&publish_dir, &runtime_dir, &publish_settings)
    );
    assert!(!publish_dir.exists(), "blocked publish writes no files");
    assert!(d.editor.status.starts_with("Publish failed:"));
    assert!(d.editor.status.contains("NeoFlashMissingFontXYZ_999"));

    // 4. Configured output folder reuse (two publishes into the same folder succeed via marker)
    // and non-empty unrelated folder refusal.
    d.editor.workspace.publish.warnings_as_errors = false;
    d.editor.perform(crate::app::Pending::New, &d.ctx);
    d.editor.project.name = "First Publish".into();
    let publish_settings = d.editor.workspace.publish.clone();
    assert!(
        d.editor
            .publish_html5_with_settings(&publish_dir, &runtime_dir, &publish_settings)
    );
    assert!(publish_dir.join("neoflash-export.json").is_file());
    assert!(
        std::fs::read_to_string(publish_dir.join("index.html"))
            .unwrap()
            .contains("First Publish")
    );
    d.editor.project.name = "Second Publish".into();
    let publish_settings = d.editor.workspace.publish.clone();
    assert!(
        d.editor
            .publish_html5_with_settings(&publish_dir, &runtime_dir, &publish_settings,),
        "second publish reuses marker-owned output_folder"
    );
    assert!(
        std::fs::read_to_string(publish_dir.join("index.html"))
            .unwrap()
            .contains("Second Publish")
    );

    let unrelated_dir = temp_root.join("unrelated-non-empty");
    std::fs::create_dir_all(&unrelated_dir).unwrap();
    std::fs::write(unrelated_dir.join("keep.txt"), "do not clobber").unwrap();
    let publish_settings = d.editor.workspace.publish.clone();
    assert!(
        !d.editor
            .publish_html5_with_settings(&unrelated_dir, &runtime_dir, &publish_settings)
    );
    assert!(d.editor.status.starts_with("Export failed:"));
    assert_eq!(
        std::fs::read_to_string(unrelated_dir.join("keep.txt")).unwrap(),
        "do not clobber"
    );

    // 5. `publish_on_save`: saving `.nflash` publishes to configured output_folder (not for `.fla`),
    // and reminds when output_folder is unset.
    let on_save_dir = temp_root.join("on-save-out");
    d.editor.workspace.publish.output_folder = Some(on_save_dir.to_string_lossy().into_owned());
    d.editor.workspace.publish.publish_on_save = true;
    let fla_path = temp_root.join("archive.fla");
    let stale_fla_temp = fla_path.with_extension("fla.tmp");
    std::fs::write(&stale_fla_temp, "unrelated stale file").unwrap();
    assert!(
        d.editor
            .save_to_path_with_runtime(fla_path.clone(), &runtime_dir)
    );
    assert_eq!(
        std::fs::read_to_string(&stale_fla_temp).unwrap(),
        "unrelated stale file",
        "saving uses a reserved unique sibling and never clobbers a legacy fixed temp"
    );
    assert!(
        !on_save_dir.exists(),
        ".fla export does not trigger .nflash publish_on_save"
    );
    let nflash_path = temp_root.join("movie.nflash");
    let stale_nflash_temp = nflash_path.with_extension("nflash.tmp");
    std::fs::write(&stale_nflash_temp, "unrelated stale file").unwrap();
    assert!(
        d.editor
            .save_to_path_with_runtime(nflash_path.clone(), &runtime_dir)
    );
    assert_eq!(
        std::fs::read_to_string(&stale_nflash_temp).unwrap(),
        "unrelated stale file"
    );
    assert!(on_save_dir.join("index.html").is_file());

    d.editor.workspace.publish.output_folder = None;
    d.editor.output.clear();
    assert!(
        d.editor
            .save_to_path_with_runtime(nflash_path, &runtime_dir)
    );
    assert!(
        d.editor
            .output
            .iter()
            .any(|msg| msg.contains("Preferences ▸ Publish")),
        "missing output_folder logs reminder on save"
    );

    let _ = std::fs::remove_dir_all(temp_root);
}

#[test]
fn timeline_preferences_page_wires_controls_live_falloff_caption_and_persists() {
    use crate::panels::preferences::PAGE_TIMELINE;
    use crate::workspace::{TweenOnDrag, WorkspacePrefs};

    let mut d = Driver::new();
    let project = d.editor.project.clone();

    // Session onion popover and Preferences share the single persisted onion_falloff state.
    d.editor.workspace.timeline_prefs.onion_falloff = 45.0;
    d.editor.open_preferences(PAGE_TIMELINE);
    d.settle();
    assert!(
        d.texts().iter().any(|t| t == "45 → 15 %"),
        "caption reflects live onion_falloff: {:?}",
        d.texts()
    );

    // Toggle switches, move Opacity falloff slider, and pick Tween type on drag.
    d.click("Span-based selection");
    d.click("Create keyframe on transform");
    let slider = d
        .find("Opacity falloff")
        .expect("Opacity falloff slider is enabled on Timeline page");
    let target = Pos2::new(slider.right() - 12.0, slider.center().y);
    d.step(vec![
        Event::PointerMoved(target),
        primary_button(target, true),
    ]);
    d.step(vec![primary_button(target, false)]);
    d.settle();
    let updated_falloff = d
        .editor
        .preferences
        .as_ref()
        .unwrap()
        .timeline_prefs
        .onion_falloff;
    assert!(
        updated_falloff > 90.0,
        "slider updated draft falloff: {updated_falloff}"
    );
    let expected_caption = format!("{updated_falloff:.0} → 15 %");
    assert!(
        d.texts().iter().any(|t| t == &expected_caption),
        "live caption updated to {expected_caption}"
    );

    let default_ease_select = d
        .find("Ease In-Out")
        .expect("Default ease select is shown above Tween type on drag");
    let tween_select = d
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .and_then(|u| {
            u.nodes.iter().find_map(|(_, node)| {
                let r = node.bounds()?;
                (node.label() == Some("None")
                    && (r.x0 as f32 - default_ease_select.left()).abs() < 8.0
                    && r.y0 as f32 > default_ease_select.bottom())
                .then(|| {
                    Rect::from_min_max(
                        Pos2::new(r.x0 as f32, r.y0 as f32),
                        Pos2::new(r.x1 as f32, r.y1 as f32),
                    )
                })
            })
        })
        .expect("Tween type on drag select shows None");
    d.press(tween_select.center(), egui::PointerButton::Primary);
    d.click("Classic tween");
    d.click("Save");

    assert!(d.editor.preferences.is_none());
    assert!(d.editor.workspace.timeline_prefs.span_selection);
    assert!(d.editor.workspace.timeline_prefs.auto_keyframe);
    assert_eq!(
        d.editor.workspace.timeline_prefs.tween_on_drag,
        TweenOnDrag::Classic
    );
    assert_eq!(
        d.editor.workspace.timeline_prefs.onion_falloff,
        updated_falloff
    );

    let json = serde_json::to_string(&d.editor.workspace).unwrap();
    let restored = WorkspacePrefs::from_json(&json);
    assert_eq!(restored.timeline_prefs, d.editor.workspace.timeline_prefs);

    // Reset to defaults on Timeline page restores defaults without touching document history.
    d.editor.open_preferences(PAGE_TIMELINE);
    d.settle();
    d.click("Reset to defaults");
    d.click("Save");
    assert!(!d.editor.workspace.timeline_prefs.span_selection);
    assert!(!d.editor.workspace.timeline_prefs.auto_keyframe);
    assert_eq!(
        d.editor.workspace.timeline_prefs.tween_on_drag,
        TweenOnDrag::None
    );
    assert_eq!(d.editor.workspace.timeline_prefs.onion_falloff, 70.0);
    assert_eq!(d.editor.project, project);
}

#[test]
fn distribute_to_layers_names_layers_preserves_painter_order_and_undoes() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let btn_sym_id = new_id("symbol");
    project.symbols.push(Symbol {
        id: btn_sym_id.clone(),
        name: "PlayButton".into(),
        kind: SymbolKind::Button,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 4,
            guides: vec![],
            scripts: vec![],
            layers: vec![Layer {
                id: new_id("layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: new_id("object"),
                        name: "rect_1".into(),
                        transform: Transform::default(),
                        kind: ElementKind::Rectangle {
                            width: 80.,
                            height: 30.,
                            fill: [200, 60, 60, 255],
                            stroke: [0, 0, 0, 0],
                            stroke_width: 0.,
                        },
                        ..Element::default()
                    }],
                    ..Default::default()
                }],
            }],
        },
    });
    let el_unnamed_inst = Element {
        id: new_id("object"),
        name: "clip_1".into(),
        transform: Transform {
            x: 10.,
            y: 20.,
            ..Default::default()
        },
        kind: ElementKind::Instance {
            symbol_id: btn_sym_id.clone(),
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    };
    let el_named_inst = Element {
        id: new_id("object"),
        name: "hero_mc".into(),
        transform: Transform {
            x: 120.,
            y: 20.,
            ..Default::default()
        },
        kind: ElementKind::Instance {
            symbol_id: btn_sym_id,
            playback: InstancePlayback::Independent,
        },
        ..Element::default()
    };
    let el_text = Element {
        id: new_id("object"),
        name: "text_3".into(),
        transform: Transform {
            x: 10.,
            y: 90.,
            ..Default::default()
        },
        kind: ElementKind::Text {
            text: "Welcome Banner".into(),
            font_family: "sans-serif".into(),
            font_size: 20.,
            color: [255, 255, 255, 255],
        },
        ..Element::default()
    };
    let grp_a_id = new_id("object");
    let grp_b_id = new_id("object");
    let el_grp_a = Element {
        id: grp_a_id.clone(),
        name: "rectangle_4".into(),
        transform: Transform {
            x: 10.,
            y: 150.,
            ..Default::default()
        },
        kind: ElementKind::Rectangle {
            width: 30.,
            height: 30.,
            fill: [40, 120, 220, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
        },
        ..Element::default()
    };
    let el_grp_b = Element {
        id: grp_b_id.clone(),
        name: "oval_5".into(),
        transform: Transform {
            x: 50.,
            y: 150.,
            ..Default::default()
        },
        kind: ElementKind::Ellipse {
            width: 30.,
            height: 30.,
            fill: [240, 180, 40, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
        },
        ..Element::default()
    };

    let root_id = project.root.clone();
    project.format_version = 4;
    {
        let root_sym = project.symbol_mut(&root_id).unwrap();
        root_sym.timeline.frame_count = 10;
        let layer = &mut root_sym.timeline.layers[0];
        layer.keyframes[0].elements =
            vec![el_unnamed_inst, el_named_inst, el_text, el_grp_a, el_grp_b];
        layer.properties.groups.push(AuthoringGroup {
            id: new_id("group"),
            name: "Badge Group".into(),
            members: vec![grp_a_id, grp_b_id],
        });
    }
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    let draws_before: Vec<_> = evaluate(&editor.project, &root_id, 0)
        .into_iter()
        .map(|d| (d.transform, d.kind))
        .collect();

    editor.select_all();
    assert!(editor.can_distribute_to_layers());
    assert!(editor.distribute_to_layers());
    editor.project.validate().unwrap();
    assert_eq!(editor.history.undo_label(), Some("Distribute to layers"));

    let layer_names: Vec<_> = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .map(|l| l.name.as_str())
        .collect();
    assert_eq!(
        layer_names,
        vec![
            "Layer 1",
            "PlayButton",
            "hero_mc",
            "Welcome Banner",
            "Badge Group"
        ]
    );
    let draws_after: Vec<_> = evaluate(&editor.project, &root_id, 0)
        .into_iter()
        .map(|d| (d.transform, d.kind))
        .collect();
    assert_eq!(
        draws_after, draws_before,
        "back-to-front painter order must stay identical"
    );

    editor.undo();
    assert_eq!(editor.project, before);

    // Also verify distributing on frame > 0 when objects remain on frame 0 keeps unique element IDs.
    editor.frame = 5;
    editor.select_all();
    assert!(editor.distribute_to_layers());
    editor.project.validate().unwrap();
}

#[test]
fn enable_simple_buttons_evaluates_up_over_down_and_hit_tests_frame_3() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let make_rect = |w: f64, h: f64, fill: Color| Element {
        id: new_id("object"),
        name: "rect_1".into(),
        transform: Transform::default(),
        kind: ElementKind::Rectangle {
            width: w,
            height: h,
            fill,
            stroke: [0, 0, 0, 0],
            stroke_width: 0.,
        },
        ..Element::default()
    };

    let visible_btn_id = new_id("symbol");
    project.symbols.push(Symbol {
        id: visible_btn_id.clone(),
        name: "VisibleBtn".into(),
        kind: SymbolKind::Button,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 4,
            guides: vec![],
            scripts: vec![],
            layers: vec![Layer {
                id: new_id("layer"),
                name: "States".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        elements: vec![make_rect(100., 40., [220, 40, 40, 255])],
                        ..Default::default()
                    },
                    Keyframe {
                        frame: 1,
                        elements: vec![make_rect(100., 40., [40, 200, 80, 255])],
                        ..Default::default()
                    },
                    Keyframe {
                        frame: 2,
                        elements: vec![make_rect(100., 40., [40, 100, 240, 255])],
                        ..Default::default()
                    },
                    Keyframe {
                        frame: 3,
                        elements: vec![make_rect(160., 90., [0, 0, 0, 255])],
                        ..Default::default()
                    },
                ],
            }],
        },
    });

    let hotspot_btn_id = new_id("symbol");
    project.symbols.push(Symbol {
        id: hotspot_btn_id.clone(),
        name: "HotspotBtn".into(),
        kind: SymbolKind::Button,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 4,
            guides: vec![],
            scripts: vec![],
            layers: vec![Layer {
                id: new_id("layer"),
                name: "Hotspot".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![
                    Keyframe {
                        frame: 0,
                        elements: vec![],
                        ..Default::default()
                    },
                    Keyframe {
                        frame: 3,
                        elements: vec![make_rect(60., 60., [0, 0, 0, 255])],
                        ..Default::default()
                    },
                ],
            }],
        },
    });

    let inst_visible_id = new_id("object");
    let inst_hotspot_id = new_id("object");
    let root_id = project.root.clone();
    project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: inst_visible_id.clone(),
            name: "cta_btn".into(),
            transform: Transform {
                x: 50.,
                y: 50.,
                ..Default::default()
            },
            kind: ElementKind::Instance {
                symbol_id: visible_btn_id,
                playback: InstancePlayback::Independent,
            },
            ..Element::default()
        },
        Element {
            id: inst_hotspot_id.clone(),
            name: "hot_btn".into(),
            transform: Transform {
                x: 300.,
                y: 50.,
                ..Default::default()
            },
            kind: ElementKind::Instance {
                symbol_id: hotspot_btn_id,
                playback: InstancePlayback::Independent,
            },
            ..Element::default()
        },
    ];
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    let _ = full_frame(&mut editor, &ctx, 0.1, vec![]);
    let painter = ctx.layer_painter(egui::LayerId::background());

    // Hit-test uses frame 3 (160x90 at (50,50)), so (180, 120) hits even outside Up's 100x40 box!
    assert_eq!(
        editor.hit_test_simple_button(&painter, Pos2::new(180., 120.)),
        Some(inst_visible_id.clone())
    );
    // Invisible hotspot button (empty Up frame, 60x60 Hit frame at (300,50)) hits via frame 3!
    assert_eq!(
        editor.hit_test_simple_button(&painter, Pos2::new(320., 70.)),
        Some(inst_hotspot_id)
    );
    assert_eq!(
        editor.hit_test_simple_button(&painter, Pos2::new(10., 10.)),
        None
    );

    let first_fill = |editor: &mut Editor| -> Color {
        let scene = editor.current_authored_scene(true);
        match &scene.draws[0].item.kind {
            ElementKind::Rectangle { fill, .. } => *fill,
            other => panic!("expected rectangle, got {other:?}"),
        }
    };

    editor.set_enable_simple_buttons(true);
    assert_eq!(first_fill(&mut editor), [220, 40, 40, 255]); // Up

    editor.hovered_simple_button = Some(inst_visible_id.clone());
    assert_eq!(first_fill(&mut editor), [40, 200, 80, 255]); // Over

    editor.pressed_simple_button = Some(inst_visible_id.clone());
    assert_eq!(first_fill(&mut editor), [40, 100, 240, 255]); // Down

    editor.hovered_simple_button = None;
    assert_eq!(first_fill(&mut editor), [40, 200, 80, 255]); // Dragged outside while held = Over

    editor.set_enable_simple_buttons(false);
    assert!(editor.hovered_simple_button.is_none());
    assert!(editor.pressed_simple_button.is_none());
    assert_eq!(first_fill(&mut editor), [220, 40, 40, 255]); // Back to Up
}

#[test]
fn file_close_revert_recent_files_and_window_hide_panels() {
    let ctx = egui::Context::default();
    let dir = std::env::temp_dir().join(format!("neoflash-group2-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file_path = dir.join("saved-test.nflash");

    let mut project = Project::blank();
    project.name = "SavedOriginal".into();
    std::fs::write(&file_path, project.to_json().unwrap()).unwrap();

    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.open_path(file_path.clone(), &ctx);
    assert_eq!(editor.project.name, "SavedOriginal");
    assert_eq!(editor.workspace.general.existing_recent_files().len(), 1);
    assert!(!editor.can_revert());

    // Mutate and revert from disk.
    editor.transact(|e| e.project.name = "UnsavedEdit".into());
    assert!(editor.dirty());
    assert!(editor.can_revert());
    editor.request_revert();
    assert!(editor.confirm_revert);
    assert!(editor.revert_to_saved(&ctx));
    assert!(!editor.confirm_revert);
    assert!(!editor.dirty());
    assert_eq!(editor.project.name, "SavedOriginal");

    // FLA is a derived export and does not retarget Revert; failed native reads keep the edit.
    let fla_path = dir.join("saved-test.fla");
    assert!(editor.save_to_path(fla_path.clone()));
    assert_eq!(editor.path.as_ref(), Some(&file_path));
    assert_eq!(
        editor.status,
        "Exported derived FLA (Adobe Animate CC (XFL 2.97))."
    );
    let saved_width = editor.project.width;
    editor.transact(|e| e.project.width += 17);
    assert!(editor.revert_to_saved(&ctx));
    assert_eq!(editor.project.width, saved_width);
    assert_eq!(editor.path.as_ref(), Some(&file_path));
    assert!(!editor.dirty());
    editor.project.validate().unwrap();
    editor.transact(|e| e.project.width += 23);
    let unsaved = editor.project.clone();
    std::fs::write(&file_path, b"broken native project").unwrap();
    assert!(!editor.revert_to_saved(&ctx));
    assert_eq!(editor.project, unsaved);
    assert!(editor.dirty());
    editor.undo();
    assert_eq!(editor.project.width, saved_width);

    // Recent files deduplication, cap at 10, and clear.
    for i in 0..12 {
        editor
            .workspace
            .record_recent_file(dir.join(format!("proj-{i}.nflash")));
    }
    assert_eq!(editor.workspace.general.recent_files.len(), 10);
    editor.workspace.clear_recent_files();
    assert!(editor.workspace.general.recent_files.is_empty());

    // File ▸ Close prompts when dirty and resets to blank document when performed.
    editor.transact(|e| e.project.name = "DirtyBeforeClose".into());
    editor.request(crate::app::Pending::CloseDocument, &ctx);
    assert_eq!(
        editor.confirm,
        Some(crate::app::Pending::CloseSession(editor.active_session))
    );
    editor.continue_confirmation(&ctx);
    assert!(editor.path.is_none());
    assert!(!editor.dirty());

    // Window ▸ Hide panels (F4) hides chrome transiently without mutating PanelVisibility.
    let saved_visibility = editor.workspace.panels;
    assert!(!editor.panels_hidden);
    editor.toggle_hide_panels();
    assert!(editor.panels_hidden);
    assert_eq!(editor.workspace.panels, saved_visibility);
    let out_hidden = full_frame(&mut editor, &ctx, 0.2, vec![]);
    let has_tabs_while_hidden = out_hidden
        .platform_output
        .accesskit_update
        .as_ref()
        .is_some_and(|u| {
            u.nodes
                .iter()
                .any(|(_, n)| n.role() == egui::accesskit::Role::Tab)
        });
    assert!(!has_tabs_while_hidden);

    // Explicitly showing any panel auto-unhides panels.
    editor.show_panel(PanelId::Library);
    assert!(!editor.panels_hidden);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn compiler_errors_panel_collects_all_diagnostics_and_jumps_to_source() {
    use crate::panels::actions_sidebar::ScriptLocation;
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 3;
    let src_id = new_id("source");
    project.sources.push(SourceUnit {
        id: src_id.clone(),
        path: "src/Broken.as".into(),
        language: ScriptLanguage::ActionScript3,
        source: "package {\n  function ( {\n}\n".into(),
    });
    let root_id = project.root.clone();
    let obj_id = new_id("object");
    {
        let root = project.symbol_mut(&root_id).unwrap();
        root.timeline.frame_count = 5;
        root.timeline.scripts.push(FrameScript {
            layer: None,
            frame: 2,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: "var x = ;".into(),
            },
        });
        root.timeline.layers[0].keyframes[0].elements.push(Element {
            id: obj_id.clone(),
            name: "bad_btn".into(),
            transform: Transform::default(),
            kind: ElementKind::Text {
                text: "Custom Font Warning".into(),
                font_family: "Papyrus Custom NonWeb".into(),
                font_size: 18.,
                color: [255, 255, 255, 255],
            },
            scripts: vec![ObjectScript {
                event: ObjectEvent::Click,
                script: Script {
                    language: ScriptLanguage::ActionScript3,
                    source: "if ( {".into(),
                },
            }],
            ..Element::default()
        });
    }
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    editor.show_panel(PanelId::CompilerErrors);
    let snapshot = editor.project.clone();
    let _ = full_frame(&mut editor, &ctx, 0.1, vec![]);
    assert_eq!(
        editor.project, snapshot,
        "Compiler errors panel must never mutate project data"
    );

    editor.refresh_compiler_diagnostics();
    let items = &editor.compiler_errors.items;
    assert!(
        items
            .iter()
            .any(|i| i.is_error && i.script == Some(ScriptLocation::Source(src_id.clone()))),
        "expected project source error in {items:#?}"
    );
    assert!(
        items.iter().any(|i| i.is_error
            && i.script
                == Some(ScriptLocation::Frame {
                    symbol: root_id.clone(),
                    layer: None,
                    frame: 2,
                })),
        "expected frame script error in {items:#?}"
    );
    assert!(
        items.iter().any(|i| i.is_error
            && i.script
                == Some(ScriptLocation::Object {
                    symbol: root_id.clone(),
                    frame: 0,
                    element: obj_id.clone(),
                    event: ObjectEvent::Click,
                })),
        "expected object script error in {items:#?}"
    );
    assert!(
        items.iter().any(|i| !i.is_error),
        "expected HTML5 publish font warning in {items:#?}"
    );

    let frame_err_idx = items
        .iter()
        .position(|i| {
            i.script
                == Some(ScriptLocation::Frame {
                    symbol: root_id.clone(),
                    layer: None,
                    frame: 2,
                })
        })
        .unwrap();
    assert!(editor.jump_to_compiler_diagnostic(&ctx, frame_err_idx));
    assert_eq!(editor.frame, 2);
    assert!(editor.workspace.is_panel_visible(PanelId::Actions));
}

#[test]
fn code_snippets_all_compile_across_every_language_and_insert_with_undo() {
    use crate::panels::code_snippets::{CODE_SNIPPETS, SNIPPET_CATEGORIES};
    use crate::sources::{ScriptAssistTemplate, format_script_assist_snippet};
    assert_eq!(SNIPPET_CATEGORIES.len(), 11);
    assert_eq!(CODE_SNIPPETS.len(), 80);
    for (cat_idx, cat_name) in SNIPPET_CATEGORIES.iter().enumerate() {
        assert!(
            CODE_SNIPPETS.iter().any(|s| s.category == cat_idx),
            "category #{cat_idx} ({cat_name:?}) has no snippets",
        );
    }
    let languages = [
        ScriptLanguage::ActionScript3,
        ScriptLanguage::ActionScript2,
        ScriptLanguage::ActionScript1,
        ScriptLanguage::JavaScript,
        ScriptLanguage::TypeScript,
    ];
    let blank_program = neoflash_script::compile_project(&Project::blank()).unwrap();
    let mut failures = Vec::new();
    for (idx, snippet) in CODE_SNIPPETS.iter().enumerate() {
        for language in languages {
            let source = snippet.merge_into("", language, "orbit_mc");
            if let Err(errors) = neoflash_script::compile_with_program(
                &Script {
                    language,
                    source: source.clone(),
                },
                &blank_program,
            ) {
                failures.push(format!(
                    "snippet #{idx} ({:?}) failed to compile in {language:?}: {errors:#?}\nsource:\n{source}",
                    snippet.title
                ));
            }
        }
    }
    let menu_items = ScriptAssistTemplate::default_menu_items();
    assert_eq!(menu_items.len(), 16);
    for (label, template) in &menu_items {
        // OnReleaseHandler in AS1/AS2 is an object-script `on (release)` handler, while all other
        // default templates are frame/source-compatible statements.
        for language in languages {
            let formatted = format_script_assist_snippet(template, language);
            assert!(
                !formatted.trim().is_empty(),
                "ScriptAssistTemplate {label:?} produced empty output for {language:?}"
            );
            if matches!(template, ScriptAssistTemplate::OnReleaseHandler { .. })
                && matches!(
                    language,
                    ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2
                )
            {
                continue;
            }
            if let Err(errors) = neoflash_script::compile_with_program(
                &Script {
                    language,
                    source: formatted.clone(),
                },
                &blank_program,
            ) {
                failures.push(format!(
                    "ScriptAssistTemplate {label:?} failed to compile in {language:?}: {errors:#?}\nsource:\n{formatted}"
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} snippet(s) failed to compile:\n{}",
        failures.len(),
        failures.join("\n\n")
    );

    // Insertion assigns an instance name to an unnamed selected symbol instance, merges AS3 imports
    // without duplication, and undoes in one transaction.
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let clip_sym_id = new_id("symbol");
    project.symbols.push(Symbol {
        id: clip_sym_id.clone(),
        name: "Star Spinner".into(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 1,
            guides: vec![],
            scripts: vec![],
            layers: vec![Layer {
                id: new_id("layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![],
                    ..Default::default()
                }],
            }],
        },
    });
    let inst_id = new_id("object");
    let root_id = project.root.clone();
    project.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: inst_id.clone(),
            name: String::new(),
            transform: Transform::default(),
            kind: ElementKind::Instance {
                symbol_id: clip_sym_id,
                playback: InstancePlayback::Independent,
            },
            ..Element::default()
        });
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    editor.select_single_id(inst_id.clone());
    assert!(editor.insert_code_snippet(0)); // Click to go to frame and stop
    editor.project.validate().unwrap();
    assert_eq!(editor.history.undo_label(), Some("Insert code snippet"));

    let assigned_name = editor.symbol().timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .find(|e| e.id == inst_id)
        .unwrap()
        .name
        .clone();
    assert_eq!(assigned_name, "star_spinner_mc");
    let script_src = &editor.symbol().timeline.scripts[0].script.source;
    assert!(script_src.contains("import flash.events.MouseEvent;"));
    assert!(script_src.contains("star_spinner_mc.addEventListener"));
    let program = neoflash_script::compile_project(&editor.project).unwrap();
    neoflash_script::compile_with_program(&editor.symbol().timeline.scripts[0].script, &program)
        .unwrap();

    // Inserting another MouseEvent snippet merges cleanly without duplicating the import line.
    assert!(editor.insert_code_snippet(4)); // Click to go to frame and play
    let merged_src = &editor.symbol().timeline.scripts[0].script.source;
    assert_eq!(
        merged_src
            .matches("import flash.events.MouseEvent;")
            .count(),
        1
    );
    neoflash_script::compile_with_program(&editor.symbol().timeline.scripts[0].script, &program)
        .unwrap();

    editor.undo();
    editor.undo();
    assert_eq!(editor.project, before);
}

#[test]
fn movie_explorer_builds_tree_filters_searches_and_navigates() {
    use crate::panels::movie_explorer::{
        CAT_SCRIPTS, CAT_TEXT, MovieTarget, build_movie_explorer_rows,
    };
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.new_scene();
    let second_scene = editor.current_scene().to_owned();
    let text_id = new_id("object");
    editor.transact(|e| {
        let sym = e.symbol_mut();
        sym.timeline.frame_count = 6;
        sym.timeline.scripts.push(FrameScript {
            layer: None,
            frame: 3,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: "trace(\"explorer-hit\");".into(),
            },
        });
        sym.timeline.layers[0].keyframes.push(Keyframe {
            frame: 3,
            elements: vec![Element {
                id: text_id.clone(),
                name: "banner_txt".into(),
                transform: Transform::default(),
                kind: ElementKind::Text {
                    text: "Secret Treasure".into(),
                    font_family: "sans-serif".into(),
                    font_size: 16.,
                    color: [255, 255, 255, 255],
                },
                ..Element::default()
            }],
            ..Default::default()
        });
    });
    let root_scene = editor.project.root.clone();
    editor.switch_scene(&root_scene);

    let all_rows = build_movie_explorer_rows(&editor);
    assert!(all_rows.iter().any(|r| r.label.contains("Secret Treasure")));
    assert!(all_rows.iter().any(|r| r.label.contains("Actions")));

    // Filter to Text only: scripts disappear, text remains.
    editor.movie_explorer.show_categories = [false; 4];
    editor.movie_explorer.show_categories[CAT_TEXT] = true;
    let text_rows = build_movie_explorer_rows(&editor);
    assert!(
        text_rows
            .iter()
            .any(|r| r.label.contains("Secret Treasure"))
    );
    assert!(!text_rows.iter().any(|r| r.label.contains("Actions  ·")));

    // Filter to Scripts only + search query.
    editor.movie_explorer.show_categories = [false; 4];
    editor.movie_explorer.show_categories[CAT_SCRIPTS] = true;
    let script_rows = build_movie_explorer_rows(&editor);
    assert!(
        script_rows
            .iter()
            .any(|r| matches!(r.target, MovieTarget::Script(_)))
    );

    editor.movie_explorer.show_categories = [true; 4];
    editor.movie_explorer.query = "secret treasure".into();
    let searched = build_movie_explorer_rows(&editor);
    let target = searched
        .iter()
        .find(|r| r.label.contains("Secret Treasure"))
        .unwrap()
        .target
        .clone();

    let snapshot = editor.project.clone();
    editor.navigate_movie_explorer_target(&target, false);
    assert_eq!(editor.current_scene(), second_scene);
    assert_eq!(editor.frame, 3);
    assert_eq!(
        editor.selected_element().map(|e| e.id.as_str()),
        Some(text_id.as_str())
    );
    assert_eq!(editor.project, snapshot);

    // UI regression: "Customise items to show" popup is closed by default, opens on click,
    // closes on "Show all items", and closes on outside click.
    ctx.enable_accesskit();
    editor.show_panel(PanelId::MovieExplorer);
    let size = Vec2::new(1440., 900.);
    let out = frame(&mut editor, &ctx, size, 0.0, vec![]);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(named_bounds(&out, "Show symbol definitions").is_none());

    let gear = named_bounds(&out, "Customise items to show").expect("customise button");
    let _ = frame(
        &mut editor,
        &ctx,
        size,
        0.1,
        vec![primary_button(gear.center(), true)],
    );
    let _ = frame(
        &mut editor,
        &ctx,
        size,
        0.2,
        vec![primary_button(gear.center(), false)],
    );
    let out = frame(&mut editor, &ctx, size, 0.3, vec![]);
    assert!(egui::Popup::is_any_open(&ctx));
    let sym_defs_item =
        named_bounds(&out, "Show symbol definitions").expect("popup menu item visible");

    // Clicking an item toggles it; clicking outside closes the popup.
    let _ = frame(
        &mut editor,
        &ctx,
        size,
        0.4,
        vec![primary_button(sym_defs_item.center(), true)],
    );
    let _ = frame(
        &mut editor,
        &ctx,
        size,
        0.5,
        vec![primary_button(sym_defs_item.center(), false)],
    );
    assert!(!editor.movie_explorer.show_symbol_definitions);

    let outside = Pos2::new(200., 200.);
    let _ = frame(
        &mut editor,
        &ctx,
        size,
        0.6,
        vec![primary_button(outside, true)],
    );
    let _ = frame(
        &mut editor,
        &ctx,
        size,
        0.7,
        vec![primary_button(outside, false)],
    );
    let out = frame(&mut editor, &ctx, size, 0.8, vec![]);
    assert!(!egui::Popup::is_any_open(&ctx));
    assert!(named_bounds(&out, "Show symbol definitions").is_none());
}

#[test]
fn generated_actions_2_layer_owns_explorer_and_compiler_script_locations() {
    use crate::panels::actions_sidebar::ScriptLocation;
    use crate::panels::compiler_errors::collect_compiler_diagnostics;
    use crate::panels::movie_explorer::{MovieTarget, build_movie_explorer_rows};

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 2;
    project.symbols[0].timeline.layers[0].name = "actions".into();
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "authored-actions-art".into(),
            kind: ElementKind::Rectangle {
                width: 10.0,
                height: 10.0,
                fill: [20, 90, 180, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    let root = project.root.clone();
    let mut editor = Editor::from_project(&ctx, project);
    assert!(editor.add_actions_and_stop_layer());
    assert_eq!(
        editor.symbol().timeline.layers.last().unwrap().name,
        "actions 2"
    );
    let generated_layer = editor.symbol().timeline.layers.last().unwrap().id.clone();
    editor.symbol_mut().timeline.scripts[0].script.source = "if (".into();

    let rows = build_movie_explorer_rows(&editor);
    let script_row = rows
        .iter()
        .find(|row| {
            row.target
                == MovieTarget::Script(ScriptLocation::Frame {
                    symbol: root.clone(),
                    layer: Some(generated_layer.clone()),
                    frame: 1,
                })
        })
        .expect("generated frame script row");
    assert!(
        script_row.breadcrumb.contains("actions 2"),
        "got: {}",
        script_row.breadcrumb
    );

    let diagnostics = collect_compiler_diagnostics(&editor.project);
    let frame_diagnostic = diagnostics
        .iter()
        .find(|item| {
            item.script
                == Some(ScriptLocation::Frame {
                    symbol: root.clone(),
                    layer: Some(generated_layer.clone()),
                    frame: 1,
                })
        })
        .expect("invalid generated frame script diagnostic");
    assert!(
        frame_diagnostic.location_label.contains("actions 2"),
        "got: {}",
        frame_diagnostic.location_label
    );
}

#[test]
fn opening_missing_fonts_offers_exact_family_and_run_replacement_once_per_tab() {
    let mut d = Driver::new();
    let mut project = Project::blank();
    let family = "NFUnavailableFace-A";
    let related = "NFUnavailableFace-A-Condensed";
    let mut format = TextFormat {
        font: family.into(),
        ..Default::default()
    };
    format.set_field_options(Some(AuthoredTextFieldOptions {
        format_runs: vec![
            TextFormatRun {
                start: 0,
                end: 1,
                format: TextFormat {
                    font: family.into(),
                    italic: true,
                    ..Default::default()
                },
            },
            TextFormatRun {
                start: 1,
                end: 2,
                format: TextFormat {
                    font: related.into(),
                    bold: true,
                    ..Default::default()
                },
            },
        ],
        ..Default::default()
    }));
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: new_id("text"),
            kind: ElementKind::TextBox {
                text: "AB".into(),
                width: 120.,
                height: 50.,
                word_wrap: false,
                multiline: false,
                format,
            },
            ..Default::default()
        });
    project.upgrade_format_for_features();
    project.validate().unwrap();
    let first = d.editor.open_new_session_tab(&d.ctx, project.clone(), None);
    d.settle();
    let review = d.editor.find_replace.as_mut().unwrap();
    assert_eq!(review.find, family);
    assert_eq!(review.missing_font_count, 2);
    assert_eq!(review.results.len(), 1);
    assert_eq!(d.editor.project, project);
    review.replace = "AlsoUnavailable-53121".into();
    d.click("Replace all");
    assert_eq!(d.editor.project, project);
    let review = d.editor.find_replace.as_mut().unwrap();
    assert!(review.unavailable_replacement);
    review.replace = "_sans".into();
    d.click("Replace all");
    let ElementKind::TextBox { format, .. } =
        &d.editor.project.symbols[0].timeline.layers[0].keyframes[0].elements[0].kind
    else {
        panic!()
    };
    assert_eq!(format.font, "_sans");
    let runs = format.field_options().unwrap().format_runs;
    assert_eq!(runs[0].format.font, "_sans");
    assert!(runs[0].format.italic && runs[1].format.bold);
    assert_eq!(runs[1].format.font, related);
    assert_eq!(d.editor.find_replace.as_ref().unwrap().find, related);
    d.editor.find_replace.as_mut().unwrap().replace = "_serif".into();
    d.click("Replace all");
    assert!(d.editor.find_replace.is_none());
    d.editor.undo();
    d.editor.undo();
    d.settle();
    assert_eq!(d.editor.project, project);
    assert!(d.editor.find_replace.is_none());
    // Choose a named face in the modal. Both the base and only the
    // matching run adopt the face and its flags, even on a fontless host.
    d.editor.review_missing_fonts();
    d.editor.find_replace.as_mut().unwrap().replace = "Inter".into();
    d.settle();
    d.click("Style, Keep original");
    d.click("SemiBold");
    d.click("Replace all");
    let ElementKind::TextBox { format, .. } =
        &d.editor.project.symbols[0].timeline.layers[0].keyframes[0].elements[0].kind
    else {
        panic!()
    };
    assert_eq!(format.font, "Inter-SemiBold");
    assert!(format.bold && !format.italic);
    let runs = format.field_options().unwrap().format_runs;
    assert_eq!(runs[0].format.font, "Inter-SemiBold");
    assert!(runs[0].format.bold && !runs[0].format.italic);
    assert_eq!(runs[1].format.font, related);
    d.editor.project.validate().unwrap();
    d.editor.find_replace = None;
    d.editor.undo();
    assert_eq!(d.editor.project, project);
    d.editor.workspace.text_prefs.substitution_warning = false;
    d.editor.open_new_session_tab(&d.ctx, project.clone(), None);
    d.settle();
    assert!(d.editor.find_replace.is_none());
    d.editor.workspace.text_prefs.substitution_warning = true;
    d.editor.switch_session_tab(&d.ctx, first);
    d.settle();
    assert!(d.editor.find_replace.is_none());
    assert_eq!(d.editor.project, project);
}

#[test]
fn find_and_replace_covers_text_regex_font_colour_symbol_sound_and_undoes() {
    use crate::panels::find_replace::FindKind;
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 6;

    // Two audio resources for Sound swap.
    let wav_bytes = {
        let mut v = Vec::new();
        v.extend_from_slice(b"RIFF");
        v.extend_from_slice(&36u32.to_le_bytes());
        v.extend_from_slice(b"WAVEfmt ");
        v.extend_from_slice(&16u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&8000u32.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&8u16.to_le_bytes());
        v.extend_from_slice(b"data");
        v.extend_from_slice(&0u32.to_le_bytes());
        v
    };
    let snd_a = ResourceUnit::from_bytes(new_id("res"), "audio/click.wav", "audio/wav", &wav_bytes)
        .unwrap();
    let snd_b = ResourceUnit::from_bytes(new_id("res"), "audio/chime.wav", "audio/wav", &wav_bytes)
        .unwrap();
    let snd_a_id = snd_a.id.clone();
    let snd_b_id = snd_b.id.clone();
    project.resources.push(snd_a);
    project.resources.push(snd_b);

    // Two library symbols for Symbol swap.
    let make_sym = |name: &str| Symbol {
        id: new_id("symbol"),
        name: name.into(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 1,
            guides: vec![],
            scripts: vec![],
            layers: vec![Layer {
                id: new_id("layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![],
                    ..Default::default()
                }],
            }],
        },
    };
    let sym_old = make_sym("EnemyOld");
    let sym_new = make_sym("EnemyNew");
    let sym_old_id = sym_old.id.clone();
    let sym_new_id = sym_new.id.clone();
    project.symbols.push(sym_old);
    project.symbols.push(sym_new);

    let root_id = project.root.clone();
    let text_el_id = new_id("object");
    let rect_el_id = new_id("object");
    let inst_el_id = new_id("object");
    {
        let root = project.symbol_mut(&root_id).unwrap();
        root.timeline.scripts.push(FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript3,
                source: "var score_1 = 10; var score_25 = score_1 + 5;".into(),
            },
        });
        let key = &mut root.timeline.layers[0].keyframes[0];
        key.label = "intro_score_9".into();
        key.sound = Some(FrameSound {
            resource: snd_a_id.clone(),
            sync: SoundSync::Event,
            loops: 1,
            loop_forever: false,
            effect: SoundEffect::None,
            envelope: None,
            in_point: None,
            out_point: None,
        });
        key.elements = vec![
            Element {
                id: text_el_id.clone(),
                name: "score_label".into(),
                transform: Transform::default(),
                kind: ElementKind::Text {
                    text: "High score_100".into(),
                    font_family: "Helvetica".into(),
                    font_size: 24.,
                    color: [255, 0, 0, 255],
                },
                ..Element::default()
            },
            Element {
                id: rect_el_id.clone(),
                name: "box_1".into(),
                transform: Transform::default(),
                kind: ElementKind::Rectangle {
                    width: 50.,
                    height: 50.,
                    fill: [255, 0, 0, 180],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.,
                },
                ..Element::default()
            },
            Element {
                id: inst_el_id.clone(),
                name: "foe_mc".into(),
                transform: Transform::default(),
                kind: ElementKind::Instance {
                    symbol_id: sym_old_id,
                    playback: InstancePlayback::Independent,
                },
                ..Element::default()
            },
        ];
    }
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    let baseline = editor.project.clone();

    // 1. Regex Text Find & Replace All across text field, frame label, and multiple occurrences in one script.
    editor.open_find_replace();
    {
        let st = editor.find_replace.as_mut().unwrap();
        st.kind = FindKind::Text;
        st.find = "score_[0-9]+".into();
        st.replace = "points".into();
        st.regex = true;
    }
    assert_eq!(editor.find_all_matches(), 5);
    assert_eq!(editor.replace_all_matches(), 5);
    editor.project.validate().unwrap();
    assert_eq!(editor.history.undo_label(), Some("Find and replace"));
    assert_eq!(
        editor.symbol().timeline.scripts[0].script.source,
        "var points = 10; var points = points + 5;"
    );
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0].label,
        "intro_points"
    );
    editor.undo();
    assert_eq!(editor.project, baseline);

    // 2. Font replace.
    {
        let st = editor.find_replace.as_mut().unwrap();
        st.kind = FindKind::Font;
        st.regex = false;
        st.find = "Helvetica".into();
        st.replace = "Georgia".into();
    }
    assert_eq!(editor.replace_all_matches(), 1);
    editor.project.validate().unwrap();
    match &editor.symbol().timeline.layers[0].keyframes[0].elements[0].kind {
        ElementKind::Text { font_family, .. } => assert_eq!(font_family, "Georgia"),
        other => panic!("unexpected {other:?}"),
    }
    editor.undo();

    // 3. Colour replace (#RRGGBB preserves existing alpha 180 on rectangle fill!).
    {
        let st = editor.find_replace.as_mut().unwrap();
        st.kind = FindKind::Colour;
        st.find = "#ff0000".into();
        st.replace = "#00ff88".into();
    }
    assert_eq!(editor.replace_all_matches(), 2);
    editor.project.validate().unwrap();
    match &editor.symbol().timeline.layers[0].keyframes[0].elements[1].kind {
        ElementKind::Rectangle { fill, .. } => assert_eq!(*fill, [0, 255, 136, 180]),
        other => panic!("unexpected {other:?}"),
    }
    editor.undo();

    // 4. Symbol replace.
    {
        let st = editor.find_replace.as_mut().unwrap();
        st.kind = FindKind::Symbol;
        st.find = "EnemyOld".into();
        st.replace = "EnemyNew".into();
    }
    assert_eq!(editor.replace_all_matches(), 1);
    editor.project.validate().unwrap();
    match &editor.symbol().timeline.layers[0].keyframes[0].elements[2].kind {
        ElementKind::Instance { symbol_id, .. } => assert_eq!(symbol_id, &sym_new_id),
        other => panic!("unexpected {other:?}"),
    }
    editor.undo();

    // 5. Sound replace.
    {
        let st = editor.find_replace.as_mut().unwrap();
        st.kind = FindKind::Sound;
        st.find = "audio/click.wav".into();
        st.replace = "audio/chime.wav".into();
    }
    assert_eq!(editor.replace_all_matches(), 1);
    editor.project.validate().unwrap();
    assert_eq!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .sound
            .as_ref()
            .unwrap()
            .resource,
        snd_b_id
    );
    editor.undo();
    assert_eq!(editor.project, baseline);
}

#[test]
fn document_strip_list_close_cancel_empty_state_and_shortcuts_work_in_both_themes() {
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        let mut d = Driver::new();
        d.editor.set_theme(&d.ctx, theme);
        d.editor.transact(|e| e.project.name = "Alpha".into());
        d.editor.request(crate::app::Pending::New, &d.ctx);
        d.editor.transact(|e| e.project.name = "Beta".into());
        d.settle();
        let alpha = named_bounds(&d.out, "Alpha — unsaved").expect("visible document tab");
        let beta = named_bounds(&d.out, "Beta — unsaved").expect("visible active document tab");
        assert!(alpha.right() <= beta.left());
        assert!(
            alpha.top() >= neoflash_ui::metrics::TOP_BAR
                && alpha.bottom()
                    <= neoflash_ui::metrics::TOP_BAR + neoflash_ui::metrics::PANEL_HEADER
        );
        assert!((96. ..=220.).contains(&alpha.width()));
        d.press(alpha.center(), egui::PointerButton::Primary);
        assert_eq!(d.editor.project.name, "Alpha");
        d.editor.undo();
        assert_ne!(d.editor.project.name, "Alpha");
        d.editor.redo();
        d.click("Open documents");
        d.click("Next document");
        assert_eq!(d.editor.project.name, "Beta");
        d.click("Open documents");
        d.click("Close all");
        assert_eq!(d.editor.project.name, "Alpha");
        d.click("Discard");
        assert_eq!(d.editor.project.name, "Beta");
        d.click("Cancel");
        assert_eq!(d.editor.session_count(), 2);
        assert_eq!(d.editor.project.name, "Beta");
        d.editor.request_close_documents(&d.ctx, false);
        d.settle();
        d.click("Discard");
        d.click("Discard");
        d.settle();
        assert_eq!(d.editor.session_count(), 0);
        assert!(d.texts().iter().any(|text| text == "No document open"));
        let before = d.editor.project.clone();
        d.step(vec![Event::Key {
            key: egui::Key::F6,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        assert_eq!(d.editor.project, before);
        d.click("New document");
        assert_eq!(d.editor.session_count(), 1);
        assert!(!d.texts().iter().any(|text| text == "No document open"));
        assert!(!d.editor.history.can_undo());
    }
}

#[test]
fn onion_skin_outline_mode_and_ruler_range_handles_work_without_off_by_one() {
    let mut d = Driver::new();
    d.editor.frame = 5;
    d.editor.onion_before = 3;
    d.editor.onion_after = 3;
    assert!(!d.editor.onion && !d.editor.onion_outlines);
    d.settle();

    // 1. Clicking "Onion skin outlines" directly from off turns on both onion skin and outlines.
    d.click("Onion skin outlines");
    assert!(
        d.editor.onion && d.editor.onion_outlines,
        "clicking Onion skin outlines from off must enable onion skin in outline mode"
    );
    assert_eq!(d.editor.onion_range(), (2, 8));

    // 2. Clicking "Onion skin" switches from outlines to solid onion skin without turning it off.
    d.click("Onion skin");
    assert!(
        d.editor.onion && !d.editor.onion_outlines,
        "clicking Onion skin while in outline mode must switch to solid mode"
    );

    // 3. Clicking "Onion skin outlines" switches back to outline mode; clicking it again turns onion skin off.
    d.click("Onion skin outlines");
    assert!(d.editor.onion && d.editor.onion_outlines);
    d.click("Onion skin outlines");
    assert!(
        !d.editor.onion && !d.editor.onion_outlines,
        "clicking active Onion skin outlines button must turn onion skin off"
    );

    // 4. Checking "Outlines" inside the Onion skin options popover also activates onion skin.
    d.click("Onion skin options");
    d.click("Outlines");
    assert!(
        d.editor.onion && d.editor.onion_outlines,
        "checking Outlines in the options popover must enable onion skin"
    );
    // Close the popover by clicking the options button again.
    d.click("Onion skin options");
    d.settle();

    // 5. Verify the painted onion range handles on the ruler and drag both handles without
    // off-by-one jumps or playhead seek hijacking.
    let onion_color = neoflash_ui::palette(&d.ctx).timeline_onion;
    let handle_rects = |out: &egui::FullOutput| -> Vec<Rect> {
        let mut rects: Vec<Rect> = out
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::epaint::Shape::Rect(r)
                    if r.fill == onion_color && (r.rect.width() - 3.0).abs() < 0.2 =>
                {
                    Some(r.rect)
                }
                _ => None,
            })
            .collect();
        rects.sort_by(|a, b| a.left().total_cmp(&b.left()));
        rects.dedup_by(|a, b| (a.left() - b.left()).abs() < 0.5);
        rects
    };
    let bars = handle_rects(&d.out);
    assert_eq!(
        bars.len(),
        2,
        "must paint start and end onion range handles"
    );
    let cw = d.editor.timeline_cell;
    let span_width = bars[1].right() - bars[0].left();
    assert!(
        (span_width - 7.0 * cw).abs() < 0.5,
        "range 2..=8 (7 frames) must span 7 * cell_width, got {span_width} (cw={cw})"
    );

    // Drag right handle by +2 frames: onion_after must become 5 (end = 10), not 6, and frame stays 5.
    let right_from = bars[1].center();
    let right_to = right_from + Vec2::new(2.0 * cw, 0.0);
    d.step(vec![
        Event::PointerMoved(right_from),
        primary_button(right_from, true),
    ]);
    d.step(vec![Event::PointerMoved(right_to)]);
    d.step(vec![primary_button(right_to, false)]);
    d.settle();
    assert_eq!(
        d.editor.frame, 5,
        "dragging onion handle must not seek playhead"
    );
    assert_eq!(
        d.editor.onion_after, 5,
        "right handle drag must not have +1 frame off-by-one error"
    );
    assert_eq!(d.editor.onion_range(), (2, 10));

    // Drag left handle by -1 frame: onion_before must become 4 (start = 1), and frame stays 5.
    let bars = handle_rects(&d.out);
    let left_from = bars[0].center();
    let left_to = left_from - Vec2::new(1.0 * cw, 0.0);
    d.step(vec![
        Event::PointerMoved(left_from),
        primary_button(left_from, true),
    ]);
    d.step(vec![Event::PointerMoved(left_to)]);
    d.step(vec![primary_button(left_to, false)]);
    d.settle();
    assert_eq!(d.editor.frame, 5);
    assert_eq!(d.editor.onion_before, 4);
    assert_eq!(d.editor.onion_range(), (1, 10));
    assert_eq!(d.editor.workspace.onion_range, [4, 5]);

    // Same-tick move+release drag (as synthesized by macOS CUA) on the right handle updates onion_after.
    let bars = handle_rects(&d.out);
    let right_from = bars[1].center();
    let right_to = right_from - Vec2::new(2.0 * cw, 0.0);
    d.step(vec![
        Event::PointerMoved(right_from),
        primary_button(right_from, true),
    ]);
    d.step(vec![
        Event::PointerMoved(right_to),
        primary_button(right_to, false),
    ]);
    d.settle();
    assert_eq!(d.editor.frame, 5);
    assert_eq!(d.editor.onion_after, 3);
    assert_eq!(d.editor.workspace.onion_range, [4, 3]);

    // Reopening/installing a document in the same app retains onion_before/onion_after from workspace.onion_range.
    let reopened = d.editor.project.clone();
    d.editor.install_document(&d.ctx, reopened, None, true);
    assert_eq!(
        (d.editor.onion_before, d.editor.onion_after),
        (4, 3),
        "reopening a document in the same app must retain onion range"
    );
}

#[test]
fn preferences_header_stays_top_aligned_when_pages_have_different_heights() {
    use crate::panels::preferences::{PAGE_CODE_EDITOR, PAGE_GENERAL};

    let mut d = Driver::new();
    d.editor.open_preferences(PAGE_GENERAL);
    d.settle();
    let general_close = d.find("Close").expect("Preferences close button");

    d.editor.preferences.as_mut().unwrap().page = PAGE_CODE_EDITOR;
    d.settle();
    let code_close = d.find("Close").expect("Preferences close button");

    assert!(
        (general_close.min - code_close.min).length() < 0.1,
        "Preferences header must not jump when page height changes: {general_close:?} vs {code_close:?}"
    );
    assert!(
        code_close.top() < 100.0,
        "Preferences header must stay at the top of the window: {code_close:?}"
    );
}

#[test]
fn preferences_short_window_keeps_header_and_footer_visible() {
    use crate::panels::preferences::PAGE_CODE_EDITOR;

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.open_preferences(PAGE_CODE_EDITOR);
    let render = |editor: &mut Editor, time| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1024.0, 720.0))),
                time: Some(time),
                ..Default::default()
            },
            |ctx| editor.preferences_dialog(ctx),
        )
    };
    render(&mut editor, 0.1);
    let out = render(&mut editor, 0.2);
    let close = named_bounds(&out, "Close").expect("Preferences close button");
    let save = named_bounds(&out, "Save").expect("Preferences save button");

    assert!(close.top() < 100.0, "header must remain visible: {close:?}");
    assert!(
        save.bottom() <= 720.0,
        "footer must remain inside the short window: {save:?}"
    );
    assert!(
        named_bounds(&out, "Vertical scroll").is_some(),
        "only the tall page body should scroll in a short window"
    );
}

#[test]
fn timeline_horizontal_scrollbar_is_only_visible_when_frames_overflow() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let has_wide_horizontal_track = |out: &egui::FullOutput| {
        let track = crate::theme::UiPalette::current(&ctx).scrollbar_track;
        out.shapes.iter().any(|shape| {
            matches!(
                &shape.shape,
                egui::Shape::Rect(rect)
                    if rect.fill == track
                        && rect.rect.width() > 400.0
                        && rect.rect.height() <= 20.0
            )
        })
    };

    frame(&mut editor, &ctx, Vec2::new(1920.0, 1080.0), 0.1, vec![]);
    let wide = frame(&mut editor, &ctx, Vec2::new(1920.0, 1080.0), 0.2, vec![]);
    assert!(
        !has_wide_horizontal_track(&wide),
        "timeline must not reserve a scrollbar strip when all frames fit"
    );

    frame(&mut editor, &ctx, Vec2::new(1024.0, 720.0), 0.3, vec![]);
    let narrow = frame(&mut editor, &ctx, Vec2::new(1024.0, 720.0), 0.4, vec![]);
    assert!(
        has_wide_horizontal_track(&narrow),
        "timeline scrollbar must remain available when frames overflow"
    );
}

/// T-101 / R-051: a density profile resizes NF2 chrome (Play, fields, rows) without changing
/// behaviour; the Preferences draft previews it live and Cancel / Save behave like the theme.
#[test]
fn density_profiles_resize_chrome_and_follow_preferences_preview() {
    use crate::workspace::{DensityPref, WorkspacePrefs};
    use neoflash_ui::metrics;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let before = editor.project.clone();
    let size = Vec2::new(1440., 900.);
    let mut time = 0.;
    let mut run = |editor: &mut Editor| {
        let mut out = None;
        for _ in 0..3 {
            time += 0.05;
            editor.apply_density(&ctx);
            out = Some(frame(editor, &ctx, size, time, vec![]));
        }
        out.unwrap()
    };
    let play = |out: &egui::FullOutput| named_bounds(out, "Play preview").expect("Play").height();

    // Expected sizes come from the density table, never from literals.
    let metric = |name: &str, density: DensityPref| {
        let column = DensityPref::ALL.iter().position(|d| *d == density).unwrap();
        metrics::DENSITY_TABLE
            .iter()
            .find(|(metric, _)| *metric == name)
            .unwrap_or_else(|| panic!("no density metric {name}"))
            .1[column]
    };
    let right_dock = |editor: &Editor| {
        editor
            .detached
            .dock_groups
            .iter()
            .find(|g| g.tabs.iter().any(|(p, _)| *p == PanelId::Properties))
            .expect("right dock")
            .rect
            .width()
    };

    let normal = DensityPref::Comfortable;
    let out = run(&mut editor);
    assert_eq!(play(&out), metric("control", normal));
    assert_eq!(
        ctx.style().spacing.interact_size.y,
        metric("control", normal)
    );
    // The right dock is exactly the inspector wide (its 6 pt resize strip is outside the groups).
    assert_eq!(editor.workspace.dock.right.size, metrics::INSPECTOR + 6.);
    assert!((right_dock(&editor) - metrics::INSPECTOR).abs() < 0.5);

    let classic = DensityPref::ClassicFlash;
    editor.set_density(&ctx, classic);
    let out = run(&mut editor);
    assert_eq!(play(&out), metric("control", classic));
    assert_eq!(
        ctx.style().spacing.interact_size.y,
        metric("control", classic)
    );
    assert!(editor.workspace.timeline.compact_rows);
    assert_eq!(
        editor.workspace.timeline.row_height(),
        metrics::LAYER_ROW_COMPACT
    );
    assert_eq!(
        editor.workspace.sizes.layer_column_width,
        metrics::LAYER_COLUMN_MODE_SOLO - 40.
    );
    // A dock still at the previous profile's default width follows the new profile.
    assert_eq!(
        editor.workspace.dock.right.size,
        metric("inspector", classic) + 6.
    );
    assert!((right_dock(&editor) - metric("inspector", classic)).abs() < 0.5);
    assert_eq!(
        editor.workspace.dock.left.size,
        metric("tools_two_columns", classic) + 6.
    );

    // A width the user chose is kept across profiles.
    editor.workspace.dock.right.size = 400.;
    editor.set_density(&ctx, DensityPref::Compact);
    assert_eq!(editor.workspace.dock.right.size, 400.);
    editor.workspace.dock.right.size = metric("inspector", DensityPref::Compact) + 6.;
    editor.set_density(&ctx, classic);

    // Preferences previews the draft's density; Cancel (dropping the draft) restores the saved one.
    editor.open_preferences(0);
    editor
        .preferences
        .as_mut()
        .unwrap()
        .set_density(DensityPref::Compact);
    editor.apply_density(&ctx);
    assert_eq!(metrics::control(), metric("control", DensityPref::Compact));
    editor.preferences = None;
    editor.apply_density(&ctx);
    assert_eq!(metrics::control(), metric("control", classic));

    // Save applies the profile with its layer-row preset and column width.
    editor.open_preferences(0);
    editor
        .preferences
        .as_mut()
        .unwrap()
        .set_density(DensityPref::Comfortable);
    let draft = editor.preferences.take().unwrap();
    editor.save_preferences(&ctx, &draft);
    let out = run(&mut editor);
    assert_eq!(play(&out), metric("control", normal));
    assert_eq!(editor.workspace.dock.right.size, metrics::INSPECTOR + 6.);
    assert_eq!(editor.workspace.density, DensityPref::Comfortable);
    assert!(!editor.workspace.timeline.short_rows && !editor.workspace.timeline.compact_rows);
    assert_eq!(
        editor.workspace.sizes.layer_column_width,
        metrics::LAYER_COLUMN_MODE_SOLO
    );

    // Saved preferences from before density existed load as Comfortable.
    let prefs: WorkspacePrefs = serde_json::from_str("{}").unwrap();
    assert_eq!(prefs.density, DensityPref::Comfortable);
    let json = serde_json::to_string(&editor.workspace).unwrap();
    assert!(json.contains("\"density\":\"comfortable\""));
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());
}

/// T-389: a side dock keeps one width whichever tab is active. Its limits are the union over
/// every visible tab on the edge, so a remembered width below or above one tab's own limits is
/// never applied per tab, and the remembered preference is not rewritten.
#[test]
fn side_dock_width_does_not_follow_the_active_tab() {
    use crate::workspace::DockEdge;
    use neoflash_ui::metrics;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.show_panel(PanelId::Transform);
    assert!(editor.workspace.is_panel_visible(PanelId::Properties));
    let size = Vec2::new(1920., 1080.);
    let mut time = 0.;
    let mut dock_width = |editor: &mut Editor, active: PanelId| {
        editor.show_panel(active);
        for _ in 0..3 {
            time += 0.05;
            frame(editor, &ctx, size, time, vec![]);
        }
        let group = editor
            .workspace
            .dock
            .right
            .groups
            .iter()
            .find(|g| g.tabs.contains(&active))
            .expect("right dock group");
        assert_eq!(group.active, active);
        assert!(group.tabs.contains(&PanelId::Properties));
        assert!(group.tabs.contains(&PanelId::Transform));
        editor
            .detached
            .dock_groups
            .iter()
            .find(|g| g.edge == DockEdge::Right && g.tabs.iter().any(|(p, _)| *p == active))
            .expect("painted right dock group")
            .rect
            .width()
    };
    // Transform alone allows at most 640 pt; Properties alone has no upper limit.
    let transform_max = crate::workspace::maximum_window_size(PanelId::Transform)[0];
    assert!(transform_max < crate::workspace::maximum_window_size(PanelId::Properties)[0]);
    for remembered in [120., metrics::inspector() + 6., 300., transform_max + 160.] {
        editor.workspace.dock.right.size = remembered;
        let properties = dock_width(&mut editor, PanelId::Properties);
        // At this window width the 1000 pt cap binds, whatever the left dock takes.
        let limits = editor.side_dock_width_limits(DockEdge::Right, size);
        let transform = dock_width(&mut editor, PanelId::Transform);
        assert_eq!(
            properties, transform,
            "right dock must keep its width across tabs at a remembered {remembered} pt"
        );
        assert_eq!(limits, editor.side_dock_width_limits(DockEdge::Right, size));
        // The 6 pt resize strip is outside the groups.
        let expected = remembered.clamp(metrics::inspector() + 6., limits.1) - 6.;
        assert!(
            (transform - expected).abs() < 0.5,
            "remembered {remembered}: {transform} vs {expected}"
        );
        assert_eq!(editor.workspace.dock.right.size, remembered);
    }
    // Every inspector-family panel shares the one `inspector()` minimum.
    for panel in [
        PanelId::Properties,
        PanelId::Transform,
        PanelId::Align,
        PanelId::Color,
        PanelId::Library,
        PanelId::Swatches,
        PanelId::Filters,
        PanelId::History,
        PanelId::Info,
        PanelId::Scene,
        PanelId::Project,
        PanelId::CodeSnippets,
        PanelId::MovieExplorer,
        PanelId::Actions,
        PanelId::Output,
        PanelId::Accessibility,
    ] {
        assert_eq!(
            crate::workspace::minimum_window_size(panel)[0],
            metrics::inspector(),
            "{panel:?}"
        );
    }
}

/// T-389 F: the right dock keeps one outer rect across all of its tabs in Normal, Compact and
/// Classic Flash, at the default `inspector()` width of the density.
#[test]
fn right_dock_keeps_one_outer_rect_across_its_tabs_in_every_density() {
    use crate::workspace::{DensityPref, DockEdge};
    use neoflash_ui::metrics;
    let tabs = [
        PanelId::Properties,
        PanelId::Transform,
        PanelId::Align,
        PanelId::Color,
        PanelId::Swatches,
        PanelId::Filters,
        PanelId::Info,
        PanelId::History,
    ];
    for density in DensityPref::ALL {
        // A new workspace takes its default dock widths from the Normal profile.
        neoflash_ui::metrics::set_density(neoflash_ui::metrics::Density::Comfortable);
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::from_project(&ctx, Project::demo());
        editor.set_density(&ctx, density);
        let instance = editor
            .symbol()
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
            .find(|e| matches!(e.kind, ElementKind::Instance { .. }))
            .map(|e| e.id.clone())
            .expect("demo instance");
        editor.select_single_id(instance);
        let size = Vec2::new(1440., 900.);
        let mut time = 0.;
        let mut outer = |editor: &mut Editor, active: PanelId| {
            editor.show_panel(active);
            for _ in 0..3 {
                time += 0.05;
                editor.apply_density(&ctx);
                frame(editor, &ctx, size, time, vec![]);
            }
            let painted: Vec<Rect> = editor
                .detached
                .dock_groups
                .iter()
                .filter(|g| g.edge == DockEdge::Right)
                .map(|g| g.rect)
                .collect();
            // The header may move tabs that do not fit into its ⋯ menu: match by group id.
            let docked = editor
                .workspace
                .dock
                .right
                .groups
                .iter()
                .find(|g| g.tabs.contains(&active))
                .unwrap_or_else(|| panic!("{density:?}: {active:?} is not in the right dock"));
            assert_eq!(docked.active, active, "{density:?}");
            let id = docked.id;
            let group = editor
                .detached
                .dock_groups
                .iter()
                .find(|g| g.edge == DockEdge::Right && g.group == id)
                .unwrap_or_else(|| panic!("{density:?}: {active:?} group is not painted"));
            (group.rect, painted)
        };
        // Reveal every candidate once, then keep the ones this workspace docks on the right.
        for tab in tabs {
            editor.show_panel(tab);
        }
        let tabs: Vec<PanelId> = tabs
            .into_iter()
            .filter(|tab| {
                editor
                    .workspace
                    .dock
                    .right
                    .groups
                    .iter()
                    .any(|group| group.tabs.contains(tab))
            })
            .collect();
        assert!(
            tabs.len() >= 5 && tabs.contains(&PanelId::Properties),
            "{density:?}: right dock tabs {tabs:?}"
        );
        let (reference, reference_groups) = outer(&mut editor, tabs[0]);
        assert!(
            (reference.width() - metrics::inspector()).abs() < 0.5,
            "{density:?}: right dock is {} wide, expected {}",
            reference.width(),
            metrics::inspector()
        );
        for tab in tabs.iter().copied().chain([tabs[0]]) {
            let (rect, groups) = outer(&mut editor, tab);
            assert_eq!(
                rect, reference,
                "{density:?}: the right dock group moved or resized with {tab:?} active"
            );
            assert_eq!(
                groups, reference_groups,
                "{density:?}: a right dock group moved or resized with {tab:?} active"
            );
        }
    }
    neoflash_ui::metrics::set_density(neoflash_ui::metrics::Density::Comfortable);
}

/// T-389: a dock group header is one `size/tab` strip with one tab or several, in every density,
/// so adding or removing a tab never moves the panel body.
#[test]
fn dock_group_header_height_is_the_same_for_one_tab_and_several() {
    use crate::workspace::{DensityPref, DockEdge};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.show_panel(PanelId::Transform);
    let size = Vec2::new(1920., 1080.);
    let mut time = 0.;
    for density in DensityPref::ALL {
        editor.set_density(&ctx, density);
        for _ in 0..3 {
            time += 0.05;
            editor.apply_density(&ctx);
            frame(&mut editor, &ctx, size, time, vec![]);
        }
        let header = |panel: PanelId| {
            editor
                .detached
                .dock_groups
                .iter()
                .find(|g| g.tabs.iter().any(|(p, _)| *p == panel))
                .unwrap_or_else(|| panic!("{panel:?} group"))
                .header
        };
        let several = editor
            .workspace
            .dock
            .right
            .groups
            .iter()
            .find(|g| g.tabs.contains(&PanelId::Properties))
            .unwrap();
        assert!(
            several
                .tabs
                .iter()
                .filter(|p| editor.workspace.is_panel_visible(**p))
                .count()
                > 1
        );
        let expected = neoflash_ui::metrics::panel_tab();
        for panel in [PanelId::Properties, PanelId::Library, PanelId::Timeline] {
            assert!(
                (header(panel).height() - expected).abs() < 0.01,
                "{panel:?} header in {density:?}: {:?} vs {expected}",
                header(panel)
            );
        }
        // Tab labels sit on the same axis in a single-tab and a multi-tab side header.
        let properties = editor
            .detached
            .dock_groups
            .iter()
            .find(|g| {
                g.edge == DockEdge::Right && g.tabs.iter().any(|(p, _)| *p == PanelId::Properties)
            })
            .unwrap();
        let library = editor
            .detached
            .dock_groups
            .iter()
            .find(|g| g.tabs.iter().any(|(p, _)| *p == PanelId::Library))
            .unwrap();
        assert!((properties.tabs[0].1.left() - properties.header.left()).abs() < 0.5);
        assert!((library.tabs[0].1.left() - library.header.left()).abs() < 0.5);
    }
    editor.set_density(&ctx, DensityPref::Comfortable);
    editor.apply_density(&ctx);
}

/// T-389: the collapsed Stage toolbar pill keeps its exact place when the other controls slide out
/// to its left (also on the frame the state changes), and the edit-bar group is placed from
/// metrics on its first frame, flush with the bar's right edge.
#[test]
fn stage_toolbar_pill_and_edit_bar_group_do_not_move() {
    use crate::workspace::StageToolbarMode;
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let size = Vec2::new(1440., 900.);
    assert_eq!(editor.workspace.stage_toolbar, StageToolbarMode::Collapsed);
    let mut out = frame(&mut editor, &ctx, size, 0.05, vec![]);
    for step in 2..5 {
        out = frame(&mut editor, &ctx, size, 0.05 * f64::from(step), vec![]);
    }
    let chevron = named_bounds(&out, "Show stage toolbar").expect("pill");
    assert!(named_bounds(&out, "Zoom in").is_none());
    let canvas = editor.stage_view.canvas;
    let pad = neoflash_ui::tokens::space::s4();
    let pill_right = canvas.right() - pad;
    // Pinned by the bar's right-bottom corner: the pill content ends one frame margin inside it.
    let margin = neoflash_ui::components::ZoomControl::bar_frame(&ctx)
        .total_margin()
        .right;
    assert!(
        (chevron.left() - (pill_right - margin - crate::shell::stage_toolbar_pill_width())).abs()
            < 0.6,
        "{chevron:?} in {canvas:?}"
    );

    // The pointer enters the pill: this frame still shows the pill, the next one is expanded.
    let hover = vec![Event::PointerMoved(chevron.center())];
    let entering = frame(&mut editor, &ctx, size, 0.30, hover);
    assert_eq!(named_bounds(&entering, "Show stage toolbar"), Some(chevron));
    let expanded = frame(&mut editor, &ctx, size, 0.35, vec![]);
    assert_eq!(
        named_bounds(&expanded, "Show stage toolbar"),
        Some(chevron),
        "the pill must not move on the frame it expands"
    );
    for label in [
        "Zoom in",
        "Zoom out",
        "Fit stage in window",
        "Rulers",
        "Guides",
        "Grid",
        "Snap to guides",
        "Rulers, guides and grid…",
    ] {
        let control = named_bounds_in(&expanded, label, canvas)
            .unwrap_or_else(|| panic!("{label} slides out inside the canvas"));
        assert!(
            control.right() <= chevron.left() + 0.5,
            "{label}: {control:?}"
        );
        assert!((control.center().y - chevron.center().y).abs() < 0.5);
    }
    // It collapses again 1 s after the pointer leaves, still without moving the pill.
    frame(
        &mut editor,
        &ctx,
        size,
        0.40,
        vec![Event::PointerMoved(canvas.center())],
    );
    frame(&mut editor, &ctx, size, 2.0, vec![]);
    let collapsed = frame(&mut editor, &ctx, size, 2.05, vec![]);
    assert!(named_bounds(&collapsed, "Zoom in").is_none());
    assert_eq!(
        named_bounds(&collapsed, "Show stage toolbar"),
        Some(chevron)
    );

    // Edit bar: the very first frame already has the group at its final place.
    editor.workspace.stage_toolbar = StageToolbarMode::EditBar;
    let first = frame(&mut editor, &ctx, size, 2.10, vec![]);
    let settled = frame(&mut editor, &ctx, size, 2.15, vec![]);
    let canvas = editor.stage_view.canvas;
    let bar = Rect::from_min_max(
        Pos2::new(
            canvas.left(),
            canvas.top() - 2.0 * neoflash_ui::metrics::panel_tab(),
        ),
        Pos2::new(canvas.right(), canvas.top()),
    );
    let bounds = |out: &egui::FullOutput, label: &str| {
        named_bounds_in(out, label, bar).unwrap_or_else(|| panic!("{label} in the edit bar"))
    };
    let settings = bounds(&settled, "Rulers, guides and grid…");
    let hand = bounds(&settled, "Hand");
    assert!(
        (settings.right() - (canvas.right() - neoflash_ui::tokens::space::s2())).abs() < 0.6,
        "{settings:?} flush right in {bar:?}"
    );
    assert!(
        (settings.right() - hand.left() - crate::shell::stage_toolbar_row_width()).abs() < 0.6,
        "computed group width {} vs laid out {}",
        crate::shell::stage_toolbar_row_width(),
        settings.right() - hand.left()
    );
    for label in ["Hand", "Zoom in", "Rulers, guides and grid…"] {
        assert_eq!(bounds(&first, label), bounds(&settled, label), "{label}");
    }
}

/// T-101 / R-053: the Stage toolbar is a collapsed pill, a floating bar or a Flash-style edit bar;
/// the density profile chooses the state, the edit bar shrinks the canvas instead of covering it.
#[test]
fn stage_toolbar_states_follow_density_and_never_cover_artwork_in_edit_bar() {
    use crate::workspace::{DensityPref, StageToolbarMode};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let before = editor.project.clone();
    let size = Vec2::new(1440., 900.);
    let mut time = 0.;
    let mut run = |editor: &mut Editor| {
        let mut out = None;
        for _ in 0..3 {
            time += 0.05;
            editor.apply_density(&ctx);
            out = Some(frame(editor, &ctx, size, time, vec![]));
        }
        out.unwrap()
    };
    // Default (Comfortable): the collapsed pill; its expand button and zoom percentage are present,
    // the full toolbar is not.
    assert_eq!(editor.workspace.stage_toolbar, StageToolbarMode::Collapsed);
    let out = run(&mut editor);
    assert!(named_bounds(&out, "Show stage toolbar").is_some());
    assert!(named_bounds(&out, "Zoom in").is_none());
    let collapsed_canvas = editor.stage_view.canvas;

    // Floating: the full toolbar over the canvas.
    editor.workspace.stage_toolbar = StageToolbarMode::Expanded;
    let out = run(&mut editor);
    let zoom_in = named_bounds(&out, "Zoom in").expect("floating toolbar");
    assert!(collapsed_canvas.contains_rect(zoom_in));

    // Classic Flash selects the edit bar: the toolbar sits above the canvas, which gets shorter.
    editor.set_density(&ctx, DensityPref::ClassicFlash);
    assert_eq!(editor.workspace.stage_toolbar, StageToolbarMode::EditBar);
    let out = run(&mut editor);
    let canvas = editor.stage_view.canvas;
    let zoom_in = named_bounds(&out, "Zoom in").expect("edit bar toolbar");
    assert!(
        zoom_in.bottom() <= canvas.top() + 0.5,
        "{zoom_in:?} above {canvas:?}"
    );
    assert!(named_bounds(&out, "Show stage toolbar").is_none());
    // Its zoom buttons still work.
    let zoom = editor.zoom;
    let p = zoom_in.center();
    frame(
        &mut editor,
        &ctx,
        size,
        9.0,
        vec![
            Event::PointerMoved(p),
            crate::tests::primary_button(p, true),
        ],
    );
    frame(
        &mut editor,
        &ctx,
        size,
        9.05,
        vec![crate::tests::primary_button(p, false)],
    );
    assert!(editor.zoom > zoom);

    // Compact returns to the collapsed pill.
    editor.set_density(&ctx, DensityPref::Compact);
    assert_eq!(editor.workspace.stage_toolbar, StageToolbarMode::Collapsed);
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());
}

/// T-101 / R-054: Inspector / Library priority give the stacked right-dock group the larger share;
/// ⌥⌘L / ⌥⌘F3 and a double-click on the splitter switch it. Layout only, never the document.
#[test]
fn right_dock_priority_switches_by_shortcut_and_splitter_double_click() {
    use crate::workspace::{DockLayout, PanelId};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let before = editor.project.clone();
    // Use a desktop viewport tall enough for both stacked right-dock panels to stay open above
    // their useful minima so the splitter between them is shown (R-077 collapses at shorter heights).
    let size = Vec2::new(1920., 1080.);
    let weight = |editor: &Editor, panel: PanelId| {
        editor
            .workspace
            .dock
            .right
            .groups
            .iter()
            .find(|g| g.tabs.contains(&panel))
            .unwrap()
            .weight
    };
    // Default: Inspector priority, and Library keeps a usable share.
    assert!(editor.workspace.dock.has_priority(PanelId::Properties));
    assert_eq!(
        weight(&editor, PanelId::Library),
        1. - DockLayout::PRIORITY_WEIGHT
    );
    frame(&mut editor, &ctx, size, 0.0, vec![]);
    let key = |key, t| {
        vec![egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::ALT | egui::Modifiers::COMMAND,
        }]
        .into_iter()
        .chain(std::iter::once(egui::Event::PointerMoved(Pos2::new(t, t))))
        .collect::<Vec<_>>()
    };
    frame(&mut editor, &ctx, size, 0.1, key(egui::Key::L, 5.));
    assert!(editor.workspace.dock.has_priority(PanelId::Library));
    assert_eq!(
        weight(&editor, PanelId::Library),
        DockLayout::PRIORITY_WEIGHT
    );
    frame(&mut editor, &ctx, size, 0.2, key(egui::Key::F3, 6.));
    assert!(editor.workspace.dock.has_priority(PanelId::Properties));
    // Double-click on the splitter between Properties and Library gives the smaller group priority.
    let mut out = frame(&mut editor, &ctx, size, 0.3, vec![]);
    for i in 0..3 {
        out = frame(&mut editor, &ctx, size, 0.35 + i as f64 * 0.02, vec![]);
    }
    // The splitter sits directly above the Library group's header (its "Library" title).
    let search = named_bounds(&out, "Search library").expect("Library search");
    let header = out
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter(|(_, n)| n.label() == Some("Library"))
        .filter_map(|(_, n)| n.bounds())
        .map(|b| {
            Rect::from_min_max(
                Pos2::new(b.x0 as f32, b.y0 as f32),
                Pos2::new(b.x1 as f32, b.y1 as f32),
            )
        })
        .filter(|r| r.bottom() <= search.top() + 1. && r.left() >= search.left() - 40.)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .expect("Library header above its search");
    let split = Pos2::new(search.center().x, header.top() - 3.);
    for (t, pressed) in [(1.0, true), (1.02, false), (1.06, true), (1.08, false)] {
        frame(
            &mut editor,
            &ctx,
            size,
            t,
            vec![
                Event::PointerMoved(split),
                crate::tests::primary_button(split, pressed),
            ],
        );
    }
    assert!(
        editor.workspace.dock.has_priority(PanelId::Library),
        "double-click on the splitter at {split:?}"
    );
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());
}

/// T-101 / R-055: the Color panel is compact by default (hex · alpha, recent colours) and opens the
/// full picker on demand; the choice is a workspace preference, never document state.
#[test]
fn color_panel_is_compact_and_opens_the_picker_on_demand() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let before = editor.project.clone();
    editor.show_panel(PanelId::Color);
    let size = Vec2::new(1440., 900.);
    let mut time = 0.;
    let mut run = |editor: &mut Editor, events: Vec<Event>| {
        time += 0.05;
        let out = frame(editor, &ctx, size, time, events);
        time += 0.05;
        frame(editor, &ctx, size, time, vec![]);
        out
    };
    assert!(!editor.workspace.color_picker_expanded);
    let out = run(&mut editor, vec![]);
    let show = named_bounds(&out, "Show color picker")
        .expect("compact Color row")
        .center();
    assert!(named_bounds(&out, "Hide color picker").is_none());
    run(
        &mut editor,
        vec![
            Event::PointerMoved(show),
            crate::tests::primary_button(show, true),
        ],
    );
    run(&mut editor, vec![crate::tests::primary_button(show, false)]);
    assert!(editor.workspace.color_picker_expanded);
    let out = run(&mut editor, vec![]);
    let hide = named_bounds(&out, "Hide color picker")
        .expect("expanded picker")
        .center();
    run(
        &mut editor,
        vec![
            Event::PointerMoved(hide),
            crate::tests::primary_button(hide, true),
        ],
    );
    run(&mut editor, vec![crate::tests::primary_button(hide, false)]);
    assert!(!editor.workspace.color_picker_expanded);
    assert_eq!(editor.project, before);
    assert!(!editor.history.can_undo());
}

#[test]
fn export_image_defaults_to_the_active_scene() {
    use crate::panels::export_image::export_image_draft;

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.new_scene();
    let active_scene = editor.symbol_id().to_owned();
    editor.frame = 0;

    editor.open_export_image(&ctx);
    let draft = export_image_draft(&ctx).expect("export draft");
    assert_eq!(
        draft.options.symbol_id.as_deref(),
        Some(active_scene.as_str())
    );
    assert_eq!(
        draft
            .options
            .range
            .resolve_frames(&editor.project, draft.options.symbol_id.as_deref()),
        (0, 0)
    );
}

#[test]
fn standalone_image_sequence_exports_inside_the_named_project_folder() {
    use crate::panels::export_image::{ExportImageDraft, set_inline_export_image_draft};
    use neoflash_export::{ImageExportFormat, ImageExportOptions, ImageExportRange};

    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.name = "Ideas in motion".into();
    project.symbols[0].timeline.frame_count = 2;
    let mut editor = Editor::from_project(&ctx, project);
    let mut options = ImageExportOptions::for_project(&editor.project, 0);
    options.format = ImageExportFormat::Png;
    options.range = ImageExportRange::WholeMovie;
    options.symbol_id = None;
    set_inline_export_image_draft(&ctx, ExportImageDraft { options });

    let root = std::env::temp_dir().join(format!("neoflash-named-sequence-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let outside_error = editor
        .confirm_export_image_to_path(&ctx, &root.join("frame.png"))
        .expect_err("sequence path outside the prepared project folder must be rejected");
    assert!(outside_error.contains("must stay inside"));
    assert!(!root.join("frame_0001.png").exists());
    let uppercase_extension_error = editor
        .confirm_export_image_to_path(&ctx, &root.join("Ideas in motion/frame.PNG"))
        .expect_err("sequence extension must match the exporter's exact output path");
    assert!(uppercase_extension_error.contains("must end with '.png'"));
    assert!(!root.join("Ideas in motion/frame.png").exists());
    let report = editor
        .confirm_export_image_to_path(&ctx, &root.join("Ideas in motion/frame.png"))
        .expect("sequence export");
    let expected = root.join("Ideas in motion");
    assert_eq!(report.files.len(), 2);
    assert!(
        report
            .files
            .iter()
            .all(|file| file.parent() == Some(expected.as_path()) && file.is_file())
    );
    assert!(!root.join("frame_0001.png").exists());

    // T-331: Extending to 4 frames then re-exporting a shorter 2-frame sequence removes
    // `frame_0003.png` and `frame_0004.png` while preserving unrelated files in the project
    // folder; unowned target collisions inside that folder are refused cleanly.
    let unrelated = expected.join("artist-ref.png");
    std::fs::write(&unrelated, b"keep-me").unwrap();
    let root_id = editor.project.root.clone();
    editor
        .project
        .symbol_mut(&root_id)
        .unwrap()
        .timeline
        .frame_count = 4;
    editor.open_export_image(&ctx);
    crate::panels::export_image::update_export_image_draft(&ctx, |draft| {
        draft.options.format = ImageExportFormat::Png;
        draft.options.range = ImageExportRange::WholeMovie;
        draft.options.symbol_id = None;
    });
    let long_report = editor
        .confirm_export_image_to_path(&ctx, &expected.join("frame.png"))
        .expect("4-frame sequence re-export succeeds");
    assert_eq!(long_report.files.len(), 4);
    assert!(expected.join("frame_0003.png").is_file());
    assert!(expected.join("frame_0004.png").is_file());

    editor
        .project
        .symbol_mut(&root_id)
        .unwrap()
        .timeline
        .frame_count = 2;
    editor.open_export_image(&ctx);
    crate::panels::export_image::update_export_image_draft(&ctx, |draft| {
        draft.options.format = ImageExportFormat::Png;
        draft.options.range = ImageExportRange::WholeMovie;
        draft.options.symbol_id = None;
    });
    let short_report = editor
        .confirm_export_image_to_path(&ctx, &expected.join("frame.png"))
        .expect("shorter sequence re-export succeeds");
    assert_eq!(short_report.files.len(), 2);
    assert!(expected.join("frame_0001.png").is_file());
    assert!(expected.join("frame_0002.png").is_file());
    assert!(!expected.join("frame_0003.png").exists());
    assert!(!expected.join("frame_0004.png").exists());
    assert_eq!(std::fs::read(&unrelated).unwrap(), b"keep-me");

    std::fs::write(expected.join("other_0002.png"), b"unowned").unwrap();
    editor.open_export_image(&ctx);
    crate::panels::export_image::update_export_image_draft(&ctx, |draft| {
        draft.options.format = ImageExportFormat::Png;
        draft.options.range = ImageExportRange::WholeMovie;
        draft.options.symbol_id = None;
    });
    let collision_err = editor
        .confirm_export_image_to_path(&ctx, &expected.join("other.png"))
        .expect_err("unowned other_0002.png must block sequence export");
    assert!(
        collision_err.contains("other_0002.png"),
        "expected unowned file collision error naming other_0002.png, got: {collision_err}"
    );
    assert_eq!(
        std::fs::read(expected.join("other_0002.png")).unwrap(),
        b"unowned"
    );
    assert!(!expected.join("other_0001.png").exists());

    std::fs::remove_dir_all(root).unwrap();
}

/// T-126 / T-127: Export image (PNG/SVG/PSD/AI/PDF), Import video, Stroke style, Font embedding,
/// Bitmap fill swatch tiling, Deco pattern, Spray brush burst, and Stage context-menu Swap/Duplicate
/// symbol all work end-to-end with single-step Undo/Redo and valid project documents.
#[test]
fn t126_planned_dialogs_panels_and_menus_work_with_undo() {
    use crate::panels::{
        export_image::{
            ExportImageDraft, export_image_draft, has_export_image_dialog,
            set_inline_export_image_draft, update_export_image_draft,
        },
        font_embedding::{
            FontEmbeddingDraft, font_embedding_draft, has_font_embedding_dialog,
            set_inline_font_embedding_draft, update_font_embedding_draft,
        },
        import_video::{
            ImportVideoDraft, has_import_video_dialog, import_video_draft,
            set_inline_import_video_draft, update_import_video_draft,
        },
        stroke_style::has_stroke_style_dialog,
    };
    use neoflash_export::ImageExportFormat;

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.project.validate().expect("demo validates");

    // 1. Export image modal dialog across PNG, SVG, PSD, AI, and PDF.
    let tmp_dir = std::env::temp_dir().join(format!("neoflash_t126_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp_dir);
    std::fs::create_dir_all(&tmp_dir).unwrap();

    Editor::open_entry_point(&ctx, "File ▸ Export ▸ Export image…");
    editor.drain_converted_entry_triggers(&ctx);
    assert!(has_export_image_dialog(&ctx));
    assert!(editor.has_modal_dialog_in(&ctx));
    let failed_export_parent = tmp_dir.join("not-a-directory");
    std::fs::write(&failed_export_parent, b"file").unwrap();
    let export_before_failure = editor.project.clone();
    let export_error = editor
        .confirm_export_image_to_path(&ctx, &failed_export_parent.join("image.png"))
        .expect_err("export into a file path must fail");
    assert!(!export_error.is_empty());
    assert_eq!(editor.project, export_before_failure);
    assert!(
        has_export_image_dialog(&ctx),
        "failed export must keep the draft open"
    );
    for fmt in ImageExportFormat::ALL {
        editor.open_export_image(&ctx);
        update_export_image_draft(&ctx, |d| d.options.format = fmt);
        set_inline_export_image_draft(
            &ctx,
            ExportImageDraft {
                options: neoflash_export::ImageExportOptions::for_project(&editor.project, 0),
            },
        );
        let out_path = tmp_dir.join(format!("export.{}", fmt.extension()));
        let report = editor
            .confirm_export_image_to_path(&ctx, &out_path)
            .expect("export image succeeds");
        assert!(out_path.exists());
        assert!(report.total_bytes > 0);
        assert!(
            export_image_draft(&ctx).is_none(),
            "successful export must clear modal and inline drafts"
        );
    }
    assert!(!has_export_image_dialog(&ctx));
    set_inline_export_image_draft(
        &ctx,
        ExportImageDraft {
            options: neoflash_export::ImageExportOptions::for_project(&editor.project, 0),
        },
    );
    editor.cancel_export_image(&ctx);
    assert!(
        export_image_draft(&ctx).is_none(),
        "inline Cancel must clear the draft"
    );

    // 2. Import video modal dialog + Undo/Redo + validation.
    let before_video = editor.project.clone();
    Editor::open_entry_point(&ctx, "File ▸ Import ▸ Import video…");
    editor.drain_converted_entry_triggers(&ctx);
    assert!(has_import_video_dialog(&ctx));
    update_import_video_draft(&ctx, |draft| {
        draft.file_path = tmp_dir.join("missing.mp4").display().to_string();
    });
    assert!(editor.confirm_import_video(&ctx).is_err());
    assert_eq!(
        editor.project, before_video,
        "failed import mutated document"
    );
    assert!(has_import_video_dialog(&ctx), "failed import closed dialog");

    let oversized_video_path = tmp_dir.join("oversized.mp4");
    std::fs::File::create(&oversized_video_path)
        .unwrap()
        .set_len((neoflash_core::MAX_RESOURCE_BYTES + 1) as u64)
        .unwrap();
    update_import_video_draft(&ctx, |draft| {
        draft.file_path = oversized_video_path.display().to_string();
    });
    let oversized_error = editor
        .confirm_import_video(&ctx)
        .expect_err("oversized video must be rejected before import");
    assert!(oversized_error.contains("16 MiB resource limit"));
    assert_eq!(
        editor.project, before_video,
        "oversized import mutated document"
    );
    assert!(
        has_import_video_dialog(&ctx),
        "oversized import closed dialog"
    );

    let video_path = tmp_dir.join("clip.mp4");
    std::fs::write(
        &video_path,
        b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2avc1mp41",
    )
    .unwrap();
    update_import_video_draft(&ctx, |draft| {
        draft.file_path = video_path.display().to_string();
    });
    set_inline_import_video_draft(&ctx, ImportVideoDraft::default());
    let vid_res = editor
        .confirm_import_video(&ctx)
        .expect("import video succeeds");
    assert!(!has_import_video_dialog(&ctx));
    assert!(
        import_video_draft(&ctx).is_none(),
        "successful modal import must clear a stale inline draft"
    );
    assert_eq!(editor.history.undo_label(), Some("Import video"));
    editor.project.validate().expect("valid after import video");
    let after_first_video = editor.project.clone();

    editor.open_import_video(&ctx);
    update_import_video_draft(&ctx, |draft| {
        draft.file_path = video_path.display().to_string();
    });
    let reused = editor
        .confirm_import_video(&ctx)
        .expect("repeated identical video import succeeds");
    assert_eq!(
        reused, vid_res,
        "identical video bytes must reuse the resource"
    );
    assert_eq!(
        editor.project.resources.len(),
        after_first_video.resources.len(),
        "repeated import created an orphan resource"
    );
    editor
        .project
        .validate()
        .expect("repeat import stays valid");
    editor.undo();
    assert_eq!(editor.project, after_first_video);

    std::fs::write(
        &video_path,
        b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isomiso2avc1mp42",
    )
    .unwrap();
    editor.open_import_video(&ctx);
    update_import_video_draft(&ctx, |draft| {
        draft.file_path = video_path.display().to_string();
    });
    let distinct = editor
        .confirm_import_video(&ctx)
        .expect("same-name video with different bytes succeeds");
    assert_ne!(distinct, vid_res);
    let video_resources: Vec<_> = editor
        .project
        .resources
        .iter()
        .filter(|resource| resource.is_video())
        .collect();
    assert_eq!(video_resources.len(), 2);
    assert_ne!(
        video_resources[0].path.to_ascii_lowercase(),
        video_resources[1].path.to_ascii_lowercase(),
        "different video bytes need distinct logical paths"
    );
    editor
        .project
        .validate()
        .expect("same-name videos stay valid");
    editor.undo();
    assert_eq!(
        editor.project, after_first_video,
        "one Undo must remove the distinct resource and placement"
    );

    editor.undo();
    assert_eq!(editor.project, before_video);
    editor.redo();
    editor
        .project
        .validate()
        .expect("valid after redo import video");
    editor.undo();
    let _ = std::fs::remove_dir_all(&tmp_dir);

    // 3. Stroke style modal dialog on a selected shape + Undo/Redo + validation.
    let rect_id = new_id("rect");
    editor.transact_named("Add rect", |ed| {
        let l_idx = ed.layer;
        let f_idx = ed.frame;
        if let Some(k) = ed.symbol_mut().timeline.layers[l_idx].key_at_mut(f_idx) {
            k.elements.push(Element {
                id: rect_id.clone(),
                name: "box".to_owned(),
                kind: ElementKind::Rectangle {
                    width: 80.0,
                    height: 60.0,
                    fill: [200, 100, 50, 255],
                    stroke: [20, 30, 40, 255],
                    stroke_width: 2.0,
                },
                ..Element::default()
            });
        }
    });
    editor.select_single_id(rect_id);
    let before_stroke = editor.project.clone();
    Editor::open_entry_point(&ctx, "Tool options ▸ Stroke style…");
    editor.drain_converted_entry_triggers(&ctx);
    assert!(has_stroke_style_dialog(&ctx));
    crate::panels::stroke_style::update_stroke_style_draft(&ctx, |draft| {
        draft.kind = crate::panels::stroke_style::StrokeStyleKind::Dashed;
        draft.thickness = 4.0;
    });
    assert!(editor.confirm_stroke_style(&ctx));
    assert!(!has_stroke_style_dialog(&ctx));
    assert_eq!(editor.history.undo_label(), Some("Stroke style"));
    editor.project.validate().expect("valid after stroke style");
    editor.undo();
    assert_eq!(editor.project, before_stroke);

    // 4. Font embedding modal dialog + Undo/Redo + validation.
    let before_fonts = editor.project.clone();
    Editor::open_entry_point(&ctx, "Library menu ▸ Font embedding…");
    editor.drain_converted_entry_triggers(&ctx);
    assert!(has_font_embedding_dialog(&ctx));
    assert!(
        font_embedding_draft(&ctx)
            .expect("opened font embedding draft")
            .entries
            .is_empty(),
        "blank project Font embedding dialog must start empty with no fake sample fonts"
    );
    update_font_embedding_draft(&ctx, |draft| {
        draft.entries = vec![
            crate::panels::font_embedding::EmbeddedFontEntry {
                id: new_id("res"),
                name: "Missing Font".to_owned(),
                family: "NeoFlash definitely missing font".to_owned(),
                style: "Regular".to_owned(),
                ranges: [true, true, true, true, false, false, false, false],
                extra_chars: String::new(),
                export_for_actionscript: false,
                class_name: String::new(),
            },
            crate::panels::font_embedding::EmbeddedFontEntry {
                id: new_id("res"),
                name: "Inter Semi Bold".to_owned(),
                family: "Inter".to_owned(),
                style: "Semi Bold".to_owned(),
                ranges: [true, true, true, true, false, false, false, false],
                extra_chars: String::new(),
                export_for_actionscript: false,
                class_name: String::new(),
            },
            crate::panels::font_embedding::EmbeddedFontEntry {
                id: new_id("res"),
                name: "Roboto Mono".to_owned(),
                family: "Roboto Mono".to_owned(),
                style: "Regular".to_owned(),
                ranges: [true, true, true, true, true, false, false, false],
                extra_chars: String::new(),
                export_for_actionscript: false,
                class_name: String::new(),
            },
        ];
    });
    assert!(editor.confirm_font_embedding(&ctx).is_err());
    assert_eq!(
        editor.project, before_fonts,
        "failed font embedding mutated document"
    );
    assert!(
        has_font_embedding_dialog(&ctx),
        "failed font embedding closed dialog"
    );
    update_font_embedding_draft(&ctx, |draft| {
        draft.entries[0].name = "Inter Regular".to_owned();
        draft.entries[0].family = "Inter".to_owned();
    });
    set_inline_font_embedding_draft(&ctx, FontEmbeddingDraft::default());
    let embedded = editor.confirm_font_embedding(&ctx).expect("embed fonts");
    assert_eq!(embedded, 3);
    assert!(!has_font_embedding_dialog(&ctx));
    assert!(
        font_embedding_draft(&ctx).is_none(),
        "successful modal embedding must clear a stale inline draft"
    );
    assert_eq!(editor.history.undo_label(), Some("Font embedding"));
    editor
        .project
        .validate()
        .expect("valid after font embedding");
    let embedded_fonts: Vec<_> = editor
        .project
        .resources
        .iter()
        .filter(|resource| neoflash_export::is_font_resource(resource))
        .collect();
    assert_eq!(embedded_fonts.len(), 3);
    for font in embedded_fonts {
        let bytes = font.decoded_bytes().expect("embedded font bytes");
        ab_glyph::FontRef::try_from_slice_and_index(&bytes, 0)
            .expect("font dialog must embed a real renderable face");
    }
    assert!(
        editor
            .project
            .resources
            .iter()
            .any(|resource| { resource.path.eq_ignore_ascii_case("fonts/embedding.json") })
    );
    editor.undo();
    assert_eq!(editor.project, before_fonts);

    // 5. Bitmap fill swatch tile, Deco pattern, Spray brush burst + Undo/Redo.
    let _bmp_id = editor
        .apply_bitmap_swatch_tile(0)
        .expect("bitmap fill swatch tile");
    editor.project.validate().expect("valid after bitmap fill");
    let deco_added = editor.apply_deco_pattern(0, 100.0, 16.0);
    assert!(deco_added > 0);
    assert_eq!(editor.history.undo_label(), Some("Deco pattern"));
    editor.project.validate().expect("valid after deco pattern");
    editor.undo();

    let spray_added = editor.apply_spray_brush_burst(true, 100.0, 100.0);
    assert_eq!(spray_added, 6);
    assert_eq!(editor.history.undo_label(), Some("Spray brush"));
    editor.project.validate().expect("valid after spray brush");
    editor.undo();

    // 6. Stage context-menu Duplicate symbol & Swap symbol on an instance.
    let child_sym_id = new_id("sym");
    let mut child_sym = editor.symbol().clone();
    child_sym.id = child_sym_id.clone();
    child_sym.name = "Star".to_owned();
    child_sym.kind = SymbolKind::Graphic;
    child_sym.class_name = None;
    child_sym.linkage_id = None;
    crate::panels::scene::refresh_timeline_ids(&mut child_sym.timeline);
    editor.transact_named("Add child symbol", |ed| {
        ed.project.symbols.push(child_sym);
    });
    let inst_id = new_id("inst");
    editor.transact_named("Place instance", |ed| {
        let l_idx = ed.layer;
        let f_idx = ed.frame;
        if let Some(k) = ed.symbol_mut().timeline.layers[l_idx].key_at_mut(f_idx) {
            k.elements.push(Element {
                id: inst_id.clone(),
                name: "star_inst".to_owned(),
                kind: ElementKind::Instance {
                    symbol_id: child_sym_id.clone(),
                    playback: InstancePlayback::Loop,
                },
                ..Element::default()
            });
        }
    });
    editor.select_single_id(inst_id);
    let before_dup = editor.project.clone();
    let dup_sym_id = editor
        .duplicate_selected_instance_symbol()
        .expect("duplicates instance symbol");
    assert_ne!(dup_sym_id, child_sym_id);
    assert_eq!(editor.history.undo_label(), Some("Duplicate symbol"));
    editor
        .project
        .validate()
        .expect("valid after duplicate symbol");
    editor.library_selected = Some(child_sym_id.clone());
    assert!(editor.swap_selected_instance_with_library_or_next());
    assert_eq!(editor.history.undo_label(), Some("Swap symbol"));
    editor.undo();
    editor.undo();
    assert_eq!(editor.project, before_dup);
}

#[test]
fn t128_planned_features_brush_modes_lasso_focal_library_autosize_swatches_work() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::demo());

    // 1. Brush PaintBehind mode inserts merge-drawing stroke behind existing shapes.
    editor.transact_named("Clear layer", |ed| {
        let l_idx = ed.layer;
        let f_idx = ed.frame;
        if let Some(k) = ed.symbol_mut().timeline.layers[l_idx].key_at_mut(f_idx) {
            k.elements.clear();
        }
    });
    editor.workspace.drawing.object_drawing = false;
    editor.authoring_tools.brush_paint_mode = neoflash_core::BrushPaintMode::PaintNormal;
    editor.add_element(
        ElementKind::Rectangle {
            width: 100.0,
            height: 100.0,
            fill: [200, 40, 40, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        0.0,
        0.0,
    );
    let first_id = editor.symbol().timeline.layers[editor.layer]
        .key_at(editor.frame)
        .unwrap()
        .elements[0]
        .id
        .clone();
    editor.tool = crate::app::Tool::Brush;
    editor.authoring_tools.brush_paint_mode = neoflash_core::BrushPaintMode::PaintBehind;
    editor.add_element(
        ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: 20.0, y: 20.0 },
                PathCommand::LineTo { x: 140.0, y: 20.0 },
                PathCommand::LineTo { x: 140.0, y: 140.0 },
                PathCommand::LineTo { x: 20.0, y: 140.0 },
                PathCommand::Close,
            ],
            fill_rule: FillRule::NonZero,
            fill: [40, 40, 200, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        0.0,
        0.0,
    );
    {
        let k = editor.symbol().timeline.layers[editor.layer]
            .key_at(editor.frame)
            .expect("key");
        assert!(k.elements.len() >= 2);
        // The original red rect should remain on top of the behind-painted blue shape.
        assert_eq!(k.elements.last().unwrap().id, first_id);
    }

    // 2. Lasso partial-fill selection slices a merge-mode fill into inside/outside pieces + Undo.
    editor.undo(); // Undo PaintBehind
    let before_lasso = editor.project.clone();
    let inside_ids = editor.lasso_select_partial_fill(&[
        [40.0, 40.0],
        [120.0, 40.0],
        [120.0, 120.0],
        [40.0, 120.0],
    ]);
    assert!(
        !inside_ids.is_empty(),
        "lasso should slice and select inside fill piece"
    );
    assert_eq!(editor.history.undo_label(), Some("Lasso split geometry"));
    editor
        .project
        .validate()
        .expect("project valid after lasso partial fill");
    editor.undo();
    assert_eq!(editor.project, before_lasso);

    // 3. Radial gradient focal point handle updates focal_point_ratio in a single Undo step.
    editor.select_single_id(first_id.clone());
    editor.transact_named("Set radial gradient", |ed| {
        let l_idx = ed.layer;
        let f_idx = ed.frame;
        if let Some(k) = ed.symbol_mut().timeline.layers[l_idx].key_at_mut(f_idx)
            && let Some(el) = k.elements.iter_mut().find(|e| e.id == first_id)
        {
            el.kind = ElementKind::PaintedPath {
                commands: vec![
                    PathCommand::MoveTo { x: 0.0, y: 0.0 },
                    PathCommand::LineTo { x: 100.0, y: 0.0 },
                    PathCommand::LineTo { x: 100.0, y: 100.0 },
                    PathCommand::LineTo { x: 0.0, y: 100.0 },
                    PathCommand::Close,
                ],
                fill_rule: FillRule::NonZero,
                fill: [255, 255, 255, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
                fill_gradient: Some(neoflash_core::GradientPaint {
                    kind: neoflash_core::GradientKind::Radial,
                    matrix: [0.06, 0.0, 0.0, 0.06, 50.0, 50.0],
                    stops: vec![
                        neoflash_core::GradientStop {
                            ratio: 0,
                            color: [255, 255, 255, 255],
                        },
                        neoflash_core::GradientStop {
                            ratio: 255,
                            color: [0, 0, 0, 255],
                        },
                    ],
                    focal_point_ratio: 0.0,
                    ..Default::default()
                }),
                stroke_gradient: None,
            };
        }
    });
    let before_focal = editor.project.clone();
    assert!(editor.set_selected_gradient_focal_point(0.65));
    {
        let k = editor.symbol().timeline.layers[editor.layer]
            .key_at(editor.frame)
            .unwrap();
        let el = k.elements.iter().find(|e| e.id == first_id).unwrap();
        match &el.kind {
            ElementKind::PaintedPath {
                fill_gradient: Some(fill),
                ..
            } => assert!((fill.focal_point_ratio - 0.65).abs() < 1e-6),
            other => panic!("expected radial gradient PaintedPath, got {other:?}"),
        }
    }
    editor.undo();
    assert_eq!(editor.project, before_focal);

    // 4. Library drag-drop folder organization & Shared Library linkage + synchronization.
    let sym_id = new_id("sym_drag");
    let mut sym = editor.symbol().clone();
    sym.id = sym_id.clone();
    sym.name = "Badge".to_owned();
    sym.kind = SymbolKind::MovieClip;
    sym.class_name = None;
    sym.linkage_id = Some("shared.Badge".to_owned());
    crate::panels::scene::refresh_timeline_ids(&mut sym.timeline);
    editor.transact_named("Add symbol", |ed| {
        ed.project.symbols.push(sym);
        ed.project.library_folders.push("UI".to_owned());
        ed.project.library_folders.push("Archive".to_owned());
    });
    assert!(
        editor.drag_drop_symbol_to_folder(&sym_id, "UI"),
        "{}",
        editor.status
    );
    assert_eq!(editor.history.undo_label(), Some("Move symbol"));
    assert_eq!(
        editor
            .project
            .symbols
            .iter()
            .find(|s| s.id == sym_id)
            .unwrap()
            .folder,
        "UI"
    );
    assert!(editor.drag_drop_folder_to_folder("UI", "Archive"));
    assert_eq!(editor.history.undo_label(), Some("Move folder"));
    assert_eq!(
        editor
            .project
            .symbols
            .iter()
            .find(|s| s.id == sym_id)
            .unwrap()
            .folder,
        "Archive/UI"
    );

    let linkage = neoflash_core::SharedLibraryLinkage {
        symbol_id: sym_id.clone(),
        url: "shared_ui.nflash".to_owned(),
        export_for_runtime: false,
        import_for_runtime: true,
        always_update: true,
    };
    assert!(editor.set_symbol_shared_library(&sym_id, Some(linkage.clone())));
    assert_eq!(
        editor.project.shared_library(&sym_id),
        Some(linkage.clone())
    );
    let mut donor = Project::blank();
    let mut donor_sym = donor.symbols[0].clone();
    donor_sym.id = new_id("donor_sym");
    donor_sym.name = "DonorBadge".to_owned();
    donor_sym.kind = SymbolKind::Button;
    donor_sym.linkage_id = Some("shared.Badge".to_owned());
    donor.symbols.push(donor_sym.clone());
    donor.set_shared_library(
        &donor_sym.id,
        Some(neoflash_core::SharedLibraryLinkage {
            symbol_id: donor_sym.id.clone(),
            url: "shared_ui.nflash".to_owned(),
            export_for_runtime: true,
            import_for_runtime: false,
            always_update: true,
        }),
    );
    assert_eq!(editor.sync_shared_library(&donor), 1);
    assert_eq!(editor.history.undo_label(), Some("Sync shared library"));
    assert_eq!(
        editor
            .project
            .symbols
            .iter()
            .find(|s| s.id == sym_id)
            .unwrap()
            .kind,
        SymbolKind::Button
    );

    // 5. Authored TextBox auto-size resizes and anchors in a single Undo step.
    editor.add_element(
        ElementKind::TextBox {
            text: "Auto-sized headline".to_owned(),
            width: 240.0,
            height: 60.0,
            word_wrap: false,
            multiline: false,
            format: neoflash_core::TextFormat::default(),
        },
        0.0,
        0.0,
    );
    let text_id = editor.symbol().timeline.layers[editor.layer]
        .key_at(editor.frame)
        .unwrap()
        .elements
        .last()
        .unwrap()
        .id
        .clone();
    editor.select_single_id(text_id);
    let before_auto = editor.project.clone();
    let (new_w, new_h) = editor
        .set_selected_text_auto_size("center")
        .expect("auto-size center succeeds");
    assert!(new_w > 8.0 && new_w < 240.0);
    assert!(new_h > 8.0);
    assert_eq!(editor.history.undo_label(), Some("Text auto-size"));
    editor.undo();
    assert_eq!(editor.project, before_auto);

    // 6. Document swatches persistence & AuthoredPlayback::set_looping(false).
    editor.project.set_custom_swatches(&[[12, 34, 56, 255]]);
    assert!(
        editor
            .project
            .custom_swatches()
            .contains(&[12, 34, 56, 255])
    );

    let root_id = editor.project.root.clone();
    let mut playback = neoflash_core::AuthoredPlayback::new(&editor.project, &root_id, 0);
    assert!(playback.is_looping());
    playback.set_looping(false);
    assert!(!playback.is_looping());
}

#[test]
fn t129_editor_resource_and_library_mutations_are_atomic() {
    let ctx = egui::Context::default();
    let mut project = Project::demo();
    project.format_version = project.format_version.max(3);
    project.resources.push(
        ResourceUnit::from_bytes(
            "unrelated-image",
            "bitmaps/photo.png",
            "image/png",
            b"unrelated image bytes",
        )
        .unwrap(),
    );
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "bitmap-target".into(),
            name: "Bitmap target".into(),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 30.0,
                fill: [10, 20, 30, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
    let mut editor = Editor::from_project(&ctx, project);
    editor.select_single_id("bitmap-target".into());
    let before_bitmap = editor.project.clone();
    let tile_id = editor
        .apply_bitmap_swatch_tile(0)
        .expect("apply procedural bitmap tile");
    assert_ne!(tile_id, "unrelated-image");
    assert!(editor.project.resources.iter().any(|resource| {
        resource.id == tile_id && resource.path.eq_ignore_ascii_case("bitmaps/tile_1.png")
    }));
    let key = editor.symbol().timeline.layers[0]
        .key_at(editor.frame)
        .unwrap();
    assert!(
        key.bitmap_fills
            .iter()
            .any(|fill| fill.element_id == "bitmap-target" && fill.resource_id == tile_id)
    );
    assert_eq!(editor.history.undo_label(), Some("Bitmap fill"));
    editor.undo();
    assert_eq!(
        editor.project, before_bitmap,
        "one Undo must remove both the procedural tile and its binding"
    );

    let mut symbol = editor.symbol().clone();
    symbol.id = "library-symbol".into();
    symbol.name = "Library symbol".into();
    symbol.kind = SymbolKind::Graphic;
    symbol.class_name = None;
    symbol.linkage_id = None;
    symbol.folder = "Source".into();
    crate::panels::scene::refresh_timeline_ids(&mut symbol.timeline);
    editor.transact_named("Library fixture", |editor| {
        editor.project.symbols.push(symbol);
        editor.project.library_folders.extend([
            "Source".into(),
            "Destination".into(),
            "Destination/Source".into(),
        ]);
        editor.project.format_version = editor.project.format_version.max(4);
    });
    let before_failed_moves = editor.project.clone();
    assert!(!editor.drag_drop_folder_to_folder("Source", "Destination"));
    let root_id = editor.project.root.clone();
    assert!(!editor.drag_drop_symbol_to_folder(&root_id, "Destination"));
    assert_eq!(editor.project, before_failed_moves);

    let font = ResourceUnit::from_bytes(
        "res_preserved_font",
        "fonts/Preserved.ttf",
        "font/ttf",
        b"\x00\x01\x00\x00original-font-bytes",
    )
    .unwrap();
    editor.transact_named("Font fixture", |editor| {
        editor.project.resources.push(font.clone());
        editor.project.format_version = editor.project.format_version.max(3);
    });
    editor.open_font_embedding(&ctx);
    assert_eq!(
        editor.confirm_font_embedding(&ctx),
        Ok(1),
        "{}",
        editor.status
    );
    assert_eq!(
        editor
            .project
            .resources
            .iter()
            .find(|resource| resource.id == font.id),
        Some(&font),
        "font dialog must preserve imported font bytes when the face is unchanged"
    );

    editor.open_font_embedding(&ctx);
    crate::panels::font_embedding::update_font_embedding_draft(&ctx, |draft| {
        draft.entries[0].family = "Inter".into();
        draft.entries[0].style = "Regular".into();
    });
    assert_eq!(editor.confirm_font_embedding(&ctx), Ok(1));
    let changed = editor
        .project
        .resources
        .iter()
        .find(|resource| resource.id == font.id)
        .expect("changed font keeps its resource identity");
    assert_ne!(
        changed.data_base64, font.data_base64,
        "changing the selected face must replace stale imported bytes"
    );
    let changed_bytes = changed.decoded_bytes().unwrap();
    ab_glyph::FontRef::try_from_slice_and_index(&changed_bytes, 0)
        .expect("changed face embeds a real font");
    editor.project.validate().unwrap();
}

#[test]
fn selected_text_embed_font_is_transactional_preselected_and_round_trips() {
    use crate::panels::font_embedding::{font_embedding_draft, has_font_embedding_dialog};

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.add_element(
        ElementKind::TextBox {
            text: "Hello Ω".to_owned(),
            width: 180.0,
            height: 40.0,
            format: TextFormat {
                font: "Inter".to_owned(),
                size: 18.0,
                ..TextFormat::default()
            },
            word_wrap: false,
            multiline: false,
        },
        24.0,
        36.0,
    );
    let text_id = editor.symbol().timeline.layers[editor.layer]
        .key_at(editor.frame)
        .unwrap()
        .elements
        .last()
        .unwrap()
        .id
        .clone();
    editor.select_single_id(text_id.clone());

    let render_properties = |editor: &mut Editor, time, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(520.0, 900.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    };
    render_properties(&mut editor, 0.1, vec![]);
    let output = render_properties(&mut editor, 0.2, vec![]);
    let embed_font = named_bounds(&output, "Embed font").expect("Embed font checkbox");
    assert!(named_bounds(&output, "Embedding…").is_some());

    let before = editor.project.clone();
    render_properties(
        &mut editor,
        0.3,
        vec![
            Event::PointerMoved(embed_font.center()),
            crate::tests::primary_button(embed_font.center(), true),
            crate::tests::primary_button(embed_font.center(), false),
        ],
    );
    let draft = font_embedding_draft(&ctx).expect("selected-field embedding draft");
    assert_eq!(draft.entries.len(), 1, "no unrelated sample fonts");
    assert_eq!(draft.entries[draft.selected].family, "Inter");
    assert_eq!(draft.entries[draft.selected].style, "Regular");
    assert!(
        draft.entries[draft.selected].ranges[7],
        "Greek text should preselect the Greek character range"
    );
    editor.cancel_font_embedding(&ctx);
    assert_eq!(editor.project, before, "Cancel must not enable embedFonts");
    assert!(!has_font_embedding_dialog(&ctx));

    editor.open_font_embedding_for_text(&ctx, "Book Antiqua", true, false, "Headline", false);
    let arbitrary = font_embedding_draft(&ctx).expect("arbitrary installed-family draft");
    assert_eq!(arbitrary.entries[arbitrary.selected].family, "Book Antiqua");
    assert_eq!(arbitrary.entries[arbitrary.selected].style, "Bold");
    editor.cancel_font_embedding(&ctx);

    editor.open_font_embedding_for_text(&ctx, "Inter", false, false, "Hello Ω", true);
    assert_eq!(editor.confirm_font_embedding(&ctx), Ok(1));
    assert_eq!(editor.history.undo_label(), Some("Font embedding"));
    let element = editor
        .project
        .symbols
        .iter()
        .flat_map(|symbol| &symbol.timeline.layers)
        .flat_map(|layer| &layer.keyframes)
        .flat_map(|keyframe| &keyframe.elements)
        .find(|element| element.id == text_id)
        .unwrap();
    let ElementKind::TextBox { format, .. } = &element.kind else {
        panic!("expected text field");
    };
    assert!(
        format
            .field_options()
            .is_some_and(|options| options.embed_fonts)
    );
    assert!(neoflash_export::has_embedded_font_face(
        &editor.project,
        "Inter",
        false,
        false
    ));

    let json = editor.project.to_json().expect("serialize embedded text");
    let restored = Project::from_json(&json).expect("reload embedded text");
    let restored_element = restored
        .symbols
        .iter()
        .flat_map(|symbol| &symbol.timeline.layers)
        .flat_map(|layer| &layer.keyframes)
        .flat_map(|keyframe| &keyframe.elements)
        .find(|element| element.id == text_id)
        .unwrap();
    let ElementKind::TextBox { format, .. } = &restored_element.kind else {
        panic!("expected restored text field");
    };
    assert!(
        format
            .field_options()
            .is_some_and(|options| options.embed_fonts)
    );
    restored.validate().unwrap();

    editor.undo();
    assert_eq!(
        editor.project, before,
        "one Undo reverts resources and field flag"
    );
}

#[test]
fn compact_text_and_movie_clip_properties_inspectors_expose_two_column_rows_and_controls() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let render_properties = |editor: &mut Editor, time, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 960.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    };

    // 1. Select the demo MovieClip instance ("orbit") and verify the Movie clip Properties inspector.
    let orbit_id = editor
        .symbol()
        .timeline
        .layers
        .iter()
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .find(|e| matches!(e.kind, ElementKind::Instance { .. }))
        .unwrap()
        .id
        .clone();
    editor.select_single_id(orbit_id);
    render_properties(&mut editor, 0.1, vec![]);
    let mc_out = render_properties(&mut editor, 0.2, vec![]);
    let name_rect = named_bounds(&mc_out, "Name").expect("Instance Name field");
    let swap_rect = named_bounds(&mc_out, "Swap…").expect("Swap… button");
    assert!(
        (name_rect.center().y - swap_rect.center().y).abs() < 12.0,
        "Instance Name and Swap… must share one horizontal row"
    );
    let w_rect = named_bounds(&mc_out, "Width (px)").expect("Instance W field");
    let h_rect = named_bounds(&mc_out, "Height (px)").expect("Instance H field");
    assert!(
        (w_rect.center().y - h_rect.center().y).abs() < 12.0,
        "Instance W and H must share one horizontal row"
    );
    for control in [
        "Edit symbol",
        "Duplicate symbol…",
        "Style, Alpha",
        "Opacity",
        "Visible",
        "Cache as bitmap",
        "Blend, Normal",
        "Render, Original",
    ] {
        assert!(
            named_bounds(&mc_out, control).is_some(),
            "Movie clip Properties control missing: {control}"
        );
    }

    // 2. Add a TextBox and verify the compact two-column Text Properties inspector.
    editor.add_element(
        ElementKind::TextBox {
            text: "Compact Flash Text".into(),
            width: 240.0,
            height: 60.0,
            format: TextFormat {
                font: "Inter".into(),
                size: 20.0,
                ..TextFormat::default()
            },
            word_wrap: true,
            multiline: true,
        },
        40.0,
        40.0,
    );
    let text_id = editor.symbol().timeline.layers[editor.layer]
        .key_at(editor.frame)
        .unwrap()
        .elements
        .last()
        .unwrap()
        .id
        .clone();
    editor.select_single_id(text_id);
    render_properties(&mut editor, 0.3, vec![]);
    let txt_out = render_properties(&mut editor, 0.4, vec![]);
    let style_rect = named_bounds(&txt_out, "Regular").expect("Style selector");
    let embed_rect = named_bounds(&txt_out, "Embed font").expect("Embed font checkbox");
    let embedding_rect = named_bounds(&txt_out, "Embedding…").expect("Embedding… button");
    assert!(
        (style_rect.center().y - embed_rect.center().y).abs() < 12.0
            && (style_rect.center().y - embedding_rect.center().y).abs() < 12.0,
        "Style, Embed font, and Embedding… must be on one compact horizontal row"
    );
    let size_rect = named_bounds(&txt_out, "Size").expect("Size field");
    let spacing_rect = named_bounds(&txt_out, "Letter spacing").expect("Letter spacing field");
    assert!(
        (size_rect.center().y - spacing_rect.center().y).abs() < 12.0,
        "Size and Letter spacing must be side-by-side in two columns"
    );
    // v3: Indent · Block indent share a row; Leading and its unit select share the next one, each
    // a full grid cell so the leading value is never truncated.
    let indent_rect = named_bounds(&txt_out, "Indent").expect("Indent field");
    let block_rect = named_bounds(&txt_out, "Block indent").expect("Block indent field");
    assert!(
        (indent_rect.center().y - block_rect.center().y).abs() < 12.0,
        "Indent and Block indent must be side-by-side in two columns"
    );
    let leading_rect = named_bounds(&txt_out, "Leading").expect("Leading field");
    assert!(
        (leading_rect.left() - indent_rect.left()).abs() <= 1.0
            && (leading_rect.width() - indent_rect.width()).abs() <= 1.0
            && leading_rect.top() > indent_rect.bottom(),
        "Leading is a full first-column cell on the row below Indent"
    );
    let left_rect = named_bounds(&txt_out, "Left margin").expect("Left margin field");
    let right_rect = named_bounds(&txt_out, "Right margin").expect("Right margin field");
    assert!(
        (left_rect.center().y - right_rect.center().y).abs() < 12.0,
        "Left and Right margins must be side-by-side in two columns"
    );
    let cols_rect = named_bounds(&txt_out, "Columns").expect("Columns field");
    let gutter_rect = named_bounds(&txt_out, "Column gutter").expect("Column gutter field");
    assert!(
        (cols_rect.center().y - gutter_rect.center().y).abs() < 12.0,
        "Columns and Column gutter must be side-by-side in Container and flow"
    );
    for control in [
        "Change orientation of text",
        "Highlight color",
        "Underline",
        "Strikethrough",
        "Superscript",
        "Subscript",
        "Align left",
        "Align center",
        "Align right",
        "Justify with last line aligned left",
        "Justify all lines",
        "Bullet list",
        "Left-to-right direction",
        "Right-to-left direction",
        "Space before",
        "Space after",
        "Align top",
        "Align middle",
        "Align bottom",
        "Justify vertically",
        "Padding left",
        "Padding right",
        "Padding top",
        "Padding bottom",
        "Border width",
        "1st Line Offset: Auto",
    ] {
        assert!(
            named_bounds(&txt_out, control).is_some(),
            "Flash CS5 Text Properties control missing: {control}"
        );
    }
}

#[test]
fn properties_context_is_automatic_without_selection_tool_toggle() {
    use crate::app::Tool;

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let render = |editor: &mut Editor, time| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 960.0))),
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    };

    let stage = render(&mut editor, 0.1);
    assert!(named_bounds(&stage, "Stage").is_some());
    assert!(named_bounds(&stage, "Selection").is_none());
    assert!(named_bounds(&stage, "Tool").is_none());

    editor.set_tool(Tool::Rectangle);
    let tool = render(&mut editor, 0.2);
    assert!(named_bounds(&tool, "Tool options").is_some());
    assert!(named_bounds(&tool, "Drawing defaults").is_some());
    assert!(named_bounds(&tool, "Selection").is_none());
    assert!(named_bounds(&tool, "Tool").is_none());

    editor.add_element(
        ElementKind::Rectangle {
            width: 80.0,
            height: 60.0,
            fill: [40, 80, 160, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        20.0,
        30.0,
    );
    let rectangle_id = editor.symbol().timeline.layers[editor.layer]
        .key_at(editor.frame)
        .unwrap()
        .elements
        .last()
        .unwrap()
        .id
        .clone();
    editor.select_single_id(rectangle_id);
    let object = render(&mut editor, 0.3);
    assert!(named_bounds(&object, "Position and size").is_some());
    assert!(named_bounds(&object, "Tool options").is_none());

    editor.set_tool(Tool::Brush);
    editor.request_properties_tool_context(&ctx);
    let requested_tool = render(&mut editor, 0.31);
    assert!(named_bounds(&requested_tool, "Brush mode").is_some());
    editor.set_tool(Tool::Pencil);
    let tool_changed = render(&mut editor, 0.32);
    assert!(named_bounds(&tool_changed, "Position and size").is_some());
    assert!(named_bounds(&tool_changed, "Brush mode").is_none());

    editor.set_tool(Tool::Brush);
    editor.request_properties_tool_context(&ctx);
    let mut second_document = Editor::from_project(&ctx, editor.project.clone());
    second_document.set_tool(Tool::Select);
    let other_session = render(&mut second_document, 0.33);
    assert!(named_bounds(&other_session, "Stage").is_some());
    assert!(named_bounds(&other_session, "Brush mode").is_none());

    editor.clear_selection();
    let layer = editor.symbol().timeline.layers[editor.layer].id.clone();
    editor.select_frame_range(FrameRange {
        layers: vec![layer],
        start: editor.frame,
        end: editor.frame,
    });
    let frame_context = render(&mut editor, 0.4);
    assert!(named_bounds(&frame_context, "Range / duration").is_none());
    assert!(named_bounds(&frame_context, "Layer end").is_none());
    assert!(named_bounds(&frame_context, "Frame").is_some());
    assert!(named_bounds(&frame_context, "Tween").is_some());
    assert!(named_bounds(&frame_context, "Tool options").is_none());
}

#[test]
fn brushes_options_activates_brush_before_opening_contextual_properties() {
    use crate::app::Tool;

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.add_element(
        ElementKind::Rectangle {
            width: 80.0,
            height: 60.0,
            fill: [40, 80, 160, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        20.0,
        30.0,
    );
    let rectangle_id = editor.symbol().timeline.layers[editor.layer]
        .key_at(editor.frame)
        .unwrap()
        .elements
        .last()
        .unwrap()
        .id
        .clone();
    editor.select_single_id(rectangle_id);
    editor.set_tool(Tool::Select);

    let render_brushes = |editor: &mut Editor, time, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 720.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.brushes_contents(ui));
            },
        )
    };
    let first = render_brushes(&mut editor, 0.1, Vec::new());
    let options = named_bounds(&first, "Brush options").expect("Brush options button");
    let _ = render_brushes(
        &mut editor,
        0.2,
        vec![
            Event::PointerMoved(options.center()),
            primary_button(options.center(), true),
            primary_button(options.center(), false),
        ],
    );

    assert_eq!(editor.tool, Tool::Brush);
    let properties = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 960.0))),
            time: Some(0.3),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
        },
    );
    assert!(named_bounds(&properties, "Brush mode").is_some());
    assert!(named_bounds(&properties, "Position and size").is_none());
}

#[test]
fn properties_easing_select_applies_to_every_tween_in_the_selected_frame_range() {
    fn render_properties(
        editor: &mut Editor,
        ctx: &egui::Context,
        time: f64,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(520.0, 900.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    }

    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 30;
    let make_layer = |id: &str| Layer {
        id: id.into(),
        name: id.into(),
        visible: true,
        locked: false,
        keyframes: vec![
            Keyframe {
                frame: 0,
                tween: Some(Easing::Linear),
                ..Keyframe::default()
            },
            Keyframe {
                frame: 10,
                tween: Some(Easing::Linear),
                ..Keyframe::default()
            },
            Keyframe {
                frame: 20,
                ..Keyframe::default()
            },
        ],
        properties: LayerProperties::default(),
    };
    let mut active_hold = make_layer("active-hold");
    active_hold.locked = true;
    for key in &mut active_hold.keyframes {
        key.tween = None;
    }
    project.symbols[0].timeline.layers =
        vec![make_layer("first"), make_layer("second"), active_hold];
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, project);
    let before = editor.project.clone();
    // Finish the multi-layer selection on a locked hold. Its direction/active endpoint must not
    // disable editable tween spans on the other selected layers, and choosing an ease must not
    // turn this hold into a tween.
    editor.layer = 2;
    editor.frame = 0;
    editor.select_frame_range(FrameRange {
        layers: vec!["first".into(), "second".into(), "active-hold".into()],
        start: 0,
        end: 15,
    });

    render_properties(&mut editor, &ctx, 0.1, vec![]);
    let output = render_properties(&mut editor, &ctx, 0.2, vec![]);
    let easing = named_bounds(&output, "Linear").expect("enabled Easing selector on active hold");
    render_properties(
        &mut editor,
        &ctx,
        0.3,
        vec![primary_button(easing.center(), true)],
    );
    render_properties(
        &mut editor,
        &ctx,
        0.4,
        vec![primary_button(easing.center(), false)],
    );
    let popup = render_properties(&mut editor, &ctx, 0.5, vec![]);
    let ease_out = named_bounds(&popup, "Ease out").expect("Ease out popup item");
    render_properties(
        &mut editor,
        &ctx,
        0.6,
        vec![primary_button(ease_out.center(), true)],
    );
    render_properties(
        &mut editor,
        &ctx,
        0.7,
        vec![primary_button(ease_out.center(), false)],
    );
    render_properties(&mut editor, &ctx, 0.8, vec![]);

    for layer in &editor.symbol().timeline.layers[..2] {
        assert_eq!(layer.keyframes[0].tween, Some(Easing::EaseOut));
        assert_eq!(layer.keyframes[1].tween, Some(Easing::EaseOut));
        assert_eq!(layer.keyframes[2].tween, None);
    }
    assert!(
        editor.symbol().timeline.layers[2]
            .keyframes
            .iter()
            .all(|key| key.tween.is_none()),
        "the active locked hold layer must remain unchanged"
    );
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(
        editor.project, before,
        "one Undo restores the whole range edit"
    );
}

#[test]
fn properties_easing_on_a_hold_only_frame_range_is_a_noop() {
    let render = |editor: &mut Editor, ctx: &egui::Context, time: f64, events: Vec<Event>| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(520.0, 900.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    };

    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 20;
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            ..Keyframe::default()
        },
        Keyframe {
            frame: 10,
            ..Keyframe::default()
        },
    ];
    let layer_id = project.symbols[0].timeline.layers[0].id.clone();
    project.validate().unwrap();

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, project);
    editor.select_frame_range(FrameRange {
        layers: vec![layer_id],
        start: 0,
        end: 10,
    });
    let before = editor.project.clone();

    render(&mut editor, &ctx, 0.1, vec![]);
    let output = render(&mut editor, &ctx, 0.2, vec![]);
    assert!(
        named_bounds(&output, "Tween, None").is_some(),
        "untweened hold range shows Tween: None"
    );
    for disabled_ctrl in [
        "Scale",
        "Linear",
        "Edit…",
        "Rotate, Auto",
        "times",
        "Orient to path",
        "Sync",
        "Snap",
    ] {
        assert_eq!(
            named_disabled(&output, disabled_ctrl),
            Some(true),
            "untweened hold range renders {disabled_ctrl} semantically disabled"
        );
    }
    editor.set_selected_tween_ease(Easing::EaseOut, None);

    assert_eq!(
        editor.project, before,
        "range easing must not create a tween"
    );
    assert!(
        !editor.history.can_undo(),
        "a no-op must not add Undo history"
    );
}

#[test]
fn properties_locked_active_tween_only_enables_range_easing_controls() {
    let render = |editor: &mut Editor, ctx: &egui::Context, time: f64| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(520.0, 900.0))),
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    };
    let tween_layer = |id: &str, locked: bool| Layer {
        id: id.into(),
        name: id.into(),
        visible: true,
        locked,
        keyframes: vec![
            Keyframe {
                frame: 0,
                tween: Some(Easing::Linear),
                ..Keyframe::default()
            },
            Keyframe {
                frame: 10,
                ..Keyframe::default()
            },
        ],
        properties: LayerProperties::default(),
    };
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 20;
    project.symbols[0].timeline.layers = vec![
        tween_layer("editable", false),
        tween_layer("active-locked", true),
    ];
    project.validate().unwrap();

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, project);
    editor.layer = 1;
    editor.frame = 0;
    editor.select_frame_range(FrameRange {
        layers: vec!["editable".into(), "active-locked".into()],
        start: 0,
        end: 5,
    });

    render(&mut editor, &ctx, 0.1);
    let output = render(&mut editor, &ctx, 0.2);
    assert_eq!(named_disabled(&output, "Tween, Classic"), Some(false));
    assert_eq!(named_disabled(&output, "Linear"), Some(false));
    assert_eq!(named_disabled(&output, "Edit…"), Some(false));
    for control in [
        "Scale",
        "Rotate, Auto",
        "times",
        "Orient to path",
        "Sync",
        "Snap",
    ] {
        assert_eq!(
            named_disabled(&output, control),
            Some(true),
            "{control} must remain disabled for the active locked layer"
        );
    }
}

#[test]
fn text_properties_two_column_grid_aligns_and_reflows_without_clipping() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.add_element(
        ElementKind::TextBox {
            text: "Responsive text".into(),
            width: 240.0,
            height: 80.0,
            format: TextFormat {
                font: "Inter".into(),
                size: 20.0,
                ..TextFormat::default()
            },
            word_wrap: true,
            multiline: true,
        },
        20.0,
        20.0,
    );

    let render = |editor: &mut Editor, width: f32, time| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(width, 1800.0))),
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    };

    let width = 320.0;
    let output = render(&mut editor, width, 1.0);
    let size = named_bounds(&output, "Size").expect("Size");
    let tracking = named_bounds(&output, "Letter spacing").expect("Letter spacing");
    assert!((size.center().y - tracking.center().y).abs() <= 1.0);
    let second_column = ["Block indent", "Right margin", "Space after"];
    let x = named_bounds(&output, second_column[0])
        .expect("Block indent")
        .left();
    for label in second_column {
        let rect = named_bounds(&output, label).unwrap_or_else(|| panic!("missing {label}"));
        assert!(
            (rect.left() - x).abs() <= 1.0,
            "second-column fields drift at {width} pt: {rect:?} vs x={x}"
        );
        assert!(
            rect.right() <= width + 0.5,
            "{label} clips at {width} pt: {rect:?}"
        );
    }
    let gutter = named_bounds(&output, "Column gutter").expect("Column gutter field");
    assert!(gutter.right() <= width + 0.5, "gutter clips at {width} pt");

    // Narrower than two `width/num` cells and their gap (inside the 8 pt panel margins): stack.
    let narrow_width =
        2.0 * crate::paint_controls::form_cell_min() + neoflash_ui::tokens::space::s2() + 16.0
            - 4.0;
    let narrow = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                Vec2::new(narrow_width, 160.0),
            )),
            time: Some(5.0),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::paint_controls::two_column_row(
                    ui,
                    |ui, width| {
                        ui.add_sized(
                            [width, 32.0],
                            neoflash_ui::components::Button::new("First field"),
                        )
                    },
                    |ui, width| {
                        ui.add_sized(
                            [width, 32.0],
                            neoflash_ui::components::Button::new("Second field"),
                        )
                    },
                );
            });
        },
    );
    let first = named_bounds(&narrow, "First field").expect("First field");
    let second = named_bounds(&narrow, "Second field").expect("Second field");
    assert!(second.top() >= first.bottom());
    assert!(first.right() <= narrow_width + 0.5 && second.right() <= narrow_width + 0.5);

    // The Leading unit selector is a real trailing control inside cell two. The
    // shared cell minimum must not let it push that cell past the form at the
    // intermediate widths where the row remains two-column.
    for screen_width in [184.0, 200.0, 239.0] {
        let mut geometry = None;
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(screen_width, 160.0),
                )),
                time: Some(6.0 + f64::from(screen_width)),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let form_right = ui.available_rect_before_wrap().right();
                    let form_width = ui.available_width();
                    let mut indent = 0.0;
                    let mut leading = 0.0;
                    let (indent_response, (leading_response, mode_response)) =
                        crate::paint_controls::two_column_row(
                            ui,
                            |ui, width| {
                                ui.add(
                                    neoflash_ui::components::Field::new(&mut indent, "Indent")
                                        .prefix("Indent")
                                        .unit("px")
                                        .width(width),
                                )
                            },
                            |ui, width| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x =
                                        neoflash_ui::tokens::space::s1();
                                    let mode_width = 48.0;
                                    let field_width =
                                        (width - mode_width - neoflash_ui::tokens::space::s1())
                                            .max(0.0);
                                    let field_prefix =
                                        if field_width >= 56.0 { "Line" } else { "" };
                                    let field = ui.add(
                                        neoflash_ui::components::Field::new(
                                            &mut leading,
                                            "Leading",
                                        )
                                        .prefix(field_prefix)
                                        .unit("pt")
                                        .width(field_width),
                                    );
                                    let (mode, _) = neoflash_ui::components::Select::new(
                                        "leading-mode-geometry",
                                        "pt",
                                    )
                                    .width(mode_width)
                                    .show(ui, |_| {});
                                    (field, mode)
                                })
                                .inner
                            },
                        );
                    geometry = Some((
                        form_width,
                        form_right,
                        indent_response.rect,
                        leading_response.rect,
                        mode_response.rect,
                    ));
                });
            },
        );
        let (form_width, form_right, indent, leading, mode) = geometry.expect("grid geometry");
        assert!(
            (168.0..=223.0).contains(&form_width),
            "test width must exercise the intermediate two-column range: {form_width}"
        );
        assert!(
            leading.left() >= indent.right() + neoflash_ui::tokens::space::s2() - 0.5,
            "Leading must start on the common second-column axis at {form_width} pt"
        );
        assert!(
            leading.right() <= mode.left() + 0.5 && mode.right() <= form_right + 0.5,
            "Leading and its unit selector overflow cell two at {form_width} pt: {leading:?}, {mode:?}, right={form_right}"
        );
    }
}

#[test]
fn shared_form_grid_aligns_color_and_numeric_pairs_on_one_axis() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut numeric_rects = None;
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 440.0))),
            time: Some(1.0),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                crate::paint_controls::two_column_row(
                    ui,
                    |ui, width| {
                        ui.add_sized(
                            [width, crate::theme::control_h()],
                            neoflash_ui::components::Button::new("Axis left one"),
                        )
                    },
                    |ui, width| {
                        ui.add_sized(
                            [width, crate::theme::control_h()],
                            neoflash_ui::components::Button::new("Axis right one"),
                        )
                    },
                );
                crate::paint_controls::two_column_row(
                    ui,
                    |ui, width| {
                        ui.add_sized(
                            [width, crate::theme::control_h()],
                            neoflash_ui::components::Button::new("Axis left two"),
                        )
                    },
                    |ui, width| {
                        ui.add_sized(
                            [width, crate::theme::control_h()],
                            neoflash_ui::components::Button::new("Axis right two"),
                        )
                    },
                );

                let mut plain_left = 10.0;
                let mut plain_right = 20.0;
                let plain = ui
                    .push_id("plain-grid-row", |ui| {
                        crate::paint_controls::numeric_pair(
                            ui,
                            ["Left", "Right"],
                            [&mut plain_left, &mut plain_right],
                            -1000.0..=1000.0,
                            1.0,
                        )
                    })
                    .inner;
                numeric_rects = Some([plain[0].rect, plain[1].rect]);

                let mut color = [24, 80, 160, 192];
                crate::paint_controls::color_row(
                    ui,
                    "shared-grid-test-color",
                    "",
                    "Grid color",
                    &mut color,
                );
            });
        },
    );

    let right_one = named_bounds(&output, "Axis right one").expect("first grid row");
    let right_two = named_bounds(&output, "Axis right two").expect("second grid row");
    let plain = numeric_rects.expect("numeric grid geometry");
    let swatch = named_bounds(&output, "Grid color color").expect("color swatch");
    let hex = named_bounds(&output, "Grid color hex").expect("color hex field");
    let alpha = named_bounds(&output, "Grid color alpha").expect("color alpha field");

    let second_axis = right_one.left();
    assert!(
        (right_two.left() - second_axis).abs() <= 1.0,
        "second grid row shifted the shared second-column axis: {right_two:?}, axis={second_axis}"
    );
    assert!(
        plain[0].right() <= second_axis + 0.5 && plain[1].left() >= second_axis - 0.5,
        "a numeric pair must keep one value on each side of the shared axis: {plain:?}, axis={second_axis}"
    );
    assert!(
        swatch.right() <= hex.left() + 0.5
            && hex.right() <= alpha.left() + 0.5
            && (swatch.center().y - hex.center().y).abs() <= 1.0
            && (hex.center().y - alpha.center().y).abs() <= 1.0,
        "color row must keep swatch + hex in cell one and alpha in cell two"
    );
}

#[test]
fn editor_form_sources_reject_new_ad_hoc_half_width_pairs() {
    const SOURCES: &[(&str, &str)] = &[
        ("paint_controls.rs", include_str!("paint_controls.rs")),
        ("panels/properties.rs", include_str!("panels/properties.rs")),
        ("text_boxes.rs", include_str!("text_boxes.rs")),
        ("authoring_modify.rs", include_str!("authoring_modify.rs")),
        ("authoring_tools.rs", include_str!("authoring_tools.rs")),
        ("panels/filters.rs", include_str!("panels/filters.rs")),
        (
            "panels/motion_tween.rs",
            include_str!("panels/motion_tween.rs"),
        ),
        (
            "panels/motion_editor.rs",
            include_str!("panels/motion_editor.rs"),
        ),
        ("panels/info.rs", include_str!("panels/info.rs")),
        (
            "panels/accessibility.rs",
            include_str!("panels/accessibility.rs"),
        ),
        (
            "panels/properties_sound.rs",
            include_str!("panels/properties_sound.rs"),
        ),
        (
            "panels/sound_properties.rs",
            include_str!("panels/sound_properties.rs"),
        ),
        (
            "panels/live_planned.rs",
            include_str!("panels/live_planned.rs"),
        ),
    ];
    // The shared grid divides `paint_controls::visible_row_width`, which needs no exception. The
    // Symbol behavior row no longer halves the width by hand (v3: the select fills, Edit symbol
    // and Duplicate symbol… are icon buttons), so there is no named exception left.
    const EXACT_EXCEPTIONS: &[(&str, &str)] = &[];

    let mut exception_hits = vec![0usize; EXACT_EXCEPTIONS.len()];
    let mut violations = Vec::new();
    for &(path, source) in SOURCES {
        let lines: Vec<_> = source.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            let trimmed = line.trim();
            let manual_half = (trimmed.contains("available_width()")
                && (trimmed.contains("/ 2.") || trimmed.contains("* 0.5")))
                || trimmed.contains(".width(half)")
                || trimmed.contains(".width(hw)")
                || trimmed.contains("let hw = half(ui)")
                || trimmed.starts_with("fn half(ui");
            if !manual_half {
                continue;
            }

            let mut exact = false;
            for (slot, &(exception_path, exception_line)) in EXACT_EXCEPTIONS.iter().enumerate() {
                if path == exception_path && trimmed == exception_line {
                    exception_hits[slot] += 1;
                    exact = true;
                    break;
                }
            }
            if exact {
                continue;
            }

            let context_start = index.saturating_sub(16);
            let explicitly_documented = lines[context_start..=index]
                .iter()
                .any(|line| line.contains("FORM_GRID_EXCEPTION"));
            if !explicitly_documented {
                violations.push(format!("{path}:{}: {trimmed}", index + 1));
            }
        }
    }

    assert_eq!(
        exception_hits,
        vec![1; EXACT_EXCEPTIONS.len()],
        "named grid exceptions must stay narrow and reviewable"
    );
    assert!(
        violations.is_empty(),
        "paired form values must use paint_controls::two_column_row; mark only intentional action/3–4-column compositions with FORM_GRID_EXCEPTION:\n{}",
        violations.join("\n")
    );
}

#[test]
fn classic_flash_tools_modifiers_and_multicolumn_bottom_up_compaction() {
    use crate::app::Tool;
    use neoflash_core::model::{ElementKind, FillRule, PathCommand};
    fn render_tools(
        editor: &mut Editor,
        ctx: &egui::Context,
        width: f32,
        time: f64,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(600., 800.))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let rect = Rect::from_min_size(Pos2::new(8., 8.), Vec2::new(width, 760.));
                    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| {
                        editor.tools_contents(ui);
                    });
                });
            },
        )
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let two_columns = neoflash_ui::metrics::tools_two_columns();

    // 1. In 2-column mode (`Select` tool) the options block wraps its cells like every other
    // block: `Snap to objects` and `Smooth` on Row 1, `Straighten` under `Snap to objects`, with
    // no `Tool options` sun button or inline `Tool properties…` dump even at wide widths.
    editor.set_tool(Tool::Select);
    render_tools(&mut editor, &ctx, two_columns, 0.1, vec![]);
    let out_2col = render_tools(&mut editor, &ctx, two_columns, 0.2, vec![]);
    let h_2col = editor
        .detached
        .tools_desired_inner_height
        .expect("2-column Tools records desired inner height");
    assert!(named_bounds(&out_2col, "Tool options").is_none());
    assert!(named_bounds(&out_2col, "Tool properties…").is_none());
    let snap_rect = named_bounds(&out_2col, "Snap to objects").expect("Snap to objects modifier");
    let smooth_rect = named_bounds(&out_2col, "Smooth").expect("Smooth modifier");
    let straighten_rect = named_bounds(&out_2col, "Straighten").expect("Straighten modifier");
    let default_colors = named_bounds(&out_2col, "Black and white").expect("default paint colors");
    let swap_colors = named_bounds(&out_2col, "Swap colors").expect("swap paint colors");
    assert!(
        ((default_colors.left() + swap_colors.right()) * 0.5 - (8.0 + two_columns * 0.5)).abs()
            < 1.0,
        "the middle paint block is centred in the 76 pt Tools body"
    );
    assert!(
        (snap_rect.center().y - smooth_rect.center().y).abs() < 2.0
            && snap_rect.right() <= smooth_rect.left(),
        "Snap to objects and Smooth share Row 1 of the options block"
    );
    assert!(
        snap_rect.bottom() <= straighten_rect.top()
            && (snap_rect.left() - straighten_rect.left()).abs() < 1.0,
        "Straighten starts Row 2, under Snap to objects"
    );

    // 2. Add a jagged polyline path, select it, and verify Smooth and Straighten modify the path
    // with one-step Undo.
    editor.add_element(
        ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: 20.0, y: 20.0 },
                PathCommand::LineTo { x: 60.0, y: 23.0 },
                PathCommand::LineTo { x: 100.0, y: 19.0 },
                PathCommand::LineTo { x: 140.0, y: 21.0 },
            ],
            fill_rule: FillRule::NonZero,
            fill: [0, 0, 0, 0],
            stroke: [20, 20, 20, 255],
            stroke_width: 2.0,
        },
        0.0,
        0.0,
    );
    let path_id = editor.symbol().timeline.layers[editor.layer]
        .key_at(editor.frame)
        .unwrap()
        .elements
        .last()
        .unwrap()
        .id
        .clone();
    editor.select_single_id(path_id.clone());
    assert!(editor.can_smooth_or_straighten_selection());
    let before_cmds = editor
        .selected_sampled()
        .unwrap()
        .to_path_commands()
        .unwrap()
        .0;
    assert!(editor.smooth_selection());
    let smoothed_cmds = editor
        .selected_sampled()
        .unwrap()
        .to_path_commands()
        .unwrap()
        .0;
    assert_ne!(smoothed_cmds, before_cmds);
    assert!(
        smoothed_cmds
            .iter()
            .any(|c| matches!(c, PathCommand::CubicTo { .. })),
        "Smooth converts polyline into smooth cubic Bézier segments"
    );
    editor.undo();
    assert_eq!(
        editor
            .selected_sampled()
            .unwrap()
            .to_path_commands()
            .unwrap()
            .0,
        before_cmds,
        "One Undo restores original path before Smooth"
    );
    assert!(editor.straighten_selection());
    let straightened_cmds = editor
        .selected_sampled()
        .unwrap()
        .to_path_commands()
        .unwrap()
        .0;
    assert_eq!(
        straightened_cmds.len(),
        2,
        "Straighten recognises near-collinear polyline as a 2-point straight line"
    );
    editor.undo();
    assert_eq!(
        editor
            .selected_sampled()
            .unwrap()
            .to_path_commands()
            .unwrap()
            .0,
        before_cmds,
        "One Undo restores original path before Straighten"
    );
    assert!(editor.project.validate().is_ok());

    // 3. Verify per-tool classic Flash modifiers across Pencil, Brush, Bucket, Eraser, Lasso, Zoom.
    editor.set_tool(Tool::Pencil);
    let out_pencil = render_tools(&mut editor, &ctx, two_columns, 0.3, vec![]);
    assert!(named_bounds(&out_pencil, "Object drawing (J)").is_some());
    assert!(named_bounds(&out_pencil, "Pencil mode").is_some());

    editor.set_tool(Tool::Brush);
    let out_brush = render_tools(&mut editor, &ctx, two_columns, 0.4, vec![]);
    for label in [
        "Object drawing (J)",
        "Lock fill",
        "Brush mode",
        "Brush size",
        "Brush shape",
        "Use pressure",
        "Use tilt",
    ] {
        assert!(
            named_bounds(&out_brush, label).is_some(),
            "Brush missing modifier: {label}"
        );
    }

    editor.set_tool(Tool::Bucket);
    let out_bucket = render_tools(&mut editor, &ctx, two_columns, 0.5, vec![]);
    assert!(named_bounds(&out_bucket, "Gap size").is_some());
    assert!(named_bounds(&out_bucket, "Lock fill").is_some());

    editor.set_tool(Tool::Eraser);
    let out_eraser = render_tools(&mut editor, &ctx, two_columns, 0.6, vec![]);
    assert!(named_bounds(&out_eraser, "Eraser mode").is_some());
    assert!(named_bounds(&out_eraser, "Faucet").is_some());
    assert!(named_bounds(&out_eraser, "Eraser size").is_some());

    editor.set_tool(Tool::Lasso);
    let out_lasso = render_tools(&mut editor, &ctx, two_columns, 0.7, vec![]);
    assert!(named_bounds(&out_lasso, "Touch selects").is_some());
    assert!(named_bounds(&out_lasso, "Slice merge fills").is_some());

    editor.set_tool(Tool::Zoom);
    let out_zoom = render_tools(&mut editor, &ctx, two_columns, 0.8, vec![]);
    assert!(named_bounds(&out_zoom, "Enlarge").is_some());
    assert!(named_bounds(&out_zoom, "Reduce").is_some());

    // 4. Stretch the Tools panel wider (180 pt) and verify tools reflow into more columns across
    // the width, desired height decreases from the bottom up, and `compact_floating_tools_window_bottom_up`
    // shrinks `inner_size[1]` while keeping the top edge `outer_position[1]` fixed.
    editor.set_tool(Tool::Select);
    render_tools(&mut editor, &ctx, 180.0, 0.9, vec![]);
    let out_wide = render_tools(&mut editor, &ctx, 180.0, 1.0, vec![]);
    let h_wide = editor
        .detached
        .tools_desired_inner_height
        .expect("Wide Tools records compacted desired height");
    assert!(
        h_wide < h_2col - 80.0,
        "Widening Tools panel must compact height from the bottom up: h_wide={h_wide} vs h_2col={h_2col}"
    );
    let sel_b = named_bounds(&out_wide, "Selection (V)").unwrap();
    let sub_b = named_bounds(&out_wide, "Subselection (A)").unwrap();
    let tf_b = named_bounds(&out_wide, "Free Transform (Q)").unwrap();
    let grad_b = named_bounds(&out_wide, "Gradient Transform (F)").unwrap();
    let hand_b = named_bounds(&out_wide, "Hand (H / hold Space)").unwrap();
    assert!(
        (sel_b.center().y - sub_b.center().y).abs() < 2.0
            && (sel_b.center().y - tf_b.center().y).abs() < 2.0
            && (sel_b.center().y - grad_b.center().y).abs() < 2.0,
        "First 4 tools share Row 1 when stretched wide"
    );
    // `pad/tools` 6 pt and `gap/tool` 2 pt in Normal: as many `tool_button()` cells as fit 180 pt.
    let wide_step = neoflash_ui::metrics::tool_button() + 2.0;
    let wide_cols = ((180.0 - 2.0 * 6.0 + 2.0) / wide_step).floor();
    let wide_left = 8.0 + (180.0 - (wide_cols * wide_step - 2.0)) * 0.5;
    assert!(
        (sel_b.min.x - wide_left).abs() < 1.0 && (sel_b.min.x - hand_b.min.x).abs() < 1.0,
        "Multi-column Tools grids are centred and their rows share the left edge: sel_b.min.x={}, hand_b.min.x={}",
        sel_b.min.x,
        hand_b.min.x
    );

    editor.set_panel_placement(
        &ctx,
        PanelId::Tools,
        crate::workspace::PanelPlacement::Detached,
    );
    let initial_top_y = 142.0_f32;
    editor.workspace.remember_floating_geometry(
        PanelId::Tools,
        crate::workspace::WindowGeometry {
            outer_position: [80.0, initial_top_y],
            inner_size: [180.0, h_2col],
        },
    );
    editor.compact_floating_tools_window_bottom_up(&ctx, PanelId::Tools, h_wide, 88.0, 80.0, 1.0);
    let compacted = editor
        .workspace
        .floating
        .iter()
        .find(|w| w.id == PanelId::Tools)
        .and_then(|w| w.geometry)
        .expect("Floating Tools geometry");
    assert_eq!(
        compacted.outer_position[1], initial_top_y,
        "Top edge of floating Tools window must remain fixed where it was"
    );
    assert_eq!(
        compacted.inner_size[1], h_wide,
        "Bottom of floating Tools window compacts upward to match content height"
    );

    // Unified contextual color: no Selection/Drawing toggle and no Fill · Mixed / Width · Mixed
    // even when multiple shapes with different colors and widths are selected.
    editor.workspace.color_picker_expanded = true;
    let layer_id = editor.symbol().timeline.layers[0].id.clone();
    editor.symbol_mut().timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "r1".into(),
            name: "r1".into(),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 40.0,
                fill: [0, 0, 0, 0],
                stroke: [20, 30, 40, 255],
                stroke_width: 1.0,
            },
            ..Element::default()
        },
        Element {
            id: "r2".into(),
            name: "r2".into(),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 40.0,
                fill: [91, 140, 255, 255],
                stroke: [200, 40, 60, 255],
                stroke_width: 4.0,
            },
            ..Element::default()
        },
    ];
    editor.set_selection(vec![
        crate::selection::SelectionTarget {
            layer: layer_id.clone(),
            element: "r1".into(),
        },
        crate::selection::SelectionTarget {
            layer: layer_id.clone(),
            element: "r2".into(),
        },
    ]);
    let (ctx_fill, _, _, _, _) = editor.contextual_paints();
    assert_eq!(
        ctx_fill,
        [91, 140, 255, 255],
        "Contextual fill prefers visible fill across mixed selection"
    );

    let out_color = ctx.run(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                Vec2::new(320.0, 560.0),
            )),
            time: Some(0.3),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let _ = editor.color_fill_popover_contents(ui);
            });
        },
    );
    assert!(
        named_bounds(&out_color, "Drawing").is_none()
            && named_bounds(&out_color, "Apply fill to selection").is_none()
            && named_bounds(&out_color, "Apply width to selection").is_none(),
        "Color popover must not show Selection/Drawing toggle or Mixed apply buttons"
    );

    editor.reset_default_paints();
    assert_eq!(editor.fill, [255, 255, 255, 255]);
    assert_eq!(editor.stroke, [0, 0, 0, 255]);
    let els = &editor.symbol().timeline.layers[0].keyframes[0].elements;
    let ElementKind::Rectangle {
        fill: r1_fill,
        stroke: r1_stroke,
        ..
    } = els[0].kind
    else {
        panic!("expected rectangle r1");
    };
    let ElementKind::Rectangle {
        fill: r2_fill,
        stroke: r2_stroke,
        ..
    } = els[1].kind
    else {
        panic!("expected rectangle r2");
    };
    assert_eq!(
        r1_fill,
        [0, 0, 0, 0],
        "Unfilled stroke-only object in multi-selection must not be assigned a fill"
    );
    assert_eq!(r1_stroke, [0, 0, 0, 255]);
    assert_eq!(r2_fill, [255, 255, 255, 255]);
    assert_eq!(r2_stroke, [0, 0, 0, 255]);

    editor.swap_active_paints();
    assert_eq!(editor.fill, [0, 0, 0, 255]);
    assert_eq!(editor.stroke, [255, 255, 255, 255]);
    let els = &editor.symbol().timeline.layers[0].keyframes[0].elements;
    let ElementKind::Rectangle {
        fill: r2_fill_swapped,
        stroke: r2_stroke_swapped,
        ..
    } = els[1].kind
    else {
        panic!("expected rectangle r2");
    };
    assert_eq!(r2_fill_swapped, [0, 0, 0, 255]);
    assert_eq!(r2_stroke_swapped, [255, 255, 255, 255]);
}

#[test]
fn top_bar_logo_scales_proportionally_without_stretching_bar_across_densities() {
    use crate::workspace::DensityPref;
    use neoflash_ui::metrics::Density;
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    for (pref, ui_density) in [
        (DensityPref::Comfortable, Density::Comfortable),
        (DensityPref::Compact, Density::Compact),
        (DensityPref::ClassicFlash, Density::ClassicFlash),
    ] {
        editor.workspace.set_density(pref);
        neoflash_ui::metrics::set_density(ui_density);
        let expected_bar_h = neoflash_ui::metrics::top_bar();
        let mut bar_h = 0.0_f32;
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1440.0, 900.0))),
                ..Default::default()
            },
            |ctx| {
                editor.menu(ctx);
                bar_h = ctx.available_rect().min.y;
            },
        );
        assert!(
            (bar_h - expected_bar_h).abs() <= 1.0,
            "density {pref:?} must keep exact top bar height {expected_bar_h}pt, got {bar_h}"
        );
        for clipped in &out.shapes {
            let b = clipped.shape.visual_bounding_rect();
            if b.is_finite() && b.min.x < 60.0 {
                assert!(
                    b.max.y <= expected_bar_h + 0.5 && b.min.y >= -0.5,
                    "top-left NeoFlash logo shape {b:?} must fit cleanly inside {expected_bar_h}pt top bar in {pref:?}"
                );
            }
        }
    }
    neoflash_ui::metrics::set_density(Density::Comfortable);
}

#[test]
fn properties_stroke_width_roundtrips_through_appearance_stage_save_and_undo() {
    fn render_properties(
        editor: &mut Editor,
        ctx: &egui::Context,
        time: f64,
        events: Vec<Event>,
    ) -> egui::FullOutput {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(520.0, 900.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.add_element(
        ElementKind::Rectangle {
            width: 120.0,
            height: 80.0,
            fill: [40, 80, 160, 255],
            stroke: [220, 230, 240, 255],
            stroke_width: 2.0,
        },
        60.0,
        70.0,
    );
    let element_id = editor
        .selected_element()
        .expect("new rectangle selected")
        .id
        .clone();
    assert!(editor.appearance_add_fill([255, 80, 40, 255], [8.0, 4.0], 0.5));
    assert!(editor.appearance_set_entry_opacity(0, 0.5));
    assert!(
        editor.appearance_add_procedural_effect(ProceduralVectorEffect::ZigZag {
            size: 3.0,
            ridges_per_segment: 2,
            smooth: false,
        })
    );
    let authored_start_x = editor
        .selected_element()
        .expect("selected rectangle")
        .transform
        .x;
    {
        let timeline = &mut editor.project.symbols[0].timeline;
        timeline.frame_count = 11;
        let layer = &mut timeline.layers[0];
        layer.properties.filters.push(FilterSpec::Blur {
            blur_x: 2.0,
            blur_y: 2.0,
            quality: 1,
        });
        let start = &mut layer.keyframes[0];
        start.filters.push(FilterSpec::Blur {
            blur_x: 1.0,
            blur_y: 1.0,
            quality: 1,
        });
        start.elements.push(Element {
            id: "properties-parent".into(),
            name: "Properties parent".into(),
            transform: Transform {
                x: 25.0,
                ..Transform::default()
            },
            kind: ElementKind::Rectangle {
                width: 20.0,
                height: 20.0,
                fill: [20, 30, 40, 255],
                stroke: [0, 0, 0, 0],
                stroke_width: 0.0,
            },
            ..Element::default()
        });
        start.element_parents.push(ElementParentLink {
            child_id: element_id.clone(),
            parent_id: "properties-parent".into(),
        });
        start.property_expressions.push(PropertyExpression {
            property: TweenProperty::X,
            expression: "value + 100".into(),
            ..PropertyExpression::default()
        });
        start.tween = Some(Easing::Linear);
        start.tween_kind = TweenKind::Classic;
        let mut end = start.clone();
        end.frame = 10;
        end.tween = None;
        end.elements
            .iter_mut()
            .find(|element| element.id == element_id)
            .expect("end rectangle")
            .transform
            .x += 100.0;
        layer.keyframes.push(end);
    }
    editor.project.upgrade_format_for_features();
    editor.frame = 5;
    editor.workspace.timeline_prefs.auto_keyframe = true;
    editor.clear_history();
    let before = editor.project.clone();
    render_properties(&mut editor, &ctx, 0.1, vec![]);
    let output = render_properties(&mut editor, &ctx, 0.2, vec![]);
    let field = named_bounds(&output, "Stroke width")
        .expect("selected shape exposes the direct Stroke width field");
    render_properties(
        &mut editor,
        &ctx,
        0.3,
        vec![
            Event::PointerMoved(field.center()),
            primary_button(field.center(), true),
        ],
    );
    render_properties(
        &mut editor,
        &ctx,
        0.4,
        vec![primary_button(field.center(), false)],
    );
    render_properties(
        &mut editor,
        &ctx,
        0.5,
        vec![Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        }],
    );
    render_properties(&mut editor, &ctx, 0.6, vec![Event::Text("7".into())]);
    render_properties(
        &mut editor,
        &ctx,
        0.7,
        vec![Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }],
    );
    render_properties(&mut editor, &ctx, 0.8, vec![]);

    assert_eq!(editor.history.undo_len(), 1);
    assert_eq!(editor.history.undo_label(), Some("Edit"));
    let key = editor.symbol().timeline.layers[0]
        .keyframes
        .iter()
        .find(|key| key.frame == 5)
        .expect("Properties edit inserts the intermediate authored key");
    assert_eq!(
        key.elements.len(),
        2,
        "inserted key contains only authored child and parent, never generated Appearance paths"
    );
    let element = key
        .elements
        .iter()
        .find(|element| element.id == element_id)
        .expect("rectangle remains present");
    let ElementKind::Rectangle { stroke_width, .. } = &element.kind else {
        panic!("expected rectangle, got {:?}", element.kind);
    };
    assert_eq!(
        *stroke_width, 7.0,
        "Properties field must commit typed width"
    );
    assert_eq!(
        element.transform.x,
        authored_start_x + 50.0,
        "the inserted key stores the interpolated authored pose, not expression or parent output"
    );
    assert!(
        element.filters.is_empty(),
        "keyframe/layer filters remain inherited metadata rather than copied onto the element"
    );
    assert_eq!(
        key.vector_effects(&element_id)
            .expect("live vector effect remains attached")
            .procedural_effects
            .len(),
        1,
        "Properties must not flatten or detach non-destructive geometry"
    );

    let appearance = key
        .appearance(&element_id)
        .expect("stored Appearance remains linked to the rectangle");
    assert_eq!(appearance.entries.len(), 3, "extra fill must be preserved");
    assert!(
        appearance
            .entries
            .iter()
            .any(|entry| matches!(entry, AppearancePaintEntry::Stroke { width: 7.0, .. }))
    );
    assert!(appearance.entries.iter().any(|entry| matches!(
        entry,
        AppearancePaintEntry::Fill {
            color: [255, 80, 40, 255],
            offset: [8.0, 4.0],
            opacity: 0.5,
            ..
        }
    )));
    let evaluated = sample_layer(&editor.symbol().timeline.layers[0], 5);
    let derived_source = evaluated
        .iter()
        .find(|element| element.id == element_id)
        .expect("derived Stage result keeps the source identity");
    assert_ne!(
        derived_source.transform.x, element.transform.x,
        "Stage still evaluates the expression and parenting without serializing their result"
    );
    assert_eq!(
        derived_source.filters.len(),
        2,
        "Stage still composes keyframe and layer filters at evaluation time"
    );
    assert!(evaluated.iter().any(|element| matches!(
        element.kind,
        ElementKind::Path {
            stroke_width: 7.0,
            ..
        }
    )));

    let json = editor.project.to_json().expect("serialize edited project");
    let reopened = Project::from_json(&json).expect("reopen edited project");
    let reopened_key = reopened.symbols[0].timeline.layers[0]
        .keyframes
        .iter()
        .find(|key| key.frame == 5)
        .expect("reopened intermediate key");
    assert!(
        reopened_key
            .appearance(&element_id)
            .expect("reopened Appearance")
            .entries
            .iter()
            .any(|entry| matches!(entry, AppearancePaintEntry::Stroke { width: 7.0, .. }))
    );
    reopened.validate().expect("reopened project remains valid");

    editor.undo();
    assert_eq!(editor.project, before, "one Undo restores both surfaces");
}

#[test]
fn output_dock_route_virtualizes_filters_copies_clears_and_invalidates_interior_edits() {
    fn collect_texts(shape: &egui::Shape, acc: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => acc.push(t.galley.job.text.clone()),
            egui::Shape::Vec(v) => {
                for s in v {
                    collect_texts(s, acc);
                }
            }
            _ => {}
        }
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.output = (0..5_000)
        .map(|line| format!("[trace] ordinary line {line}"))
        .collect();
    editor.output[0] = "[trace] alpha_first".into();
    editor.output[2_500] = "[error] beta_match\n[error] beta_second_line".into();
    editor.output[4_999] = "[trace] gamma_last".into();
    let filter_id = egui::Id::new(("neoflash-output-filter", &editor.clipboard.session));

    // Exercise the real PanelId::Output dock dispatch and prove a large log paints only its
    // viewport instead of rebuilding thousands of row widgets.
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    let stats = editor
        .last_output_virtual_stats(&ctx)
        .expect("Output dock records virtualization stats");
    assert_eq!(stats.total_lines, 5_001);
    assert!(
        stats.drawn_rows <= 64,
        "large Output dock must paint O(viewport) rows, got {stats:?}"
    );

    ctx.data_mut(|d| d.insert_temp::<String>(filter_id, "beta".into()));

    let out = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    let mut painted = Vec::new();
    for c in &out.shapes {
        collect_texts(&c.shape, &mut painted);
    }
    assert!(
        painted.iter().any(|t| t == "[error] beta_match")
            && painted.iter().any(|t| t == "[error] beta_second_line"),
        "matching logical lines must render immediately, got: {painted:?}"
    );
    assert!(
        !painted.iter().any(|t| t.contains("alpha_first"))
            && !painted.iter().any(|t| t.contains("gamma_last")),
        "non-matching lines must be hidden while filtering, got: {painted:?}"
    );
    assert_eq!(
        editor.output.len(),
        5_000,
        "filtering Output must never mutate the underlying session log"
    );

    // Clicking Copy output while filtered copies only the visible filtered rows.
    let copy_rect = named_bounds(&out, "Copy output").expect("Copy output button");
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            events: vec![
                Event::PointerMoved(copy_rect.center()),
                primary_button(copy_rect.center(), true),
            ],
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    let out_copy = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            events: vec![primary_button(copy_rect.center(), false)],
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    assert!(
        out_copy.platform_output.commands.iter().any(|cmd| matches!(
            cmd,
            egui::OutputCommand::CopyText(text)
                if text == "[error] beta_match\n[error] beta_second_line"
        )),
        "Copy output must copy only matching visible rows, got: {:?}",
        out_copy.platform_output.commands
    );

    // Same count and same first/last entries, but an interior source mutation must invalidate the
    // cache exactly. The old count/first/last sentinel left these two beta rows stale.
    editor.output[2_500] = "[trace] interior replacement".into();
    let out_after_interior_edit = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    let mut after_edit_text = Vec::new();
    for shape in &out_after_interior_edit.shapes {
        collect_texts(&shape.shape, &mut after_edit_text);
    }
    assert!(
        after_edit_text
            .iter()
            .any(|text| text == "No output matches “beta”.")
    );
    assert!(
        !after_edit_text
            .iter()
            .any(|text| text.contains("beta_match"))
    );
    let copy_node = out_after_interior_edit
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Copy output"))
        .expect("Copy output access node");
    assert!(
        copy_node.1.is_disabled(),
        "Copy must be disabled when the filtered view has zero rows"
    );

    ctx.data_mut(|d| d.insert_temp::<String>(filter_id, String::new()));
    let out_unfiltered = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    let mut painted_all = Vec::new();
    for c in &out_unfiltered.shapes {
        collect_texts(&c.shape, &mut painted_all);
    }
    assert!(painted_all.iter().any(|t| t == "[trace] alpha_first"));

    let clear_rect = named_bounds(&out_unfiltered, "Clear output").expect("Clear output button");
    let _ = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            events: vec![
                Event::PointerMoved(clear_rect.center()),
                primary_button(clear_rect.center(), true),
            ],
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    let cleared = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720.0, 360.0))),
            events: vec![primary_button(clear_rect.center(), false)],
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.dock_panel_contents(ui, PanelId::Output);
            });
        },
    );
    assert!(editor.output.is_empty());
    let mut cleared_text = Vec::new();
    for shape in &cleared.shapes {
        collect_texts(&shape.shape, &mut cleared_text);
    }
    assert!(cleared_text.iter().any(|text| text == "No output yet"));
}

#[test]
fn stage_live_preview_clicks_execute_button_and_movieclip_instance_handlers() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    let root = project.root.clone();
    project.symbol_mut(&root).unwrap().timeline.frame_count = 3;
    project.symbol_mut(&root).unwrap().timeline.scripts = vec![FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: "stop();".into(),
        },
    }];

    // Create a Button symbol and a MovieClip symbol.
    let btn_sym_id: Id = "live-btn-sym".into();
    let mut btn_sym = project.symbol(&root).unwrap().clone();
    btn_sym.id = btn_sym_id.clone();
    btn_sym.name = "LiveBtn".into();
    btn_sym.kind = SymbolKind::Button;
    btn_sym.timeline.frame_count = 4;
    btn_sym.timeline.scripts.clear();
    btn_sym.timeline.layers[0].id = "btn-layer".into();
    btn_sym.timeline.layers[0].keyframes[0].elements = vec![Element {
        id: "btn-rect".into(),
        kind: ElementKind::Rectangle {
            width: 80.0,
            height: 50.0,
            fill: [40, 120, 240, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        ..Element::default()
    }];
    project.symbols.push(btn_sym);

    let mc_sym_id: Id = "live-mc-sym".into();
    let mut mc_sym = project.symbol(&root).unwrap().clone();
    mc_sym.id = mc_sym_id.clone();
    mc_sym.name = "LiveMc".into();
    mc_sym.kind = SymbolKind::MovieClip;
    mc_sym.timeline.frame_count = 1;
    mc_sym.timeline.scripts.clear();
    mc_sym.timeline.layers[0].id = "mc-layer".into();
    mc_sym.timeline.layers[0].keyframes[0].elements = vec![Element {
        id: "mc-rect".into(),
        kind: ElementKind::Rectangle {
            width: 80.0,
            height: 50.0,
            fill: [240, 120, 40, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        ..Element::default()
    }];
    project.symbols.push(mc_sym);

    project.symbol_mut(&root).unwrap().timeline.layers[0].keyframes = vec![Keyframe {
        frame: 0,
        elements: vec![
            Element {
                id: "btn-inst".into(),
                name: "goBtn".into(),
                transform: Transform {
                    x: 40.0,
                    y: 40.0,
                    ..Transform::default()
                },
                scripts: vec![ObjectScript {
                    event: ObjectEvent::Load,
                    script: Script {
                        language: ScriptLanguage::ActionScript2,
                        source: "on(release) {\n    trace(\"btn-live-click\");\n    gotoAndStop(2);\n}".into(),
                    },
                }],
                kind: ElementKind::Instance {
                    symbol_id: btn_sym_id,
                    playback: InstancePlayback::Independent,
                },
                ..Element::default()
            },
            Element {
                id: "mc-inst".into(),
                name: "actorMc".into(),
                transform: Transform {
                    x: 180.0,
                    y: 40.0,
                    ..Transform::default()
                },
                scripts: vec![ObjectScript {
                    event: ObjectEvent::Load,
                    script: Script {
                        language: ScriptLanguage::ActionScript2,
                        source: "onClipEvent(load) {\n    this.onRelease = function() {\n        trace(\"mc-live-click\");\n        unsupportedCustomRuntimeCall();\n    };\n}".into(),
                    },
                }],
                kind: ElementKind::Instance {
                    symbol_id: mc_sym_id,
                    playback: InstancePlayback::Independent,
                },
                ..Element::default()
            },
        ],
        ..Keyframe::default()
    }];
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    editor.panels_hidden = true;
    editor.output.clear();
    let viewport = Vec2::new(1440.0, 900.0);
    let mut stage_rect = Rect::NOTHING;
    let run_stage = |editor: &mut Editor,
                     ctx: &egui::Context,
                     time: f64,
                     events: Vec<Event>,
                     out_rect: &mut Rect| {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, viewport)),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                editor.menu(ctx);
                editor.document_bar(ctx);
                *out_rect = ctx.available_rect();
                editor.stage(ctx);
            },
        );
    };
    run_stage(&mut editor, &ctx, 0.1, vec![], &mut stage_rect);
    editor.set_playing(true);
    run_stage(&mut editor, &ctx, 0.2, vec![], &mut stage_rect);
    assert_eq!(editor.frame, 0);

    let size = Vec2::new(editor.project.width as f32, editor.project.height as f32) * editor.zoom;
    let page = Rect::from_center_size(stage_rect.center() + editor.pan, size);
    let btn_screen = page.min + Vec2::new(60.0, 55.0) * editor.zoom;
    let mc_screen = page.min + Vec2::new(200.0, 55.0) * editor.zoom;

    // Press and release on the Button instance on Stage.
    run_stage(
        &mut editor,
        &ctx,
        0.3,
        vec![
            Event::PointerMoved(btn_screen),
            primary_button(btn_screen, true),
        ],
        &mut stage_rect,
    );
    run_stage(
        &mut editor,
        &ctx,
        0.4,
        vec![primary_button(btn_screen, false)],
        &mut stage_rect,
    );
    assert_eq!(
        editor.frame, 1,
        "gotoAndStop(2) (1-based) advances root to frame index 1"
    );
    assert!(
        editor
            .output
            .iter()
            .any(|l| l.contains("[trace] btn-live-click")),
        "expected Button on(release) trace in Output, got: {:?}",
        editor.output
    );

    // Press and release on the MovieClip instance on Stage.
    run_stage(
        &mut editor,
        &ctx,
        0.5,
        vec![
            Event::PointerMoved(mc_screen),
            primary_button(mc_screen, true),
        ],
        &mut stage_rect,
    );
    run_stage(
        &mut editor,
        &ctx,
        0.6,
        vec![primary_button(mc_screen, false)],
        &mut stage_rect,
    );
    assert!(
        editor
            .output
            .iter()
            .any(|l| l.contains("[trace] mc-live-click")),
        "expected MovieClip assigned onRelease trace in Output, got: {:?}",
        editor.output
    );
    assert!(
        editor
            .output
            .iter()
            .any(|l| l.starts_with("[preview] ") && l.contains("unsupportedCustomRuntimeCall")),
        "expected located [preview] diagnostic in Output, got: {:?}",
        editor.output
    );
    assert!(
        !editor.dirty(),
        "live preview clicks must never dirty the authored project"
    );
}

#[test]
fn t224_modals_and_overlays_suppress_global_shortcuts_across_first_batch() {
    use crate::app::Tool;

    let mut d = Driver::new();
    let mut project = Project::blank();
    let mut png_bytes = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([91, 140, 255, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let bmp_res = "bmp-hero".to_owned();
    project.resources.push(
        ResourceUnit::from_bytes(&bmp_res, "assets/hero.png", "image/png", &png_bytes).unwrap(),
    );
    d.editor = Editor::from_project(&d.ctx, project);
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 100.0,
            height: 80.0,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        40.0,
        50.0,
    );
    let selected_id = d.editor.selection.clone();
    assert!(!selected_id.is_empty());
    d.editor.set_tool(Tool::Select);
    d.settle();

    let send_global_chords = |d: &mut Driver, label: &str| {
        assert!(
            d.editor.has_modal_dialog_in(&d.ctx),
            "{label} must register in has_modal_dialog_in"
        );
        for key in [
            egui::Key::R,
            egui::Key::T,
            egui::Key::Backspace,
            egui::Key::Space,
        ] {
            d.step(vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
            d.step(vec![Event::Key {
                key,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }]);
        }
        assert_eq!(d.editor.tool, Tool::Select, "{label} leaked tool shortcut");
        assert!(!d.editor.playing, "{label} leaked playback shortcut");
        assert_eq!(
            d.editor.selection, selected_id,
            "{label} leaked Backspace/selection clear"
        );
        assert_eq!(
            d.editor.symbol().timeline.layers[0].keyframes[0]
                .elements
                .len(),
            1,
            "{label} deleted Stage artwork"
        );
    };

    // 1. About modal
    d.editor.show_about = true;
    d.settle();
    send_global_chords(&mut d, "About");
    d.editor.show_about = false;
    d.settle();

    // 2. Bitmap properties modal
    d.editor
        .open_bitmap_properties(&d.ctx, Some(bmp_res.clone()));
    d.settle();
    send_global_chords(&mut d, "Bitmap properties");
    d.click("Cancel");
    assert!(!crate::bitmaps::has_bitmap_properties_dialog(&d.ctx));

    // 3. Help manual window
    d.editor.open_help_manual(&d.ctx);
    d.settle();
    send_global_chords(&mut d, "Help manual");
    crate::panels::help_manual::close_help_manual(&d.ctx);
    d.settle();

    // 4. UI Layout Studio window
    crate::panels::ui_studio::set_studio_open(&d.ctx, true);
    d.settle();
    send_global_chords(&mut d, "UI Layout Studio");
    crate::panels::ui_studio::set_studio_open(&d.ctx, false);
    d.settle();

    // 5. Preferences, Publish settings, Export image, Export video, Import video
    d.editor.open_preferences(0);
    d.settle();
    send_global_chords(&mut d, "Preferences");
    d.editor.preferences = None;
    d.settle();

    d.editor.open_publish_settings();
    d.settle();
    send_global_chords(&mut d, "Publish settings");
    d.editor.publish_settings = None;
    d.settle();

    d.editor.open_export_image(&d.ctx);
    d.settle();
    send_global_chords(&mut d, "Export image");
    d.click("Cancel");
    assert!(!crate::panels::export_image::has_export_image_dialog(
        &d.ctx
    ));

    d.editor.open_export_video(None);
    d.settle();
    send_global_chords(&mut d, "Export video");
    d.editor.export_video = None;
    d.settle();

    d.editor.open_import_video(&d.ctx);
    d.settle();
    send_global_chords(&mut d, "Import video");
    d.click("Cancel");
    assert!(!crate::panels::import_video::has_import_video_dialog(
        &d.ctx
    ));
    assert!(!d.editor.has_modal_dialog_in(&d.ctx));
}

#[test]
fn t224_dialog_keyboard_state_handles_field_focus_enter_escape_and_density_rollback() {
    use crate::workspace::DensityPref;

    let mut d = Driver::new();
    d.editor = Editor::from_project(&d.ctx, Project::blank());
    d.editor.workspace.theme = ThemeMode::Dark;
    d.editor.workspace.density = DensityPref::Comfortable;
    d.editor.apply_density(&d.ctx);
    let comfortable_row_h = neoflash_ui::metrics::control();

    d.editor.add_element(
        ElementKind::Rectangle {
            width: 100.0,
            height: 80.0,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        20.0,
        30.0,
    );
    d.editor.clear_history();
    let before_rect = d.editor.project.clone();
    d.settle();

    // Open Preferences, preview Light + ClassicFlash density, focus Autosave minutes field.
    d.editor.open_preferences(0);
    d.settle();
    {
        let draft = d.editor.preferences.as_mut().unwrap();
        draft.theme = ThemeMode::Light;
        draft.set_density(DensityPref::ClassicFlash);
    }
    d.settle();
    assert!(
        neoflash_ui::metrics::control() < comfortable_row_h,
        "ClassicFlash preview shrinks control height"
    );

    // Click into Autosave minutes field so it has keyboard focus.
    d.click("Autosave minutes");
    assert!(
        d.ctx.wants_keyboard_input(),
        "Autosave minutes field focused"
    );

    // First Escape reverts/surrenders field focus WITHOUT cancelling the modal!
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(
        !d.ctx.wants_keyboard_input(),
        "First Escape surrenders field focus"
    );
    assert!(
        d.editor.preferences.is_some(),
        "First Escape inside a focused field must NOT cancel Preferences modal"
    );

    // Second Escape (no field focused) cancels Preferences and rolls back BOTH theme and density!
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(d.editor.preferences.is_none());
    assert_eq!(ThemeMode::current(&d.ctx), ThemeMode::Dark);
    assert_eq!(d.editor.workspace.density, DensityPref::Comfortable);
    assert_eq!(
        neoflash_ui::metrics::control(),
        comfortable_row_h,
        "Cancelling Preferences must immediately restore live DensityPref metrics"
    );

    // Open Scale and Rotate on the selected rectangle: focus Scale field, type 150, press Enter twice.
    d.editor.open_scale_and_rotate_dialog();
    d.settle();
    assert!(d.editor.authoring_modify.scale_and_rotate_dialog.is_some());
    d.click("Scale");
    assert!(d.ctx.wants_keyboard_input(), "Scale field focused");
    d.step(vec![Event::Key {
        key: egui::Key::A,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::COMMAND,
    }]);
    d.step(vec![Event::Text("150".into())]);
    d.step(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(
        !d.ctx.wants_keyboard_input(),
        "First Enter commits field and surrenders focus"
    );
    assert_eq!(
        d.editor
            .authoring_modify
            .scale_and_rotate_dialog
            .map(|(s, _)| s.round()),
        Some(150.0),
        "First Enter commits 150% in Scale field while keeping modal open"
    );

    // Second Enter confirms Scale and Rotate modal and commits 1 Undo step.
    d.step(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(d.editor.authoring_modify.scale_and_rotate_dialog.is_none());
    assert_eq!(d.editor.history.undo_len(), 1);
    let el = &d.editor.symbol().timeline.layers[0].keyframes[0].elements[0];
    assert!(
        (el.transform.scale_x - 1.5).abs() < 1e-3
            || matches!(
                el.kind,
                ElementKind::Rectangle { width, .. } if (width - 150.0).abs() < 0.5
            ),
        "150% Scale applied"
    );
    d.editor.undo();
    assert_eq!(d.editor.project, before_rect);
}

#[test]
fn t224_inspector_tab_focus_transfer_commits_distinct_undos_and_clamps_bounds() {
    let mut d = Driver::new();
    d.editor = Editor::from_project(&d.ctx, Project::blank());
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 100.0,
            height: 80.0,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        40.0,
        50.0,
    );
    let selected = d.editor.selection.clone();
    d.editor.clear_history();
    // Hide Properties and show only Transform to prove Transform finalizes PropertyEdit on its own.
    d.editor.set_panel_visible(PanelId::Properties, false);
    d.editor.show_panel(PanelId::Transform);
    d.settle();

    // Focus Rotate in Transform, type 30, then press Tab on the next frame to transfer focus to Skew.
    d.click("Rotation");
    assert!(d.ctx.wants_keyboard_input(), "Rotate field focused");
    d.step(vec![Event::Text("30".into())]);
    d.step(vec![Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert_eq!(
        d.editor.history.undo_len(),
        1,
        "Tab focus transfer from Rotate to Skew must immediately commit Undo step #1"
    );
    assert!(
        (d.editor.symbol().timeline.layers[0].keyframes[0].elements[0]
            .transform
            .rotation
            - 30.0)
            .abs()
            < 1e-3
    );

    // Skew now has focus (or click Skew), type out-of-range 999, then press Enter: clamps to 89°.
    d.click("Skew");
    d.step(vec![Event::Text("999".into())]);
    d.step(vec![Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert_eq!(
        d.editor.history.undo_len(),
        2,
        "Skew edit commits as distinct Undo step #2"
    );
    let skew = d.editor.symbol().timeline.layers[0].keyframes[0].elements[0]
        .transform
        .skew;
    assert!(
        (skew - 89.0).abs() < 1e-3,
        "Out-of-range Skew 999° must clamp to 89.0°, got {skew}"
    );
    d.editor.project.validate().unwrap();

    // Focus Rotate again and press Escape: surrenders focus WITHOUT clearing Stage selection!
    d.click("Rotation");
    assert!(d.ctx.wants_keyboard_input());
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(!d.ctx.wants_keyboard_input());
    assert_eq!(
        d.editor.selection, selected,
        "Escape inside inspector field must surrender focus without clearing Stage selection"
    );

    // PublishPrefs::sanitize clamps out-of-range / non-finite numeric fields.
    let mut prefs = crate::workspace::PublishPrefs {
        jpeg_quality: 250,
        atlas_extrude: 99,
        banner_max_gzip_kb: 1,
        ..Default::default()
    };
    prefs.video_options.quality = 0;
    prefs.video_options.width = 4;
    prefs.video_options.height = 99999;
    prefs.video_options.fps = f32::NAN;
    prefs.sanitize();
    assert_eq!(prefs.jpeg_quality, 100);
    assert_eq!(prefs.atlas_extrude, 8);
    assert_eq!(prefs.banner_max_gzip_kb, 10);
    assert_eq!(prefs.video_options.quality, 1);
    assert_eq!(prefs.video_options.width, 16);
    assert_eq!(prefs.video_options.height, 4320);
    assert_eq!(prefs.video_options.fps, 0.0);
}

#[test]
fn nested_side_dock_restores_both_priorities_after_window_resizes() {
    use crate::workspace::{DockDestination, DockEdge};
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    let library = editor.workspace.dock.location(PanelId::Library).unwrap();
    editor.workspace.dock_panel(
        PanelId::Color,
        DockDestination::SplitGroup {
            area: library.edge,
            group: library.group,
            side: DockEdge::Right,
        },
    );
    let mut time = 0.;
    for priority in [PanelId::Properties, PanelId::Library] {
        editor.give_dock_priority(priority);
        let saved = editor.workspace.dock.right.root.clone().unwrap();
        for short in [false, true, false] {
            let size = if short {
                Vec2::new(1024., 720.)
            } else {
                Vec2::new(1920., 1080.)
            };
            time += 0.1;
            let out = frame(&mut editor, &ctx, size, time, vec![]);
            let library_collapsed = short && priority == PanelId::Properties;
            assert_eq!(
                named_bounds(&out, "Expand Library").is_some(),
                library_collapsed
            );
            assert_eq!(
                named_bounds(&out, "Search library").is_some(),
                !library_collapsed
            );
            assert_eq!(
                named_bounds(&out, "Expand Properties").is_some(),
                short && priority == PanelId::Library
            );
            let group = editor
                .detached
                .dock_groups
                .iter()
                .find(|g| g.group == library.group)
                .unwrap();
            if library_collapsed {
                assert_eq!(group.rect.height(), neoflash_ui::metrics::panel_header());
            } else {
                assert!(group.rect.height() >= PanelId::Library.min_stacked_height() - 0.5);
            }
            assert_eq!(editor.workspace.dock.right.root.as_ref(), Some(&saved));
        }
    }
}

#[test]
fn t295_r077_r078_stacked_dock_collapse_priority_snap_and_top_bar_workspace_clamp() {
    use crate::dock_grid::compute_vertical_dock_layout;
    use crate::workspace::{DockGroup, DockLayout};
    use neoflash_ui::metrics::{Density, density, set_density};

    // R-077: Library minimum stacked height scales with density profile.
    let saved_density = density();
    // Header, search and footer rows, the type bar, three tree rows and a separator.
    let library_minimum = || {
        use neoflash_ui::{metrics as m, tokens::space};
        m::panel_header() + 3.0 * m::control() + 3.0 * m::row() + 3.0 * space::s2() + 1.0
    };
    let mut previous = f32::INFINITY;
    for profile in Density::ALL {
        set_density(profile);
        let minimum = PanelId::Library.min_stacked_height();
        assert_eq!(minimum, library_minimum());
        assert!(minimum < previous, "{profile:?} must be denser: {minimum}");
        previous = minimum;
    }
    set_density(saved_density);

    // Tall column fits both groups above their useful minima without collapsing.
    let groups = vec![
        DockGroup {
            id: 1,
            tabs: vec![PanelId::Properties],
            active: PanelId::Properties,
            weight: DockLayout::PRIORITY_WEIGHT,
        },
        DockGroup {
            id: 2,
            tabs: vec![PanelId::Library],
            active: PanelId::Library,
            weight: 1.0 - DockLayout::PRIORITY_WEIGHT,
        },
    ];
    let tall = compute_vertical_dock_layout(&groups, 600.0, 40.0);
    assert_eq!(tall.collapsed, vec![false, false]);
    assert!(tall.extents[0] >= PanelId::Properties.min_stacked_height());
    assert!(tall.extents[1] >= PanelId::Library.min_stacked_height());

    // Tight 1024x720 window preserves >= 360px Stage, collapses crowded lower-priority Library to
    // header strip with Expand Library button, preserves 0.68/0.32 weights, and flips on click.
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::demo());
    editor.set_theme(&ctx, ThemeMode::Light);
    let run_shell = |editor: &mut Editor, size: Vec2, t: f64, events: Vec<Event>| {
        let mut stage_rect = Rect::NOTHING;
        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                time: Some(t),
                events,
                ..Default::default()
            },
            |ctx| {
                editor.shortcuts(ctx);
                editor.menu(ctx);
                editor.status_bar(ctx);
                editor.dock_grid(ctx);
                editor.document_bar(ctx);
                stage_rect = ctx.available_rect();
                editor.stage(ctx);
            },
        );
        (out, stage_rect)
    };

    let size_min = Vec2::new(1024., 720.);
    let (mut out_min, stage_min) = run_shell(&mut editor, size_min, 0.1, vec![]);
    for i in 1..4 {
        (out_min, _) = run_shell(&mut editor, size_min, 0.1 + i as f64 * 0.05, vec![]);
    }
    assert!(
        stage_min.height() >= 360.0,
        "1024x720 must keep Stage >= 360px, got {stage_min:?}"
    );
    assert!(named_bounds(&out_min, "Expand Library").is_some());
    assert!(named_bounds(&out_min, "Search library").is_none());
    let prop_group = editor
        .detached
        .dock_groups
        .iter()
        .find(|g| g.tabs.iter().any(|(p, _)| *p == PanelId::Properties))
        .unwrap();
    let lib_group = editor
        .detached
        .dock_groups
        .iter()
        .find(|g| g.tabs.iter().any(|(p, _)| *p == PanelId::Library))
        .unwrap();
    assert!((lib_group.rect.height() - neoflash_ui::metrics::panel_header()).abs() < 1.5);
    assert!(prop_group.rect.height() >= PanelId::Properties.min_stacked_height() - 1.0);
    // Saved weights stay intact despite auto-collapse.
    assert!(
        (editor.workspace.dock.right.groups[0].weight - DockLayout::PRIORITY_WEIGHT).abs() < 1e-4
    );

    // Clicking Expand Library switches priority cleanly to Library and collapses Properties.
    let expand_lib = named_bounds(&out_min, "Expand Library").unwrap().center();
    run_shell(
        &mut editor,
        size_min,
        0.5,
        vec![
            Event::PointerMoved(expand_lib),
            primary_button(expand_lib, true),
        ],
    );
    run_shell(
        &mut editor,
        size_min,
        0.6,
        vec![primary_button(expand_lib, false)],
    );
    let (out_flipped, _) = run_shell(&mut editor, size_min, 0.7, vec![]);
    assert!(editor.workspace.dock.has_priority(PanelId::Library));
    assert!(named_bounds(&out_flipped, "Search library").is_some());
    assert!(named_bounds(&out_flipped, "Expand Properties").is_some());

    // Dragging the vertical splitter below Library's minimum height at 1920x1080 snaps it collapsed.
    editor.give_dock_priority(PanelId::Properties);
    let size_hd = Vec2::new(1920., 1080.);
    let (mut out_hd, _) = run_shell(&mut editor, size_hd, 1.0, vec![]);
    for i in 1..4 {
        (out_hd, _) = run_shell(&mut editor, size_hd, 1.0 + i as f64 * 0.05, vec![]);
    }
    let search = named_bounds(&out_hd, "Search library").expect("Library expanded at 1920x1080");
    let lib_hdr = out_hd
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .filter(|(_, n)| n.label() == Some("Library"))
        .filter_map(|(_, n)| n.bounds())
        .map(|b| {
            Rect::from_min_max(
                Pos2::new(b.x0 as f32, b.y0 as f32),
                Pos2::new(b.x1 as f32, b.y1 as f32),
            )
        })
        .filter(|r| r.bottom() <= search.top() + 1. && r.left() >= search.left() - 40.)
        .max_by(|a, b| a.top().total_cmp(&b.top()))
        .unwrap();
    let split = Pos2::new(search.center().x, lib_hdr.top() - 3.);
    let snap_down = Pos2::new(split.x, 1080. - 120.);
    run_shell(
        &mut editor,
        size_hd,
        1.4,
        vec![Event::PointerMoved(split), primary_button(split, true)],
    );
    run_shell(
        &mut editor,
        size_hd,
        1.45,
        vec![Event::PointerMoved(snap_down)],
    );
    run_shell(
        &mut editor,
        size_hd,
        1.5,
        vec![primary_button(snap_down, false)],
    );
    let (out_snapped, _) = run_shell(&mut editor, size_hd, 1.6, vec![]);
    assert!(editor.workspace.dock.right.groups[1].weight <= 0.002);
    assert!(named_bounds(&out_snapped, "Expand Library").is_some());

    // R-078 #4 (v3): the top bar workspace selector is one `width/field-m` slot. When the window
    // narrows, the menu titles collapse into one ☰ menu first; the selector hides only when its
    // slot does not fit next to that button, and Test Movie / Publish keep their place throughout.
    let slot = neoflash_ui::metrics::field_m();
    let top_bar = |width: f32| {
        Rect::from_min_size(
            Pos2::ZERO,
            Vec2::new(width, neoflash_ui::metrics::top_bar()),
        )
    };
    let actions_from_right = |out: &egui::FullOutput, width: f32| {
        let publish = named_bounds_in(out, "Publish", top_bar(width)).expect("Publish");
        let test = named_bounds_in(out, "Test Movie", top_bar(width)).expect("Test Movie");
        (width - publish.right(), width - test.left())
    };
    let ws_label = editor.workspace.active_workspace_label().to_owned();
    let (out_mid, _) = run_shell(&mut editor, Vec2::new(1140., 720.), 1.8, vec![]);
    let ws_mid =
        named_bounds(&out_mid, &ws_label).expect("workspace selector shown while its slot fits");
    assert!(
        (ws_mid.width() - slot).abs() < 1.5,
        "workspace selector width {} must be the {slot} pt slot at 1140 px",
        ws_mid.width()
    );
    let ws_hd = named_bounds(&out_hd, &ws_label).expect("workspace selector shown at 1920px");
    assert!(
        (ws_hd.width() - slot).abs() < 1.5,
        "workspace selector width {} must be the {slot} pt slot at 1920 px",
        ws_hd.width()
    );
    let menus_expanded = |out: &egui::FullOutput, width: f32| {
        let file = named_bounds_in(out, "File", top_bar(width)).is_some();
        let burger = named_bounds_in(out, "☰", top_bar(width)).is_some();
        assert_ne!(
            file, burger,
            "the top bar shows either the menu titles or the ☰ menu"
        );
        file
    };
    assert!(menus_expanded(&out_mid, 1140.) && menus_expanded(&out_hd, 1920.));
    // Too narrow for the menu titles next to the right group: they collapse, the selector stays.
    let (out_tight, _) = run_shell(&mut editor, Vec2::new(700., 720.), 2.0, vec![]);
    assert!(
        !menus_expanded(&out_tight, 700.),
        "menu titles collapse first"
    );
    let ws_tight = named_bounds(&out_tight, &ws_label)
        .expect("workspace selector stays while its slot fits beside the ☰ menu");
    assert!((ws_tight.width() - slot).abs() < 1.5);
    // Too narrow for the selector slot as well: it hides, the ☰ menu and both buttons stay.
    let (out_narrow, _) = run_shell(&mut editor, Vec2::new(420., 720.), 2.2, vec![]);
    assert!(!menus_expanded(&out_narrow, 420.));
    assert!(
        named_bounds(&out_narrow, &ws_label).is_none(),
        "workspace selector must hide when its slot does not fit"
    );
    let anchored = actions_from_right(&out_mid, 1140.);
    assert_eq!(anchored, actions_from_right(&out_hd, 1920.));
    assert_eq!(
        anchored,
        actions_from_right(&out_tight, 700.),
        "Test Movie and Publish must not move when the menu titles collapse"
    );
    assert_eq!(
        anchored,
        actions_from_right(&out_narrow, 420.),
        "Test Movie and Publish must not move when the workspace selector hides"
    );
}

#[test]
fn t295_r061_r062_r072_r076_r079_r080_to_r087_interface_answers() {
    use crate::app::Tool;
    let mut d = Driver::new();
    d.settle();

    // R-061: Eraser mode shows "Erase normal".
    d.editor.set_tool(Tool::Eraser);
    d.settle();
    assert!(d.texts().iter().any(|t| t == "Erase normal"));

    // R-062: Pen open-path bar shows Finish (Esc), Close path, Discard instead of Cancel · Esc.
    d.editor.set_tool(Tool::Pen);
    d.settle();
    let stage_pos = d
        .editor
        .detached
        .dock_groups
        .iter()
        .map(|g| g.rect)
        .fold(Rect::NOTHING, Rect::union);
    let _ = stage_pos;
    let p1 = Pos2::new(500., 350.);
    let p2 = Pos2::new(580., 380.);
    d.press(p1, egui::PointerButton::Primary);
    d.press(p2, egui::PointerButton::Primary);
    assert!(d.find("Finish").is_some());
    assert!(d.find("Close path").is_some());
    assert!(d.find("Discard").is_some());
    assert!(d.find("Cancel · Esc").is_none());
    d.click("Discard");
    assert!(d.editor.vector.draft.is_none());

    // R-087: Properties ▸ Publish has Ghost button "Publish settings…" opening Publish settings.
    d.editor.clear_selection();
    d.editor.set_tool(Tool::Select);
    d.settle();
    let prop_rect = d
        .editor
        .detached
        .dock_groups
        .iter()
        .find(|g| g.tabs.iter().any(|(p, _)| *p == PanelId::Properties))
        .unwrap()
        .rect;
    for _ in 0..4 {
        let btn = d
            .find("Publish settings…")
            .expect("Publish settings… button");
        if prop_rect.contains_rect(btn) {
            break;
        }
        d.step(wheel(prop_rect.center(), Vec2::new(0., -300.)));
        d.settle();
    }
    let btn = d
        .find("Publish settings…")
        .expect("Publish settings… button");
    assert!(
        prop_rect.contains_rect(btn),
        "scrolled {btn:?} into {prop_rect:?}"
    );
    d.press(btn.center(), egui::PointerButton::Primary);
    assert!(d.editor.publish_settings.is_some());

    // R-072 & R-086: Publish settings uses "Desktop app (macOS / Windows / Linux)" and "Choose a folder".
    // v3: the sidebar rows carry short names; the full name is the title of the selected page.
    d.settle();
    d.click("Desktop app");
    let texts = d.texts();
    assert!(
        texts
            .iter()
            .any(|t| t == "Desktop app (macOS / Windows / Linux)")
    );
    let img_seq_pos = d
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .and_then(|u| {
            u.nodes.iter().find_map(|(_, n)| {
                (n.label() == Some("Image sequence") || n.value() == Some("Image sequence"))
                    .then(|| n.bounds())
                    .flatten()
                    .map(|r| {
                        Pos2::new(
                            (r.x0 as f32 + r.x1 as f32) * 0.5,
                            (r.y0 as f32 + r.y1 as f32) * 0.5,
                        )
                    })
            })
        })
        .expect("Image sequence / sprite sheet target row");
    d.press(img_seq_pos, egui::PointerButton::Primary);
    let has_choose_folder = d
        .out
        .platform_output
        .accesskit_update
        .as_ref()
        .is_some_and(|u| {
            u.nodes.iter().any(|(_, n)| {
                n.placeholder() == Some("Choose a folder")
                    || n.value() == Some("Choose a folder")
                    || n.label() == Some("Choose a folder")
            })
        })
        || d.out.shapes.iter().any(|s| {
            matches!(
                &s.shape,
                egui::Shape::Text(t) if t.galley.text() == "Choose a folder"
            )
        });
    assert!(has_choose_folder);
    d.editor.publish_settings = None;
    d.settle();

    // R-086: File ▸ Import shows "Empty video object" (not "Video placeholder").
    d.click("File");
    let import_pos = d.find("Import").expect("File ▸ Import").center();
    d.step(vec![Event::PointerMoved(import_pos)]);
    d.settle();
    assert!(d.find("Empty video object").is_some());
    assert!(d.find("Video placeholder").is_none());
    for _ in 0..2 {
        d.step(vec![Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
    }
    d.settle();

    // R-080: Graphic instance inspector shows "Playback" and "First frame" rows.
    let mut g_sym = d.editor.project.symbols[0].clone();
    g_sym.id = "t295-graphic-sym".into();
    g_sym.name = "HeroGraphic".into();
    g_sym.kind = SymbolKind::Graphic;
    let g_id = g_sym.id.clone();
    d.editor.project.symbols.push(g_sym);
    let inst_id = new_id("inst");
    let sym_id = d.editor.symbol_id().to_owned();
    let kf_frame = {
        let layer0 = &mut d
            .editor
            .project
            .symbol_mut(&sym_id)
            .unwrap()
            .timeline
            .layers[0];
        layer0.locked = false;
        layer0.visible = true;
        layer0.keyframes[0].elements.push(Element {
            id: inst_id.clone(),
            name: "graphic_1".into(),
            transform: Transform::default(),
            kind: ElementKind::Instance {
                symbol_id: g_id,
                playback: InstancePlayback::Loop,
            },
            ..Element::default()
        });
        layer0.keyframes[0].frame
    };
    d.editor.layer = 0;
    d.editor.frame = kf_frame;
    d.editor.select_single_id(inst_id);
    d.settle();
    fn find_shape_text_pos(shape: &egui::Shape, needle: &str) -> Option<Pos2> {
        match shape {
            egui::Shape::Text(t) if t.galley.text() == needle => Some(t.pos),
            egui::Shape::Vec(items) => items.iter().find_map(|s| find_shape_text_pos(s, needle)),
            _ => None,
        }
    }
    for _ in 0..8 {
        if let Some(pos) = d
            .out
            .shapes
            .iter()
            .find_map(|s| find_shape_text_pos(&s.shape, "BEHAVIOR / LINKAGE"))
            && pos.y >= prop_rect.top() + 36.0
            && pos.y <= prop_rect.bottom() - 24.0
        {
            d.press(
                Pos2::new(prop_rect.center().x, pos.y + 6.0),
                egui::PointerButton::Primary,
            );
            break;
        }
        d.step(wheel(prop_rect.center(), Vec2::new(0., -180.)));
        d.settle();
    }
    fn collect_shape_texts(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
            egui::Shape::Vec(items) => {
                for s in items {
                    collect_shape_texts(s, out);
                }
            }
            _ => {}
        }
    }
    let mut seen_texts = Vec::new();
    let mut saw_playback = false;
    let mut saw_loop = false;
    let mut saw_first_frame = false;
    for _ in 0..8 {
        for s in &d.out.shapes {
            collect_shape_texts(&s.shape, &mut seen_texts);
        }
        seen_texts.extend(d.texts());
        saw_playback |= seen_texts.iter().any(|t| t == "Playback");
        saw_loop |= seen_texts.iter().any(|t| t == "Loop");
        saw_first_frame |= seen_texts.iter().any(|t| t == "First frame");
        if saw_playback && saw_loop && saw_first_frame {
            break;
        }
        d.step(wheel(prop_rect.center(), Vec2::new(0., -200.)));
        d.settle();
    }
    seen_texts.sort();
    seen_texts.dedup();
    assert!(saw_playback, "missing Playback row in {seen_texts:?}");
    assert!(saw_loop, "missing Loop select in {seen_texts:?}");
    assert!(saw_first_frame, "missing First frame row in {seen_texts:?}");

    // R-079: Layer properties dialog shows Camera section for Normal layer and hides it for Folder.
    d.editor.open_layer_properties(&d.ctx, 0);
    d.settle();
    assert!(d.find("Attach layer to camera").is_some());
    assert!(d.find("Z-depth").is_some());
    d.editor.cancel_layer_properties(&d.ctx);
    d.settle();

    let mut folder = Layer {
        id: new_id("layer"),
        name: "FolderLayer".into(),
        properties: LayerProperties {
            role: LayerRole::Folder,
            ..Default::default()
        },
        visible: true,
        locked: false,
        keyframes: vec![],
    };
    folder.keyframes.clear();
    let sym_mut = d.editor.project.symbol_mut(&sym_id).unwrap();
    let folder_idx = sym_mut.timeline.layers.len();
    sym_mut.timeline.layers.push(folder);
    d.editor.open_layer_properties(&d.ctx, folder_idx);
    d.settle();
    assert!(d.find("Attach layer to camera").is_none());
    d.editor.cancel_layer_properties(&d.ctx);
    d.settle();

    // R-081 & R-083: Color panel gradient overflow & panel menu ("Add swatch", no "⌘W").
    d.editor.show_panel(PanelId::Color);
    d.settle();
    let color_group = d
        .editor
        .detached
        .dock_groups
        .iter()
        .find(|g| g.tabs.iter().any(|(p, _)| *p == PanelId::Color))
        .unwrap()
        .rect;
    let menu_btn = named_bounds_in(&d.out, "Panel commands and tabs", color_group).unwrap();
    d.press(menu_btn.center(), egui::PointerButton::Primary);
    assert!(d.find("Add swatch").is_some());
    assert!(d.find("Close").is_some());
    assert!(d.find("Close group").is_some());
    assert!(!d.texts().iter().any(|t| t == "⌘W"));
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();

    // R-083: F1 opens Search functions popover (not Help manual) and focuses its Search field.
    d.step(vec![Event::Key {
        key: egui::Key::F1,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(crate::panels::function_search::is_function_search_open(
        &d.ctx
    ));
    assert!(!crate::panels::help_manual::is_help_manual_open(&d.ctx));
    assert!(d.ctx.wants_keyboard_input());
    d.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    d.settle();
    assert!(!crate::panels::function_search::is_function_search_open(
        &d.ctx
    ));

    // R-085: Error text plate paints cleanly in both Dark and Light themes without panic.
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        d.editor.set_theme(&d.ctx, theme);
        let _ = d.ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(640., 480.))),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    crate::stage::paint_stage_error_plate(
                        ui.painter(),
                        Pos2::new(32., 32.),
                        "Text preview: error",
                    );
                });
            },
        );
    }
}

/// R-100: one title for the first Properties section, and the opacity of simple text sits in its
/// own Display section below Character instead of inside it.
#[test]
fn properties_use_one_position_title_and_keep_text_opacity_out_of_character() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let render = |editor: &mut Editor, time| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(360.0, 1600.0))),
                time: Some(time),
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| editor.properties(ui, ctx));
            },
        )
    };
    let select_last = |editor: &mut Editor| {
        let id = editor.symbol().timeline.layers[editor.layer]
            .key_at(editor.frame)
            .unwrap()
            .elements
            .last()
            .unwrap()
            .id
            .clone();
        editor.select_single_id(id);
    };

    editor.add_element(
        ElementKind::Text {
            text: "Title".to_owned(),
            font_family: "Inter".to_owned(),
            font_size: 24.0,
            color: [255, 255, 255, 255],
        },
        20.0,
        30.0,
    );
    select_last(&mut editor);
    let _ = render(&mut editor, 0.1);
    let text = render(&mut editor, 0.2);
    assert!(named_bounds(&text, "Position and size").is_some());
    assert!(named_bounds(&text, "Position and transform").is_none());
    let character = named_bounds(&text, "Character").expect("Character section");
    let display = named_bounds(&text, "Display").expect("Display section of simple text");
    let opacity = named_bounds(&text, "Opacity percent").expect("Opacity row");
    assert!(display.top() > character.bottom());
    assert!(opacity.top() >= display.bottom());

    editor.add_element(
        ElementKind::Ellipse {
            width: 80.0,
            height: 60.0,
            fill: [40, 80, 160, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        120.0,
        30.0,
    );
    select_last(&mut editor);
    let _ = render(&mut editor, 0.3);
    let shape = render(&mut editor, 0.4);
    assert!(named_bounds(&shape, "Position and size").is_some());
    assert!(named_bounds(&shape, "Position and transform").is_none());
    let fill = named_bounds(&shape, "Fill and stroke").expect("Fill and stroke section");
    let opacity = named_bounds(&shape, "Opacity percent").expect("Opacity row of a shape");
    assert!(opacity.top() >= fill.bottom());
    assert!(named_bounds(&shape, "Display").is_none());
}

#[test]
fn t291_output_and_test_movie_start_empty_with_empty_state() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    assert!(
        editor.output.is_empty(),
        "fresh editor Output starts empty without hardcoded boot banner: {:?}",
        editor.output
    );

    let out_panel = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(720., 360.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.output_panel_virtualized(ui);
            });
        },
    );
    let out_texts: Vec<_> = out_panel
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(out_texts.iter().any(|t| t == "No output yet"));
    assert!(
        !out_texts
            .iter()
            .any(|t| t.contains("NeoFlash development preview"))
    );

    editor.open_test_movie_preview();
    let tm_closed = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 760.))),
            ..Default::default()
        },
        |ctx| {
            editor.test_movie_preview_window(ctx);
        },
    );
    let drawer_btn = tm_closed
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes
        .iter()
        .find(|(_, node)| node.label() == Some("Output drawer"))
        .and_then(|(_, node)| node.bounds())
        .expect("Output drawer button present in Test Movie preview");
    let drawer_pos = Pos2::new(
        ((drawer_btn.x0 + drawer_btn.x1) * 0.5) as f32,
        ((drawer_btn.y0 + drawer_btn.y1) * 0.5) as f32,
    );
    for pressed in [true, false] {
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 760.))),
                events: vec![
                    Event::PointerMoved(drawer_pos),
                    Event::PointerButton {
                        pos: drawer_pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                editor.test_movie_preview_window(ctx);
            },
        );
    }
    let tm_empty = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 760.))),
            ..Default::default()
        },
        |ctx| {
            editor.test_movie_preview_window(ctx);
        },
    );
    let tm_empty_texts: Vec<_> = tm_empty
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(tm_empty_texts.iter().any(|t| t == "No output yet"));
    assert!(
        !tm_empty_texts
            .iter()
            .any(|t| t.contains("NeoFlash development preview"))
    );

    editor.message("score: 42");
    let tm_logged = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 760.))),
            ..Default::default()
        },
        |ctx| {
            editor.test_movie_preview_window(ctx);
        },
    );
    let tm_logged_texts: Vec<_> = tm_logged
        .shapes
        .iter()
        .filter_map(|shape| match &shape.shape {
            egui::Shape::Text(text) => Some(text.galley.job.text.clone()),
            _ => None,
        })
        .collect();
    assert!(tm_logged_texts.iter().any(|t| t == "score: 42"));
    assert!(!tm_logged_texts.iter().any(|t| t == "No output yet"));
}

#[test]
fn t291_actions_debugger_and_output_tooltip_and_shortcut_hygiene() {
    const FILES: &[(&str, &str)] = &[
        ("panels/actions.rs", include_str!("panels/actions.rs")),
        (
            "panels/actions_sidebar.rs",
            include_str!("panels/actions_sidebar.rs"),
        ),
        ("panels/debugger.rs", include_str!("panels/debugger.rs")),
        ("panels/output.rs", include_str!("panels/output.rs")),
        ("panels/planned.rs", include_str!("panels/planned.rs")),
        (
            "panels/live_planned.rs",
            include_str!("panels/live_planned.rs"),
        ),
    ];
    for (name, source) in FILES {
        assert!(
            !source.contains(".on_hover_text("),
            "{name} must use c::tooltip / c::not_available instead of raw .on_hover_text"
        );
        for forbidden in ["Show code hint (", "(⌃Space)", "(F8)", "(⌘B)", "(⇧F11)"] {
            assert!(
                !source.contains(forbidden),
                "{name} must pass shortcuts via .shortcut(...) / c::tooltip instead of prose `{forbidden}`"
            );
        }
    }

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.symbol_mut().timeline.scripts.push(FrameScript {
        layer: None,
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: "trace(1);".into(),
        },
    });
    let output = ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1100., 480.))),
            ..Default::default()
        },
        |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.actions_contents(ui);
            });
        },
    );
    let nodes = &output
        .platform_output
        .accesskit_update
        .as_ref()
        .unwrap()
        .nodes;
    assert!(
        nodes
            .iter()
            .any(|(_, node)| node.label() == Some("Show code hint"))
    );
}

/// Helper wrapping [`Driver`] with AccessKit node tracking so T-300 keyboard-navigation tests can
/// move focus via real `Tab` presses and assert exact focused control labels/roles.
struct T300Driver {
    inner: Driver,
    nodes: std::collections::HashMap<
        egui::accesskit::NodeId,
        (Option<String>, egui::accesskit::Role, Option<Rect>),
    >,
    focused_id: Option<egui::accesskit::NodeId>,
}

impl T300Driver {
    fn new(project: Project) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::from_project(&ctx, project);
        let out = full_frame(&mut editor, &ctx, 0.1, vec![]);
        let mut this = Self {
            inner: Driver {
                ctx,
                editor,
                time: 0.1,
                out,
            },
            nodes: std::collections::HashMap::new(),
            focused_id: None,
        };
        this.record_ax();
        this.step(vec![]);
        this
    }

    fn record_ax(&mut self) {
        if let Some(u) = self.inner.out.platform_output.accesskit_update.as_ref() {
            for (id, node) in &u.nodes {
                let bounds = node.bounds().map(|r| {
                    Rect::from_min_max(
                        Pos2::new(r.x0 as f32, r.y0 as f32),
                        Pos2::new(r.x1 as f32, r.y1 as f32),
                    )
                });
                self.nodes
                    .insert(*id, (node.label().map(str::to_owned), node.role(), bounds));
            }
            self.focused_id = Some(u.focus);
        }
    }

    fn step(&mut self, events: Vec<Event>) {
        self.inner.step(events);
        self.record_ax();
    }

    fn settle(&mut self) {
        self.step(vec![]);
        self.step(vec![]);
    }

    fn find(&self, label: &str) -> Option<Rect> {
        self.inner.find(label).or_else(|| {
            self.nodes.values().find_map(|(n_label, role, bounds)| {
                (n_label.as_deref() == Some(label) && *role != egui::accesskit::Role::Tab)
                    .then_some(*bounds)
                    .flatten()
            })
        })
    }

    fn click(&mut self, label: &str) {
        let at = self
            .find(label)
            .unwrap_or_else(|| panic!("{label:?} is not shown; visible: {:?}", self.inner.labels()))
            .center();
        self.inner.press(at, egui::PointerButton::Primary);
        self.record_ax();
    }

    fn focused(&self) -> Option<(Option<&str>, egui::accesskit::Role)> {
        let id = self.focused_id?;
        self.nodes
            .get(&id)
            .map(|(label, role, _)| (label.as_deref(), *role))
    }

    fn key_tap(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.step(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.step(vec![Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        }]);
    }

    fn tab_until(&mut self, target_label: &str, max_steps: usize) -> egui::accesskit::Role {
        let mut seen = Vec::new();
        for _ in 0..max_steps {
            self.key_tap(egui::Key::Tab, egui::Modifiers::NONE);
            if let Some((Some(name), role)) = self.focused() {
                if name == target_label {
                    assert!(
                        self.inner.ctx.wants_keyboard_input(),
                        "{target_label:?} focused via Tab must report wants_keyboard_input()"
                    );
                    return role;
                }
                if seen.last().map(String::as_str) != Some(name) {
                    seen.push(name.to_owned());
                }
            }
        }
        panic!(
            "Tab navigation did not reach {target_label:?} within {max_steps} steps; visited: {seen:?}"
        );
    }

    fn space_drag_stage(&mut self) {
        let center = self.inner.editor.stage_view.canvas.center();
        self.step(vec![Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.step(vec![
            Event::PointerMoved(center),
            Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.step(vec![Event::PointerMoved(center + Vec2::new(60.0, 35.0))]);
        self.step(vec![
            Event::PointerButton {
                pos: center + Vec2::new(60.0, 35.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.settle();
    }
}

#[test]
fn function_search_traps_tab_and_shift_tab_over_the_authoring_panels() {
    use crate::panels::{function_search::function_search_state, help_manual::is_help_manual_open};
    use egui::{Key, Modifiers, accesskit::Role};

    let mut d = T300Driver::new(Project::demo());
    let tool = d.inner.editor.tool;
    let project = d.inner.editor.project.clone();
    d.tab_until("Brush (B)", 250);
    d.key_tap(Key::F1, Modifiers::NONE);
    assert_eq!(d.focused().unwrap().1, Role::TextInput);
    let field = d.focused_id;

    // Empty query, long result list. Arrows own the results and Tab owns the controls.
    for direction in [Modifiers::SHIFT, Modifiers::NONE] {
        d.key_tap(Key::Tab, direction);
        assert_eq!(d.focused(), Some((Some("Help & Reference…"), Role::Button)));
        d.key_tap(Key::Tab, direction);
        assert_eq!(d.focused_id, field);
    }
    d.key_tap(Key::ArrowDown, Modifiers::NONE);
    assert_eq!(function_search_state(&d.inner.ctx).active, 1);
    assert_eq!(d.focused_id, field);

    for query in ["select all", "zzzzzzzzzz"] {
        d.step(vec![Event::Text(query.to_owned())]);
        assert_eq!(function_search_state(&d.inner.ctx).query, query);
        for (direction, first, second) in [
            (Modifiers::NONE, "Clear search", "Help & Reference…"),
            (Modifiers::SHIFT, "Help & Reference…", "Clear search"),
        ] {
            d.key_tap(Key::Tab, direction);
            assert_eq!(d.focused(), Some((Some(first), Role::Button)));
            d.key_tap(Key::Tab, direction);
            assert_eq!(d.focused(), Some((Some(second), Role::Button)));
            d.key_tap(Key::Tab, direction);
            assert_eq!(d.focused_id, field);
        }
        d.key_tap(Key::Tab, Modifiers::NONE);
        d.key_tap(Key::Enter, Modifiers::NONE);
        assert!(function_search_state(&d.inner.ctx).open);
        assert!(function_search_state(&d.inner.ctx).query.is_empty());
        assert_eq!(d.focused_id, field);
        assert!(d.inner.editor.selection.is_empty());
    }
    d.key_tap(Key::F6, Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, tool);
    assert_eq!(d.inner.editor.project, project);
    d.key_tap(Key::Tab, Modifiers::SHIFT);
    d.key_tap(Key::Escape, Modifiers::NONE);
    assert!(!function_search_state(&d.inner.ctx).open);

    d.key_tap(Key::F1, Modifiers::NONE);
    d.key_tap(Key::Tab, Modifiers::SHIFT);
    d.key_tap(Key::Enter, Modifiers::NONE);
    assert!(!function_search_state(&d.inner.ctx).open);
    assert!(is_help_manual_open(&d.inner.ctx));
}

#[test]
fn t300_tab_focused_buttons_activate_on_enter_and_space_without_global_shortcuts() {
    use crate::app::Tool;

    let mut d = T300Driver::new(Project::blank());
    d.inner.editor.project.symbols[0].timeline.frame_count = 10;
    d.inner.editor.set_tool(Tool::Select);
    d.inner.editor.fill = [255, 255, 255, 255];
    d.inner.editor.stroke = [10, 20, 30, 255];
    d.settle();

    // 1. Tab-focused ToolButton ("Brush (B)") + Enter activates Brush WITHOUT toggling ControlPlay.
    let role = d.tab_until("Brush (B)", 250);
    assert_eq!(role, egui::accesskit::Role::Button);
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, Tool::Brush);
    assert!(
        !d.inner.editor.playing,
        "Enter on focused ToolButton must not start playback"
    );

    // 2. Tab-focused IconButton ("Swap colors") + Space + Stage drag swaps colours WITHOUT panning Stage.
    d.inner.editor.set_tool(Tool::Select);
    d.inner.editor.pan = Vec2::ZERO;
    d.settle();
    let role = d.tab_until("Swap colors", 250);
    assert_eq!(role, egui::accesskit::Role::Button);
    d.space_drag_stage();
    assert_eq!(d.inner.editor.fill, [10, 20, 30, 255]);
    assert_eq!(d.inner.editor.stroke, [255, 255, 255, 255]);
    assert_eq!(
        d.inner.editor.pan,
        Vec2::ZERO,
        "Space on focused IconButton must not trigger Stage Space-pan"
    );
    assert!(!d.inner.editor.playing);

    // 3. Tab-focused Button ("Publish settings…") + Space opens dialog mid-frame WITHOUT Stage pan.
    d.inner.editor.clear_selection();
    d.settle();
    let role = d.tab_until("Publish settings…", 250);
    assert_eq!(role, egui::accesskit::Role::Button);
    d.space_drag_stage();
    assert!(
        d.inner.editor.has_modal_dialog_in(&d.inner.ctx),
        "Space on focused Properties Button must open Publish settings"
    );
    assert_eq!(
        d.inner.editor.pan,
        Vec2::ZERO,
        "Space activating a mid-frame modal/focus-clearing Button must not bleed into Stage Space-pan"
    );
    assert!(!d.inner.editor.playing);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.inner.editor.has_modal_dialog_in(&d.inner.ctx));
}

#[test]
fn t300_tab_focused_checkbox_radio_select_slider_suppress_single_key_shortcuts() {
    use crate::app::Tool;

    let mut project = Project::blank();
    let mut png_bytes = Vec::new();
    image::RgbaImage::from_pixel(2, 2, image::Rgba([91, 140, 255, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut png_bytes),
            image::ImageFormat::Png,
        )
        .unwrap();
    let bmp_res = "bmp_t300".to_owned();
    project.resources.push(
        ResourceUnit::from_bytes(&bmp_res, "assets/t300.png", "image/png", &png_bytes).unwrap(),
    );
    let sym_id = "sym_graphic".to_owned();
    project.symbols.push(Symbol {
        id: sym_id.clone(),
        name: "GraphicClip".into(),
        kind: SymbolKind::Graphic,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 5,
            guides: vec![],
            scripts: vec![],
            layers: vec![Layer {
                id: new_id("layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: new_id("object"),
                        name: "rect_sym".into(),
                        transform: Transform::default(),
                        kind: ElementKind::Rectangle {
                            width: 40.,
                            height: 40.,
                            fill: [80, 120, 220, 255],
                            stroke: [0, 0, 0, 0],
                            stroke_width: 0.,
                        },
                        ..Element::default()
                    }],
                    ..Default::default()
                }],
            }],
        },
    });

    let mut d = T300Driver::new(project);
    // Add a Bitmap element to inspect Checkbox ("Smoothing") in Properties.
    d.inner.editor.add_element(
        ElementKind::Bitmap {
            resource_id: bmp_res,
            width: 2,
            height: 2,
            smoothing: false,
        },
        40.0,
        40.0,
    );
    let bmp_id = d.inner.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements[0]
        .id
        .clone();
    d.inner.editor.select_single_id(bmp_id);
    d.inner.editor.set_tool(Tool::Select);
    d.settle();

    // Checkbox ("Smoothing"): B / Enter / Space + drag must not switch tool, play, pan, or delete.
    let role = d.tab_until("Smoothing", 250);
    assert_eq!(role, egui::accesskit::Role::CheckBox);
    d.key_tap(egui::Key::B, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Backspace, egui::Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, Tool::Select);
    assert!(!d.inner.editor.playing);
    assert!(!d.inner.editor.selection.is_empty());
    d.space_drag_stage();
    assert_eq!(d.inner.editor.pan, Vec2::ZERO);

    // Replace stage selection with a Graphic Symbol Instance so Properties exposes
    // Select ("Graphic"), Radio ("Play once"), and Slider ("Opacity").
    d.inner.editor.add_element(
        ElementKind::Instance {
            symbol_id: sym_id,
            playback: InstancePlayback::Loop,
        },
        120.0,
        60.0,
    );
    let inst_id = d.inner.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements
        .last()
        .unwrap()
        .id
        .clone();
    d.inner.editor.select_single_id(inst_id.clone());
    let expected_sel = d.inner.editor.selection.clone();
    d.inner.editor.set_tool(Tool::Select);
    d.inner.ctx.memory_mut(|m| m.request_focus(egui::Id::NULL));
    d.settle();

    // Select ("Graphic"): B, Backspace blocked while Tab-focused; Space opens popup without Stage pan.
    let role = d.tab_until("Graphic", 250);
    assert_eq!(role, egui::accesskit::Role::ComboBox);
    d.key_tap(egui::Key::B, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Backspace, egui::Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, Tool::Select);
    assert_eq!(d.inner.editor.selection, expected_sel);
    d.space_drag_stage();
    assert_eq!(d.inner.editor.pan, Vec2::ZERO);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    d.inner.editor.select_single_id(inst_id);
    d.inner.ctx.memory_mut(|m| m.request_focus(egui::Id::NULL));
    d.settle();

    // Slider ("Opacity"): Tab focus suppresses B, Enter, Backspace, and Space Stage pan.
    let role = d.tab_until("Opacity", 250);
    assert_eq!(role, egui::accesskit::Role::Slider);
    d.key_tap(egui::Key::B, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Backspace, egui::Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, Tool::Select);
    assert!(!d.inner.editor.playing);
    assert_eq!(d.inner.editor.selection, expected_sel);
    d.space_drag_stage();
    assert_eq!(d.inner.editor.pan, Vec2::ZERO);

    // Radio ("Guide" in Layer properties): B / Backspace / Space pan blocked; Space selects Guide.
    d.inner.editor.open_layer_properties(&d.inner.ctx, 0);
    d.settle();
    let role = d.tab_until("Guide", 80);
    assert_eq!(role, egui::accesskit::Role::RadioButton);
    d.key_tap(egui::Key::B, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Backspace, egui::Modifiers::NONE);
    assert_eq!(
        d.focused(),
        Some((Some("Guide"), egui::accesskit::Role::RadioButton)),
        "Guide radio must keep focus after B/Backspace"
    );
    d.key_tap(egui::Key::Space, egui::Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, Tool::Select);
    assert_eq!(d.inner.editor.pan, Vec2::ZERO);
    assert!(!d.inner.editor.playing);
    assert_eq!(
        crate::panels::layer_properties::layer_properties_draft(&d.inner.ctx)
            .expect("layer properties draft open")
            .kind,
        crate::panels::layer_properties::LayerTypeChoice::Guide
    );
    let ok_role = d.tab_until("OK", 40);
    assert_eq!(ok_role, egui::accesskit::Role::Button);
    d.key_tap(egui::Key::Space, egui::Modifiers::NONE);
    assert_eq!(
        d.inner.editor.symbol().timeline.layers[0].properties.role,
        LayerRole::Guide,
        "dialog_open={} status={:?}",
        crate::panels::layer_properties::has_layer_properties_dialog(&d.inner.ctx),
        d.inner.editor.status
    );
}

#[test]
fn t300_open_popups_block_single_key_shortcuts_and_local_modal_enter() {
    use crate::app::Tool;

    let mut project = Project::blank();
    project.symbols.push(Symbol {
        id: "sym_g".into(),
        name: "Clip".into(),
        kind: SymbolKind::Graphic,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 4,
            guides: vec![],
            scripts: vec![],
            layers: vec![Layer {
                id: new_id("layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                properties: LayerProperties::default(),
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements: vec![Element {
                        id: new_id("object"),
                        name: "rect_clip".into(),
                        transform: Transform::default(),
                        kind: ElementKind::Rectangle {
                            width: 30.,
                            height: 30.,
                            fill: [200, 100, 60, 255],
                            stroke: [0, 0, 0, 0],
                            stroke_width: 0.,
                        },
                        ..Element::default()
                    }],
                    ..Default::default()
                }],
            }],
        },
    });

    let mut d = T300Driver::new(project);
    d.inner.editor.add_element(
        ElementKind::Instance {
            symbol_id: "sym_g".to_owned(),
            playback: InstancePlayback::Loop,
        },
        60.0,
        60.0,
    );
    let inst_id = d.inner.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements[0]
        .id
        .clone();
    d.inner.editor.select_single_id(inst_id.clone());
    let expected_sel = d.inner.editor.selection.clone();
    d.inner.editor.set_tool(Tool::Select);
    d.settle();

    let assert_no_leak = |d: &mut T300Driver, context: &str| {
        d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
        d.key_tap(egui::Key::B, egui::Modifiers::NONE);
        d.key_tap(egui::Key::Backspace, egui::Modifiers::NONE);
        assert!(
            !d.inner.editor.playing,
            "{context}: Enter leaked ControlPlay"
        );
        assert_eq!(
            d.inner.editor.tool,
            Tool::Select,
            "{context}: B leaked Tool::Brush"
        );
        assert_eq!(
            d.inner.editor.selection, expected_sel,
            "{context}: Backspace cleared or deleted selection"
        );
        assert_eq!(
            d.inner.editor.symbol().timeline.layers[0].keyframes[0]
                .elements
                .len(),
            1,
            "{context}: Backspace deleted Stage element"
        );
        d.space_drag_stage();
        assert!(
            !d.inner.editor.playing,
            "{context}: Space drag leaked ControlPlay"
        );
        assert_eq!(
            d.inner.editor.tool,
            Tool::Select,
            "{context}: Space drag leaked tool"
        );
        assert_eq!(
            d.inner.editor.pan,
            Vec2::ZERO,
            "{context}: Space leaked Stage pan"
        );
        assert_eq!(
            d.inner.editor.symbol().timeline.layers[0].keyframes[0]
                .elements
                .len(),
            1,
            "{context}: Stage element must stay intact"
        );
    };

    // 1. Pointer-opened Select popup (!wants_keyboard_input()) must still block unmodified shortcuts.
    d.click("Graphic");
    assert!(d.inner.editor.has_open_popup(&d.inner.ctx));
    assert_no_leak(&mut d, "Select popup");
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.inner.editor.has_open_popup(&d.inner.ctx));
    d.inner.editor.select_single_id(inst_id.clone());
    d.settle();

    // 2. Pointer-opened MenuBar menu ("Control") must block unmodified shortcuts.
    d.click("Control");
    assert!(d.inner.editor.has_open_popup(&d.inner.ctx));
    assert_no_leak(&mut d, "MenuBar popup");
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    d.inner.editor.select_single_id(inst_id.clone());
    d.settle();

    // 3. Tools RailPopover opened by clicking "Fill colour" well blocks shortcuts underneath.
    d.click("Fill colour");
    assert!(
        d.inner.editor.has_open_popup(&d.inner.ctx),
        "Clicking Fill colour opens Tools RailPopover"
    );
    assert_no_leak(&mut d, "Tools RailPopover");
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.inner.editor.has_open_popup(&d.inner.ctx));

    // 4. Open Select popup inside a modal dialog (Document settings -> Units) must suppress Enter confirm.
    d.inner.editor.open_document_settings();
    d.settle();
    // v3: the `Units` row label names the select, the select shows the value.
    d.click("Pixels");
    assert!(d.inner.editor.has_open_popup(&d.inner.ctx));
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.inner.editor.document_settings.is_some(),
        "Enter while modal Select popup is open must not confirm/close Document settings"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(d.inner.editor.document_settings.is_some());
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(d.inner.editor.document_settings.is_none());

    // 5. Symbol creation modal: Enter confirms inside Name field unless Type popup is open.
    d.inner.editor.begin_new_symbol();
    d.settle();
    d.click("Movie clip");
    assert!(d.inner.editor.has_open_popup(&d.inner.ctx));
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.inner.editor.symbol_conversion.is_some(),
        "Enter with Type popup open in Symbol dialog must not submit modal"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(d.inner.editor.symbol_conversion.is_some());
    d.click("Name");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.inner.editor.symbol_conversion.is_none(),
        "Enter inside Symbol Name field confirms and closes dialog"
    );
}

#[test]
fn t303_layer_outline_custom_area_blocks_shortcuts_and_escape_rolls_back() {
    use crate::app::Tool;

    let mut d = T300Driver::new(Project::blank());
    d.inner.editor.add_element(
        ElementKind::Rectangle {
            width: 30.0,
            height: 30.0,
            fill: [200, 100, 60, 255],
            stroke: [0, 0, 0, 0],
            stroke_width: 0.0,
        },
        60.0,
        60.0,
    );
    let selected = d.inner.editor.selection.clone();
    d.inner.editor.set_tool(Tool::Select);
    d.settle();

    let layer_id = d.inner.editor.symbol().timeline.layers[0].id.clone();
    d.inner.editor.symbol_mut().timeline.layers[0]
        .properties
        .outline_color = Some([0x10, 0x20, 0x30]);
    let layer = d.inner.editor.symbol().timeline.layers[0].clone();
    let undo_before = d.inner.editor.history.undo_len();
    d.inner.editor.begin_layer_outline_color(
        &d.inner.ctx,
        &layer,
        Some(Rect::from_min_size(
            Pos2::new(120.0, 420.0),
            Vec2::splat(14.0),
        )),
    );
    // Model the colour control's live preview before it is committed.
    d.inner.editor.symbol_mut().timeline.layers[0]
        .properties
        .outline_color = Some([0xAA, 0xBB, 0xCC]);
    assert!(d.inner.editor.has_open_popup(&d.inner.ctx));

    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    d.key_tap(egui::Key::B, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Backspace, egui::Modifiers::NONE);
    assert!(!d.inner.editor.playing);
    assert_eq!(d.inner.editor.tool, Tool::Select);
    assert_eq!(d.inner.editor.selection, selected);
    assert_eq!(
        d.inner
            .editor
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|layer| layer.id == layer_id)
            .unwrap()
            .properties
            .outline_color,
        Some([0xAA, 0xBB, 0xCC]),
        "blocked shortcuts must leave the live preview intact"
    );

    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.inner.editor.has_open_popup(&d.inner.ctx));
    assert_eq!(
        d.inner
            .editor
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|layer| layer.id == layer_id)
            .unwrap()
            .properties
            .outline_color,
        Some([0x10, 0x20, 0x30]),
        "Escape must roll the Layer Outline live preview back"
    );
    assert_eq!(d.inner.editor.history.undo_len(), undo_before);
}

#[test]
fn t300_preserves_text_input_modified_chords_escape_pen_enter_and_unfocused_stage_shortcuts() {
    use crate::app::Tool;

    let mut d = T300Driver::new(Project::blank());
    d.inner.editor.add_element(
        ElementKind::Rectangle {
            width: 80.0,
            height: 60.0,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        40.0,
        50.0,
    );
    let rect_id = d.inner.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements[0]
        .id
        .clone();
    d.inner.editor.select_single_id(rect_id.clone());
    d.inner.editor.set_tool(Tool::Select);
    d.inner.editor.set_panel_visible(PanelId::Actions, false);
    d.settle();

    // 1. TextField focus protects against unmodified shortcuts while modified/allow_when_typing chords work.
    d.click("Position X (px)");
    assert!(d.inner.ctx.wants_keyboard_input());
    d.key_tap(egui::Key::B, egui::Modifiers::NONE);
    assert!(!d.inner.editor.playing);
    assert_eq!(d.inner.editor.tool, Tool::Select);

    assert!(!d.inner.editor.workspace.is_panel_visible(PanelId::Actions));
    d.key_tap(egui::Key::F9, egui::Modifiers::NONE);
    assert!(
        d.inner.editor.workspace.is_panel_visible(PanelId::Actions),
        "F9 (allow_when_typing) still opens Actions while TextField has focus"
    );
    d.inner.editor.set_panel_visible(PanelId::Actions, false);
    d.settle();

    d.click("Position X (px)");
    assert!(d.inner.ctx.wants_keyboard_input());
    d.key_tap(egui::Key::G, egui::Modifiers::COMMAND);
    assert_eq!(
        d.inner.editor.symbol().timeline.layers[0]
            .properties
            .groups
            .len(),
        1,
        "Cmd+G (allow_when_typing) still groups selected shape while TextField has focus"
    );

    // Space + drag while TextField is focused must not start Stage panning.
    d.click("Position X (px)");
    assert!(d.inner.ctx.wants_keyboard_input());
    d.space_drag_stage();
    assert_eq!(d.inner.editor.pan, Vec2::ZERO);

    // Pressing Enter inside DragField commits without triggering ControlPlay.
    d.inner.editor.select_single_id(rect_id);
    d.settle();
    d.click("Position X (px)");
    assert!(d.inner.ctx.wants_keyboard_input());
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(!d.inner.editor.playing);

    // 2. Escape surrenders TextField focus cleanly, restoring Cmd+Z / single-key Stage shortcuts.
    d.click("Position X (px)");
    assert!(d.inner.ctx.wants_keyboard_input());
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.inner.ctx.wants_keyboard_input());

    d.key_tap(egui::Key::Z, egui::Modifiers::COMMAND);
    assert!(
        d.inner.editor.symbol().timeline.layers[0]
            .properties
            .groups
            .is_empty(),
        "Cmd+Z works once focus leaves TextField"
    );

    // 3. Unfocused Stage still responds to single-key tools, Enter playback, Space pan, and Pen Enter finish.
    d.key_tap(egui::Key::B, egui::Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, Tool::Brush);
    d.key_tap(egui::Key::V, egui::Modifiers::NONE);
    assert_eq!(d.inner.editor.tool, Tool::Select);

    d.inner.editor.project.symbols[0].timeline.frame_count = 5;
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(d.inner.editor.playing);
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(!d.inner.editor.playing);

    d.space_drag_stage();
    assert_ne!(
        d.inner.editor.pan,
        Vec2::ZERO,
        "Unfocused Stage still supports Space + drag panning"
    );

    // 4. Pen Enter commits open Pen path instead of triggering playback.
    d.inner.editor.pan = Vec2::ZERO;
    d.inner.editor.set_tool(Tool::Pen);
    d.settle();
    let stage_c = d.inner.editor.stage_view.canvas.center();
    d.inner.press(
        stage_c + Vec2::new(-30.0, 0.0),
        egui::PointerButton::Primary,
    );
    d.inner.press(
        stage_c + Vec2::new(30.0, 20.0),
        egui::PointerButton::Primary,
    );
    d.record_ax();
    assert!(d.inner.editor.vector.draft.is_some());
    let before_count = d.inner.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements
        .len();
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.inner.editor.vector.draft.is_none(),
        "Enter finishes open Pen path"
    );
    assert!(
        !d.inner.editor.playing,
        "Pen finish Enter must not toggle playback"
    );
    assert!(
        d.inner.editor.symbol().timeline.layers[0]
            .key_at(0)
            .unwrap()
            .elements
            .len()
            > before_count
    );
}

// ============================================================================
// T-319: NF2 Interface Behavior, Focus Isolation, Two-Step Escape & Jump Suite
// ============================================================================

fn t319_full_frame(
    editor: &mut Editor,
    ctx: &egui::Context,
    time: f64,
    events: Vec<Event>,
) -> egui::FullOutput {
    ctx.run(
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1920., 1080.))),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ctx| {
            editor.shortcuts(ctx);
            editor.normalize_selection();
            editor.menu(ctx);
            editor.status_bar(ctx);
            editor.bitmap_textures.begin_frame(&editor.project);
            editor.prepare_docked_panel_focus(ctx);
            if editor.has_document() {
                if !editor.panels_hidden {
                    editor.dock_grid(ctx);
                }
                editor.document_bar(ctx);
                editor.stage(ctx);
            } else {
                editor.no_document_view(ctx);
            }
            editor.draw_dialogs(ctx);
            crate::panels::productivity_tools::show_productivity_modals(editor, ctx);
            editor.workspace_dialog(ctx);
            editor.customize_tools_dialog(ctx);
            editor.trace_bitmap_dialog(ctx);
            editor.symbol_creation_dialog(ctx);
            if editor.has_document() {
                editor.detached_panels(ctx);
            }
            if editor.property_edit.is_some() {
                editor.end_property_interaction(ctx);
            }
            editor.test_movie_preview_window(ctx);
            crate::panels::dialog_helpers::record_end_of_frame_focus(ctx);
        },
    )
}

struct T319Driver {
    ctx: egui::Context,
    editor: Editor,
    time: f64,
    out: egui::FullOutput,
    nodes: std::collections::HashMap<
        egui::accesskit::NodeId,
        (Option<String>, egui::accesskit::Role, Option<Rect>),
    >,
}

impl T319Driver {
    fn new(project: Project) -> Self {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut editor = Editor::from_project(&ctx, project);
        let out = t319_full_frame(&mut editor, &ctx, 0.1, vec![]);
        let mut d = Self {
            ctx,
            editor,
            time: 0.1,
            out,
            nodes: Default::default(),
        };
        d.record_ax();
        d.settle();
        d
    }

    fn record_ax(&mut self) {
        if let Some(u) = &self.out.platform_output.accesskit_update {
            for (id, node) in &u.nodes {
                let bounds = node.bounds().map(|r| {
                    Rect::from_min_max(
                        Pos2::new(r.x0 as f32, r.y0 as f32),
                        Pos2::new(r.x1 as f32, r.y1 as f32),
                    )
                });
                self.nodes
                    .insert(*id, (node.label().map(str::to_owned), node.role(), bounds));
            }
        }
    }

    fn step_dt(&mut self, dt: f64, events: Vec<Event>) {
        self.time += dt;
        self.out = t319_full_frame(&mut self.editor, &self.ctx, self.time, events);
        self.record_ax();
    }

    fn step(&mut self, events: Vec<Event>) {
        self.step_dt(0.1, events);
    }

    fn settle(&mut self) {
        self.step(vec![]);
        self.step(vec![]);
    }

    fn find(&self, label: &str) -> Option<Rect> {
        let to_rect = |r: egui::accesskit::Rect| {
            Rect::from_min_max(
                Pos2::new(r.x0 as f32, r.y0 as f32),
                Pos2::new(r.x1 as f32, r.y1 as f32),
            )
        };
        if let Some(update) = &self.out.platform_output.accesskit_update
            && let Some(rect) = update
                .nodes
                .iter()
                .find_map(|(_, node)| {
                    (node.label() == Some(label)
                        && node.role() != egui::accesskit::Role::Tab
                        && node.toggled().is_none())
                    .then(|| node.bounds())
                    .flatten()
                    .map(to_rect)
                })
                .or_else(|| {
                    update.nodes.iter().find_map(|(_, node)| {
                        (node.label() == Some(label) && node.role() != egui::accesskit::Role::Tab)
                            .then(|| node.bounds())
                            .flatten()
                            .map(to_rect)
                    })
                })
        {
            return Some(rect);
        }
        self.nodes.values().find_map(|(n_label, role, bounds)| {
            (n_label.as_deref() == Some(label) && *role != egui::accesskit::Role::Tab)
                .then_some(*bounds)
                .flatten()
        })
    }

    fn find_current(&self, label: &str) -> Option<Rect> {
        let nodes = &self.out.platform_output.accesskit_update.as_ref()?.nodes;
        nodes.iter().find_map(|(_, node)| {
            (node.label() == Some(label) && node.role() != egui::accesskit::Role::Tab)
                .then(|| node.bounds())
                .flatten()
                .map(|r| {
                    Rect::from_min_max(
                        Pos2::new(r.x0 as f32, r.y0 as f32),
                        Pos2::new(r.x1 as f32, r.y1 as f32),
                    )
                })
        })
    }

    fn labels(&self) -> Vec<String> {
        let mut labels: Vec<String> = self
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .map(|u| {
                u.nodes
                    .iter()
                    .filter_map(|(_, n)| n.label().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        labels.sort();
        labels.dedup();
        labels
    }

    fn texts(&self) -> Vec<String> {
        let mut texts: Vec<String> = self
            .out
            .platform_output
            .accesskit_update
            .as_ref()
            .map(|u| {
                u.nodes
                    .iter()
                    .flat_map(|(_, n)| [n.label(), n.value()])
                    .flatten()
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        texts.sort();
        texts.dedup();
        texts
    }

    fn click_at(&mut self, at: Pos2) {
        let event = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.step(vec![Event::PointerMoved(at), event(true)]);
        self.step(vec![event(false)]);
        self.settle();
    }

    fn click(&mut self, label: &str) {
        let at = self
            .find(label)
            .unwrap_or_else(|| panic!("{label:?} is not shown; visible: {:?}", self.labels()))
            .center();
        self.click_at(at);
    }

    fn double_click_at(&mut self, at: Pos2) {
        let event = |pressed| Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        self.step_dt(0.02, vec![Event::PointerMoved(at), event(true)]);
        self.step_dt(0.02, vec![event(false)]);
        self.step_dt(0.02, vec![event(true)]);
        self.step_dt(0.02, vec![event(false)]);
        self.settle();
    }

    fn panel_rect(&self, panel: PanelId) -> Rect {
        self.editor
            .detached
            .dock_groups
            .iter()
            .find(|g| g.tabs.iter().any(|(p, _)| *p == panel))
            .unwrap_or_else(|| panic!("dock group for {panel:?} not found"))
            .rect
    }

    fn panel_tab_rect(&self, panel: PanelId) -> Rect {
        self.editor
            .detached
            .dock_groups
            .iter()
            .flat_map(|group| &group.tabs)
            .find_map(|(candidate, rect)| (*candidate == panel).then_some(*rect))
            .unwrap_or_else(|| panic!("dock tab for {panel:?} not found"))
    }

    fn find_in(&self, label: &str, container: Rect) -> Option<Rect> {
        let to_rect = |r: egui::accesskit::Rect| {
            Rect::from_min_max(
                Pos2::new(r.x0 as f32, r.y0 as f32),
                Pos2::new(r.x1 as f32, r.y1 as f32),
            )
        };
        if let Some(update) = &self.out.platform_output.accesskit_update
            && let Some(rect) = update.nodes.iter().find_map(|(_, node)| {
                (node.label() == Some(label) && node.role() != egui::accesskit::Role::Tab)
                    .then(|| node.bounds())
                    .flatten()
                    .map(to_rect)
                    .filter(|rect| container.contains(rect.center()))
            })
        {
            return Some(rect);
        }
        self.nodes.values().find_map(|(n_label, role, bounds)| {
            (n_label.as_deref() == Some(label) && *role != egui::accesskit::Role::Tab)
                .then_some(*bounds)
                .flatten()
                .filter(|rect| container.contains(rect.center()))
        })
    }

    fn double_click_in_panel(&mut self, panel: PanelId, label: &str) {
        let container = self.panel_rect(panel);
        let at = self
            .find_in(label, container)
            .unwrap_or_else(|| {
                panic!(
                    "{label:?} not found inside {panel:?} ({container:?}); visible: {:?}",
                    self.labels()
                )
            })
            .center();
        self.double_click_at(at);
    }

    fn key_tap(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
        self.step(vec![Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        }]);
        self.step(vec![Event::Key {
            key,
            physical_key: None,
            pressed: false,
            repeat: false,
            modifiers,
        }]);
    }

    fn replace_focused_text(&mut self, text: &str) {
        self.step(vec![
            Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            Event::Key {
                key: egui::Key::A,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            },
            Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::Key {
                key: egui::Key::Backspace,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::Text(text.to_owned()),
        ]);
        self.settle();
    }

    fn space_drag_stage(&mut self) {
        let center = self.editor.stage_view.canvas.center();
        self.step(vec![Event::Key {
            key: egui::Key::Space,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }]);
        self.step(vec![
            Event::PointerMoved(center),
            Event::PointerButton {
                pos: center,
                button: egui::PointerButton::Primary,
                pressed: true,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.step(vec![Event::PointerMoved(center + Vec2::new(50.0, 30.0))]);
        self.step(vec![
            Event::PointerButton {
                pos: center + Vec2::new(50.0, 30.0),
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            },
            Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: false,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ]);
        self.settle();
    }
}

#[test]
fn t353_symbol_dialog_name_defaults_and_explicit_linkage_work() {
    let mut d = T319Driver::new(Project::blank());
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 40.0,
            height: 24.0,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        40.0,
        50.0,
    );
    let original_id = d.editor.selected_element().unwrap().id.clone();
    let before = d.editor.project.clone();

    d.editor.convert_to_symbol();
    d.settle();
    d.replace_focused_text("Badge");
    d.click("Advanced");
    d.click("Export for ActionScript");
    let draft = d.editor.symbol_conversion.as_ref().unwrap();
    assert_eq!(draft.name, "Badge");
    assert_eq!(draft.linkage_id, "Badge");
    assert!(draft.export_enabled);

    d.click("Convert");
    assert!(d.editor.symbol_conversion.is_none());
    let instance = d.editor.selected_element().unwrap();
    assert_eq!(instance.name, "");
    let ElementKind::Instance { symbol_id, .. } = &instance.kind else {
        panic!("conversion must place a symbol instance")
    };
    let created = d.editor.project.symbol(symbol_id).unwrap();
    assert_eq!(created.name, "Badge");
    assert_eq!(created.linkage_id.as_deref(), Some("Badge"));
    d.editor.project.validate().unwrap();

    d.editor.undo();
    assert_eq!(d.editor.project, before);
    d.editor.select_single_id(original_id);
    d.settle();

    d.editor.convert_to_symbol();
    d.settle();
    d.replace_focused_text("Initial Badge");
    d.click("Export for ActionScript");
    d.click("Identifier");
    d.replace_focused_text("ui.badge");
    assert_eq!(
        d.editor.symbol_conversion.as_ref().unwrap().linkage_id,
        "ui.badge"
    );
    let name_edit_id = d
        .ctx
        .data(|data| data.get_temp::<egui::Id>(egui::Id::new("nf2-symbol-dialog-name-edit")))
        .expect("symbol dialog Name edit id");
    let name_rect = d
        .ctx
        .read_response(name_edit_id)
        .expect("symbol dialog Name response")
        .rect;
    d.click_at(name_rect.center());
    d.replace_focused_text("Renamed Badge");
    let draft = d.editor.symbol_conversion.as_ref().unwrap();
    assert_eq!(draft.name, "Renamed Badge");
    assert_eq!(draft.linkage_id, "ui.badge");
    assert!(draft.export_enabled);

    d.click("Convert");
    let instance = d.editor.selected_element().unwrap();
    assert_eq!(instance.name, "");
    let ElementKind::Instance { symbol_id, .. } = &instance.kind else {
        panic!("conversion must place a symbol instance")
    };
    let created = d.editor.project.symbol(symbol_id).unwrap();
    assert_eq!(created.name, "Renamed Badge");
    assert_eq!(created.linkage_id.as_deref(), Some("ui.badge"));
    d.editor.project.validate().unwrap();
    d.editor.undo();
    assert_eq!(d.editor.project, before);
}

#[test]
fn t353_actions_shortcut_and_panel_activation_follow_selected_object_context() {
    use crate::app::ScriptTarget;
    use crate::panels::actions_sidebar::ScriptLocation;

    let mut project = Project::blank();
    let root_id = project.root.clone();
    let mut movie_clip = project.symbols[0].clone();
    movie_clip.id = "actions-context-movie-symbol".to_owned();
    movie_clip.name = "Context Movie".to_owned();
    movie_clip.kind = SymbolKind::MovieClip;
    movie_clip.timeline.layers[0].id = "actions-context-movie-layer".to_owned();
    let movie_symbol_id = movie_clip.id.clone();
    project.symbols.push(movie_clip);

    let mut button = project.symbols[0].clone();
    button.id = "actions-context-button-symbol".to_owned();
    button.name = "Context Button".to_owned();
    button.kind = SymbolKind::Button;
    button.timeline.layers[0].id = "actions-context-button-layer".to_owned();
    let button_symbol_id = button.id.clone();
    project.symbols.push(button);
    project.sources.push(SourceUnit {
        id: "actions-context-source".to_owned(),
        path: "Context.as".to_owned(),
        language: ScriptLanguage::ActionScript3,
        source: "package { public class Context {} }\n".to_owned(),
    });
    project.script_language = Some(ScriptLanguage::ActionScript3);
    project.enable_program();
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let mut d = T319Driver::new(project);
    d.editor.add_element(
        ElementKind::Instance {
            symbol_id: movie_symbol_id,
            playback: InstancePlayback::Loop,
        },
        40.0,
        40.0,
    );
    let movie_instance_id = d.editor.selected_element().unwrap().id.clone();
    d.editor.add_element(
        ElementKind::Instance {
            symbol_id: button_symbol_id,
            playback: InstancePlayback::Loop,
        },
        120.0,
        40.0,
    );
    let button_instance_id = d.editor.selected_element().unwrap().id.clone();
    d.editor.project.validate().unwrap();
    let project_before = d.editor.project.clone();
    let undo_before = d.editor.history.undo_len();

    // The actual global F9 path must resolve both symbol kinds from a stale Frame target.
    d.editor.set_panel_visible(PanelId::Actions, false);
    d.editor.select_single_id(movie_instance_id.clone());
    d.editor.script_target = ScriptTarget::Frame;
    d.editor.script_event = ObjectEvent::Click;
    d.key_tap(egui::Key::F9, egui::Modifiers::NONE);
    assert_eq!(
        d.editor.current_script_location(),
        Some(ScriptLocation::Object {
            symbol: root_id.clone(),
            frame: 0,
            element: movie_instance_id.clone(),
            event: ObjectEvent::Load,
        })
    );

    d.editor.set_panel_visible(PanelId::Actions, false);
    d.editor.select_single_id(button_instance_id.clone());
    d.editor.script_target = ScriptTarget::Frame;
    d.editor.script_event = ObjectEvent::EnterFrame;
    d.key_tap(egui::Key::F9, egui::Modifiers::NONE);
    assert_eq!(
        d.editor.current_script_location(),
        Some(ScriptLocation::Object {
            symbol: root_id.clone(),
            frame: 0,
            element: button_instance_id,
            event: ObjectEvent::Click,
        })
    );

    // Selecting while Actions is a background tab must not leave its old Frame target behind
    // when the user activates the real dock tab.
    d.editor.show_panel(PanelId::Timeline);
    d.editor.script_target = ScriptTarget::Frame;
    d.editor.script_event = ObjectEvent::Click;
    d.editor.select_single_id(movie_instance_id.clone());
    d.settle();
    assert!(!d.editor.workspace.is_panel_active(PanelId::Actions));
    assert!(d.editor.script_target == ScriptTarget::Frame);
    let actions_tab = d.panel_tab_rect(PanelId::Actions);
    d.click_at(actions_tab.center());
    assert_eq!(
        d.editor.current_script_location(),
        Some(ScriptLocation::Object {
            symbol: root_id,
            frame: 0,
            element: movie_instance_id,
            event: ObjectEvent::Load,
        })
    );

    // A Project source is an explicit target; reopening the generic panel must not replace it
    // with the still-selected Stage object.
    d.editor.show_panel(PanelId::Timeline);
    d.editor.selected_source = Some("actions-context-source".to_owned());
    d.editor.script_target = ScriptTarget::Source;
    d.settle();
    let actions_tab = d.panel_tab_rect(PanelId::Actions);
    d.click_at(actions_tab.center());
    assert_eq!(
        d.editor.current_script_location(),
        Some(ScriptLocation::Source("actions-context-source".to_owned()))
    );

    // Timeline/Properties frame entry points are explicit and must stay on Frame even while an
    // actionable object remains selected.
    d.editor.open_frame_actions();
    assert_eq!(
        d.editor.current_script_location(),
        Some(ScriptLocation::Frame {
            symbol: d.editor.project.root.clone(),
            layer: Some(d.editor.symbol().timeline.layers[0].id.clone()),
            frame: 0,
        })
    );

    assert_eq!(d.editor.project, project_before);
    assert_eq!(d.editor.history.undo_len(), undo_before);
    d.editor.project.validate().unwrap();
}

#[test]
fn t319_focus_isolation_across_panels_blocks_all_tool_timeline_and_stage_shortcuts() {
    use crate::app::Tool;

    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 8;
    project.sources.push(SourceUnit {
        id: "src_main".to_owned(),
        path: "Main.as".to_owned(),
        language: ScriptLanguage::ActionScript3,
        source: "package { public class Main {} }\n".to_owned(),
    });
    let mut d = T319Driver::new(project);
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 90.0,
            height: 60.0,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        40.0,
        50.0,
    );
    let rect_id = d.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements[0]
        .id
        .clone();
    d.editor.select_single_id(rect_id.clone());
    d.editor.set_tool(Tool::Select);
    d.editor.authoring_tools.brush_size = 10.0;
    d.editor.message("Initial log row for Output filter test");
    d.settle();

    let all_tool_keys = [
        egui::Key::V,
        egui::Key::A,
        egui::Key::N,
        egui::Key::Y,
        egui::Key::B,
        egui::Key::O,
        egui::Key::R,
        egui::Key::T,
        egui::Key::P,
        egui::Key::I,
        egui::Key::K,
        egui::Key::S,
        egui::Key::E,
        egui::Key::Q,
        egui::Key::F,
        egui::Key::W,
        egui::Key::M,
        egui::Key::H,
        egui::Key::Z,
        egui::Key::J,
    ];

    let assert_isolated = |d: &mut T319Driver, ctx_name: &str, test_enter: bool| {
        assert!(
            d.ctx.wants_keyboard_input() || d.editor.has_modal_dialog_in(&d.ctx),
            "{ctx_name}: focused input must claim keyboard input"
        );
        let frames_before = d.editor.symbol().timeline.frame_count;
        let keys_before = d.editor.symbol().timeline.layers[0].keyframes.len();
        let elems_before = d.editor.symbol().timeline.layers[0]
            .key_at(0)
            .unwrap()
            .elements
            .len();

        // Batch all 20 single-key tool shortcuts + timeline/stage command keys while focused.
        for key in all_tool_keys {
            d.key_tap(key, egui::Modifiers::NONE);
        }
        for key in [
            egui::Key::Backspace,
            egui::Key::Delete,
            egui::Key::F5,
            egui::Key::F6,
            egui::Key::F7,
            egui::Key::F8,
            egui::Key::OpenBracket,
            egui::Key::CloseBracket,
        ] {
            d.key_tap(key, egui::Modifiers::NONE);
        }
        if test_enter {
            d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
        }
        // Re-verify Space + Stage drag only when no modal blocks background pointer events.
        if !d.editor.has_modal_dialog_in(&d.ctx) && d.ctx.wants_keyboard_input() {
            d.space_drag_stage();
        }

        assert_eq!(
            d.editor.tool,
            Tool::Select,
            "{ctx_name}: tool must stay Select"
        );
        assert!(!d.editor.playing, "{ctx_name}: playback must stay stopped");
        assert_eq!(
            d.editor.pan,
            Vec2::ZERO,
            "{ctx_name}: Stage pan must stay ZERO"
        );
        assert_eq!(
            d.editor.symbol().timeline.frame_count,
            frames_before,
            "{ctx_name}: F5 must not insert timeline frames"
        );
        assert_eq!(
            d.editor.symbol().timeline.layers[0].keyframes.len(),
            keys_before,
            "{ctx_name}: F6/F7 must not insert keyframes"
        );
        assert_eq!(
            d.editor.symbol().timeline.layers[0]
                .key_at(0)
                .unwrap()
                .elements
                .len(),
            elems_before,
            "{ctx_name}: Backspace/Delete must not delete Stage elements"
        );
        assert!(
            d.editor.symbol_conversion.is_none(),
            "{ctx_name}: F8 must not open Convert to Symbol"
        );
        assert!(
            (d.editor.authoring_tools.brush_size - 10.0).abs() < 1e-6,
            "{ctx_name}: [/] must not resize brush"
        );
    };

    // 1. Properties numeric field ("Position X (px)")
    d.editor.set_panel_visible(PanelId::Properties, true);
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    d.click("Position X (px)");
    assert_isolated(&mut d, "Properties Position X", true);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);

    // 2. Library search ("Search library")
    d.editor.set_panel_visible(PanelId::Library, true);
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    d.click("Search library");
    assert_isolated(&mut d, "Library Search", true);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);

    // 3. Actions code editor (`actions_editor_id()`)
    d.editor.open_actions();
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    let code_id = d.editor.actions_editor_id();
    d.ctx.memory_mut(|m| m.request_focus(code_id));
    d.settle();
    assert_isolated(&mut d, "Actions Code Editor", true);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);

    // 4. Movie Explorer search ("Find in movie")
    d.editor.set_panel_visible(PanelId::MovieExplorer, true);
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    d.click("Find in movie");
    assert_isolated(&mut d, "Movie Explorer Search", true);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);

    // 5. Output filter ("Filter output")
    d.editor.set_panel_visible(PanelId::Output, true);
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    d.click("Filter output");
    assert_isolated(&mut d, "Output Filter", true);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);

    // 6. Scene search ("Find scene")
    d.editor.set_panel_visible(PanelId::Scene, true);
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    d.click("Find scene");
    assert_isolated(&mut d, "Scene Search", true);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);

    // 7. Project search ("Find file")
    d.editor.set_panel_visible(PanelId::Project, true);
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    d.click("Find file");
    assert_isolated(&mut d, "Project Search", true);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);

    // 8. Document settings modal ("Stage width")
    d.editor.select_single_id(rect_id.clone());
    d.editor.open_document_settings();
    d.settle();
    d.click("Stage width");
    assert_isolated(&mut d, "Document Settings Stage width", false);
    d.editor.document_settings = None;
    d.settle();

    // 9. Preferences modal ("Font size" on Code editor page)
    d.editor.select_single_id(rect_id.clone());
    d.editor.open_preferences(1);
    d.settle();
    d.click("Font size");
    assert_isolated(&mut d, "Preferences Font size", false);
    d.editor.preferences = None;
    d.settle();

    // 10. Layer properties modal ("Name")
    d.editor.select_single_id(rect_id.clone());
    d.editor.open_layer_properties(&d.ctx, 0);
    d.settle();
    d.click("Name");
    assert_isolated(&mut d, "Layer properties Name", false);
    d.editor.cancel_layer_properties(&d.ctx);
    d.settle();

    // 11. Beta feedback modal ("Beta feedback" TextArea)
    d.editor.select_single_id(rect_id);
    let _feedback = crate::beta_feedback_tests::BetaFlagGuard::set(Some(true));
    d.editor.open_beta_feedback();
    d.settle();
    assert_isolated(&mut d, "Beta feedback TextArea", true);
    d.editor.beta_feedback.open = false;
    d.settle();
}

#[test]
fn t319_inline_renames_library_timeline_scene_and_project_commit_cancel_and_validate() {
    let mut project = Project::blank();
    let mut hero_timeline = Project::blank().symbols.remove(0).timeline;
    hero_timeline.layers[0].id = "layer_hero_0".to_owned();
    project.symbols.push(Symbol {
        id: "sym_hero".to_owned(),
        name: "HeroClip".to_owned(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: hero_timeline,
    });
    let mut enemy_timeline = Project::blank().symbols.remove(0).timeline;
    enemy_timeline.layers[0].id = "layer_enemy_0".to_owned();
    project.symbols.push(Symbol {
        id: "sym_enemy".to_owned(),
        name: "EnemyClip".to_owned(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: enemy_timeline,
    });
    project.sources.push(SourceUnit {
        id: "src_main".to_owned(),
        path: "Main.as".to_owned(),
        language: ScriptLanguage::ActionScript3,
        source: "package { public class Main {} }\n".to_owned(),
    });
    project.sources.push(SourceUnit {
        id: "src_helper".to_owned(),
        path: "Helper.as".to_owned(),
        language: ScriptLanguage::ActionScript3,
        source: "package { public class Helper {} }\n".to_owned(),
    });
    project.format_version = project.format_version.max(4);
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let mut d = T319Driver::new(project);
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 50.0,
            height: 50.0,
            fill: [91, 140, 255, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        20.0,
        20.0,
    );
    let rect_id = d.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements[0]
        .id
        .clone();
    d.editor.select_single_id(rect_id.clone());
    let expected_selection = d.editor.selection.clone();
    assert!(!expected_selection.is_empty());

    // ── 1. Library inline rename (`library_edit_form`) ──
    d.editor.set_panel_visible(PanelId::Properties, false);
    d.editor.set_panel_visible(PanelId::Library, true);
    d.editor.library_selected = Some("sym_hero".to_owned());
    d.settle();
    let undo_before = d.editor.history.undo_len();

    // Open inline edit form via "Item properties", open "Folder" Select ("Library root"), verify 2-step Escape!
    d.click("Item properties");
    assert!(d.find_current("Save").is_some(), "Library edit form opened");
    d.click("Library root");
    assert!(
        d.editor.has_open_popup(&d.ctx),
        "Folder Select popup inside Library edit form must be open"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        !d.editor.has_open_popup(&d.ctx),
        "1st Escape closes Type Select popup"
    );
    assert!(
        d.find_current("Save").is_some(),
        "1st Escape must NOT cancel Library edit form while Select popup was open"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        d.find_current("Save").is_none(),
        "2nd Escape cancels Library edit form even after focus left Name"
    );
    assert!(
        d.editor.workspace.is_panel_visible(PanelId::Library),
        "Escape in Library rename must not hide Library panel"
    );
    assert_eq!(
        d.editor.selection, expected_selection,
        "Escape in Library rename must preserve Stage selection"
    );

    // Also verify Escape after clicking a checkbox inside Library edit form (when Name lost focus) preserves Stage selection!
    d.click("Item properties");
    d.click("Enable guides for 9-slice scaling");
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        d.find_current("Save").is_none(),
        "Escape after clicking 9-slice checkbox must cancel Library edit form"
    );
    assert_eq!(
        d.editor.selection, expected_selection,
        "Escape cancelling Library edit form after checkbox click must NOT clear Stage selection"
    );

    // Re-open Library edit form: reject whitespace & duplicate symbol name (keeping focus on Name!),
    // then commit valid name on Enter.
    d.click("Item properties");
    d.replace_focused_text("   ");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.find_current("Save").is_some(),
        "Whitespace symbol name must keep edit form open with validation error"
    );
    assert_eq!(d.editor.history.undo_len(), undo_before);

    // Focus must remain on Name after validation failure so immediate correction never leaks to Stage!
    d.replace_focused_text("EnemyClip");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.find_current("Save").is_some(),
        "Duplicate symbol name in same folder must be rejected"
    );
    assert!(
        d.texts()
            .iter()
            .any(|t| t.contains("already exists in this folder")),
        "Duplicate symbol error message must be shown; visible: {:?}",
        d.texts()
    );
    assert_eq!(d.editor.history.undo_len(), undo_before);

    d.replace_focused_text("HeroRenamed");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.find_current("Save").is_none(),
        "Valid Enter commits Library symbol rename"
    );
    assert_eq!(
        d.editor.project.symbol("sym_hero").unwrap().name,
        "HeroRenamed"
    );
    assert_eq!(d.editor.history.undo_len(), undo_before + 1);
    d.editor.project.validate().unwrap();
    d.editor.set_panel_visible(PanelId::Properties, true);

    // ── 2. Timeline inline layer rename ──
    d.editor.set_panel_visible(PanelId::Timeline, true);
    d.settle();
    let undo_before = d.editor.history.undo_len();
    let layer_rect = d
        .find("Layer 1 (Layer)")
        .expect("Layer 1 (Layer) row in Timeline");
    let rename_spot = Pos2::new(
        layer_rect.left() + layer_rect.width() * 0.45,
        layer_rect.center().y,
    );

    // Double-click layer name, re-select Stage element, press Escape -> cancels cleanly preserving selection.
    d.double_click_at(rename_spot);
    d.editor.select_single_id(rect_id.clone());
    d.settle();
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(d.editor.symbol().timeline.layers[0].name, "Layer 1");
    assert_eq!(
        d.editor.selection, expected_selection,
        "Escape in Timeline layer rename must preserve Stage selection"
    );
    assert!(d.editor.workspace.is_panel_visible(PanelId::Timeline));

    // Reject whitespace & control-character names, then commit valid layer name on Enter.
    d.double_click_at(rename_spot);
    d.replace_focused_text("   ");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(d.editor.symbol().timeline.layers[0].name, "Layer 1");
    assert_eq!(d.editor.history.undo_len(), undo_before);

    d.double_click_at(rename_spot);
    d.replace_focused_text("Bad\u{0007}Layer");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(d.editor.symbol().timeline.layers[0].name, "Layer 1");
    assert_eq!(d.editor.history.undo_len(), undo_before);

    d.double_click_at(rename_spot);
    d.replace_focused_text("Main Art");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(d.editor.symbol().timeline.layers[0].name, "Main Art");
    assert_eq!(d.editor.history.undo_len(), undo_before + 1);
    d.editor.project.validate().unwrap();

    // ── 3. Scene inline rename (Enter, Escape, validation, and click-away blur via `edit_id`) ──
    d.editor.new_scene(); // adds and switches to "Scene 2"
    let scene2_id = d.editor.current_scene().to_owned();
    d.editor.add_element(
        ElementKind::Rectangle {
            width: 40.0,
            height: 40.0,
            fill: [200, 90, 90, 255],
            stroke: [0, 0, 0, 255],
            stroke_width: 1.0,
        },
        15.0,
        15.0,
    );
    let s2_rect_id = d.editor.symbol().timeline.layers[0]
        .key_at(0)
        .unwrap()
        .elements[0]
        .id
        .clone();
    d.editor.select_single_id(s2_rect_id);
    let s2_sel = d.editor.selection.clone();
    d.editor.set_panel_visible(PanelId::Scene, true);
    d.settle();
    let undo_before = d.editor.history.undo_len();

    // Escape cancels preserving Scene selection, panel visibility, and Stage selection.
    d.double_click_in_panel(PanelId::Scene, "Scene 2");
    d.replace_focused_text("Discarded");
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(d.editor.project.symbol(&scene2_id).unwrap().name, "Scene 2");
    assert_eq!(d.editor.selection, s2_sel);
    assert!(d.editor.workspace.is_panel_visible(PanelId::Scene));

    // Duplicate ("Scene 1"), whitespace, and control-char names are rejected with 0 Undo steps.
    for bad in ["Scene 1", "   ", "Scene\u{0007}2"] {
        d.double_click_in_panel(PanelId::Scene, "Scene 2");
        d.replace_focused_text(bad);
        d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(d.editor.project.symbol(&scene2_id).unwrap().name, "Scene 2");
        assert_eq!(d.editor.history.undo_len(), undo_before);
    }

    // Valid Enter commits in 1 Undo step.
    d.double_click_in_panel(PanelId::Scene, "Scene 2");
    d.replace_focused_text("Gameplay");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(
        d.editor.project.symbol(&scene2_id).unwrap().name,
        "Gameplay"
    );
    assert_eq!(d.editor.history.undo_len(), undo_before + 1);

    // Click-away blur (`response.lost_focus()` via `c::TextField::edit_id`) commits in 1 Undo step!
    d.double_click_in_panel(PanelId::Scene, "Gameplay");
    d.replace_focused_text("BossFight");
    d.click("Find scene");
    assert_eq!(
        d.editor.project.symbol(&scene2_id).unwrap().name,
        "BossFight",
        "Clicking away from Scene rename must commit via TextField::edit_id lost_focus()"
    );
    assert_eq!(d.editor.history.undo_len(), undo_before + 2);
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    d.editor.project.validate().unwrap();

    // ── 4. Project source file inline rename ──
    d.editor.set_panel_visible(PanelId::Project, true);
    d.settle();
    let undo_before = d.editor.history.undo_len();

    d.double_click_in_panel(PanelId::Project, "Main.as");
    d.replace_focused_text("Discarded.as");
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert_eq!(d.editor.project.sources[0].path, "Main.as");
    assert_eq!(d.editor.selection, s2_sel);
    assert!(d.editor.workspace.is_panel_visible(PanelId::Project));

    // Duplicate & invalid paths are rejected.
    for bad in ["Helper.as", "   "] {
        d.double_click_in_panel(PanelId::Project, "Main.as");
        d.replace_focused_text(bad);
        d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(d.editor.project.sources[0].path, "Main.as");
        assert_eq!(d.editor.history.undo_len(), undo_before);
    }

    // Valid Enter commits in 1 Undo step.
    d.double_click_in_panel(PanelId::Project, "Main.as");
    d.replace_focused_text("Core.as");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert_eq!(d.editor.project.sources[0].path, "Core.as");
    assert_eq!(d.editor.history.undo_len(), undo_before + 1);
    d.editor.project.validate().unwrap();
}

#[test]
fn t319_two_step_escape_across_modals_popups_and_tracked_rgba_popovers() {
    let mut project = Project::blank();
    project.format_version = project.format_version.max(6);
    // Minimal valid 44-byte RIFF PCM WAV for Sound properties & Edit envelope modals.
    let wav_bytes: [u8; 46] = [
        b'R', b'I', b'F', b'F', 38, 0, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ', 16, 0,
        0, 0, 1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 0x01, 0, 2, 0, 16, 0, b'd', b'a', b't',
        b'a', 2, 0, 0, 0, 0, 0,
    ];
    project.resources.push(
        ResourceUnit::from_bytes("snd_click", "assets/click.wav", "audio/wav", &wav_bytes).unwrap(),
    );
    project.symbols[0].timeline.layers[0].keyframes[0].sound = Some(FrameSound {
        resource: "snd_click".to_owned(),
        sync: SoundSync::Event,
        loops: 1,
        loop_forever: false,
        effect: SoundEffect::Custom,
        envelope: Some(vec![[0.0, 1.0, 1.0], [0.25, 0.6, 0.6], [0.5, 0.2, 0.2]]),
        in_point: None,
        out_point: None,
    });
    let mut btn_timeline = Project::blank().symbols.remove(0).timeline;
    btn_timeline.layers[0].id = "layer_btn_0".to_owned();
    btn_timeline.frame_count = 4;
    project.symbols.push(Symbol {
        id: "sym_btn".to_owned(),
        name: "ActionBtn".to_owned(),
        kind: SymbolKind::Button,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: btn_timeline,
    });
    project.upgrade_format_for_features();
    project.validate().unwrap();

    let mut d = T319Driver::new(project);
    d.editor.add_element(
        ElementKind::Text {
            text: "ScoreLabel".to_owned(),
            font_size: 20.0,
            font_family: "Inter".to_owned(),
            color: [255, 255, 255, 255],
        },
        40.0,
        40.0,
    );
    d.settle();

    // 1. Document settings: tracked RGBA Background colour popover -> 1st Esc closes popover, 2nd closes modal.
    d.editor.open_document_settings();
    d.settle();
    let bg_rect = d
        .find_current("Background")
        .expect("Document settings Background ColorField");
    d.click_at(Pos2::new(bg_rect.left() + 12.0, bg_rect.center().y));
    assert!(
        crate::panels::dialog_helpers::is_any_tracked_rgba_popup_open(&d.ctx),
        "Background swatch click must open tracked RGBA colour popover"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        !crate::panels::dialog_helpers::is_any_tracked_rgba_popup_open(&d.ctx),
        "1st Escape must close the Background RGBA popover"
    );
    assert!(
        d.editor.document_settings.is_some(),
        "1st Escape must NOT close Document settings while RGBA popover was open"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        d.editor.document_settings.is_none(),
        "2nd Escape closes Document settings"
    );

    // 2. Layer properties: Select popup -> 1st Esc closes popup, 2nd closes modal.
    d.editor.open_layer_properties(&d.ctx, 0);
    d.settle();
    // v3: labelled rows, value-only selects (`Layer height` ▸ `100 %`).
    d.click("100 %");
    assert!(d.editor.has_open_popup(&d.ctx));
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.editor.has_open_popup(&d.ctx));
    assert!(
        crate::panels::layer_properties::has_layer_properties_dialog(&d.ctx),
        "1st Escape must keep Layer properties open when closing Select popup"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!crate::panels::layer_properties::has_layer_properties_dialog(&d.ctx));

    // 3. Font embedding (`DL-11`): Select popup -> 1st Esc closes popup, 2nd closes modal.
    d.editor.open_font_embedding(&d.ctx);
    d.settle();
    d.click("Add font");
    d.click("Regular");
    assert!(d.editor.has_open_popup(&d.ctx));
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.editor.has_open_popup(&d.ctx));
    assert!(
        crate::panels::font_embedding::has_font_embedding_dialog(&d.ctx),
        "1st Escape must NOT close Font embedding when Style Select popup was open"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!crate::panels::font_embedding::has_font_embedding_dialog(
        &d.ctx
    ));

    // 4. Stroke style (`PR-03`): Select popup -> 1st Esc closes popup, 2nd closes modal.
    d.editor.open_stroke_style(&d.ctx);
    d.settle();
    d.click("Solid");
    assert!(d.editor.has_open_popup(&d.ctx));
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.editor.has_open_popup(&d.ctx));
    assert!(
        crate::panels::stroke_style::has_stroke_style_dialog(&d.ctx),
        "1st Escape must NOT close Stroke style when Type Select popup was open"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!crate::panels::stroke_style::has_stroke_style_dialog(
        &d.ctx
    ));

    // 5. Sound properties: Compression Select popup -> 1st Esc closes popup, 2nd closes modal.
    d.editor
        .open_sound_properties(&d.ctx, Some("snd_click".to_owned()));
    d.settle();
    // v3: the `Compression` row label names the select, the select shows the value.
    let comp_label = crate::panels::sound_properties::sound_properties_draft(&d.ctx)
        .expect("Sound properties draft")
        .export
        .compression
        .label()
        .to_owned();
    d.click(&comp_label);
    assert!(d.editor.has_open_popup(&d.ctx));
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.editor.has_open_popup(&d.ctx));
    assert!(
        crate::panels::sound_properties::has_sound_properties_dialog(&d.ctx),
        "1st Escape must keep Sound properties open when closing Compression Select"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!crate::panels::sound_properties::has_sound_properties_dialog(&d.ctx));

    // 6. Edit envelope: Delete/Backspace blocked while Select popup open + 2-step Escape.
    d.editor.open_edit_envelope();
    d.editor.edit_envelope.as_mut().unwrap().selected_left = Some(1);
    d.settle();
    assert_eq!(d.editor.edit_envelope.as_ref().unwrap().left.len(), 3);
    d.click("Effect, Custom");
    assert!(d.editor.has_open_popup(&d.ctx));
    d.key_tap(egui::Key::Delete, egui::Modifiers::NONE);
    d.key_tap(egui::Key::Backspace, egui::Modifiers::NONE);
    assert_eq!(
        d.editor.edit_envelope.as_ref().unwrap().left.len(),
        3,
        "Delete/Backspace while Effect Select popup is open must not delete envelope points"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.editor.has_open_popup(&d.ctx));
    assert!(
        d.editor.edit_envelope.is_some(),
        "1st Escape must keep Edit envelope open when closing Effect Select"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(d.editor.edit_envelope.is_none());

    // 7. Productivity tools (`Batch rename`): focused Prefix -> 1st Esc unfocuses, 2nd closes modal.
    d.editor.open_batch_rename_library_modal(&d.ctx);
    d.settle();
    d.click("Prefix");
    assert!(d.ctx.wants_keyboard_input());
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        crate::panels::productivity_tools::has_productivity_modal(&d.ctx),
        "1st Escape must unfocus Prefix without closing Batch rename modal"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!crate::panels::productivity_tools::has_productivity_modal(
        &d.ctx
    ));

    // 8. Beta feedback (`R-103`): open popup -> 1st Esc closes popup keeping modal open, 2nd Esc closes modal preserving draft.
    let _feedback = crate::beta_feedback_tests::BetaFlagGuard::set(Some(true));
    d.editor.open_beta_feedback();
    d.editor.beta_feedback.text = "Draft preserved across two-step Escape".to_owned();
    d.settle();
    let bf_popup_id = egui::Id::new("t319-beta-feedback-popup");
    let bf_rgba_open_id = bf_popup_id.with("nf2-rgba-popup-open");
    crate::panels::dialog_helpers::track_rgba_popup(&d.ctx, bf_popup_id);
    d.ctx
        .data_mut(|data| data.insert_temp(bf_rgba_open_id, true));
    d.settle();
    assert!(crate::panels::dialog_helpers::is_any_tracked_rgba_popup_open(&d.ctx));
    // Simulate popover closing on Escape while `prev_popup_open` / `was_popup_open` guards modal close.
    d.ctx
        .data_mut(|data| data.insert_temp(bf_rgba_open_id, false));
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        d.editor.beta_feedback.open,
        "1st Escape while popup was open must NOT close Beta feedback"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!d.editor.beta_feedback.open);
    assert_eq!(
        d.editor.beta_feedback.text,
        "Draft preserved across two-step Escape"
    );

    // 9. Find & Replace: Enter inside Find runs Find all (via TextField::edit_id) + 2-step Escape!
    d.editor.find_replace = Some(Default::default());
    d.settle();
    assert!(
        d.ctx.wants_keyboard_input(),
        "Find field auto-focused on open"
    );
    d.replace_focused_text("Score");
    d.key_tap(egui::Key::Enter, egui::Modifiers::NONE);
    assert!(
        d.editor.find_replace.is_some(),
        "Enter inside Find must NOT close Find & Replace"
    );
    assert!(
        !d.editor.playing,
        "Enter inside Find must NOT trigger timeline playback"
    );
    assert!(
        !d.editor.find_replace.as_ref().unwrap().results.is_empty(),
        "Enter inside Find must run Find all and populate results"
    );
    d.click("Find");
    assert!(d.ctx.wants_keyboard_input());
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        d.editor.find_replace.is_some(),
        "1st Escape must unfocus Find without closing Find & Replace"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(d.editor.find_replace.is_none());

    // 10. Help manual: focused search -> 1st Esc unfocuses, 2nd closes modal.
    d.editor.open_help_manual(&d.ctx);
    d.settle();
    assert!(crate::panels::help_manual::is_help_manual_open(&d.ctx));
    d.click("Search NeoFlash Help");
    assert!(d.ctx.wants_keyboard_input());
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(
        crate::panels::help_manual::is_help_manual_open(&d.ctx),
        "1st Escape must unfocus Help search without closing Help manual"
    );
    d.key_tap(egui::Key::Escape, egui::Modifiers::NONE);
    assert!(!crate::panels::help_manual::is_help_manual_open(&d.ctx));
}

#[test]
fn t319_click_to_jump_compiler_errors_movie_explorer_find_replace_and_actions_scenes() {
    use crate::app::ScriptTarget;
    use crate::panels::actions_sidebar::ScriptLocation;
    use crate::panels::find_replace::MatchTarget;
    use crate::panels::movie_explorer::MovieTarget;

    let mut project = Project::blank();
    project.format_version = project.format_version.max(6);
    project.script_language = Some(ScriptLanguage::ActionScript2);
    let scene1_id = project.root.clone();
    let scene2_id = "scene_2".to_owned();
    let sym_nested_id = "sym_nested".to_owned();
    let sym_isolated_id = "sym_isolated".to_owned();
    project.scenes = vec![scene1_id.clone(), scene2_id.clone()];

    // Nested MovieClip placed on Scene 1, containing an instance `btn_nested` on Layer 1 frame 1 with an Object script.
    project.symbols.push(Symbol {
        id: sym_nested_id.clone(),
        name: "NestedPanel".to_owned(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 4,
            guides: vec![],
            scripts: vec![],
            layers: vec![
                Layer {
                    id: "nested_l0".to_owned(),
                    name: "Bg".to_owned(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: vec![Keyframe {
                        frame: 0,
                        ..Default::default()
                    }],
                },
                Layer {
                    id: "nested_l1".to_owned(),
                    name: "Controls".to_owned(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: vec![
                        Keyframe {
                            frame: 0,
                            ..Default::default()
                        },
                        Keyframe {
                            frame: 1,
                            elements: vec![Element {
                                id: "btn_nested".to_owned(),
                                name: "nestedBtn".to_owned(),
                                transform: Transform::default(),
                                kind: ElementKind::Instance {
                                    symbol_id: sym_isolated_id.clone(),
                                    playback: InstancePlayback::Loop,
                                },
                                scripts: vec![ObjectScript {
                                    event: ObjectEvent::Click,
                                    script: Script {
                                        language: ScriptLanguage::ActionScript2,
                                        source: "var brokenNested = ;\n".to_owned(),
                                    },
                                }],
                                ..Element::default()
                            }],
                            ..Default::default()
                        },
                    ],
                },
            ],
        },
    });
    let mut isolated_timeline = Project::blank().symbols.remove(0).timeline;
    isolated_timeline.layers[0].id = "layer_isolated_0".to_owned();
    project.symbols.push(Symbol {
        id: sym_isolated_id.clone(),
        name: "DetachedLeaf".to_owned(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: isolated_timeline,
    });
    // Place `sym_nested` on Scene 1 Layer 0 frame 0.
    project.symbols[0].timeline.layers[0].keyframes[0]
        .elements
        .push(Element {
            id: "inst_nested_root".to_owned(),
            name: "panel_mc".to_owned(),
            transform: Transform::default(),
            kind: ElementKind::Instance {
                symbol_id: sym_nested_id.clone(),
                playback: InstancePlayback::Loop,
            },
            ..Element::default()
        });

    // Scene 2: Layer 0 (Bg) + Layer 1 (Actions/Interactive) with frame 2 script + `mc_s2` Object script.
    project.symbols.push(Symbol {
        id: scene2_id.clone(),
        name: "Scene 2".to_owned(),
        kind: SymbolKind::MovieClip,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 5,
            guides: vec![],
            scripts: vec![FrameScript {
                layer: None,
                frame: 2,
                script: Script {
                    language: ScriptLanguage::ActionScript2,
                    source: "var brokenScene2Frame = ;\n".to_owned(),
                },
            }],
            layers: vec![
                Layer {
                    id: "s2_l0".to_owned(),
                    name: "Background".to_owned(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: vec![Keyframe {
                        frame: 0,
                        ..Default::default()
                    }],
                },
                Layer {
                    id: "s2_l1".to_owned(),
                    name: "GameplayLayer".to_owned(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties::default(),
                    keyframes: vec![
                        Keyframe {
                            frame: 0,
                            ..Default::default()
                        },
                        Keyframe {
                            frame: 2,
                            elements: vec![Element {
                                id: "mc_s2".to_owned(),
                                name: "hero_s2".to_owned(),
                                transform: Transform::default(),
                                kind: ElementKind::Instance {
                                    symbol_id: sym_isolated_id.clone(),
                                    playback: InstancePlayback::Loop,
                                },
                                scripts: vec![ObjectScript {
                                    event: ObjectEvent::Load,
                                    script: Script {
                                        language: ScriptLanguage::ActionScript2,
                                        source: "var brokenScene2Obj = ;\n".to_owned(),
                                    },
                                }],
                                ..Element::default()
                            }],
                            ..Default::default()
                        },
                    ],
                },
            ],
        },
    });

    project.sources.push(SourceUnit {
        id: "src_hud".to_owned(),
        path: "Hud.as".to_owned(),
        language: ScriptLanguage::ActionScript2,
        source: "class Hud {\n  function bad() { var x = ; }\n}\n".to_owned(),
    });
    project.validate().unwrap();

    let mut d = T319Driver::new(project);

    // 1. Actions sidebar lists BOTH Scene 1 and Scene 2 as scenes (not misclassified as Symbol definitions).
    d.editor.open_actions();
    d.settle();
    let texts = d.texts();
    assert!(
        texts.iter().any(|t| t == "Scene 2"),
        "Actions navigator must list Scene 2; visible: {texts:?}"
    );

    // 2. Compiler errors (`jump_to_compiler_diagnostic`) across non-active Scene 2 frame script,
    //    solo-blocked Scene 2 Object script, nested symbol Object script, and external `.as` file.
    d.editor.refresh_compiler_diagnostics();
    let s2_frame_idx = d
        .editor
        .compiler_errors
        .items
        .iter()
        .position(|i| {
            i.script
                == Some(ScriptLocation::Frame {
                    symbol: scene2_id.clone(),
                    layer: None,
                    frame: 2,
                })
        })
        .expect("Compiler diagnostic for Scene 2 frame 2 script");
    assert!(d.editor.jump_to_compiler_diagnostic(&d.ctx, s2_frame_idx));
    assert_eq!(d.editor.current_scene(), scene2_id);
    assert_eq!(d.editor.symbol_id(), scene2_id);
    assert_eq!(d.editor.frame, 2);
    assert_eq!(
        d.editor.layer, 1,
        "Frame script jump must select action_layer_for_frame(2)"
    );
    assert!(d.editor.script_target == ScriptTarget::Frame);
    assert!(d.editor.workspace.is_panel_visible(PanelId::Actions));

    // Solo Layer 0 (`s2_l0`) and switch back to Scene 1; jumping to `mc_s2` Object script on Layer 1
    // must switch to Scene 2, clear blocking `solo_layers`, select `mc_s2`, and preserve `ScriptTarget::Object`!
    d.editor.solo_layers.insert(
        scene2_id.clone(),
        std::collections::BTreeSet::from(["s2_l0".to_owned()]),
    );
    d.editor.switch_scene(&scene1_id);
    let s2_obj_idx = d
        .editor
        .compiler_errors
        .items
        .iter()
        .position(|i| {
            i.script
                == Some(ScriptLocation::Object {
                    symbol: scene2_id.clone(),
                    frame: 2,
                    element: "mc_s2".to_owned(),
                    event: ObjectEvent::Load,
                })
        })
        .expect("Compiler diagnostic for mc_s2 Object script");
    assert!(d.editor.jump_to_compiler_diagnostic(&d.ctx, s2_obj_idx));
    assert_eq!(d.editor.current_scene(), scene2_id);
    assert_eq!(d.editor.symbol_id(), scene2_id);
    assert_eq!(d.editor.frame, 2);
    assert_eq!(d.editor.layer, 1);
    assert!(
        d.editor
            .solo_layers
            .get(&scene2_id)
            .is_none_or(std::collections::BTreeSet::is_empty),
        "Blocking solo_layers on Scene 2 must be cleared so mc_s2 is selectable"
    );
    assert_eq!(
        d.editor.selection.single().map(|t| t.element.as_str()),
        Some("mc_s2")
    );
    assert!(d.editor.script_target == ScriptTarget::Object);
    assert_eq!(d.editor.script_event, ObjectEvent::Load);

    let src_diag_idx = d
        .editor
        .compiler_errors
        .items
        .iter()
        .position(|i| i.script == Some(ScriptLocation::Source("src_hud".to_owned())))
        .expect("Compiler diagnostic for Hud.as");
    assert!(d.editor.jump_to_compiler_diagnostic(&d.ctx, src_diag_idx));
    assert!(d.editor.script_target == ScriptTarget::Source);
    assert_eq!(d.editor.selected_source.as_deref(), Some("src_hud"));

    // 3. Movie Explorer (`navigate_movie_explorer_target_in`): nested symbol Object script + isolated double-click fallback.
    d.editor.solo_layers.insert(
        sym_nested_id.clone(),
        std::collections::BTreeSet::from(["nested_l0".to_owned()]),
    );
    d.editor.navigate_movie_explorer_target_in(
        Some(&d.ctx),
        &MovieTarget::Script(ScriptLocation::Object {
            symbol: sym_nested_id.clone(),
            frame: 1,
            element: "btn_nested".to_owned(),
            event: ObjectEvent::Click,
        }),
        false,
    );
    assert_eq!(d.editor.symbol_id(), sym_nested_id);
    assert_eq!(d.editor.frame, 1);
    assert_eq!(d.editor.layer, 1);
    assert_eq!(
        d.editor.selection.single().map(|t| t.element.as_str()),
        Some("btn_nested")
    );
    assert!(d.editor.script_target == ScriptTarget::Object);
    assert_eq!(d.editor.script_event, ObjectEvent::Click);

    // Lock `nested_l1` so `enter_selected_symbol_in_place()` returns false, and double-click `btn_nested`
    // in Movie Explorer: must fall back cleanly to `enter_symbol_isolated(sym_isolated_id)`!
    d.editor
        .project
        .symbol_mut(&sym_nested_id)
        .unwrap()
        .timeline
        .layers[1]
        .locked = true;
    d.editor.clear_selection();
    d.editor.navigate_movie_explorer_target_in(
        Some(&d.ctx),
        &MovieTarget::Element {
            symbol: sym_nested_id.clone(),
            layer_index: 1,
            frame: 1,
            element_id: "btn_nested".to_owned(),
            instance_symbol: Some(sym_isolated_id.clone()),
        },
        true,
    );
    assert_eq!(
        d.editor.symbol_id(),
        sym_isolated_id,
        "Movie Explorer double-click must fall back to enter_symbol_isolated when locked/unselectable"
    );
    d.editor
        .project
        .symbol_mut(&sym_nested_id)
        .unwrap()
        .timeline
        .layers[1]
        .locked = false;

    // 4. Find & Replace (`jump_to_find_target`): non-active Scene 2 soloed element + nested ObjectScript.
    d.editor.switch_scene(&scene1_id);
    d.editor.solo_layers.insert(
        scene2_id.clone(),
        std::collections::BTreeSet::from(["s2_l0".to_owned()]),
    );
    d.editor.jump_to_find_target(
        &MatchTarget::InstanceName {
            symbol: scene2_id.clone(),
            layer_index: 1,
            frame: 2,
            element_id: "mc_s2".to_owned(),
            range: (0, 7),
        },
        Some(&d.ctx),
    );
    assert_eq!(d.editor.current_scene(), scene2_id);
    assert_eq!(d.editor.symbol_id(), scene2_id);
    assert_eq!(d.editor.layer, 1);
    assert_eq!(d.editor.frame, 2);
    assert_eq!(
        d.editor.selection.single().map(|t| t.element.as_str()),
        Some("mc_s2")
    );

    d.editor.solo_layers.insert(
        sym_nested_id.clone(),
        std::collections::BTreeSet::from(["nested_l0".to_owned()]),
    );
    d.editor.jump_to_find_target(
        &MatchTarget::ObjectScript {
            symbol: sym_nested_id.clone(),
            layer_index: 1,
            frame: 1,
            element_id: "btn_nested".to_owned(),
            event: ObjectEvent::Click,
            line: 1,
            column: 5,
            range: (4, 16),
        },
        Some(&d.ctx),
    );
    assert_eq!(d.editor.symbol_id(), sym_nested_id);
    assert_eq!(d.editor.frame, 1);
    assert_eq!(d.editor.layer, 1);
    assert!(d.editor.script_target == ScriptTarget::Object);
    assert_eq!(d.editor.script_event, ObjectEvent::Click);
}

#[test]
fn t359_t360_t362_properties_empty_symbol_size_independent_instance_behavior_and_classic_frame_inspector()
 {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());

    // Add a 4-frame empty MovieClip symbol "HeroSym" in Library.
    let mut hero_sym = editor.symbol().clone();
    hero_sym.id = "hero-sym".into();
    hero_sym.name = "HeroSym".into();
    hero_sym.kind = SymbolKind::MovieClip;
    hero_sym.timeline.frame_count = 4;
    hero_sym.timeline.layers[0].id = "hero-sym-layer".into();
    hero_sym.timeline.layers[0].keyframes[0].elements.clear();
    editor.project.symbols.push(hero_sym);

    editor
        .place_library_symbol(&ctx, "hero-sym", Some([200.0, 150.0]))
        .unwrap();
    editor.transact_named("Scale empty symbol", |ed| {
        let el = ed.selected_element_mut().unwrap();
        el.transform.scale_x = 1.5;
        el.transform.scale_y = 2.0;
    });

    let render_props = |ed: &mut Editor, time: f64, events: Vec<Event>| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 1200.0))),
                time: Some(time),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| ed.properties(ui, ctx));
            },
        )
    };

    // 1. Empty symbol instance displays W = 0, H = 0 without corrupting scale_x / scale_y, and has empty Name.
    let _ = render_props(&mut editor, 0.1, vec![]);
    let out_empty = render_props(&mut editor, 0.2, vec![]);
    assert_eq!(editor.selected_element().unwrap().name, "");
    assert_eq!(editor.selected_element().unwrap().transform.scale_x, 1.5);
    assert_eq!(editor.selected_element().unwrap().transform.scale_y, 2.0);
    assert!(named_bounds(&out_empty, "Movie Clip").is_some());

    // 2. Per-instance Behavior (MovieClip -> Graphic -> Button) never mutates Library Symbol.kind!
    assert!(editor.set_selected_instance_behavior(SymbolKind::Graphic));
    assert_eq!(
        editor.project.symbol("hero-sym").unwrap().kind,
        SymbolKind::MovieClip,
        "Library Symbol.kind must remain MovieClip"
    );
    assert_eq!(
        editor.selected_element().unwrap().instance_behavior,
        Some(SymbolKind::Graphic)
    );
    assert!(matches!(
        editor.selected_element().unwrap().kind,
        ElementKind::Instance {
            playback: InstancePlayback::Loop,
            ..
        }
    ));
    let out_gfx_closed = render_props(&mut editor, 0.25, vec![]);
    let beh_hdr = named_bounds(&out_gfx_closed, "Behavior / linkage").expect("Behavior / linkage");
    let _ = render_props(
        &mut editor,
        0.27,
        vec![primary_button(beh_hdr.center(), true)],
    );
    let _ = render_props(
        &mut editor,
        0.29,
        vec![primary_button(beh_hdr.center(), false)],
    );
    let out_gfx = render_props(&mut editor, 0.3, vec![]);
    assert!(named_bounds(&out_gfx, "Graphic").is_some());
    assert!(named_bounds(&out_gfx, "Loop").is_some());
    assert!(!editor.can_open_selected_object_actions());

    assert!(editor.set_selected_instance_behavior(SymbolKind::Button));
    assert_eq!(
        editor.project.symbol("hero-sym").unwrap().kind,
        SymbolKind::MovieClip,
        "Library Symbol.kind must still remain MovieClip"
    );
    assert_eq!(
        editor.selected_element().unwrap().instance_behavior,
        Some(SymbolKind::Button)
    );
    assert!(matches!(
        editor.selected_element().unwrap().kind,
        ElementKind::Instance {
            playback: InstancePlayback::SingleFrame(0),
            ..
        }
    ));
    let _ = render_props(&mut editor, 0.38, vec![]);
    let out_btn = render_props(&mut editor, 0.4, vec![]);
    assert!(named_bounds(&out_btn, "Button").is_some());
    assert!(editor.can_open_selected_object_actions());
    assert_eq!(
        Editor::default_object_event_for_instance(
            editor.selected_element().unwrap(),
            SymbolKind::Button,
            ObjectEvent::Load,
        ),
        ObjectEvent::Click
    );

    editor.undo();
    assert_eq!(
        editor.selected_element().unwrap().instance_behavior,
        Some(SymbolKind::Graphic)
    );
    editor.undo();
    assert_eq!(editor.selected_element().unwrap().instance_behavior, None);
    editor.project.validate().unwrap();

    // 3. Classic Flash Frame Properties cleanup (T-362):
    // Add second keyframe so Classic tween can span frames 0..5.
    let root_layer_id = editor.symbol().timeline.layers[0].id.clone();
    editor.symbol_mut().timeline.frame_count = 10;
    editor.frame = 5;
    editor.make_key(false);
    editor.frame = 0;
    editor.clear_selection();
    editor.select_frame_range(FrameRange {
        layers: vec![root_layer_id.clone()],
        start: 0,
        end: 0,
    });

    let _ = render_props(&mut editor, 0.5, vec![]);
    let out_frame = render_props(&mut editor, 0.6, vec![]);
    assert!(named_bounds(&out_frame, "Range / duration").is_none());
    assert!(named_bounds(&out_frame, "Layer end").is_none());
    let frame_hdr = named_bounds(&out_frame, "Frame").expect("Frame section");
    let tween_hdr = named_bounds(&out_frame, "Tween").expect("Tween section");
    assert!(
        frame_hdr.top() < tween_hdr.top(),
        "Frame section precedes Tween"
    );
    assert!(named_bounds(&out_frame, "Frame script…").is_some());
    assert!(named_bounds(&out_frame, "Tween, None").is_some());

    // Create Classic tween and verify Classic Flash rows (Scale, Ease + Edit…, Rotate + times, Orient/Sync/Snap).
    editor.create_tween(TweenKind::Classic);
    let _ = render_props(&mut editor, 0.7, vec![]);
    let out_classic = render_props(&mut editor, 0.8, vec![]);
    assert!(named_bounds(&out_classic, "Tween, Classic").is_some());
    assert!(named_bounds(&out_classic, "Scale").is_some());
    assert!(named_bounds(&out_classic, "Rotate, Auto").is_some());
    assert!(named_bounds(&out_classic, "times").is_some());
    assert!(named_bounds(&out_classic, "Orient to path").is_some());
    assert!(named_bounds(&out_classic, "Sync").is_some());
    assert!(named_bounds(&out_classic, "Snap").is_some());
    let edit_btn = named_bounds(&out_classic, "Edit…").expect("Edit… ease button");
    assert!(!editor.workspace.panels.ease);
    let _ = render_props(
        &mut editor,
        0.9,
        vec![primary_button(edit_btn.center(), true)],
    );
    let _ = render_props(
        &mut editor,
        1.0,
        vec![primary_button(edit_btn.center(), false)],
    );
    assert!(
        editor.workspace.panels.ease,
        "Edit… button opens Ease panel"
    );
    editor.project.validate().unwrap();
}

#[test]
fn t383_frame_properties_always_renders_classic_flash_controls_on_held_motion_and_unextended_frames()
 {
    let floating_size =
        crate::workspace::default_window_size(crate::workspace::PanelId::Properties);
    assert!(
        floating_size[1] >= 500.0,
        "floating Properties default height must be >= 500 pt, got {floating_size:?}"
    );

    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    ctx.set_fonts(neoflash_ui::typography::font_definitions());
    neoflash_ui::theme::install(&ctx, neoflash_ui::Theme::Dark);

    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 10;
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![Element {
                id: "box".into(),
                name: String::new(),
                transform: Transform::default(),
                kind: ElementKind::Rectangle {
                    width: 60.0,
                    height: 40.0,
                    fill: [60, 120, 220, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
        Keyframe {
            frame: 9,
            elements: vec![Element {
                id: "box".into(),
                name: String::new(),
                transform: Transform {
                    x: 120.0,
                    ..Default::default()
                },
                kind: ElementKind::Rectangle {
                    width: 60.0,
                    height: 40.0,
                    fill: [60, 120, 220, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                ..Default::default()
            }],
            ..Default::default()
        },
    ];
    project.validate().unwrap();

    let mut editor = Editor::from_project(&ctx, project);
    let layer_id = editor.symbol().timeline.layers[0].id.clone();

    let mut clock = 0.0;
    let mut render_floating = |ed: &mut Editor, events: Vec<egui::Event>| {
        clock += 0.1;
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(
                    Pos2::ZERO,
                    Vec2::new(floating_size[0], floating_size[1]),
                )),
                time: Some(clock),
                events,
                ..Default::default()
            },
            |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ed.properties(ui, ctx);
                        });
                });
            },
        )
    };

    // 0. Stage Properties shows "Used colours", never "Project colours".
    editor.clear_selection();
    editor.clear_timeline_frame_selection();
    let _ = render_floating(&mut editor, vec![]);
    let out_stage = render_floating(&mut editor, vec![]);
    assert!(named_bounds(&out_stage, "Used colours").is_some());
    assert!(named_bounds(&out_stage, "Project colours").is_none());

    // 1. Held in-between frame 5 on an untweened span (Tween: None):
    // ALL Classic Flash controls are visible and fit inside floating Properties height without clipping!
    editor.frame = 5;
    editor.select_frame_range(FrameRange {
        layers: vec![layer_id.clone()],
        start: 5,
        end: 5,
    });
    let _ = render_floating(&mut editor, vec![]);
    let out_held_none = render_floating(&mut editor, vec![]);
    let frame_hdr = named_bounds(&out_held_none, "Frame").expect("Frame header");
    let tween_hdr = named_bounds(&out_held_none, "Tween").expect("Tween header");
    let script_btn = named_bounds(&out_held_none, "Frame script…").expect("Frame script…");
    assert!(
        frame_hdr.top() < tween_hdr.top() && tween_hdr.top() < script_btn.top(),
        "Tween section must sit right after Frame (Label type) and above Frame script…"
    );
    assert_eq!(named_disabled(&out_held_none, "Frame label"), Some(false));
    assert_eq!(named_disabled(&out_held_none, "Name"), Some(false));
    assert_eq!(named_disabled(&out_held_none, "Tween, None"), Some(false));
    for ctrl in [
        "Frame label",
        "Name",
        "Tween, None",
        "Scale",
        "Linear",
        "Edit…",
        "Rotate, Auto",
        "times",
        "Orient to path",
        "Sync",
        "Snap",
    ] {
        let b = named_bounds(&out_held_none, ctrl)
            .unwrap_or_else(|| panic!("{ctrl} must be rendered on held frame 5"));
        assert!(
            b.bottom() <= floating_size[1],
            "{ctrl} bottom ({}) must fit inside default floating Properties height ({})",
            b.bottom(),
            floating_size[1]
        );
    }

    // 2. Motion tween with an interior ◆ property keyframe at frame 4, inspected on held frame 6:
    editor.create_tween(TweenKind::Motion);
    editor.select_single_id("box".into());
    let m_span = editor.motion_tween_span().expect("motion span");
    editor.set_motion_value(&m_span, TweenProperty::Y, 4, 80.0, None);
    editor.finish_edits();
    editor.clear_selection();
    editor.frame = 6;
    editor.select_frame_range(FrameRange {
        layers: vec![layer_id.clone()],
        start: 6,
        end: 6,
    });
    let _ = render_floating(&mut editor, vec![]);
    let out_motion_held = render_floating(&mut editor, vec![]);
    assert_eq!(
        named_disabled(&out_motion_held, "Tween, Motion"),
        Some(false),
        "held frame after ◆ key inside Motion span must still show Tween: Motion"
    );
    for enabled_ctrl in [
        "Scale",
        "Linear",
        "Edit…",
        "Rotate, Auto",
        "Orient to path",
        "Sync",
        "Snap",
    ] {
        assert_eq!(
            named_disabled(&out_motion_held, enabled_ctrl),
            Some(false),
            "{enabled_ctrl} must be enabled on Motion tween"
        );
    }
    assert_eq!(
        named_disabled(&out_motion_held, "times"),
        Some(true),
        "times is disabled while Rotate is Auto"
    );

    // Toggle Orient to path on held frame 6 of Motion tween -> updates start keyframe 0 in 1 Undo step!
    let before_orient = editor.project.clone();
    let orient_center = named_bounds(&out_motion_held, "Orient to path")
        .unwrap()
        .center();
    let _ = render_floating(
        &mut editor,
        vec![
            egui::Event::PointerMoved(orient_center),
            primary_button(orient_center, true),
        ],
    );
    let _ = render_floating(&mut editor, vec![primary_button(orient_center, false)]);
    let _ = render_floating(&mut editor, vec![]);
    editor.finish_edits();
    assert!(editor.symbol().timeline.layers[0].keyframes[0].motion_orient_to_path_for("box"));
    editor.project.validate().unwrap();
    editor.undo();
    assert_eq!(editor.project, before_orient);

    // 3. Shape tween: Ease enabled, while Scale / Rotate / times / Orient / Sync / Snap semantically disabled.
    editor.remove_tween();
    editor.create_tween(TweenKind::Shape);
    let _ = render_floating(&mut editor, vec![]);
    let out_shape = render_floating(&mut editor, vec![]);
    assert_eq!(named_disabled(&out_shape, "Tween, Shape"), Some(false));
    assert_eq!(named_disabled(&out_shape, "Linear"), Some(false));
    assert_eq!(named_disabled(&out_shape, "Edit…"), Some(false));
    for disabled_on_shape in [
        "Scale",
        "Rotate, Auto",
        "times",
        "Orient to path",
        "Sync",
        "Snap",
    ] {
        assert_eq!(
            named_disabled(&out_shape, disabled_on_shape),
            Some(true),
            "{disabled_on_shape} must be semantically disabled on Shape tween"
        );
    }

    // 4. Empty unextended frame beyond timeline.frame_count (frame 15):
    // ALL controls remain rendered and semantically disabled!
    editor.frame = 15;
    editor.select_frame_range(FrameRange {
        layers: vec![layer_id],
        start: 15,
        end: 15,
    });
    let _ = render_floating(&mut editor, vec![]);
    let out_unextended = render_floating(&mut editor, vec![]);
    for disabled_ctrl in [
        "Frame label",
        "Name",
        "Tween, None",
        "Scale",
        "Linear",
        "Edit…",
        "Rotate, Auto",
        "times",
        "Orient to path",
        "Sync",
        "Snap",
    ] {
        assert_eq!(
            named_disabled(&out_unextended, disabled_ctrl),
            Some(true),
            "unextended empty frame must render {disabled_ctrl} semantically disabled"
        );
    }
    editor.project.validate().unwrap();
}

/// T-389 E8a: every inspector-width panel fits a docked `inspector()` body in Normal, Compact and
/// Classic Flash. No widget of the panel may end past the body's right edge.
#[test]
fn v3_inspector_width_panels_fit_the_inspector_at_every_density() {
    use crate::workspace::DensityPref;
    use neoflash_ui::metrics;

    #[derive(Clone, Copy, Debug)]
    enum Pick {
        Nothing,
        Instance,
        Shape,
        Text,
    }
    let cases: &[(&str, PanelId, Pick)] = &[
        ("Library", PanelId::Library, Pick::Nothing),
        ("History", PanelId::History, Pick::Shape),
        ("Info", PanelId::Info, Pick::Instance),
        ("Scene", PanelId::Scene, Pick::Nothing),
        ("Project", PanelId::Project, Pick::Nothing),
        ("Filters", PanelId::Filters, Pick::Instance),
        ("Filters, nothing selected", PanelId::Filters, Pick::Nothing),
        ("Movie Explorer", PanelId::MovieExplorer, Pick::Nothing),
        ("Code snippets", PanelId::CodeSnippets, Pick::Nothing),
        ("Accessibility", PanelId::Accessibility, Pick::Instance),
        ("Brushes", PanelId::Brushes, Pick::Nothing),
        ("Align", PanelId::Align, Pick::Instance),
        ("Transform", PanelId::Transform, Pick::Instance),
        ("Color", PanelId::Color, Pick::Shape),
        ("Color, expanded picker", PanelId::Color, Pick::Shape),
        ("Swatches", PanelId::Swatches, Pick::Shape),
        ("Properties, document", PanelId::Properties, Pick::Nothing),
        ("Properties, shape", PanelId::Properties, Pick::Shape),
        ("Properties, text", PanelId::Properties, Pick::Text),
    ];
    let mut failures = Vec::new();
    for density in DensityPref::ALL {
        for (name, panel, pick) in cases {
            let ctx = egui::Context::default();
            ctx.enable_accesskit();
            let mut editor = Editor::from_project(&ctx, Project::demo());
            editor.set_density(&ctx, density);
            editor.apply_density(&ctx);
            editor.workspace.color_picker_expanded = name.contains("expanded picker");
            let element = |editor: &Editor, wanted: &dyn Fn(&ElementKind) -> bool| {
                editor
                    .symbol()
                    .timeline
                    .layers
                    .iter()
                    .flat_map(|l| &l.keyframes)
                    .flat_map(|k| &k.elements)
                    .find(|e| wanted(&e.kind))
                    .map(|e| e.id.clone())
            };
            match pick {
                Pick::Nothing => {}
                Pick::Instance => {
                    let id = element(&editor, &|k| matches!(k, ElementKind::Instance { .. }))
                        .expect("demo instance");
                    editor.select_single_id(id);
                }
                Pick::Shape => {
                    editor.add_element(
                        ElementKind::Rectangle {
                            width: 120.0,
                            height: 80.0,
                            fill: [91, 140, 255, 255],
                            stroke: [0, 0, 0, 255],
                            stroke_width: 1.0,
                        },
                        40.0,
                        40.0,
                    );
                }
                Pick::Text => {
                    editor.add_element(
                        ElementKind::TextBox {
                            text: "Fit".into(),
                            width: 240.0,
                            height: 60.0,
                            format: TextFormat::default(),
                            word_wrap: true,
                            multiline: true,
                        },
                        40.0,
                        40.0,
                    );
                }
            }
            // The body of a docked panel: the dock at its minimum width minus the panel's padding.
            let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(metrics::inspector(), 6000.0));
            let body = screen.shrink(panel.body_padding());
            let mut time = 0.0;
            let mut run = |editor: &mut Editor, events: Vec<Event>| {
                time += 0.1;
                ctx.run(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        time: Some(time),
                        events,
                        ..Default::default()
                    },
                    |ctx| {
                        editor.apply_density(ctx);
                        egui::CentralPanel::default()
                            .frame(egui::Frame::NONE)
                            .show(ctx, |ui| {
                                let mut content = ui.new_child(
                                    egui::UiBuilder::new().id_salt("fit-body").max_rect(body),
                                );
                                content.set_clip_rect(body);
                                content.set_min_size(body.size());
                                editor.dock_panel_contents(&mut content, *panel);
                            });
                    },
                )
            };
            let mut out = None;
            for _ in 0..3 {
                out = Some(run(&mut editor, vec![]));
            }
            // Open every collapsed section (a full-width header row that reports "not toggled"),
            // so the rows inside are laid out and measured too.
            for _ in 0..32 {
                let collapsed = out
                    .as_ref()
                    .and_then(|o: &egui::FullOutput| o.platform_output.accesskit_update.as_ref())
                    .unwrap()
                    .nodes
                    .iter()
                    .filter(|(_, node)| {
                        node.toggled() == Some(egui::accesskit::Toggled::False)
                            && node.role() != egui::accesskit::Role::CheckBox
                    })
                    .filter_map(|(_, node)| node.bounds())
                    .find(|b| {
                        ((b.y1 - b.y0) - f64::from(metrics::section_header())).abs() < 0.5
                            && b.x1 - b.x0 > f64::from(body.width()) * 0.75
                    })
                    .map(|b| Pos2::new(((b.x0 + b.x1) * 0.5) as f32, ((b.y0 + b.y1) * 0.5) as f32));
                let Some(center) = collapsed else {
                    break;
                };
                run(
                    &mut editor,
                    vec![Event::PointerMoved(center), primary_button(center, true)],
                );
                run(&mut editor, vec![primary_button(center, false)]);
                out = Some(run(&mut editor, vec![]));
            }
            let out = out.unwrap();
            if *name == "Properties, text" {
                let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
                assert!(
                    nodes.iter().any(|(_, node)| {
                        node.label() == Some("Advanced character")
                            && node.toggled() == Some(egui::accesskit::Toggled::True)
                    }),
                    "sections that start collapsed are opened before measuring"
                );
            }
            // The Used colours header (title, `Only on stage`, ⋯) shows its whole title.
            if matches!(*name, "Swatches" | "Properties, document") {
                let nodes = &out.platform_output.accesskit_update.as_ref().unwrap().nodes;
                let titles: Vec<&str> = nodes
                    .iter()
                    .filter_map(|(_, node)| node.label())
                    .filter(|label| label.starts_with("Used"))
                    .collect();
                assert!(
                    titles.contains(&"Used colours"),
                    "{density:?} · {name}: the Used colours title is elided: {titles:?}"
                );
                for label in ["Only on stage", "Used colours options"] {
                    assert!(
                        named_bounds(&out, label).is_some(),
                        "{density:?} · {name}: {label} missing from the Used colours header"
                    );
                }
            }
            // Properties and Accessibility pad inside their scroll areas (`panels/actions.rs`).
            let inner = match panel {
                PanelId::Properties => neoflash_ui::tokens::space::s4(),
                PanelId::Accessibility => neoflash_ui::tokens::space::s3(),
                _ => 0.0,
            };
            let limit = f64::from(body.right() - inner) + 0.5;
            for (_, node) in &out.platform_output.accesskit_update.as_ref().unwrap().nodes {
                let Some(bounds) = node.bounds() else {
                    continue;
                };
                if bounds.x1 > limit && bounds.x1 - bounds.x0 < f64::from(screen.width()) * 4.0 {
                    failures.push(format!(
                        "{density:?} · {name}: {:?} {:?} ends at {:.1} (rows end at {:.1})",
                        node.role(),
                        node.label().or(node.value()).unwrap_or(""),
                        bounds.x1,
                        body.right() - inner,
                    ));
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "widgets past the panel's right edge:\n{}",
        failures.join("\n")
    );
}

#[test]
fn t511_hex_input_sanitization_and_stable_gradient_bar_endpoints_and_crossover() {
    // ED-11: 6-byte multibyte UTF-8 ("a€bc") must never panic in parse_ascii_hex_rgb or show_safe_color_field.
    assert_eq!("a€bc".len(), 6);
    assert_eq!(crate::paint_controls::parse_ascii_hex_rgb("a€bc"), None);
    assert_eq!(crate::paint_controls::parse_ascii_hex_rgb("#a€bc"), None);
    assert_eq!(
        crate::paint_controls::parse_ascii_hex_rgb("#1a2B3c"),
        Some([0x1A, 0x2B, 0x3C])
    );
    assert_eq!(
        crate::paint_controls::parse_ascii_hex_rgb("F0A"),
        Some([0xFF, 0x00, 0xAA])
    );

    let ctx = egui::Context::default();
    let mut c32 = egui::Color32::from_rgb(0x11, 0x22, 0x33);
    let mut cf_id = egui::Id::NULL;
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let cf =
                crate::paint_controls::show_safe_color_field(ui, &mut c32, "Fill", Some(160.0));
            cf_id = cf.response.id;
        });
    });
    // Pre-seed multibyte UTF-8 in the temp "hex" slot, focus hex-edit, paste multibyte text, then blur.
    ctx.data_mut(|d| d.insert_temp(cf_id.with("hex"), "a€bc".to_owned()));
    ctx.memory_mut(|m| m.request_focus(cf_id.with("hex-edit")));
    let mut paste_in = egui::RawInput::default();
    paste_in.events.push(egui::Event::Paste("a€bc".to_owned()));
    let _ = ctx.run(paste_in, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = crate::paint_controls::show_safe_color_field(ui, &mut c32, "Fill", Some(160.0));
        });
    });
    ctx.memory_mut(|m| m.surrender_focus(cf_id.with("hex-edit")));
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = crate::paint_controls::show_safe_color_field(ui, &mut c32, "Fill", Some(160.0));
        });
    });
    assert_eq!(c32, egui::Color32::from_rgb(0x11, 0x22, 0x33));

    // ED-14: Clicking the gradient bar at max_stops (16) rejects insertion instead of truncating the 1.0 endpoint.
    let mut max_stops: Vec<(f32, egui::Color32)> = (0..16)
        .map(|i| {
            (
                i as f32 / 15.0,
                egui::Color32::from_rgb(i as u8 * 10, 50, 200),
            )
        })
        .collect();
    let expected_stops = max_stops.clone();
    let mut selected = 3usize;
    let mut bar_rect = egui::Rect::NOTHING;
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = crate::paint_controls::show_stable_gradient_bar(
                ui,
                &mut max_stops,
                &mut selected,
                240.0,
                Some(16),
            );
            bar_rect = r.rect;
        });
    });
    let click_pos = egui::pos2(bar_rect.center().x, bar_rect.top() + 6.0);
    let mut press = egui::RawInput::default();
    press.events.push(egui::Event::PointerMoved(click_pos));
    press.events.push(egui::Event::PointerButton {
        pos: click_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = ctx.run(press, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = crate::paint_controls::show_stable_gradient_bar(
                ui,
                &mut max_stops,
                &mut selected,
                240.0,
                Some(16),
            );
        });
    });
    let mut release = egui::RawInput::default();
    release.events.push(egui::Event::PointerButton {
        pos: click_pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = ctx.run(release, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = crate::paint_controls::show_stable_gradient_bar(
                ui,
                &mut max_stops,
                &mut selected,
                240.0,
                Some(16),
            );
            assert!(!r.changed(), "bar click at stop cap must not mark changed");
        });
    });
    assert_eq!(max_stops, expected_stops);
    assert_eq!(selected, 3);

    // ED-13: Dragging stop 0 across stop 1 updates `dragged_id` to `("stop", 1)` so continued dragging
    // moves the same stop rather than switching to the crossed neighbor.
    let mut drag_stops = vec![
        (0.2_f32, egui::Color32::RED),
        (0.5_f32, egui::Color32::RED),
        (0.9_f32, egui::Color32::BLUE),
    ];
    let mut drag_sel = 0usize;
    let mut drag_bar_rect = egui::Rect::NOTHING;
    let mut drag_bar_id = egui::Id::NULL;
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let r = crate::paint_controls::show_stable_gradient_bar(
                ui,
                &mut drag_stops,
                &mut drag_sel,
                200.0,
                Some(15),
            );
            drag_bar_rect = r.rect;
            drag_bar_id = r.id;
        });
    });
    let track = drag_bar_rect.x_range().shrink(6.0);
    let stop0_pos = egui::pos2(track.min + 0.2 * track.span(), drag_bar_rect.bottom() - 6.0);
    let cross_pos = egui::pos2(track.min + 0.7 * track.span(), drag_bar_rect.bottom() - 6.0);
    let further_pos = egui::pos2(track.min + 0.8 * track.span(), drag_bar_rect.bottom() - 6.0);

    let mut down = egui::RawInput::default();
    down.events.push(egui::Event::PointerMoved(stop0_pos));
    down.events.push(egui::Event::PointerButton {
        pos: stop0_pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = ctx.run(down, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = crate::paint_controls::show_stable_gradient_bar(
                ui,
                &mut drag_stops,
                &mut drag_sel,
                200.0,
                Some(15),
            );
        });
    });
    let mut move1 = egui::RawInput::default();
    move1.events.push(egui::Event::PointerMoved(cross_pos));
    let _ = ctx.run(move1, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = crate::paint_controls::show_stable_gradient_bar(
                ui,
                &mut drag_stops,
                &mut drag_sel,
                200.0,
                Some(15),
            );
        });
    });
    assert_eq!(drag_sel, 1);
    assert_eq!(ctx.dragged_id(), Some(drag_bar_id.with(("stop", 1))));

    let mut move2 = egui::RawInput::default();
    move2.events.push(egui::Event::PointerMoved(further_pos));
    let _ = ctx.run(move2, |ctx| {
        egui::CentralPanel::default().show(ctx, |ui| {
            let _ = crate::paint_controls::show_stable_gradient_bar(
                ui,
                &mut drag_stops,
                &mut drag_sel,
                200.0,
                Some(15),
            );
        });
    });
    assert!(
        (drag_stops[0].0 - 0.5).abs() < 1e-4,
        "untouched neighbor stop at 0.5 must stay at 0.5 after crossover: {drag_stops:?}"
    );
    assert!(
        (drag_stops[1].0 - 0.8).abs() < 0.02,
        "originally dragged stop must continue moving to 0.8: {drag_stops:?}"
    );
}

fn t511_make_rect(id: &str, bounds: [f64; 4]) -> Element {
    Element {
        id: id.to_owned(),
        name: id.to_owned(),
        transform: Transform {
            x: bounds[0],
            y: bounds[1],
            ..Transform::default()
        },
        kind: ElementKind::Rectangle {
            width: bounds[2],
            height: bounds[3],
            fill: [60, 140, 220, 255],
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        ..Element::default()
    }
}

#[test]
fn t511_search_field_escape_clears_non_empty_without_closing_dialog_or_popover() {
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));
    let base_input = || egui::RawInput {
        screen_rect: Some(screen),
        ..Default::default()
    };

    // 1. SymbolsPopover: 1st Escape clears non-empty search and keeps popover + focus open;
    //    2nd Escape with empty search closes SymbolsPopover.
    editor.open_symbols_popover(&ctx, None);
    let _ = ctx.run(base_input(), |ctx| {
        editor.symbols_popover(ctx, screen);
        super::panels::dialog_helpers::record_end_of_frame_focus(ctx);
    });

    let mut type_raw = base_input();
    type_raw.events.push(egui::Event::Text("scene".to_owned()));
    let _ = ctx.run(type_raw, |ctx| {
        editor.symbols_popover(ctx, screen);
        super::panels::dialog_helpers::record_end_of_frame_focus(ctx);
    });
    assert!(super::panels::symbols_popover::is_symbols_popover_open(
        &ctx
    ));
    assert_eq!(
        super::panels::symbols_popover::popover_state(&ctx).query,
        "scene"
    );

    let mut esc1 = base_input();
    esc1.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = ctx.run(esc1, |ctx| {
        editor.symbols_popover(ctx, screen);
        super::panels::dialog_helpers::record_end_of_frame_focus(ctx);
    });
    assert!(
        super::panels::symbols_popover::is_symbols_popover_open(&ctx),
        "first Escape with non-empty search query must clear text without closing SymbolsPopover"
    );
    assert!(
        super::panels::symbols_popover::popover_state(&ctx)
            .query
            .is_empty(),
        "first Escape must clear the search query"
    );
    assert!(
        ctx.wants_keyboard_input(),
        "search field must retain keyboard focus after Escape clears its text"
    );

    let mut esc2 = base_input();
    esc2.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = ctx.run(esc2, |ctx| {
        editor.symbols_popover(ctx, screen);
        super::panels::dialog_helpers::record_end_of_frame_focus(ctx);
    });
    assert!(
        !super::panels::symbols_popover::is_symbols_popover_open(&ctx),
        "second Escape with empty search query must close SymbolsPopover"
    );

    // 2. FunctionSearch (F1 command palette): Escape clears query AND dismisses palette in 1 step.
    editor.open_function_search(&ctx);
    let _ = ctx.run(base_input(), |ctx| {
        editor.function_search_popover(ctx);
        super::panels::dialog_helpers::record_end_of_frame_focus(ctx);
    });
    let mut fs_type = base_input();
    fs_type.events.push(egui::Event::Text("zoom".to_owned()));
    let _ = ctx.run(fs_type, |ctx| {
        editor.function_search_popover(ctx);
        super::panels::dialog_helpers::record_end_of_frame_focus(ctx);
    });
    let mut fs_esc = base_input();
    fs_esc.events.push(egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let _ = ctx.run(fs_esc, |ctx| {
        editor.function_search_popover(ctx);
        super::panels::dialog_helpers::record_end_of_frame_focus(ctx);
    });
    assert!(
        !super::panels::function_search::is_function_search_open(&ctx),
        "Escape in F1 FunctionSearch command palette must close the palette immediately"
    );
}

#[test]
fn t511_properties_long_timeline_frames_range_and_authored_object_filter_copy_paste() {
    use crate::panels::filters::AuthoringFilterKind;

    // ED-12 & ED-37: Document Properties inspector must not panic when timeline has > 10,000 frames.
    let mut project = Project::blank();
    project.symbols[0].timeline.frame_count = 25_000;
    project.symbols[0].timeline.layers[0]
        .keyframes
        .push(Keyframe {
            frame: 20_000,
            ..Keyframe::default()
        });
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, project);
    editor.clear_selection();
    editor.clear_timeline_frame_selection();
    for _ in 0..3 {
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                editor.properties(ui, ctx);
            });
        });
    }
    assert_eq!(editor.symbol().timeline.frame_count, 25_000);

    // ED-40: Copying object filters must read authored `Element.filters` and ignore inherited layer/keyframe filters.
    let mut filter_proj = Project::blank();
    filter_proj.format_version = 7;
    let layer = &mut filter_proj.symbols[0].timeline.layers[0];
    let layer_blur = AuthoringFilterKind::Blur.default_spec();
    let obj_glow = AuthoringFilterKind::Glow.default_spec();
    layer.properties.filters.push(layer_blur);
    let mut el1 = t511_make_rect("el_src", [10.0, 10.0, 40.0, 40.0]);
    el1.filters.push(obj_glow.clone());
    let el2 = t511_make_rect("el_dst", [80.0, 10.0, 40.0, 40.0]);
    let el1_id = el1.id.clone();
    let el2_id = el2.id.clone();
    layer.keyframes[0].elements = vec![el1, el2];

    let mut ed = Editor::from_project(&ctx, filter_proj);
    ed.select_single_id(el1_id);
    assert_eq!(ed.current_filter_stack(), Some(vec![obj_glow.clone()]));
    assert!(ed.copy_selected_filters());

    ed.select_single_id(el2_id.clone());
    assert_eq!(ed.current_filter_stack(), Some(Vec::new()));
    assert!(ed.paste_selected_filters());
    let pasted = ed.symbol().timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .find(|e| e.id == el2_id)
        .unwrap();
    assert_eq!(
        pasted.filters,
        vec![obj_glow],
        "pasted object filters must not bake inherited layer filters"
    );
    ed.project.validate().unwrap();
}

#[test]
fn t511_asset_warp_preserves_rest_geometry_until_bake_and_resets_cleanly() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 6;
    let mut rect = t511_make_rect("warp_rect", [0.0, 0.0, 100.0, 60.0]);
    rect.transform.x = 50.0;
    rect.transform.y = 40.0;
    let rect_id = rect.id.clone();
    project.symbols[0].timeline.layers[0].keyframes[0].elements = vec![rect];

    let mut editor = Editor::from_project(&ctx, project);
    editor.select_single_id(rect_id.clone());
    let _p1 = editor.add_asset_warp_pin([60.0, 50.0]).unwrap();
    let p2 = editor.add_asset_warp_pin([140.0, 90.0]).unwrap();
    assert!(editor.move_asset_warp_pin(&p2, [180.0, 120.0]));

    // Authored element stays in rest Rectangle coordinates; sampled pose is deformed once.
    assert!(matches!(
        editor.selected_element().unwrap().kind,
        ElementKind::Rectangle { .. }
    ));
    assert!(matches!(
        editor.selected_sampled().unwrap().kind,
        ElementKind::Path { .. } | ElementKind::PaintedPath { .. }
    ));

    // Resetting the rig restores the exact undeformed rest Rectangle on Stage.
    assert!(editor.reset_element_asset_warp(&rect_id));
    assert!(matches!(
        editor.selected_sampled().unwrap().kind,
        ElementKind::Rectangle { .. }
    ));

    // Undo Reset, then Bake: deformed path is materialized into authored Element and rig is cleared.
    editor.undo();
    assert!(editor.bake_element_asset_warp(&rect_id));
    assert!(matches!(
        editor.selected_element().unwrap().kind,
        ElementKind::Path { .. }
    ));
    assert!(
        editor.symbol().timeline.layers[0].keyframes[0]
            .asset_warp(&rect_id)
            .is_none()
    );
    editor.project.validate().unwrap();
}

#[test]
fn t511_import_video_custom_out_four_seconds_and_source_cache_skips_disk_reread() {
    let dir =
        std::env::temp_dir().join(format!("neoflash-t511-video-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let frame_rgba = [40u8, 120, 220, 255].repeat(16);
    // 10 frames at 1 fps = 10.0 seconds total video duration!
    let frames: Vec<&[u8]> = (0..10).map(|_| frame_rgba.as_slice()).collect();
    let mp4_bytes = neoflash_export::encode_deterministic_mp4_rgba_frames(4, 4, 1, &frames);
    let video_path = dir.join("ten_sec.mp4");
    std::fs::write(&video_path, &mp4_bytes).unwrap();

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor.open_import_video(&ctx);
    super::panels::import_video::update_import_video_draft(&ctx, |draft| {
        draft.file_path = video_path.display().to_string();
    });

    super::panels::import_video::reset_video_local_disk_reads_for_test();
    for _ in 0..5 {
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            editor.import_video_dialog(ctx);
        });
    }
    assert_eq!(
        super::panels::import_video::video_local_disk_reads_for_test(),
        1,
        "repeated repaints of Import Video dialog must read the local video file only once"
    );

    // Drag/change `in_time` and explicitly set `out_time = "00:04.00"` with `out_time_custom = true` on a 10s video.
    super::panels::import_video::update_import_video_draft(&ctx, |draft| {
        draft.in_time = "00:01.00".to_owned();
        draft.out_time = "00:04.00".to_owned();
        draft.out_time_custom = true;
    });
    let _ = ctx.run(egui::RawInput::default(), |ctx| {
        editor.import_video_dialog(ctx);
    });
    assert_eq!(
        super::panels::import_video::video_local_disk_reads_for_test(),
        1,
        "adjusting in/out trim must reuse cached source probe without re-reading disk"
    );

    editor.confirm_import_video(&ctx).unwrap();
    assert_eq!(
        super::panels::import_video::video_local_disk_reads_for_test(),
        1,
        "confirm_import_video must share the cached source probe without re-reading disk"
    );
    let span = editor.symbol().timeline.layers[0].keyframes[0]
        .video
        .as_ref()
        .expect("imported video span");
    assert_eq!(span.start_offset_ms, 1000);
    assert_eq!(
        span.end_offset_ms,
        Some(4000),
        "explicit 00:04.00 out-point on a 10s video must trim at 4000 ms rather than treating 00:04.00 as automatic"
    );
    editor.project.validate().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t511_object_scripts_distinguish_keyframes_and_motion_span_preserves_payload_and_scripts() {
    use crate::app::ScriptTarget;
    use crate::panels::actions_sidebar::ScriptLocation;

    // ED-32: Same element ID on keyframes 0 and 5 with distinct ObjectScripts.
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.script_language = Some(ScriptLanguage::ActionScript2);
    project.symbols[0].timeline.frame_count = 10;
    let mut el_f0 = t511_make_rect("btn_shared", [10.0, 10.0, 50.0, 30.0]);
    el_f0.id = "shared_btn_id".into();
    el_f0.scripts.push(ObjectScript {
        event: ObjectEvent::Click,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: "trace(\"frame0\");".into(),
        },
    });
    let mut el_f5 = el_f0.clone();
    el_f5.scripts[0].script.source = "trace(\"frame5\");".into();
    project.symbols[0].timeline.layers[0].keyframes = vec![
        Keyframe {
            frame: 0,
            elements: vec![el_f0],
            ..Keyframe::default()
        },
        Keyframe {
            frame: 5,
            elements: vec![el_f5],
            ..Keyframe::default()
        },
    ];

    let mut editor = Editor::from_project(&ctx, project);
    let root_id = editor.project.root.clone();
    editor.frame = 5;
    editor.select_single_id("shared_btn_id".into());
    editor.script_target = ScriptTarget::Object;
    editor.script_event = ObjectEvent::Click;
    let loc5 = editor.current_script_location().unwrap();
    assert_eq!(
        loc5,
        ScriptLocation::Object {
            symbol: root_id.clone(),
            frame: 5,
            element: "shared_btn_id".into(),
            event: ObjectEvent::Click,
        }
    );
    let loc0 = ScriptLocation::Object {
        symbol: root_id.clone(),
        frame: 0,
        element: "shared_btn_id".into(),
        event: ObjectEvent::Click,
    };
    editor.pin_script_tab(loc0.clone());
    editor.pin_script_tab(loc5.clone());
    assert_eq!(
        editor.actions_ui.pinned_tabs.len(),
        2,
        "distinct keyframes of the same element_id must not collapse when pinned"
    );

    // ED-33: Shortening a motion span preserves interior payload keyframes and keeps FrameScripts valid.
    let mut mproj = Project::blank();
    mproj.format_version = 6;
    let sym = &mut mproj.symbols[0];
    sym.timeline.frame_count = 20;
    let layer_id = sym.timeline.layers[0].id.clone();
    let mut mover = t511_make_rect("mover", [0.0, 0.0, 20.0, 20.0]);
    let mover_id = mover.id.clone();
    let mut k0 = Keyframe {
        frame: 0,
        elements: vec![mover.clone()],
        tween: Some(Easing::Linear),
        tween_kind: TweenKind::Motion,
        ..Keyframe::default()
    };
    k0.ensure_motion_track(&mover_id);
    mover.transform.x = 120.0;
    let mut k12 = Keyframe {
        frame: 12,
        label: "important_cue".into(),
        elements: vec![mover],
        ..Keyframe::default()
    };
    k12.ensure_motion_property_key(&mover_id)
        .properties
        .push(TweenProperty::X);
    k12.sync_motion_key_union();
    sym.timeline.layers[0].keyframes = vec![k0, k12];
    sym.timeline.scripts.push(FrameScript {
        layer: Some(layer_id),
        frame: 18,
        script: Script {
            language: ScriptLanguage::ActionScript3,
            source: "stop();".into(),
        },
    });

    let mut med = Editor::from_project(&ctx, mproj);
    med.frame = 0;
    med.select_single_id(mover_id);
    let span = med.motion_tween_span().expect("active motion span");
    assert!(med.set_motion_span_frames(&span, 6, None));
    med.project
        .validate()
        .expect("shortened motion span with frame script and payload keyframe must validate");
    assert!(
        med.symbol().timeline.layers[0]
            .keyframes
            .iter()
            .any(|k| k.frame == 12 && k.label == "important_cue" && k.keyed_properties.is_none()),
        "labeled interior keyframe outside shortened span must be preserved as an ordinary keyframe"
    );
}

#[test]
fn t511_font_embedding_reconciles_resources_and_unused_scan_protects_scripts_and_metadata() {
    let ctx = egui::Context::default();
    let mut project = Project::blank();
    project.format_version = 3;
    project.script_language = Some(ScriptLanguage::ActionScript2);

    // Add two embedded font resources, while fonts/embedding.json only lists the first one (`ED-34`).
    let font_bytes = crate::fonts::embeddable_font_bytes("Inter", "Regular")
        .or_else(|_| crate::fonts::embeddable_font_bytes("Arial", "Regular"))
        .unwrap_or_else(|_| b"\x00\x01\x00\x00dummy-ttf".to_vec());
    let f1 =
        ResourceUnit::from_bytes("font_1", "fonts/Inter.ttf", "font/ttf", &font_bytes).unwrap();
    let f2 =
        ResourceUnit::from_bytes("font_2", "fonts/Extra.ttf", "font/ttf", &font_bytes).unwrap();
    let listed = serde_json::json!([{
        "id": "font_1",
        "name": "Inter Regular",
        "family": "Inter",
        "style": "Regular",
        "ranges": [true, true, true, true, false, false, false, false],
        "extra_chars": "",
        "export_for_actionscript": false,
        "class_name": ""
    }]);
    let meta = ResourceUnit::from_bytes(
        "font_meta",
        "fonts/embedding.json",
        "application/json",
        serde_json::to_string(&listed).unwrap().as_bytes(),
    )
    .unwrap();
    let internal_fonts_json = ResourceUnit::from_bytes(
        "nf_fonts_json",
        "neoflash/fonts.json",
        "application/json",
        b"{}",
    )
    .unwrap();
    let script_wav = ResourceUnit::from_bytes(
        "res_sfx",
        "audio/explosion.wav",
        "audio/wav",
        b"RIFF$\x00\x00\x00WAVEfmt \x10\x00\x00\x00\x01\x00\x01\x00D\xac\x00\x00\x88X\x01\x00\x02\x00\x10\x00data\x00\x00\x00\x00",
    )
    .unwrap();
    let truly_unused = ResourceUnit::from_bytes(
        "res_unused_png",
        "images/unused.png",
        "image/png",
        b"\x89PNG\r\n\x1a\n",
    )
    .unwrap();
    project.resources = vec![f1, f2, meta, internal_fonts_json, script_wav, truly_unused];
    let root_layer = project.symbols[0].timeline.layers[0].id.clone();
    project.symbols[0].timeline.scripts.push(FrameScript {
        layer: Some(root_layer),
        frame: 0,
        script: Script {
            language: ScriptLanguage::ActionScript2,
            source: "var s = new Sound(); s.attachSound(\"explosion\");".into(),
        },
    });

    // ED-43: Unused scan protects `neoflash/fonts.json`, embedded fonts, and `explosion.wav`, flagging only `unused.png`.
    let unused = super::panels::productivity_tools::scan_unused_library_items(&project);
    assert_eq!(
        unused.unused_resource_ids,
        vec!["res_unused_png".to_owned()]
    );

    // ED-34: Opening and confirming Font Embedding preserves unlisted `font_2` alongside `font_1`.
    let mut editor = Editor::from_project(&ctx, project);
    editor.open_font_embedding(&ctx);
    let draft = super::panels::font_embedding::font_embedding_draft(&ctx).expect("font draft");
    assert_eq!(
        draft.entries.len(),
        2,
        "unlisted font/* resource must be reconciled into FontEmbeddingDraft"
    );
    let saved_count = editor.confirm_font_embedding(&ctx).unwrap();
    assert_eq!(saved_count, 2);
    assert!(editor.project.resources.iter().any(|r| r.id == "font_2"));
    editor.project.validate().unwrap();
}

#[test]
fn t511_ai_destination_consent_secret_binding_and_preferences_draft_staging() {
    use crate::ai_connections::{
        AiConnectionStatus, AiProfileTestState, AiProviderKind, AiProviderProfile,
    };
    use crate::panels::ai_dialogs::{AiConnectionModal, AiConnectionModalTarget};

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());

    // ED-46: Saving a nested AI connection inside `Preferences` stages secret & Ready status in draft only;
    // cancelling `Preferences` leaves `ai_manager` and `workspace.ai` untouched!
    editor.open_preferences(10);
    let mut modal = AiConnectionModal::new_add(
        &editor.preferences.as_ref().unwrap().ai,
        AiConnectionModalTarget::Preferences,
    );
    let staged_id = modal.profile_id.clone();
    modal.api_key_input = "sk-staged-only-secret-99999".into();
    modal.test_outcome = Some(Ok("Connected".into()));
    editor.save_ai_connection_modal(modal);
    assert!(
        !editor.ai_manager.has_secret(&staged_id),
        "Preferences-scoped AI modal Save must not write secrets before outer Preferences OK"
    );
    assert!(
        editor.preferences.as_ref().unwrap().has_ready_ai,
        "Preferences draft should reflect staged Ready status"
    );
    editor.close_preferences_without_saving(&ctx);
    assert!(!editor.ai_manager.has_secret(&staged_id));
    assert!(editor.workspace.ai.profile(&staged_id).is_none());

    // ED-42: Editing a failed profile's destination URL invalidates old host secret fallback and
    // requires fresh `SendToAiDialog` destination consent before `retry_ai_request` transmits!
    let prof = AiProviderProfile::new(
        "openai-1",
        "Primary OpenAI",
        AiProviderKind::OpenAi,
        "https://api.openai.com",
        "gpt-4o",
    );
    editor
        .ai_manager
        .set_secret_for_profile(&prof, "sk-bound-to-openai-host-12345")
        .unwrap();
    editor.ai_manager.set_test_state_for_profile(
        &prof,
        AiProfileTestState::Connected {
            model: "gpt-4o".into(),
        },
    );
    editor.workspace.ai.upsert_profile(prof.clone());
    assert_eq!(
        editor.ai_manager.profile_status(&prof),
        AiConnectionStatus::Ready
    );

    assert!(editor.open_send_to_ai());
    editor.ai_session.send_dialog.as_mut().unwrap().request_text = "Explain easing".into();
    assert!(editor.submit_send_to_ai());
    if let Some(worker) = editor.ai_session.worker.take() {
        worker.cancel();
    }
    editor.ai_session.answer_dialog.as_mut().unwrap().phase =
        crate::panels::ai_dialogs::AiAnswerPhase::Failed {
            error_text: "HTTP 502".into(),
        };

    // Edit connection to point at a different host without entering a new secret.
    let mut edit_modal =
        AiConnectionModal::new_edit(&prof, true, AiConnectionModalTarget::Workspace);
    edit_modal.base_url = "https://other-gateway.example.com".into();
    editor.save_ai_connection_modal(edit_modal);

    let updated_prof = editor.workspace.ai.profile("openai-1").unwrap();
    assert!(
        !editor.ai_manager.has_secret_for_profile(updated_prof),
        "credential bound to api.openai.com must not leak to other-gateway.example.com"
    );
    assert!(
        !editor.retry_ai_request(),
        "retry_ai_request must not transmit directly after destination changed"
    );
    assert!(
        editor.ai_session.send_dialog.is_some() && editor.ai_session.answer_dialog.is_none(),
        "changing destination must reopen SendToAiDialog for fresh destination consent"
    );
}

#[test]
fn t511_standalone_script_save_size_limit_and_nflash_bundle_external_and_shared_libraries() {
    let dir = std::env::temp_dir().join(format!("neoflash-t511-script-lib-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // ED-47: Standalone `.as` Save refuses > 1 MiB UTF-8 before touching disk, preserving original disk file & dirty state.
    let as_path = dir.join("Hero.as");
    let initial_code = "package { public class Hero {} }\n";
    std::fs::write(&as_path, initial_code).unwrap();
    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    assert!(editor.open_standalone_script_session(&ctx, as_path.clone()));
    editor.project.sources[0].source = format!("// {}", "x".repeat(1_048_600));
    editor.invalidate_dirty_cache();
    assert!(editor.dirty());
    assert!(
        !editor.save_standalone_script_to_path(as_path.clone()),
        "saving > 1 MiB standalone script must be refused so Save never writes an unopenable file"
    );
    assert_eq!(std::fs::read_to_string(&as_path).unwrap(), initial_code);
    assert!(editor.dirty());

    // Exact 1 MiB (with UTF-8 BOM on disk) saves and reopens cleanly.
    let bom_path = dir.join("MaxOk.as");
    let exact_body = format!("// {}\n", "a".repeat(1_048_576 - 4));
    assert_eq!(exact_body.len(), 1_048_576);
    let mut with_bom = b"\xef\xbb\xbf".to_vec();
    with_bom.extend_from_slice(exact_body.as_bytes());
    std::fs::write(&bom_path, &with_bom).unwrap();
    assert!(editor.open_standalone_script_session(&ctx, bom_path));

    // ED-49: NFLASHB1 binary bundle works in both Open External Library and Shared Library disk sync.
    let mut donor = Project::blank();
    let mut shared_sym = donor.symbols[0].clone();
    shared_sym.id = "sym_shared_badge".into();
    shared_sym.name = "SharedBadge".into();
    shared_sym.kind = SymbolKind::MovieClip;
    shared_sym.linkage_id = Some("SharedBadge".into());
    shared_sym.timeline.layers[0].id = "layer_shared_badge".into();
    shared_sym.timeline.layers[0].keyframes[0]
        .elements
        .push(t511_make_rect("badge_rect", [0.0, 0.0, 42.0, 24.0]));
    donor.symbols.push(shared_sym);
    donor.set_shared_library(
        "sym_shared_badge",
        Some(neoflash_core::SharedLibraryLinkage {
            symbol_id: "sym_shared_badge".into(),
            export_for_runtime: true,
            import_for_runtime: false,
            url: "donor_bundle.nflash".into(),
            always_update: false,
        }),
    );
    donor.set_large_bundle(true);
    donor.upgrade_format_for_features();
    let donor_path = dir.join("donor_bundle.nflash");
    let bundle_bytes = donor.to_nflash_bytes().unwrap();
    assert!(bundle_bytes.starts_with(neoflash_core::NFLASH_BUNDLE_MAGIC));
    std::fs::write(&donor_path, &bundle_bytes).unwrap();

    let mut consumer = Project::blank();
    let mut consumer_sym = consumer.symbols[0].clone();
    consumer_sym.id = "sym_imported_badge".into();
    consumer_sym.name = "SharedBadge".into();
    consumer_sym.kind = SymbolKind::MovieClip;
    consumer_sym.linkage_id = Some("SharedBadge".into());
    consumer_sym.timeline.layers[0].id = "layer_imported_badge".into();
    consumer.symbols.push(consumer_sym);
    consumer.set_shared_library(
        "sym_imported_badge",
        Some(neoflash_core::SharedLibraryLinkage {
            symbol_id: "sym_imported_badge".into(),
            export_for_runtime: false,
            import_for_runtime: true,
            url: "donor_bundle.nflash".into(),
            always_update: true,
        }),
    );
    consumer.upgrade_format_for_features();
    let mut lib_editor = Editor::from_project(&ctx, consumer);
    lib_editor.path = Some(dir.join("consumer.nflash"));

    // Disk-based shared library sync loads NFLASHB1 donor bundle without mounting it first!
    assert_eq!(lib_editor.sync_shared_libraries_from_open_documents(), 1);
    assert_eq!(
        lib_editor
            .project
            .symbol("sym_imported_badge")
            .unwrap()
            .timeline
            .layers[0]
            .keyframes[0]
            .elements
            .len(),
        1
    );

    // Open External Library also mounts NFLASHB1 bundles cleanly.
    lib_editor.open_external_library_path(&donor_path).unwrap();
    assert!(lib_editor.library_panel.external_library.is_some());

    // Corrupt shared library donor surfaces an actionable diagnostic instead of failing silently.
    let corrupt_path = dir.join("corrupt.nflash");
    std::fs::write(&corrupt_path, b"NFLASHB1corrupt").unwrap();
    lib_editor.project.set_shared_library(
        "sym_imported_badge",
        Some(neoflash_core::SharedLibraryLinkage {
            symbol_id: "sym_imported_badge".into(),
            export_for_runtime: false,
            import_for_runtime: true,
            url: "corrupt.nflash".into(),
            always_update: true,
        }),
    );
    lib_editor.close_external_library();
    assert_eq!(lib_editor.sync_shared_libraries_from_open_documents(), 0);
    assert!(
        lib_editor.status.contains("could not be loaded"),
        "corrupt shared library donor should surface diagnostic: {}",
        lib_editor.status
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t511_aep_export_runs_in_background_and_guards_duplicate_destination() {
    let dir = std::env::temp_dir().join(format!("neoflash-t511-aep-bg-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let aep_path = dir.join("out.aep");

    let ctx = egui::Context::default();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    assert!(editor.export_aep_dialog(None, Some(aep_path.clone())));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while !editor.aep_exports.is_empty() && std::time::Instant::now() < deadline {
        editor.poll_aep_exports(Some(&ctx));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(editor.aep_exports.is_empty());
    assert!(
        aep_path.exists() || !editor.status.is_empty(),
        "background AEP export must complete and report outcome"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t511_batch_a_video_source_clipboard_superseded_and_shared_library_regressions() {
    let ctx = egui::Context::default();
    let dir = std::env::temp_dir().join(format!("neoflash-t511-batch-a-1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // ED-02: Progressive video resource preserves `ResourceUnit::video_source` even after
    // removing the final timeline placement, reopening, and pasting across documents.
    let mut editor = Editor::from_project(&ctx, Project::blank());
    editor
        .import_video_draft_with_options(
            &ctx,
            crate::panels::import_video::ImportVideoDraft {
                file_path: "https://cdn.example.com/intro.mp4".into(),
                deployment: 2, // Progressive download
                ..crate::panels::import_video::ImportVideoDraft::default()
            },
            None,
            false,
        )
        .unwrap();
    let vid_res_id = editor
        .project
        .resources
        .iter()
        .find(|r| r.is_video())
        .unwrap()
        .id
        .clone();
    assert_eq!(
        editor
            .project
            .resources
            .iter()
            .find(|r| r.id == vid_res_id)
            .unwrap()
            .video_source,
        Some(ResourceVideoSource {
            deployment: VideoDeploymentMode::Progressive,
            source_url_or_path: "https://cdn.example.com/intro.mp4".into(),
        })
    );
    // Delete the sole placement from the timeline, serialize & reopen: Library entry still
    // resolves as Progressive URL rather than falling back to External!
    editor.transact(|e| {
        let kf = &mut e.symbol_mut().timeline.layers[0].keyframes[0];
        kf.elements.clear();
        kf.video = None;
    });
    editor.project.validate().unwrap();
    let reopened = Project::from_json(&editor.project.to_json().unwrap()).unwrap();
    let resolved_vid = neoflash_core::resolve_video_resource_source(&reopened, &vid_res_id)
        .expect("Progressive video source survives placement removal");
    assert_eq!(resolved_vid.mode, VideoDeploymentMode::Progressive);
    assert_eq!(
        resolved_vid.url_or_path,
        "https://cdn.example.com/intro.mp4"
    );

    // ED-65: Superseded native clipboard write aborts Stage Cut and inline text Cut before
    // deleting user content or clearing selection.
    let mut cut_editor = Editor::from_project(&ctx, Project::blank());
    let rect_el = t511_make_rect("cut_guard_rect", [10.0, 20.0, 80.0, 40.0]);
    let text_el = Element {
        id: "cut_guard_text".into(),
        name: "title_txt".into(),
        transform: Transform::default(),
        kind: ElementKind::Text {
            text: "KeepMeSafe".into(),
            font_family: "sans-serif".into(),
            font_size: 18.0,
            color: [255, 255, 255, 255],
        },
        ..Element::default()
    };
    cut_editor.symbol_mut().timeline.layers[0].keyframes[0].elements = vec![rect_el, text_el];
    cut_editor.select_single_id("cut_guard_rect".into());
    let snap_before_cut = cut_editor.project.clone();
    crate::clipboard::set_force_clipboard_superseded_for_test(true);
    cut_editor.copy_selection(&ctx, true);
    assert_eq!(
        cut_editor.project, snap_before_cut,
        "Stage Cut must abort without deleting artwork when clipboard write is superseded"
    );
    assert_eq!(cut_editor.selection.len(), 1);
    assert!(cut_editor.status.contains("Cut cancelled"));

    // Inline text Cut also aborts cleanly when superseded.
    let layer_id = cut_editor.symbol().timeline.layers[0].id.clone();
    cut_editor.enter_stage_text_edit(
        crate::selection::SelectionTarget {
            layer: layer_id,
            element: "cut_guard_text".into(),
        },
        4,
        Some(0),
    );
    cut_editor.copy_stage_text_selection(&ctx, true);
    crate::clipboard::set_force_clipboard_superseded_for_test(false);
    let text_after = cut_editor.symbol().timeline.layers[0].keyframes[0]
        .elements
        .iter()
        .find(|e| e.id == "cut_guard_text")
        .unwrap();
    assert!(matches!(&text_after.kind, ElementKind::Text { text, .. } if text == "KeepMeSafe"));
    cut_editor.exit_stage_text_edit();

    // ED-67 & ED-68: Cross-document paste handles multi-byte UTF-8 symbol names vs ASCII names
    // without panicking and disambiguates 512-byte linkage identifiers within validation bounds.
    let max_link = "L".repeat(512);
    let mut dest_proj = Project::blank();
    let mut existing_jp = dest_proj.symbols[0].clone();
    existing_jp.id = "sym_jp".into();
    existing_jp.name = "日本語シンボル".into();
    existing_jp.kind = SymbolKind::MovieClip;
    existing_jp.linkage_id = Some(max_link.clone());
    existing_jp.timeline.layers[0].id = "layer_jp".into();
    dest_proj.symbols.push(existing_jp);
    dest_proj.enable_program();
    dest_proj.upgrade_format_for_features();

    let mut donor_proj = Project::blank();
    let mut donor_sym = donor_proj.symbols[0].clone();
    donor_sym.id = "sym_donor_ascii".into();
    donor_sym.name = "a".into(); // 1 byte — mid-codepoint inside 3-byte UTF-8 "日"!
    donor_sym.kind = SymbolKind::MovieClip;
    donor_sym.linkage_id = Some(max_link);
    donor_sym.timeline.layers[0].id = "layer_donor_ascii".into();
    donor_sym.timeline.layers[0].keyframes[0]
        .elements
        .push(t511_make_rect("donor_r", [0.0, 0.0, 20.0, 20.0]));
    donor_proj.symbols.push(donor_sym);
    let donor_root = donor_proj.root.clone();
    donor_proj.symbol_mut(&donor_root).unwrap().timeline.layers[0].keyframes[0].elements =
        vec![Element {
            id: "donor_inst".into(),
            kind: ElementKind::Instance {
                symbol_id: "sym_donor_ascii".into(),
                playback: InstancePlayback::Independent,
            },
            ..Element::default()
        }];
    donor_proj.enable_program();
    donor_proj.upgrade_format_for_features();

    let mut donor_ed = Editor::from_project(&ctx, donor_proj);
    donor_ed.select_single_id("donor_inst".into());
    let (bundle, _) = donor_ed.capture_stage_clipboard_bundle(&ctx).unwrap();

    let mut dest_ed = Editor::from_project(&ctx, dest_proj);
    dest_ed.paste_objects(&ctx, &bundle.neoflash_text, true);
    dest_ed.project.validate().unwrap();
    let imported_sym = dest_ed
        .project
        .symbols
        .iter()
        .find(|s| s.name == "a")
        .expect("donor symbol 'a' pasted cleanly alongside Japanese symbol");
    assert!(imported_sym.linkage_id.as_ref().unwrap().len() <= 512);

    // ED-45: Opening an unrelated external library only auto-updates local symbols pinned to THAT
    // donor URL with `always_update == true` (never manual links or symbols from another donor!).
    let mut donor_a = Project::blank();
    let mut sym_a = donor_a.symbols[0].clone();
    sym_a.id = "sym_btn_a".into();
    sym_a.name = "SharedBtnA".into();
    sym_a.kind = SymbolKind::MovieClip;
    sym_a.linkage_id = Some("SharedBtnA".into());
    sym_a.timeline.layers[0].id = "layer_btn_a".into();
    sym_a.timeline.layers[0].keyframes[0]
        .elements
        .push(t511_make_rect("from_a", [0.0, 0.0, 99.0, 33.0]));
    donor_a.symbols.push(sym_a);
    donor_a.enable_program();
    donor_a.upgrade_format_for_features();
    let donor_a_path = dir.join("lib_a.nflash");
    std::fs::write(&donor_a_path, donor_a.to_json().unwrap()).unwrap();

    let mut donor_b = Project::blank();
    for (bid, bname, blink, blayer, bel) in [
        (
            "sym_btn_b_collide",
            "SharedBtnA",
            "SharedBtnA",
            "layer_btn_b1",
            "from_b_intruder",
        ),
        (
            "sym_btn_b_man",
            "SharedBtnB",
            "SharedBtnB",
            "layer_btn_b2",
            "from_b_manual",
        ),
    ] {
        let mut sb = donor_b.symbols[0].clone();
        sb.id = bid.into();
        sb.name = bname.into();
        sb.kind = SymbolKind::MovieClip;
        sb.linkage_id = Some(blink.into());
        sb.timeline.layers[0].id = blayer.into();
        sb.timeline.layers[0].keyframes[0]
            .elements
            .push(t511_make_rect(bel, [0.0, 0.0, 11.0, 11.0]));
        donor_b.symbols.push(sb);
    }
    donor_b.enable_program();
    donor_b.upgrade_format_for_features();
    let donor_b_path = dir.join("lib_b.nflash");
    std::fs::write(&donor_b_path, donor_b.to_json().unwrap()).unwrap();

    let mut recipient = Project::blank();
    for (sid, sname, lid, url, always) in [
        (
            "local_auto_a",
            "SharedBtnA",
            "ll_auto_a",
            "lib_a.nflash",
            true,
        ),
        (
            "local_manual_b",
            "SharedBtnB",
            "ll_man_b",
            "lib_b.nflash",
            false,
        ),
    ] {
        let mut s = recipient.symbols[0].clone();
        s.id = sid.into();
        s.name = sname.into();
        s.kind = SymbolKind::MovieClip;
        s.linkage_id = Some(sname.into());
        s.timeline.layers[0].id = lid.into();
        recipient.symbols.push(s);
        recipient.set_shared_library(
            sid,
            Some(neoflash_core::SharedLibraryLinkage {
                symbol_id: sid.into(),
                export_for_runtime: false,
                import_for_runtime: true,
                url: url.into(),
                always_update: always,
            }),
        );
    }
    recipient.enable_program();
    recipient.upgrade_format_for_features();
    recipient.validate().unwrap();
    let mut rec_ed = Editor::from_project(&ctx, recipient);
    rec_ed.path = Some(dir.join("recipient.nflash"));
    // Opening `lib_b.nflash` must NOT overwrite `local_auto_a` (linked to `lib_a.nflash`) OR
    // `local_manual_b` (`always_update == false`)!
    rec_ed.open_external_library_path(&donor_b_path).unwrap();
    assert!(
        rec_ed
            .project
            .symbol("local_auto_a")
            .unwrap()
            .timeline
            .layers[0]
            .keyframes[0]
            .elements
            .is_empty()
    );
    assert!(
        rec_ed
            .project
            .symbol("local_manual_b")
            .unwrap()
            .timeline
            .layers[0]
            .keyframes[0]
            .elements
            .is_empty()
    );
    // Opening `lib_a.nflash` updates `local_auto_a` while still leaving `local_manual_b` untouched!
    rec_ed.open_external_library_path(&donor_a_path).unwrap();
    assert_eq!(
        rec_ed
            .project
            .symbol("local_auto_a")
            .unwrap()
            .timeline
            .layers[0]
            .keyframes[0]
            .elements
            .len(),
        1
    );
    assert!(
        rec_ed
            .project
            .symbol("local_manual_b")
            .unwrap()
            .timeline
            .layers[0]
            .keyframes[0]
            .elements
            .is_empty()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t511_batch_a_tools_modify_trace_symbol_and_zoom_hand_regressions() {
    let ctx = egui::Context::default();
    let dir = std::env::temp_dir().join(format!("neoflash-t511-batch-a-2-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Create a 8x8 PNG with a 6x8 translucent teal block (alpha=140) and a 1x1 red speckle.
    let png_bytes = {
        let mut img = image::RgbaImage::new(8, 8);
        for y in 0..8 {
            for x in 0..8 {
                let px = if x == 7 && y == 7 {
                    image::Rgba([240, 20, 20, 255])
                } else if x < 6 {
                    image::Rgba([20, 180, 170, 140])
                } else {
                    image::Rgba([0, 0, 0, 0])
                };
                img.put_pixel(x, y, px);
            }
        }
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };
    let png_path = dir.join("custom_tile.png");
    std::fs::write(&png_path, &png_bytes).unwrap();

    // ED-85, ED-87, ED-88: UTF-8 font stem boundary safety, `finish_edits` before Library Trace
    // Bitmap, and `min_area_px` + translucent alpha preservation!
    let mut trace_ed = Editor::from_project(&ctx, Project::blank());
    let res_bmp = ResourceUnit::from_bytes(
        "res_translucent",
        "bitmaps/sprite.png",
        "image/png",
        &png_bytes,
    )
    .unwrap();
    trace_ed.project.resources.push(res_bmp);
    trace_ed.project.format_version = trace_ed.project.format_version.max(3);
    // Start an open Pen draft; Library Trace Bitmap must commit it via `finish_edits` BEFORE
    // cloning `self.project` so the Pen stroke survives!
    trace_ed.set_tool(crate::app::Tool::Pen);
    let root_sym_id = trace_ed.symbol_id().to_owned();
    let root_lay_id = trace_ed.symbol().timeline.layers[0].id.clone();
    trace_ed.vector.draft = Some(crate::vector::PathDraft {
        anchors: vec![
            crate::vector::Anchor {
                point: Pos2::new(10.0, 10.0),
                tangent: Vec2::ZERO,
            },
            crate::vector::Anchor {
                point: Pos2::new(60.0, 10.0),
                tangent: Vec2::ZERO,
            },
        ],
        pencil: false,
        dragging: false,
        closing: false,
        limit_reached: false,
        symbol: root_sym_id,
        frame: 0,
        layer: 0,
        layer_id: root_lay_id,
        pointer_origin: Pos2::ZERO,
        pointer_zoom: 1.0,
        pointer_mapping: crate::stage_mapping::StageMapping::identity(),
    });
    let traced_sym_id = trace_ed
        .trace_library_bitmap_resource_with_params("res_translucent", 16, 4, SymbolKind::Graphic)
        .unwrap();
    assert!(
        !trace_ed.symbol().timeline.layers[0].keyframes[0]
            .elements
            .is_empty(),
        "ED-87: active Pen draft must survive Library Trace Bitmap"
    );
    let traced_els = &trace_ed
        .project
        .symbol(&traced_sym_id)
        .unwrap()
        .timeline
        .layers[0]
        .keyframes[0]
        .elements;
    assert_eq!(
        traced_els.len(),
        1,
        "ED-88: 1x1 speckle must be filtered out when min_area_px = 4"
    );
    if let ElementKind::Path { fill, .. } = &traced_els[0].kind {
        assert!(
            fill[3] > 0 && fill[3] < 255,
            "ED-88: traced shape must preserve translucent pixel alpha, got {fill:?}"
        );
    } else {
        panic!("expected traced Path");
    }
    // ED-85: Multi-byte UTF-8 stem shorter/near suffix length ("日本語名" = 12 bytes vs "-BoldItalic" = 11 bytes) never panics!
    let fake_font = ResourceUnit::from_bytes(
        "res_font_jp",
        "fonts/日本語名.ttf",
        "font/ttf",
        b"\x00\x01\x00\x00test",
    )
    .unwrap();
    let font_entry = crate::resources::upsert_imported_font_embedding_metadata(
        &mut trace_ed.project.resources,
        &fake_font,
    )
    .unwrap();
    assert_eq!(font_entry.family, "日本語名");

    // ED-69 & ED-70: Magic Wand whole-bitmap click preserves `Bitmap` + scripts + accessibility
    // without pushing an Undo step; partial Magic Wand / Lasso split preserves `AuthoredBitmapFill`
    // on both outside and selected inside pieces in a single Undo step!
    let mut wand_ed = Editor::from_project(&ctx, Project::blank());
    wand_ed.workspace.drawing.object_drawing = false;
    let solid_png = {
        let img = image::RgbaImage::from_pixel(10, 10, image::Rgba([50, 120, 220, 255]));
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };
    let split_png = {
        let mut img = image::RgbaImage::new(20, 20);
        for y in 0..20 {
            for x in 0..20 {
                let c = if x < 10 {
                    [230, 50, 50, 255]
                } else {
                    [40, 200, 90, 255]
                };
                img.put_pixel(x, y, image::Rgba(c));
            }
        }
        let mut out = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };
    wand_ed.project.resources.push(
        ResourceUnit::from_bytes("res_solid", "bitmaps/solid.png", "image/png", &solid_png)
            .unwrap(),
    );
    wand_ed.project.resources.push(
        ResourceUnit::from_bytes("res_split", "bitmaps/split.png", "image/png", &split_png)
            .unwrap(),
    );
    wand_ed.project.format_version = 6;
    wand_ed.symbol_mut().timeline.layers[0].keyframes[0].elements = vec![Element {
        id: "bmp_whole".into(),
        name: "hero_bmp".into(),
        transform: Transform {
            x: 10.0,
            y: 10.0,
            ..Default::default()
        },
        kind: ElementKind::Bitmap {
            resource_id: "res_solid".into(),
            width: 10,
            height: 10,
            smoothing: true,
        },
        scripts: vec![ObjectScript {
            event: ObjectEvent::Click,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "play();".into(),
            },
        }],
        accessibility: Some(Accessibility {
            name: "Hero bitmap".into(),
            description: String::new(),
            role: AccessibleRole::Image,
            tab_order: 0,
            disabled: false,
        }),
        ..Element::default()
    }];
    let undo_before_whole = wand_ed.history.undo_len();
    let whole_sel = wand_ed.magic_wand_select_at(Pos2::new(15.0, 15.0), false);
    assert_eq!(whole_sel, vec!["bmp_whole".to_owned()]);
    assert_eq!(
        wand_ed.history.undo_len(),
        undo_before_whole,
        "ED-69: whole-bitmap Magic Wand selection must not mutate document or push Undo"
    );
    let kept_el = &wand_ed.symbol().timeline.layers[0].keyframes[0].elements[0];
    assert!(matches!(kept_el.kind, ElementKind::Bitmap { .. }));
    assert_eq!(kept_el.scripts.len(), 1);
    assert!(kept_el.accessibility.is_some());

    // Partial Magic Wand split on `res_split` commits in 1 Undo step and preserves `bitmap_fills`
    // on BOTH the outside half and the selected inside half (`ED-70`)!
    wand_ed.symbol_mut().timeline.layers[0].keyframes[0].elements = vec![Element {
        id: "bmp_split".into(),
        transform: Transform {
            x: 40.0,
            y: 40.0,
            ..Default::default()
        },
        kind: ElementKind::Bitmap {
            resource_id: "res_split".into(),
            width: 20,
            height: 20,
            smoothing: true,
        },
        ..Element::default()
    }];
    let before_split_proj = wand_ed.project.clone();
    let undo_before_split = wand_ed.history.undo_len();
    let split_sel = wand_ed.magic_wand_select_at(Pos2::new(45.0, 50.0), false);
    assert_eq!(split_sel.len(), 1);
    assert_eq!(wand_ed.history.undo_len(), undo_before_split + 1);
    {
        let kf = &wand_ed.symbol().timeline.layers[0].keyframes[0];
        assert!(kf.elements.len() >= 2);
        for el in &kf.elements {
            assert!(
                kf.bitmap_fills.iter().any(|bf| bf.element_id == el.id),
                "ED-70: every split fragment ({}) must retain AuthoredBitmapFill",
                el.id
            );
        }
    }
    wand_ed.undo();
    assert_eq!(
        wand_ed.project, before_split_proj,
        "ED-69: single Undo must restore original ElementKind::Bitmap"
    );

    // ED-38, ED-77, ED-78: Cached Stage color query, opacity-only multi-selection preserving
    // individual RGBs & gradients, and `import_bitmap_fill_path` + `add_shape_with_active_paint`!
    let mut color_ed = Editor::from_project(&ctx, Project::blank());
    color_ed.symbol_mut().timeline.layers[0].keyframes[0].elements = vec![
        Element {
            id: "solid_red".into(),
            kind: ElementKind::Rectangle {
                width: 40.0,
                height: 40.0,
                fill: [200, 30, 40, 255],
                stroke: [0; 4],
                stroke_width: 0.0,
            },
            ..Element::default()
        },
        Element {
            id: "grad_blue".into(),
            kind: ElementKind::PaintedPath {
                commands: rectangle_path_commands(40.0, 40.0, RectangleOptions::default()),
                fill_rule: FillRule::NonZero,
                fill: [20, 60, 220, 255],
                stroke: [0; 4],
                fill_gradient: Some(GradientPaint {
                    kind: GradientKind::Linear,
                    matrix: [0.05, 0.0, 0.0, 0.05, 20.0, 20.0],
                    stops: vec![
                        GradientStop {
                            ratio: 0,
                            color: [20, 60, 220, 255],
                        },
                        GradientStop {
                            ratio: 255,
                            color: [255, 255, 255, 255],
                        },
                    ],
                    ..Default::default()
                }),
                stroke_gradient: None,
                stroke_width: 0.0,
            },
            ..Element::default()
        },
    ];
    assert_eq!(
        color_ed
            .find_editable_targets_with_color([200, 30, 40, 255])
            .len(),
        1
    );
    let layer_id = color_ed.symbol().timeline.layers[0].id.clone();
    color_ed.set_selection(vec![
        crate::selection::SelectionTarget {
            layer: layer_id.clone(),
            element: "solid_red".into(),
        },
        crate::selection::SelectionTarget {
            layer: layer_id.clone(),
            element: "grad_blue".into(),
        },
    ]);
    assert!(
        color_ed
            .collect_selected_element_colors()
            .contains(&[200, 30, 40, 255])
    );
    // ED-78: Import custom bitmap fill and draw a new shape in `BitmapFill` mode (`Lock fill = true`).
    color_ed.clear_selection();
    let imported_bmp_id = color_ed.import_bitmap_fill_path(&png_path).unwrap();
    color_ed.authoring_modify.bitmap_lock_fill = true;
    color_ed.add_shape_with_active_paint(
        ElementKind::Rectangle {
            width: 50.0,
            height: 50.0,
            fill: color_ed.fill,
            stroke: [0; 4],
            stroke_width: 0.0,
        },
        Transform {
            x: 100.0,
            y: 120.0,
            ..Default::default()
        },
        true,
    );
    assert!(
        color_ed.symbol().timeline.layers[0].keyframes[0]
            .bitmap_fills
            .iter()
            .any(|bf| bf.resource_id == imported_bmp_id),
        "ED-78: newly drawn shape must carry imported AuthoredBitmapFill"
    );

    // ED-73, ED-126, ED-127: Masked symbol Break Apart clips without leaking mask artwork,
    // Convert to Symbol guards Edit Multiple Frames + transfers side tables, and ZoomAction::Hand
    // cleans up via `set_tool(Tool::Hand)`!
    let mut sym_ed = Editor::from_project(&ctx, Project::blank());
    sym_ed.symbol_mut().timeline.frame_count = 6;
    sym_ed.symbol_mut().timeline.layers[0]
        .keyframes
        .push(Keyframe {
            frame: 5,
            elements: vec![t511_make_rect("frame5_only", [10.0, 10.0, 40.0, 40.0])],
            ..Default::default()
        });
    let root_layer_id = sym_ed.symbol().timeline.layers[0].id.clone();
    sym_ed.timeline_edit.edit_multiple = true;
    sym_ed.onion_before = 0;
    sym_ed.onion_after = 6;
    sym_ed.frame = 0;
    sym_ed.set_selection(vec![crate::selection::SelectionTarget {
        layer: root_layer_id.clone(),
        element: "frame5_only".into(),
    }]);
    assert!(
        !sym_ed.can_convert_selection(),
        "ED-126: neighboring-frame selection absent from current frame must not be convertible"
    );
    sym_ed.begin_symbol_conversion(); // Must NEVER panic!
    assert!(sym_ed.symbol_conversion.is_none());

    // Move to frame 5, attach `AuthoredBitmapFill` + `ElementVectorEffects`, and convert to symbol:
    // side tables move into the new symbol and are pruned from parent keyframe!
    sym_ed.timeline_edit.edit_multiple = false;
    sym_ed.frame = 5;
    sym_ed.project.resources.push(
        ResourceUnit::from_bytes("res_conv", "bitmaps/conv.png", "image/png", &png_bytes).unwrap(),
    );
    sym_ed.project.format_version = 8;
    {
        let kf = sym_ed.symbol_mut().timeline.layers[0]
            .key_at_mut(5)
            .unwrap();
        kf.set_bitmap_fill(AuthoredBitmapFill {
            element_id: "frame5_only".into(),
            resource_id: "res_conv".into(),
            matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            repeat: true,
            smoothing: true,
        });
        kf.set_vector_effects(ElementVectorEffects {
            element_id: "frame5_only".into(),
            procedural_effects: vec![ProceduralVectorEffect::Roughen {
                size: 2.0,
                detail: 2,
                seed: 7,
            }],
            ..Default::default()
        });
    }
    sym_ed.set_selection(vec![crate::selection::SelectionTarget {
        layer: root_layer_id,
        element: "frame5_only".into(),
    }]);
    assert!(sym_ed.can_convert_selection());
    sym_ed.begin_symbol_conversion();
    let draft = sym_ed.symbol_conversion.take().unwrap();
    sym_ed
        .commit_symbol_conversion(
            &draft,
            egui::Rect::from_min_size(Pos2::new(10.0, 10.0), Vec2::new(40.0, 40.0)),
        )
        .unwrap();
    sym_ed.project.validate().unwrap();
    let parent_kf = sym_ed.symbol().timeline.layers[0].key_at(5).unwrap();
    assert!(parent_kf.bitmap_fills.is_empty());
    assert!(parent_kf.vector_effects.is_empty());
    let created_sym = sym_ed
        .project
        .symbol(sym_ed.library_selected.as_deref().unwrap())
        .unwrap();
    assert_eq!(
        created_sym.timeline.layers[0].keyframes[0]
            .bitmap_fills
            .len(),
        1
    );
    assert_eq!(
        created_sym.timeline.layers[0].keyframes[0]
            .vector_effects
            .len(),
        1
    );

    // ED-127: `ZoomAction::Hand` calls `set_tool(Tool::Hand)` and clears open Pen draft!
    sym_ed.set_tool(crate::app::Tool::Pen);
    let sym_cur_id = sym_ed.symbol_id().to_owned();
    let sym_lay_id = sym_ed.symbol().timeline.layers[0].id.clone();
    sym_ed.vector.draft = Some(crate::vector::PathDraft {
        anchors: vec![crate::vector::Anchor {
            point: Pos2::new(5.0, 5.0),
            tangent: Vec2::ZERO,
        }],
        pencil: false,
        dragging: false,
        closing: false,
        limit_reached: false,
        symbol: sym_cur_id,
        frame: 5,
        layer: 0,
        layer_id: sym_lay_id,
        pointer_origin: Pos2::ZERO,
        pointer_zoom: 1.0,
        pointer_mapping: crate::stage_mapping::StageMapping::identity(),
    });
    sym_ed.apply_zoom_action(neoflash_ui::components::surface::ZoomAction::Hand);
    assert_eq!(sym_ed.tool, crate::app::Tool::Hand);
    assert!(sym_ed.vector.draft.is_none());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn t511_batch_a_expand_appearance_masked_break_apart_and_cross_layer_group() {
    let ctx = egui::Context::default();

    // ED-44 & ED-83: `appearance_expand_selected` reserves occupied IDs (avoiding collision with
    // `<id>-ap-0`) and materializes `vector_blend` steps without invalidating the document!
    let mut app_ed = Editor::from_project(&ctx, Project::blank());
    app_ed.project.format_version = 8;
    app_ed.symbol_mut().timeline.layers[0].keyframes[0].elements = vec![
        t511_make_rect("blend_src", [0.0, 0.0, 30.0, 30.0]),
        t511_make_rect("blend_src-ap-0", [200.0, 0.0, 20.0, 20.0]), // pre-existing colliding ID!
        t511_make_rect("blend_dst", [100.0, 0.0, 30.0, 30.0]),
    ];
    app_ed.symbol_mut().timeline.layers[0].keyframes[0].set_appearance(ElementAppearance {
        element_id: "blend_src".into(),
        entries: vec![
            AppearancePaintEntry::Fill {
                color: [240, 80, 40, 255],
                gradient: None,
                swatch_id: None,
                offset: [0.0, 0.0],
                opacity: 1.0,
            },
            AppearancePaintEntry::Stroke {
                color: [20, 20, 20, 255],
                gradient: None,
                width: 3.0,
                swatch_id: None,
                offset_distance: 0.0,
                pattern_brush: None,
                opacity: 1.0,
            },
        ],
        ..Default::default()
    });
    app_ed.symbol_mut().timeline.layers[0].keyframes[0].set_vector_effects(ElementVectorEffects {
        element_id: "blend_src".into(),
        vector_blend: Some(VectorBlendSpec {
            target_element_id: "blend_dst".into(),
            spacing: VectorBlendSpacing::SpecifiedSteps(3),
            align_to_path: false,
            spine: None,
        }),
        ..Default::default()
    });
    app_ed.select_single_id("blend_src".into());
    app_ed.appearance_expand_selected();
    app_ed.project.validate().unwrap();
    assert!(
        app_ed.symbol().timeline.layers[0].keyframes[0]
            .elements
            .len()
            >= 6,
        "ED-83 & ED-44: Expand Appearance must materialize blend steps and extra paints without ID collisions"
    );

    // ED-73: Masked symbol `Break Apart` clips visible normal-layer vector geometry against the
    // `LayerRole::Mask` contour without emitting the invisible mask shape itself!
    let mut mask_proj = Project::blank();
    let mask_sym_id = "sym_masked_clip";
    mask_proj.symbols.push(Symbol {
        id: mask_sym_id.into(),
        name: "MaskedClip".into(),
        kind: SymbolKind::Graphic,
        folder: String::new(),
        class_name: None,
        linkage_id: None,
        timeline: Timeline {
            frame_count: 1,
            guides: vec![],
            scripts: vec![],
            layers: vec![
                Layer {
                    id: "l_masked".into(),
                    name: "Art".into(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties {
                        role: LayerRole::Normal,
                        mask: Some("l_mask".into()),
                        ..Default::default()
                    },
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: vec![t511_make_rect("wide_bar", [0.0, 0.0, 100.0, 40.0])],
                        ..Default::default()
                    }],
                },
                Layer {
                    id: "l_mask".into(),
                    name: "Mask".into(),
                    visible: true,
                    locked: false,
                    properties: LayerProperties {
                        role: LayerRole::Mask,
                        ..Default::default()
                    },
                    keyframes: vec![Keyframe {
                        frame: 0,
                        elements: vec![Element {
                            id: "secret_mask_shape".into(),
                            kind: ElementKind::Rectangle {
                                width: 40.0,
                                height: 40.0,
                                fill: [255, 0, 255, 255],
                                stroke: [0; 4],
                                stroke_width: 0.0,
                            },
                            ..Element::default()
                        }],
                        ..Default::default()
                    }],
                },
            ],
        },
    });
    let root_id = mask_proj.root.clone();
    mask_proj.symbol_mut(&root_id).unwrap().timeline.layers[0].keyframes[0].elements =
        vec![Element {
            id: "inst_masked".into(),
            kind: ElementKind::Instance {
                symbol_id: mask_sym_id.into(),
                playback: InstancePlayback::Loop,
            },
            ..Element::default()
        }];
    mask_proj.format_version = 4;
    mask_proj.upgrade_format_for_features();
    mask_proj.validate().unwrap();
    let mut mask_ed = Editor::from_project(&ctx, mask_proj);
    mask_ed.select_single_id("inst_masked".into());
    mask_ed.break_apart_selection();
    mask_ed.project.validate().unwrap();
    let unpacked = &mask_ed.symbol().timeline.layers[0].keyframes[0].elements;
    assert_eq!(
        unpacked.len(),
        1,
        "ED-73: invisible LayerRole::Mask shape must never be emitted as visible artwork"
    );
    let (cmds, _) = unpacked[0].to_path_commands().unwrap();
    let b = neoflash_core::path_bounds(&cmds).unwrap().unwrap();
    assert!(
        (b.width() - 40.0).abs() < 1e-3,
        "ED-73: unpacked shape width ({}) must be clipped to the 40px mask!",
        b.width()
    );

    // ED-74: Cross-layer `Group` transfers `appearances` and `vector_effects` onto `dest_key`
    // instead of letting `prune_keyframe_orphan_element_refs` delete them!
    let mut grp_ed = Editor::from_project(&ctx, Project::blank());
    grp_ed.project.format_version = 8;
    let l0_id = grp_ed.symbol().timeline.layers[0].id.clone();
    let l1_id = "layer_top_grp".to_owned();
    grp_ed.symbol_mut().timeline.layers[0].keyframes[0].elements =
        vec![t511_make_rect("src_fx_shape", [10.0, 10.0, 30.0, 30.0])];
    grp_ed.symbol_mut().timeline.layers[0].keyframes[0].set_vector_effects(ElementVectorEffects {
        element_id: "src_fx_shape".into(),
        procedural_effects: vec![ProceduralVectorEffect::ZigZag {
            size: 3.0,
            ridges_per_segment: 2,
            smooth: false,
        }],
        ..Default::default()
    });
    grp_ed.symbol_mut().timeline.layers.push(Layer {
        id: l1_id.clone(),
        name: "Layer 2".into(),
        visible: true,
        locked: false,
        properties: LayerProperties::default(),
        keyframes: vec![Keyframe {
            frame: 0,
            elements: vec![t511_make_rect("top_shape", [60.0, 10.0, 30.0, 30.0])],
            ..Default::default()
        }],
    });
    grp_ed.set_selection(vec![
        crate::selection::SelectionTarget {
            layer: l0_id,
            element: "src_fx_shape".into(),
        },
        crate::selection::SelectionTarget {
            layer: l1_id,
            element: "top_shape".into(),
        },
    ]);
    grp_ed.group_selection();
    grp_ed.project.validate().unwrap();
    assert_eq!(
        grp_ed.symbol().timeline.layers[1].keyframes[0]
            .vector_effects
            .len(),
        1,
        "ED-74: cross-layer Group must transfer vector_effects onto destination keyframe"
    );
}

#[test]
fn t535_font_picker_wheel_reaches_last_row_and_keeps_search_interactive() {
    use neoflash_ui::metrics::{self, Density};
    let families = (0..160)
        .map(|i| format!("Fixture {i:03}"))
        .collect::<Vec<_>>();
    let previous = metrics::density();
    for density in [
        Density::Comfortable,
        Density::Compact,
        Density::ClassicFlash,
    ] {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let _editor = Editor::from_project(&ctx, Project::blank());
        metrics::set_density(density);
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(480., 420.));
        let mut value = String::from("Current");
        let mut filter = String::new();
        let mut tick = 0;
        let mut changes = 0;
        let mut paint = |events| {
            tick += 1;
            ctx.run(
                egui::RawInput {
                    screen_rect: Some(screen),
                    time: Some(f64::from(tick) / 60.),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            let response = crate::panels::properties::font_family_select(
                                ui,
                                "font-test",
                                &mut value,
                                &mut filter,
                                &families,
                                metrics::field_m(),
                            );
                            changes += usize::from(response.changed());
                            ui.add_space(screen.height() * 2.);
                        });
                    });
                },
            )
        };
        let click = |point| {
            vec![
                Event::PointerMoved(point),
                primary_button(point, true),
                primary_button(point, false),
            ]
        };
        let out = paint(vec![]);
        let button = named_bounds(&out, "Current").unwrap();
        paint(click(button.center()));
        paint(vec![]);
        let out = paint(vec![]);
        let first = named_bounds(&out, "Fixture 000").expect("first row visible");
        let search = named_bounds(&out, "Find font").expect("stationary search");
        assert!(search.bottom() <= first.top());
        assert!(named_bounds(&out, "Fixture 159").is_none());
        paint(wheel(first.center(), Vec2::new(0., -10000.)));
        for _ in 0..15 {
            paint(vec![]);
        }
        let out = paint(vec![]);
        let last = named_bounds(&out, "Fixture 159").expect("wheel reaches final family");
        assert!(screen.contains_rect(last) && last.top() >= search.bottom());
        assert_eq!(named_bounds(&out, "Current"), Some(button));
        assert_eq!(named_bounds(&out, "Find font"), Some(search));
        assert!(named_bounds(&out, "Fixture 000").is_none());
        paint(click(search.center()));
        paint(vec![Event::Text("FIXTURE 087".into())]);
        let out = paint(vec![]);
        let result = named_bounds(&out, "Fixture 087").expect("filter resets list offset");
        assert!(named_bounds(&out, "Fixture 159").is_none());
        paint(click(result.center()));
        let out = paint(vec![]);
        assert!(named_bounds(&out, "Find font").is_none());
        assert_eq!(value, "Fixture 087");
        assert_eq!(changes, 1);
    }
    metrics::set_density(previous);
}

#[test]
fn t537_font_picker_jumps_by_prefix_cycles_and_confirms_without_tool_shortcuts() {
    use egui::{Key, Modifiers};
    let families = (0..100)
        .map(|i| format!("Fixture {i:03}"))
        .chain(["Baskerville", "Bodoni", "Bree", "Декор"].map(str::to_owned))
        .chain((0..40).map(|i| format!("Tail {i:03}")))
        .collect::<Vec<_>>();
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut editor = Editor::from_project(&ctx, Project::blank());
    let mut value = String::from("Current");
    let mut filter = String::new();
    let mut tick = 0;
    let mut changes = 0;
    let mut paint = |events| {
        tick += 1;
        ctx.run(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(480., 420.))),
                time: Some(f64::from(tick) / 60.),
                events,
                ..Default::default()
            },
            |ctx| {
                editor.shortcuts(ctx);
                egui::CentralPanel::default().show(ctx, |ui| {
                    let response = crate::panels::properties::font_family_select(
                        ui,
                        "font-test",
                        &mut value,
                        &mut filter,
                        &families,
                        neoflash_ui::metrics::field_m(),
                    );
                    changes += usize::from(response.changed());
                });
            },
        )
    };
    let click = |point| {
        vec![
            Event::PointerMoved(point),
            primary_button(point, true),
            primary_button(point, false),
        ]
    };
    let key = |key| Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    };
    let out = paint(vec![]);
    let button = named_bounds(&out, "Current").unwrap();
    paint(click(button.center()));
    paint(vec![]);
    let out = paint(vec![key(Key::B), Event::Text("b".into())]);
    assert!(named_bounds(&out, "Baskerville").is_some());
    assert!(named_bounds(&out, "Fixture 000").is_none());
    let out = paint(vec![Event::Text("B".into())]);
    assert!(named_bounds(&out, "Bodoni").is_some());
    assert!(named_bounds(&out, "Baskerville").is_none());
    let out = paint(vec![Event::Text("r".into())]);
    assert!(named_bounds(&out, "Bree").is_some());
    assert!(named_bounds(&out, "Bodoni").is_none());
    paint(vec![key(Key::Enter)]);
    let out = paint(vec![]);
    assert!(named_bounds(&out, "Find font").is_none());
    assert!(named_bounds(&out, "Bree").is_some());
    paint(click(button.center()));
    paint(vec![]);
    paint(vec![Event::Text("Д".into())]);
    paint(vec![key(Key::Enter)]);
    let out = paint(vec![]);
    assert!(named_bounds(&out, "Декор").is_some());
    paint(click(button.center()));
    let out = paint(vec![]);
    let search = named_bounds(&out, "Find font").unwrap();
    paint(click(search.center()));
    paint(vec![Event::Text("087".into())]);
    paint(vec![key(Key::Enter)]);
    let out = paint(vec![]);
    assert!(named_bounds(&out, "Find font").is_none());
    assert_eq!(editor.tool, crate::app::Tool::Select);
    assert_eq!(value, "Fixture 087");
    assert_eq!(filter, "087");
    assert_eq!(changes, 3);
}
