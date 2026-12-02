//! Bounded property rows and non-destructive RGBA editing shared by panels,
//! composed from NF2 fields (`neoflash_ui::components`).
use crate::app::Editor;
use eframe::egui::{self, Response};
use neoflash_core::{Color, GradientKind, GradientPaint};
use neoflash_ui::{
    TextStyle,
    components::{DragField, TextField},
    palette as nf_palette,
    tokens::space,
    typography::rich,
};
use std::ops::RangeInclusive;

pub(crate) struct PropertyEdit {
    scope: egui::Id,
    control: egui::Id,
    context: egui::Id,
    pub(crate) used_color: Option<crate::panels::UsedColorEdit>,
}

impl PropertyEdit {
    pub(crate) fn has_scope(&self, scope: egui::Id) -> bool {
        self.scope == scope
    }
}

#[derive(Default)]
pub(crate) struct PropertyChanges {
    pub control: Option<egui::Id>,
}
impl PropertyChanges {
    pub fn note(&mut self, response: Response) {
        if response.changed() {
            self.control = Some(response.id);
        }
    }
}

/// Label column + content: used where a control has no inline prefix (selects, icon groups, toggles).
pub(crate) fn property_row<R>(
    ui: &mut egui::Ui,
    label: &str,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let label_width = crate::theme::label_width();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = space::s2();
        ui.set_min_height(crate::theme::property_row_h() - ui.spacing().item_spacing.y);
        // ComboBox::height controls its menu; its button uses interact_size.
        ui.spacing_mut().interact_size.y = crate::theme::control_h();
        ui.allocate_ui_with_layout(
            egui::vec2(label_width, crate::theme::control_h()),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                // Reserve the whole label column, while keeping the label
                // itself at its left edge rather than centering its widget.
                ui.set_min_size(egui::vec2(label_width, crate::theme::control_h()));
                ui.set_max_width(label_width);
                let color = if ui.is_enabled() {
                    nf_palette(ui.ctx()).text_secondary
                } else {
                    nf_palette(ui.ctx()).text_disabled
                };
                let text_resp = ui.add(
                    egui::Label::new(rich(label, TextStyle::Body).color(color))
                        .halign(egui::Align::Min)
                        .truncate(),
                );
                neoflash_ui::components::tooltip(text_resp, label, None);
            },
        );
        content(ui)
    })
    .inner
}

/// `NF2/Field` (text) with the label as inline prefix. The returned response
/// is the text editor itself, so callers can request focus.
pub(crate) fn text_row(ui: &mut egui::Ui, label: &str, value: &mut String) -> Response {
    let mut response = ui.add(TextField::new(value, label).prefix(label));
    response.id = TextField::edit_id(response.id);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(ui.is_enabled(), &*value, &*value, label);
        info.label = Some(label.into());
        info
    });
    response
}

pub(crate) fn numeric_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f64,
    range: RangeInclusive<f64>,
    speed: f64,
) -> Response {
    let id = ui.id().with(("numeric-property", label));
    ui.scope_builder(egui::UiBuilder::new().id(id), |ui| {
        number_field(ui, label, value, range, speed, "", None)
    })
    .inner
}

fn numeric_name(label: &str) -> &str {
    match label {
        "X" => "Position X (px)",
        "Y" => "Position Y (px)",
        "W" => "Width (px)",
        "H" => "Height (px)",
        "Scale X" => "Horizontal scale factor",
        "Scale Y" => "Vertical scale factor",
        _ => label,
    }
}

/// One inspector number: `DragField` with the label as prefix and an
/// accessible name derived from it.
pub(crate) fn number_field(
    ui: &mut egui::Ui,
    prefix: &str,
    value: &mut f64,
    range: RangeInclusive<f64>,
    speed: f64,
    suffix: &str,
    width: Option<f32>,
) -> Response {
    let name = numeric_name(prefix).to_owned();
    let before = *value;
    let (lo, hi) = (*range.start(), *range.end());
    let mut field = DragField::new(value, &name)
        .prefix(prefix)
        .suffix(suffix)
        .range(range)
        .speed(speed)
        .max_decimals(2);
    if let Some(width) = width {
        field = field.width(width);
    }
    let mut response = ui.add(field);
    if *value != before {
        if !value.is_finite() {
            *value = before;
        } else {
            *value = value.clamp(lo, hi);
        }
    }
    // TextEdit also marks changes while a pending number is being typed.
    // Consumers should begin a document transaction only for applied values.
    response.flags.set(
        egui::response::Flags::CHANGED,
        (*value - before).abs() > 1e-12,
    );
    neoflash_ui::components::tooltip(
        response,
        "Click to type · drag to scrub · Shift for precision · Enter to apply · Esc to cancel",
        None,
    )
}

/// Narrowest shared form-grid cell that still shows a prefix and four digits (`width/num`).
/// All paired editor forms use this one threshold so docked and detached panels
/// switch to the same left-before-right stack instead of drifting independently.
pub(crate) fn form_cell_min() -> f32 {
    neoflash_ui::metrics::field_num()
}

/// Width a form row may use: what is left of the row inside the visible panel. `available_width`
/// alone follows `max_rect`, which an overflowing sibling has already widened; the clip rect is
/// the panel (or scroll viewport) edge and never moves. Invisible and sizing passes have no clip
/// rect to measure against and keep the plain available width.
pub(crate) fn visible_row_width(ui: &egui::Ui) -> f32 {
    let available = ui.available_width();
    let clip = ui.clip_rect();
    if !ui.is_visible() || !clip.is_positive() || !clip.right().is_finite() {
        return available;
    }
    let visible = clip.right() - ui.cursor().left();
    if visible > 0.0 {
        available.min(visible)
    } else {
        available
    }
}

