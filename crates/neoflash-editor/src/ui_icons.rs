//! Editor tool icon roles mapped onto NF2 SVG icons (`neoflash_ui::icons`) and the shared NF2 menu
//! rows. Buttons use `neoflash_ui::components::IconButton` directly.
use crate::theme::{DesignUi as _, ScrollTheme as _};
use eframe::egui::{self, Painter, Pos2, Rect, Response, Sense, Stroke, Vec2};

#[allow(dead_code)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Icon {
    Select,
    Subselect,
    Transform,
    Pen,
    Pencil,
    Line,
    Brush,
    Bucket,
    Ink,
    Eyedropper,
    Eraser,
    Lasso,
    Hand,
    Gradient,
    Rectangle,
    Ellipse,
    PolyStar,
    Text,
    Bone,
    Bind,
    Puppet,
    Deco,
    SprayBrush,
    Translate3D,
    Rotate3D,
    Razor,
    ZoomIn,
    ZoomOut,
    Fit,
    ChevronRight,
}

impl Icon {
    /// Keep the tool identity on both tool grids, including the plain Zoom glass.
    pub(crate) fn tool_glyph(self) -> neoflash_ui::Icon {
        self.nf2(true).at(neoflash_ui::metrics::icon_tool())
    }
    /// NF2 icon for this role. `tool` picks the 20 px tool glyph where one exists.
    pub(crate) fn nf2(self, tool: bool) -> neoflash_ui::Icon {
        use neoflash_ui::icons::{i16, i20};
        let pick =
            |small: neoflash_ui::Icon, large: neoflash_ui::Icon| if tool { large } else { small };
        match self {
            Self::Select => pick(i16::SELECT, i20::TOOL_SELECT),
            Self::Subselect => pick(i16::SUBSELECT, i20::TOOL_SUBSELECT),
            Self::Transform => pick(i16::TRANSFORM, i20::TOOL_TRANSFORM),
            Self::Pen => pick(i16::PEN, i20::TOOL_PEN),
            Self::Pencil => pick(i16::PENCIL, i20::TOOL_PENCIL),
            Self::Line => pick(i16::LINE, i20::TOOL_LINE),
            Self::Brush => pick(i16::BRUSH, i20::TOOL_BRUSH),
            Self::Bucket => pick(i16::BUCKET, i20::TOOL_BUCKET),
            Self::Ink => pick(i16::TOOL_INK, i20::TOOL_INK),
            Self::Eyedropper => pick(i16::EYEDROPPER, i20::TOOL_EYEDROPPER),
            Self::Eraser => pick(i16::ERASER, i20::TOOL_ERASER),
            Self::Lasso => pick(i16::LASSO, i20::TOOL_LASSO),
            Self::Hand => pick(i16::HAND, i20::TOOL_HAND),
            Self::Gradient => pick(i16::GRADIENT_TRANSFORM, i20::GRADIENT_TRANSFORM),
            Self::Rectangle => pick(i16::RECT, i20::TOOL_RECT),
            Self::Ellipse => pick(i16::OVAL, i20::TOOL_OVAL),
            Self::PolyStar => pick(i16::TOOL_POLYSTAR, i20::TOOL_POLYSTAR),
            Self::Text => pick(i16::TEXT, i20::TOOL_TEXT),
            Self::Bone => pick(i16::TOOL_BONE, i20::TOOL_BONE),
            Self::Bind => pick(i16::TOOL_BIND, i20::TOOL_BIND),
            Self::Puppet => pick(i16::TOOL_PUPPET, i20::TOOL_PUPPET),
            Self::Deco => pick(i16::TOOL_DECO, i20::TOOL_DECO),
            Self::SprayBrush => pick(i16::TOOL_SPRAY, i20::TOOL_SPRAY),
            Self::Translate3D => pick(i16::TOOL_3D_TRANSLATE, i20::TOOL_3D_TRANSLATE),
            Self::Rotate3D => pick(i16::TOOL_3D_ROTATE, i20::TOOL_3D_ROTATE),
            Self::Razor => pick(i16::TOOL_RAZOR, i20::TOOL_RAZOR),
            Self::ZoomIn => pick(i16::ZOOMIN, i20::TOOL_ZOOM),
            Self::ZoomOut => pick(i16::ZOOMOUT, i20::ZOOMOUT),
            Self::Fit => pick(i16::FIT, i20::FIT),
            Self::ChevronRight => pick(i16::CHEVRIGHT, i20::CHEVRIGHT),
        }
    }
}

/// Paint an NF2 icon centred in `rect`, tinted with `stroke.color`. Use the density's
/// tool grid if it fits, then the command masters (16 or 12 px), scaling
/// only below 12.
pub(crate) fn paint_icon(p: &Painter, rect: Rect, icon: Icon, stroke: Stroke) {
    let size = rect.width().min(rect.height());
    if !size.is_finite() || size <= 0. {
        return;
    }
    let nf = if size >= neoflash_ui::metrics::icon_tool() {
        icon.tool_glyph()
    } else {
        icon.nf2(false)
    };
    let side = [nf.side(), 16.0, 12.0]
        .into_iter()
        .find(|&s| s <= size)
        .unwrap_or(size);
    neoflash_ui::icons::paint_sized(p, p.ctx(), rect, nf, side, stroke.color);
}

