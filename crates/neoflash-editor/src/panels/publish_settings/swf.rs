//! The SWF page edits the same draft used by Publish and direct movie export.
use super::{
    Editor, PublishSettingsDraft, Ui, c, egui, form_block, form_hint, form_row, group_caption, i16,
    metrics,
};
use neoflash_export::{SwfAudioEncoding, SwfPublishProfile};
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Page {
    #[default]
    Settings,
    Files,
    Tree,
}

type Preview = Arc<OnceLock<Result<Vec<String>, String>>>;

#[derive(Debug, Clone, Default)]
pub(super) struct RuntimeFiles {
    pub(super) page: Page,
    pub(super) selected: Vec<String>,
    choices: Option<Vec<String>>,
    search: String,
    collapsed: BTreeSet<String>,
    preview: Option<Preview>,
}

impl RuntimeFiles {
    fn choose(&mut self, ui: &mut Ui, project: &neoflash_core::Project) {
        let choices = self.choices.get_or_insert_with(|| {
            let mut paths = neoflash_export::swf_runtime_file_choices(project);
            paths.dedup();
            paths
        });
        form_hint(
            ui,
            "Linked files are included automatically. Select additional project files for URLs built by scripts.",
        );
        let missing: Vec<_> = self
            .selected
            .iter()
            .filter(|path| choices.binary_search(path).is_err())
            .cloned()
            .collect();
        if !missing.is_empty() {
            form_block(ui, |ui| {
                ui.add(c::InlineMessage::warning(&format!(
                    "Missing or unsupported: {}",
                    missing.join(", ")
                )));
                if ui.add(c::Button::new("Remove unavailable files")).clicked() {
                    self.selected
                        .retain(|path| choices.binary_search(path).is_ok());
                }
            });
        }
        if choices.is_empty() {
            form_hint(ui, "No supported files in this project.");
            return;
        }
        form_row(ui, "Project files", |ui| {
            let width = metrics::field_l().min(ui.available_width());
            ui.add(c::Search::new(&mut self.search, "Filter files").width(width));
            if ui
                .add_enabled(
                    !self.selected.is_empty(),
                    c::Button::ghost("Clear selection"),
                )
                .clicked()
            {
                self.selected.clear();
            }
        });
        let needle = self.search.trim().to_lowercase();
        let visible: Vec<_> = choices
            .iter()
            .filter(|path| needle.is_empty() || path.to_lowercase().contains(&needle))
            .collect();
        if visible.is_empty() {
            form_hint(ui, "No matching files.");
            return;
        }
        form_block(ui, |ui| {
            egui::ScrollArea::both()
                .id_salt("swf-resources")
                .max_height(7.0 * metrics::row())
                .auto_shrink([false, true])
                .show_rows(ui, metrics::toggle_row(), visible.len(), |ui, rows| {
                    for &path in &visible[rows] {
                        let mut checked = self.selected.contains(path);
                        let response = ui
                            .push_id(path, |ui| ui.add(c::Checkbox::new(&mut checked, path)))
                            .inner;
                        if response.changed() {
                            if checked {
                                self.selected.push(path.clone());
                                self.selected.sort_unstable();
                            } else {
                                self.selected.retain(|p| p != path);
                            }
                        }
                    }
                });
        });
    }

