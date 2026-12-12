//! Contextual authoring inspector (NF2 `Properties`): the selected object,
//! Timeline range, Stage or active authoring tool chooses the inspector body.
//! Shared field controls live in paint_controls.
use crate::theme::DesignUi as _;
use crate::{
    app::{Editor, Tool},
    theme::UiPalette,
};
use eframe::egui;
use neoflash_core::*;
use neoflash_ui::{
    TextStyle,
    components::{self as nf, Badge, BadgeType, MenuItem, SectionHeader, TypeHeader},
    icons::i16,
    tokens::space,
    typography::rich,
};

#[derive(Clone, Default)]
struct FontJump {
    prefix: String,
    typed_at: f64,
    last_pass: u64,
    row: Option<usize>,
}

impl FontJump {
    fn advance(&mut self, names: &[&str], text: &str, now: f64) -> bool {
        let next = text.to_lowercase();
        let continuing = now - self.typed_at < 1.;
        let cycle = continuing && self.prefix == next && next.chars().count() == 1;
        let mut prefix = if continuing && !cycle {
            format!("{}{next}", self.prefix)
        } else {
            next.clone()
        };
        let start = if cycle {
            self.row.map_or(0, |row| row + 1)
        } else {
            0
        };
        let find = |prefix: &str| {
            (start..names.len())
                .chain(0..start.min(names.len()))
                .find(|&i| names[i].to_lowercase().starts_with(prefix))
        };
        let Some(row) = find(&prefix).or_else(|| {
            if prefix == next {
                return None;
            }
            prefix = next;
            find(&prefix)
        }) else {
            return false;
        };
        self.prefix = prefix;
        self.row = Some(row);
        self.typed_at = now;
        true
    }
}

/// Keyboard navigation belongs to the open popup only. An explicit click
/// in Search still edits the filter, including input from an IME.
pub(super) fn font_family_menu<'a>(
    ui: &mut egui::Ui,
    names: &[&'a str],
    current: &str,
    mut list: egui::ScrollArea,
    search: Option<&egui::Response>,
) -> Option<&'a str> {
    use neoflash_ui::metrics;
    let pass = ui.ctx().cumulative_pass_nr();
    let id = ui.id().with("font-jump");
    let editing = search.is_some_and(|s| ui.memory(|m| m.has_focus(s.id.with("edit"))));
    let changed = search.is_some_and(egui::Response::changed);
    let mut jump = ui
        .data(|d| d.get_temp::<FontJump>(id))
        .filter(|j| j.last_pass + 1 == pass && !changed)
        .unwrap_or_default();
    jump.last_pass = pass;
    if editing || changed {
        jump.prefix.clear();
        jump.row = (!names.is_empty()).then_some(0);
    }
    let mut scroll = changed;
    let mut picked = None;
    if ui.is_enabled() {
        ui.input_mut(|input| {
            if !editing && !changed && !input.modifiers.command && !input.modifiers.ctrl {
                let has_text = input
                    .events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Text(_)));
                input.events.retain(|event| {
                    let text = match event {
                        egui::Event::Text(s)
                            if !s.is_empty() && !s.chars().any(char::is_control) =>
                        {
                            s.as_str()
                        }
                        egui::Event::Key {
                            key,
                            pressed: true,
                            modifiers,
                            ..
                        } if !has_text
                            && !modifiers.command
                            && !modifiers.ctrl
                            && !modifiers.alt
                            && key.name().len() == 1 =>
                        {
                            key.name()
                        }
                        _ => return true,
                    };
                    scroll |= jump.advance(names, text, input.time);
                    false
                });
            }
            if let Some(&name) = jump.row.and_then(|row| names.get(row))
                && input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
            {
                picked = Some(name);
            }
        });
    }
    if scroll {
        list = list.vertical_scroll_offset(jump.row.unwrap_or_default() as f32 * metrics::row());
    }
    list.auto_shrink([false, false])
        .show_rows(ui, metrics::row(), names.len(), |ui, rows| {
            for i in rows {
                let family = names[i];
                if ui
                    .add(
                        MenuItem::new(family)
                            .checked(family == current)
                            .highlighted(jump.row == Some(i)),
                    )
                    .clicked()
                {
                    picked = Some(family);
                }
            }
        });
    if picked.is_some() {
        ui.close();
        ui.data_mut(|d| d.remove::<FontJump>(id));
    } else {
        ui.data_mut(|d| d.insert_temp(id, jump));
    }
    picked
}

/// Keep the filter stationary while a long system font catalogue scrolls
/// inside the existing Select popup, independently of the inspector.
pub(crate) fn font_family_select(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    value: &mut String,
    filter: &mut String,
    families: &[String],
    width: f32,
) -> egui::Response {
    use neoflash_ui::metrics;

    let mut picked = None;
    let (mut response, keep_open) = nf::Select::new(id_salt, value).width(width).show(ui, |ui| {
        ui.set_min_width(metrics::menu_width());
        let search = super::dialog_helpers::show_search_field(ui, filter, "Find font", None);
        let query = filter.to_lowercase();
        let matches: Vec<_> = families
            .iter()
            .filter(|name| query.is_empty() || name.to_lowercase().contains(&query))
            .map(String::as_str)
            .collect();
        // Even a select in the middle of a short viewport needs room on one
        // side for the popup, its search field and the surrounding margins.
        let available = (ui.ctx().content_rect().height() - metrics::control()) / 2.
            - search.rect.height()
            - space::s1() * 4.;
        let rows = families.len().clamp(1, 10) as f32;
        let height = (rows * metrics::row()).min(available.max(metrics::row()));
        let list = egui::ScrollArea::vertical()
            .id_salt("font-families")
            .max_height(height)
            .min_scrolled_height(metrics::row());
        picked = font_family_menu(ui, &matches, value, list, Some(&search));
        // Select menus close on every click, including a click in Search or
        // on the scrollbar. Preserve those interactions until a row is chosen.
        ui.ui_contains_pointer() && ui.input(|input| input.pointer.any_click())
    });
    if let Some(family) = picked {
        if value != family {
            family.clone_into(value);
            response.mark_changed();
        }
    } else if keep_open == Some(true) {
        egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&response));
    }
    response
}

#[derive(Clone, Debug, PartialEq)]
struct PropertiesToolContextStamp {
    selection: crate::selection::Selection,
    frame_range: Option<FrameRange>,
    symbol: Id,
    layer: usize,
    frame: u32,
    tool: Tool,
}

const PROPERTIES_TOOL_CONTEXT_ID: &str = "properties-context-tool-request";

impl Editor {
    fn properties_tool_context_id(&self) -> egui::Id {
        egui::Id::new((PROPERTIES_TOOL_CONTEXT_ID, self.clipboard.session.clone()))
    }

    fn properties_tool_context_stamp(&self) -> PropertiesToolContextStamp {
        PropertiesToolContextStamp {
            selection: self.selection.clone(),
            frame_range: self.selected_frame_range().and_then(|_| self.frame_range()),
            symbol: self.symbol_id().to_owned(),
            layer: self.layer,
            frame: self.frame,
            tool: self.tool,
        }
    }

    /// Explicitly show active-tool settings (for example Brushes ▸ Brush
    /// options) without reviving a permanent Selection/Tool mode. The request
    /// remains valid only while the authored selection and Timeline target are
    /// unchanged; selecting another object/frame or Stage context restores the
    /// automatic inspector source.
    pub(crate) fn request_properties_tool_context(&self, ctx: &egui::Context) {
        ctx.data_mut(|data| {
            data.insert_temp(
                self.properties_tool_context_id(),
                self.properties_tool_context_stamp(),
            );
        });
    }

    pub(crate) fn clear_properties_tool_context(&self, ctx: &egui::Context) {
        ctx.data_mut(|data| {
            data.remove::<PropertiesToolContextStamp>(self.properties_tool_context_id());
        });
    }

    fn properties_tool_context_requested(&self, ctx: &egui::Context) -> bool {
        let id = self.properties_tool_context_id();
        let requested = ctx.data(|data| data.get_temp::<PropertiesToolContextStamp>(id));
        let valid = requested
            .as_ref()
            .is_some_and(|stamp| stamp == &self.properties_tool_context_stamp());
        if requested.is_some() && !valid {
            self.clear_properties_tool_context(ctx);
        }
        valid
    }

    pub(crate) fn properties(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.properties_contents(ui, ctx);
        self.show_active_color_popover(ui);
    }

