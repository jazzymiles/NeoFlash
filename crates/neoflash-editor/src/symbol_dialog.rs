//! Symbol conversion is prepared without touching the document, then committed once.
use crate::panels::dialog_helpers::{
    FormDialog, fixed_dialog_size, form_hint, form_row, group_caption,
};
use crate::theme::DesignUi as _;
use crate::{
    app::Editor,
    selection::{Selection, SelectionTarget},
    stage,
};
use eframe::egui::{self, Pos2, Rect};
use neoflash_core::*;
use neoflash_ui::{
    TextStyle,
    components::{
        Button, Checkbox, InlineMessage, MenuItem, RegistrationPicker, RegistrationPoint,
        SectionHeader, Select, Surface, TextField,
    },
    metrics,
    tokens::space,
    typography::rich,
};

/// Convert to Symbol / Create New Symbol: `dialog_m` wide, one fixed height for the basic and
/// the Advanced state.
pub(crate) fn symbol_dialog_size(ctx: &egui::Context) -> egui::Vec2 {
    fixed_dialog_size(ctx, metrics::dialog_m(), metrics::dialog_l_height())
}

#[derive(Clone)]
pub(crate) struct SymbolConversion {
    symbol: String,
    frame: u32,
    selection: Selection,
    sampled: Vec<(crate::selection::SelectionTarget, Element)>,
    new_symbol: bool,
    convert_layers_layer: Option<Id>,
    pub name: String,
    pub kind: SymbolKind,
    pub folder: String,
    /// Row-major position in the classic nine-point registration selector.
    pub registration: usize,
    pub export_enabled: bool,
    pub linkage_id: String,
    pub class_name: String,
    linkage_follows_name: bool,
    pub scale9_enabled: bool,
    pub scale9_grid: [f64; 4],
    focus_name: bool,
    error: Option<String>,
}

impl SymbolConversion {
    pub(crate) fn set_name(&mut self, name: impl Into<String>) {
        self.name = name.into();
        if self.linkage_follows_name {
            self.linkage_id.clone_from(&self.name);
        }
    }

    pub(crate) fn set_linkage_id(&mut self, linkage_id: impl Into<String>) {
        self.linkage_id = linkage_id.into();
        self.linkage_follows_name = false;
    }
}

impl Editor {
    pub(crate) fn begin_new_symbol(&mut self) {
        self.set_playing(false);
        let mut name = "Symbol".to_owned();
        let mut suffix = 2;
        while self
            .project
            .symbols
            .iter()
            .any(|symbol| symbol.name == name)
        {
            name = format!("Symbol {suffix}");
            suffix += 1;
        }
        self.symbol_conversion = Some(SymbolConversion {
            symbol: self.symbol_id().to_owned(),
            frame: self.frame,
            selection: self.selection.clone(),
            sampled: vec![],
            new_symbol: true,
            convert_layers_layer: None,
            name: name.clone(),
            kind: SymbolKind::MovieClip,
            folder: self.library_panel.selected_folder.clone(),
            registration: 4,
            export_enabled: false,
            linkage_id: name,
            class_name: String::new(),
            linkage_follows_name: true,
            scale9_enabled: false,
            scale9_grid: [10.0, 10.0, 80.0, 80.0],
            focus_name: true,
            error: None,
        });
    }

    pub(crate) fn begin_layers_to_symbol_conversion(&mut self, index: usize) {
        self.finish_edits();
        let layers = &self.symbol().timeline.layers;
        let Some(layer) = layers.get(index) else {
            return;
        };
        let group = crate::layer_controls::layer_group_indices(layers, index);
        let contiguous = group.last().copied().unwrap_or(index) - index + 1 == group.len();
        if !contiguous {
            return;
        }
        let layer_id = layer.id.clone();
        let name = format!("{} symbol", layer.name);
        self.set_playing(false);
        self.symbol_conversion = Some(SymbolConversion {
            symbol: self.symbol_id().to_owned(),
            frame: self.frame,
            selection: self.selection.clone(),
            sampled: vec![],
            new_symbol: false,
            convert_layers_layer: Some(layer_id),
            name: name.clone(),
            kind: SymbolKind::MovieClip,
            folder: self.library_panel.selected_folder.clone(),
            registration: 0,
            export_enabled: false,
            linkage_id: name,
            class_name: String::new(),
            linkage_follows_name: true,
            scale9_enabled: false,
            scale9_grid: [10.0, 10.0, 80.0, 80.0],
            focus_name: true,
            error: None,
        });
    }