    fn tree(&mut self, ui: &mut Ui, movie: &str, with_report: bool) {
        let Some(result) = self.preview.as_ref().and_then(|pending| pending.get()) else {
            form_hint(ui, "Checking linked files…");
            return;
        };
        let paths = match result {
            Ok(paths) => paths,
            Err(error) => {
                form_block(ui, |ui| ui.add(c::InlineMessage::error(error)));
                return;
            }
        };
        let report = format!("{movie}.size.txt");
        if let Some(path) = paths.iter().find(|path| {
            let first = path.split('/').next().unwrap_or_default();
            first.eq_ignore_ascii_case(movie)
                || (with_report && first.eq_ignore_ascii_case(&report))
        }) {
            form_block(ui, |ui| {
                ui.add(c::InlineMessage::error(&format!(
                    "Output name conflicts with {path}. Choose a different SWF filename."
                )))
            });
            return;
        }
        form_hint(
            ui,
            "Files relative to the SWF output folder. Scripts may request other URLs at run time.",
        );
        form_block(ui, |ui| {
            let leaf = |ui: &mut Ui, label: &str, depth, meta: &str, path: &str| {
                let icon = if label.to_ascii_lowercase().ends_with(".swf") {
                    i16::MOVIECLIP
                } else {
                    i16::DOCUMENT
                };
                c::TreeItem::new(label, c::TreeItemType::Symbol(icon))
                    .depth(depth)
                    .meta(meta)
                    .show(ui)
                    .row
                    .on_hover_text(path);
            };
            leaf(ui, movie, 0, "Movie", movie);
            if with_report {
                leaf(ui, &report, 0, "Size report", &report);
            }
            // Paths come from the publisher in sorted order. Each directory is
            // drawn once, regardless of how many movies refer to its children.
            let mut drawn = BTreeSet::new();
            'file: for path in paths {
                let mut depth = 0;
                let mut name = path.as_str();
                while let Some((folder, rest)) = name.split_once('/') {
                    let prefix = &path[..path.len() - rest.len() - 1];
                    if drawn.insert(prefix) {
                        let closed = self.collapsed.contains(prefix);
                        let kind = if closed {
                            c::TreeItemType::FolderClosed
                        } else {
                            c::TreeItemType::FolderOpen
                        };
                        let item = c::TreeItem::new(folder, kind).depth(depth).show(ui);
                        if item.toggle || item.row.clicked() {
                            if closed {
                                self.collapsed.remove(prefix);
                            } else {
                                self.collapsed.insert(prefix.to_owned());
                            }
                        }
                    }
                    if self.collapsed.contains(prefix) {
                        continue 'file;
                    }
                    name = rest;
                    depth += 1;
                }
                let meta = if self.selected.contains(path) {
                    "Selected"
                } else {
                    "Linked"
                };
                leaf(ui, name, depth, meta, path);
            }
        });
    }
}

/// Resolving nested movies can invoke the compiler. Run once when the author
/// opens the output tree and keep the result local to this draft.
fn start_preview(ui: &Ui, editor: &Editor, draft: &PublishSettingsDraft) -> Preview {
    let result = Preview::default();
    let reply = result.clone();
    let ctx = ui.ctx().clone();
    let options = Editor::swf_publish_options(&editor.project, &draft.settings);
    let mut project = editor.project_with_hydrated_includes().into_owned();
    if let Some(settings) = draft.document_settings(&project) {
        project.set_publish_settings(&settings);
    }
    let worker = std::thread::Builder::new()
        .name("swf-output-tree".into())
        .spawn(move || {
            let files = neoflash_export::preview_swf_runtime_files(
                &project.with_resolved_script_language(),
                &options,
            )
            .map_err(|error| error.to_string());
            let _ = reply.set(files);
            ctx.request_repaint();
        });
    if let Err(error) = worker {
        let _ = result.set(Err(error.to_string()));
    }
    result
}

fn audio_row(ui: &mut Ui, label: &str, encoding: &mut SwfAudioEncoding, initial_kbps: u16) {
    form_row(ui, label, |ui| {
        let mut mp3 = matches!(encoding, SwfAudioEncoding::Mp3 { .. });
        let gap = ui.spacing().item_spacing.x;
        let width = metrics::field_s().min((ui.available_width() - 2. * gap) / 3.);
        if c::Select::options(
            ui,
            (label, "encoding"),
            &mut mp3,
            &[(false, "Original"), (true, "MP3")],
            width,
        ) {
            *encoding = if mp3 {
                SwfAudioEncoding::Mp3 {
                    kbps: initial_kbps,
                    stereo: false,
                }
            } else {
                SwfAudioEncoding::Original
            };
        }
        if let SwfAudioEncoding::Mp3 { kbps, stereo } = encoding {
            c::Select::new((label, "bitrate"), &format!("{kbps} kbps"))
                .width(width)
                .show(ui, |ui| {
                    for &rate in SwfAudioEncoding::BITRATES {
                        if ui
                            .add(c::MenuItem::new(&format!("{rate} kbps")).checked(rate == *kbps))
                            .clicked()
                        {
                            *kbps = rate;
                            ui.close();
                        }
                    }
                });
            c::Select::options(
                ui,
                (label, "channels"),
                stereo,
                &[(false, "Mono"), (true, "Stereo")],
                width,
            );
        }
    });
}