pub(crate) fn menu_style(style: &mut egui::Style) {
    egui::containers::menu::menu_style(style);
    neoflash_ui::components::menu::menu_style(style);
}

/// Size from actual labels/shortcuts, with the design-system compact bounds.
pub(crate) fn menu_width(ui: &egui::Ui, label: &str, shortcut: &str) -> f32 {
    let font = egui::TextStyle::Button.resolve(ui.style());
    let width = |text: &str| {
        ui.painter()
            .layout_no_wrap(text.to_owned(), font.clone(), ui.visuals().text_color())
            .size()
            .x
    };
    // Long measured labels use the documented wider variant, bounded by screen.
    (width(label) + width(shortcut) + 80.)
        .max(220.)
        .min((ui.ctx().content_rect().width() - 16.).max(80.))
}

pub(crate) fn menu_contents<R>(
    ui: &mut egui::Ui,
    width: f32,
    content: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    menu_style(ui.style_mut());
    ui.set_width(
        width
            .max(220.)
            .min((ui.ctx().content_rect().width() - 16.).max(80.)),
    );
    // egui gives a popup the height it remembered (400 pt on first open, or the height of a shorter
    // menu that shared the popup, e.g. another tab's menu in the same dock group). A scroll area
    // never grows past that, so long menus stayed clipped; allow up to the screen height instead.
    let max_height = (ui.ctx().content_rect().height() - 16.).max(80.);
    ui.set_max_height(max_height);
    egui::ScrollArea::vertical()
        .id_salt("menu-commands")
        .max_height(max_height)
        .auto_shrink([false, true])
        .themed()
        .show(ui, content)
        .inner
}

pub(crate) fn menu_item(ui: &mut egui::Ui, label: &str, shortcut: &str) -> Response {
    menu_item_enabled(ui, true, label, shortcut)
}

/// All menu rows share check/icon, label, shortcut and chevron columns.
/// Explicit painting avoids centering a narrow Checkbox inside a full-width row.
fn menu_row(
    ui: &mut egui::Ui,
    label: &str,
    shortcut: &str,
    checked: Option<bool>,
    submenu: bool,
) -> Response {
    // NF2/Menu Item: density row, check column, label, shortcut right-aligned, ▸ for submenus.
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(1.), crate::theme::row_h()),
        Sense::click(),
    );
    let p = neoflash_ui::palette(ui.ctx());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        if enabled && (response.hovered() || response.is_pointer_button_down_on()) {
            ui.painter()
                .rect_filled(rect, neoflash_ui::tokens::radius::md(), p.bg_hover);
        }
        let text_color = if enabled {
            p.text_primary
        } else {
            p.text_disabled
        };
        let font = egui::TextStyle::Button.resolve(ui.style());
        let small = egui::TextStyle::Small.resolve(ui.style());
        let shortcut_galley = ui.painter().layout_no_wrap(
            shortcut.to_owned(),
            small,
            if enabled {
                p.text_tertiary
            } else {
                p.text_disabled
            },
        );
        let shortcut_right = rect.right() - if submenu { 28. } else { 8. };
        let label_right = if shortcut.is_empty() {
            shortcut_right
        } else {
            shortcut_right - shortcut_galley.size().x - 24.
        };
        let label_rect = Rect::from_min_max(
            Pos2::new(rect.left() + 28., rect.top()),
            Pos2::new(label_right.max(rect.left() + 28.), rect.bottom()),
        );
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(label_rect))
            .text(
                Pos2::new(label_rect.left(), rect.center().y),
                egui::Align2::LEFT_CENTER,
                label,
                font,
                text_color,
            );
        ui.painter().galley(
            Pos2::new(
                shortcut_right - shortcut_galley.size().x,
                rect.center().y - shortcut_galley.size().y / 2.,
            ),
            shortcut_galley,
            p.text_tertiary,
        );
        if checked == Some(true) {
            let check = Rect::from_center_size(
                Pos2::new(rect.left() + 14., rect.center().y),
                Vec2::splat(16.),
            );
            neoflash_ui::icons::paint(
                ui.painter(),
                ui.ctx(),
                check,
                neoflash_ui::icons::i16::CHECK,
                if enabled {
                    p.accent_default
                } else {
                    p.text_disabled
                },
            );
        }
        if submenu {
            paint_icon(
                ui.painter(),
                Rect::from_center_size(rect.right_center() - egui::vec2(16., 0.), Vec2::splat(16.)),
                Icon::ChevronRight,
                Stroke::new(1.5_f32, p.text_secondary),
            );
        }
        if neoflash_ui::theme::keyboard_focus(ui, &response) {
            neoflash_ui::theme::focus_ring(ui, rect.shrink(2.), neoflash_ui::tokens::radius::md());
        }
    }
    let accessible = if shortcut.is_empty() {
        label.to_owned()
    } else {
        format!("{label} ({shortcut})")
    };
    response.widget_info(|| match checked {
        Some(selected) => egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            selected,
            &accessible,
        ),
        None => egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &accessible),
    });
    neoflash_ui::components::tooltip(response, label, (!shortcut.is_empty()).then_some(shortcut))
}

pub(crate) fn menu_item_enabled(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    shortcut: &str,
) -> Response {
    ui.add_enabled_ui_semantic(enabled, |ui| menu_row(ui, label, shortcut, None, false))
        .inner
}

