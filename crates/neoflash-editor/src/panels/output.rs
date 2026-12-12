//! Virtualized Output panel. Cached log expansion and wrapped offsets have O(1) hit checks.
//! Scrolling finds the visible slice by binary search and paints only those rows plus overscan.
use crate::app::Editor;
use crate::output_pipeline::{OutputLocation, OutputPipeline, ParsedOutputSearch};
use crate::theme::{DesignUi as _, ScrollTheme as _};
use eframe::egui::{self, Sense};
use neoflash_ui::components::{self as nf, code::Severity};
use neoflash_ui::icons::i16;
use neoflash_ui::metrics;
use neoflash_ui::tokens::{TextStyle, radius, space};
use std::sync::Arc;

/// Line count above which Output switches to viewport row virtualization (`T-227`).
pub const OUTPUT_VIRTUALIZATION_THRESHOLD: usize = 64;
/// Overscan rows above and below the visible Output viewport.
pub const OUTPUT_OVERSCAN_ROWS: usize = 8;

/// Deterministic virtualization statistics recorded on each Output paint pass (`T-227`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputVirtualStats {
    pub total_lines: usize,
    pub first_row: usize,
    pub last_row: usize,
    pub drawn_rows: usize,
}

/// Pre-expanded logical Output row cached across unchanged frames (`T-310`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedOutputRow {
    pub severity: Severity,
    pub text: String,
    pub location: Option<OutputLocation>,
}

impl CachedOutputRow {
    fn log_line(&self) -> nf::LogLine<'_> {
        nf::LogLine {
            severity: self.severity,
            time: "",
            text: &self.text,
        }
    }
}

#[derive(Default)]
struct CachedOutputLines {
    pipeline_instance_id: u64,
    document_id: String,
    pipeline_revision: u64,
    filter_key: String,
    build_generation: u64,
    rows: Vec<CachedOutputRow>,
    visible_lines: Vec<String>,
    layout: egui::mutex::Mutex<Option<Arc<OutputLayout>>>,
}

struct OutputLayout {
    width: f32,
    density: metrics::Density,
    pixels_per_point: f32,
    /// Boundary before each logical row, plus the total height as a sentinel.
    offsets: Vec<f32>,
}

impl CachedOutputLines {
    /// A new pipeline revision or filter creates a new set of rows. Resizing only invalidates
    /// the geometry. Keep a single set of offsets so dragging a splitter cannot grow the cache.
    fn layout(&self, ui: &egui::Ui) -> Arc<OutputLayout> {
        let width = ui.available_width();
        let density = metrics::density();
        let pixels_per_point = ui.pixels_per_point();
        if let Some(layout) = self.layout.lock().as_ref()
            && layout.width == width
            && layout.density == density
            && layout.pixels_per_point == pixels_per_point
        {
            return Arc::clone(layout);
        }
        let mut offsets = Vec::with_capacity(self.rows.len() + 1);
        let mut height = 0.0;
        offsets.push(height);
        for row in &self.rows {
            height += row.log_line().height(ui);
            offsets.push(height);
        }
        let layout = Arc::new(OutputLayout {
            width,
            density,
            pixels_per_point,
            offsets,
        });
        if self.layout.lock().replace(Arc::clone(&layout)).is_some() {
            // egui resolves stick_to_bottom after painting. Show the adjusted viewport even
            // when the last splitter movement is the final input event.
            ui.ctx().request_repaint();
        }
        layout
    }
}

/// Drop the cached expanded Output row vector for `session` when `Output` is cleared.
pub(crate) fn invalidate_output_panel_cache(ctx: &egui::Context, session: &str) {
    let cache_id = egui::Id::new(("neoflash-output-lines-cache", session));
    ctx.data_mut(|d| d.remove::<Arc<CachedOutputLines>>(cache_id));
}