    fn properties_contents(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use crate::paint_controls::{
            PropertyChanges, color_row, numeric_pair, numeric_pair_with_suffix, numeric_row,
            paint_row, percent_row, property_row, set_paint_row_gradient, text_row, two_column_row,
        };
        // Figma inspector body: V gap 12 between all rows.
        ui.spacing_mut().item_spacing.y = space::s3();
        // Context is automatic: authored selection and Timeline ranges always
        // win, an empty Select-tool click means the Stage, and any other active
        // tool exposes its options/defaults. This preserves the full former
        // Tool branch without making the user keep a manual mode in sync.
        let frame_context = self.selected_frame_range().is_some();
        let tool_context = self.properties_tool_context_requested(ctx)
            || (self.selection.is_empty() && !frame_context && !matches!(self.tool, Tool::Select));
        if tool_context {
            self.finish_property_edit();
            match self.tool {
                Tool::Brush => {
                    self.brush_tool_contents(ui);
                    return;
                }
                Tool::Pencil => {
                    self.pencil_tool_contents(ui);
                    return;
                }
                Tool::Deco => {
                    if !self.layer_editable() {
                        hint(
                            ui,
                            "Select an unlocked, visible layer before painting procedural Deco patterns on Stage.",
                        );
                    }
                    self.live_deco_tool(ui);
                    return;
                }
                Tool::SprayBrush => {
                    if !self.layer_editable() {
                        hint(
                            ui,
                            "Select an unlocked, visible layer before spraying symbols or dots on Stage.",
                        );
                    }
                    self.live_spray_brush(ui);
                    return;
                }
                Tool::Bone | Tool::Bind => {
                    if !self.layer_editable() {
                        hint(
                            ui,
                            "Select an unlocked, visible layer before connecting IK bones or binding shape vertices.",
                        );
                    } else if self.tool == Tool::Bind {
                        hint(
                            ui,
                            "Click a vector shape on Stage to select vertices and bind them to the active IK bone.",
                        );
                    }
                    self.live_bone_properties(ui);
                    self.bone_inspector_section_ui(ui);
                    return;
                }
                Tool::AssetWarp => {
                    ui.add(TypeHeader {
                        icon: crate::ui_icons::Icon::Puppet.nf2(true),
                        title: "Asset warp",
                        subtitle: "Mesh pin deformation",
                    });
                    self.asset_warp_inspector_section_ui(ui, None);
                    return;
                }
                Tool::Translate3D | Tool::Rotate3D => {
                    let (icon, title, subtitle) = if self.tool == Tool::Translate3D {
                        (
                            crate::ui_icons::Icon::Translate3D.nf2(true),
                            "3D Translation",
                            "Translate MovieClip instances in X, Y, Z",
                        )
                    } else {
                        (
                            crate::ui_icons::Icon::Rotate3D.nf2(true),
                            "3D Rotation",
                            "Rotate MovieClip instances around X, Y, Z",
                        )
                    };
                    ui.add(TypeHeader {
                        icon,
                        title,
                        subtitle,
                    });
                    inspector_section(ui, "3D selection", |ui| {
                        hint(
                            ui,
                            "Select a MovieClip instance on an unlocked, visible layer to transform it in 3D space.",
                        );
                    });
                    return;
                }
                Tool::Razor => {
                    ui.add(TypeHeader {
                        icon: crate::ui_icons::Icon::Razor.nf2(true),
                        title: "Razor",
                        subtitle: "Non-destructive Timeline clip & span cutter",
                    });
                    let editable = self.layer_editable();
                    let can_split = editable && self.frame > 0;
                    let can_link = self.can_link_av_layers();
                    let can_unlink = self.can_unlink_av_layers();
                    let mut do_split = false;
                    let mut do_link = false;
                    let mut do_unlink = false;
                    inspector_section(ui, "Montage & split", |ui| {
                        hint(
                            ui,
                            "Click Stream video or audio spans in the Timeline to cut and advance source offsets; click Graphic, Button, or MovieClip spans to insert a keyframe.",
                        );
                        // Wraps: the three buttons do not fit one row of a minimum-width inspector.
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing =
                                egui::vec2(space::s2(), neoflash_ui::metrics::row_gap());
                            if ui
                                .add_enabled(can_split, nf::Button::new("Split at playhead"))
                                .clicked()
                            {
                                do_split = true;
                            }
                            if ui
                                .add_enabled(can_link, nf::Button::ghost("Link A/V"))
                                .clicked()
                            {
                                do_link = true;
                            }
                            if ui
                                .add_enabled(can_unlink, nf::Button::ghost("Unlink"))
                                .clicked()
                            {
                                do_unlink = true;
                            }
                        });
                    });
                    if do_split {
                        self.split_clip_at_playhead();
                    } else if do_link {
                        self.link_selected_or_adjacent_av_layers();
                    } else if do_unlink {
                        self.unlink_active_layers();
                    }
                    return;
                }
                _ => {}
            }
            inspector_section(ui, "Tool options", |ui| self.authoring_tool_options(ui));
            inspector_section(ui, "Drawing defaults", |ui| {
                let (old_fill, old_stroke) = (self.fill, self.stroke);
                set_paint_row_gradient(
                    ctx,
                    "inspector-tool-fill",
                    self.authoring_modify.drawing_fill_gradient.clone(),
                );
                set_paint_row_gradient(
                    ctx,
                    "inspector-tool-stroke",
                    self.authoring_modify.drawing_stroke_gradient.clone(),
                );
                if paint_row(ui, "inspector-tool-fill", "Fill", &mut self.fill).changed() {
                    crate::authoring_modify::update_gradient_for_color_edit(
                        &mut self.authoring_modify.drawing_fill_gradient,
                        old_fill,
                        self.fill,
                    );
                }
                if paint_row(ui, "inspector-tool-stroke", "Stroke", &mut self.stroke).changed() {
                    crate::authoring_modify::update_gradient_for_color_edit(
                        &mut self.authoring_modify.drawing_stroke_gradient,
                        old_stroke,
                        self.stroke,
                    );
                }
                numeric_row(ui, "Stroke width", &mut self.stroke_width, 0. ..=100., 0.25);
            });
            return;
        }
        if self.selection.len() > 1 {
            ui.add(TypeHeader {
                icon: i16::SELECT_ALL,
                title: &format!("{} objects selected", self.selection.len()),
                subtitle: "Mixed selection",
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::s2();
                if ui.add(nf::Button::new("Transform…")).clicked() {
                    self.show_panel(crate::workspace::PanelId::Transform);
                }
                let color_btn = ui.add(nf::Button::new("Color…"));
                crate::authoring_modify::update_color_popover_anchor(
                    ctx,
                    "multi-select-color",
                    color_btn.rect,
                );
                if color_btn.clicked() {
                    self.workspace.color_picker_expanded = true;
                    self.authoring_modify.color_selection = true;
                    crate::authoring_modify::request_color_popover(
                        ctx,
                        "multi-select-color",
                        color_btn.rect,
                        false,
                        true,
                    );
                    self.show_panel(crate::workspace::PanelId::Color);
                }
            });
            inspector_section(ui, "Selection colours", |ui| {
                self.project_colors_section_ui(ui, true);
            });
            self.used_colours_section_ui(ui, false);
            return;
        }
        // Inspect the tweened authored pose before expressions, rigs, parenting, inherited
        // filters, Asset Warp, vector effects, and Appearance expansion. The Stage still renders
        // the derived result, but editing one property must not bake it back over the source.
        let object = self.selected_authored_pose();
        let scope = egui::Id::new((
            "object-properties",
            &self.clipboard.session,
            self.symbol_id(),
            self.selected_frame_range().is_some(),
            object.as_ref().map(|e| std::mem::discriminant(&e.kind)),
        ));
        self.property_edit_scope(scope);
        let mut changes = PropertyChanges::default();
        ui.push_id(scope, |ui| {
            if let Some(mut element) = object {
                let original = element.clone();
                let mut edit_symbol = false;
                let mut convert_text = false;
                let mut swap_to_symbol: Option<Id> = None;
                let mut set_instance_behavior: Option<SymbolKind> = None;
                let mut duplicate_symbol_clicked = false;
                let is_instance = matches!(element.kind, ElementKind::Instance { .. });
                let is_text_box = matches!(element.kind, ElementKind::TextBox { .. });
                let (icon, title, subtitle) = self.object_header(&element);
                ui.add(TypeHeader { icon, title: &title, subtitle: &subtitle });
                ui.add_enabled_ui_semantic(self.selected_editable(), |ui| {
                    if let ElementKind::Instance { symbol_id, .. } = &element.kind {
                        let cur_sym_id = symbol_id.clone();
                        let cur_sym_kind = element
                            .effective_symbol_kind(&self.project)
                            .unwrap_or(SymbolKind::MovieClip);
                        // Row 1: Instance Name + Swap… button on one compact row (NF2 Properties — Movie clip).
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::s2();
                            let swap_w = button_width(ui, "Swap…");
                            let name_w = (ui.available_width() - swap_w - space::s2()).max(0.0);
                            let mut n_resp = ui.add(
                                nf::TextField::new(&mut element.name, "<Instance Name>")
                                    .prefix("Name")
                                    .width(name_w),
                            );
                            n_resp.id = nf::TextField::edit_id(n_resp.id);
                            n_resp.widget_info(|| {
                                let mut info = egui::WidgetInfo::text_edit(
                                    ui.is_enabled(),
                                    &element.name,
                                    &element.name,
                                    "<Instance Name>",
                                );
                                info.label = Some("Name".into());
                                info
                            });
                            changes.note(n_resp);

                            let swap_btn = nf::tooltip(
                                ui.add(nf::Button::new("Swap…").width(swap_w)),
                                "Swap symbol instance with another Library symbol",
                                None,
                            );
                            nf::popup_below(&swap_btn, 220.0, |ui| {
                                if let Some(lib_id) = self.library_selected.clone()
                                    && self.can_swap_instance_symbol(&lib_id)
                                    && let Some(lib_sym) = self.project.symbol(&lib_id)
                                {
                                    let label = format!("Use selected “{}”", lib_sym.name);
                                    if ui.add(MenuItem::new(&label)).clicked() {
                                        swap_to_symbol = Some(lib_id);
                                        ui.close();
                                    }
                                    nf::menu_separator(ui);
                                }
                                let symbols: Vec<(Id, String, bool)> = self
                                    .project
                                    .symbols
                                    .iter()
                                    .filter(|s| !self.project.is_scene(&s.id))
                                    .map(|s| {
                                        let allowed = s.id == cur_sym_id
                                            || self.can_swap_instance_symbol(&s.id);
                                        (s.id.clone(), s.name.clone(), allowed)
                                    })
                                    .collect();
                                for (sid, sname, allowed) in symbols {
                                    if ui
                                        .add_enabled(
                                            allowed,
                                            MenuItem::new(&sname).checked(sid == cur_sym_id),
                                        )
                                        .clicked()
                                    {
                                        if sid != cur_sym_id {
                                            swap_to_symbol = Some(sid);
                                        }
                                        ui.close();
                                    }
                                }
                            });
                        });

                        // Row 2: Symbol behavior selector (Movie Clip / Button / Graphic) fills; Edit symbol and
                        // Duplicate symbol… are outlined icon buttons at the end of the row.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::s2();
                            let actions_w = 2.0 * (crate::theme::control_h() + space::s2());
                            let behavior_w = (ui.available_width() - actions_w).max(0.0);
                            let kind_label = match cur_sym_kind {
                                SymbolKind::MovieClip => "Movie Clip",
                                SymbolKind::Button => "Button",
                                SymbolKind::Graphic => "Graphic",
                            };
                            nf::Select::new("instance-symbol-behavior", kind_label)
                                .width(behavior_w)
                                .show(ui, |ui| {
                                    for (k, label) in [
                                        (SymbolKind::MovieClip, "Movie Clip"),
                                        (SymbolKind::Button, "Button"),
                                        (SymbolKind::Graphic, "Graphic"),
                                    ] {
                                        if ui
                                            .add(MenuItem::new(label).checked(k == cur_sym_kind))
                                            .clicked()
                                        {
                                            if k != cur_sym_kind {
                                                set_instance_behavior = Some(k);
                                            }
                                            ui.close();
                                        }
                                    }
                                });
                            if ui.add(nf::IconButton::outlined(i16::SYMBOL, "Edit symbol")).clicked() {
                                edit_symbol = true;
                            }
                            // Duplicates the symbol and swaps this instance to the copy.
                            if ui.add(nf::IconButton::outlined(i16::COPY, "Duplicate symbol…")).clicked() {
                                duplicate_symbol_clicked = true;
                            }
                        });
                    } else {
                        changes.note(text_row(ui, "Name", &mut element.name));
                    }

                    let is_text_any =
                        is_text_box || matches!(element.kind, ElementKind::Text { .. });
                    // R-100: one title for every kind of object.
                    // `Constrain proportions` sits in the section header, so X / Y and W / H share one
                    // column axis.
                    let link_id = egui::Id::new("properties-element-size-linked");
                    inspector_section_with_trailing(ui, "Position and size", !is_text_any, section_action_side(), |ui| {
                        let linked = ui.data(|d| d.get_temp::<bool>(link_id).unwrap_or(false));
                        // Row 1: X and Y.
                        for r in numeric_pair(
                            ui,
                            ["X", "Y"],
                            [&mut element.transform.x, &mut element.transform.y],
                            -1_000_000. ..=1_000_000.,
                            1.,
                        ) {
                            changes.note(r);
                        }

                        // Row 2: W and H.
                        match &mut element.kind {
                            ElementKind::TextBox { width, height, .. }
                            | ElementKind::Rectangle { width, height, .. }
                            | ElementKind::Ellipse { width, height, .. }
                            | ElementKind::Video { width, height } => {
                                let (old_w, old_h) = (*width, *height);
                                for response in numeric_pair(
                                    ui,
                                    ["W", "H"],
                                    [width, height],
                                    1. ..=10000.,
                                    1.,
                                ) {
                                    changes.note(response);
                                }
                                if linked && old_w > 0.0 && old_h > 0.0 {
                                    if (*width - old_w).abs() > 1e-6 {
                                        *height = (*width * old_h / old_w).clamp(1.0, 10000.0);
                                    } else if (*height - old_h).abs() > 1e-6 {
                                        *width = (*height * old_w / old_h).clamp(1.0, 10000.0);
                                    }
                                }
                            }
                            other_kind => {
                                let is_instance_kind =
                                    matches!(other_kind, ElementKind::Instance { .. });
                                let (base_w, base_h) = match other_kind {
                                    ElementKind::Instance {
                                        symbol_id,
                                        playback,
                                    } => self.unscaled_symbol_size(ctx, symbol_id, *playback),
                                    ElementKind::Bitmap { width, height, .. } => (
                                        f64::from(*width).max(1.0),
                                        f64::from(*height).max(1.0),
                                    ),
                                    ElementKind::Path { commands, .. }
                                    | ElementKind::PaintedPath { commands, .. } => {
                                        if let Ok(Some(b)) = neoflash_core::path_bounds(commands) {
                                            (
                                                (b.x_max - b.x_min).max(1.0),
                                                (b.y_max - b.y_min).max(1.0),
                                            )
                                        } else {
                                            (100.0, 100.0)
                                        }
                                    }
                                    ElementKind::Text {
                                        text, font_size, ..
                                    } => (
                                        (text.chars().count().max(1) as f64 * *font_size * 0.6)
                                            .max(1.0),
                                        (*font_size * 1.2).max(1.0),
                                    ),
                                    _ => (100.0, 100.0),
                                };
                                let mut w = if is_instance_kind && base_w <= 1e-6 {
                                    0.0
                                } else {
                                    (base_w * element.transform.scale_x.abs()).max(0.01)
                                };
                                let mut h = if is_instance_kind && base_h <= 1e-6 {
                                    0.0
                                } else {
                                    (base_h * element.transform.scale_y.abs()).max(0.01)
                                };
                                let min_dim =
                                    if is_instance_kind && (base_w <= 1e-6 || base_h <= 1e-6) {
                                        0.0
                                    } else {
                                        0.01
                                    };
                                let (old_w, old_h) = (w, h);
                                for response in numeric_pair(
                                    ui,
                                    ["W", "H"],
                                    [&mut w, &mut h],
                                    min_dim..=100_000.,
                                    1.,
                                ) {
                                    changes.note(response);
                                }
                                let w_changed = (w - old_w).abs() > 1e-6;
                                let h_changed = (h - old_h).abs() > 1e-6;
                                if linked && old_w > 0.0 && old_h > 0.0 {
                                    if w_changed {
                                        h = (w * old_h / old_w).clamp(0.01, 100_000.0);
                                    } else if h_changed {
                                        w = (h * old_w / old_h).clamp(0.01, 100_000.0);
                                    }
                                }
                                if (w_changed || (linked && h_changed)) && base_w > 1e-6 {
                                    let sign_x = if element.transform.scale_x < 0.0 {
                                        -1.0
                                    } else {
                                        1.0
                                    };
                                    element.transform.scale_x =
                                        sign_x * (w / base_w).clamp(0.0001, 1000.0);
                                }
                                if (h_changed || (linked && w_changed)) && base_h > 1e-6 {
                                    let sign_y = if element.transform.scale_y < 0.0 {
                                        -1.0
                                    } else {
                                        1.0
                                    };
                                    element.transform.scale_y =
                                        sign_y * (h / base_h).clamp(0.0001, 1000.0);
                                }
                            }
                        }
                        // Row 3: Scale X and Scale Y in 100 % (instead of 1.0).
                        let mut sx_pct = element.transform.scale_x * 100.0;
                        let mut sy_pct = element.transform.scale_y * 100.0;
                        let (old_sx, old_sy) = (sx_pct, sy_pct);
                        let [rx, ry] = numeric_pair_with_suffix(
                            ui,
                            ["Scale X", "Scale Y"],
                            [&mut sx_pct, &mut sy_pct],
                            -100_000. ..=100_000.,
                            1.,
                            " %",
                        );
                        if rx.changed() || ry.changed() {
                            if linked && old_sx.abs() > 1e-6 && old_sy.abs() > 1e-6 {
                                if (sx_pct - old_sx).abs() > 1e-6 {
                                    sy_pct =
                                        (sx_pct * old_sy / old_sx).clamp(-100_000.0, 100_000.0);
                                } else if (sy_pct - old_sy).abs() > 1e-6 {
                                    sx_pct =
                                        (sy_pct * old_sx / old_sy).clamp(-100_000.0, 100_000.0);
                                }
                            }
                            element.transform.scale_x = sx_pct / 100.0;
                            element.transform.scale_y = sy_pct / 100.0;
                        }
                        changes.note(rx);
                        changes.note(ry);

                        // Row 4: Rotation (and Skew for instances).
                        if is_instance {
                            for r in numeric_pair(
                                ui,
                                ["Rotation", "Skew"],
                                [
                                    &mut element.transform.rotation,
                                    &mut element.transform.skew,
                                ],
                                -36000. ..=36000.,
                                1.,
                            ) {
                                changes.note(r);
                            }
                        } else {
                            changes.note(numeric_row(
                                ui,
                                "Rotation",
                                &mut element.transform.rotation,
                                -36000. ..=36000.,
                                1.,
                            ));
                        }
                    }, |ui| section_link_toggle(ui, link_id, "Constrain proportions"));
                    let eff_instance_kind = element.effective_symbol_kind(&self.project);
                    if let ElementKind::Instance { symbol_id, playback } = &mut element.kind
                        && eff_instance_kind == Some(SymbolKind::MovieClip)
                        && let Some(count) = self
                            .project
                            .symbol(symbol_id)
                            .map(|s| s.timeline.frame_count.max(1))
                    {
                        inspector_section(ui, "Timeline", |ui| {
                            if let Some(control) =
                                Self::movie_clip_timeline_section_ui(ui, count, playback)
                            {
                                changes.control = Some(control);
                            }
                        });
                    }
                    let shown_text_format =
                        TextFieldState::from_kind(&original.kind).map(|orig_state| {
                            let fmt = self.resolved_inspector_text_format(&original.id, &orig_state);
                            match &mut element.kind {
                                ElementKind::Text {
                                    font_family,
                                    font_size,
                                    color,
                                    ..
                                } => {
                                    *font_family = fmt.font.clone();
                                    *font_size = fmt.size;
                                    let [_, r, g, b] = fmt.color.to_be_bytes();
                                    *color = [r, g, b, color[3]];
                                }
                                ElementKind::TextBox { format, .. } => {
                                    let opts = format.field_options();
                                    *format = fmt.clone();
                                    format.set_field_options(opts);
                                }
                                _ => {}
                            }
                            fmt
                        });
                    inspector_section(ui, appearance_title(&element.kind), |ui| {
                        // R-100: the opacity of the object is not a character attribute.
                        if !is_instance && !is_text_any {
                            changes.note(percent_row(ui, "Opacity", &mut element.transform.alpha));
                        }
                        let (orig_fill_grad, orig_stroke_grad) = match &original.kind {
                            ElementKind::PaintedPath {
                                fill_gradient,
                                stroke_gradient,
                                ..
                            } => (fill_gradient.clone(), stroke_gradient.clone()),
                            _ => (None, None),
                        };
                        match &mut element.kind {
                            ElementKind::Rectangle { fill, stroke, stroke_width, .. }
                            | ElementKind::Ellipse { fill, stroke, stroke_width, .. } => {
                                set_paint_row_gradient(ctx, "shape-fill", None);
                                set_paint_row_gradient(ctx, "shape-stroke", None);
                                changes.note(paint_row(ui, "shape-fill", "Fill", fill));
                                changes.note(paint_row(ui, "shape-stroke", "Stroke", stroke));
                                changes.note(numeric_row(ui, "Stroke width", stroke_width, 0. ..=100., 0.25));
                            }
                            ElementKind::Text { text, font_family, font_size, color } => {
                                let focus_text = ctx.data_mut(|data| {
                                    data.remove_temp::<bool>(egui::Id::new("nf2-focus-text-edit"))
                                        .unwrap_or(false)
                                });
                                let text_resp = text_row(ui, "Text", text);
                                if focus_text {
                                    text_resp.request_focus();
                                    if let Some(mut state) = egui::TextEdit::load_state(ctx, text_resp.id) {
                                        let end = egui::text::CCursor::new(text.chars().count());
                                        state.cursor.set_char_range(Some(
                                            egui::text::CCursorRange::two(egui::text::CCursor::new(0), end),
                                        ));
                                        state.store(ctx, text_resp.id);
                                    }
                                }
                                changes.note(text_resp);
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = space::s2();
                                    let btn_w = button_width(ui, "Use text box");
                                    let font_w = (ui.available_width() - btn_w - space::s2()).max(0.0);
                                    changes.note(font_family_select(
                                        ui, "font_family", font_family, &mut self.font_filter,
                                        &self.fonts.families, font_w,
                                    ));
                                    let convert_resp = ui.add(nf::Button::new("Use text box").width(btn_w));
                                    if convert_resp.clicked() {
                                        convert_text = true;
                                        changes.control = Some(convert_resp.id);
                                    }
                                });
                                changes.note(numeric_row(ui, "Size", font_size, 4. ..=512., 1.));
                                changes.note(paint_row(ui, "text-color", "Color", color));
                                if let Err(error) = self.fonts.load(ctx, font_family) {
                                    ui.label(rich(error, TextStyle::Small).color(UiPalette::current(ctx).error_text));
                                }
                            }
                            kind @ ElementKind::TextBox { .. } => {
                                if let Some(control) =
                                    self.text_box_properties(ui, ctx, kind, &mut element.transform.alpha)
                                {
                                    changes.control = Some(control);
                                }
                            }
                            ElementKind::Video { .. } => {
                                hint(ui, "Attach a NetStream from ActionScript. Playback runs in the HTML5 preview.");
                            }
                            ElementKind::Bitmap { resource_id, width, height, smoothing } => {
                                let path = self.project.resources.iter().find(|r| r.id == *resource_id).map(|r| r.path.as_str()).unwrap_or("Missing image");
                                let path_resp = ui.add(egui::Label::new(rich(path, TextStyle::Body).color(neoflash_ui::palette(ctx).text_primary)).truncate());
                                nf::tooltip(path_resp, path, None);
                                hint(ui, &format!("{width} × {height} px"));
                                changes.note(ui.add(nf::Checkbox::new(smoothing, "Smoothing")));
                            }
                            ElementKind::Path { commands, fill_rule, fill, stroke, stroke_width } | ElementKind::PaintedPath { commands, fill_rule, fill, stroke, stroke_width, .. } => {
                                set_paint_row_gradient(ctx, "path-fill", orig_fill_grad);
                                set_paint_row_gradient(ctx, "path-stroke", orig_stroke_grad);
                                hint(ui, &format!("{} commands", commands.len()));
                                changes.note(paint_row(ui, "path-fill", "Fill", fill));
                                changes.note(paint_row(ui, "path-stroke", "Stroke", stroke));
                                changes.note(numeric_row(ui, "Stroke width", stroke_width, 0. ..=100., 0.25));
                                changes.note(select_row(ui, "Fill rule", "fill_rule", fill_rule, &[(FillRule::NonZero, "Nonzero"), (FillRule::EvenOdd, "Even–odd")]));
                                let edit_pts_sc = self.tooltip_sc(crate::commands::CommandId::ToolSubselect);
                                let mut edit_pts_btn = nf::Button::new("Edit points");
                                if let Some(sc) = edit_pts_sc.as_deref() {
                                    edit_pts_btn = edit_pts_btn.shortcut(sc);
                                }
                                if ui.add(edit_pts_btn).clicked() { self.set_tool(Tool::Subselect); self.select_single_id(original.id.clone()); }
                            }
                            ElementKind::Instance { .. } => {
                                if let Some(control) =
                                    Self::instance_color_effect_ui(ui, &original.id, &mut element.transform)
                                {
                                    changes.control = Some(control);
                                }
                            }
                        }
                    });
                    if is_text_box {
                        if let Some(control) =
                            self.text_box_paragraph_and_options_ui(ui, &mut element.kind)
                        {
                            changes.control = Some(control);
                        }
                    } else if let ElementKind::Text {
                        text,
                        font_family,
                        font_size,
                        color,
                    } = &element.kind
                    {
                        let named = crate::fonts::styled_family(font_family, false, false);
                        let family = if ctx.fonts(|fonts| fonts.families().contains(&named)) {
                            named
                        } else {
                            egui::FontFamily::Proportional
                        };
                        let galley = ui.painter().layout_no_wrap(
                            text.clone(),
                            egui::FontId::new(*font_size as f32, family),
                            egui::Color32::WHITE,
                        );
                        let mut temp_box = ElementKind::TextBox {
                            text: text.clone(),
                            width: (galley.size().x as f64 + 8.0).clamp(180.0, 1_000_000.0),
                            height: (galley.size().y as f64 + 8.0).clamp(80.0, 1_000_000.0),
                            format: TextFormat {
                                font: font_family.clone(),
                                size: *font_size,
                                color: u32::from_be_bytes([0, color[0], color[1], color[2]]),
                                ..Default::default()
                            },
                            word_wrap: true,
                            multiline: true,
                        };
                        let before_temp = temp_box.clone();
                        if let Some(control) =
                            self.text_box_paragraph_and_options_ui(ui, &mut temp_box)
                        {
                            changes.control = Some(control);
                        }
                        if temp_box != before_temp {
                            if let ElementKind::TextBox { width, format, .. } = &mut temp_box
                                && format
                                    .field_options()
                                    .is_some_and(|o| o.column_count > 1)
                            {
                                *width = (*width).max(260.0);
                            }
                            element.transform.alpha *= color[3] as f64 / 255.0;
                            element.kind = temp_box;
                        }
                    }
                    if matches!(original.kind, ElementKind::Text { .. }) {
                        inspector_section(ui, "Display", |ui| {
                            changes.note(percent_row(ui, "Opacity", &mut element.transform.alpha));
                        });
                    }
                    if let Some(control) = self.primitive_options_properties_ui(ui, &mut element) {
                        changes.control = Some(control);
                    }
                    inspector_section(ui, "Behavior / linkage", |ui| {
                        let eff_kind = element
                            .effective_symbol_kind(&self.project)
                            .unwrap_or(SymbolKind::MovieClip);
                        if let ElementKind::Instance { symbol_id, playback } = &mut element.kind {
                            if let Some(control) = self.instance_playback_ui(ui, symbol_id, eff_kind, playback) { changes.control = Some(control); }
                            if let Some(symbol) = self.project.symbol(symbol_id) {
                                for (label, value) in [("Linkage", symbol.linkage_id.as_deref()), ("Class", symbol.class_name.as_deref())] {
                                    if let Some(value) = value { property_row(ui, label, |ui| { let resp = ui.add(egui::Label::new(rich(value, TextStyle::Mono).color(neoflash_ui::palette(ctx).text_primary)).truncate()); nf::tooltip(resp, value, None); }); }
                                }
                            }
                            if ui.add(nf::Button::new("Edit symbol")).clicked() { edit_symbol = true; }
                        }
                        let obj_act_sc = self.tooltip_sc(crate::commands::CommandId::WindowActions);
                        let mut obj_act_btn = nf::Button::new("Object actions…");
                        if let Some(sc) = obj_act_sc.as_deref() {
                            obj_act_btn = obj_act_btn.shortcut(sc);
                        }
                        if ui.add(obj_act_btn).clicked() {
                            self.script_target = crate::app::ScriptTarget::Object;
                            self.show_panel(crate::workspace::PanelId::Actions);
                        }
                    });
                    inspector_section(ui, "Accessibility", |ui| {
                        hint(ui, element.accessibility.as_ref().map(|a| a.name.as_str()).unwrap_or("Not exposed to assistive technology"));
                        if ui.add(nf::Button::new("Edit accessibility…")).clicked() { self.show_panel(crate::workspace::PanelId::Accessibility); }
                    });
                    if !convert_text
                        && changes.control.is_some()
                        && let Some(shown_format) = &shown_text_format
                    {
                        self.reconcile_inspector_text_edit_with_transform(
                            &original.id,
                            &original.kind,
                            shown_format,
                            &mut element.kind,
                            &mut element.transform,
                        );
                    }
                });
                if let (ElementKind::PaintedPath { fill: old_fill, stroke: old_stroke, .. },
                    ElementKind::PaintedPath { fill, stroke, fill_gradient, stroke_gradient, .. })
                    = (&original.kind, &mut element.kind) {
                    crate::authoring_modify::update_gradient_for_color_edit(fill_gradient, *old_fill, *fill);
                    crate::authoring_modify::update_gradient_for_color_edit(stroke_gradient, *old_stroke, *stroke);
                }
                if convert_text && let ElementKind::Text { text, font_family, font_size, color } = &element.kind {
                    let named = crate::fonts::styled_family(font_family, false, false);
                    let family = if ctx.fonts(|fonts| fonts.families().contains(&named)) { named } else { egui::FontFamily::Proportional };
                    let galley = ui.painter().layout_no_wrap(text.clone(), egui::FontId::new(*font_size as f32, family), egui::Color32::WHITE);
                    let kind = ElementKind::TextBox {
                        text: text.clone(), width: (galley.size().x as f64 + 4.).clamp(100., 1000000.), height: (galley.size().y as f64 + 4.).clamp(100., 1000000.),
                        format: TextFormat { font: font_family.clone(), size: *font_size, color: u32::from_be_bytes([0,color[0],color[1],color[2]]), ..Default::default() }, word_wrap: true, multiline: true,
                    };
                    element.transform.alpha *= color[3] as f64 / 255.;
                    element.kind = kind;
                }
                if original != element && let Some(control) = changes.control {
                    if let Some(field) = TextFieldState::from_kind(&element.kind) && let Err(error) = field.validate() { self.message(format!("Text box edit rejected: {error}")); return; }
                    match (&original.kind, &element.kind) {
                        (
                            ElementKind::Rectangle { fill: of, stroke: os, stroke_width: ow, .. }
                            | ElementKind::Ellipse { fill: of, stroke: os, stroke_width: ow, .. }
                            | ElementKind::Path { fill: of, stroke: os, stroke_width: ow, .. }
                            | ElementKind::PaintedPath { fill: of, stroke: os, stroke_width: ow, .. },
                            ElementKind::Rectangle { fill: nf, stroke: ns, stroke_width: nw, .. }
                            | ElementKind::Ellipse { fill: nf, stroke: ns, stroke_width: nw, .. }
                            | ElementKind::Path { fill: nf, stroke: ns, stroke_width: nw, .. }
                            | ElementKind::PaintedPath { fill: nf, stroke: ns, stroke_width: nw, .. },
                        ) => {
                            if nf != of {
                                self.fill = *nf;
                            }
                            if ns != os {
                                self.stroke = *ns;
                            }
                            if nw != ow {
                                self.stroke_width = *nw;
                            }
                        }
                        (ElementKind::Text { color: oc, .. }, ElementKind::Text { color: nc, .. })
                            if nc != oc =>
                        {
                            self.fill = *nc;
                        }
                        _ => {}
                    }
                    self.begin_property_edit(scope, control);
                    self.select_single_id(original.id.clone());
                    self.ensure_selected_key();
                    let layer_index = self.layer;
                    let frame = self.frame;
                    if let Some(key) = self
                        .symbol_mut()
                        .timeline
                        .layers
                        .get_mut(layer_index)
                        .and_then(|layer| layer.key_at_mut(frame))
                    {
                        let (elements, appearances) = (&mut key.elements, &mut key.appearances);
                        if let Some(current) =
                            elements.iter_mut().find(|current| current.id == original.id)
                        {
                            current.name = element.name;
                            current.transform = element.transform;
                            current.kind = element.kind;
                            current.instance_behavior = element.instance_behavior;
                            if let Some(appearance) = appearances
                                .iter_mut()
                                .find(|appearance| appearance.element_id == original.id)
                            {
                                appearance.sync_primary_paints_from_kinds(
                                    &original.kind,
                                    &current.kind,
                                );
                            }
                        }
                    }
                    self.project.upgrade_format_for_features();
                }
                if let Some(target_sym_id) = swap_to_symbol {
                    let _ = self.swap_instance_symbol(&target_sym_id);
                }
                if let Some(next_kind) = set_instance_behavior {
                    let _ = self.set_selected_instance_behavior(next_kind);
                }
                if duplicate_symbol_clicked {
                    let _ = self.duplicate_selected_instance_symbol();
                }
                if is_instance {
                    self.display_and_filters_sections_ui(ui, "props-mc", true, false);
                } else if is_text_box {
                    self.display_and_filters_sections_ui(ui, "props-text", false, false);
                }
                let is_vector_shape = matches!(
                    original.kind,
                    ElementKind::Rectangle { .. }
                        | ElementKind::Ellipse { .. }
                        | ElementKind::Path { .. }
                        | ElementKind::PaintedPath { .. }
                );
                if is_vector_shape {
                    ui.add_enabled_ui_semantic(self.selected_editable(), |ui| {
                        self.appearance_panel_ui(ui);
                    });
                }
                let is_video_element = matches!(original.kind, ElementKind::Video { .. });
                if is_video_element {
                    self.frame_video_section(ui);
                }
                let pose_3d = self.element_3d_state(&original.id);
                let has_3d_pose = pose_3d.translate_3d.iter().any(|v| v.abs() > 1e-6)
                    || pose_3d.rotate_3d.iter().any(|v| v.abs() > 1e-6);
                if matches!(self.tool, Tool::Translate3D | Tool::Rotate3D)
                    || (is_instance && has_3d_pose)
                {
                    self.movie_clip_3d_and_bone_inspector_ui(ui);
                }
                if matches!(self.tool, Tool::Bone | Tool::Bind) {
                    self.live_bone_properties(ui);
                    self.bone_inspector_section_ui(ui);
                }
                let has_warp_rig = self
                    .symbol()
                    .timeline
                    .layers
                    .get(self.layer)
                    .and_then(|l| l.key_at(self.frame))
                    .is_some_and(|k| k.asset_warp(&original.id).is_some());
                if self.tool == Tool::AssetWarp || has_warp_rig {
                    self.asset_warp_inspector_section_ui(ui, Some(&original.id));
                }
                if edit_symbol { self.enter_selected_symbol_in_place(); }
            } else {
                #[derive(Clone, Debug, PartialEq)]
                struct KeyframeMetaDraft {
                    label: String,
                    label_type: FrameLabelType,
                    tween: Option<Easing>,
                    tween_kind: TweenKind,
                    tween_scale: bool,
                    classic_rotate_dir: ClassicRotateDirection,
                    classic_rotate_turns: u32,
                    orient_to_path: bool,
                    sync_symbols: bool,
                    snap_to_guide: bool,
                }

                let mut doc_name = self.project.name.clone();
                let mut doc_width = self.project.width;
                let mut doc_height = self.project.height;
                let mut doc_background = self.project.background;
                let mut fps = self.project.fps;
                let mut frame_count = self.symbol().timeline.frame_count;
                let symbol_id = self.symbol_id().to_owned();
                let layer_id = self.symbol().timeline.layers[self.layer].id.clone();
                let layer = self.layer;
                let frame = self.frame;
                let frame_context = self.selected_frame_range().is_some();
                let explicit_frame_range = self.frame_range().is_some();
                let span_key_frame = active_span_key_frame(&self.symbol().timeline, layer, frame);
                let orig_key_draft = span_key_frame.and_then(|kf| {
                    self.symbol()
                        .timeline
                        .layers
                        .get(layer)
                        .and_then(|target| target.keyframes.iter().find(|k| k.frame == kf))
                        .map(|key| KeyframeMetaDraft {
                            label: key.label.clone(),
                            label_type: key.label_type,
                            tween: key.tween,
                            tween_kind: key.tween_kind,
                            tween_scale: key.tween_scale,
                            classic_rotate_dir: key.classic_rotate_dir,
                            classic_rotate_turns: key.classic_rotate_turns,
                            orient_to_path: key.orient_to_path,
                            sync_symbols: key.sync_symbols,
                            snap_to_guide: key.snap_to_guide,
                        })
                });
                let mut key_draft = orig_key_draft.clone();
                let original_tween =
                    frame_context.then(|| orig_key_draft.as_ref().map(|key| key.tween));
                let active_layer_editable = self.layer_editable();
                let has_range_ease_targets = self.has_selected_tween_ease_targets();
                let can_edit_selected_tween =
                    (active_layer_editable && span_key_frame.is_some()) || has_range_ease_targets;
                let mut clear_motion_scale = false;
                if !frame_context {
                let link_id = egui::Id::new("properties-stage-size-linked");
                inspector_section_with_trailing(ui, "Stage", true, section_action_side(), |ui| {
                changes.note(text_row(ui, "Name", &mut doc_name));
                let (mut width, mut height) = (doc_width as f64, doc_height as f64);
                let (old_width, old_height) = (width, height);
                let linked = ui.data(|d| d.get_temp::<bool>(link_id).unwrap_or(false));
                for response in numeric_pair(ui, ["W", "H"], [&mut width, &mut height], 1. ..=8192., 1.) {
                    changes.note(response);
                }
                if linked && old_width > 0. && old_height > 0. {
                    if width != old_width { height = (width * old_height / old_width).round().clamp(1., 8192.); }
                    else if height != old_height { width = (height * old_width / old_height).round().clamp(1., 8192.); }
                }
                doc_width = width.round() as u32; doc_height = height.round() as u32;
                let bg_resp = color_row(ui, "background", "", "Background", &mut doc_background);
                if !bg_resp.changed() {
                    super::dialog_helpers::track_rgba_popup(ui.ctx(), bg_resp.id);
                }
                changes.note(bg_resp);
                }, |ui| section_link_toggle(ui, link_id, "Constrain stage proportions"));
                }
                if frame_context {
                    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
                    enum FrameTweenChoice {
                        None,
                        Motion,
                        Classic,
                        Shape,
                    }
                    impl FrameTweenChoice {
                        const ALL: [(Self, &'static str); 4] = [
                            (Self::None, "None"),
                            (Self::Motion, "Motion"),
                            (Self::Classic, "Classic"),
                            (Self::Shape, "Shape"),
                        ];
                        fn label(self) -> &'static str {
                            match self {
                                Self::None => "None",
                                Self::Motion => "Motion",
                                Self::Classic => "Classic",
                                Self::Shape => "Shape",
                            }
                        }
                    }

                    let range = self.selected_frame_range();
                    let subtitle = range
                        .map(|(start, end, layers)| {
                            format!(
                                "Frames {}–{} · {} layer{}",
                                start + 1,
                                end + 1,
                                layers,
                                if layers == 1 { "" } else { "s" }
                            )
                        })
                        .unwrap_or_default();
                    let motion = self.motion_tween_span();
                    match &motion {
                        Some(span) => {
                            ui.add(TypeHeader {
                                icon: i16::TWEEN_MOTION,
                                title: "Motion tween",
                                subtitle: &format!("Layer \"{}\" · {}", span.layer_name, span.frame_label()),
                            });
                        }
                        None => {
                            ui.add(TypeHeader {
                                icon: i16::FRAME,
                                title: "Frame",
                                subtitle: &subtitle,
                            });
                        }
                    }

                    // 1) Frame section (top): <Frame Label> + Label type (Name | Comment | Anchor).
                    inspector_section(ui, "Frame", |ui| {
                        let can_edit_frame_key = active_layer_editable && span_key_frame.is_some();
                        ui.add_enabled_ui_semantic(can_edit_frame_key, |ui| {
                            const LABEL_TYPES: [(FrameLabelType, &str); 3] = [
                                (FrameLabelType::Name, "Name"),
                                (FrameLabelType::Comment, "Comment"),
                                (FrameLabelType::Anchor, "Anchor"),
                            ];
                            if let Some(key) = key_draft.as_mut() {
                                let w = ui.available_width();
                                let mut lbl_resp = ui.add(
                                    nf::TextField::new(&mut key.label, "<Frame Label>")
                                        .prefix("Name")
                                        .width(w),
                                );
                                lbl_resp.id = nf::TextField::edit_id(lbl_resp.id);
                                lbl_resp.widget_info(|| {
                                    let mut info = egui::WidgetInfo::text_edit(
                                        ui.is_enabled(),
                                        &key.label,
                                        &key.label,
                                        "<Frame Label>",
                                    );
                                    info.label = Some("Frame label".into());
                                    info
                                });
                                changes.note(lbl_resp);

                                changes.note(select_row(
                                    ui,
                                    "Label type",
                                    "frame-label-type",
                                    &mut key.label_type,
                                    &LABEL_TYPES,
                                ));
                            } else {
                                let mut empty_label = String::new();
                                let w = ui.available_width();
                                let mut lbl_resp = ui.add(
                                    nf::TextField::new(&mut empty_label, "<Frame Label>")
                                        .prefix("Name")
                                        .width(w),
                                );
                                lbl_resp.id = nf::TextField::edit_id(lbl_resp.id);
                                lbl_resp.widget_info(|| {
                                    let mut info = egui::WidgetInfo::text_edit(
                                        ui.is_enabled(),
                                        &empty_label,
                                        &empty_label,
                                        "<Frame Label>",
                                    );
                                    info.label = Some("Frame label".into());
                                    info
                                });
                                let mut placeholder_label_type = FrameLabelType::Name;
                                let _ = select_row(
                                    ui,
                                    "Label type",
                                    "frame-label-type",
                                    &mut placeholder_label_type,
                                    &LABEL_TYPES,
                                );
                            }
                        });
                    });

                    // 2) Tween section: Classic Flash controls always rendered (Tween + Scale, Ease + preset + Edit…,
                    // Rotate + times, Orient to path / Sync / Snap), semantically enabled/disabled per tween kind.
                    let range_first_easing = has_range_ease_targets.then(|| {
                        let live_tl = &self.symbol().timeline;
                        self.target_tween_spans()
                            .into_iter()
                            .find_map(|(l_idx, starts)| {
                                let l = live_tl.layers.get(l_idx)?;
                                starts.into_iter().find_map(|st| {
                                    l.keyframes
                                        .iter()
                                        .find(|k| k.frame == st)
                                        .and_then(|k| k.tween)
                                })
                            })
                    }).flatten();

                    let cur_tween_choice = if motion.is_some() {
                        FrameTweenChoice::Motion
                    } else if let Some(k) = key_draft.as_ref()
                        && k.tween.is_some()
                    {
                        match k.tween_kind {
                            TweenKind::Motion => FrameTweenChoice::Motion,
                            TweenKind::Classic => FrameTweenChoice::Classic,
                            TweenKind::Shape => FrameTweenChoice::Shape,
                        }
                    } else {
                        FrameTweenChoice::None
                    };

                    let motion_rot_span = (cur_tween_choice == FrameTweenChoice::Motion)
                        .then(|| {
                            if let Some(sp) = &motion {
                                return Some(sp.clone());
                            }
                            let kf = span_key_frame?;
                            let live_tl = &self.symbol().timeline;
                            let live_layer = live_tl.layers.get(layer)?;
                            let live_key = live_layer.keyframes.iter().find(|k| k.frame == kf)?;
                            let el_id = self
                                .selected_motion_element(&live_layer.id)
                                .or_else(|| live_key.elements.first().map(|e| e.id.clone()))?;
                            let span_end = live_layer
                                .keyframes
                                .iter()
                                .filter(|k| k.frame > kf && k.keyed_properties.is_none())
                                .map(|k| k.frame)
                                .min()
                                .or(live_layer.properties.end_frame)
                                .unwrap_or(live_tl.frame_count)
                                .max(kf + 1);
                            Some(super::ease::TweenSpan {
                                layer_id: live_layer.id.clone(),
                                layer_name: live_layer.name.clone(),
                                kind: TweenKind::Motion,
                                motion_element: Some(el_id.clone()),
                                start: kf,
                                end: span_end,
                                easing: live_key.motion_easing_for(&el_id),
                                property_eases: Vec::new(),
                            })
                        })
                        .flatten();
                    let motion_rot_info = motion_rot_span
                        .as_ref()
                        .map(|sp| self.motion_rotation(sp));

                    #[derive(Clone)]
                    enum PendingMotionFlag {
                        Orient(super::ease::TweenSpan, bool),
                        Sync(super::ease::TweenSpan, bool),
                        Snap(super::ease::TweenSpan, bool),
                    }

                    let mut pending_tween_choice: Option<FrameTweenChoice> = None;
                    let mut pending_ease_edit: Option<(Easing, Option<egui::Id>)> = None;
                    let mut pending_motion_rotate: Option<(
                        super::ease::TweenSpan,
                        ClassicRotateDirection,
                        u32,
                        Option<egui::Id>,
                    )> = None;
                    let mut pending_motion_flag: Option<PendingMotionFlag> = None;
                    let mut open_ease_panel = false;

                    inspector_section(ui, "Tween", |ui| {
                        let is_motion_or_classic = matches!(
                            cur_tween_choice,
                            FrameTweenChoice::Classic | FrameTweenChoice::Motion
                        );
                        let can_edit_span_props =
                            active_layer_editable && span_key_frame.is_some() && is_motion_or_classic;

                        // Row 1: Tween selector (None, Motion, Classic, Shape) + [x] Scale on the same row.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::s2();
                            let select_w = (ui.available_width()
                                - checkbox_width(ui, "Scale")
                                - space::s2())
                            .max(0.0);
                            ui.add_enabled_ui_semantic(can_edit_selected_tween, |ui| {
                                nf::Select::new("frame-tween-kind", cur_tween_choice.label())
                                    .prefix("Tween")
                                .width(select_w)
                                .show(ui, |ui| {
                                    for (choice, label) in FrameTweenChoice::ALL {
                                        if ui
                                            .add(
                                                MenuItem::new(label)
                                                    .checked(choice == cur_tween_choice),
                                            )
                                            .clicked()
                                        {
                                            if choice != cur_tween_choice {
                                                pending_tween_choice = Some(choice);
                                            }
                                            ui.close();
                                        }
                                    }
                                });
                            });
                            let motion_has_scale_keys = cur_tween_choice == FrameTweenChoice::Motion
                                && span_key_frame.is_some_and(|kf| {
                                    let live_layer = &self.symbol().timeline.layers[layer];
                                    let next_ord = live_layer
                                        .keyframes
                                        .iter()
                                        .filter(|k| k.frame > kf && k.keyed_properties.is_none())
                                        .map(|k| k.frame)
                                        .min();
                                    live_layer.keyframes.iter().any(|k| {
                                        k.frame > kf
                                            && next_ord.is_none_or(|end| k.frame < end)
                                            && k.keyed_properties.as_ref().is_some_and(|props| {
                                                props.contains(&TweenProperty::ScaleX)
                                                    || props.contains(&TweenProperty::ScaleY)
                                            })
                                    })
                                });
                            ui.add_enabled_ui_semantic(can_edit_span_props, |ui| {
                                if can_edit_span_props
                                    && let Some(key) = key_draft.as_mut()
                                {
                                    if cur_tween_choice == FrameTweenChoice::Motion {
                                        let mut scale_val = motion_has_scale_keys || key.tween_scale;
                                        let r_scale =
                                            ui.add(nf::Checkbox::new(&mut scale_val, "Scale"));
                                        if r_scale.changed() {
                                            clear_motion_scale = !scale_val;
                                            key.tween_scale = scale_val;
                                            changes.note(r_scale);
                                        }
                                    } else {
                                        changes.note(ui.add(nf::Checkbox::new(
                                            &mut key.tween_scale,
                                            "Scale",
                                        )));
                                    }
                                } else {
                                    let mut scale_placeholder =
                                        key_draft.as_ref().is_none_or(|k| k.tween_scale);
                                    ui.add(nf::Checkbox::new(&mut scale_placeholder, "Scale"));
                                }
                            });
                        });

                        // Row 2: Ease (-100..=100 in/out + preset curve) + Edit… button (always rendered).
                        let active_easing = motion
                            .as_ref()
                            .map(|sp| sp.easing)
                            .or_else(|| key_draft.as_ref().and_then(|k| k.tween))
                            .or(range_first_easing);
                        let can_edit_ease = can_edit_selected_tween
                            && (cur_tween_choice != FrameTweenChoice::None
                                || has_range_ease_targets);
                        let cur_ease = active_easing.unwrap_or(Easing::Linear);
                        let (mut ease_val, ease_unit) = match cur_ease {
                            Easing::Linear => (0.0, ""),
                            Easing::EaseIn => (-100.0, "(in)"),
                            Easing::EaseOut => (100.0, "(out)"),
                            Easing::Flash { acceleration } if acceleration < 0.0 => {
                                (acceleration, "(in)")
                            }
                            Easing::Flash { acceleration } if acceleration > 0.0 => {
                                (acceleration, "(out)")
                            }
                            Easing::Flash { acceleration } => (acceleration, ""),
                            Easing::EaseInOut
                            | Easing::Bounce
                            | Easing::Elastic
                            | Easing::CubicBezier { .. } => (0.0, "(custom)"),
                        };
                        let preset_label = match cur_ease {
                            Easing::Linear => "Linear",
                            Easing::EaseIn => "Ease in",
                            Easing::EaseOut => "Ease out",
                            Easing::EaseInOut => "Ease in/out",
                            Easing::Bounce => "Bounce",
                            Easing::Elastic => "Elastic",
                            Easing::CubicBezier { .. } => "Custom curve",
                            Easing::Flash { .. } => "Flash ease",
                        };
                        ui.add_enabled_ui_semantic(can_edit_ease, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = space::s2();
                                // Budget: Edit… hugs its label, the Ease field and the preset
                                // select share the rest of the row.
                                let edit_w = button_width(ui, "Edit…");
                                let rem = (ui.available_width() - edit_w - space::s2()).max(0.0);
                                let field_w = ((rem - space::s2()) * 0.5).max(0.0);
                                let preset_w = (rem - field_w - space::s2()).max(0.0);
                                let r_ease = ui.add(
                                    nf::Field::new(&mut ease_val, "Ease")
                                        .prefix("Ease")
                                        .unit(ease_unit)
                                        .decimals(0)
                                        .range(-100.0..=100.0)
                                        .stepper()
                                        .width(field_w),
                                );
                                if can_edit_ease && r_ease.changed() {
                                    pending_ease_edit = Some((
                                        Easing::Flash {
                                            acceleration: ease_val.round().clamp(-100.0, 100.0),
                                        },
                                        Some(r_ease.id),
                                    ));
                                }
                                let custom_default =
                                    if let curve @ Easing::CubicBezier { .. } = cur_ease {
                                        curve
                                    } else {
                                        Easing::CubicBezier {
                                            x1: 0.25,
                                            y1: 0.1,
                                            x2: 0.25,
                                            y2: 1.0,
                                        }
                                    };
                                let flash_default =
                                    if let flash @ Easing::Flash { .. } = cur_ease {
                                        flash
                                    } else {
                                        Easing::Flash { acceleration: 0.0 }
                                    };
                                let presets = [
                                    (Easing::Linear, "Linear"),
                                    (Easing::EaseIn, "Ease in"),
                                    (Easing::EaseOut, "Ease out"),
                                    (Easing::EaseInOut, "Ease in/out"),
                                    (Easing::Bounce, "Bounce"),
                                    (Easing::Elastic, "Elastic"),
                                    (custom_default, "Custom curve"),
                                    (flash_default, "Flash ease"),
                                ];
                                let (r_preset, _) =
                                    nf::Select::new("frame-ease-preset", preset_label)
                                        .width(preset_w)
                                        .show(ui, |ui| {
                                            for (pe, plabel) in presets {
                                                if ui
                                                    .add(
                                                        MenuItem::new(plabel)
                                                            .checked(plabel == preset_label),
                                                    )
                                                    .clicked()
                                                {
                                                    if can_edit_ease && pe != cur_ease {
                                                        pending_ease_edit = Some((pe, None));
                                                    }
                                                    ui.close();
                                                }
                                            }
                                        });
                                let _ = r_preset;
                                if ui.add(nf::Button::new("Edit…").width(edit_w)).clicked()
                                    && can_edit_ease
                                {
                                    open_ease_panel = true;
                                }
                            });
                        });

                        // Row 3: Rotate (Auto | None | CW | CCW) + times (0..=MAX_ROTATE_TURNS) — always rendered.
                        let motion_rot_dir_key = egui::Id::new((
                            "frame-motion-rotate-dir",
                            &symbol_id,
                            &layer_id,
                            span_key_frame,
                        ));
                        let motion_el_id = motion_rot_span
                            .as_ref()
                            .and_then(|sp| sp.motion_element.as_deref());
                        let span_key_snapshot = key_draft.as_ref().map(|k| {
                            let (orient, sync, snap) = if cur_tween_choice
                                == FrameTweenChoice::Motion
                                && let Some(el_id) = motion_el_id
                                && let Some(live_key) = span_key_frame.and_then(|kf| {
                                    self.symbol()
                                        .timeline
                                        .layers
                                        .get(layer)
                                        .and_then(|l| l.keyframes.iter().find(|lk| lk.frame == kf))
                                })
                            {
                                (
                                    live_key.motion_orient_to_path_for(el_id),
                                    live_key.motion_sync_symbols_for(el_id),
                                    live_key.motion_snap_to_guide_for(el_id),
                                )
                            } else {
                                (k.orient_to_path, k.sync_symbols, k.snap_to_guide)
                            };
                            (
                                k.classic_rotate_dir,
                                k.classic_rotate_turns,
                                orient,
                                sync,
                                snap,
                            )
                        });
                        let (old_direction, old_turns_u32) = match cur_tween_choice {
                            FrameTweenChoice::Motion => {
                                if let Some((m_turns, m_cw)) = motion_rot_info
                                    && m_turns > 0
                                {
                                    (
                                        if m_cw {
                                            ClassicRotateDirection::Cw
                                        } else {
                                            ClassicRotateDirection::Ccw
                                        },
                                        m_turns,
                                    )
                                } else if let Some(saved_dir) = ui.data(|d| {
                                    d.get_temp::<ClassicRotateDirection>(motion_rot_dir_key)
                                }) {
                                    (saved_dir, 0)
                                } else if let Some((k_dir, k_turns, ..)) = span_key_snapshot
                                    && !k_dir.is_default()
                                {
                                    (k_dir, k_turns)
                                } else {
                                    (ClassicRotateDirection::Auto, 0)
                                }
                            }
                            FrameTweenChoice::Classic => span_key_snapshot.map_or(
                                (ClassicRotateDirection::Auto, 0),
                                |(k_dir, k_turns, ..)| (k_dir, k_turns),
                            ),
                            FrameTweenChoice::None | FrameTweenChoice::Shape => {
                                (ClassicRotateDirection::Auto, 0)
                            }
                        };
                        let mut direction = old_direction;
                        let mut turns = old_turns_u32 as f64;
                        let can_edit_turns = can_edit_span_props
                            && matches!(
                                old_direction,
                                ClassicRotateDirection::Cw | ClassicRotateDirection::Ccw
                            );
                        let dir_label = direction.label();
                        let (mut r_dir, r_turns) = two_column_row(
                            ui,
                            |ui, width| {
                                ui.add_enabled_ui_semantic(can_edit_span_props, |ui| {
                                    let (response, _) =
                                        nf::Select::new("classic-direction", dir_label)
                                            .prefix("Rotate")
                                            .width(width)
                                            .show(ui, |ui| {
                                                for dir in ClassicRotateDirection::ALL {
                                                    if ui
                                                        .add(
                                                            MenuItem::new(dir.label())
                                                                .checked(direction == dir),
                                                        )
                                                        .clicked()
                                                    {
                                                        direction = dir;
                                                        ui.close();
                                                    }
                                                }
                                            });
                                    response
                                })
                                .inner
                            },
                            |ui, width| {
                                ui.add_enabled_ui_semantic(can_edit_turns, |ui| {
                                    ui.add(
                                        nf::Field::new(&mut turns, "times")
                                            .unit("times")
                                            .decimals(0)
                                            .range(0.0..=(Keyframe::MAX_ROTATE_TURNS as f64))
                                            .stepper()
                                            .width(width),
                                    )
                                })
                                .inner
                            },
                        );
                        if can_edit_span_props {
                            let next_turns =
                                (turns.round().max(0.0) as u32).min(Keyframe::MAX_ROTATE_TURNS);
                            if cur_tween_choice == FrameTweenChoice::Motion {
                                if direction != old_direction {
                                    ui.data_mut(|d| d.insert_temp(motion_rot_dir_key, direction));
                                    if let Some(ref m_span) = motion_rot_span
                                        && m_span.end > m_span.start + 1
                                        && (old_turns_u32 > 0
                                            || span_key_snapshot
                                                .is_some_and(|(k_dir, ..)| !k_dir.is_default()))
                                    {
                                        let next_span_turns = match direction {
                                            ClassicRotateDirection::Auto
                                            | ClassicRotateDirection::None => 0,
                                            ClassicRotateDirection::Cw
                                            | ClassicRotateDirection::Ccw => old_turns_u32,
                                        };
                                        pending_motion_rotate = Some((
                                            m_span.clone(),
                                            direction,
                                            next_span_turns,
                                            None,
                                        ));
                                    } else if m_span_is_single_frame(&motion_rot_span)
                                        && let Some(key) = key_draft.as_mut()
                                    {
                                        key.classic_rotate_dir = direction;
                                        r_dir.mark_changed();
                                        changes.note(r_dir);
                                    }
                                } else if can_edit_turns && r_turns.changed() {
                                    if let Some(ref m_span) = motion_rot_span
                                        && m_span.end > m_span.start + 1
                                    {
                                        pending_motion_rotate = Some((
                                            m_span.clone(),
                                            direction,
                                            next_turns,
                                            Some(r_turns.id),
                                        ));
                                    } else if let Some(key) = key_draft.as_mut() {
                                        key.classic_rotate_turns = next_turns;
                                        changes.note(r_turns);
                                    }
                                }
                            } else if let Some(key) = key_draft.as_mut() {
                                if can_edit_turns && r_turns.changed() {
                                    key.classic_rotate_turns = next_turns;
                                }
                                if direction != old_direction {
                                    key.classic_rotate_dir = direction;
                                    r_dir.mark_changed();
                                }
                                changes.note(r_dir);
                                changes.note(r_turns);
                            }
                        }

                        // Row 4: [ ] Orient to path · [ ] Sync · [ ] Snap — always rendered.
                        ui.add_enabled_ui_semantic(can_edit_span_props, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if can_edit_span_props
                                    && cur_tween_choice == FrameTweenChoice::Motion
                                    && let Some(ref m_span) = motion_rot_span
                                {
                                    let (mut orient_v, mut sync_v, mut snap_v) = span_key_snapshot
                                        .map_or((false, false, false), |(_, _, o, sy, sn)| {
                                            (o, sy, sn)
                                        });
                                    if ui
                                        .add(nf::Checkbox::new(&mut orient_v, "Orient to path"))
                                        .changed()
                                    {
                                        pending_motion_flag = Some(PendingMotionFlag::Orient(
                                            m_span.clone(),
                                            orient_v,
                                        ));
                                    }
                                    if ui
                                        .add(nf::Checkbox::new(&mut sync_v, "Sync"))
                                        .changed()
                                    {
                                        pending_motion_flag =
                                            Some(PendingMotionFlag::Sync(m_span.clone(), sync_v));
                                    }
                                    if ui
                                        .add(nf::Checkbox::new(&mut snap_v, "Snap"))
                                        .changed()
                                    {
                                        pending_motion_flag =
                                            Some(PendingMotionFlag::Snap(m_span.clone(), snap_v));
                                    }
                                } else if can_edit_span_props
                                    && let Some(key) = key_draft.as_mut()
                                {
                                    changes.note(ui.add(nf::Checkbox::new(
                                        &mut key.orient_to_path,
                                        "Orient to path",
                                    )));
                                    changes.note(
                                        ui.add(nf::Checkbox::new(&mut key.sync_symbols, "Sync")),
                                    );
                                    changes.note(
                                        ui.add(nf::Checkbox::new(&mut key.snap_to_guide, "Snap")),
                                    );
                                } else {
                                    let (mut orient_v, mut sync_v, mut snap_v) =
                                        if is_motion_or_classic {
                                            span_key_snapshot.map_or(
                                                (false, false, false),
                                                |(_, _, o, sy, sn)| (o, sy, sn),
                                            )
                                        } else {
                                            (false, false, false)
                                        };
                                    ui.add(nf::Checkbox::new(&mut orient_v, "Orient to path"));
                                    ui.add(nf::Checkbox::new(&mut sync_v, "Sync"));
                                    ui.add(nf::Checkbox::new(&mut snap_v, "Snap"));
                                }
                            });
                        });
                    });

                    // 3) Frame actions section (secondary, below Classic Flash Frame & Tween controls).
                    inspector_section(ui, "Frame actions", |ui| {
                        let frame_act_sc = self.tooltip_sc(crate::commands::CommandId::WindowActions);
                        let mut frame_act_btn = nf::Button::new("Frame script…");
                        if let Some(sc) = frame_act_sc.as_deref() {
                            frame_act_btn = frame_act_btn.shortcut(sc);
                        }
                        if ui.add(frame_act_btn).clicked() {
                            self.open_frame_actions();
                        }
                        let include_scripts_resp = ui.add(nf::Checkbox::new(
                            &mut self.timeline_edit.include_scripts,
                            "Include frame scripts",
                        ));
                        nf::tooltip(
                            include_scripts_resp,
                            "Include frame scripts in frame copy, move, insert and remove operations (script collisions are rejected)",
                            None,
                        );
                    });

                    if open_ease_panel {
                        self.show_panel(crate::workspace::PanelId::Ease);
                    }
                    if let Some(choice) = pending_tween_choice {
                        match choice {
                            FrameTweenChoice::None => self.remove_tween(),
                            FrameTweenChoice::Motion => self.create_tween(TweenKind::Motion),
                            FrameTweenChoice::Classic => self.create_tween(TweenKind::Classic),
                            FrameTweenChoice::Shape => self.create_tween(TweenKind::Shape),
                        }
                        return;
                    }
                    if let Some((next_ease, control)) = pending_ease_edit {
                        if let Some(span) = &motion
                            && !explicit_frame_range
                        {
                            self.set_selected_motion_tween_ease(span, next_ease, control);
                        } else {
                            self.set_selected_tween_ease(next_ease, control);
                        }
                        return;
                    }
                    if let Some((m_span, next_dir, next_turns, control)) = pending_motion_rotate {
                        self.apply_motion_frame_rotation(&m_span, next_dir, next_turns, control);
                        return;
                    }
                    if let Some(flag_edit) = pending_motion_flag {
                        match flag_edit {
                            PendingMotionFlag::Orient(m_span, on) => {
                                self.set_orient_to_path(&m_span, on);
                            }
                            PendingMotionFlag::Sync(m_span, on) => {
                                self.set_motion_sync_symbols(&m_span, on);
                            }
                            PendingMotionFlag::Snap(m_span, on) => {
                                self.set_motion_snap_to_guide(&m_span, on);
                            }
                        }
                        return;
                    }
                    if let Some(span) = &motion {
                        self.motion_tween_properties(ui, span);
                    }
                    self.frame_sound_section(ui);
                    self.frame_video_section(ui);
                } else {
                    let live_tl = &self.symbol().timeline;
                    let min = live_tl
                        .layers
                        .iter()
                        .flat_map(|l| &l.keyframes)
                        .map(|k| k.frame + 1)
                        .chain(live_tl.scripts.iter().map(|s| s.frame + 1))
                        .chain(live_tl.layers.iter().filter_map(|l| l.properties.end_frame))
                        .max()
                        .unwrap_or(1);
                    inspector_section(ui, "Playback", |ui| {
                        let (fps_response, frames_response) = two_column_row(
                            ui,
                            |ui, width| {
                                ui.add(
                                    nf::DragField::new(&mut fps, "FPS")
                                        .prefix("FPS")
                                        .range(1..=1000)
                                        .speed(0.25)
                                        .width(width),
                                )
                            },
                            |ui, width| {
                                ui.add(
                                    nf::DragField::new(&mut frame_count, "Frames")
                                        .prefix("Frames")
                                        .range(min..=1_000_000.max(min))
                                        .speed(0.25)
                                        .width(width),
                                )
                            },
                        );
                        changes.note(fps_response);
                        changes.note(frames_response);
                    });
                    inspector_section(ui, "Publish", |ui| {
                        const SCRIPT_OPTIONS: [(ScriptLanguage, &str); 5] = [
                            (ScriptLanguage::ActionScript3, "ActionScript 3.0"),
                            (ScriptLanguage::ActionScript2, "ActionScript 2.0"),
                            (ScriptLanguage::ActionScript1, "ActionScript 1.0"),
                            (ScriptLanguage::TypeScript, "TypeScript"),
                            (ScriptLanguage::JavaScript, "JavaScript"),
                        ];
                        let publish = &self.workspace.publish;
                        let target = match (publish.html5_enabled, publish.swf_enabled) {
                            (true, true) => "HTML5 · Flash Movie (SWF)",
                            (false, true) => "Flash Movie (SWF)",
                            _ => "HTML5 · Rust / WebAssembly",
                        };
                        ui.add(Badge::new(target, BadgeType::Accent));
                        let mut current_lang = self.project.effective_script_language();
                        if select_row(
                            ui,
                            "Script",
                            "doc-publish-script",
                            &mut current_lang,
                            &SCRIPT_OPTIONS,
                        )
                        .changed()
                        {
                            self.set_project_script_language(current_lang);
                        }
                        let effective_lang = self.project.effective_script_language();
                        // The option starts at the left edge (v3 form grid): indented by the label
                        // column, its longest label ran past the panel.
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = space::s2();
                            if let Some(compat) = effective_lang.compatible_language() {
                                let mut also = self.project.also_compile_compatible_scripts;
                                let label = format!("Also compile {}", compat.display_label());
                                if ui.add(nf::Checkbox::new(&mut also, &label)).changed() {
                                    self.set_also_compile_compatible_scripts(also);
                                }
                            } else {
                                let mut unchecked = false;
                                let resp = ui.add_enabled_semantic(
                                    false,
                                    nf::Checkbox::new(
                                        &mut unchecked,
                                        "Also compile compatible languages",
                                    ),
                                );
                                crate::ui_icons::hover_tooltip(
                                    resp,
                                    "",
                                    None,
                                    Some("ActionScript 3.0 has no compatible language"),
                                );
                            }
                        });
                        if let Some((is_warning, msg)) = self
                            .project
                            .foreign_script_counts_for(
                                effective_lang,
                                self.project.also_compile_compatible_scripts,
                            )
                            .count_message()
                        {
                            let w = ui.available_width();
                            let im = if is_warning {
                                nf::InlineMessage::warning(&msg)
                            } else {
                                nf::InlineMessage::info(&msg)
                            };
                            ui.add(im.width(w));
                        }
                        // §4: "Publish settings…"; publishing itself is File ▸ Publish and the top-bar Publish button.
                        if ui.add(nf::Button::ghost("Publish settings…")).clicked() {
                            self.open_publish_settings();
                        }
                    });
                    // Open by default (v3 `Properties — Document`): one row per colour keeps it short.
                    self.used_colours_section_ui(ui, true);
                }
                let edited_tween = frame_context.then(|| key_draft.as_ref().map(|key| key.tween));
                let mut handled_range_easing = false;
                if original_tween != edited_tween
                    && (explicit_frame_range
                        || original_tween
                            .flatten()
                            .is_some_and(|tween| tween.is_some()))
                    && let Some(control) = changes.control
                {
                    match edited_tween.flatten().flatten() {
                        Some(ease) => {
                            self.set_selected_tween_ease(ease, Some(control));
                        }
                        None => self.remove_tween(),
                    }
                    handled_range_easing = true;
                }
                let draft_changed = doc_name != self.project.name
                    || doc_width != self.project.width
                    || doc_height != self.project.height
                    || fps != self.project.fps
                    || doc_background != self.project.background
                    || frame_count != self.symbol().timeline.frame_count
                    || key_draft != orig_key_draft;
                if !handled_range_easing
                    && (draft_changed || clear_motion_scale)
                    && let Some(control) = changes.control
                {
                    self.begin_property_edit(scope, control);
                    self.project.name = doc_name;
                    self.project.width = doc_width;
                    self.project.height = doc_height;
                    self.project.fps = fps;
                    self.project.background = doc_background;
                    let sync_will_turn_on = span_key_frame.is_some_and(|kf| {
                        key_draft.as_ref().is_some_and(|changed| {
                            changed.sync_symbols
                                && self
                                    .project
                                    .symbol(&symbol_id)
                                    .and_then(|s| s.timeline.layers.iter().find(|l| l.id == layer_id))
                                    .filter(|l| l.visible && !l.locked)
                                    .and_then(|l| l.keyframes.iter().find(|k| k.frame == kf))
                                    .is_some_and(|k| !k.sync_symbols)
                        })
                    });
                    let project_snapshot = sync_will_turn_on.then(|| self.project.clone());
                    if let Some(symbol) = self.project.symbol_mut(&symbol_id) {
                        let timeline = &mut symbol.timeline;
                        let min = timeline
                            .layers
                            .iter()
                            .flat_map(|l| &l.keyframes)
                            .map(|k| k.frame + 1)
                            .chain(timeline.scripts.iter().map(|s| s.frame + 1))
                            .chain(
                                timeline
                                    .layers
                                    .iter()
                                    .filter_map(|l| l.properties.end_frame),
                            )
                            .max()
                            .unwrap_or(1);
                        timeline.frame_count = frame_count.max(min);
                        if let Some(target) = timeline.layers.iter_mut().find(|l| l.id == layer_id)
                        {
                            if target.visible
                                && !target.locked
                                && let Some(kf) = span_key_frame
                                && let Some(changed) = key_draft.as_ref()
                            {
                                let mut sync_turned_on = false;
                                if let Some(key) =
                                    target.keyframes.iter_mut().find(|k| k.frame == kf)
                                {
                                    sync_turned_on = !key.sync_symbols && changed.sync_symbols;
                                    let orient_changed =
                                        key.orient_to_path != changed.orient_to_path;
                                    let sync_changed = key.sync_symbols != changed.sync_symbols;
                                    let snap_changed = key.snap_to_guide != changed.snap_to_guide;
                                    key.label = changed.label.clone();
                                    key.label_type = changed.label_type;
                                    key.tween = changed.tween;
                                    key.orient_to_path = changed.orient_to_path;
                                    key.snap_to_guide = changed.snap_to_guide;
                                    key.sync_symbols = changed.sync_symbols;
                                    if orient_changed || sync_changed || snap_changed {
                                        for track in &mut key.motion_tracks {
                                            if orient_changed {
                                                track.orient_to_path = None;
                                            }
                                            if sync_changed {
                                                track.sync_symbols = None;
                                            }
                                            if snap_changed {
                                                track.snap_to_guide = None;
                                            }
                                        }
                                        key.motion_tracks.retain(|track| !track.is_noop());
                                    }
                                }
                                let next_ord_frame = target
                                    .keyframes
                                    .iter()
                                    .filter(|k| k.frame > kf && k.keyed_properties.is_none())
                                    .map(|k| k.frame)
                                    .min();
                                if clear_motion_scale {
                                    target.keyframes.retain_mut(|key| {
                                        key.frame <= kf
                                            || next_ord_frame.is_some_and(|end| key.frame >= end)
                                            || clear_motion_scale_at_key(key)
                                    });
                                }
                                target.normalize_motion_keys();
                                if changed.tween.is_some()
                                    && matches!(
                                        changed.tween_kind,
                                        TweenKind::Classic | TweenKind::Motion
                                    )
                                    && let Some(key) =
                                        target.keyframes.iter_mut().find(|k| k.frame == kf)
                                {
                                    key.classic_rotate_turns = changed.classic_rotate_turns;
                                    key.classic_rotate_dir = changed.classic_rotate_dir;
                                    key.tween_scale = changed.tween_scale;
                                }
                                if sync_turned_on
                                    && let Some(ref snapshot) = project_snapshot
                                {
                                    let end_frame = next_ord_frame
                                        .unwrap_or_else(|| timeline.frame_count.saturating_sub(1));
                                    neoflash_core::sync_layer_symbols(
                                        snapshot,
                                        target,
                                        kf,
                                        end_frame,
                                    );
                                }
                            }
                            if matches!(
                                key_draft.as_ref().and_then(|k| k.tween),
                                Some(Easing::Flash { .. })
                            ) {
                                self.project.format_version = self.project.format_version.max(5);
                            }
                        }
                    }
                    self.project.upgrade_format_for_features();
                    self.normalize_selection();
                }
            }
        });
        self.end_property_interaction(ctx);
    }
}