pub(crate) fn menu_check_enabled(
    ui: &mut egui::Ui,
    enabled: bool,
    label: &str,
    shortcut: &str,
    checked: bool,
) -> Response {
    ui.add_enabled_ui_semantic(enabled, |ui| {
        menu_row(ui, label, shortcut, Some(checked), false)
    })
    .inner
}

pub(crate) fn menu_toggle(
    ui: &mut egui::Ui,
    value: &mut bool,
    label: &str,
    shortcut: &str,
) -> Response {
    let mut response = menu_row(ui, label, shortcut, Some(*value), false);
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::WidgetType::Checkbox,
            ui.is_enabled(),
            *value,
            if shortcut.is_empty() {
                label.to_owned()
            } else {
                format!("{label} ({shortcut})")
            },
        )
    });
    response
}

pub(crate) fn menu_popup<R>(
    ui: &mut egui::Ui,
    label: &str,
    widest_label: &str,
    widest_shortcut: &str,
    content: impl FnOnce(&mut egui::Ui) -> R,
) {
    let contents = |ui: &mut egui::Ui| {
        let width = menu_width(ui, widest_label, widest_shortcut);
        menu_contents(ui, width, content)
    };
    if egui::containers::menu::is_in_menu(ui) {
        menu_submenu(ui, label, contents);
    } else {
        ui.menu_button(label, contents);
    }
}

pub(crate) fn menu_submenu<R>(
    ui: &mut egui::Ui,
    label: &str,
    content: impl FnOnce(&mut egui::Ui) -> R,
) {
    let response = menu_row(ui, label, "", None, true);
    egui::containers::menu::SubMenu::new().show(ui, &response, content);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TransformModifierIcon {
    RotateAndSkew,
    Scale,
    Distort,
    Envelope,
}

/// Paints one of the four Classic Flash Free Transform sub-mode modifier icons (`Rotate and Skew`,
/// `Scale`, `Distort`, `Envelope`) centred inside `rect` on a 16×16 logical grid, drawn at the
/// tool glyph size of the current density (`icon_tool()`).
pub(crate) fn paint_transform_modifier_icon(
    p: &Painter,
    rect: Rect,
    icon: TransformModifierIcon,
    color: egui::Color32,
) {
    let size = rect
        .width()
        .min(rect.height())
        .min(neoflash_ui::metrics::icon_tool());
    if !size.is_finite() || size <= 0.0 {
        return;
    }
    let box_rect = Rect::from_center_size(rect.center(), Vec2::splat(size));
    let pt = |x: f32, y: f32| -> Pos2 {
        Pos2::new(
            box_rect.left() + (x / 16.0) * box_rect.width(),
            box_rect.top() + (y / 16.0) * box_rect.height(),
        )
    };
    let scale = size / 16.0;
    let stroke = Stroke::new(1.25 * scale, color);
    let thin = Stroke::new(scale, color);
    match icon {
        TransformModifierIcon::RotateAndSkew => {
            // Top horizontal right-pointing arrow (`→`) + sheared parallelogram below it.
            p.line_segment([pt(3.0, 3.0), pt(12.5, 3.0)], stroke);
            p.line_segment([pt(10.0, 1.2), pt(12.8, 3.0)], stroke);
            p.line_segment([pt(10.0, 4.8), pt(12.8, 3.0)], stroke);
            let poly = [pt(4.5, 6.5), pt(13.5, 6.5), pt(11.5, 14.0), pt(2.5, 14.0)];
            for i in 0..4 {
                p.line_segment([poly[i], poly[(i + 1) % 4]], stroke);
            }
        }
        TransformModifierIcon::Scale => {
            // Outer frame + inset bottom-right corner box + diagonal scale arrow (`↖`).
            let outer = Rect::from_min_max(pt(2.0, 2.0), pt(14.0, 14.0));
            p.rect_stroke(outer, 0.0, stroke, egui::StrokeKind::Inside);
            let inner = Rect::from_min_max(pt(8.5, 8.5), pt(14.0, 14.0));
            p.rect_stroke(inner, 0.0, thin, egui::StrokeKind::Inside);
            p.line_segment([pt(8.5, 8.5), pt(4.2, 4.2)], stroke);
            p.line_segment([pt(4.2, 4.2), pt(7.2, 4.2)], stroke);
            p.line_segment([pt(4.2, 4.2), pt(4.2, 7.2)], stroke);
        }
        TransformModifierIcon::Distort => {
            // Perspective-tapered trapezoid (narrower left edge, taller right edge) + corner handles.
            let quad = [pt(3.0, 5.5), pt(13.0, 2.5), pt(13.0, 13.5), pt(3.0, 11.5)];
            for i in 0..4 {
                p.line_segment([quad[i], quad[(i + 1) % 4]], stroke);
                p.rect_filled(
                    Rect::from_center_size(quad[i], Vec2::splat(2.2 * scale)),
                    0.0,
                    color,
                );
            }
        }
        TransformModifierIcon::Envelope => {
            // Outer bounding guide with 8 handle dots + pinched curved envelope contour inside.
            let outer = Rect::from_min_max(pt(2.2, 2.2), pt(13.8, 13.8));
            p.rect_stroke(outer, 0.0, thin, egui::StrokeKind::Inside);
            for (hx, hy) in [
                (2.2, 2.2),
                (8.0, 2.2),
                (13.8, 2.2),
                (13.8, 8.0),
                (13.8, 13.8),
                (8.0, 13.8),
                (2.2, 13.8),
                (2.2, 8.0),
            ] {
                p.rect_filled(
                    Rect::from_center_size(pt(hx, hy), Vec2::splat(2.0 * scale)),
                    0.0,
                    color,
                );
            }
            // Pinched bezier-like inner shape
            let curve = [
                pt(3.5, 4.2),
                pt(8.0, 6.2),
                pt(12.5, 4.2),
                pt(10.8, 8.0),
                pt(12.5, 11.8),
                pt(8.0, 9.8),
                pt(3.5, 11.8),
                pt(5.2, 8.0),
            ];
            for i in 0..curve.len() {
                p.line_segment([curve[i], curve[(i + 1) % curve.len()]], stroke);
            }
        }
    }
}

pub(crate) fn transform_modifier_button(
    ui: &mut egui::Ui,
    icon: TransformModifierIcon,
    selected: bool,
    enabled: bool,
    label: &str,
) -> Response {
    ui.add_enabled_ui_semantic(enabled, |ui| {
        let p = neoflash_ui::palette(ui.ctx());
        let side = neoflash_ui::metrics::tool_button();
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
        let s = neoflash_ui::components::State::of(ui, &response);
        let (bg, fg) = match (selected, s.enabled, s.hovered) {
            (_, false, _) => (egui::Color32::TRANSPARENT, p.text_disabled),
            (true, _, _) => (p.accent_subtle, p.accent_default),
            (false, _, true) => (p.bg_hover, p.text_primary),
            (false, _, false) => (egui::Color32::TRANSPARENT, p.text_secondary),
        };
        let r = neoflash_ui::tokens::radius::md();
        if ui.is_rect_visible(rect) {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(r as u8), bg);
            paint_transform_modifier_icon(ui.painter(), rect, icon, fg);
            if s.focused {
                neoflash_ui::theme::focus_ring(ui, rect, r);
            }
        }
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Button, s.enabled, label);
            info.selected = Some(selected);
            info
        });
        neoflash_ui::components::tooltip(response, label, None)
    })
    .inner
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ToolModifierGlyph {
    ObjectDrawing,
    GapSize(crate::authoring_tools::GapCloseMode),
    BrushMode(neoflash_core::BrushPaintMode),
    BrushSize(f32),
    BrushShape(neoflash_ui::components::BrushShapeKind),
    EraserMode(crate::authoring_tools::EraserMode),
    Faucet,
    EraserSize(f32, crate::authoring_tools::EraserShape),
    TouchSelects,
    SliceMergeFills,
    LassoPolygon,
    MagicWand,
    MagicWandSettings,
}