fn cached_output_lines(
    ctx: &egui::Context,
    cache_id: egui::Id,
    output: &OutputPipeline,
    filter: &str,
) -> Arc<CachedOutputLines> {
    let filter_trimmed = filter.trim();
    let cached = ctx.data(|data| data.get_temp::<Arc<CachedOutputLines>>(cache_id));
    let previous_generation = match cached {
        Some(cached)
            if cached.pipeline_instance_id == output.instance_id()
                && cached.document_id == output.document_id()
                && cached.pipeline_revision == output.revision()
                && cached.filter_key == filter_trimmed =>
        {
            return cached;
        }
        Some(cached) => cached.build_generation,
        None => 0,
    };

    let parsed = ParsedOutputSearch::parse(filter_trimmed);
    let mut rows = Vec::new();
    let mut visible_lines = Vec::new();
    for event in output.events() {
        if !parsed.matches_event_metadata(event) {
            continue;
        }
        let loc_summary = if parsed.text_needle_lower.is_empty() {
            String::new()
        } else {
            event
                .location
                .as_ref()
                .map(OutputLocation::search_summary_lower)
                .unwrap_or_default()
        };
        let ui_severity = event.severity.ui_severity();
        let raw_lines: Vec<&str> = if event.message.is_empty() {
            vec![""]
        } else {
            let collected: Vec<&str> = event.message.lines().collect();
            if collected.is_empty() {
                vec![""]
            } else {
                collected
            }
        };
        let event_full_text = if event.repeat_count > 1 {
            format!("{} (×{})", event.message, event.repeat_count)
        } else {
            event.message.clone()
        };
        if !parsed.matches_line(&event_full_text, &loc_summary) {
            continue;
        }
        let last_idx = raw_lines.len().saturating_sub(1);
        for (idx, raw_line) in raw_lines.into_iter().enumerate() {
            let text = if idx == last_idx && event.repeat_count > 1 {
                format!("{raw_line} (×{})", event.repeat_count)
            } else {
                raw_line.to_owned()
            };
            visible_lines.push(text.clone());
            rows.push(CachedOutputRow {
                severity: ui_severity,
                text,
                location: event.location.clone(),
            });
        }
    }

    let cached = Arc::new(CachedOutputLines {
        pipeline_instance_id: output.instance_id(),
        document_id: output.document_id().to_owned(),
        pipeline_revision: output.revision(),
        filter_key: filter_trimmed.to_owned(),
        build_generation: previous_generation.wrapping_add(1),
        rows,
        visible_lines,
        layout: Default::default(),
    });
    ctx.data_mut(|data| data.insert_temp(cache_id, Arc::clone(&cached)));
    cached
}

impl OutputLayout {
    fn visible_rows(&self, top: f32, bottom: f32) -> std::ops::Range<usize> {
        let count = self.offsets.len() - 1;
        let first = self.offsets[1..].partition_point(|&end| end <= top);
        let end = self.offsets[..count].partition_point(|&start| start < bottom);
        let start = first.saturating_sub(OUTPUT_OVERSCAN_ROWS);
        start..(end + OUTPUT_OVERSCAN_ROWS).min(count).max(start)
    }
}

fn show_virtualized_cached_rows(
    ui: &mut egui::Ui,
    cache: &CachedOutputLines,
) -> (OutputVirtualStats, Option<OutputLocation>) {
    ui.spacing_mut().item_spacing.y = 0.;
    let rows = &cache.rows;
    let total_lines = rows.len();
    let (range, trailing_height) = if total_lines > OUTPUT_VIRTUALIZATION_THRESHOLD {
        let layout = cache.layout(ui);
        let list_top = ui.cursor().top();
        let clip = ui.clip_rect();
        let range = layout.visible_rows(clip.top() - list_top, clip.bottom() - list_top);
        ui.add_space(layout.offsets[range.start]);
        let trailing_height = layout.offsets[total_lines] - layout.offsets[range.end];
        (range, trailing_height)
    } else {
        (0..total_lines, 0.)
    };
    let mut clicked_location = None;
    for (offset, row) in rows[range.clone()].iter().enumerate() {
        let row_index = range.start + offset;
        let resp = ui.add(row.log_line());
        if let Some(loc) = row.location.as_ref().filter(|loc| loc.is_navigable())
            && ui
                .interact(
                    resp.rect,
                    ui.id().with(("output-row-jump", row_index)),
                    Sense::click(),
                )
                .clicked()
        {
            clicked_location = Some(loc.clone());
        }
    }
    ui.add_space(trailing_height);
    let stats = OutputVirtualStats {
        total_lines,
        first_row: range.start,
        last_row: range.end.saturating_sub(1),
        drawn_rows: range.len(),
    };
    ui.ctx().data_mut(|d| {
        d.insert_temp(egui::Id::new("neoflash-output-virtual-stats"), stats);
    });
    (stats, clicked_location)
}

