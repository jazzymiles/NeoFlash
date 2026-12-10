//! NF2 stage cursors (spec ST-07). Stage subsystems propose a cursor in `Editor::stage_cursor`
//! during the frame; [`Editor::show_stage_cursor`] decides once, after all stage input and chrome.
//!
//! `neoflash_ui::cursors::show` paints the 24 pt NF2 glyph on the tooltip layer and hides the system
//! cursor, so it is used only while the pointer is over the canvas itself: not over rulers, floating
//! stage chrome, popovers, menus or dialogs (they own other layers), and not when stage code already
//! asked egui for a system cursor this frame (guides, dock grips). Cursors are the same in both
//! themes: black glyphs with a white outline.
use crate::app::{Editor, Tool};
use eframe::egui::{self, Rect};
use neoflash_ui::cursors::{self as nf, Cursor};

/// The authored Pen anchor is the upper nib tip in the NF2 glyph. The exported cursor metadata
/// still names the lower-left outline corner as the hotspot, which makes the point land well away
/// from the visible nib (especially on Retina displays). Keep the locked asset unchanged and
/// correct only the interactive hotspot at the editor boundary.
const PEN_NIB_HOTSPOT: [f32; 2] = [11.0, 3.0];

fn authored_hotspot(mut cursor: Cursor) -> Cursor {
    if matches!(
        cursor.name,
        "pen" | "pen-add" | "pen-remove" | "pen-close" | "pen-convert"
    ) {
        cursor.hotspot = PEN_NIB_HOTSPOT;
    }
    cursor
}

/// Idle cursor of a stage tool, before any hover target refines it.
pub(crate) fn tool_cursor(tool: Tool) -> Cursor {
    match tool {
        Tool::Select | Tool::Transform | Tool::Bone | Tool::Translate3D | Tool::Rotate3D => {
            nf::ARROW
        }
        Tool::Subselect | Tool::Bind => nf::SUBSELECT,
        Tool::Text => nf::TEXT_IBEAM,
        Tool::Pen => nf::PEN,
        Tool::Pencil => nf::PENCIL,
        Tool::Brush => nf::BRUSH,
        Tool::Bucket => nf::BUCKET,
        Tool::Ink => nf::INK_BOTTLE,
        Tool::Eyedropper => nf::EYEDROPPER,
        Tool::Eraser => nf::ERASER,
        Tool::Lasso => nf::LASSO,
        Tool::Hand => nf::HAND_OPEN,
        Tool::Zoom => nf::ZOOM_IN,
        Tool::Rectangle
        | Tool::Ellipse
        | Tool::PolyStar
        | Tool::Line
        | Tool::Gradient
        | Tool::Razor
        | Tool::Deco
        | Tool::SprayBrush
        | Tool::AssetWarp => nf::CROSSHAIR,
    }
}

/// Idle cursor respecting Preferences ▸ Drawing ▸ Precise cursors: drawing and paint tools show
/// `crosshair` instead of their tool glyph while selection, navigation and text cursors stay as-is.
pub(crate) fn tool_cursor_precise(tool: Tool, precise: bool) -> Cursor {
    if precise
        && matches!(
            tool,
            Tool::Pen
                | Tool::Pencil
                | Tool::Brush
                | Tool::Eraser
                | Tool::Bucket
                | Tool::Ink
                | Tool::Eyedropper
        )
    {
        nf::CROSSHAIR
    } else {
        tool_cursor(tool)
    }
}

/// Resize cursor for a handle at screen direction `dir` from the box centre (y grows downwards):
/// horizontal → `resize-h`, vertical → `resize-v`, NW/SE → `resize-d1`, NE/SW → `resize-d2`.
pub(crate) fn resize_cursor(dir: egui::Vec2) -> Cursor {
    let angle = dir.y.atan2(dir.x).to_degrees().rem_euclid(180.);
    match angle {
        a if !(22.5..157.5).contains(&a) => nf::RESIZE_H,
        a if a < 67.5 => nf::RESIZE_D1,
        a if a < 112.5 => nf::RESIZE_V,
        _ => nf::RESIZE_D2,
    }
}