/// Lay out two inspector cells on one shared grid. Every caller receives the
/// exact cell width, so prefixes, icons and nested selectors cannot change the
/// X position of the second column from row to row. The row is budgeted from
/// the visible width (two equal cells and one `gap/control`), so it never
/// extends past the panel's right edge. At genuinely narrow widths the cells
/// stack instead of clipping or shrinking below their usable size.
pub(crate) fn two_column_row<L, R>(
    ui: &mut egui::Ui,
    left: impl FnOnce(&mut egui::Ui, f32) -> L,
    right: impl FnOnce(&mut egui::Ui, f32) -> R,
) -> (L, R) {
    let gap = space::s2();
    let available = visible_row_width(ui);
    if available < form_cell_min() * 2.0 + gap {
        return ui
            .vertical(|ui| {
                ui.spacing_mut().item_spacing.y = gap;
                ui.set_width(available);
                let left = left(ui, available);
                let right = right(ui, available);
                (left, right)
            })
            .inner;
    }

    let width = ((available - gap) / 2.0).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        let left = ui
            .allocate_ui_with_layout(
                egui::vec2(width, crate::theme::control_h()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(width);
                    left(ui, width)
                },
            )
            .inner;
        let right = ui
            .allocate_ui_with_layout(
                egui::vec2(width, crate::theme::control_h()),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(width);
                    right(ui, width)
                },
            )
            .inner;
        (left, right)
    })
    .inner
}

/// Paired values use the same scrub/commit interaction as single rows.
pub(crate) fn numeric_pair(
    ui: &mut egui::Ui,
    labels: [&str; 2],
    values: [&mut f64; 2],
    range: RangeInclusive<f64>,
    speed: f64,
) -> [Response; 2] {
    numeric_pair_with_suffix(ui, labels, values, range, speed, "")
}

pub(crate) fn numeric_pair_with_suffix(
    ui: &mut egui::Ui,
    labels: [&str; 2],
    values: [&mut f64; 2],
    range: RangeInclusive<f64>,
    speed: f64,
    suffix: &str,
) -> [Response; 2] {
    let [a, b] = values;
    // Resolve property identity before choosing the responsive layout. The
    // global child scopes keep DragValue/TextEdit IDs through row wrapping.
    let ids = labels.map(|label| ui.id().with(("numeric-property", label)));
    let first_range = range.clone();
    let (first, second) = two_column_row(
        ui,
        |ui, width| {
            ui.scope_builder(egui::UiBuilder::new().id(ids[0]), |ui| {
                number_field(ui, labels[0], a, first_range, speed, suffix, Some(width))
            })
            .inner
        },
        |ui, width| {
            ui.scope_builder(egui::UiBuilder::new().id(ids[1]), |ui| {
                number_field(ui, labels[1], b, range, speed, suffix, Some(width))
            })
            .inner
        },
    );
    [first, second]
}

pub(crate) fn percent_row(ui: &mut egui::Ui, label: &str, value: &mut f64) -> Response {
    let mut percent = *value * 100.;
    let response = number_field(ui, label, &mut percent, 0. ..=100., 0.5, " %", None);
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::drag_value(ui.is_enabled(), percent);
        info.label = Some(format!("{label} percent"));
        info
    });
    if response.changed() {
        *value = percent / 100.;
    }
    response
}

/// Content width of the colour popovers (mixer, swatches): the inspector plus one panel padding
/// (276 / 248 / 230), so everything laid out for the inspector fits with room to spare.
pub(crate) fn paint_popover_width() -> f32 {
    neoflash_ui::metrics::inspector() + space::s4()
}

/// Only write picker output on a real edit. Keeping RGB and alpha separate
/// avoids the lossy premultiply/unpremultiply round trip for transparent colors.
pub(crate) fn paint_row(ui: &mut egui::Ui, id: &str, label: &str, value: &mut Color) -> Response {
    color_row(ui, id, label, label, value)
}

pub(crate) fn set_paint_row_gradient(
    ctx: &egui::Context,
    id: &str,
    gradient: Option<GradientPaint>,
) {
    let key = egui::Id::new(("paint-row-grad-paint", id));
    ctx.data_mut(|d| {
        if let Some(g) = gradient {
            d.insert_temp(key, g);
        } else {
            d.remove::<GradientPaint>(key);
        }
    });
}

pub(crate) fn paint_checkerboard(painter: &egui::Painter, rect: egui::Rect, cell: f32) {
    let p = nf_palette(painter.ctx());
    painter.rect_filled(rect, egui::CornerRadius::ZERO, p.bg_raised);
    let cols = (rect.width() / cell).ceil() as i32;
    let rows = (rect.height() / cell).ceil() as i32;
    let clipped = painter.with_clip_rect(rect);
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 1 {
                let min = egui::pos2(rect.left() + c as f32 * cell, rect.top() + r as f32 * cell);
                clipped.rect_filled(
                    egui::Rect::from_min_size(min, egui::vec2(cell, cell)),
                    egui::CornerRadius::ZERO,
                    p.bg_hover,
                );
            }
        }
    }
}