/// Render `visible_lines` into the current vertical `ScrollArea` using exact top/bottom spacing
/// once `visible_lines.len() > OUTPUT_VIRTUALIZATION_THRESHOLD`.
#[allow(dead_code)]
pub fn show_virtualized_output_rows(
    ui: &mut egui::Ui,
    visible_lines: &[String],
) -> OutputVirtualStats {
    let rows: Vec<CachedOutputRow> = visible_lines
        .iter()
        .map(|line| CachedOutputRow {
            severity: Severity::Info,
            text: line.clone(),
            location: None,
        })
        .collect();
    let cache = CachedOutputLines {
        rows,
        ..Default::default()
    };
    show_virtualized_cached_rows(ui, &cache).0
}

impl Editor {
    /// Return the most recent `OutputVirtualStats` recorded by the Output panel.
    #[cfg(test)]
    pub fn last_output_virtual_stats(&self, ctx: &egui::Context) -> Option<OutputVirtualStats> {
        ctx.data(|d| d.get_temp(egui::Id::new("neoflash-output-virtual-stats")))
    }

    /// Return the build generation of the active session's cached Output expansion (`O(1)` cache test hook).
    #[cfg(test)]
    pub fn last_output_cache_generation(&self, ctx: &egui::Context) -> Option<u64> {
        let cache_id = egui::Id::new(("neoflash-output-lines-cache", &self.clipboard.session));
        ctx.data(|d| {
            d.get_temp::<Arc<CachedOutputLines>>(cache_id)
                .map(|c| c.build_generation)
        })
    }

    /// Output: filter, copy and clear, then the log in `NF2/Mono`. Filtered line expansion is cached
    /// in `O(1)` via `(instance_id, document_id, revision, filter)` across unchanged frames and only
    /// the visible `LogLine` slice is painted inside the viewport.
    pub(crate) fn output_panel(&mut self, ui: &mut egui::Ui) {
        self.sync_output_document_id();
        let filter_id = egui::Id::new(("neoflash-output-filter", &self.clipboard.session));
        let cache_id = egui::Id::new(("neoflash-output-lines-cache", &self.clipboard.session));
        let mut filter: String = ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();

        let mut clear_clicked = false;
        let mut visible_cache: Option<Arc<CachedOutputLines>> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = space::s2();
            let search = (ui.available_width()
                - 2. * (neoflash_ui::metrics::control() + space::s2()))
            .max(neoflash_ui::metrics::field_s());
            let search_resp = crate::panels::dialog_helpers::show_search_field(
                ui,
                &mut filter,
                "Filter output",
                Some(search),
            );
            if search_resp.changed() {
                ui.ctx().request_repaint();
            }
            let cache = cached_output_lines(ui.ctx(), cache_id, &self.output, &filter);
            let copy_sc = self.tooltip_sc(crate::commands::CommandId::EditCopy);
            let mut copy_btn = nf::IconButton::new(i16::COPY, "Copy output");
            if let Some(sc) = copy_sc.as_deref() {
                copy_btn = copy_btn.shortcut(sc);
            }
            let copy = ui.add_enabled_semantic(!cache.visible_lines.is_empty(), copy_btn);
            if copy.clicked() {
                ui.ctx().copy_text(cache.visible_lines.join("\n"));
            }
            let clear = ui.add_enabled_semantic(
                !self.output.is_empty(),
                nf::IconButton::new(i16::TRASH, "Clear output"),
            );
            if clear.clicked() {
                clear_clicked = true;
            }
            visible_cache = Some(cache);
        });
        if clear_clicked {
            let ctx = ui.ctx().clone();
            self.clear_output(Some(&ctx));
        }
        ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
        ui.add_space(space::s2());
        if self.output.is_empty() {
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    egui::Id::new("neoflash-output-virtual-stats"),
                    OutputVirtualStats::default(),
                );
            });
            nf::EmptyState {
                icon: i16::TERMINAL,
                title: "No output yet",
                body: "Status messages, script checks and export results appear here.",
                action: None,
            }
            .show(ui);
            return;
        }
        let visible_cache = visible_cache
            .unwrap_or_else(|| cached_output_lines(ui.ctx(), cache_id, &self.output, &filter));
        let visible_lines = &visible_cache.visible_lines;
        let needle_active = !visible_cache.filter_key.is_empty();
        let p = neoflash_ui::palette(ui.ctx());
        let mut clicked_location = None;
        egui::Frame::new()
            .fill(p.bg_field)
            .corner_radius(radius::md())
            .inner_margin(egui::Margin::same(space::s2() as i8))
            .show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .id_salt(("output_contents", &self.clipboard.session))
                    .stick_to_bottom(!needle_active)
                    .themed()
                    .show(ui, |ui| {
                        let (_, jumped) = show_virtualized_cached_rows(ui, &visible_cache);
                        clicked_location = jumped;
                        if visible_lines.is_empty() {
                            ui.label(
                                neoflash_ui::typography::rich(
                                    format!("No output matches “{}”.", filter.trim()),
                                    TextStyle::Small,
                                )
                                .color(p.text_tertiary),
                            );
                        }
                    });
            });
        if let Some(loc) = clicked_location {
            let ctx = ui.ctx().clone();
            self.navigate_to_output_location(&ctx, &loc);
        }
    }

    /// Compatibility entry point for focused virtualization tests. Production dock routing calls
    /// [`Self::output_panel`] directly, so there is only one implementation.
    #[cfg(test)]
    pub fn output_panel_virtualized(&mut self, ui: &mut egui::Ui) {
        self.output_panel(ui);
    }
}