impl Editor {
    /// Icon, title and subtitle of the Properties type header for one object.
    fn object_header(&self, element: &Element) -> (neoflash_ui::Icon, String, String) {
        let layer = self
            .selection
            .targets
            .first()
            .and_then(|target| {
                self.symbol()
                    .timeline
                    .layers
                    .iter()
                    .find(|l| l.id == target.layer)
            })
            .map(|l| format!("layer “{}”", l.name))
            .unwrap_or_default();
        let (icon, title) = match &element.kind {
            ElementKind::Rectangle { .. } => (i16::RECT, "Rectangle"),
            ElementKind::Ellipse { .. } => (i16::OVAL, "Oval"),
            ElementKind::Text { .. } => (i16::TEXT, "Text"),
            ElementKind::TextBox { .. } => (i16::TEXT, "Text box"),
            ElementKind::Video { .. } => (i16::VIDEO, "Video"),
            ElementKind::Bitmap { .. } => (i16::BITMAP, "Bitmap"),
            ElementKind::Path { .. } => (i16::PEN, "Vector path"),
            ElementKind::PaintedPath { .. } => (i16::BRUSH, "Painted path"),
            ElementKind::Instance { symbol_id, .. } => {
                let symbol = self.project.symbol(symbol_id);
                let eff_kind = element.instance_behavior.or_else(|| symbol.map(|s| s.kind));
                let (icon, title) = match eff_kind {
                    Some(SymbolKind::Graphic) => (i16::GRAPHIC, "Graphic"),
                    Some(SymbolKind::Button) => (i16::BUTTON_SYMBOL, "Button"),
                    _ => (i16::MOVIECLIP, "Movie clip"),
                };
                let name = symbol.map(|s| s.name.as_str()).unwrap_or("Missing");
                return (icon, title.into(), format!("Instance of “{name}”"));
            }
        };
        let subtitle = if layer.is_empty() {
            "Drawing object".to_owned()
        } else {
            format!("Drawing object · {layer}")
        };
        (icon, title.into(), subtitle)
    }