impl ToolModifierGlyph {
    /// Keep a stable shape for the command even when two current values look identical
    /// (e.g. a 26 px brush and a round nib). Each brush paint mode has its own drawing.
    pub(crate) fn master(self) -> neoflash_ui::Icon {
        use neoflash_core::BrushPaintMode as Paint;
        use neoflash_ui::icons::i16;
        match self {
            Self::ObjectDrawing => i16::MOD_OBJECT_DRAWING,
            Self::GapSize(_) => i16::MOD_GAP_SIZE,
            Self::BrushMode(mode) => match mode {
                Paint::PaintNormal => i16::MOD_BRUSH_NORMAL,
                Paint::PaintFills => i16::MOD_BRUSH_PAINT_FILLS,
                Paint::PaintBehind => i16::MOD_BRUSH_PAINT_BEHIND,
                Paint::PaintSelection => i16::MOD_BRUSH_PAINT_SELECTION,
                Paint::PaintInside => i16::MOD_BRUSH_PAINT_INSIDE,
            },
            Self::BrushSize(_) => i16::MOD_BRUSH_SIZE,
            Self::BrushShape(_) => i16::MOD_BRUSH_SHAPE,
            Self::EraserMode(_) => i16::MOD_ERASER_MODE,
            Self::Faucet => i16::MOD_FAUCET,
            Self::EraserSize(_, _) => i16::MOD_ERASER_SIZE,
            Self::TouchSelects => i16::MOD_TOUCH_SELECTS,
            Self::SliceMergeFills => i16::MOD_SLICE_MERGE_FILLS,
            Self::LassoPolygon => i16::MOD_LASSO_POLYGON,
            Self::MagicWand => i16::MOD_MAGIC_WAND,
            Self::MagicWandSettings => i16::MOD_SETTINGS,
        }
    }

    /// The flyout's current value also appears in the tooltip and the accessibility tree.
    fn menu_value(self) -> Option<String> {
        match self {
            Self::GapSize(mode) => Some(mode.label().to_owned()),
            Self::BrushMode(mode) => Some(mode.label().to_owned()),
            Self::BrushSize(px) => Some(format!("{px} px")),
            Self::BrushShape(shape) => Some(shape.label().to_owned()),
            Self::EraserMode(mode) => Some(mode.label().to_owned()),
            Self::EraserSize(px, shape) => {
                Some(format!("{px} px · {}", shape.brush_shape().label()))
            }
            _ => None,
        }
    }
}