    fn current_frame_convertible_targets(&self) -> Vec<(SelectionTarget, Element)> {
        if self.selection.symbol != self.symbol_id() || self.selection.is_empty() {
            return Vec::new();
        }
        let selected: std::collections::HashSet<&SelectionTarget> = self
            .selection
            .targets
            .iter()
            .filter(|target| self.target_editable(target))
            .collect();
        if selected.is_empty() {
            return Vec::new();
        }
        let selected_layers: std::collections::HashSet<&str> =
            selected.iter().map(|t| t.layer.as_str()).collect();
        let sym = self.symbol();
        let count = sym.timeline.frame_count.max(1);
        let fps = f64::from(self.project.fps);
        let mut sampled = Vec::new();
        for layer in &sym.timeline.layers {
            if !selected_layers.contains(layer.id.as_str()) || !self.layer_is_selectable(layer) {
                continue;
            }
            let layer_end = layer.properties.end_frame.unwrap_or(count).min(count);
            if self.frame >= layer_end {
                continue;
            }
            for element in sample_layer_at_fps(layer, self.frame, fps) {
                let probe = SelectionTarget {
                    layer: layer.id.clone(),
                    element: element.id.clone(),
                };
                if selected.contains(&probe) {
                    sampled.push((probe, element));
                }
            }
        }
        sampled
    }

    pub(crate) fn can_convert_selection(&self) -> bool {
        if self.selection.symbol != self.symbol_id() || self.selection.is_empty() {
            return false;
        }
        if !self
            .selection
            .targets
            .iter()
            .all(|target| self.target_editable(target))
        {
            return false;
        }
        let sym = self.symbol();
        let count = sym.timeline.frame_count.max(1);
        self.selection.targets.iter().any(|target| {
            sym.timeline
                .layers
                .iter()
                .find(|l| l.id == target.layer)
                .is_some_and(|layer| {
                    let layer_end = layer.properties.end_frame.unwrap_or(count).min(count);
                    self.frame < layer_end
                        && layer
                            .key_at(self.frame)
                            .is_some_and(|k| k.elements.iter().any(|e| e.id == target.element))
                })
        })
    }