    /// Unscaled local width and height of `symbol_id` on its sampled frame (`(0.0, 0.0)` when empty).
    fn unscaled_symbol_size(
        &self,
        ctx: &egui::Context,
        symbol_id: &str,
        playback: InstancePlayback,
    ) -> (f64, f64) {
        let sample_frame = match playback {
            InstancePlayback::Independent | InstancePlayback::Loop | InstancePlayback::PlayOnce => {
                0
            }
            InstancePlayback::LoopFrom(f)
            | InstancePlayback::PlayOnceFrom(f)
            | InstancePlayback::SingleFrame(f) => f,
        };
        let count = self
            .project
            .symbol(symbol_id)
            .map_or(1, |s| s.timeline.frame_count.max(1));
        let painter = ctx.layer_painter(egui::LayerId::background());
        let mut union = egui::Rect::NOTHING;
        for item in evaluate(&self.project, symbol_id, sample_frame.min(count - 1)) {
            let r = crate::stage::world_bounds(&item, &painter);
            if r.is_finite() {
                union = union.union(r);
            }
        }
        if union.is_finite() {
            (
                f64::from(union.width()).max(0.0),
                f64::from(union.height()).max(0.0),
            )
        } else {
            (0.0, 0.0)
        }
    }

    /// `Colour effect` section for Symbol Instances (`PR-05`, NF2 `Panel / Properties — Movie clip`
    /// and classic Flash Color Effect: `None`, `Brightness`, `Tint`, `Advanced`, `Alpha`).
    fn instance_color_effect_ui(
        ui: &mut egui::Ui,
        element_id: &str,
        transform: &mut Transform,
    ) -> Option<egui::Id> {
        use crate::paint_controls::{PropertyChanges, color_row, two_column_row};
        let mut changes = PropertyChanges::default();

        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        enum ColorEffectStyle {
            None,
            Brightness,
            Tint,
            Advanced,
            Alpha,
        }

        let style_key = egui::Id::new(("mc-color-effect-style-state", element_id));
        let inferred = if !transform.color_transform.is_identity() {
            let ct = transform.color_transform;
            let same_mul = (ct.multipliers[0] - ct.multipliers[1]).abs() < 1e-4
                && (ct.multipliers[1] - ct.multipliers[2]).abs() < 1e-4;
            let same_off = (ct.offsets[0] - ct.offsets[1]).abs() < 1e-2
                && (ct.offsets[1] - ct.offsets[2]).abs() < 1e-2;
            if same_mul
                && same_off
                && (ct.multipliers[3] - 1.0).abs() < 1e-4
                && ct.offsets[3].abs() < 1e-2
            {
                ColorEffectStyle::Brightness
            } else if same_mul
                && (ct.multipliers[3] - 1.0).abs() < 1e-4
                && ct.offsets[3].abs() < 1e-2
            {
                ColorEffectStyle::Tint
            } else {
                ColorEffectStyle::Advanced
            }
        } else {
            ColorEffectStyle::Alpha
        };
        let mut style = ui
            .data(|d| d.get_temp::<ColorEffectStyle>(style_key))
            .unwrap_or(inferred);

        let style_label = match style {
            ColorEffectStyle::None => "None",
            ColorEffectStyle::Brightness => "Brightness",
            ColorEffectStyle::Tint => "Tint",
            ColorEffectStyle::Advanced => "Advanced",
            ColorEffectStyle::Alpha => "Alpha",
        };
        let mut picked_style = None;
        let style_select = |ui: &mut egui::Ui,
                            width: f32,
                            current: ColorEffectStyle,
                            picked: &mut Option<ColorEffectStyle>| {
            let (response, _) = nf::Select::new("mc-color-effect-style", style_label)
                .prefix("Style")
                .width(width)
                .show(ui, |ui| {
                    for (style, name) in [
                        (ColorEffectStyle::None, "None"),
                        (ColorEffectStyle::Brightness, "Brightness"),
                        (ColorEffectStyle::Tint, "Tint"),
                        (ColorEffectStyle::Advanced, "Advanced"),
                        (ColorEffectStyle::Alpha, "Alpha"),
                    ] {
                        if ui
                            .add(MenuItem::new(name).checked(style == current))
                            .clicked()
                        {
                            *picked = Some(style);
                            ui.close();
                        }
                    }
                });
            response
        };

        match style {
            ColorEffectStyle::None => {
                let width = ui.available_width();
                let mut s_resp = style_select(ui, width, style, &mut picked_style);
                if let Some(next) = picked_style {
                    style = next;
                    if next == ColorEffectStyle::None {
                        transform.alpha = 1.0;
                        transform.color_transform = ColorTransform::default();
                        s_resp.mark_changed();
                    }
                }
                changes.note(s_resp);
            }
            ColorEffectStyle::Alpha => {
                let mut alpha_pct = (transform.alpha * 100.0).clamp(0.0, 100.0);
                let (mut s_resp, f_resp) = two_column_row(
                    ui,
                    |ui, width| style_select(ui, width, style, &mut picked_style),
                    |ui, width| {
                        ui.add(
                            nf::Field::new(&mut alpha_pct, "Opacity percent")
                                .prefix("α")
                                .unit("%")
                                .decimals(0)
                                .range(0.0..=100.0)
                                .width(width),
                        )
                    },
                );
                if let Some(next) = picked_style {
                    style = next;
                    if next == ColorEffectStyle::None {
                        transform.alpha = 1.0;
                        transform.color_transform = ColorTransform::default();
                    }
                    s_resp.mark_changed();
                }
                if f_resp.changed() {
                    transform.alpha = (alpha_pct / 100.0).clamp(0.0, 1.0);
                }
                changes.note(s_resp);
                changes.note(f_resp);
                let sl_resp = ui.add(
                    nf::Slider::new(&mut alpha_pct, 0.0..=100.0, "Opacity")
                        .width(ui.available_width()),
                );
                if sl_resp.changed() {
                    transform.alpha = (alpha_pct / 100.0).clamp(0.0, 1.0);
                }
                changes.note(sl_resp);
            }
            ColorEffectStyle::Brightness => {
                let ct = transform.color_transform;
                let avg_off = (ct.offsets[0] + ct.offsets[1] + ct.offsets[2]) / (3.0 * 255.0);
                let cur_b = if avg_off.abs() > 1e-4 {
                    avg_off.clamp(-1.0, 1.0)
                } else {
                    let avg_mul = (ct.multipliers[0] + ct.multipliers[1] + ct.multipliers[2]) / 3.0;
                    (avg_mul - 1.0).clamp(-1.0, 1.0)
                };
                let mut b_pct = (cur_b * 100.0).clamp(-100.0, 100.0);
                let apply_b = |ct: &mut ColorTransform, pct: f64| {
                    let b = (pct / 100.0).clamp(-1.0, 1.0);
                    if b >= 0.0 {
                        let m = 1.0 - b;
                        let o = 255.0 * b;
                        ct.multipliers[0] = m;
                        ct.multipliers[1] = m;
                        ct.multipliers[2] = m;
                        ct.offsets[0] = o;
                        ct.offsets[1] = o;
                        ct.offsets[2] = o;
                    } else {
                        let m = 1.0 + b;
                        ct.multipliers[0] = m;
                        ct.multipliers[1] = m;
                        ct.multipliers[2] = m;
                        ct.offsets[0] = 0.0;
                        ct.offsets[1] = 0.0;
                        ct.offsets[2] = 0.0;
                    }
                };
                let (mut s_resp, f_resp) = two_column_row(
                    ui,
                    |ui, width| style_select(ui, width, style, &mut picked_style),
                    |ui, width| {
                        ui.add(
                            nf::Field::new(&mut b_pct, "Brightness")
                                .prefix("Bright")
                                .unit("%")
                                .decimals(0)
                                .range(-100.0..=100.0)
                                .width(width),
                        )
                    },
                );
                if let Some(next) = picked_style {
                    style = next;
                    if next == ColorEffectStyle::None {
                        transform.alpha = 1.0;
                        transform.color_transform = ColorTransform::default();
                    }
                    s_resp.mark_changed();
                }
                if f_resp.changed() {
                    apply_b(&mut transform.color_transform, b_pct);
                }
                changes.note(s_resp);
                changes.note(f_resp);
                let sl_resp = ui.add(
                    nf::Slider::new(&mut b_pct, -100.0..=100.0, "Brightness")
                        .width(ui.available_width()),
                );
                if sl_resp.changed() {
                    apply_b(&mut transform.color_transform, b_pct);
                }
                changes.note(sl_resp);
            }
            ColorEffectStyle::Tint => {
                let ct = transform.color_transform;
                let avg_mul = ((ct.multipliers[0] + ct.multipliers[1] + ct.multipliers[2]) / 3.0)
                    .clamp(0.0, 1.0);
                let mut tint_pct = ((1.0 - avg_mul) * 100.0).clamp(0.0, 100.0);
                let t_denom = (1.0 - avg_mul).max(1e-3);
                let mut tint_rgba = [
                    (ct.offsets[0] / t_denom).round().clamp(0.0, 255.0) as u8,
                    (ct.offsets[1] / t_denom).round().clamp(0.0, 255.0) as u8,
                    (ct.offsets[2] / t_denom).round().clamp(0.0, 255.0) as u8,
                    (tint_pct / 100.0 * 255.0).round().clamp(0.0, 255.0) as u8,
                ];
                let apply_tint = |ct: &mut ColorTransform, pct: f64, rgb: [u8; 3]| {
                    let t = (pct / 100.0).clamp(0.0, 1.0);
                    let m = 1.0 - t;
                    ct.multipliers[0] = m;
                    ct.multipliers[1] = m;
                    ct.multipliers[2] = m;
                    ct.offsets[0] = f64::from(rgb[0]) * t;
                    ct.offsets[1] = f64::from(rgb[1]) * t;
                    ct.offsets[2] = f64::from(rgb[2]) * t;
                };
                let (mut s_resp, f_resp) = two_column_row(
                    ui,
                    |ui, width| style_select(ui, width, style, &mut picked_style),
                    |ui, width| {
                        ui.add(
                            nf::Field::new(&mut tint_pct, "Tint")
                                .prefix("Tint")
                                .unit("%")
                                .decimals(0)
                                .range(0.0..=100.0)
                                .width(width),
                        )
                    },
                );
                if let Some(next) = picked_style {
                    style = next;
                    if next == ColorEffectStyle::None {
                        transform.alpha = 1.0;
                        transform.color_transform = ColorTransform::default();
                    }
                    s_resp.mark_changed();
                }
                if f_resp.changed() {
                    apply_tint(
                        &mut transform.color_transform,
                        tint_pct,
                        [tint_rgba[0], tint_rgba[1], tint_rgba[2]],
                    );
                }
                changes.note(s_resp);
                changes.note(f_resp);
                let c_resp = color_row(ui, "mc-tint-color", "", "Tint color", &mut tint_rgba);
                if !c_resp.changed() {
                    super::dialog_helpers::track_rgba_popup(ui.ctx(), c_resp.id);
                }
                if c_resp.changed() {
                    tint_pct = (f64::from(tint_rgba[3]) / 255.0 * 100.0).clamp(0.0, 100.0);
                    apply_tint(
                        &mut transform.color_transform,
                        tint_pct,
                        [tint_rgba[0], tint_rgba[1], tint_rgba[2]],
                    );
                }
                changes.note(c_resp);
            }
            ColorEffectStyle::Advanced => {
                let mut alpha_pct = (transform.alpha * 100.0).clamp(0.0, 100.0);
                let (mut s_resp, f_resp) = two_column_row(
                    ui,
                    |ui, width| style_select(ui, width, style, &mut picked_style),
                    |ui, width| {
                        ui.add(
                            nf::Field::new(&mut alpha_pct, "Opacity")
                                .prefix("α")
                                .unit("%")
                                .decimals(0)
                                .range(0.0..=100.0)
                                .width(width),
                        )
                    },
                );
                if let Some(next) = picked_style {
                    style = next;
                    if next == ColorEffectStyle::None {
                        transform.alpha = 1.0;
                        transform.color_transform = ColorTransform::default();
                    }
                    s_resp.mark_changed();
                }
                if f_resp.changed() {
                    transform.alpha = (alpha_pct / 100.0).clamp(0.0, 1.0);
                }
                changes.note(s_resp);
                changes.note(f_resp);
                for (ch_idx, mul_label, off_label) in [
                    (0usize, "R ×", "+ R"),
                    (1usize, "G ×", "+ G"),
                    (2usize, "B ×", "+ B"),
                    (3usize, "A ×", "+ A"),
                ] {
                    let mut mul_pct = transform.color_transform.multipliers[ch_idx] * 100.0;
                    let mut off_val = transform.color_transform.offsets[ch_idx];
                    let (r_mul, r_off) = two_column_row(
                        ui,
                        |ui, width| {
                            ui.add(
                                nf::Field::new(&mut mul_pct, mul_label)
                                    .prefix(mul_label)
                                    .unit("%")
                                    .decimals(0)
                                    .range(-1000.0..=1000.0)
                                    .width(width),
                            )
                        },
                        |ui, width| {
                            ui.add(
                                nf::Field::new(&mut off_val, off_label)
                                    .prefix(off_label)
                                    .decimals(0)
                                    .range(-255.0..=255.0)
                                    .width(width),
                            )
                        },
                    );
                    if r_mul.changed() {
                        transform.color_transform.multipliers[ch_idx] =
                            (mul_pct / 100.0).clamp(-16.0, 16.0);
                    }
                    if r_off.changed() {
                        transform.color_transform.offsets[ch_idx] = off_val.clamp(-255.0, 255.0);
                    }
                    changes.note(r_mul);
                    changes.note(r_off);
                }
            }
        }

        ui.data_mut(|d| d.insert_temp(style_key, style));
        changes.control
    }