/// Shared multi-stop gradient swatch renderer used across Tools (`FillStrokeChip`),
/// Color (`ColorWell`), Properties (`color_swatch`), and Swatches.
pub(crate) fn paint_gradient_swatch(
    painter: &egui::Painter,
    rect: egui::Rect,
    gradient: &GradientPaint,
    corner_radius: f32,
) {
    let inner = rect.shrink(0.5);
    if inner.width() <= 0.0 || inner.height() <= 0.0 {
        return;
    }
    if gradient.stops.iter().any(|s| s.color[3] < 255) {
        paint_checkerboard(painter, inner, 4.0);
    }
    let to_c32 = |c: Color| egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
    let mut mesh = egui::Mesh::default();
    match gradient.kind {
        GradientKind::Linear => {
            const STEPS: usize = 20;
            for i in 0..=STEPS {
                let f = i as f32 / STEPS as f32;
                let x = egui::lerp(inner.left()..=inner.right(), f);
                let col = to_c32(gradient.sample_at_unit(f64::from(f)));
                mesh.colored_vertex(egui::pos2(x, inner.top()), col);
                mesh.colored_vertex(egui::pos2(x, inner.bottom()), col);
            }
            for i in 0..(STEPS as u32) {
                let b = i * 2;
                mesh.add_triangle(b, b + 1, b + 2);
                mesh.add_triangle(b + 1, b + 3, b + 2);
            }
        }
        GradientKind::Radial => {
            const GRID: usize = 12;
            let focal = gradient.focal_point_ratio.clamp(-0.85, 0.85);
            for iy in 0..=GRID {
                let fy = iy as f32 / GRID as f32;
                let y = egui::lerp(inner.top()..=inner.bottom(), fy);
                let gy = f64::from(fy) * 2.0 - 1.0;
                for ix in 0..=GRID {
                    let fx = ix as f32 / GRID as f32;
                    let x = egui::lerp(inner.left()..=inner.right(), fx);
                    let gx = f64::from(fx) * 2.0 - 1.0;
                    let dx = gx - focal;
                    let qa = focal * focal - 1.0;
                    let qb = 2.0 * focal * dx;
                    let qc = dx * dx + gy * gy;
                    let u = if qc == 0.0 {
                        0.0
                    } else if qa.abs() < 1e-12 {
                        if qb == 0.0 { 1.0 } else { -qc / qb }
                    } else {
                        (-qb - (qb * qb - 4.0 * qa * qc).max(0.0).sqrt()) / (2.0 * qa)
                    }
                    .clamp(0.0, 1.0);
                    let col = to_c32(gradient.sample_at_unit(u));
                    mesh.colored_vertex(egui::pos2(x, y), col);
                }
            }
            let stride = (GRID + 1) as u32;
            for iy in 0..(GRID as u32) {
                for ix in 0..(GRID as u32) {
                    let v00 = iy * stride + ix;
                    let v10 = v00 + 1;
                    let v01 = v00 + stride;
                    let v11 = v01 + 1;
                    mesh.add_triangle(v00, v01, v10);
                    mesh.add_triangle(v10, v01, v11);
                }
            }
        }
    }
    painter.add(egui::Shape::mesh(mesh));
    let p = nf_palette(painter.ctx());
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(corner_radius as u8),
        egui::Stroke::new(1.0_f32, p.border_default),
        egui::StrokeKind::Inside,
    );
}

/// `NF2/Color Field` layout for an unmultiplied RGBA value: swatch (opens the
/// NF2 Color & Fill Type popover), hex with optional inline prefix, and an `α` percentage field.
pub(crate) fn color_row(
    ui: &mut egui::Ui,
    id: &str,
    prefix: &str,
    label: &str,
    value: &mut Color,
) -> Response {
    ui.push_id(id, |ui| {
        let mut alpha = value[3] as f64 / 255. * 100.;
        let before = alpha;
        let alpha_name = if label == "Background" {
            "Alpha".to_owned()
        } else {
            format!("{label} alpha")
        };
        let ((swatch, hex), mut alpha_response) = two_column_row(
            ui,
            |ui, width| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = space::s2();
                    let swatch = color_swatch(ui, id, label, value);
                    let hex_width = (width - neoflash_ui::metrics::swatch() - space::s2()).max(0.0);
                    let hex = hex_field(ui, prefix, label, value, hex_width);
                    (swatch, hex)
                })
                .inner
            },
            |ui, width| {
                ui.add(
                    DragField::new(&mut alpha, &alpha_name)
                        .prefix("α")
                        .suffix(" %")
                        .range(0. ..=100.)
                        .speed(0.5)
                        .max_decimals(2)
                        .width(width),
                )
            },
        );
        alpha_response
            .flags
            .set(egui::response::Flags::CHANGED, alpha != before);
        let alpha_response =
            neoflash_ui::components::tooltip(alpha_response, &format!("{label} alpha"), None);
        if alpha_response.changed() {
            value[3] = (alpha / 100. * 255.).round().clamp(0., 255.) as u8;
            *value = crate::authoring_modify::ensure_solid_non_none(*value);
        }
        if alpha_response.changed() {
            alpha_response
        } else if hex.changed() {
            hex
        } else {
            swatch
        }
    })
    .inner
}