impl Editor {
    /// Returns true if any visible detached floating panel window covers `pos` (in root viewport
    /// logical coordinates).
    pub(crate) fn pointer_over_floating_panel(&self, ctx: &egui::Context, pos: egui::Pos2) -> bool {
        if self.panels_hidden {
            return false;
        }
        let zoom = ctx.zoom_factor().max(0.1);
        let root_dscale = crate::detached::viewport_desktop_scale(ctx).max(0.1);
        // `self.detached.root_inner` is stored in desktop coordinates (`inner_rect * root_dscale`),
        // whereas `viewport().inner_rect` and `pos` are in egui zoomed points (`desktop / root_dscale`).
        let root_origin_desktop = self
            .detached
            .root_inner
            .map(|r| r.min)
            .or_else(|| ctx.input(|i| i.viewport().inner_rect.map(|r| r.min * root_dscale)))
            .unwrap_or(egui::Pos2::ZERO);
        let global_desktop_pt = root_origin_desktop + pos.to_vec2() * root_dscale;
        let collapsed_h_scaled = neoflash_ui::metrics::panel_tab() * zoom;
        for window in &self.workspace.floating {
            if !window
                .panels()
                .iter()
                .any(|p| self.workspace.is_panel_visible(*p))
            {
                continue;
            }
            let embedded_id = egui::Id::new(("floating-dock", window.id));
            if let Some(embedded_rect) = ctx.memory(|m| m.area_rect(embedded_id)) {
                if embedded_rect.contains(pos) {
                    return true;
                }
            } else if let Some(geom) = window.geometry {
                let win_native_scale = crate::detached::native_desktop_scale_for_viewport(
                    ctx,
                    crate::detached::viewport(window.id),
                )
                .max(0.25);
                let height_scaled = if self.workspace.collapsed_floating.contains(&window.id) {
                    collapsed_h_scaled
                } else {
                    geom.inner_size[1]
                };
                let rect = egui::Rect::from_min_size(
                    egui::pos2(geom.outer_position[0], geom.outer_position[1]),
                    egui::vec2(
                        geom.inner_size[0] * win_native_scale,
                        height_scaled * win_native_scale,
                    ),
                );
                if rect.contains(global_desktop_pt) {
                    return true;
                }
            }
        }
        false
    }

    /// Paint the frame's NF2 cursor over `canvas` (the stage's own layer `stage_layer`) and forget it.
    pub(crate) fn show_stage_cursor(
        &mut self,
        ctx: &egui::Context,
        canvas: Rect,
        stage_layer: egui::LayerId,
    ) {
        self.shown_stage_cursor = None;
        let Some(mut cursor) = self.stage_cursor.take() else {
            return;
        };
        if self.has_modal_dialog() {
            return;
        }
        #[cfg(not(test))]
        if !ctx.input(|i| i.focused) {
            return;
        }
        if !ctx.input(|i| i.pointer.any_down())
            && !crate::native_screens::root_window_owns_pointer()
        {
            return;
        }
        // Motion path key points sit above every tool's hover target.
        if self.timeline_motion.curve_drag.is_some() || self.timeline_motion.curve_hover.is_some() {
            cursor = nf::ARROW_RESHAPE_CURVE;
        } else if self.timeline_motion.drag.is_some() || self.timeline_shape_hints.drag.is_some() {
            cursor = nf::HAND_CLOSED;
        } else if self.timeline_motion.hover.is_some() || self.timeline_shape_hints.hover.is_some()
        {
            cursor = nf::HAND_OPEN;
        }
        cursor = authored_hotspot(cursor);
        let Some(pos) = ctx.pointer_hover_pos() else {
            return;
        };
        if self.pointer_over_floating_panel(ctx, pos) {
            return;
        }
        let over_canvas = canvas.contains(pos) && ctx.layer_id_at(pos) == Some(stage_layer);
        let system_requested = ctx.output(|o| o.cursor_icon) != egui::CursorIcon::Default;
        if over_canvas && !system_requested && nf::show(ctx, canvas, cursor) {
            self.shown_stage_cursor = Some(cursor);
        }
    }