    /// Apply Classic-style `Rotate` (`Auto` | `None` | `CW` | `CCW`) + `times` to a `Motion` tween
    /// span in one Undo step (`T-383`), keeping `start_key.classic_rotate_dir` and the span's
    /// `Rotation` ◆ key synchronized across `Auto -> CW -> times: N -> Auto / None`.
    fn apply_motion_frame_rotation(
        &mut self,
        span: &super::ease::TweenSpan,
        direction: ClassicRotateDirection,
        turns: u32,
        control: Option<egui::Id>,
    ) {
        if !self.layer_editable() {
            return;
        }
        let turns = turns.min(Keyframe::MAX_ROTATE_TURNS);
        let effective_turns = match direction {
            ClassicRotateDirection::Cw | ClassicRotateDirection::Ccw => turns,
            ClassicRotateDirection::Auto | ClassicRotateDirection::None => 0,
        };
        let clockwise = direction != ClassicRotateDirection::Ccw;
        let frames = self.motion_key_frames(span, TweenProperty::Rotation);
        let start_rot = self.motion_key_value(span, TweenProperty::Rotation, span.start);
        let target_frame = frames
            .last()
            .copied()
            .filter(|&f| f != span.start)
            .unwrap_or_else(|| span.end.saturating_sub(1));
        let (old_turns, _) = self.motion_rotation(span);
        let end_rot = self
            .motion_key_value(span, TweenProperty::Rotation, target_frame)
            .filter(|_| frames.contains(&target_frame))
            .unwrap_or_else(|| start_rot.unwrap_or(0.0));
        let rest = if let Some(s) = start_rot {
            ((end_rot - s).abs() - 360.0 * old_turns as f64).max(0.0)
        } else {
            0.0
        };
        let span = span.clone();
        self.motion_edit(control, move |s| {
            if let (Some(el_id), Some(start_val)) = (span.motion_element.clone(), start_rot)
                && target_frame > span.start
            {
                if effective_turns == 0 && rest < 1e-6 {
                    if frames.contains(&target_frame) {
                        let drop_key = if let Some(layer) = s
                            .symbol_mut()
                            .timeline
                            .layers
                            .iter_mut()
                            .find(|l| l.id == span.layer_id)
                            && let Some(tkey) =
                                layer.keyframes.iter_mut().find(|k| k.frame == target_frame)
                        {
                            tkey.materialize_motion_keys();
                            if let Some(mkeys) = &mut tkey.motion_keys {
                                if let Some(ok) =
                                    mkeys.iter_mut().find(|entry| entry.element_id == el_id)
                                {
                                    ok.properties.retain(|p| *p != TweenProperty::Rotation);
                                }
                                mkeys.retain(|entry| !entry.properties.is_empty());
                            }
                            tkey.sync_motion_key_union();
                            tkey.keyed_properties.as_ref().is_some_and(Vec::is_empty)
                                && tkey.label.is_empty()
                                && tkey.sound.is_none()
                                && tkey.video.is_none()
                                && tkey.filters.is_empty()
                        } else {
                            false
                        };
                        if drop_key
                            && let Some(layer) = s
                                .symbol_mut()
                                .timeline
                                .layers
                                .iter_mut()
                                .find(|l| l.id == span.layer_id)
                        {
                            layer.keyframes.retain(|k| k.frame != target_frame);
                        }
                    }
                } else {
                    let sign = if clockwise { 1.0 } else { -1.0 };
                    let next_deg = start_val + sign * (360.0 * effective_turns as f64 + rest);
                    s.ensure_key_at(&span.layer_id, target_frame, false);
                    if let Some(layer) = s
                        .symbol_mut()
                        .timeline
                        .layers
                        .iter_mut()
                        .find(|l| l.id == span.layer_id)
                        && let Some(tkey) =
                            layer.keyframes.iter_mut().find(|k| k.frame == target_frame)
                    {
                        if let Some(el) = tkey.elements.iter_mut().find(|e| e.id == el_id) {
                            el.transform.rotation = next_deg;
                        }
                        let ok = tkey.ensure_motion_property_key(&el_id);
                        if !ok.properties.contains(&TweenProperty::Rotation) {
                            ok.properties.push(TweenProperty::Rotation);
                        }
                        tkey.sync_motion_key_union();
                    }
                }
            }
            if let Some(layer) = s
                .symbol_mut()
                .timeline
                .layers
                .iter_mut()
                .find(|l| l.id == span.layer_id)
                && let Some(start_key) = layer.keyframes.iter_mut().find(|k| k.frame == span.start)
            {
                start_key.classic_rotate_dir = direction;
                start_key.classic_rotate_turns = effective_turns;
            }
            s.project.upgrade_format_for_features();
        });
    }
}