    pub(crate) fn begin_symbol_conversion(&mut self) {
        self.finish_edits();
        if self.selection.symbol != self.symbol_id() || self.selection.is_empty() {
            return;
        }
        if !self
            .selection
            .targets
            .iter()
            .all(|target| self.target_editable(target))
        {
            return;
        }
        let sampled = self.current_frame_convertible_targets();
        if sampled.is_empty() {
            self.message("Select artwork on the current frame before converting to a symbol.");
            return;
        }
        if sampled
            .iter()
            .any(|(target, _)| target.layer != sampled[0].0.layer)
        {
            self.message("Convert to Symbol currently requires artwork from one layer. Select objects on the same layer to preserve their stacking order.");
            return;
        }
        let Some(layer) = self
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|layer| layer.id == sampled[0].0.layer)
        else {
            self.message("Select artwork on the current frame before converting to a symbol.");
            return;
        };
        let elements = sample_layer_at_fps(layer, self.frame, f64::from(self.project.fps));
        let indices: Vec<_> = elements
            .iter()
            .enumerate()
            .filter(|(_, element)| {
                sampled
                    .iter()
                    .any(|(_, selected)| selected.id == element.id)
            })
            .map(|(index, _)| index)
            .collect();
        let Some(&last_idx) = indices.last() else {
            self.message("Select artwork on the current frame before converting to a symbol.");
            return;
        };
        if last_idx - indices[0] + 1 != indices.len() {
            self.message("Select a contiguous stack of objects on one layer. Grouping around unselected artwork would change its stacking order.");
            return;
        }
        self.set_playing(false);
        let name = if sampled.len() == 1 {
            format!("{} symbol", sampled[0].1.name)
        } else {
            "Symbol".to_owned()
        };
        let mut unique_name = name.clone();
        let mut suffix = 2;
        while self
            .project
            .symbols
            .iter()
            .any(|symbol| symbol.name == unique_name)
        {
            unique_name = format!("{name} {suffix}");
            suffix += 1;
        }
        self.symbol_conversion = Some(SymbolConversion {
            symbol: self.symbol_id().to_owned(),
            frame: self.frame,
            selection: self.selection.clone(),
            sampled,
            new_symbol: false,
            convert_layers_layer: None,
            name: unique_name.clone(),
            kind: SymbolKind::MovieClip,
            folder: self.library_panel.selected_folder.clone(),
            registration: 0,
            export_enabled: false,
            linkage_id: unique_name,
            class_name: String::new(),
            linkage_follows_name: true,
            scale9_enabled: false,
            scale9_grid: [10.0, 10.0, 80.0, 80.0],
            focus_name: true,
            error: None,
        });
    }

    pub(crate) fn symbol_creation_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.symbol_conversion.take() else {
            return;
        };
        let mut accept = false;
        let mut cancel = false;
        let p = neoflash_ui::palette(ctx);
        // One size with Advanced closed or open: the page scrolls, the dialog never resizes.
        let size = symbol_dialog_size(ctx);
        let response = egui::Modal::new(egui::Id::new("convert-to-symbol"))
            .frame(Surface::Dialog.frame(ctx))
            .backdrop_color(p.overlay)
            .show(ctx, |ui| {
            let title = if draft.new_symbol { "New symbol" } else { "Convert to symbol" };
            let dialog = FormDialog::show(ui, title, size.x, Some(size.y));
            cancel |= dialog.close;
            dialog.page(ui, "symbol-dialog-page", |ui, _| {
                form_row(ui, "Name", |ui| {
                    let mut edited_name = draft.name.clone();
                    let width = ui.available_width();
                    let name = ui.add(TextField::new(&mut edited_name, "Name").width(width));
                    if name.changed() {
                        draft.set_name(edited_name);
                    }
                    let name_edit_id = TextField::edit_id(name.id);
                    if std::mem::take(&mut draft.focus_name) {
                        ctx.memory_mut(|memory| memory.request_focus(name_edit_id));
                        if let Some(mut state) =
                            egui::text_edit::TextEditState::load(ctx, name_edit_id)
                        {
                            state.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                                egui::text::CCursor::new(0),
                                egui::text::CCursor::new(draft.name.chars().count()),
                            )));
                            state.store(ctx, name_edit_id);
                        }
                    }
                    ui.ctx().data_mut(|d| {
                        d.insert_temp(egui::Id::new("nf2-symbol-dialog-name-edit"), name_edit_id)
                    });
                });
                form_row(ui, "Type", |ui| {
                    Select::new("symbol-kind", kind_label(draft.kind))
                        .width(metrics::field_m())
                        .show(ui, |ui| {
                            for kind in
                                [SymbolKind::MovieClip, SymbolKind::Button, SymbolKind::Graphic]
                            {
                                if ui
                                    .add(
                                        MenuItem::new(kind_label(kind))
                                            .shortcut(kind_hint(kind))
                                            .checked(draft.kind == kind),
                                    )
                                    .clicked()
                                {
                                    draft.kind = kind;
                                }
                            }
                        });
                });
                form_hint(ui, match draft.kind {
                    SymbolKind::MovieClip => {
                        "Movie clips have an independent timeline and can be scripted."
                    }
                    SymbolKind::Graphic => "Graphics follow the parent timeline in loop mode.",
                    SymbolKind::Button => {
                        "Buttons have Up, Over, Down and Hit frames. Add keyframes to customize each state."
                    }
                });
                form_row(ui, "Folder", |ui| {
                    ui.scope(|ui| {
                        ui.set_max_width(metrics::field_l());
                        crate::library::folder_picker(
                            ui,
                            "symbol-folder",
                            &mut draft.folder,
                            &self.project.library_folder_paths(),
                            None,
                        );
                    });
                });
                form_row(ui, "Registration", |ui| {
                    let can_pick_reg = !draft.new_symbol && draft.convert_layers_layer.is_none();
                    let reg_resp = ui
                        .add_enabled_ui_semantic(can_pick_reg, |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = space::s2();
                                let mut point = RegistrationPoint::ALL[draft.registration.min(8)];
                                if ui.add(RegistrationPicker { point: &mut point }).changed() {
                                    draft.registration = point.index();
                                }
                                ui.label(rich(point.label(), TextStyle::Body).color(
                                    if ui.is_enabled() { p.text_secondary } else { p.text_disabled },
                                ));
                            });
                        })
                        .response;
                    let disabled_reason = if draft.convert_layers_layer.is_some() {
                        Some("Layer timelines keep stage coordinates around 0, 0")
                    } else if draft.new_symbol {
                        Some("An empty symbol has no artwork bounds; its origin starts at 0, 0")
                    } else {
                        None
                    };
                    crate::ui_icons::hover_tooltip(
                        reg_resp,
                        "Registration point",
                        None,
                        disabled_reason,
                    );
                });
                let row_spacing = ui.spacing().item_spacing;
                SectionHeader::new("Advanced")
                    .id_salt("symbol-advanced")
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing = row_spacing;
                        ui.add_enabled_ui_semantic(draft.kind != SymbolKind::Button, |ui| {
                            form_row(ui, "", |ui| {
                                ui.add(Checkbox::new(
                                    &mut draft.scale9_enabled,
                                    "Enable guides for 9-slice scaling",
                                ));
                            });
                            if draft.scale9_enabled {
                                use neoflash_ui::components::Field;
                                let grid = &mut draft.scale9_grid;
                                form_row(ui, "Guides", |ui| {
                                    let w = metrics::field_num();
                                    ui.add(Field::new(&mut grid[0], "9-slice X").prefix("X").decimals(1).width(w));
                                    ui.add(Field::new(&mut grid[1], "9-slice Y").prefix("Y").decimals(1).width(w));
                                    ui.add(Field::new(&mut grid[2], "9-slice W").prefix("W").range(1.0..=10000.0).decimals(1).width(w));
                                    ui.add(Field::new(&mut grid[3], "9-slice H").prefix("H").range(1.0..=10000.0).decimals(1).width(w));
                                });
                            }
                        });
                        let linkage_resp = ui
                            .add_enabled_ui_semantic(draft.kind != SymbolKind::Graphic, |ui| {
                                group_caption(ui, "ActionScript linkage");
                                form_row(ui, "", |ui| {
                                    ui.add(Checkbox::new(
                                        &mut draft.export_enabled,
                                        "Export for ActionScript",
                                    ));
                                });
                                ui.add_enabled_ui_semantic(draft.export_enabled, |ui| {
                                    form_row(ui, "Identifier", |ui| {
                                        let mut linkage_id = draft.linkage_id.clone();
                                        let width = ui.available_width();
                                        if ui
                                            .add(TextField::new(&mut linkage_id, "Identifier").width(width))
                                            .changed()
                                        {
                                            draft.set_linkage_id(linkage_id);
                                        }
                                    });
                                    form_row(ui, "Class", |ui| {
                                        let width = ui.available_width();
                                        let class_resp = ui.add(
                                            TextField::new(&mut draft.class_name, "Class").width(width),
                                        );
                                        crate::ui_icons::hover_tooltip(
                                            class_resp,
                                            "Optional existing class, such as app.Card",
                                            None,
                                            None,
                                        );
                                    });
                                });
                                form_hint(
                                    ui,
                                    "Define the optional class and its base class in Project files.",
                                );
                            })
                            .response;
                        crate::ui_icons::hover_tooltip(
                            linkage_resp,
                            "ActionScript linkage",
                            None,
                            (draft.kind == SymbolKind::Graphic).then_some(
                                "Graphic symbols follow their parent timeline and have no runtime export linkage",
                            ),
                        );
                    });
                if let Some(error) = &draft.error {
                    let width = ui.available_width();
                    ui.add(InlineMessage::error(error).width(width));
                }
            });
            dialog.footer(ui, |_| {}, |ui| {
                let label = if draft.new_symbol { "Create" } else { "Convert" };
                accept |= ui
                    .add_enabled_semantic(
                        !draft.name.trim().is_empty(),
                        Button::primary(label).shortcut("↵"),
                    )
                    .clicked();
                cancel |= ui.add(Button::new("Cancel").shortcut("Esc")).clicked();
            });
            let name_edit_id =
                ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::new("nf2-symbol-dialog-name-edit")));
            let allow_enter = !cancel
                && !crate::panels::dialog_helpers::is_any_popup_open(ctx)
                && (!ctx.wants_keyboard_input()
                    || name_edit_id.is_some_and(|id| ctx.memory(|m| m.has_focus(id))));
            if allow_enter
                && ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter))
            {
                accept = !draft.name.trim().is_empty();
            }
            if draft.new_symbol || draft.convert_layers_layer.is_some() {
                Some(Rect::from_min_size(Pos2::ZERO, egui::Vec2::ZERO))
            } else {
                conversion_bounds(self, &draft, ui.painter())
            }
        });
        if cancel || response.should_close() {
            return;
        }
        if accept {
            match response
                .inner
                .ok_or_else(|| {
                    "The selection has no visible bounds. Choose visible artwork before converting."
                        .to_owned()
                })
                .and_then(|bounds| self.commit_symbol_conversion(&draft, bounds))
            {
                Ok(()) => return,
                Err(error) => draft.error = Some(error),
            }
        }
        self.symbol_conversion = Some(draft);
    }

    fn commit_empty_symbol(&mut self, draft: &SymbolConversion) -> Result<(), String> {
        let id = new_id("symbol");
        let symbol = symbol_from_draft(draft, id.clone(), vec![], vec![])?;
        let export = symbol.linkage_id.is_some();
        let mut project = self.project.clone();
        project.add_library_folder(&draft.folder)?;
        project.symbols.push(symbol);
        if export {
            project.enable_program();
        }
        project.validate().map_err(|error| error.to_string())?;
        self.transact(|editor| {
            editor.project = project;
            editor.library_selected = Some(id.clone());
        });
        self.enter_symbol_isolated(id);
        self.message(format!(
            "Created {} ‘{}’. Edit its artwork around the registration point.",
            kind_name(draft.kind),
            draft.name.trim()
        ));
        Ok(())
    }

    fn commit_layers_to_symbol(
        &mut self,
        draft: &SymbolConversion,
        layer_id: &str,
    ) -> Result<(), String> {
        if self.symbol_id() != draft.symbol {
            return Err(
                "The active timeline changed. Cancel and open Convert to Symbol again.".into(),
            );
        }
        let Some(index) = self
            .symbol()
            .timeline
            .layers
            .iter()
            .position(|l| l.id == layer_id)
        else {
            return Err("The selected layer no longer exists.".into());
        };
        let name = draft.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("Enter a symbol name without control characters.".into());
        }
        let export = draft.export_enabled && draft.kind != SymbolKind::Graphic;
        if export && draft.linkage_id.trim().is_empty() {
            return Err("Enter an export identifier for runtime creation.".into());
        }
        let scale9_grid = (draft.scale9_enabled && draft.kind != SymbolKind::Button).then_some([
            draft.scale9_grid[0],
            draft.scale9_grid[1],
            draft.scale9_grid[2].max(1.0),
            draft.scale9_grid[3].max(1.0),
        ]);
        let symbol_id = self.convert_timeline_layers_with(
            index,
            draft.kind,
            name.to_owned(),
            draft.folder.clone(),
            export.then(|| draft.linkage_id.trim().to_owned()),
            (export && !draft.class_name.trim().is_empty())
                .then(|| draft.class_name.trim().to_owned()),
            scale9_grid,
        )?;
        self.library_selected = Some(symbol_id);
        self.message(format!("Created {} ‘{}’.", kind_name(draft.kind), name));
        Ok(())
    }

    pub(crate) fn commit_symbol_conversion(
        &mut self,
        draft: &SymbolConversion,
        bounds: Rect,
    ) -> Result<(), String> {
        if draft.new_symbol {
            return self.commit_empty_symbol(draft);
        }
        if let Some(layer_id) = draft.convert_layers_layer.as_deref() {
            return self.commit_layers_to_symbol(draft, layer_id);
        }
        if self.symbol_id() != draft.symbol
            || self.frame != draft.frame
            || self.selection != draft.selection
            || self.current_frame_convertible_targets() != draft.sampled
            || draft.sampled.is_empty()
        {
            return Err("The selection changed. Cancel and open Convert to Symbol again.".into());
        }
        let name = draft.name.trim();
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("Enter a symbol name without control characters.".into());
        }
        if !bounds.is_finite() || draft.registration >= 9 {
            return Err("The selected artwork has invalid bounds.".into());
        }
        let registration = draft.registration;
        let anchor = Pos2::new(
            bounds.left() + bounds.width() * (registration % 3) as f32 / 2.,
            bounds.top() + bounds.height() * (registration / 3) as f32 / 2.,
        );
        let playback = match draft.kind {
            SymbolKind::MovieClip => InstancePlayback::Independent,
            SymbolKind::Graphic => InstancePlayback::Loop,
            SymbolKind::Button => InstancePlayback::SingleFrame(0),
        };
        let mut occupied_ids = self.project.collect_all_ids();
        let mut alloc_unique_id = |prefix: &str| -> Id {
            loop {
                let cand = new_id(prefix);
                if occupied_ids.insert(cand.clone()) {
                    break cand;
                }
            }
        };
        let id = alloc_unique_id("symbol");
        let mut elements: Vec<_> = draft
            .sampled
            .iter()
            .map(|(_, element)| element.clone())
            .collect();
        let mut instance = if elements.len() == 1 {
            let mut instance = elements[0].clone();
            instance.id = alloc_unique_id("object");
            instance.name.clear();
            instance.instance_behavior = None;
            instance.transform = Transform {
                x: anchor.x as f64,
                y: anchor.y as f64,
                alpha: elements[0].transform.alpha,
                color_transform: elements[0].transform.color_transform,
                ..Transform::default()
            };
            let content = &mut elements[0];
            content.id = alloc_unique_id("object");
            content.transform.x -= anchor.x as f64;
            content.transform.y -= anchor.y as f64;
            content.transform.alpha = 1.0;
            content.transform.color_transform = ColorTransform::default();
            content.scripts.clear();
            content.accessibility = None;
            content.visible = true;
            content.cache_as_bitmap = false;
            content.blend_mode = BlendMode::Normal;
            content.filters.clear();
            instance
        } else {
            for element in &mut elements {
                element.id = alloc_unique_id("object");
                element.transform.x -= anchor.x as f64;
                element.transform.y -= anchor.y as f64;
            }
            Element {
                id: alloc_unique_id("object"),
                name: String::new(),
                transform: Transform {
                    x: anchor.x as f64,
                    y: anchor.y as f64,
                    ..Transform::default()
                },
                kind: ElementKind::Instance {
                    symbol_id: id.clone(),
                    playback,
                },
                scripts: vec![],
                accessibility: None,
                ..Element::default()
            }
        };
        // Keep single-element conversion's original ID on `instance` when unambiguous so existing
        // scripts/references targeting the placed element remain intact.
        if draft.sampled.len() == 1 {
            instance.id = draft.sampled[0].1.id.clone();
        }
        instance.kind = ElementKind::Instance {
            symbol_id: id.clone(),
            playback,
        };
        let remapped: std::collections::HashMap<_, _> = draft
            .sampled
            .iter()
            .zip(&elements)
            .map(|((_, source), content)| (source.id.clone(), content.id.clone()))
            .collect();
        let groups = self
            .symbol()
            .timeline
            .layers
            .iter()
            .find(|layer| layer.id == draft.sampled[0].0.layer)
            .into_iter()
            .flat_map(|layer| &layer.properties.groups)
            .filter(|group| group.members.iter().all(|id| remapped.contains_key(id)))
            .map(|group| AuthoringGroup {
                id: alloc_unique_id("group"),
                name: group.name.clone(),
                members: group
                    .members
                    .iter()
                    .map(|id| remapped[id].clone())
                    .collect(),
            })
            .collect();
        let symbol_layer_id = alloc_unique_id("layer");

        // Validate the complete proposed document before creating an undo entry.
        let mut project = self.project.clone();
        let fps = f64::from(project.fps);
        let layer = project
            .symbol_mut(&draft.symbol)
            .ok_or_else(|| "Target symbol is no longer available.".to_owned())?
            .timeline
            .layers
            .iter_mut()
            .find(|layer| layer.id == draft.sampled[0].0.layer)
            .ok_or_else(|| "Target layer is no longer available.".to_owned())?;
        let need_key = self.workspace.timeline_prefs.auto_keyframe
            || layer.key_at(draft.frame).is_some_and(|k| k.tween.is_some())
            || neoflash_core::motion_span(layer, draft.frame).is_some();
        if need_key && !layer.keyframes.iter().any(|key| key.frame == draft.frame) {
            let sampled = sample_layer_at_fps(layer, draft.frame, fps);
            let mut key = layer
                .key_at(draft.frame)
                .cloned()
                .ok_or_else(|| "No keyframe exists at the current frame.".to_owned())?;
            key.frame = draft.frame;
            key.label.clear();
            key.sound = None;
            key.video = None;
            key.markers.clear();
            key.elements = sampled;
            layer.keyframes.push(key);
            layer.keyframes.sort_by_key(|key| key.frame);
        }
        let key = layer
            .key_at_mut(draft.frame)
            .ok_or_else(|| "No keyframe exists at the current frame.".to_owned())?;
        let extracted_side_tables = crate::authoring_modify::extract_keyframe_element_side_tables(
            key,
            &remapped,
            [-anchor.x as f64, -anchor.y as f64],
            &mut occupied_ids,
        );
        let selected = |element: &Element| {
            draft
                .sampled
                .iter()
                .any(|(_, source)| source.id == element.id)
        };
        let insertion = key
            .elements
            .iter()
            .rposition(selected)
            .ok_or_else(|| "Selected artwork is no longer on the current frame.".to_owned())?;
        let first = key
            .elements
            .iter()
            .position(selected)
            .ok_or_else(|| "Selected artwork is no longer on the current frame.".to_owned())?;
        if insertion - first + 1 != draft.sampled.len() {
            return Err("The selection is no longer a contiguous stack. Cancel and select adjacent objects on one layer.".into());
        }
        let insertion = key.elements[..insertion]
            .iter()
            .filter(|element| !selected(element))
            .count();
        key.elements.retain(|element| !selected(element));
        crate::timeline_commands::prune_keyframe_orphan_element_refs(key);
        key.elements.insert(insertion, instance.clone());
        // Groups may also cover other keys: retain their old member IDs where
        // artwork still exists, and let the replacement participate here.
        for group in &mut layer.properties.groups {
            if group
                .members
                .iter()
                .any(|id| draft.sampled.iter().any(|(_, source)| &source.id == id))
                && !group.members.contains(&instance.id)
            {
                group.members.push(instance.id.clone());
            }
        }
        let mut symbol = symbol_from_draft(draft, id.clone(), elements, groups)?;
        if let Some(sym_layer) = symbol.timeline.layers.first_mut() {
            sym_layer.id = symbol_layer_id;
            if let Some(sym_kf) = sym_layer.keyframes.first_mut() {
                crate::authoring_modify::merge_extracted_side_tables_into_keyframe(
                    sym_kf,
                    extracted_side_tables,
                );
            }
        }
        let export = symbol.linkage_id.is_some();
        project.add_library_folder(&draft.folder)?;
        project.symbols.push(symbol);
        if export {
            project.enable_program();
        }
        project.prune_authoring_groups();
        project.upgrade_format_for_features();
        project.validate().map_err(|error| error.to_string())?;
        self.transact(|editor| {
            editor.project = project;
            editor.select_single_id(instance.id);
            editor.library_selected = Some(id);
        });
        self.message(format!("Created {} ‘{}’.", kind_name(draft.kind), name));
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn symbol_conversion_draft(&mut self) -> Option<&mut SymbolConversion> {
        self.symbol_conversion.as_mut()
    }
}

