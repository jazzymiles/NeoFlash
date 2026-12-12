//! NF2 window chrome around the dock grid (§4 of the design reference):
//! top bar title / actions, status bar, the stage's floating breadcrumb, size badge and zoom control,
//! and the `NEOFLASH_SCREENSHOT` capture used to compare the native UI with the Figma exports.
//! Everything here is built from `neoflash_ui` components; no colours or sizes are defined locally.
use crate::app::{Editor, Tool};
use crate::theme::DesignUi as _;
use eframe::egui::{self, Rect, Vec2};
use neoflash_ui::components::{self as nf, surface::ZoomAction};
use neoflash_ui::icons::i16;
use neoflash_ui::palette;
use neoflash_ui::tokens::space;

impl Editor {
    /// Right side of the top bar: workspace select, Test Movie (secondary), Publish (primary).
    pub(crate) fn top_bar_actions(&mut self, ui: &mut egui::Ui) {
        use crate::commands::CommandId;
        let ctx = ui.ctx().clone();
        let publish_sc = self.tooltip_sc(CommandId::FilePublish);
        let test_sc = self.tooltip_sc(CommandId::ControlTestMovie);
        let can_export_movie = self.has_document() && !self.is_standalone_script_session();
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = space::s2();
            let mut publish = nf::Button::primary("Publish").icon(i16::UPLOAD);
            if let Some(sc) = publish_sc.as_deref() {
                publish = publish.shortcut(sc);
            }
            if ui
                .add_enabled_ui_semantic(can_export_movie, |ui| ui.add(publish))
                .inner
                .clicked()
            {
                self.export(false);
            }
            let mut test = nf::Button::new("Test Movie").icon(i16::PLAY);
            if let Some(sc) = test_sc.as_deref() {
                test = test.shortcut(sc);
            }
            if ui
                .add_enabled_ui_semantic(can_export_movie, |ui| ui.add(test))
                .inner
                .clicked()
            {
                self.export(true);
            }
            // Publish and Test Movie are placed first from the right edge, so they keep their
            // place when the workspace select (one fixed `width/field-m` slot) does not fit.
            let slot = neoflash_ui::metrics::field_m();
            if !self.is_standalone_script_session() && ui.available_width() >= slot {
                let label = self.workspace.active_workspace_label().to_owned();
                nf::Select::new("workspace", &label)
                    .width(slot)
                    .show(ui, |ui| {
                        self.workspace_menu(ui, &ctx);
                    });
            }
        });
    }

    /// Workspace templates + reset; shared by the top-bar select and Window ▸ Workspace.
    pub(crate) fn workspace_menu(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.named_workspace_menu(ui, ctx);
    }

    /// NF2 status bar (24 pt): state, document summary, shortcut chips.
    pub(crate) fn status_bar(&mut self, ctx: &egui::Context) {
        let p = palette(ctx);
        let standalone_as = self.is_standalone_script_session();
        let summary = if standalone_as {
            let lang = self
                .standalone_script_language()
                .unwrap_or(neoflash_core::ScriptLanguage::ActionScript2);
            let lines = self
                .standalone_script_source()
                .map_or(1, |src| src.bytes().filter(|&b| b == b'\n').count() + 1);
            let line_word = if lines == 1 { "line" } else { "lines" };
            format!("{} · {lines} {line_word} · UTF-8", lang.display_label())
        } else if self.has_document() {
            let frames = self.symbol().timeline.frame_count.max(1);
            format!(
                "Stage {} × {} · {} fps · {} frames",
                self.project.width, self.project.height, self.project.fps, frames
            )
        } else {
            String::new()
        };
        // The initial status embeds the shortcut hints; the bar shows them as chips instead.
        let message = self
            .status
            .split(" · F5")
            .next()
            .unwrap_or(&self.status)
            .to_owned();
        let lower = message.to_ascii_lowercase();
        let ok =
            !lower.contains("error") && !lower.contains("fail") && !lower.contains("unavailable");
        let raw_hints = if standalone_as {
            vec![
                (self.sc(crate::commands::CommandId::FileSave), "save"),
                (
                    self.sc(crate::commands::CommandId::EditFindAndReplace),
                    "find",
                ),
            ]
        } else {
            vec![
                (self.sc(crate::commands::CommandId::InsertFrame), "frame"),
                (
                    self.sc(crate::commands::CommandId::InsertKeyframe),
                    "keyframe",
                ),
                (
                    self.sc(crate::commands::CommandId::InsertBlankKeyframe),
                    "blank keyframe",
                ),
                (
                    self.sc(crate::commands::CommandId::ControlTestMovie),
                    "Test Movie",
                ),
            ]
        };
        egui::TopBottomPanel::bottom("status-bar")
            .exact_height(neoflash_ui::metrics::status_bar())
            .show_separator_line(false)
            .frame(egui::Frame::new().fill(p.bg_app))
            .show(ctx, |ui| {
                // Shortcut chips need the message, the summary and four chips side by side:
                // six `width/field-m` slots.
                let hints_from = 6.0 * neoflash_ui::metrics::field_m();
                let hints: Vec<(&str, &str)> = if ui.available_width() > hints_from {
                    raw_hints
                        .iter()
                        .filter(|(k, _)| !k.is_empty())
                        .map(|(k, label)| (k.as_str(), *label))
                        .collect()
                } else {
                    Vec::new()
                };
                nf::surface::status_bar(ui, ok, &message, &summary, &hints);
            });
    }

    /// Breadcrumb Scene ▸ symbol ▸ nested symbol, onion badge and path drafting actions (floating
    /// over the Stage, or inside the edit bar when the Stage toolbar is docked; R-053).
    pub(crate) fn stage_breadcrumb_row(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.x = 0.;
        let path: Vec<String> = self.edit_path().map(str::to_owned).collect();
        let visible_indices: Vec<usize> = if path.len() > 4 {
            vec![0, path.len() - 2, path.len() - 1]
        } else {
            (0..path.len()).collect()
        };
        for (slot, &index) in visible_indices.iter().enumerate() {
            if slot > 0 {
                nf::breadcrumb_separator(ui);
            }
            if path.len() > 4 && slot == 1 {
                let overflow = nf::breadcrumb_overflow(ui);
                nf::popup_below(&overflow, neoflash_ui::metrics::menu_width(), |ui| {
                    for (hidden, hidden_id) in path.iter().enumerate().take(path.len() - 2).skip(1)
                    {
                        let hidden_name = self
                            .project
                            .symbol(hidden_id)
                            .map(|s| s.name.clone())
                            .unwrap_or_default();
                        if ui.add(nf::MenuItem::new(&hidden_name)).clicked() {
                            self.leave_to_level(hidden);
                            ui.close();
                        }
                    }
                });
                nf::breadcrumb_separator(ui);
            }
            let id = &path[index];
            let symbol = self.project.symbol(id);
            let name = symbol.map(|s| s.name.clone()).unwrap_or_default();
            let kind = match symbol.map(|s| s.kind) {
                _ if index == 0 => nf::BreadcrumbType::Scene,
                Some(neoflash_core::SymbolKind::Graphic) => nf::BreadcrumbType::Graphic,
                Some(neoflash_core::SymbolKind::Button) => nf::BreadcrumbType::Button,
                _ => nf::BreadcrumbType::MovieClip,
            };
            let current = index + 1 == path.len();
            // §5.5: the current item's ▾ opens the Symbols & scenes popover.
            let item = ui.add(nf::BreadcrumbItem {
                label: &name,
                kind,
                current,
                menu: current,
            });
            if item.clicked() {
                if current {
                    self.toggle_symbols_popover(ui.ctx(), Some(item.rect));
                } else {
                    self.close_symbols_popover(ui.ctx());
                    self.leave_to_level(index);
                }
            }
        }
        if self.onion {
            ui.add_space(space::s2());
            let badge = ui.add(nf::Badge::new("Onion skin", nf::BadgeType::Accent));
            nf::tooltip(
                badge,
                "Tinted outlines or shapes show neighbouring frames. They are not content of the current frame; turn off Onion Skin to see this frame alone",
                None,
            );
        }
        if self.vector.draft.is_some() {
            ui.add_space(space::s2());
            ui.spacing_mut().item_spacing.x = space::s1();
            let finish = ui.add(nf::Button::primary("Finish").shortcut("Esc"));
            if nf::tooltip(
                finish,
                "Finish the open path. Click the first anchor to close it",
                None,
            )
            .clicked()
            {
                self.finish_path(false);
            }
            if ui.add(nf::Button::new("Close path")).clicked() {
                self.finish_path(true);
            }
            if ui.add(nf::Button::ghost("Discard")).clicked() {
                self.vector.draft = None;
            }
        }
    }

    /// Fit keeps the document centred without encoding an automatic offset as a manual pan.
    pub(crate) fn stage_fit_size(&self, canvas: Vec2) -> Vec2 {
        use neoflash_ui::metrics as m;
        let mut margin = Vec2::splat(m::STAGE_FIT_MARGIN);
        if self.workspace.stage_toolbar != crate::workspace::StageToolbarMode::EditBar {
            let ruler = if self.stage_view.prefs.rulers {
                nf::canvas::RULER
            } else {
                0.
            };
            let top =
                ruler + space::s3() + m::control() + 2. * f32::from(m::STAGE_BREADCRUMB_PADDING);
            let bottom = space::s4() + m::zoom_control();
            margin.y = margin.y.max(top.max(bottom) + space::s1());
        }
        (canvas - margin * 2.).max(Vec2::splat(1.))
    }

    /// Stage chrome (R-053): breadcrumb + drafting actions, stage size badge and the Stage toolbar
    /// (zoom, fit, rulers / guides / grid / snap, view settings) in its Floating, Collapsed or Edit bar
    /// state. In the Edit bar state everything sits in the bar above the canvas (see [`Self::stage_edit_bar`]).
    pub(crate) fn stage_chrome(&mut self, ui: &mut egui::Ui, canvas: Rect) {
        use crate::workspace::StageToolbarMode as Mode;
        let ctx = ui.ctx().clone();
        let mode = self.workspace.stage_toolbar;
        if mode == Mode::EditBar {
            self.symbols_popover(&ctx, canvas);
            self.beta_feedback_stage_chip(&ctx, canvas);
            self.view_settings_popover(&ctx, canvas);
            return;
        }
        // Floating chrome starts below / right of the rulers when they are shown.
        let ruler = if self.stage_view.prefs.rulers {
            neoflash_ui::components::canvas::RULER
        } else {
            0.
        };
        egui::Area::new(egui::Id::new("stage-breadcrumb"))
            .order(egui::Order::Middle)
            .fixed_pos(canvas.min + Vec2::splat(space::s3() + ruler))
            .constrain_to(canvas)
            .show(&ctx, |ui| {
                nf::Surface::Floating
                    .frame(&ctx)
                    .corner_radius(neoflash_ui::tokens::radius::lg())
                    .inner_margin(egui::Margin::same(
                        neoflash_ui::metrics::STAGE_BREADCRUMB_PADDING,
                    ))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| self.stage_breadcrumb_row(ui));
                    });
            });
        self.symbols_popover(&ctx, canvas);
        // Stage size badge.
        egui::Area::new(egui::Id::new("stage-size-badge"))
            .order(egui::Order::Middle)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(canvas.right_top() + Vec2::new(-space::s3(), space::s3() + ruler))
            .interactable(false)
            .show(&ctx, |ui| {
                let label = format!("{} × {}", self.project.width, self.project.height);
                ui.add(nf::Badge::new(&label, nf::BadgeType::Neutral));
            });
        if canvas.width() < 420. || canvas.height() < 160. {
            self.stage_view.settings_button = None;
            self.beta_feedback_stage_chip(&ctx, canvas);
            self.view_settings_popover(&ctx, canvas);
            return;
        }
        // While a drawing / transform / marquee drag that started on the canvas is in progress the
        // floating toolbar steps aside, so it never covers the artwork being edited.
        let toolbar_rect_id = egui::Id::new("stage-toolbar-rect");
        let last_rect: Option<Rect> = ctx.data(|d| d.get_temp(toolbar_rect_id));
        let last_chip_rect: Option<Rect> =
            ctx.data(|d| d.get_temp(crate::panels::beta_feedback::chip_rect_temp_id()));
        let gesture = ctx.input(|i| {
            i.pointer.primary_down()
                && i.pointer.is_decidedly_dragging()
                && i.pointer.press_origin().is_some_and(|p| {
                    canvas.contains(p)
                        && last_rect.is_none_or(|r| !r.contains(p))
                        && last_chip_rect.is_none_or(|r| !r.contains(p))
                })
        });
        if gesture {
            self.stage_view.settings_button = None;
            self.beta_feedback_stage_chip(&ctx, canvas);
            self.view_settings_popover(&ctx, canvas);
            return;
        }
        let control = self.zoom_control();
        let id = egui::Id::new("stage-zoom-control");
        let corner = canvas.right_bottom() - Vec2::splat(space::s4());
        let (action, settings, area) = match mode {
            Mode::Collapsed => {
                // Context expansion: the other controls slide out to the left of the pill while the
                // pointer is over it (or a popover it opened is shown) and go away 1 s after the
                // pointer leaves. The pill itself (‹ and the percentage) never moves.
                let linger_id = egui::Id::new("stage-toolbar-linger");
                let now = ctx.input(|i| i.time);
                let until: f64 = ctx.data(|d| d.get_temp(linger_id)).unwrap_or(0.);
                let expanded = now < until || self.stage_view.settings_open;
                let nf::surface::ZoomPillResponse {
                    action,
                    settings,
                    expand,
                    area,
                } = control.show_pill(&ctx, id, corner, expanded);
                if expand || area.contains_pointer() || self.stage_view.settings_open {
                    ctx.data_mut(|d| d.insert_temp(linger_id, now + 1.0));
                    if !expanded {
                        ctx.request_repaint();
                    }
                }
                if expanded {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                }
                (action, settings, area)
            }
            _ => {
                let ((action, settings), area) = control.show_floating(
                    &ctx,
                    id,
                    canvas.center_bottom() - Vec2::new(0., space::s4()),
                    egui::Align2::CENTER_BOTTOM,
                );
                (action, settings, area)
            }
        };
        ctx.data_mut(|d| d.insert_temp(toolbar_rect_id, area.rect));
        self.stage_toolbar_menu(&area);
        self.stage_view.settings_button = settings.map(|r| r.rect);
        self.apply_zoom_action(action);
        self.beta_feedback_stage_chip(&ctx, canvas);
        self.view_settings_popover(&ctx, canvas);
    }

    /// Stage edit bar (R-053, Edit bar state): the classic Flash bar above the canvas with the
    /// breadcrumb on the left and the stage size, zoom and view toggles on the right.
    pub(crate) fn stage_edit_bar(&mut self, ui: &mut egui::Ui, bar: Rect) {
        let p = palette(ui.ctx());
        ui.painter().rect_filled(bar, 0.0, p.bg_panel);
        ui.painter().hline(
            bar.x_range(),
            bar.bottom() - 0.5,
            egui::Stroke::new(1.0_f32, p.border_subtle),
        );
        let background = ui.interact(bar, egui::Id::new("stage-edit-bar"), egui::Sense::click());
        self.stage_toolbar_menu(&background);
        let control = self.zoom_control();
        let inner = bar.shrink2(Vec2::new(space::s2(), 0.));
        // The right group is anchored to the bar's right edge and sized from metrics, never from a
        // previous frame's measurement; the breadcrumb gets what is left of it.
        let mut right = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("stage-edit-bar-right")
                .max_rect(inner)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        right.spacing_mut().item_spacing.x = 0.;
        let (zoom_rect, _) = right.allocate_exact_size(
            Vec2::new(stage_toolbar_row_width(), neoflash_ui::metrics::control()),
            egui::Sense::hover(),
        );
        let mut zoom = right.new_child(
            egui::UiBuilder::new()
                .id_salt("stage-edit-bar-zoom")
                .max_rect(zoom_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        let outcome = control.contents(&mut zoom);
        right.add_space(space::s2());
        let label = format!("{} × {}", self.project.width, self.project.height);
        let badge = right.add(nf::Badge::new(&label, nf::BadgeType::Neutral));
        let crumbs = Rect::from_min_max(
            inner.min,
            egui::pos2(
                (badge.rect.left() - space::s2()).max(inner.left()),
                inner.bottom(),
            ),
        );
        let mut left = ui.new_child(
            egui::UiBuilder::new()
                .id_salt("stage-edit-bar-breadcrumb")
                .max_rect(crumbs)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        left.set_clip_rect(ui.clip_rect().intersect(crumbs));
        self.stage_breadcrumb_row(&mut left);
        self.stage_view.settings_button = outcome.1.map(|r| r.rect);
        self.apply_zoom_action(outcome.0);
    }

    fn zoom_control(&self) -> nf::ZoomControl {
        let v = &self.stage_view.prefs;
        nf::ZoomControl {
            zoom: self.zoom,
            hand: self.tool == Tool::Hand,
            rulers: Some(v.rulers),
            guides: Some(v.guides_show),
            grid: Some(v.grid_show),
            snap: Some(v.guides_snap),
        }
    }

    pub(crate) fn apply_zoom_action(&mut self, action: ZoomAction) {
        match action {
            ZoomAction::Hand => self.set_tool(Tool::Hand),
            ZoomAction::ZoomIn => self.zoom_in(),
            ZoomAction::ZoomOut => self.zoom_out(),
            ZoomAction::ZoomReset => self.zoom_actual(),
            ZoomAction::Fit => self.fit_stage(),
            ZoomAction::Rulers => self.toggle_rulers(),
            ZoomAction::Guides => self.toggle_guides(),
            ZoomAction::Grid => self.toggle_grid(),
            ZoomAction::Snap => self.toggle_guide_snap(),
            ZoomAction::ViewSettings => {
                self.stage_view.settings_open = !self.stage_view.settings_open;
            }
            ZoomAction::None => {}
        }
    }

    /// Right-click menu of the Stage toolbar (and the edit bar): switch its state (R-053).
    fn stage_toolbar_menu(&mut self, response: &egui::Response) {
        nf::context_menu(response, |ui| {
            nf::menu_section(ui, "Stage toolbar");
            for mode in crate::workspace::StageToolbarMode::ALL {
                let current = self.workspace.stage_toolbar == mode;
                if ui
                    .add(nf::MenuItem::new(mode.label()).checked(current))
                    .clicked()
                {
                    self.workspace.stage_toolbar = mode;
                    ui.close();
                }
            }
        });
    }

    pub(crate) fn mark_manual_stage_view(&mut self) {
        self.stage_view.auto_fit = false;
        self.stage_view.fitted_zoom = None;
    }

    pub(crate) fn zoom_in(&mut self) {
        self.finish_edits();
        self.zoom = (self.zoom * 1.25).min(4.);
        self.mark_manual_stage_view();
    }
    pub(crate) fn zoom_out(&mut self) {
        self.finish_edits();
        self.zoom = (self.zoom / 1.25).max(crate::stage::MIN_STAGE_ZOOM);
        self.mark_manual_stage_view();
    }
    pub(crate) fn zoom_actual(&mut self) {
        self.finish_edits();
        self.zoom = 1.;
        self.mark_manual_stage_view();
    }

    /// View shortcuts: ⌘= / ⌘− zoom, ⌘1 100 %, ⌘0 fit (skipped while typing).
    pub(crate) fn view_shortcuts(&mut self, ctx: &egui::Context) {
        use crate::commands::CommandId;
        if self.blocks_unmodified_shortcuts(ctx) {
            return;
        }
        self.stage_view_shortcuts(ctx);
        if self.take_command_shortcut(ctx, CommandId::ViewZoomIn) {
            self.zoom_in();
        }
        if self.take_command_shortcut(ctx, CommandId::ViewZoomOut) {
            self.zoom_out();
        }
        if self.take_command_shortcut(ctx, CommandId::ViewZoom100) {
            self.zoom_actual();
        }
        if self.take_command_shortcut(ctx, CommandId::ViewFitInWindow) {
            self.fit_stage();
        }
    }

    /// Return to editing level `index` of the symbol path (0 = scene).
    pub(crate) fn leave_to_level(&mut self, index: usize) {
        self.leave_symbol_to_level(index);
    }

    /// Fit the stage in the canvas (zoom 0 = recompute fit on the next frame).
    pub(crate) fn fit_stage(&mut self) {
        self.end_vector_pointer_phase();
        self.cancel_selection_gesture();
        self.shape_draft = None;
        if self.vector.point_drag.is_some() {
            self.cancel_vector();
        }
        self.zoom = 0.;
        self.pan = Vec2::ZERO;
        self.stage_view.auto_fit = true;
        self.stage_view.fitted_zoom = None;
        self.stage_view.last_stage_size = None;
    }
}

/// Width of the Stage toolbar row with all four view toggles (see `ZoomControl::row_width`).
pub(crate) fn stage_toolbar_row_width() -> f32 {
    nf::ZoomControl::row_width()
}

/// Width of the collapsed pill: ‹ and the zoom percentage.
#[cfg(test)]
pub(crate) fn stage_toolbar_pill_width() -> f32 {
    nf::ZoomControl::pill_width()
}

/// `NEOFLASH_SCREENSHOT=path.png` saves a PNG of the main window after a few frames and quits.
/// Optional `NEOFLASH_SCREENSHOT_THEME=light|dark|mid-neutral-gray|dark-graphite`. Used to
/// compare against the matching `interface/design-system/exports/interface/*` reference.
/// `NEOFLASH_SCREENSHOT_DRAG=1` waits for the docking overlay to paint a panel
/// preview in the main window instead of capturing an idle frame.
pub(crate) fn capture(ctx: &egui::Context, frame_index: u64) {
    let Ok(path) = std::env::var("NEOFLASH_SCREENSHOT") else {
        return;
    };
    // macOS may restore a full-screen or zoomed window from the last session; leave it first so
    // `NEOFLASH_WINDOW` sizes are honoured, then give the window time to settle.
    if let Some(size) = fixed_window_size() {
        if frame_index == 1 {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        if frame_index == 40 || frame_index == 80 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                size[0], size[1],
            )));
        }
    }
    let drag_capture = std::env::var_os("NEOFLASH_SCREENSHOT_DRAG").is_some();
    if !drag_capture && frame_index == 120 {
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(Default::default()));
    }
    let image = ctx.input(|i| {
        i.events.iter().find_map(|e| match e {
            egui::Event::Screenshot { image, .. } => Some(image.clone()),
            _ => None,
        })
    });
    if let Some(image) = image {
        let [w, h] = image.size;
        let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
        if let Some(dir) = std::path::Path::new(&path).parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) =
            image::save_buffer(&path, &bytes, w as u32, h as u32, image::ColorType::Rgba8)
        {
            eprintln!("NEOFLASH_SCREENSHOT: {error}");
        }
        std::process::exit(0);
    }
    ctx.request_repaint();
}