pub(super) fn settings_page(ui: &mut Ui, editor: &Editor, draft: &mut PublishSettingsDraft) {
    let project = &editor.project;
    form_row(ui, "View", |ui| {
        if c::Segmented::show(
            ui,
            &mut draft.swf_files.page,
            &[
                (Page::Settings, "Settings"),
                (Page::Files, "Runtime files"),
                (Page::Tree, "Output tree"),
            ],
            false,
        )
        .is_some()
        {
            draft.swf_files.preview = None;
            draft.error = None;
        }
        if !draft.swf_files.selected.is_empty() {
            super::caption(ui, &format!("{} selected", draft.swf_files.selected.len()));
        }
    });
    if draft.swf_files.page != Page::Settings && draft.settings.swf_scriptless {
        form_block(ui, |ui| {
            ui.add(c::InlineMessage::warning(
                "Visuals only skips runtime files. Your selection is kept for scripted movies.",
            ));
        });
    }
    match draft.swf_files.page {
        Page::Files => return draft.swf_files.choose(ui, project),
        Page::Tree => {
            if draft.swf_files.preview.is_none() {
                draft.swf_files.preview = Some(start_preview(ui, editor, draft));
            }
            let mut path = draft
                .settings
                .swf_file
                .as_deref()
                .and_then(Editor::publish_path)
                .unwrap_or_else(|| Editor::swf_file_name(project).into());
            if path.extension().is_none() {
                path.set_extension("swf");
            }
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("swf"))
            {
                form_block(ui, |ui| {
                    ui.add(c::InlineMessage::error("Choose a .swf output file."))
                });
                return;
            }
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            return draft
                .swf_files
                .tree(ui, &name, draft.settings.swf_movie.generate_size_report);
        }
        Page::Settings => {}
    }
    use SwfPublishProfile::{FlashPlayer8Avm1, FlashPlayer9Avm2, FlashPlayer10Avm2};
    let prefs = &mut draft.settings;
    let movie = &mut prefs.swf_movie;
    form_row(ui, "Version", |ui| {
        c::Select::options(
            ui,
            "swf-version",
            &mut prefs.swf_profile,
            &[
                (None, "Auto (document)"),
                (Some(FlashPlayer8Avm1), "Flash Player 8"),
                (Some(FlashPlayer9Avm2), "Flash Player 9"),
                (Some(FlashPlayer10Avm2), "Flash Player 10"),
            ],
            metrics::field_l(),
        );
    });
    form_row(ui, "Load order", |ui| {
        c::Select::options(
            ui,
            "swf-load",
            &mut movie.top_down,
            &[(false, "Bottom up"), (true, "Top down")],
            metrics::field_l(),
        );
    });
    form_row(ui, "Script", |ui| {
        c::Select::options(
            ui,
            "swf-script",
            &mut prefs.swf_scriptless,
            &[
                (false, project.effective_script_language().display_label()),
                (true, "Visuals only"),
            ],
            metrics::field_l(),
        );
    });
    group_caption(ui, "Audio");
    audio_row(ui, "Audio stream", &mut movie.audio_stream, 16);
    audio_row(ui, "Audio event", &mut movie.audio_event, 80);
    group_caption(ui, "Movie");
    form_row(ui, "JPEG quality", |ui| {
        let mut override_quality = movie.jpeg_quality.is_some();
        let mut q = f64::from(movie.jpeg_quality.unwrap_or(80));
        ui.add(c::Checkbox::new(&mut override_quality, "Override"));
        ui.add_enabled(
            override_quality,
            c::Slider::new(&mut q, 1.0..=100.0, "JPEG quality")
                .value(c::SliderValue::Field)
                .unit("%")
                .width(metrics::field_m()),
        );
        movie.jpeg_quality = override_quality.then_some(q.round().clamp(1., 100.) as u8);
    });
    for (flag, label) in [
        (&mut prefs.swf_compress, "Compress movie"),
        (&mut prefs.swf_outline_text, "Outline static text"),
        (&mut movie.export_hidden_layers, "Export hidden layers"),
        (&mut movie.omit_trace, "Omit trace actions"),
        (&mut movie.generate_size_report, "Generate size report"),
    ] {
        form_row(ui, "", |ui| ui.add(c::Checkbox::new(flag, label)));
    }
    form_row(ui, "Script time limit", |ui| {
        let mut override_timeout = movie.script_timeout.is_some();
        let mut timeout = f64::from(movie.script_timeout.unwrap_or(15));
        ui.add(c::Checkbox::new(&mut override_timeout, "Override"));
        ui.add_enabled(
            override_timeout,
            c::Field::new(&mut timeout, "Script time limit")
                .unit("s")
                .range(1.0..=65535.)
                .width(metrics::field_s()),
        );
        movie.script_timeout = override_timeout.then_some(timeout.round().clamp(1., 65535.) as u16);
    });
}