    /// Reconcile the software Stage cursor at the end of `Editor::update`, after dialogs, pills,
    /// floating panels, and notifications have rendered. Ensures the OS cursor and NF2 software
    /// cursor are never both visible simultaneously.
    pub(crate) fn reconcile_stage_cursor_after_overlays(&mut self, ctx: &egui::Context) {
        if self.shown_stage_cursor.is_none() {
            return;
        }
        let cursor_layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("nf2-cursor"));
        let Some(pos) = ctx.pointer_hover_pos() else {
            ctx.graphics_mut(|g| *g.entry(cursor_layer) = Default::default());
            self.shown_stage_cursor = None;
            return;
        };
        let current_icon = ctx.output(|o| o.cursor_icon);
        let overlay_requested_system = !matches!(
            current_icon,
            egui::CursorIcon::None | egui::CursorIcon::Default
        );
        let top_layer_changed = ctx
            .layer_id_at(pos)
            .is_some_and(|layer| layer.order != egui::Order::Background && layer != cursor_layer);
        let root_lost_pointer = !ctx.input(|i| i.pointer.any_down())
            && !crate::native_screens::root_window_owns_pointer();
        if self.has_modal_dialog()
            || root_lost_pointer
            || self.pointer_over_floating_panel(ctx, pos)
            || overlay_requested_system
            || top_layer_changed
        {
            ctx.graphics_mut(|g| *g.entry(cursor_layer) = Default::default());
            self.shown_stage_cursor = None;
            if current_icon == egui::CursorIcon::None {
                ctx.set_cursor_icon(egui::CursorIcon::Default);
            }
        } else {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_a_designed_cursor() {
        use Tool::*;
        for tool in [
            Select,
            Transform,
            Rectangle,
            Ellipse,
            PolyStar,
            Text,
            Pen,
            Pencil,
            Subselect,
            Line,
            Brush,
            Bucket,
            Ink,
            Eyedropper,
            Eraser,
            Lasso,
            Hand,
            Zoom,
            Gradient,
            Razor,
            Deco,
            SprayBrush,
            Bone,
            Bind,
            AssetWarp,
            Translate3D,
            Rotate3D,
        ] {
            let cursor = tool_cursor(tool);
            assert!(nf::ALL.contains(&cursor), "{}", cursor.name);
        }
    }

    #[test]
    fn resize_cursor_follows_the_handle_direction() {
        let cases = [
            (egui::vec2(1., 0.), "resize-h"),
            (egui::vec2(-1., 0.), "resize-h"),
            (egui::vec2(0., -1.), "resize-v"),
            (egui::vec2(1., 1.), "resize-d1"),
            (egui::vec2(-1., -1.), "resize-d1"),
            (egui::vec2(1., -1.), "resize-d2"),
            (egui::vec2(-1., 1.), "resize-d2"),
        ];
        for (dir, name) in cases {
            assert_eq!(resize_cursor(dir).name, name, "{dir:?}");
        }
    }

    #[test]
    fn precise_cursors_replace_drawing_and_paint_glyphs_with_crosshair() {
        use Tool::*;
        for tool in [Pen, Pencil, Brush, Eraser, Bucket, Ink, Eyedropper] {
            assert_ne!(tool_cursor_precise(tool, false), nf::CROSSHAIR);
            assert_eq!(tool_cursor_precise(tool, true), nf::CROSSHAIR);
        }
        for tool in [
            Select, Transform, Subselect, Text, Lasso, Hand, Zoom, Rectangle, Ellipse, PolyStar,
            Line, Gradient,
        ] {
            assert_eq!(tool_cursor_precise(tool, true), tool_cursor(tool));
        }
    }

    #[test]
    fn pen_family_hotspot_is_the_visible_nib_tip() {
        for cursor in [
            nf::PEN,
            nf::PEN_ADD,
            nf::PEN_REMOVE,
            nf::PEN_CLOSE,
            nf::PEN_CONVERT,
        ] {
            let corrected = authored_hotspot(cursor);
            assert_eq!(corrected.hotspot, PEN_NIB_HOTSPOT, "{}", cursor.name);
            assert_eq!(corrected.svg, cursor.svg);
        }
        assert_eq!(authored_hotspot(nf::PENCIL), nf::PENCIL);
        assert_eq!(authored_hotspot(nf::CROSSHAIR), nf::CROSSHAIR);
    }

    #[test]
    fn reconcile_stage_cursor_clears_nf2_cursor_layer_when_overlay_or_floating_panel_active() {
        let ctx = egui::Context::default();
        let mut editor = Editor::from_project(&ctx, neoflash_core::Project::blank());
        let canvas = egui::Rect::from_min_size(egui::pos2(50.0, 50.0), egui::vec2(400.0, 300.0));
        let ptr = egui::pos2(120.0, 120.0);

        let out = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events: vec![egui::Event::PointerMoved(ptr)],
                ..Default::default()
            },
            |ctx| {
                let stage_layer = egui::LayerId::background();
                editor.stage_cursor = Some(nf::HAND_OPEN);
                editor.show_stage_cursor(ctx, canvas, stage_layer);
                assert!(editor.shown_stage_cursor.is_some());
                // Simulate a modal/overlay opening after stage_cursor painted onto `nf2-cursor`.
                editor.show_about = true;
                editor.reconcile_stage_cursor_after_overlays(ctx);
                assert!(editor.shown_stage_cursor.is_none());
            },
        );
        assert_eq!(out.platform_output.cursor_icon, egui::CursorIcon::Default);
    }

    #[test]
    fn t507_pointer_over_floating_panel_respects_zoom_collapsed_height_and_exact_edges() {
        use crate::workspace::{PanelId, WindowGeometry};

        let ctx = egui::Context::default();
        let mut editor = Editor::from_project(&ctx, neoflash_core::Project::blank());
        ctx.set_zoom_factor(1.5);
        let _ = ctx.run(egui::RawInput::default(), |_| {});
        assert!((ctx.zoom_factor() - 1.5).abs() < 1e-4);
        // `root_inner` is stored in OS logical points (`inner_rect * zoom`): root at `(150, 90)` OS pt.
        editor.detached.root_inner = Some(egui::Rect::from_min_size(
            egui::pos2(150.0, 90.0),
            egui::vec2(1440.0, 900.0),
        ));
        editor.workspace.float_panel(
            PanelId::Tools,
            Some(WindowGeometry {
                outer_position: [180.0, 120.0],
                inner_size: [64.0, 420.0],
            }),
        );
        editor.workspace.panels.tools = true;
        let geom = editor.workspace.floating[0]
            .geometry
            .expect("sanitized geometry");
        let right_edge_os = geom.outer_position[0] + geom.inner_size[0];
        let just_outside_egui_x = (right_edge_os + 1.5 - 150.0) / 1.5;

        // Inside floating Tools at OS `(195, 135)` -> egui zoomed `((195-150)/1.5, (135-90)/1.5) = (30, 30)`:
        assert!(editor.pointer_over_floating_panel(&ctx, egui::pos2(30.0, 30.0)));
        // 1.5 OS pt outside floating Tools right edge: Stage canvas right next to floating Tools
        // must keep its NF2 tool cursor (`false`).
        assert!(!editor.pointer_over_floating_panel(&ctx, egui::pos2(just_outside_egui_x, 30.0)));

        // Collapse floating Tools: area below header (`OS y = 240` -> egui `y = 100`) must NOT block Stage cursor!
        editor.workspace.collapsed_floating.insert(PanelId::Tools);
        assert!(editor.pointer_over_floating_panel(&ctx, egui::pos2(30.0, 25.0)));
        assert!(!editor.pointer_over_floating_panel(&ctx, egui::pos2(30.0, 100.0)));
    }

    #[test]
    fn t513_embedded_floating_panel_uses_live_area_rect_instead_of_stale_outer_geometry() {
        use crate::workspace::{PanelId, PanelPlacement, WindowGeometry};

        let ctx = egui::Context::default();
        ctx.set_embed_viewports(true);
        let mut editor = Editor::from_project(&ctx, neoflash_core::Project::blank());
        editor.show_panel(PanelId::Color);
        editor.set_panel_placement(&ctx, PanelId::Color, PanelPlacement::Detached);
        editor.workspace.remember_floating_geometry(
            PanelId::Color,
            WindowGeometry {
                outer_position: [900.0, 140.0],
                inner_size: [260.0, 280.0],
            },
        );
        let embedded_id = egui::Id::new(("floating-dock", PanelId::Color));
        // Move embedded window away from initial `(900, 140)` to `(120, 160)`:
        ctx.data_mut(|d| d.insert_temp(embedded_id.with("position"), egui::pos2(120.0, 160.0)));
        for step in 1..=3 {
            let _ = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1440.0, 900.0),
                    )),
                    time: Some(f64::from(step) * 0.1),
                    ..Default::default()
                },
                |ctx| {
                    editor.dock_grid(ctx);
                    editor.detached_panels(ctx);
                },
            );
        }
        let live_rect = ctx
            .memory(|m| m.area_rect(embedded_id))
            .expect("embedded Color rect");
        assert!(editor.pointer_over_floating_panel(&ctx, live_rect.center()));
        assert!(
            !editor.pointer_over_floating_panel(&ctx, egui::pos2(950.0, 200.0)),
            "old outer_position (900, 140) must not create a phantom Stage cursor dead-zone"
        );
    }

    #[test]
    fn t525_pointer_gone_on_root_when_entering_floating_actions_clears_nf2_stage_cursor() {
        use crate::workspace::{PanelId, WindowGeometry};

        let ctx = egui::Context::default();
        let mut editor = Editor::from_project(&ctx, neoflash_core::Project::blank());
        editor.detached.root_inner = Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(1920.0, 1080.0),
        ));
        editor.workspace.float_panel(
            PanelId::Actions,
            Some(WindowGeometry {
                outer_position: [950.0, 240.0],
                inner_size: [680.0, 620.0],
            }),
        );
        editor.workspace.panels.actions = true;
        let canvas = egui::Rect::from_min_size(egui::pos2(42.0, 64.0), egui::vec2(1400.0, 760.0));
        let cursor_layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::new("nf2-cursor"));

        // Frame 1: pointer is over the Stage canvas -> NF2 Stage cursor is painted and OS cursor hidden.
        let out1 = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 1080.0),
                )),
                focused: true,
                events: vec![egui::Event::PointerMoved(egui::pos2(225.0, 380.0))],
                ..Default::default()
            },
            |ctx| {
                editor.stage_cursor = Some(nf::ARROW);
                editor.show_stage_cursor(ctx, canvas, egui::LayerId::background());
                editor.reconcile_stage_cursor_after_overlays(ctx);
                assert_eq!(editor.shown_stage_cursor, Some(nf::ARROW));
            },
        );
        assert_eq!(out1.platform_output.cursor_icon, egui::CursorIcon::None);

        // Frame 2: pointer crosses onto floating `Actions` at `(1175, 620)` ->
        // even if `ROOT` sees `(1175, 620)`, `pointer_over_floating_panel` blocks `nf2-cursor`;
        // and when macOS routing emits `PointerGone` (`CursorLeft`) to `ROOT`, `shown_stage_cursor`
        // is `None`, `nf2-cursor` layer is empty, and `ROOT` requests `CursorIcon::Default`.
        assert!(editor.pointer_over_floating_panel(&ctx, egui::pos2(1175.0, 620.0)));
        let out2 = ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1920.0, 1080.0),
                )),
                focused: true,
                events: vec![egui::Event::PointerGone],
                ..Default::default()
            },
            |ctx| {
                editor.stage_cursor = Some(nf::ARROW);
                editor.show_stage_cursor(ctx, canvas, egui::LayerId::background());
                editor.reconcile_stage_cursor_after_overlays(ctx);
                assert!(editor.shown_stage_cursor.is_none());
                let has_cursor_shapes =
                    ctx.graphics(|g| g.get(cursor_layer).is_some_and(|list| !list.is_empty()));
                assert!(
                    !has_cursor_shapes,
                    "nf2-cursor layer must be completely empty after PointerGone"
                );
            },
        );
        assert_eq!(out2.platform_output.cursor_icon, egui::CursorIcon::Default);
    }
}