/// Window size forced by `NEOFLASH_WINDOW=WxH`, if any.
pub(crate) fn fixed_window_size() -> Option<[f32; 2]> {
    let value = std::env::var("NEOFLASH_WINDOW").ok()?;
    let (w, h) = value.split_once('x')?;
    Some([w.parse().ok()?, h.parse().ok()?])
}

/// Workspace template forced by `NEOFLASH_SCREENSHOT_WORKSPACE=classic|animator|designer|developer|essentials`.
pub(crate) fn screenshot_workspace() -> Option<crate::workspace::WorkspaceTemplate> {
    let name = std::env::var("NEOFLASH_SCREENSHOT_WORKSPACE")
        .ok()?
        .to_lowercase();
    crate::workspace::WorkspaceTemplate::ALL
        .into_iter()
        .find(|t| t.label().to_lowercase() == name)
}

/// Theme forced by `NEOFLASH_SCREENSHOT_THEME`, if any.
pub(crate) fn screenshot_theme() -> Option<crate::theme::ThemeMode> {
    parse_screenshot_theme(&std::env::var("NEOFLASH_SCREENSHOT_THEME").ok()?)
}

pub(crate) fn parse_screenshot_theme(value: &str) -> Option<crate::theme::ThemeMode> {
    crate::theme::ThemeMode::from_slug(value)
}

#[cfg(test)]
mod screenshot_theme_tests {
    use super::*;
    use crate::theme::ThemeMode;

    #[test]
    fn screenshot_theme_parser_accepts_public_slugs_and_legacy_aliases() {
        assert_eq!(parse_screenshot_theme("dark"), Some(ThemeMode::Dark));
        assert_eq!(parse_screenshot_theme("LIGHT"), Some(ThemeMode::Light));
        assert_eq!(
            parse_screenshot_theme("mid-neutral-gray"),
            Some(ThemeMode::MidNeutralGray)
        );
        assert_eq!(
            parse_screenshot_theme("mid_neutral_gray"),
            Some(ThemeMode::MidNeutralGray)
        );
        assert_eq!(
            parse_screenshot_theme("dark-graphite"),
            Some(ThemeMode::DarkGraphite)
        );
        assert_eq!(
            parse_screenshot_theme("dark_graphite"),
            Some(ThemeMode::DarkGraphite)
        );
        assert_eq!(parse_screenshot_theme("unknown"), None);
    }
}