pub(crate) fn tool_modifier_button(
    ui: &mut egui::Ui,
    glyph: ToolModifierGlyph,
    selected: bool,
    enabled: bool,
    label: &str,
) -> Response {
    let value = glyph.menu_value();
    let tooltip = value.as_ref().map(|value| format!("{label} · {value}"));
    let icon = glyph.master().at(neoflash_ui::metrics::icon_tool());
    let button =
        neoflash_ui::components::ToolButton::new(icon, tooltip.as_deref().unwrap_or(label))
            .selected(selected)
            .flyout(value.is_some());
    let response = ui.add_enabled_semantic(enabled, button);
    if let Some(value) = value {
        ui.ctx().accesskit_node_builder(response.id, |node| {
            node.set_label(label);
            node.set_value(value);
        });
    }
    response
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TextPropertyGlyph {
    OrientationHorizontal,
    OrientationVerticalLtr,
    OrientationVerticalRtl,
    Underline,
    Strikethrough,
    Superscript,
    Subscript,
    AlignLeft,
    AlignCenter,
    AlignRight,
    JustifyLastLeft,
    JustifyAll,
    BulletList,
    DirectionLtr,
    DirectionRtl,
    VerticalAlignTop,
    VerticalAlignCenter,
    VerticalAlignBottom,
    VerticalAlignJustify,
    ColumnsCount,
    ColumnGutter,
    BorderStroke,
    BackgroundFill,
}

impl TextPropertyGlyph {
    fn master(self) -> neoflash_ui::Icon {
        use neoflash_ui::icons::i16;
        match self {
            Self::OrientationHorizontal => i16::TEXT_ORIENTATION_HORIZONTAL,
            Self::OrientationVerticalLtr => i16::TEXT_ORIENTATION_VERTICAL_LTR,
            Self::OrientationVerticalRtl => i16::TEXT_ORIENTATION_VERTICAL_RTL,
            Self::Underline => i16::TEXT_UNDERLINE,
            Self::Strikethrough => i16::TEXT_STRIKETHROUGH,
            Self::Superscript => i16::SUPERSCRIPT,
            Self::Subscript => i16::SUBSCRIPT,
            Self::AlignLeft => i16::TALIGN_LEFT,
            Self::AlignCenter => i16::TALIGN_CENTER,
            Self::AlignRight => i16::TALIGN_RIGHT,
            Self::JustifyLastLeft => i16::TALIGN_JUSTIFY,
            Self::JustifyAll => i16::TALIGN_JUSTIFY_ALL,
            Self::BulletList => i16::TEXT_BULLETS,
            Self::DirectionLtr => i16::TEXT_DIRECTION_LTR,
            Self::DirectionRtl => i16::TEXT_DIRECTION_RTL,
            Self::VerticalAlignTop => i16::TEXT_VALIGN_TOP,
            Self::VerticalAlignCenter => i16::TEXT_VALIGN_CENTER,
            Self::VerticalAlignBottom => i16::TEXT_VALIGN_BOTTOM,
            Self::VerticalAlignJustify => i16::TEXT_VALIGN_JUSTIFY,
            Self::ColumnsCount => i16::TEXT_COLUMNS,
            Self::ColumnGutter => i16::TEXT_GUTTER,
            Self::BorderStroke => i16::TEXT_BORDER,
            Self::BackgroundFill => i16::TEXT_BACKGROUND,
        }
    }
}

pub(crate) fn paint_text_property_glyph(
    p: &Painter,
    rect: Rect,
    glyph: TextPropertyGlyph,
    color: egui::Color32,
) {
    let available = rect.width().min(rect.height());
    if !available.is_finite() || available <= 0.0 {
        return;
    }
    let icon = glyph.master();
    let side = if available >= icon.side() {
        icon.side()
    } else {
        available.min(12.0)
    };
    neoflash_ui::icons::paint_sized(p, p.ctx(), rect, icon, side, color);
}

pub(crate) fn text_property_icon_button(
    ui: &mut egui::Ui,
    glyph: TextPropertyGlyph,
    selected: bool,
    enabled: bool,
    label: &str,
) -> Response {
    ui.add_enabled_ui_semantic(enabled, |ui| {
        let p = neoflash_ui::palette(ui.ctx());
        let side = crate::theme::control_h().min(22.0);
        let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
        let s = neoflash_ui::components::State::of(ui, &response);
        let (bg, fg, border) = match (selected, s.enabled, s.hovered) {
            (_, false, _) => (
                egui::Color32::TRANSPARENT,
                p.text_disabled,
                egui::Color32::TRANSPARENT,
            ),
            (true, _, _) => (p.accent_subtle, p.accent_default, p.accent_default),
            (false, _, true) => (p.bg_hover, p.text_primary, p.border_default),
            (false, _, false) => (p.bg_panel, p.text_secondary, p.border_subtle),
        };
        let r = neoflash_ui::tokens::radius::sm();
        if ui.is_rect_visible(rect) {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(r as u8), bg);
            if border != egui::Color32::TRANSPARENT {
                ui.painter().rect_stroke(
                    rect,
                    egui::CornerRadius::same(r as u8),
                    Stroke::new(1.0_f32, border),
                    egui::StrokeKind::Inside,
                );
            }
            paint_text_property_glyph(ui.painter(), rect.shrink(2.0), glyph, fg);
            if s.focused {
                neoflash_ui::theme::focus_ring(ui, rect, r);
            }
        }
        response.widget_info(|| {
            let mut info = egui::WidgetInfo::labeled(egui::WidgetType::Button, s.enabled, label);
            info.selected = Some(selected);
            info
        });
        neoflash_ui::components::tooltip(response, label, None)
    })
    .inner
}

