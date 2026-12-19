use super::*;

pub(crate) struct ActiveAepExport {
    pub(crate) aep_path: PathBuf,
    pub(crate) normalized_target: PathBuf,
    pub(crate) rx: std::sync::mpsc::Receiver<Result<neoflash_export::AepExportReport, String>>,
}

fn secure_process_preview_dir(kind: &str) -> PathBuf {
    static PREVIEW_ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    let root = PREVIEW_ROOT.get_or_init(|| {
        let pid = std::process::id();
        let mut nonce = String::new();
        #[cfg(unix)]
        {
            use std::io::Read as _;
            let mut nonce_bytes = [0u8; 16];
            if let Ok(mut f) = std::fs::File::open("/dev/urandom")
                && f.read_exact(&mut nonce_bytes).is_ok()
            {
                for b in nonce_bytes {
                    use std::fmt::Write as _;
                    let _ = write!(nonce, "{b:02x}");
                }
            }
        }
        if nonce.is_empty() {
            use std::hash::{BuildHasher as _, Hasher as _};
            let h1 = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish();
            let h2 = std::collections::hash_map::RandomState::new()
                .build_hasher()
                .finish();
            nonce = format!("{h1:016x}{h2:016x}");
        }
        let dir = std::env::temp_dir().join(format!("neoflash-preview-{pid}-{nonce}"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
            let _ = std::fs::DirBuilder::new().mode(0o700).create(&dir);
            let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::create_dir_all(&dir);
        }
        dir
    });
    let sub = root.join(kind);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
        let _ = std::fs::DirBuilder::new().mode(0o700).create(&sub);
        let _ = std::fs::set_permissions(&sub, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::create_dir_all(&sub);
    }
    sub
}

fn normalize_aep_target_path(path: &Path) -> PathBuf {
    if let Ok(canon) = std::fs::canonicalize(path) {
        return canon;
    }
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
        && let Some(name) = path.file_name()
    {
        return canon_parent.join(name);
    }
    path.to_path_buf()
}

impl Editor {
    pub(crate) fn log_precomputed_export_report(
        &mut self,
        summary: &neoflash_export::LoadSummary,
        report: &str,
    ) {
        self.push_output_coalesced(crate::output_pipeline::OutputEvent::new(
            crate::output_pipeline::OutputSeverity::Info,
            crate::output_pipeline::OutputSource::Publish,
            summary.summary_line(),
        ));
        for line in report.lines() {
            if !line.trim().is_empty() {
                self.push_output_coalesced(crate::output_pipeline::OutputEvent::new(
                    crate::output_pipeline::OutputSeverity::Info,
                    crate::output_pipeline::OutputSource::Publish,
                    line.to_string(),
                ));
            }
        }
    }

    pub(crate) fn preview_sidecar_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for doc_path in [&self.path, &self.import_source] {
            if let Some(parent) = doc_path
                .as_deref()
                .and_then(|p| p.parent())
                .filter(|p| !p.as_os_str().is_empty())
            {
                let normalized =
                    std::fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
                if !dirs.contains(&normalized) {
                    dirs.push(normalized);
                }
            }
        }
        dirs
    }

    fn emit_export_warnings(&mut self, warnings: impl IntoIterator<Item = String>) {
        let mut seen = std::collections::HashSet::new();
        for warning in warnings {
            self.status = warning.clone();
            if seen.insert(warning.clone()) {
                let _ = self.push_output_unique(crate::output_pipeline::OutputEvent::new(
                    crate::output_pipeline::OutputSeverity::Warning,
                    crate::output_pipeline::OutputSource::Publish,
                    warning,
                ));
            }
        }
    }

    fn emit_script_export_diagnostics(&mut self) {
        use crate::output_pipeline::{OutputEvent, OutputSeverity, OutputSource};

        self.refresh_compiler_diagnostics();
        let batch: Vec<OutputEvent> = self
            .compiler_errors
            .items
            .iter()
            .map(|item| {
                let severity = if item.is_error {
                    OutputSeverity::Error
                } else {
                    OutputSeverity::Warning
                };
                let location = if let Some(inc) = item.included_path.as_deref() {
                    let file_path = self
                        .resolve_external_as_path_for_navigation(None, std::path::Path::new(inc))
                        .unwrap_or_else(|| PathBuf::from(inc));
                    let mut loc = crate::output_pipeline::OutputLocation::for_file(file_path)
                        .with_document(self.clipboard.session.clone());
                    if item.line > 0 {
                        loc = loc.with_line_col(item.line, item.column.max(1));
                    }
                    Some(loc)
                } else {
                    item.script.as_ref().map(|script| {
                        self.output_location_from_script(
                            script,
                            (item.line > 0).then_some(item.line),
                            (item.column > 0).then_some(item.column),
                        )
                    })
                };
                let msg = if item.location_label.is_empty() {
                    item.message.clone()
                } else {
                    format!("{}: {}", item.location_label, item.message)
                };
                OutputEvent::new(severity, OutputSource::Compiler, msg)
                    .with_optional_location(location)
            })
            .collect();
        if !batch.is_empty() {
            self.push_output_batch_coalesced(batch);
        }
    }

    /// Publish the same draft used by the estimate without committing workspace defaults.
    pub(crate) fn publish_html5_with_settings(
        &mut self,
        output: &std::path::Path,
        runtime_dir: &std::path::Path,
        settings: &crate::workspace::PublishPrefs,
    ) -> bool {
        self.publish_html5_atomic(output, runtime_dir, settings)
    }

    pub(crate) fn publish_desktop_app_with_settings(
        &mut self,
        fallback_parent: Option<&std::path::Path>,
        runtime_dir: &std::path::Path,
        settings: &crate::workspace::PublishPrefs,
    ) -> bool {
        use crate::output_pipeline::{OutputLocation, OutputSeverity, OutputSource};

        self.finish_edits();
        let mut resolved_project = self
            .project_with_hydrated_includes()
            .with_resolved_script_language()
            .into_owned();
        resolved_project.set_html_render_mode(settings.render_mode);
        let options = match settings.export_options(&resolved_project) {
            Ok(options) => options,
            Err(error) => {
                let _ = self.message_event(
                    OutputSeverity::Error,
                    OutputSource::Publish,
                    format!("Publish failed: {error}"),
                    None,
                );
                self.show_panel(PanelId::Output);
                return false;
            }
        };
        let target_dir = if let Some(folder) = settings
            .desktop_app_folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            PathBuf::from(folder)
        } else if let Some(parent) = fallback_parent {
            parent.to_path_buf()
        } else if let Some(configured) = self.configured_publish_folder() {
            configured
        } else if let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose desktop app output folder")
            .pick_folder()
        {
            folder
        } else {
            return false;
        };
        match neoflash_export::export_desktop_app(
            &resolved_project,
            &target_dir,
            runtime_dir,
            &options,
            &settings.publish_html_config(),
        ) {
            Ok(app_path) => {
                let _ = self.message_event(
                    OutputSeverity::Info,
                    OutputSource::Publish,
                    format!("Desktop app exported: {}", app_path.display()),
                    Some(OutputLocation::for_file(app_path)),
                );
                true
            }
            Err(e) => {
                let _ = self.message_event(
                    OutputSeverity::Error,
                    OutputSource::Publish,
                    format!("Desktop app export failed: {e}"),
                    Some(OutputLocation::for_file(target_dir)),
                );
                if matches!(e, neoflash_export::ExportError::Scripts(_)) {
                    self.emit_script_export_diagnostics();
                    self.show_panel(PanelId::Output);
                    self.show_panel(PanelId::CompilerErrors);
                } else {
                    self.refresh_compiler_diagnostics();
                    self.show_panel(PanelId::Output);
                }
                false
            }
        }
    }

    pub(crate) fn publish_image_sequence_with_settings(
        &mut self,
        fallback_parent: Option<&std::path::Path>,
        settings: &crate::workspace::PublishPrefs,
    ) -> bool {
        use crate::output_pipeline::{OutputLocation, OutputSeverity, OutputSource};

        self.finish_edits();
        let target_dir = if let Some(folder) = settings
            .image_sequence_folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            PathBuf::from(folder)
        } else if let Some(parent) = fallback_parent {
            parent.to_path_buf()
        } else if let Some(configured) = self.configured_publish_folder() {
            configured
        } else if let Some(folder) = rfd::FileDialog::new()
            .set_title("Choose image sequence / sprite sheet output folder")
            .pick_folder()
        {
            folder
        } else {
            return false;
        };
        if settings.image_sequence_sprite_sheet {
            let is_meta_file = target_dir
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| {
                    e.eq_ignore_ascii_case("json")
                        || e.eq_ignore_ascii_case("xml")
                        || e.eq_ignore_ascii_case("css")
                });
            let default_ext = settings.atlas_format.extension();
            let meta_path = if is_meta_file {
                if let Some(parent) = target_dir.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                target_dir
            } else {
                let _ = std::fs::create_dir_all(&target_dir);
                target_dir.join(format!("spritesheet.{default_ext}"))
            };
            let opts = neoflash_export::AtlasOptions {
                format: settings.atlas_format,
                image_format: settings.atlas_image_format,
                jpeg_quality: settings.jpeg_quality,
                extrude: settings.atlas_extrude,
                ..neoflash_export::AtlasOptions::default()
            };
            match neoflash_export::export_project_atlas(&self.project, &meta_path, &opts) {
                Ok(report) => {
                    let _ = self.message_event(
                        OutputSeverity::Info,
                        OutputSource::Publish,
                        format!(
                            "Sprite sheet exported: {} ({} page(s))",
                            report.image_path.display(),
                            report.page_paths.len().max(1)
                        ),
                        Some(OutputLocation::for_file(report.image_path)),
                    );
                    true
                }
                Err(e) => {
                    let _ = self.message_event(
                        OutputSeverity::Error,
                        OutputSource::Publish,
                        format!("Sprite sheet export failed: {e}"),
                        Some(OutputLocation::for_file(meta_path)),
                    );
                    self.show_panel(PanelId::Output);
                    false
                }
            }
        } else {
            let _ = std::fs::create_dir_all(&target_dir);
            let mut opts = neoflash_export::ImageExportOptions::for_project(&self.project, 0);
            opts.format = settings.image_sequence_format;
            opts.jpeg_quality = settings.jpeg_quality;
            opts.range = neoflash_export::ImageExportRange::WholeMovie;
            opts.symbol_id = None;
            let out_file = target_dir.join(format!("frame.{}", opts.format.extension()));
            match neoflash_export::export_project_image(&self.project, &out_file, &opts) {
                Ok(report) => {
                    let shown_path = report
                        .files
                        .first()
                        .cloned()
                        .unwrap_or_else(|| out_file.clone());
                    let shown = shown_path.display().to_string();
                    let _ = self.message_event(
                        OutputSeverity::Info,
                        OutputSource::Publish,
                        format!("Image sequence exported: {shown}"),
                        Some(OutputLocation::for_file(shown_path)),
                    );
                    true
                }
                Err(e) => {
                    let _ = self.message_event(
                        OutputSeverity::Error,
                        OutputSource::Publish,
                        format!("Image sequence export failed: {e}"),
                        Some(OutputLocation::for_file(out_file)),
                    );
                    self.show_panel(PanelId::Output);
                    false
                }
            }
        }
    }

    pub(crate) fn publish_svg_with_settings(
        &mut self,
        fallback_parent: Option<&std::path::Path>,
        settings: &crate::workspace::PublishPrefs,
    ) -> bool {
        use crate::output_pipeline::{OutputLocation, OutputSeverity, OutputSource};

        self.finish_edits();
        let svg_path = if let Some(file) = settings
            .svg_file
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            PathBuf::from(file)
        } else if let Some(parent) = fallback_parent {
            parent.join("animation.svg")
        } else if let Some(configured) = self.configured_publish_folder() {
            configured.join("animation.svg")
        } else if let Some(file) = rfd::FileDialog::new()
            .set_title("Export SVG animation")
            .add_filter("SVG", &["svg"])
            .set_file_name("animation.svg")
            .save_file()
        {
            file
        } else {
            return false;
        };
        if let Some(parent) = svg_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let opts = neoflash_export::SvgOptions::default();
        match neoflash_export::export_project_svg(&self.project, &svg_path, &opts) {
            Ok(report) => {
                let shown_path = report
                    .files
                    .first()
                    .cloned()
                    .unwrap_or_else(|| svg_path.clone());
                let shown = shown_path.display().to_string();
                let _ = self.message_event(
                    OutputSeverity::Info,
                    OutputSource::Publish,
                    format!("SVG exported: {shown}"),
                    Some(OutputLocation::for_file(shown_path)),
                );
                true
            }
            Err(e) => {
                let _ = self.message_event(
                    OutputSeverity::Error,
                    OutputSource::Publish,
                    format!("SVG export failed: {e}"),
                    Some(OutputLocation::for_file(svg_path)),
                );
                self.show_panel(PanelId::Output);
                false
            }
        }
    }

    /// Route every enabled publish checkbox through the same target implementations. Interactive
    /// Publish may open a target-specific chooser; publish-on-save never interrupts saving and
    /// instead reports a missing destination for that target.
    pub(crate) fn publish_enabled_targets_with_settings(
        &mut self,
        shared_output: Option<&std::path::Path>,
        runtime_dir: &std::path::Path,
        settings: &crate::workspace::PublishPrefs,
        allow_target_dialogs: bool,
    ) -> bool {
        use crate::output_pipeline::{OutputSeverity, OutputSource};

        fn configured(value: &Option<String>) -> bool {
            value
                .as_deref()
                .is_some_and(|value| !value.trim().is_empty())
        }

        if !settings.has_any_enabled_target() {
            let _ = self.message_event(
                OutputSeverity::Warning,
                OutputSource::Publish,
                "Publish skipped: no publish target is enabled.",
                None,
            );
            return false;
        }

        let mut ok = true;
        if settings.html5_enabled {
            if let Some(output) = shared_output {
                ok &= self.publish_html5_with_settings(output, runtime_dir, settings);
            } else {
                let _ = self.message_event(
                    OutputSeverity::Warning,
                    OutputSource::Publish,
                    "HTML5 publish skipped: set an Output folder in Preferences ▸ Publish.",
                    None,
                );
                ok = false;
            }
        }
        if settings.desktop_app_enabled {
            if allow_target_dialogs
                || shared_output.is_some()
                || configured(&settings.desktop_app_folder)
            {
                ok &= self.publish_desktop_app_with_settings(shared_output, runtime_dir, settings);
            } else {
                let _ = self.message_event(
                    OutputSeverity::Warning,
                    OutputSource::Publish,
                    "Desktop app publish skipped: set its output folder or the shared Output folder.",
                    None,
                );
                ok = false;
            }
        }
        if settings.video_enabled {
            if allow_target_dialogs || shared_output.is_some() || configured(&settings.video_file) {
                ok &= self.publish_video_with_settings(shared_output, settings);
            } else {
                let _ = self.message_event(
                    OutputSeverity::Warning,
                    OutputSource::Publish,
                    "Video publish skipped: set its output file or the shared Output folder.",
                    None,
                );
                ok = false;
            }
        }
        if settings.image_sequence_enabled {
            if allow_target_dialogs
                || shared_output.is_some()
                || configured(&settings.image_sequence_folder)
            {
                ok &= self.publish_image_sequence_with_settings(shared_output, settings);
            } else {
                let _ = self.message_event(
                    OutputSeverity::Warning,
                    OutputSource::Publish,
                    "Image sequence publish skipped: set its output folder or the shared Output folder.",
                    None,
                );
                ok = false;
            }
        }
        if settings.svg_enabled {
            if allow_target_dialogs || shared_output.is_some() || configured(&settings.svg_file) {
                ok &= self.publish_svg_with_settings(shared_output, settings);
            } else {
                let _ = self.message_event(
                    OutputSeverity::Warning,
                    OutputSource::Publish,
                    "SVG publish skipped: set its output file or the shared Output folder.",
                    None,
                );
                ok = false;
            }
        }
        if settings.swf_enabled {
            if allow_target_dialogs
                || shared_output.is_some()
                || configured(&settings.swf_file)
                || configured(&settings.output_folder)
            {
                ok &= self.publish_swf_with_settings(shared_output, settings);
            } else {
                let _ = self.message_event(
                    OutputSeverity::Warning,
                    OutputSource::Publish,
                    "SWF publish skipped: set its output file or the shared Output folder.",
                    None,
                );
                ok = false;
            }
        }
        ok
    }

    /// Test Movie and Test Scene use the document's renderer and profile, but
    /// keep the local player for previews of externally hosted Shared runtimes.
    pub(crate) fn preview_publish_settings(
        &self,
        project: &mut Project,
    ) -> (
        neoflash_export::HtmlPublishConfig,
        neoflash_export::PublishOptions,
    ) {
        let settings = self.effective_publish_preferences();
        if project.html_render_mode() != settings.render_mode {
            project.set_html_render_mode(settings.render_mode);
        }
        let config = settings.preview_html_config();
        let options = settings
            .options
            .validated()
            .ok()
            .filter(|opts| !matches!(opts.size, neoflash_export::SizeLevel::Shared(_)))
            .unwrap_or_default();
        (config, options)
    }

    pub fn export(&mut self, test: bool) {
        use crate::output_pipeline::{OutputLocation, OutputSeverity, OutputSource};

        if !self.has_document() || self.is_standalone_script_session() {
            return;
        }
        if test {
            if self.restart_debug_movie_if_commandable() {
                return;
            }
            let output = secure_process_preview_dir("movie");
            self.finish_edits();
            let mut resolved_project = self
                .project_with_hydrated_includes()
                .with_resolved_script_language()
                .into_owned();
            let (preview_config, preview_options) =
                self.preview_publish_settings(&mut resolved_project);
            match neoflash_export::export_project_with_config_and_report(
                &resolved_project,
                &output,
                &Self::runtime_dir(),
                &preview_options,
                &preview_config,
            ) {
                Ok(outcome) => {
                    let index = outcome.index_path;
                    self.begin_preview_output_session(format!(
                        "Test Movie: {}",
                        resolved_project.name
                    ));
                    let _ = self.message_event(
                        OutputSeverity::Info,
                        OutputSource::Publish,
                        format!("HTML5 exported: {}", index.display()),
                        Some(OutputLocation::for_file(index.clone())),
                    );
                    self.log_precomputed_export_report(&outcome.load_summary, &outcome.size_report);
                    self.emit_export_warnings(outcome.warnings);
                    self.show_panel(PanelId::Output);
                    let sidecar_dirs = self.preview_sidecar_dirs();
                    if !cfg!(test)
                        && let Err(e) = crate::preview::open_preview_in_browser_with_fallbacks(
                            &index,
                            &sidecar_dirs,
                        )
                        .map(|_| ())
                        .or_else(|_| crate::platform_open::open_file(&index))
                    {
                        let _ = self.message_event(
                            OutputSeverity::Warning,
                            OutputSource::Publish,
                            format!("Cannot open preview: {e}"),
                            Some(OutputLocation::for_file(index)),
                        );
                    }
                }
                Err(e) => {
                    let _ = self.message_event(
                        OutputSeverity::Error,
                        OutputSource::Publish,
                        format!("Export failed: {e}"),
                        Some(OutputLocation::for_file(output)),
                    );
                    if matches!(e, neoflash_export::ExportError::Scripts(_)) {
                        self.emit_script_export_diagnostics();
                        self.show_panel(PanelId::Output);
                        self.show_panel(PanelId::CompilerErrors);
                    } else {
                        self.refresh_compiler_diagnostics();
                        self.show_panel(PanelId::Output);
                    }
                }
            }
            return;
        }
        self.publish_document_with_runtime(&Self::runtime_dir());
    }

    pub(crate) fn publish_document_with_runtime(&mut self, runtime_dir: &std::path::Path) {
        use crate::output_pipeline::{OutputSeverity, OutputSource};

        let settings = self.effective_publish_preferences();
        if !settings.has_any_enabled_target() {
            let _ = self.message_event(
                OutputSeverity::Warning,
                OutputSource::Publish,
                "Select at least one publish target in Publish settings.",
                None,
            );
            self.open_publish_settings();
            return;
        }
        if !settings.needs_shared_output() {
            self.publish_enabled_targets_with_settings(None, runtime_dir, &settings, true);
            return;
        }
        let output = if let Some(configured) = self.configured_publish_folder() {
            configured
        } else {
            let Some(base) = rfd::FileDialog::new()
                .set_title("Choose publish output parent folder")
                .pick_folder()
            else {
                return;
            };
            crate::output_paths::project_output_dir(&base, &self.project)
        };
        let parent_opt = (!output.as_os_str().is_empty()).then_some(output.as_path());
        self.publish_enabled_targets_with_settings(parent_opt, runtime_dir, &settings, true);
    }
    /// Export the document (or a specific `symbol_id`) to a Bodymovin / Lottie `.json` file.
    #[cfg(test)]
    pub fn export_lottie_to_path(
        &mut self,
        path: &std::path::Path,
        symbol_id: Option<&str>,
    ) -> Result<neoflash_export::LottieExportReport, String> {
        let options = neoflash_export::LottieOptions {
            symbol: symbol_id.map(str::to_owned),
            include_background: symbol_id.is_none(),
            ..neoflash_export::LottieOptions::default()
        };
        self.export_lottie_with_options_to_path(path, &options)
    }
    pub fn export_lottie_dialog(&mut self, symbol_id: Option<&str>) {
        self.open_export_lottie(symbol_id);
    }

    /// Export the document (or a specific `symbol_id`) to an Adobe After Effects interchange
    /// package (`.aep` + `.aepx` + self-building `.jsx` ExtendScript + `<stem>_Footage/`) (`T-246`).
    pub fn export_aep_dialog(&mut self, symbol_id: Option<&str>, dest: Option<PathBuf>) -> bool {
        if !self.has_document() {
            return false;
        }
        self.finish_edits();
        let raw_name = symbol_id
            .and_then(|sid| self.project.symbol(sid))
            .map(|s| s.name.as_str())
            .unwrap_or(self.project.name.as_str());
        let clean_stem: String = raw_name
            .trim()
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '\0') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let stem = if clean_stem.is_empty() {
            "composition"
        } else {
            clean_stem.as_str()
        };
        let default_name = format!("{stem}.aep");
        let aep_path = if let Some(path) = dest {
            path
        } else if let Some(file) = rfd::FileDialog::new()
            .set_title("Export After Effects Project (.aep)")
            .add_filter("After Effects Project", &["aep", "aepx", "jsx"])
            .set_file_name(&default_name)
            .save_file()
        {
            file
        } else {
            return false;
        };
        self.poll_aep_exports(None);
        let normalized_target = normalize_aep_target_path(&aep_path);
        if self
            .aep_exports
            .iter()
            .any(|active| active.normalized_target == normalized_target)
        {
            let _ = self.message_event(
                crate::output_pipeline::OutputSeverity::Warning,
                crate::output_pipeline::OutputSource::Publish,
                format!(
                    "After Effects export is already in progress for {}",
                    aep_path.display()
                ),
                Some(crate::output_pipeline::OutputLocation::for_file(aep_path)),
            );
            return false;
        }
        let opts = neoflash_export::AepOptions {
            symbol: symbol_id.map(str::to_owned),
            jpeg_quality: self.workspace.publish.jpeg_quality,
            base_dir: self
                .path
                .as_ref()
                .and_then(|p| p.parent())
                .filter(|p| !p.as_os_str().is_empty())
                .map(std::path::Path::to_path_buf),
            ..neoflash_export::AepOptions::default()
        };
        let project_snapshot = self.project.clone();
        let worker_path = aep_path.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("neoflash-aep-export".into())
            .spawn(move || {
                let res =
                    neoflash_export::export_project_aep(&project_snapshot, &worker_path, &opts)
                        .map_err(|e| e.to_string());
                let _ = tx.send(res);
            });
        match spawned {
            Ok(_) => {
                self.status = format!("Exporting After Effects project: {}…", aep_path.display());
                self.aep_exports.push(ActiveAepExport {
                    aep_path,
                    normalized_target,
                    rx,
                });
                true
            }
            Err(e) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Publish,
                    format!("After Effects export failed: could not spawn export worker: {e}"),
                    Some(crate::output_pipeline::OutputLocation::for_file(aep_path)),
                );
                self.show_panel(PanelId::Output);
                false
            }
        }
    }

    pub(crate) fn poll_aep_exports(&mut self, ctx: Option<&egui::Context>) {
        if self.aep_exports.is_empty() {
            return;
        }
        let mut finished = Vec::new();
        let mut idx = 0;
        while idx < self.aep_exports.len() {
            match self.aep_exports[idx].rx.try_recv() {
                Ok(res) => {
                    let job = self.aep_exports.remove(idx);
                    finished.push((job.aep_path, res));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    idx += 1;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    let job = self.aep_exports.remove(idx);
                    finished.push((
                        job.aep_path,
                        Err(
                            "background After Effects export worker terminated unexpectedly".into(),
                        ),
                    ));
                }
            }
        }
        for (aep_path, res) in finished {
            match res {
                Ok(report) => {
                    let aep_loc = crate::output_pipeline::OutputLocation::for_file(
                        report.output_path.clone(),
                    );
                    let mut seen_diags = std::collections::HashSet::new();
                    for diag in &report.diagnostics {
                        let line =
                            format!("[aep:{}] {}: {}", diag.code, diag.location, diag.message);
                        if seen_diags.insert(line.clone()) {
                            self.push_output_coalesced(
                                crate::output_pipeline::OutputEvent::new(
                                    crate::output_pipeline::OutputSeverity::Warning,
                                    crate::output_pipeline::OutputSource::Publish,
                                    line,
                                )
                                .with_location(aep_loc.clone()),
                            );
                        }
                    }
                    let _ = self.message_event(
                        crate::output_pipeline::OutputSeverity::Info,
                        crate::output_pipeline::OutputSource::Publish,
                        format!(
                            "After Effects exported: {} ({} comp(s), {} vector layer(s), {} expression(s), {} footage)",
                            report.output_path.display(),
                            report.composition_count,
                            report.vector_shape_layer_count,
                            report.expression_count,
                            report.footage_files.len()
                        ),
                        Some(aep_loc),
                    );
                }
                Err(e) => {
                    let _ = self.message_event(
                        crate::output_pipeline::OutputSeverity::Error,
                        crate::output_pipeline::OutputSource::Publish,
                        format!("After Effects export failed: {e}"),
                        Some(crate::output_pipeline::OutputLocation::for_file(aep_path)),
                    );
                    self.show_panel(PanelId::Output);
                }
            }
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        }
        if !self.aep_exports.is_empty()
            && let Some(ctx) = ctx
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }
    }

    #[cfg(test)]
    pub(crate) fn wait_for_aep_exports(&mut self) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
        while !self.aep_exports.is_empty() && std::time::Instant::now() < deadline {
            self.poll_aep_exports(None);
            if !self.aep_exports.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        self.poll_aep_exports(None);
    }

    /// Export a packed Texture Atlas (`JSON-Hash`, `JSON-Array`, `Starling XML`, `EaselJS`, `CSS`) (`T-250`).
    pub fn export_texture_atlas_dialog(&mut self, dest: Option<PathBuf>) -> bool {
        if !self.has_document() {
            return false;
        }
        self.finish_edits();
        let fmt = self.workspace.publish.atlas_format;
        let default_ext = fmt.extension();
        let clean_stem: String = self
            .project
            .name
            .trim()
            .chars()
            .map(|c| {
                if matches!(c, '/' | '\\' | ':' | '\0') {
                    '_'
                } else {
                    c
                }
            })
            .collect();
        let stem = if clean_stem.is_empty() {
            "spritesheet"
        } else {
            clean_stem.as_str()
        };
        let default_name = format!("{stem}.{default_ext}");
        let meta_path = if let Some(path) = dest {
            path
        } else if let Some(file) = rfd::FileDialog::new()
            .set_title("Export Texture Atlas")
            .add_filter("Atlas Metadata", &["json", "xml", "css"])
            .set_file_name(&default_name)
            .save_file()
        {
            file
        } else {
            return false;
        };
        let inferred_fmt = match meta_path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("xml") => neoflash_export::AtlasFormat::StarlingXml,
            Some("css") => neoflash_export::AtlasFormat::Css,
            _ => fmt,
        };
        let opts = neoflash_export::AtlasOptions {
            format: inferred_fmt,
            image_format: self.workspace.publish.atlas_image_format,
            jpeg_quality: self.workspace.publish.jpeg_quality,
            extrude: self.workspace.publish.atlas_extrude,
            ..neoflash_export::AtlasOptions::default()
        };
        match neoflash_export::export_project_atlas(&self.project, &meta_path, &opts) {
            Ok(report) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Info,
                    crate::output_pipeline::OutputSource::Publish,
                    format!(
                        "Texture atlas exported: {} ({} frame(s), {} page(s))",
                        report.image_path.display(),
                        report.frame_count,
                        report.page_paths.len().max(1)
                    ),
                    Some(crate::output_pipeline::OutputLocation::for_file(
                        report.image_path,
                    )),
                );
                true
            }
            Err(e) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Publish,
                    format!("Texture atlas export failed: {e}"),
                    Some(crate::output_pipeline::OutputLocation::for_file(meta_path)),
                );
                self.show_panel(PanelId::Output);
                false
            }
        }
    }

    pub(crate) fn swf_file_name(project: &Project) -> String {
        let stem = crate::output_paths::safe_output_file_stem(&project.name, "Untitled");
        format!("{stem}.swf")
    }

    pub(crate) fn swf_profile(project: &Project) -> neoflash_export::SwfPublishProfile {
        match project.effective_script_language() {
            ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2 => {
                neoflash_export::SwfPublishProfile::FlashPlayer8Avm1
            }
            ScriptLanguage::ActionScript3
            | ScriptLanguage::JavaScript
            | ScriptLanguage::TypeScript => neoflash_export::SwfPublishProfile::FlashPlayer10Avm2,
        }
    }

    pub(crate) fn publish_swf_with_settings(
        &mut self,
        shared: Option<&std::path::Path>,
        settings: &crate::workspace::PublishPrefs,
    ) -> bool {
        let mut dest = settings
            .swf_file
            .as_deref()
            .and_then(Self::publish_path)
            .or_else(|| {
                shared
                    .map(std::path::Path::to_path_buf)
                    .or_else(|| {
                        settings
                            .output_folder
                            .as_deref()
                            .and_then(Self::publish_path)
                    })
                    .map(|folder| folder.join(Self::swf_file_name(&self.project)))
            });
        if let Some(path) = &mut dest {
            if path.extension().is_none() {
                path.set_extension("swf");
            }
            if !path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("swf"))
            {
                self.message("SWF publish needs a .swf output file.");
                return false;
            }
            if let Some(parent) = path.parent().filter(|dir| !dir.as_os_str().is_empty())
                && let Err(err) = std::fs::create_dir_all(parent)
            {
                self.message(format!("SWF publish failed: {err}"));
                return false;
            }
        }
        self.export_swf_configured(dest, settings)
    }

    /// The Export command prompts for a file even if SWF is disabled for batch publishing.
    pub fn export_swf_dialog(&mut self, dest: Option<PathBuf>) -> bool {
        self.export_swf_configured(dest, &self.effective_publish_preferences())
    }

    pub(crate) fn swf_publish_options(
        project: &Project,
        settings: &crate::workspace::PublishPrefs,
    ) -> neoflash_export::SwfPublishOptions {
        neoflash_export::SwfPublishOptions {
            profile: settings
                .swf_profile
                .unwrap_or_else(|| Self::swf_profile(project)),
            scriptless_mode: settings.swf_scriptless,
            movie: settings.swf_movie.clone(),
            compression: if settings.swf_compress {
                neoflash_export::SwfCompression::DeflateCws
            } else {
                neoflash_export::SwfCompression::UncompressedFws
            },
            outline_text: settings.swf_outline_text,
            ..neoflash_export::SwfPublishOptions::default()
        }
    }

    fn export_swf_configured(
        &mut self,
        dest: Option<PathBuf>,
        settings: &crate::workspace::PublishPrefs,
    ) -> bool {
        let opts = Self::swf_publish_options(&self.project, settings);
        if !self.has_document() {
            return false;
        }
        self.finish_edits();
        let default_name = Self::swf_file_name(&self.project);
        let profile_label = match opts.profile {
            neoflash_export::SwfPublishProfile::FlashPlayer8Avm1 => "Flash Player 8, AVM1",
            neoflash_export::SwfPublishProfile::FlashPlayer9Avm2 => "Flash Player 9, AVM2",
            neoflash_export::SwfPublishProfile::FlashPlayer10Avm2 => "Flash Player 10, AVM2",
        };
        let title = if opts.scriptless_mode {
            format!("Export SWF ({profile_label}, Visuals Only)")
        } else {
            format!("Export Flash Movie ({profile_label})")
        };
        let swf_path = if let Some(path) = dest {
            path
        } else if let Some(file) = rfd::FileDialog::new()
            .set_title(&title)
            .add_filter("SWF Movie", &["swf"])
            .set_file_name(&default_name)
            .save_file()
        {
            file
        } else {
            return false;
        };
        if self.session_for_open_path(&swf_path).is_some() {
            self.message("Choose another SWF destination. This file is open as a source document.");
            return false;
        }
        let hydrated = self.project_with_hydrated_includes();
        let resolved_project = hydrated.with_resolved_script_language();
        match neoflash_export::publish_swf_to_path(&resolved_project, &swf_path, &opts) {
            Ok(report) => {
                use crate::output_pipeline::{
                    OutputEvent, OutputLocation, OutputSeverity, OutputSource,
                };
                use neoflash_export::FlaFeatureDisposition::{Approximated, Omitted};

                // Report actionable differences without filling Output with one
                // message for every repeated character or invisible guide.
                let mut seen = std::collections::BTreeSet::new();
                let mut warnings = 0;
                let mut companions = 0;
                for item in &report.items {
                    let severity = if item.code == "swf_linked_resource" {
                        companions += 1;
                        OutputSeverity::Info
                    } else if item.code == "swf_text_device_font"
                        && seen.insert((&item.code, &item.message))
                    {
                        OutputSeverity::Info
                    } else if matches!(item.disposition, Approximated | Omitted)
                        && !matches!(
                            item.code.as_str(),
                            "swf_hidden_layer_excluded" | "swf_guide_layer_excluded"
                        )
                        && seen.insert((&item.code, &item.message))
                    {
                        warnings += 1;
                        OutputSeverity::Warning
                    } else {
                        continue;
                    };
                    let _ = self.push_output_unique(OutputEvent::new(
                        severity,
                        OutputSource::Publish,
                        format!("SWF [{}] {} — {}", item.code, item.location, item.message),
                    ));
                }
                let mut details = profile_label.to_owned();
                if opts.scriptless_mode {
                    details.push_str(", Visuals Only");
                }
                if companions > 0 {
                    details.push_str(&format!(", {companions} linked resources"));
                }
                if warnings > 0 {
                    details.push_str(&format!(", {warnings} warnings in Output"));
                }
                let _ = self.message_event(
                    if warnings > 0 {
                        OutputSeverity::Warning
                    } else {
                        OutputSeverity::Info
                    },
                    OutputSource::Publish,
                    format!("SWF exported ({details}) — {}", swf_path.display()),
                    Some(OutputLocation::for_file(swf_path)),
                );
                true
            }
            Err(e) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Publish,
                    format!("SWF export failed: {e}"),
                    Some(crate::output_pipeline::OutputLocation::for_file(swf_path)),
                );
                self.show_panel(PanelId::Output);
                false
            }
        }
    }

    /// Export the active project to a versioned XFL/FLA or Legacy Binary FLA target (`T-188`, `T-189`).
    pub fn export_fla_profile_dialog(
        &mut self,
        profile: neoflash_export::FlaTargetProfile,
        dest: Option<PathBuf>,
    ) -> bool {
        if !self.has_document() || self.is_standalone_script_session() {
            return false;
        }
        self.finish_edits();
        let stem = self.project.name.trim().replace(['/', '\\', ':'], "_");
        let target_path = if let Some(path) = dest {
            path
        } else if matches!(profile, neoflash_export::FlaTargetProfile::UncompressedXfl) {
            let Some(folder) = rfd::FileDialog::new()
                .set_title("Choose output folder for Uncompressed XFL")
                .pick_folder()
            else {
                return false;
            };
            folder.join(format!("{stem}-xfl"))
        } else {
            let default_name = format!("{stem}.fla");
            let Some(file) = rfd::FileDialog::new()
                .set_title(format!("Export {}", profile.label()))
                .add_filter("Flash Document (.fla)", &["fla"])
                .set_file_name(&default_name)
                .save_file()
            else {
                return false;
            };
            file
        };
        let opts = neoflash_export::FlaExportOptions::default();
        let hydrated = self.project_with_hydrated_includes();
        let resolved_project = hydrated.with_resolved_script_language();
        match neoflash_export::export_fla_with_profile(
            &resolved_project,
            profile,
            &opts,
            &target_path,
        ) {
            Ok(report) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Info,
                    crate::output_pipeline::OutputSource::Publish,
                    format!(
                        "Exported {} ({} compatibility items): {}",
                        profile.label(),
                        report.items.len(),
                        target_path.display()
                    ),
                    Some(crate::output_pipeline::OutputLocation::for_file(
                        target_path,
                    )),
                );
                true
            }
            Err(e) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Publish,
                    format!("FLA/XFL export failed ({}): {e}", profile.label()),
                    Some(crate::output_pipeline::OutputLocation::for_file(
                        target_path,
                    )),
                );
                self.show_panel(PanelId::Output);
                false
            }
        }
    }

    /// Execute a JSFL script in the deterministic sandboxed `JsflSandbox` and commit any project
    /// modifications as a single Undo step (`T-187`).
    pub fn run_jsfl_script(
        &mut self,
        script_name: &str,
        source: &str,
    ) -> Result<neoflash_core::JsflResult, String> {
        if !self.has_document() {
            return Err("No open document.".into());
        }
        self.finish_edits();
        let mut state = neoflash_core::JsflAuthoringState::for_project(&self.project);
        state.active_symbol = self.symbol_id().to_owned();
        state.current_layer = self.layer;
        state.current_frame = self.frame;
        state.selected_element_ids = self
            .selection
            .targets
            .iter()
            .map(|t| t.element.clone())
            .collect();
        state.selected_layers = self.target_layer_indices(self.layer);
        if let Some(lib_id) = &self.library_selected {
            state.selected_library_items = vec![lib_id.clone()];
        }
        let sandbox = neoflash_core::JsflSandbox::new();
        match sandbox.execute(&self.project, &state, script_name, source) {
            Ok(result) => {
                for line in &result.output_lines {
                    let _ = self.message_event(
                        crate::output_pipeline::OutputSeverity::Trace,
                        crate::output_pipeline::OutputSource::Trace,
                        line.clone(),
                        None,
                    );
                }
                if result.mutations > 0 && result.project != self.project {
                    let undo_label = if result.undo_label.trim().is_empty() {
                        format!("Run JSFL: {script_name}")
                    } else {
                        result.undo_label.clone()
                    };
                    let next_project = result.project.clone();
                    self.transact_named(&undo_label, move |editor| {
                        editor.project = next_project;
                    });
                }
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Info,
                    crate::output_pipeline::OutputSource::Runtime,
                    format!(
                        "JSFL '{script_name}' completed ({} step(s), {} mutation(s)).",
                        result.steps_executed, result.mutations
                    ),
                    None,
                );
                Ok(result)
            }
            Err(diag) => {
                let msg = format!(
                    "JSFL error in {} ({}:{}): {}",
                    diag.file, diag.line, diag.column, diag.message
                );
                let loc = crate::output_pipeline::OutputLocation::for_file(&diag.file)
                    .with_line_col(diag.line as usize, diag.column as usize);
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Runtime,
                    msg.clone(),
                    Some(loc),
                );
                self.show_panel(PanelId::Output);
                Err(msg)
            }
        }
    }

    /// Pick and run a `.jsfl` script file on the active document (`T-187`).
    pub fn run_jsfl_script_dialog(&mut self, path: Option<PathBuf>) -> bool {
        if !self.has_document() {
            return false;
        }
        let script_path = if let Some(p) = path {
            p
        } else if let Some(file) = rfd::FileDialog::new()
            .set_title("Run JSFL Script (.jsfl)")
            .add_filter("JSFL Script", &["jsfl", "js"])
            .pick_file()
        {
            file
        } else {
            return false;
        };
        let script_name = script_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("script.jsfl")
            .to_owned();
        match std::fs::read_to_string(&script_path) {
            Ok(source) => self.run_jsfl_script(&script_name, &source).is_ok(),
            Err(e) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Runtime,
                    format!("Cannot read JSFL script {}: {e}", script_path.display()),
                    Some(crate::output_pipeline::OutputLocation::for_file(
                        script_path,
                    )),
                );
                self.show_panel(PanelId::Output);
                false
            }
        }
    }
    /// Single-scene copy of `self.project` rooted at the currently edited scene (`Control ▸ Test scene`).
    pub(crate) fn test_scene_project(&self) -> Project {
        let mut cloned = self.project_with_hydrated_includes().into_owned();
        cloned.script_language = Some(self.project.effective_script_language());
        let scene_id = self.current_scene().to_owned();
        cloned
            .symbols
            .retain(|s| s.id == scene_id || !self.project.is_scene(&s.id));
        cloned.root = scene_id.clone();
        cloned.scenes.clear();
        let doc_class = cloned.document_class.clone();
        if let Some(root_sym) = cloned.symbol_mut(&scene_id) {
            root_sym.folder.clear();
            root_sym.linkage_id = None;
            if doc_class.is_some()
                && root_sym.class_name.is_some()
                && root_sym.class_name != doc_class
            {
                root_sym.class_name = None;
            }
        }
        crate::timeline_commands::upgrade_all_format_versions(&mut cloned);
        cloned
    }

    /// `Control ▸ Test scene` (`⌥⌘↵`): export and open only the currently edited scene in the browser.
    pub fn test_scene(&mut self) {
        if !self.has_document() || self.is_standalone_script_session() {
            return;
        }
        self.finish_edits();
        let mut project = self.test_scene_project();
        let output = secure_process_preview_dir("scene");
        let (preview_config, preview_options) = self.preview_publish_settings(&mut project);
        match neoflash_export::export_project_with_config_and_report(
            &project,
            &output,
            &Self::runtime_dir(),
            &preview_options,
            &preview_config,
        ) {
            Ok(outcome) => {
                let index = outcome.index_path;
                let scene_name = self
                    .project
                    .symbol(self.current_scene())
                    .map(|s| s.name.clone())
                    .unwrap_or_default();
                let banner = if scene_name.is_empty() {
                    format!("Test Scene: {}", project.name)
                } else {
                    format!("Test Scene: {} ({scene_name})", project.name)
                };
                self.begin_preview_output_session(banner);
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Info,
                    crate::output_pipeline::OutputSource::Publish,
                    format!("HTML5 scene exported: {}", index.display()),
                    Some(crate::output_pipeline::OutputLocation::for_file(
                        index.clone(),
                    )),
                );
                self.log_precomputed_export_report(&outcome.load_summary, &outcome.size_report);
                self.emit_export_warnings(outcome.warnings);
                self.show_panel(PanelId::Output);
                let sidecar_dirs = self.preview_sidecar_dirs();
                if !cfg!(test)
                    && let Err(e) = crate::preview::open_preview_in_browser_with_fallbacks(
                        &index,
                        &sidecar_dirs,
                    )
                    .map(|_| ())
                    .or_else(|_| crate::platform_open::open_file(&index))
                {
                    let _ = self.message_event(
                        crate::output_pipeline::OutputSeverity::Warning,
                        crate::output_pipeline::OutputSource::Publish,
                        format!("Cannot open preview: {e}"),
                        Some(crate::output_pipeline::OutputLocation::for_file(index)),
                    );
                }
            }
            Err(e) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Publish,
                    format!("Export failed: {e}"),
                    Some(crate::output_pipeline::OutputLocation::for_file(output)),
                );
                if matches!(e, neoflash_export::ExportError::Scripts(_)) {
                    self.emit_script_export_diagnostics();
                    self.show_panel(PanelId::Output);
                    self.show_panel(PanelId::CompilerErrors);
                } else {
                    self.refresh_compiler_diagnostics();
                    self.show_panel(PanelId::Output);
                }
            }
        }
    }

    /// Export the active project to a native Apple Xcode + Swift 6 (`@MainActor`) project (`T-455`),
    /// preserving any developer-authored `App/` Swift files on re-export while regenerating `Generated/`
    /// and appending newly declared `SwiftHostProtocol` stubs to `App/AppSwiftHost.swift`.
    pub fn export_xcode_dialog(&mut self, dest_dir: Option<PathBuf>) -> bool {
        if !self.has_document() || self.is_standalone_script_session() {
            return false;
        }
        self.finish_edits();

        let target_name = neoflash_export::pascal_project_name(&self.project.name);
        let out_dir = if let Some(explicit_dir) = dest_dir {
            explicit_dir
        } else {
            let mut picker = rfd::FileDialog::new()
                .set_title("Choose output folder for Xcode Project (Swift, Experimental)");
            if let Some(doc_dir) = self.path.as_deref().and_then(std::path::Path::parent) {
                picker = picker.set_directory(doc_dir);
            }
            let Some(chosen_folder) = picker.pick_folder() else {
                return false;
            };
            // If the user selected an existing exported Xcode project folder directly (containing
            // `<Target>.xcodeproj` or `Generated/` + `App/`), update it in-place instead of nesting!
            let xcodeproj_name = format!("{target_name}.xcodeproj");
            let looks_like_existing_export = chosen_folder.join(&xcodeproj_name).exists()
                || (chosen_folder.join("Generated").is_dir() && chosen_folder.join("App").is_dir());
            if looks_like_existing_export {
                chosen_folder
            } else {
                chosen_folder.join(&target_name)
            }
        };

        let opts = neoflash_export::XcodeExportOptions {
            jpeg_quality: self.workspace.publish.jpeg_quality,
            base_dir: self
                .path
                .as_deref()
                .and_then(std::path::Path::parent)
                .map(PathBuf::from),
            ..neoflash_export::XcodeExportOptions::default()
        };

        let hydrated = self.project_with_hydrated_includes();
        let resolved_project = hydrated.with_resolved_script_language();
        match neoflash_export::export_xcode_project(&resolved_project, &out_dir, &opts, None) {
            Ok(report) => {
                let proj_loc =
                    crate::output_pipeline::OutputLocation::for_file(report.xcodeproj_path.clone());
                for item in &report.preflight_items {
                    let sev = match item.severity {
                        neoflash_export::XcodePreflightSeverity::Info => {
                            crate::output_pipeline::OutputSeverity::Info
                        }
                        neoflash_export::XcodePreflightSeverity::Warning => {
                            crate::output_pipeline::OutputSeverity::Warning
                        }
                    };
                    let _ = self.message_event(
                        sev,
                        crate::output_pipeline::OutputSource::Publish,
                        format!(
                            "[Xcode {}] ({}): {}",
                            item.code, item.location, item.message
                        ),
                        Some(proj_loc.clone()),
                    );
                }
                let preserved_note = if report.preserved_app_files.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", {} App/ file(s) preserved",
                        report.preserved_app_files.len()
                    )
                };
                let appended_note = if report.appended_host_methods.is_empty() {
                    String::new()
                } else {
                    format!(
                        ", appended SwiftHost stub(s): {}",
                        report.appended_host_methods.join(", ")
                    )
                };
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Info,
                    crate::output_pipeline::OutputSource::Publish,
                    format!(
                        "Xcode project exported [Experimental] ({} symbol(s){preserved_note}{appended_note}): {}",
                        report.symbol_count,
                        report.xcodeproj_path.display()
                    ),
                    Some(proj_loc),
                );
                self.show_panel(PanelId::Output);
                true
            }
            Err(err) => {
                let _ = self.message_event(
                    crate::output_pipeline::OutputSeverity::Error,
                    crate::output_pipeline::OutputSource::Publish,
                    format!("Xcode export [Experimental] failed: {err}"),
                    Some(crate::output_pipeline::OutputLocation::for_file(out_dir)),
                );
                self.show_panel(PanelId::Output);
                false
            }
        }
    }
}