#[test]
fn wrapped_output_scrolls_one_pixel_and_stays_at_the_bottom_on_resize() {
    let ctx = egui::Context::default();
    ctx.set_fonts(neoflash_ui::typography::font_definitions());
    ctx.style_mut(|style| style.visuals.clip_rect_margin = 0.);
    let mut output = OutputPipeline::new();
    for i in 0..128 {
        let suffix = "x".repeat([8, 45, 93, 62][i % 4]);
        output.push(format!("message {i:03} {suffix}"));
    }
    let cache = cached_output_lines(&ctx, egui::Id::new("wrapped-output"), &output, "");
    let last = cache.rows.len() - 1;
    let probe = |width: f32, offset: Option<f32>, row: usize| {
        let mut stats = OutputVirtualStats::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, 144.),
            )),
            ..Default::default()
        };
        let frame = ctx.run(input, |ctx| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ctx, |ui| {
                    let mut scroll = egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .id_salt(offset.is_some())
                        .stick_to_bottom(offset.is_none());
                    if let Some(y) = offset {
                        scroll = scroll.vertical_scroll_offset(y);
                    }
                    let area = scroll.show(ui, |ui| show_virtualized_cached_rows(ui, &cache).0);
                    stats = area.inner;
                    let total = cache.layout.lock().as_ref().unwrap().offsets[last + 1];
                    assert_eq!(area.content_size.y, total);
                    assert!(stats.drawn_rows <= OUTPUT_VIRTUALIZATION_THRESHOLD);
                    if offset.is_none() {
                        assert_eq!(area.state.offset.y + area.inner_rect.height(), total);
                    }
                });
        });
        let y = frame.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == cache.rows[row].text => Some(t.pos.y),
            _ => None,
        });
        (stats, y)
    };

    let layout = || Arc::clone(cache.layout.lock().as_ref().unwrap());
    probe(320., Some(0.), 0);
    let narrow = layout();
    assert!(narrow.offsets[2] - narrow.offsets[1] > narrow.offsets[1]);
    // Cross a real row boundary. A wrapped row leaves the overscan slice at this pixel.
    let boundary = narrow.offsets[43];
    let (a, before) = probe(320., Some(boundary - 1.), 43);
    let (b, after) = probe(320., Some(boundary), 43);
    assert_eq!(a.first_row + 1, b.first_row);
    assert_eq!(before.unwrap() - after.unwrap(), 1.);
    assert!(Arc::ptr_eq(&narrow, &layout()), "scrolling reuses offsets");

    // egui updates stick_to_bottom at the end of the layout pass. Inspect the next paint.
    for width in [320., 520., 320.] {
        probe(width, None, last);
        let (stats, y) = probe(width, None, last);
        let resized = layout();
        assert_eq!(stats.last_row, last);
        assert_eq!(resized.width, width);
        if width == 520. {
            assert!(resized.offsets[last + 1] < narrow.offsets[last + 1]);
        } else {
            assert_eq!(resized.offsets, narrow.offsets);
        }
        let last_height = resized.offsets[last + 1] - resized.offsets[last];
        assert_eq!(y.unwrap(), 144. - last_height + space::s1() / 2.);
    }
}