/// Show an `NF2/Tooltip` on `response` whether enabled (`nf::tooltip`) or disabled
/// (`contains_pointer()`, using `disabled_reason` in sentence case without appending `"Not available yet"`).
pub(crate) fn hover_tooltip(
    response: Response,
    label: &str,
    shortcut: Option<&str>,
    disabled_reason: Option<&str>,
) -> Response {
    if response.enabled() {
        return neoflash_ui::components::tooltip(response, label, shortcut);
    }
    let Some(reason) = disabled_reason.filter(|s| !s.is_empty()) else {
        return response;
    };
    let ctx = response.ctx.clone();
    if !response.contains_pointer() || ctx.input(|i| i.pointer.any_down()) {
        return response;
    }
    let delay = ctx.style().interaction.tooltip_delay as f64;
    let still = ctx.input(|i| i.pointer.time_since_last_movement()) as f64;
    if still < delay {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(delay - still + 0.01));
        return response;
    }
    neoflash_ui::components::paint_tooltip_bubble(&ctx, response.rect, reason, None);
    response
}

pub(crate) fn text_property_badge(ui: &mut egui::Ui, glyph: TextPropertyGlyph, tooltip_text: &str) {
    let p = neoflash_ui::palette(ui.ctx());
    let (rect, response) =
        ui.allocate_exact_size(Vec2::splat(neoflash_ui::metrics::ICON_UI), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint_text_property_glyph(ui.painter(), rect, glyph, p.text_secondary);
    }
    let _ = neoflash_ui::components::tooltip(response, tooltip_text, None);
}