fn m_span_is_single_frame(span: &Option<super::ease::TweenSpan>) -> bool {
    span.as_ref().is_none_or(|s| s.end <= s.start + 1)
}

/// Remove scale keys while retaining any other keyed property or authored data on the frame.
fn clear_motion_scale_at_key(key: &mut Keyframe) -> bool {
    if !key.keyed_properties.as_ref().is_some_and(|props| {
        props.contains(&TweenProperty::ScaleX) || props.contains(&TweenProperty::ScaleY)
    }) {
        return true;
    }
    key.materialize_motion_keys();
    if let Some(keys) = &mut key.motion_keys {
        for object in keys.iter_mut() {
            object.properties.retain(|property| {
                !matches!(property, TweenProperty::ScaleX | TweenProperty::ScaleY)
            });
        }
        keys.retain(|object| !object.properties.is_empty());
    }
    key.sync_motion_key_union();

    // The pose and inherited tween tag are incidental on a property key. A metadata-only
    // ◆ is valid and keeps labels, sounds, filters and other per-frame data in the same span.
    let elements = std::mem::take(&mut key.elements);
    let has_authored_data = *key
        != (Keyframe {
            frame: key.frame,
            tween: key.tween,
            tween_kind: key.tween_kind,
            keyed_properties: Some(Vec::new()),
            motion_keys: Some(Vec::new()),
            ..Default::default()
        });
    key.elements = elements;
    has_authored_data
}