fn symbol_from_draft(
    draft: &SymbolConversion,
    id: Id,
    elements: Vec<Element>,
    groups: Vec<AuthoringGroup>,
) -> Result<Symbol, String> {
    let name = draft.name.trim();
    if name.is_empty() || name.chars().any(char::is_control) {
        return Err("Enter a symbol name without control characters.".into());
    }
    let export = draft.export_enabled && draft.kind != SymbolKind::Graphic;
    if export && draft.linkage_id.trim().is_empty() {
        return Err("Enter an export identifier for runtime creation.".into());
    }
    Ok(Symbol {
        id,
        name: name.to_owned(),
        folder: draft.folder.clone(),
        kind: draft.kind,
        class_name: (export && !draft.class_name.trim().is_empty())
            .then(|| draft.class_name.trim().to_owned()),
        linkage_id: export.then(|| draft.linkage_id.trim().to_owned()),
        timeline: Timeline {
            guides: vec![],
            frame_count: if draft.kind == SymbolKind::Button {
                4
            } else {
                1
            },
            layers: vec![Layer {
                properties: LayerProperties {
                    groups,
                    scale9_grid: (draft.scale9_enabled && draft.kind != SymbolKind::Button)
                        .then_some([
                            draft.scale9_grid[0],
                            draft.scale9_grid[1],
                            draft.scale9_grid[2].max(1.0),
                            draft.scale9_grid[3].max(1.0),
                        ]),
                    ..Default::default()
                },
                id: new_id("layer"),
                name: "Layer 1".into(),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    elements,
                    tween: None,
                    label: String::new(),
                    ..Default::default()
                }],
            }],
            scripts: vec![],
        },
    })
}

