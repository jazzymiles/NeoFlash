//! Approved v2.2 Brushes and Brush/Pencil properties (R-038).
use crate::{
    app::{Editor, Tool},
    tool_preferences::PencilMode,
    workspace::PanelId,
};
use eframe::egui::{self, Color32};
use neoflash_ui::{
    components as nf,
    icons::{i16, i20},
    tokens::{TextStyle, space},
    typography::rich,
};

fn note(ui: &mut egui::Ui, text: &str) {
    ui.label(rich(text, TextStyle::Small).color(neoflash_ui::palette(ui.ctx()).text_tertiary));
}
/// Label column of the slider rows (`width/label`).
fn slider_label_width() -> f32 {
    neoflash_ui::metrics::label_width()
}
fn slider(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: std::ops::RangeInclusive<f64>,
    unit: &str,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::s2();
        let label_width = slider_label_width();
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, neoflash_ui::metrics::control()),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.set_min_width(label_width);
                ui.label(rich(label, TextStyle::Body));
            },
        );
        let width =
            (ui.available_width() - nf::toggle::slider_field() - nf::toggle::slider_gap()).max(24.);
        ui.add(
            nf::Slider::new(value, range, label)
                .width(width)
                .value(nf::SliderValue::Field)
                .unit(unit),
        );
    });
}
fn slider_range(ui: &mut egui::Ui, minimum: &str, maximum: &str) {
    let lead = slider_label_width() + space::s2();
    let rail_width =
        (ui.available_width() - lead - nf::toggle::slider_field() - nf::toggle::slider_gap())
            .max(24.);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.;
        ui.add_space(lead);
        ui.allocate_ui_with_layout(
            egui::vec2(rail_width, neoflash_ui::metrics::check_box()),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                note(ui, minimum);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    note(ui, maximum)
                });
            },
        );
    });
}
impl Editor {
    pub(crate) fn brushes_contents(&mut self, ui: &mut egui::Ui) {
        ui.spacing_mut().item_spacing.y = neoflash_ui::metrics::row_gap();
        let width = crate::paint_controls::visible_row_width(ui);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::s2();
            // Search takes the row; Brush options ends it.
            let side = neoflash_ui::metrics::control();
            super::dialog_helpers::show_search_field(
                ui,
                &mut self.authoring_tools.brush_search,
                "Find brush",
                Some((width - side - space::s2()).max(side)),
            );
            if ui
                .add(nf::IconButton::new(i16::SETTINGS, "Brush options"))
                .clicked()
            {
                self.set_tool(Tool::Brush);
                self.request_properties_tool_context(ui.ctx());
                self.show_panel(PanelId::Properties);
            }
        });
        nf::SectionHeader::new("Basic").show(ui, |ui| {
            // One row per preset, rows touch.
            ui.spacing_mut().item_spacing.y = 0.;
            for (label, size, shape, sample) in [
                (
                    "Round",
                    12.,
                    nf::BrushShapeKind::Round,
                    nf::BrushStroke::Round,
                ),
                (
                    "Flat",
                    16.,
                    nf::BrushShapeKind::RectH,
                    nf::BrushStroke::Flat,
                ),
                (
                    "Chisel",
                    10.,
                    nf::BrushShapeKind::Slash,
                    nf::BrushStroke::Chisel,
                ),
            ] {
                if !label
                    .to_lowercase()
                    .contains(&self.authoring_tools.brush_search.to_lowercase())
                {
                    continue;
                }
                if ui
                    .add(
                        nf::BrushPreset::new(label, &format!("{size:.0}"))
                            .stroke(sample)
                            .selected(
                                self.authoring_tools.artistic_brush.is_none()
                                    && self.authoring_tools.brush_shape == shape,
                            )
                            .width(ui.available_width()),
                    )
                    .clicked()
                {
                    self.authoring_tools.artistic_brush = None;
                    self.authoring_tools.brush_shape = shape;
                    self.authoring_tools.brush_size = size;
                }
            }
            for (preset_label, preset_shape, preset_size) in
                self.authoring_tools.custom_brush_presets.clone()
            {
                if !preset_label
                    .to_lowercase()
                    .contains(&self.authoring_tools.brush_search.to_lowercase())
                {
                    continue;
                }
                let sample = match preset_shape {
                    nf::BrushShapeKind::RectH | nf::BrushShapeKind::RectV => nf::BrushStroke::Flat,
                    nf::BrushShapeKind::Slash | nf::BrushShapeKind::Backslash => {
                        nf::BrushStroke::Chisel
                    }
                    _ => nf::BrushStroke::Round,
                };
                if ui
                    .add(
                        nf::BrushPreset::new(&preset_label, &format!("{preset_size:.0}"))
                            .stroke(sample)
                            .selected(
                                self.authoring_tools.artistic_brush.is_none()
                                    && self.authoring_tools.brush_shape == preset_shape
                                    && (self.authoring_tools.brush_size - preset_size).abs() < 0.5,
                            )
                            .width(ui.available_width()),
                    )
                    .clicked()
                {
                    self.authoring_tools.artistic_brush = None;
                    self.authoring_tools.brush_shape = preset_shape;
                    self.authoring_tools.brush_size = preset_size;
                }
            }
        });
        nf::SectionHeader::new("Artistic").show(ui, |ui| {
            // One row per preset, rows touch.
            ui.spacing_mut().item_spacing.y = 0.;
            for (preset, label, size, shape, sample) in
                crate::authoring_tools::ArtisticBrushPreset::ALL
            {
                if !label
                    .to_lowercase()
                    .contains(&self.authoring_tools.brush_search.to_lowercase())
                {
                    continue;
                }
                if ui
                    .add(
                        nf::BrushPreset::new(label, &format!("{size:.0}"))
                            .stroke(sample)
                            .selected(self.authoring_tools.artistic_brush == Some(preset))
                            .width(ui.available_width()),
                    )
                    .clicked()
                {
                    self.authoring_tools.artistic_brush = Some(preset);
                    self.authoring_tools.brush_shape = shape;
                    self.authoring_tools.brush_size = size;
                }
            }
        });
        let mut size = self.authoring_tools.brush_size as f64;
        slider(ui, "Size", &mut size, 1. ..=200., "px");
        self.authoring_tools.brush_size = size as f32;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::s1();
            if ui
                .add(nf::IconButton::new(i16::PLUS, "New brush"))
                .clicked()
            {
                let idx = self.authoring_tools.custom_brush_presets.len() + 1;
                self.authoring_tools.custom_brush_presets.push((
                    format!("Brush {idx}"),
                    self.authoring_tools.brush_shape,
                    self.authoring_tools.brush_size,
                ));
            }
            let new_group = ui.add_enabled(
                false,
                nf::IconButton::new(i16::FOLDERPLUS, "New brush group"),
            );
            crate::ui_icons::hover_tooltip(
                new_group,
                "New brush group",
                None,
                Some("Custom brush groups are not available yet"),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let can_delete = !self.authoring_tools.custom_brush_presets.is_empty();
                let delete_resp =
                    ui.add_enabled(can_delete, nf::IconButton::new(i16::TRASH, "Delete brush"));
                if crate::ui_icons::hover_tooltip(
                    delete_resp,
                    "Delete brush",
                    None,
                    Some("Built-in brushes cannot be deleted"),
                )
                .clicked()
                {
                    self.authoring_tools.custom_brush_presets.pop();
                }
            });
        });
    }
    pub(crate) fn brush_tool_contents(&mut self, ui: &mut egui::Ui) {
        ui.add(nf::CompactTypeHeader {
            icon: i20::TOOL_BRUSH,
            title: "Brush tool",
            subtitle: "Paints fills · B",
        });
        nf::SectionHeader::new("Brush mode").show(ui, |ui| {
            let current_label = match self.authoring_tools.brush_paint_mode {
                neoflash_core::BrushPaintMode::PaintNormal => "Paint normal",
                neoflash_core::BrushPaintMode::PaintFills => "Paint fills",
                neoflash_core::BrushPaintMode::PaintBehind => "Paint behind",
                neoflash_core::BrushPaintMode::PaintSelection => "Paint selection",
                neoflash_core::BrushPaintMode::PaintInside => "Paint inside",
            };
            nf::Select::new("brush-mode", current_label)
                .width(ui.available_width())
                .show(ui, |ui| {
                    for (mode, label) in [
                        (neoflash_core::BrushPaintMode::PaintNormal, "Paint normal"),
                        (neoflash_core::BrushPaintMode::PaintFills, "Paint fills"),
                        (neoflash_core::BrushPaintMode::PaintBehind, "Paint behind"),
                        (
                            neoflash_core::BrushPaintMode::PaintSelection,
                            "Paint selection",
                        ),
                        (neoflash_core::BrushPaintMode::PaintInside, "Paint inside"),
                    ] {
                        if ui
                            .add(
                                nf::MenuItem::new(label)
                                    .checked(self.authoring_tools.brush_paint_mode == mode),
                            )
                            .clicked()
                        {
                            self.authoring_tools.brush_paint_mode = mode;
                        }
                    }
                });
            note(
                ui,
                "Normal · Fills · Behind · Selection · Inside — where paint lands relative to existing shapes.",
            );
        });
        nf::SectionHeader::new("Shape and size").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = space::s1();
                for shape in nf::BrushShapeKind::ALL {
                    if ui
                        .add(nf::BrushShape::new(shape).selected(
                            self.authoring_tools.artistic_brush.is_none()
                                && self.authoring_tools.brush_shape == shape,
                        ))
                        .clicked()
                    {
                        self.authoring_tools.artistic_brush = None;
                        self.authoring_tools.brush_shape = shape;
                    }
                }
            });
            let mut size = self.authoring_tools.brush_size as f64;
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                slider(ui, "Size", &mut size, 1. ..=200., "px");
                slider_range(ui, "1", "200");
            });
            self.authoring_tools.brush_size = size as f32;
            slider(
                ui,
                "Smoothing",
                &mut self.authoring_tools.brush_smoothing,
                0. ..=100.,
                "",
            );
        });
        nf::SectionHeader::new("Pen pressure and tilt").show(ui, |ui| {
            ui.horizontal(|ui| {
                neoflash_ui::icons::show(
                    ui,
                    i16::PRESSURE,
                    neoflash_ui::palette(ui.ctx()).text_secondary,
                );
                ui.add(nf::Checkbox::new(
                    &mut self.authoring_tools.brush_pressure,
                    "Pressure controls size",
                ));
            });
            ui.horizontal(|ui| {
                neoflash_ui::icons::show(
                    ui,
                    i16::TILT,
                    neoflash_ui::palette(ui.ctx()).text_secondary,
                );
                ui.add(nf::Checkbox::new(
                    &mut self.authoring_tools.brush_tilt,
                    "Tilt controls angle",
                ));
            });
        });
        nf::SectionHeader::new("Fill").show(ui, |ui| {
            ui.horizontal(|ui| {
                self.tool_color_well(ui, false);
                ui.add(nf::Checkbox::new(
                    &mut self.authoring_tools.brush_lock_fill,
                    "Lock fill",
                ));
            });
        });
        if ui
            .add(nf::Button::new("Brush library…").width(ui.available_width()))
            .clicked()
        {
            self.show_panel(PanelId::Brushes);
        }
    }
    pub(crate) fn pencil_tool_contents(&mut self, ui: &mut egui::Ui) {
        ui.add(nf::CompactTypeHeader {
            icon: i20::TOOL_PENCIL,
            title: "Pencil tool",
            subtitle: "Draws strokes · Y",
        });
        nf::SectionHeader::new("Pencil mode").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.;
                let modes = [PencilMode::Straighten, PencilMode::Smooth, PencilMode::Ink];
                if let Some(index) = (nf::IconGroup {
                    items: &[(i16::PENCIL_STRAIGHTEN, "Straighten"), (i16::PENCIL_SMOOTH, "Smooth"), (i16::PENCIL_INK, "Ink")],
                    selected: modes.iter().position(|mode| *mode == self.workspace.tools.pencil_mode),
                }).show(ui) { self.workspace.tools.pencil_mode = modes[index]; }
                ui.label(rich(self.workspace.tools.pencil_mode.label(), TextStyle::Body));
            });
            note(ui, "Straighten turns strokes into lines and arcs, Smooth evens out the curve, Ink keeps the stroke as drawn.");
            ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                ui.add_enabled_ui(self.workspace.tools.pencil_mode != PencilMode::Ink, |ui| {
                    slider(ui, "Smoothing", &mut self.workspace.tools.pencil_smoothing, 0. ..=100., "");
                });
                slider_range(ui, "0", "100");
            });
        });
        nf::SectionHeader::new("Stroke").show(ui, |ui| {
            ui.horizontal(|ui| {
                self.tool_color_well(ui, true);
                ui.add(
                    nf::Field::new(&mut self.stroke_width, "Stroke width")
                        .decimals(2)
                        .step(0.25)
                        .range(0.1..=100.)
                        .presets(&[0.25, 0.5, 1., 2., 4., 8.])
                        .width(ui.available_width()),
                );
            });
            ui.add_enabled_ui(false, |ui| {
                nf::LineStyleSelect::show(
                    ui,
                    "pencil-line-style",
                    &mut nf::LineStyle::Solid,
                    ui.available_width(),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.;
                    ui.label(rich("Cap", TextStyle::Body));
                    nf::IconGroup {
                        items: &[
                            (i16::CAP_NONE, "None"),
                            (i16::CAP_ROUND, "Round"),
                            (i16::CAP_SQUARE, "Square"),
                        ],
                        selected: Some(1),
                    }
                    .show(ui);
                    ui.label(rich("Join", TextStyle::Body));
                    nf::IconGroup {
                        items: &[
                            (i16::JOIN_MITER, "Miter"),
                            (i16::JOIN_ROUND, "Round"),
                            (i16::JOIN_BEVEL, "Bevel"),
                        ],
                        selected: Some(1),
                    }
                    .show(ui);
                });
            });
            let adv_resp = ui
                .add_enabled_ui(false, |ui| {
                    ui.horizontal(|ui| {
                        ui.add(nf::Checkbox::new(&mut false, "Stroke hinting"));
                        nf::Select::new("pencil-scale", "Normal")
                            .prefix("Scale")
                            .width(ui.available_width())
                            .show(ui, |_| {});
                    });
                })
                .response;
            crate::ui_icons::hover_tooltip(
                adv_resp,
                "",
                None,
                Some("Advanced stroke styles are not available yet"),
            );
        });
    }
    fn tool_color_well(&mut self, ui: &mut egui::Ui, stroke: bool) {
        let color = if stroke { self.stroke } else { self.fill };
        let key = if stroke {
            "tool-well-stroke"
        } else {
            "tool-well-fill"
        };
        let resp = ui.add(nf::ColorWell {
            target: if stroke {
                nf::ColorWellTarget::Stroke
            } else {
                nf::ColorWellTarget::Fill
            },
            color: (color[3] > 0)
                .then(|| Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3])),
            active: true,
        });
        crate::authoring_modify::update_color_popover_anchor(ui.ctx(), key, resp.rect);
        if resp.clicked() {
            ui.ctx()
                .data_mut(|d| d.insert_temp(egui::Id::new("color-panel-active-stroke"), stroke));
            self.authoring_modify.color_selection = true;
            self.workspace.color_picker_expanded = true;
            crate::authoring_modify::request_color_popover(ui.ctx(), key, resp.rect, stroke, true);
            self.show_panel(PanelId::Color);
        }
        self.show_active_color_popover(ui);
    }
}

#[cfg(test)]
#[path = "../tool_workflow_tests.rs"]
mod tests;