fn active_span_key_frame(timeline: &Timeline, layer_idx: usize, frame: u32) -> Option<u32> {
    let layer = timeline.layers.get(layer_idx)?;
    if frame >= timeline.frame_count || layer.properties.end_frame.is_some_and(|end| frame >= end) {
        return None;
    }
    motion_span(layer, frame)
        .map(|(start, ..)| start.frame)
        .or_else(|| {
            layer
                .keyframes
                .iter()
                .filter(|k| k.frame <= frame)
                .max_by_key(|k| k.frame)
                .map(|k| k.frame)
        })
}

fn appearance_title(kind: &ElementKind) -> &'static str {
    match kind {
        ElementKind::Rectangle { .. }
        | ElementKind::Ellipse { .. }
        | ElementKind::Path { .. }
        | ElementKind::PaintedPath { .. } => "Fill and stroke",
        ElementKind::Text { .. } | ElementKind::TextBox { .. } => "Character",
        ElementKind::Instance { .. } => "Colour effect",
        ElementKind::Video { .. } | ElementKind::Bitmap { .. } => "Display",
    }
}

/// Secondary helper text (`NF2/Small`, `text/secondary`).
pub(crate) fn hint(ui: &mut egui::Ui, text: &str) {
    let p = neoflash_ui::palette(ui.ctx());
    let color = if ui.is_enabled() {
        p.text_secondary
    } else {
        p.text_disabled
    };
    ui.add(egui::Label::new(rich(text, TextStyle::Small).color(color)).wrap());
}