/// `Swatch` chip (`size/swatch`) in a control-height hit area; click opens the Color & Fill Type
/// popover. The allocated width is the chip's, so `color_row` budgets its cell exactly.
pub(crate) fn color_swatch(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    value: &mut Color,
) -> Response {
    let side = neoflash_ui::metrics::swatch();
    let (rect, mut response) = ui.allocate_exact_size(
        egui::vec2(side, crate::theme::control_h()),
        egui::Sense::click(),
    );
    let chip = egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(side));
    let grad_key = egui::Id::new(("paint-row-grad-paint", id));
    if let Some(grad) = ui.data(|d| d.get_temp::<GradientPaint>(grad_key)) {
        paint_gradient_swatch(ui.painter(), chip, &grad, space::s1());
    } else {
        let shown = egui::Color32::from_rgba_unmultiplied(value[0], value[1], value[2], value[3]);
        neoflash_ui::components::display::paint_swatch(ui, chip, shown, space::s1());
    }
    let p = nf_palette(ui.ctx());
    if response.hovered() && ui.is_enabled() {
        ui.painter().rect_stroke(
            chip.expand(1.),
            egui::CornerRadius::same(space::s1() as u8),
            egui::Stroke::new(1.0_f32, p.border_strong),
            egui::StrokeKind::Outside,
        );
    }
    if neoflash_ui::theme::keyboard_focus(ui, &response) {
        neoflash_ui::theme::focus_ring(ui, chip, space::s1());
    }
    let popover_target = match id {
        "shape-fill" => Some(("shape-fill", false, true)),
        "shape-stroke" => Some(("shape-stroke", true, true)),
        "path-fill" => Some(("path-fill", false, true)),
        "path-stroke" => Some(("path-stroke", true, true)),
        "text-color" => Some(("text-color", false, true)),
        "text-box-color" => Some(("text-box-color", false, true)),
        "inspector-tool-fill" => Some(("inspector-tool-fill", false, true)),
        "inspector-tool-stroke" => Some(("inspector-tool-stroke", true, true)),
        _ => None,
    };
    if let Some((static_id, stroke_well, color_selection)) = popover_target {
        crate::authoring_modify::update_color_popover_anchor(ui.ctx(), static_id, chip);
        if response.clicked() {
            crate::authoring_modify::request_color_popover(
                ui.ctx(),
                static_id,
                chip,
                stroke_well,
                color_selection,
            );
        }
    } else if show_rgba_color_popup(ui, &response, chip, label, value) {
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::labeled(
            egui::WidgetType::ColorButton,
            ui.is_enabled(),
            format!("{label} color"),
        )
    });
    neoflash_ui::components::tooltip(response, &format!("{label} color"), None)
}

pub(crate) fn show_color32_field_popup(
    ui: &mut egui::Ui,
    response: &Response,
    swatch_clicked: bool,
    label: &str,
    color: &mut egui::Color32,
) -> bool {
    let ctx = ui.ctx().clone();
    let open_id = response.id.with("nf2-rgba-popup-open");
    let mut is_open = ctx.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    if swatch_clicked {
        is_open = !is_open;
        ctx.data_mut(|d| d.insert_temp(open_id, is_open));
    }
    if !is_open {
        return false;
    }
    let anchor = response.rect;
    let mut rgba = color.to_srgba_unmultiplied();
    let mut changed = false;
    let mut close_now = false;
    let area_resp = egui::Area::new(response.id.with("nf2-rgba-popup-area"))
        .order(egui::Order::Foreground)
        .constrain(true)
        .fixed_pos(egui::pos2(anchor.left(), anchor.bottom() + 4.0))
        .show(&ctx, |ui| {
            neoflash_ui::components::popover_frame(&ctx).show(ui, |ui| {
                let (c, should_close) =
                    rgba_color_popover(ui, response.id.with("nf2-rgba-state"), label, &mut rgba);
                changed = c;
                close_now = should_close;
            });
        });
    if changed {
        *color = egui::Color32::from_rgba_unmultiplied(rgba[0], rgba[1], rgba[2], rgba[3]);
    }
    let popup_rect = area_resp.response.rect;
    let (pressed, pointer_pos, escape) = ctx.input(|i| {
        (
            i.pointer.any_pressed(),
            i.pointer.interact_pos(),
            i.key_pressed(egui::Key::Escape),
        )
    });
    let clicked_outside = pressed
        && pointer_pos.is_some_and(|pos| {
            !popup_rect.contains(pos)
                && !anchor.contains(pos)
                && ctx
                    .layer_id_at(pos)
                    .is_none_or(|layer| layer.order < egui::Order::Foreground)
        });
    if close_now || clicked_outside || escape {
        ctx.data_mut(|d| d.insert_temp(open_id, false));
    }
    changed
}

pub(crate) fn show_rgba_color_popup(
    ui: &mut egui::Ui,
    trigger: &Response,
    anchor: egui::Rect,
    label: &str,
    value: &mut Color,
) -> bool {
    let ctx = ui.ctx().clone();
    let open_id = trigger.id.with("nf2-rgba-popup-open");
    let mut is_open = ctx.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    if trigger.clicked() {
        is_open = !is_open;
        ctx.data_mut(|d| d.insert_temp(open_id, is_open));
    }
    if !is_open {
        return false;
    }
    let mut changed = false;
    let mut close_now = false;
    let area_resp = egui::Area::new(trigger.id.with("nf2-rgba-popup-area"))
        .order(egui::Order::Foreground)
        .constrain(true)
        .fixed_pos(egui::pos2(anchor.left(), anchor.bottom() + 4.0))
        .show(&ctx, |ui| {
            neoflash_ui::components::popover_frame(&ctx).show(ui, |ui| {
                let (c, should_close) =
                    rgba_color_popover(ui, trigger.id.with("nf2-rgba-state"), label, value);
                changed = c;
                close_now = should_close;
            });
        });
    let popup_rect = area_resp.response.rect;
    let (pressed, pointer_pos, escape) = ctx.input(|i| {
        (
            i.pointer.any_pressed(),
            i.pointer.interact_pos(),
            i.key_pressed(egui::Key::Escape),
        )
    });
    let clicked_outside = pressed
        && pointer_pos.is_some_and(|pos| {
            !popup_rect.contains(pos)
                && !anchor.contains(pos)
                && ctx
                    .layer_id_at(pos)
                    .is_none_or(|layer| layer.order < egui::Order::Foreground)
        });
    if close_now || clicked_outside || escape {
        ctx.data_mut(|d| d.insert_temp(open_id, false));
    }
    changed
}