/// Flash CS5 optional color swatch: shows the classic diagonal red slash when `enabled_flag` is
/// `false` (clicking enables it), or shows the NF2 color swatch + a small clear-to-none slash
/// toggle when `enabled_flag` is `true`.
pub(crate) fn text_optional_color_swatch(
    ui: &mut egui::Ui,
    id_salt: &str,
    enabled_flag: &mut bool,
    rgb: &mut u32,
    label: &str,
) -> bool {
    let mut changed = false;
    let p = neoflash_ui::palette(ui.ctx());
    let danger = crate::theme::UiPalette::current(ui.ctx()).error_text;
    if !*enabled_flag {
        let size = Vec2::new(26.0, (crate::theme::control_h() - 4.0).max(16.0));
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        if ui.is_rect_visible(rect) {
            let r = neoflash_ui::tokens::radius::sm();
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(r as u8), p.bg_panel);
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(r as u8),
                Stroke::new(
                    1.0_f32,
                    if response.hovered() {
                        p.text_secondary
                    } else {
                        p.border_default
                    },
                ),
                egui::StrokeKind::Inside,
            );
            let inner = rect.shrink(2.0);
            ui.painter().line_segment(
                [
                    Pos2::new(inner.left(), inner.bottom()),
                    Pos2::new(inner.right(), inner.top()),
                ],
                Stroke::new(1.5_f32, danger),
            );
        }
        response.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), label)
        });
        let response = neoflash_ui::components::tooltip(response, label, None);
        if response.clicked() {
            *enabled_flag = true;
            changed = true;
        }
    } else {
        let mut rgba = [
            ((*rgb >> 16) & 0xff) as u8,
            ((*rgb >> 8) & 0xff) as u8,
            (*rgb & 0xff) as u8,
            255u8,
        ];
        if crate::paint_controls::color_swatch(ui, id_salt, label, &mut rgba).changed() {
            *rgb = ((rgba[0] as u32) << 16) | ((rgba[1] as u32) << 8) | (rgba[2] as u32);
            changed = true;
        }
        let clear_size = Vec2::splat(16.0);
        let (rect, resp) = ui.allocate_exact_size(clear_size, Sense::click());
        if ui.is_rect_visible(rect) {
            let r = neoflash_ui::tokens::radius::sm();
            ui.painter().rect_filled(
                rect,
                egui::CornerRadius::same(r as u8),
                if resp.hovered() {
                    p.bg_hover
                } else {
                    p.bg_panel
                },
            );
            ui.painter().rect_stroke(
                rect,
                egui::CornerRadius::same(r as u8),
                Stroke::new(1.0_f32, p.border_subtle),
                egui::StrokeKind::Inside,
            );
            let inner = rect.shrink(2.5);
            ui.painter().line_segment(
                [
                    Pos2::new(inner.left(), inner.bottom()),
                    Pos2::new(inner.right(), inner.top()),
                ],
                Stroke::new(1.4_f32, danger),
            );
        }
        let clear_label = format!("Disable {label}");
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::WidgetType::Button, ui.is_enabled(), &clear_label)
        });
        if neoflash_ui::components::tooltip(resp, &clear_label, None).clicked() {
            *enabled_flag = false;
            changed = true;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Color32, Shape};
    #[test]
    fn modifier_masters_stay_distinct_at_matching_brush_sizes() {
        use neoflash_ui::{components::BrushShapeKind, icons::i16};
        let shape = ToolModifierGlyph::BrushShape(BrushShapeKind::Round);
        assert_eq!(shape.master(), i16::MOD_BRUSH_SHAPE);
        assert_eq!(shape.menu_value().as_deref(), Some("Round"));
        for px in [12.0, 24.0, 26.0, 48.0, 200.0] {
            let size = ToolModifierGlyph::BrushSize(px);
            assert_eq!(size.master(), i16::MOD_BRUSH_SIZE);
            assert_eq!(size.menu_value(), Some(format!("{px} px")));
            for grid in [16.0, 18.0, 20.0] {
                assert_ne!(size.master().at(grid).svg, shape.master().at(grid).svg);
            }
        }
        let modes: std::collections::HashSet<_> = neoflash_core::BrushPaintMode::ALL
            .into_iter()
            .map(|mode| ToolModifierGlyph::BrushMode(mode).master().name)
            .collect();
        assert_eq!(modes.len(), neoflash_core::BrushPaintMode::ALL.len());
    }

    #[test]
    fn icon_roles_map_to_distinct_nf2_icons_and_paint_inside_their_rect() {
        let icons = [
            Icon::Select,
            Icon::Subselect,
            Icon::Transform,
            Icon::Pen,
            Icon::Pencil,
            Icon::Line,
            Icon::Brush,
            Icon::Bucket,
            Icon::Ink,
            Icon::Eyedropper,
            Icon::Eraser,
            Icon::Lasso,
            Icon::Hand,
            Icon::Gradient,
            Icon::Rectangle,
            Icon::Ellipse,
            Icon::PolyStar,
            Icon::Text,
            Icon::Bone,
            Icon::Bind,
            Icon::Puppet,
            Icon::Deco,
            Icon::SprayBrush,
            Icon::Translate3D,
            Icon::Rotate3D,
            Icon::Razor,
            Icon::ZoomIn,
            Icon::ZoomOut,
            Icon::Fit,
            Icon::ChevronRight,
        ];
        let names: std::collections::HashSet<_> =
            icons.iter().map(|i| i.nf2(false).path()).collect();
        assert_eq!(names.len(), icons.len(), "every role has its own NF2 glyph");
        use neoflash_ui::metrics;
        let saved = metrics::density();
        for density in metrics::Density::ALL {
            metrics::set_density(density);
            for icon in icons {
                let tool = icon.tool_glyph();
                assert_eq!(tool.name, icon.nf2(true).name);
                assert_eq!(tool.side(), density.pick(20., 20., 18.), "{icon:?}");
            }
            assert_eq!(Icon::ZoomIn.tool_glyph().name, "tool-zoom");
        }
        metrics::set_density(saved);
        let ctx = egui::Context::default();
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::splat(24.));
        for icon in icons {
            let output = ctx.run(Default::default(), |ctx| {
                let p = ctx.layer_painter(egui::LayerId::background());
                paint_icon(&p, rect, icon, Stroke::new(1.5_f32, Color32::BLACK));
            });
            assert!(!output.shapes.is_empty(), "{icon:?} paints");
            for shape in &output.shapes {
                assert!(!matches!(shape.shape, Shape::Text(_)));
                assert!(
                    rect.expand(1.)
                        .contains_rect(shape.shape.visual_bounding_rect())
                );
            }
        }
        for modifier in [
            TransformModifierIcon::RotateAndSkew,
            TransformModifierIcon::Scale,
            TransformModifierIcon::Distort,
            TransformModifierIcon::Envelope,
        ] {
            let output = ctx.run(Default::default(), |ctx| {
                let p = ctx.layer_painter(egui::LayerId::background());
                paint_transform_modifier_icon(&p, rect, modifier, Color32::WHITE);
            });
            assert!(!output.shapes.is_empty(), "{modifier:?} paints");
            for shape in &output.shapes {
                assert!(
                    rect.expand(1.)
                        .contains_rect(shape.shape.visual_bounding_rect())
                );
            }
        }
        for glyph in [
            ToolModifierGlyph::ObjectDrawing,
            ToolModifierGlyph::GapSize(crate::authoring_tools::GapCloseMode::None),
            ToolModifierGlyph::GapSize(crate::authoring_tools::GapCloseMode::Medium),
            ToolModifierGlyph::BrushMode(neoflash_core::BrushPaintMode::PaintNormal),
            ToolModifierGlyph::BrushMode(neoflash_core::BrushPaintMode::PaintBehind),
            ToolModifierGlyph::BrushMode(neoflash_core::BrushPaintMode::PaintFills),
            ToolModifierGlyph::BrushMode(neoflash_core::BrushPaintMode::PaintSelection),
            ToolModifierGlyph::BrushMode(neoflash_core::BrushPaintMode::PaintInside),
            ToolModifierGlyph::BrushSize(12.0),
            ToolModifierGlyph::BrushShape(neoflash_ui::components::BrushShapeKind::Round),
            ToolModifierGlyph::BrushShape(neoflash_ui::components::BrushShapeKind::Slash),
            ToolModifierGlyph::EraserMode(crate::authoring_tools::EraserMode::StrokeSegments),
            ToolModifierGlyph::EraserMode(crate::authoring_tools::EraserMode::SelectedFills),
            ToolModifierGlyph::EraserMode(crate::authoring_tools::EraserMode::Inside),
            ToolModifierGlyph::Faucet,
            ToolModifierGlyph::EraserSize(16.0, crate::authoring_tools::EraserShape::Round),
            ToolModifierGlyph::EraserSize(16.0, crate::authoring_tools::EraserShape::Square),
            ToolModifierGlyph::TouchSelects,
            ToolModifierGlyph::SliceMergeFills,
            ToolModifierGlyph::LassoPolygon,
            ToolModifierGlyph::MagicWand,
            ToolModifierGlyph::MagicWandSettings,
        ] {
            for size in [12, 16, 18, 20] {
                assert_eq!(glyph.master().at(size as f32).size, size, "{glyph:?}");
            }
            let mut button = Rect::NOTHING;
            let output = ctx.run(Default::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    button = tool_modifier_button(ui, glyph, false, true, "Modifier").rect;
                });
            });
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|item| matches!(&item.shape, Shape::Mesh(_))
                        && button.contains_rect(item.shape.visual_bounding_rect())),
                "{glyph:?} paints a master"
            );
            assert_eq!(
                output
                    .shapes
                    .iter()
                    .any(|item| matches!(&item.shape, Shape::Path(_))
                        && button.contains_rect(item.shape.visual_bounding_rect())),
                glyph.menu_value().is_some(),
                "{glyph:?} flyout"
            );
        }
        let mut text_icons = std::collections::HashSet::new();
        for text_glyph in [
            TextPropertyGlyph::OrientationHorizontal,
            TextPropertyGlyph::OrientationVerticalLtr,
            TextPropertyGlyph::OrientationVerticalRtl,
            TextPropertyGlyph::Underline,
            TextPropertyGlyph::Strikethrough,
            TextPropertyGlyph::Superscript,
            TextPropertyGlyph::Subscript,
            TextPropertyGlyph::AlignLeft,
            TextPropertyGlyph::AlignCenter,
            TextPropertyGlyph::AlignRight,
            TextPropertyGlyph::JustifyLastLeft,
            TextPropertyGlyph::JustifyAll,
            TextPropertyGlyph::BulletList,
            TextPropertyGlyph::DirectionLtr,
            TextPropertyGlyph::DirectionRtl,
            TextPropertyGlyph::VerticalAlignTop,
            TextPropertyGlyph::VerticalAlignCenter,
            TextPropertyGlyph::VerticalAlignBottom,
            TextPropertyGlyph::VerticalAlignJustify,
            TextPropertyGlyph::ColumnsCount,
            TextPropertyGlyph::ColumnGutter,
            TextPropertyGlyph::BorderStroke,
            TextPropertyGlyph::BackgroundFill,
        ] {
            let output = ctx.run(Default::default(), |ctx| {
                let p = ctx.layer_painter(egui::LayerId::background());
                paint_text_property_glyph(&p, rect, text_glyph, Color32::WHITE);
            });
            assert!(
                text_icons.insert(text_glyph.master().name),
                "{text_glyph:?} needs a distinct master"
            );
            assert_eq!(text_glyph.master().at(12.0).size, 12);
            assert!(
                output
                    .shapes
                    .iter()
                    .any(|item| matches!(&item.shape, Shape::Mesh(_))),
                "{text_glyph:?} paints a master"
            );
            for shape in &output.shapes {
                assert!(
                    rect.expand(1.)
                        .contains_rect(shape.shape.visual_bounding_rect())
                );
            }
        }
        assert_eq!(
            Icon::Gradient.nf2(false),
            neoflash_ui::icons::i16::GRADIENT_TRANSFORM
        );
        assert_eq!(
            Icon::Gradient.nf2(true),
            neoflash_ui::icons::i20::GRADIENT_TRANSFORM
        );
        for icon in [
            Icon::Gradient,
            Icon::Bone,
            Icon::Bind,
            Icon::Puppet,
            Icon::Deco,
            Icon::SprayBrush,
            Icon::Translate3D,
            Icon::Rotate3D,
        ] {
            let master_12 = icon.nf2(true).at(12.0);
            let master_16 = icon.nf2(true).at(16.0);
            let master_20 = icon.nf2(true).at(20.0);
            assert_eq!(master_12.size, 12, "{icon:?} 12px NF2 master");
            assert_eq!(master_16.size, 16, "{icon:?} 16px NF2 master");
            assert_eq!(master_20.size, 20, "{icon:?} 20px NF2 master");
            assert_eq!(icon.nf2(false).size, 16, "{icon:?} 16px command master");
        }
        for mask_icon in [
            neoflash_ui::icons::i16::MASK_GEOMETRY,
            neoflash_ui::icons::i16::MASK_ALPHA,
            neoflash_ui::icons::i16::MASK_LUMA,
            neoflash_ui::icons::i16::MASK_INVERT,
        ] {
            assert_eq!(
                mask_icon.at(12.0).size,
                12,
                "{} 12px NF2 master",
                mask_icon.name
            );
            assert_eq!(
                mask_icon.at(16.0).size,
                16,
                "{} 16px NF2 master",
                mask_icon.name
            );
        }
    }
}