/// Labelled `NF2/Select` over fixed options. The response is marked changed
/// only when the value changed, and keeps the Select's stable id.
pub(crate) fn select_row<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    label: &str,
    id_salt: &str,
    value: &mut T,
    options: &[(T, &str)],
) -> egui::Response {
    let before = *value;
    let current = options
        .iter()
        .find(|(v, _)| *v == *value)
        .map_or("—", |(_, l)| *l);
    let mut response = crate::paint_controls::property_row(ui, label, |ui| {
        let width = ui.available_width();
        nf::Select::new(id_salt, current)
            .width(width)
            .show(ui, |ui| {
                for (option, name) in options {
                    if ui
                        .add(MenuItem::new(name).checked(*option == *value))
                        .clicked()
                    {
                        *value = *option;
                    }
                }
            })
            .0
    });
    if *value != before {
        response.mark_changed();
    }
    response
}

/// `NF2/Section Header` (collapsible overline) with 8 px row gaps.
pub(crate) fn inspector_section<R>(
    ui: &mut egui::Ui,
    title: &str,
    content: impl FnOnce(&mut egui::Ui) -> R,
) {
    let default_open = !matches!(title, "Behavior / linkage" | "Accessibility");
    inspector_section_with_open(ui, title, default_open, content);
}

pub(crate) fn inspector_section_with_open<R>(
    ui: &mut egui::Ui,
    title: &str,
    default_open: bool,
    content: impl FnOnce(&mut egui::Ui) -> R,
) {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = crate::theme::control_h();
        SectionHeader::new(title)
            .id_salt(("inspector-section", title, default_open))
            .default_open(default_open)
            .show(ui, content);
    });
}

/// Width of a single-line label in an NF text style, to budget a row before it is painted.
pub(crate) fn text_width(ui: &egui::Ui, text: &str, style: TextStyle) -> f32 {
    let job = egui::text::LayoutJob::single_section(
        text.to_owned(),
        neoflash_ui::typography::format_line(style, egui::Color32::PLACEHOLDER),
    );
    ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x
}

/// Natural width of an `nf::Button` with this label (padding + text).
pub(crate) fn button_width(ui: &egui::Ui, label: &str) -> f32 {
    (space::s3() * 2.0 + text_width(ui, label, TextStyle::Body)).ceil()
}

/// Natural width of an `nf::Checkbox` with this label (box + gap + text).
pub(crate) fn checkbox_width(ui: &egui::Ui, label: &str) -> f32 {
    (neoflash_ui::metrics::check_box() + space::s2() + text_width(ui, label, TextStyle::Body))
        .ceil()
}

/// Side of an icon button that sits in a section header row.
pub(crate) fn section_action_side() -> f32 {
    neoflash_ui::metrics::section_header().min(neoflash_ui::metrics::control())
}

/// Width of the ⋯ cell in a section header: icon-wide, as high as the header.
pub(crate) fn section_more_cell() -> egui::Vec2 {
    egui::vec2(
        neoflash_ui::metrics::ICON_UI,
        neoflash_ui::metrics::section_header(),
    )
}

/// `title` shortened with "…" until its overline fits `room`.
fn fit_section_title(ui: &egui::Ui, title: &str, room: f32) -> String {
    let fits = |text: &str| text_width(ui, &text.to_uppercase(), TextStyle::Overline) <= room + 0.5;
    if fits(title) {
        return title.to_owned();
    }
    let mut kept: Vec<char> = title.chars().collect();
    while kept.len() > 1 {
        kept.pop();
        let candidate = format!("{}…", kept.iter().collect::<String>().trim_end());
        if fits(&candidate) {
            return candidate;
        }
    }
    "…".to_owned()
}

/// Section header whose right side hosts `trailing` widgets (v3 `Section Header` › `Action`): they are
/// laid out right to left inside the header row, also while the section is collapsed.
/// `trailing_width` is their total width; the title is shortened with "…" to stay clear of them.
pub(crate) fn inspector_section_with_trailing<R, T>(
    ui: &mut egui::Ui,
    title: &str,
    default_open: bool,
    trailing_width: f32,
    content: impl FnOnce(&mut egui::Ui) -> R,
    trailing: impl FnOnce(&mut egui::Ui) -> T,
) -> T {
    ui.scope(|ui| {
        ui.spacing_mut().interact_size.y = crate::theme::control_h();
        let header = egui::Rect::from_min_size(
            ui.cursor().min,
            egui::vec2(ui.available_width(), neoflash_ui::metrics::section_header()),
        );
        // The title starts after the chevron (`SectionHeader`) and ends a tiny gap before the
        // trailing group; it is shortened only when the panel is narrower than the inspector.
        let title_x = neoflash_ui::components::headers::section_title_inset();
        let room = header.width() - title_x - trailing_width - space::s1();
        let label = fit_section_title(ui, title, room);
        SectionHeader::new(&label)
            .id_salt(("inspector-section", title, default_open))
            .default_open(default_open)
            .show(ui, content);
        // Painted after the header so these widgets take the pointer inside the header row.
        let mut row = ui.new_child(
            egui::UiBuilder::new()
                .id(ui.id().with(("inspector-section-trailing", title)))
                .max_rect(header)
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        row.spacing_mut().item_spacing.x = space::s1();
        trailing(&mut row)
    })
    .inner
}

/// `Constrain proportions` toggle of a section header; the state lives in `link_id`.
fn section_link_toggle(ui: &mut egui::Ui, link_id: egui::Id, label: &str) {
    let linked = ui.data(|d| d.get_temp::<bool>(link_id).unwrap_or(false));
    if ui
        .add(
            nf::IconButton::new(i16::LINK, label)
                .selected(linked)
                .side(section_action_side()),
        )
        .clicked()
    {
        ui.data_mut(|d| d.insert_temp(link_id, !linked));
    }
}