pub(crate) fn rgba_color_popover(
    ui: &mut egui::Ui,
    state_id: egui::Id,
    label: &str,
    value: &mut Color,
) -> (bool, bool) {
    use crate::authoring_modify::PaintFillType;
    use neoflash_ui::components::{
        self as c, ColorPicker, Field, MenuItem, Segmented, Select, SwatchesPopover,
        color_picker::{Hsb, hsv},
    };

    let width = paint_popover_width();
    ui.set_min_width(width);
    ui.set_max_width(width);
    ui.spacing_mut().item_spacing.y = space::s2();

    let mode_id = state_id.with("mode");
    let model_id = state_id.with("model-hsb");
    let stops_id = state_id.with("stops");
    let stop_sel_id = state_id.with("stop-sel");
    let hsb_id = state_id.with("hsb");

    let default_mode = if *value == [0, 0, 0, 0] {
        PaintFillType::None
    } else {
        PaintFillType::Solid
    };
    let mut mode = ui
        .data(|d| d.get_temp::<PaintFillType>(mode_id))
        .unwrap_or(default_mode);
    let mut model_hsb = ui.data(|d| d.get_temp::<bool>(model_id)).unwrap_or(false);
    let mut changed = false;
    let mut should_close = false;

    let width = ui.available_width();
    Select::new(state_id.with("fill-type-select"), mode.label())
        .width(width)
        .show(ui, |ui| {
            for candidate in [
                PaintFillType::None,
                PaintFillType::Solid,
                PaintFillType::LinearGradient,
                PaintFillType::RadialGradient,
                PaintFillType::BitmapFill,
            ] {
                if ui
                    .add(MenuItem::new(candidate.label()).checked(mode == candidate))
                    .clicked()
                {
                    mode = candidate;
                    match mode {
                        PaintFillType::None => {
                            if *value != [0, 0, 0, 0] {
                                *value = [0, 0, 0, 0];
                                changed = true;
                            }
                        }
                        PaintFillType::Solid
                        | PaintFillType::LinearGradient
                        | PaintFillType::RadialGradient
                        | PaintFillType::BitmapFill => {
                            if *value == [0, 0, 0, 0] {
                                *value = [255, 255, 255, 255];
                                changed = true;
                            } else {
                                *value = crate::authoring_modify::ensure_solid_non_none(*value);
                            }
                        }
                    }
                    ui.close();
                }
            }
        });
    ui.data_mut(|d| d.insert_temp(mode_id, mode));

    let mut c32 = egui::Color32::from_rgba_unmultiplied(value[0], value[1], value[2], value[3]);
    let cf = show_safe_color_field(ui, &mut c32, label, Some(width));
    if cf.response.changed() {
        let next = c32.to_srgba_unmultiplied();
        if mode == PaintFillType::None && next != *value {
            mode = PaintFillType::Solid;
            ui.data_mut(|d| d.insert_temp(mode_id, mode));
        }
        *value = if mode == PaintFillType::None {
            [0, 0, 0, 0]
        } else {
            crate::authoring_modify::ensure_solid_non_none(next)
        };
        changed = true;
    }

    let to_hsb = |c: Color| -> Hsb {
        let (r, g, b, a) = (
            c[0] as f32 / 255.0,
            c[1] as f32 / 255.0,
            c[2] as f32 / 255.0,
            c[3] as f32 / 255.0,
        );
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let d = max - min;
        let h = if d <= 1e-6 {
            0.0
        } else if (max - r).abs() <= 1e-6 {
            ((g - b) / d).rem_euclid(6.0) / 6.0
        } else if (max - g).abs() <= 1e-6 {
            ((b - r) / d + 2.0) / 6.0
        } else {
            ((r - g) / d + 4.0) / 6.0
        };
        let s = if max <= 1e-6 { 0.0 } else { d / max };
        hsv(h, s, max, a)
    };
    let mut hsb = ui
        .data(|d| d.get_temp::<Hsb>(hsb_id))
        .filter(|cached| egui::Color32::from(*cached).to_srgba_unmultiplied() == *value)
        .unwrap_or_else(|| to_hsb(*value));

    if ui.add(ColorPicker { color: &mut hsb }).changed() {
        *value = egui::Color32::from(hsb).to_srgba_unmultiplied();
        if mode == PaintFillType::None && value[3] > 0 {
            mode = PaintFillType::Solid;
            ui.data_mut(|d| d.insert_temp(mode_id, mode));
        }
        changed = true;
    }

    Segmented::show(ui, &mut model_hsb, &[(false, "RGB"), (true, "HSB")], false);
    ui.data_mut(|d| d.insert_temp(model_id, model_hsb));

    ui.horizontal(|ui| {
        if !model_hsb {
            let mut r = f64::from(value[0]);
            let mut g = f64::from(value[1]);
            let mut b = f64::from(value[2]);
            let rr = ui.add(
                Field::new(&mut r, "Red")
                    .prefix("R")
                    .range(0.0..=255.0)
                    .decimals(0)
                    .width(80.0),
            );
            let rg = ui.add(
                Field::new(&mut g, "Green")
                    .prefix("G")
                    .range(0.0..=255.0)
                    .decimals(0)
                    .width(80.0),
            );
            let rb = ui.add(
                Field::new(&mut b, "Blue")
                    .prefix("B")
                    .range(0.0..=255.0)
                    .decimals(0)
                    .width(80.0),
            );
            for resp in [&rr, &rg, &rb] {
                if resp.changed() {
                    value[0] = r.round().clamp(0.0, 255.0) as u8;
                    value[1] = g.round().clamp(0.0, 255.0) as u8;
                    value[2] = b.round().clamp(0.0, 255.0) as u8;
                    if value[3] == 0 {
                        value[3] = 255;
                    }
                    hsb = to_hsb(*value);
                    changed = true;
                }
            }
        } else {
            let mut h_deg = f64::from(hsb.h * 360.0);
            let mut s_pct = f64::from(hsb.s * 100.0);
            let mut v_pct = f64::from(hsb.v * 100.0);
            let rh = ui.add(
                Field::new(&mut h_deg, "Hue")
                    .prefix("H")
                    .unit("°")
                    .range(0.0..=360.0)
                    .decimals(0)
                    .width(80.0),
            );
            let rs = ui.add(
                Field::new(&mut s_pct, "Saturation")
                    .prefix("S")
                    .unit("%")
                    .range(0.0..=100.0)
                    .decimals(0)
                    .width(80.0),
            );
            let rv = ui.add(
                Field::new(&mut v_pct, "Brightness")
                    .prefix("B")
                    .unit("%")
                    .range(0.0..=100.0)
                    .decimals(0)
                    .width(80.0),
            );
            for resp in [&rh, &rs, &rv] {
                if resp.changed() {
                    hsb.h = (h_deg.clamp(0.0, 360.0) / 360.0) as f32;
                    hsb.s = (s_pct.clamp(0.0, 100.0) / 100.0) as f32;
                    hsb.v = (v_pct.clamp(0.0, 100.0) / 100.0) as f32;
                    if hsb.a == 0.0 {
                        hsb.a = 1.0;
                    }
                    *value = egui::Color32::from(hsb).to_srgba_unmultiplied();
                    changed = true;
                }
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(hsb_id, hsb));

    if matches!(
        mode,
        PaintFillType::LinearGradient | PaintFillType::RadialGradient
    ) {
        let mut stops = ui
            .data(|d| d.get_temp::<Vec<(f32, egui::Color32)>>(stops_id))
            .unwrap_or_else(|| {
                vec![
                    (
                        0.0,
                        egui::Color32::from_rgba_unmultiplied(
                            value[0], value[1], value[2], value[3],
                        ),
                    ),
                    (1.0, egui::Color32::BLACK),
                ]
            });
        let mut selected = ui.data(|d| d.get_temp::<usize>(stop_sel_id)).unwrap_or(0);
        if selected >= stops.len() {
            selected = stops.len().saturating_sub(1);
        }
        let bar_w = ui.available_width().max(120.0);
        if show_stable_gradient_bar(ui, &mut stops, &mut selected, bar_w, Some(15)).changed()
            && let Some((_, stop_col)) = stops.get(selected)
        {
            *value = stop_col.to_srgba_unmultiplied();
            changed = true;
        }
        ui.data_mut(|d| {
            d.insert_temp(stops_id, stops);
            d.insert_temp(stop_sel_id, selected);
        });
    }

    c::SectionHeader::new("Swatches")
        .id_salt(state_id.with("swatches-sec"))
        .default_open(false)
        .show(ui, |ui| {
            let palette = c::default_palette();
            let mut swatch_c32 =
                egui::Color32::from_rgba_unmultiplied(value[0], value[1], value[2], value[3]);
            let before = swatch_c32;
            let out = show_safe_swatches_popover(
                ui,
                SwatchesPopover {
                    color: &mut swatch_c32,
                    recent: &[],
                    document: &[before],
                    palette: &palette,
                    gradients: &[],
                },
            );
            if out.no_colour {
                *value = [0, 0, 0, 0];
                mode = PaintFillType::None;
                ui.data_mut(|d| d.insert_temp(mode_id, mode));
                changed = true;
                should_close = true;
            } else if out.picked || swatch_c32 != before {
                let mut next = swatch_c32.to_srgba_unmultiplied();
                let before_rgba = before.to_srgba_unmultiplied();
                if next[3] == 0 && (out.picked || next[..3] != before_rgba[..3]) {
                    next[3] = 255;
                }
                *value = crate::authoring_modify::ensure_solid_non_none(next);
                mode = PaintFillType::Solid;
                ui.data_mut(|d| d.insert_temp(mode_id, mode));
                changed = true;
                if out.picked {
                    should_close = true;
                }
            }
        });

    (changed, should_close)
}

/// Hex value (`#RRGGBB`, Roboto Mono). Typed text applies on Enter/blur;
/// Escape or an invalid value restores the stored color.
fn hex_field(
    ui: &mut egui::Ui,
    prefix: &str,
    label: &str,
    value: &mut Color,
    width: f32,
) -> Response {
    let draft_id = ui.id().with("hex-draft");
    let current = format!("#{:02X}{:02X}{:02X}", value[0], value[1], value[2]);
    let mut text = ui
        .data(|d| d.get_temp::<String>(draft_id))
        .unwrap_or_else(|| current.clone());
    let name = format!("{label} hex");
    let mut response = ui.add(
        TextField::new(&mut text, &name)
            .prefix(prefix)
            .mono()
            .width(width),
    );
    response.id = TextField::edit_id(response.id);
    let mut applied = false;
    if response.lost_focus() {
        if !ui.input(|i| i.key_pressed(egui::Key::Escape))
            && let Some(rgb) = parse_ascii_hex_rgb(&text)
            && rgb[..] != value[..3]
        {
            value[..3].copy_from_slice(&rgb);
            *value = crate::authoring_modify::ensure_solid_non_none(*value);
            applied = true;
        }
        ui.data_mut(|d| d.remove::<String>(draft_id));
    } else if response.has_focus() {
        ui.data_mut(|d| d.insert_temp(draft_id, text));
    } else {
        ui.data_mut(|d| d.remove::<String>(draft_id));
    }
    response.flags.set(egui::response::Flags::CHANGED, applied);
    neoflash_ui::components::tooltip(
        response,
        &format!("Stored RGB: {current}; alpha changes preserve this color"),
        None,
    )
}

const TRACKED_HEX_TEMP_IDS: &str = "nf2-tracked-hex-temp-ids";

/// ASCII-safe `#RRGGBB` / `#RGB` parser (`ED-11`).
///
/// Rejects any non-ASCII input up front instead of slicing by byte offsets after checking
/// `h.len() == 6` (which panics on 6-byte multibyte UTF-8 strings such as `"a€bc"`).
pub(crate) fn parse_ascii_hex_rgb(text: &str) -> Option<[u8; 3]> {
    let h = text.trim().trim_start_matches('#');
    if !h.is_ascii() {
        return None;
    }
    let h = match h.len() {
        3 => {
            let bytes = h.as_bytes();
            let mut out = String::with_capacity(6);
            for &b in bytes {
                out.push(char::from(b));
                out.push(char::from(b));
            }
            out
        }
        6 => h.to_owned(),
        _ => return None,
    };
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([b(0)?, b(2)?, b(4)?])
}

pub(crate) fn sanitize_ascii_hex_input(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    text.chars()
        .map(|ch| if ch.is_ascii() { ch } else { '?' })
        .collect()
}

fn sanitize_hex_temp_slot(ctx: &egui::Context, hex_temp_id: egui::Id) {
    ctx.data_mut(|d| {
        if let Some(existing) = d.get_temp::<String>(hex_temp_id)
            && !existing.is_ascii()
        {
            d.insert_temp(hex_temp_id, sanitize_ascii_hex_input(&existing));
        }
        let key = egui::Id::new(TRACKED_HEX_TEMP_IDS);
        let mut tracked = d.get_temp::<Vec<egui::Id>>(key).unwrap_or_default();
        if !tracked.contains(&hex_temp_id) {
            if tracked.len() >= 128 {
                tracked.remove(0);
            }
            tracked.push(hex_temp_id);
            d.insert_temp(key, tracked);
        }
    });
}

fn sanitize_all_tracked_hex_temp_slots(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        let key = egui::Id::new(TRACKED_HEX_TEMP_IDS);
        if let Some(tracked) = d.get_temp::<Vec<egui::Id>>(key) {
            for id in tracked {
                if let Some(existing) = d.get_temp::<String>(id)
                    && !existing.is_ascii()
                {
                    d.insert_temp(id, sanitize_ascii_hex_input(&existing));
                }
            }
        }
    });
}

/// Runs `f` with non-ASCII characters in `Event::Text` and `Event::Paste` temporarily replaced
/// with `'?'` (`ED-11`) so locked `neoflash_ui` hex fields can never accumulate multibyte UTF-8
/// strings, restoring any unconsumed original text events immediately afterward.
pub(crate) fn with_ascii_safe_hex_events<R>(ctx: &egui::Context, f: impl FnOnce() -> R) -> R {
    sanitize_all_tracked_hex_temp_slots(ctx);
    let mut originals: Vec<(bool, String, String)> = Vec::new();
    ctx.input_mut(|input| {
        for event in &mut input.events {
            match event {
                egui::Event::Text(text) if !text.is_ascii() => {
                    let sanitized = sanitize_ascii_hex_input(text);
                    originals.push((false, std::mem::replace(text, sanitized.clone()), sanitized));
                }
                egui::Event::Paste(text) if !text.is_ascii() => {
                    let sanitized = sanitize_ascii_hex_input(text);
                    originals.push((true, std::mem::replace(text, sanitized.clone()), sanitized));
                }
                _ => {}
            }
        }
    });
    let out = f();
    if !originals.is_empty() {
        ctx.input_mut(|input| {
            for (is_paste, orig, sanitized) in originals {
                for event in &mut input.events {
                    match (is_paste, event) {
                        (false, egui::Event::Text(text)) if *text == sanitized => {
                            *text = orig;
                            break;
                        }
                        (true, egui::Event::Paste(text)) if *text == sanitized => {
                            *text = orig;
                            break;
                        }
                        _ => {}
                    }
                }
            }
        });
    }
    sanitize_all_tracked_hex_temp_slots(ctx);
    out
}

/// Safe caller-side wrapper around [`neoflash_ui::components::ColorField::show`] (`ED-11`).
pub(crate) fn show_safe_color_field(
    ui: &mut egui::Ui,
    color: &mut egui::Color32,
    label: &str,
    width: Option<f32>,
) -> neoflash_ui::components::field::ColorFieldResponse {
    let ctx = ui.ctx().clone();
    let predicted_hex_id = ui.next_auto_id().with("hex");
    sanitize_hex_temp_slot(&ctx, predicted_hex_id);
    let resp = with_ascii_safe_hex_events(&ctx, || {
        let mut field = neoflash_ui::components::ColorField::new(color, label);
        if let Some(w) = width {
            field = field.width(w);
        }
        field.show(ui)
    });
    sanitize_hex_temp_slot(&ctx, resp.response.id.with("hex"));
    resp
}

/// Safe caller-side wrapper around [`neoflash_ui::components::SwatchesPopover::show`] (`ED-11`).
pub(crate) fn show_safe_swatches_popover(
    ui: &mut egui::Ui,
    popover: neoflash_ui::components::SwatchesPopover<'_>,
) -> neoflash_ui::components::SwatchesResponse {
    let ctx = ui.ctx().clone();
    with_ascii_safe_hex_events(&ctx, || popover.show(ui))
}

/// Safe caller-side wrapper around [`neoflash_ui::components::ViewSettings::popover`] (`ED-11`).
pub(crate) fn show_safe_view_settings_popover(
    ctx: &egui::Context,
    view_settings: neoflash_ui::components::ViewSettings<'_>,
    id: egui::Id,
    button: egui::Rect,
    bounds: egui::Rect,
) -> neoflash_ui::components::ViewSettingsResponse {
    with_ascii_safe_hex_events(ctx, || view_settings.popover(ctx, id, button, bounds))
}

/// Stable caller-side wrapper around [`neoflash_ui::components::GradientBar`] (`ED-13`, `ED-14`).
///
/// - `ED-14`: Rejects bar click insertions once `prev_stops.len() >= max_stops`, preserving the
///   existing stops (including the `1.0` endpoint) and selection instead of truncating the tail.
/// - `ED-13`: Tracks the active dragged stop across sort-order crossovers and updates egui's
///   `dragged_id` to `resp.id.with(("stop", new_idx))` so a single pointer drag never switches to
///   its neighbor mid-gesture.
pub(crate) fn show_stable_gradient_bar(
    ui: &mut egui::Ui,
    stops: &mut Vec<(f32, egui::Color32)>,
    selected: &mut usize,
    width: f32,
    max_stops: Option<usize>,
) -> Response {
    let prev_stops = stops.clone();
    let prev_selected = *selected;
    let predicted_id = ui.next_auto_id();
    let dragged_before =
        (0..prev_stops.len()).find(|&i| ui.ctx().is_being_dragged(predicted_id.with(("stop", i))));
    let mut resp = ui.add(neoflash_ui::components::GradientBar {
        stops,
        selected,
        width,
    });
    if let Some(limit) = max_stops
        && prev_stops.len() >= limit
        && stops.len() > prev_stops.len()
    {
        *stops = prev_stops;
        *selected = prev_selected.min(stops.len().saturating_sub(1));
        resp.flags.remove(egui::response::Flags::CHANGED);
        return resp;
    }
    let dragged_after =
        (0..prev_stops.len()).find(|&i| ui.ctx().is_being_dragged(resp.id.with(("stop", i))));
    if stops.len() == prev_stops.len()
        && let Some(old_idx) = dragged_after.or(dragged_before)
        && ui.ctx().dragged_id() == Some(resp.id.with(("stop", old_idx)))
    {
        let mut matched = vec![false; stops.len()];
        for (j, &(t, col)) in prev_stops.iter().enumerate() {
            if j == old_idx {
                continue;
            }
            if let Some(pos) = stops.iter().enumerate().position(|(k, &(st, scol))| {
                !matched[k] && st.to_bits() == t.to_bits() && scol == col
            }) {
                matched[pos] = true;
            }
        }
        if let Some(new_idx) = matched.iter().position(|&m| !m) {
            *selected = new_idx;
            if new_idx != old_idx {
                ui.ctx().set_dragged_id(resp.id.with(("stop", new_idx)));
            }
        }
    }
    resp
}

impl Editor {
    fn property_context(&self) -> egui::Id {
        egui::Id::new((
            &self.clipboard.session,
            self.symbol_id(),
            self.frame,
            self.layer,
            self.selected_frame_range()
                .and_then(|_| self.frame_range())
                .map(|range| (range.layers, range.start, range.end)),
            self.selection
                .targets
                .iter()
                .map(|target| (&target.layer, &target.element))
                .collect::<Vec<_>>(),
        ))
    }
    pub(crate) fn finish_property_edit(&mut self) {
        if self.property_edit.take().is_some() {
            self.commit_history();
        }
    }
    pub(crate) fn begin_property_edit(&mut self, scope: egui::Id, control: egui::Id) {
        let context = self.property_context();
        if self.property_edit.as_ref().is_some_and(|edit| {
            edit.scope == scope && edit.control == control && edit.context == context
        }) {
            return;
        }
        self.finish_edits();
        self.playing = false;
        self.accumulator = 0.;
        self.history.begin(&self.project);
        self.property_edit = Some(PropertyEdit {
            scope,
            control,
            context,
            used_color: None,
        });
    }
    pub(crate) fn property_edit_scope(&mut self, _scope: egui::Id) {
        let context = self.property_context();
        if self
            .property_edit
            .as_ref()
            .is_some_and(|edit| edit.context != context)
        {
            self.finish_property_edit();
        }
    }
    pub(crate) fn end_property_interaction(&mut self, ctx: &egui::Context) {
        let pointer_down = ctx.input(|input| input.pointer.any_down());
        let popup_open = egui::Popup::is_any_open(ctx);
        let focused_now = ctx.memory(|m| m.focused());
        let control_still_focused = self.property_edit.as_ref().is_some_and(|edit| {
            ctx.wants_keyboard_input()
                && focused_now.is_some_and(|f| f == edit.control || f == edit.control.with("edit"))
        });
        if !pointer_down && !popup_open && !control_still_focused {
            self.finish_property_edit();
        }
    }
}