fn kind_label(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::MovieClip => "Movie clip",
        SymbolKind::Graphic => "Graphic",
        SymbolKind::Button => "Button",
    }
}

fn kind_hint(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::MovieClip => "own timeline",
        SymbolKind::Graphic => "synced to parent",
        SymbolKind::Button => "up · over · down · hit",
    }
}

fn kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::MovieClip => "Movie Clip",
        SymbolKind::Graphic => "Graphic",
        SymbolKind::Button => "Button",
    }
}

pub(crate) fn conversion_bounds(
    editor: &Editor,
    draft: &SymbolConversion,
    painter: &egui::Painter,
) -> Option<Rect> {
    let scene = evaluate(&editor.project, &draft.symbol, draft.frame);
    let mut result = Rect::NOTHING;
    for item in scene {
        if !item
            .instance_path
            .first()
            .is_some_and(|id| draft.sampled.iter().any(|(_, element)| &element.id == id))
        {
            continue;
        }
        let local = stage::local_bounds(&item, painter);
        if !local.is_finite() {
            continue;
        }
        for point in [
            local.left_top(),
            local.right_top(),
            local.left_bottom(),
            local.right_bottom(),
        ] {
            result.extend_with(stage::affine(item.transform, point));
        }
    }
    if !result.is_finite() {
        for (_, element) in &draft.sampled {
            if matches!(element.kind, ElementKind::Instance { .. })
                && element.transform.x.is_finite()
                && element.transform.y.is_finite()
            {
                result.extend_with(Pos2::new(
                    element.transform.x as f32,
                    element.transform.y as f32,
                ));
            }
        }
    }
    result.is_finite().then_some(result)
}
