//! Materialize bundled resources loaded by a movie. SWF's network APIs cannot
//! resolve the author's in-memory library. Only rewrite complete literal URL
//! arguments backed by that library, never source strings in general.
use super::*;
use neoflash_core::ResourceUnit;
use std::borrow::Cow;
use std::fs;

#[derive(Default)]
pub(super) struct Companions {
    files: BTreeMap<String, Vec<u8>>,
    urls: BTreeMap<String, String>,
}

fn external_kind(r: &ResourceUnit) -> Option<&'static str> {
    if Project::is_internal_metadata_resource(r)
        || crate::fla_preflight::is_actionscript_resource(r)
    {
        return None;
    }
    match r.media_type.to_ascii_lowercase().as_str() {
        "application/xml" | "text/xml" => Some("xml"),
        "application/json" => Some("json"),
        "text/plain" | "application/x-www-form-urlencoded" => Some("txt"),
        "audio/mpeg" | "audio/mp3" => Some("mp3"),
        "audio/wav" | "audio/x-wav" | "audio/wave" => Some("wav"),
        "video/avi" | "video/x-msvideo" => Some("avi"),
        "video/x-flv" | "video/flv" => Some("flv"),
        "video/mp4" => Some("mp4"),
        "image/png" => Some("png"),
        "image/jpeg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "application/x-shockwave-flash" => Some("swf"),
        "text/javascript" | "application/javascript"
            if r.decoded_bundle_slice()
                .is_ok_and(|b| b.starts_with(BUNDLE_MARKER)) =>
        {
            Some("bundle")
        }
        _ => None,
    }
}

const BUNDLE_MARKER: &[u8] = b"globalThis.NeoFlashBundle = ";

fn is_loader(method: &str, kind: &str) -> bool {
    match method {
        "URLRequest" => true,
        "loadVariables" | "loadVariablesNum" | "load" => matches!(kind, "xml" | "txt" | "json"),
        "loadMovie" | "loadMovieNum" | "loadClip" => {
            matches!(kind, "gif" | "png" | "jpg" | "swf" | "bundle")
        }
        "loadSound" => matches!(kind, "mp3" | "wav"),
        "play" => matches!(kind, "avi" | "flv" | "mp4"),
        _ => false,
    }
}

// Byte positions come from the compiler lexer. Comments, quoted examples,
// trace strings and expressions such as play("x" + suffix) are not URLs.
fn find_literals<'a>(
    source: &str,
    resources: &HashMap<&'a str, (&'a ResourceUnit, &'static str)>,
) -> Vec<(std::ops::Range<usize>, &'a ResourceUnit, &'static str)> {
    let mut found = Vec::new();
    if !source.contains(['\'', '"']) {
        return found;
    }
    let Ok((tokens, offsets)) = tokenize_swf_script_with_offsets(source) else {
        return found;
    };
    for (i, win) in tokens.windows(4).enumerate() {
        let [
            SwfToken::Ident(method),
            SwfToken::LParen,
            SwfToken::Str(path),
            SwfToken::RParen | SwfToken::Comma,
        ] = win
        else {
            continue;
        };
        if path.starts_with('/') || path.contains([':', '?', '#']) {
            continue;
        }
        let Some(&(r, kind)) = resources.get(path.strip_prefix("./").unwrap_or(path)) else {
            continue;
        };
        if !is_loader(method, kind) {
            continue;
        }
        let start = offsets[i + 2];
        let quote = source.as_bytes()[start];
        let mut end = start + 1;
        while end < source.len() && source.as_bytes()[end] != quote {
            if source.as_bytes()[end] == b'\\' {
                end += 1;
            }
            end += 1;
        }
        if end < source.len() {
            found.push((start + 1..end, r, kind));
        }
    }
    found
}

fn recover_child(bytes: &[u8], path: &str) -> Result<Project, ExportError> {
    // Deserialize only the stored source project. Never evaluate JavaScript
    // or attempt to turn compiled HTML runtime code into ActionScript.
    #[derive(Deserialize)]
    struct Bundle {
        project: Project,
    }
    let raw = std::str::from_utf8(&bytes[BUNDLE_MARKER.len()..])
        .map_err(|e| ExportError::Options(format!("Bundle '{path}' is not UTF-8: {e}")))?;
    let bundle: Bundle = serde_json::from_str(raw.trim().trim_end_matches(';')).map_err(|e| {
        ExportError::Options(format!(
            "Cannot recover the source project from '{path}': {e}"
        ))
    })?;
    let child = bundle.project;
    child
        .validate()
        .map_err(|e| ExportError::InvalidProject(format!("Child '{path}': {e}")))?;
    if child
        .resources
        .iter()
        .any(|r| external_kind(r) == Some("bundle"))
    {
        return Err(ExportError::Options(format!(
            "Nested HTML bundles in '{path}' must be published as separate SWF movies."
        )));
    }
    Ok(child)
}

/// Inspect the exact literal requests used for file publication. Do not
/// launch external encoders, generate files or execute any project script.
pub(super) fn check(
    project: &Project,
    options: &SwfPublishOptions,
    strict: bool,
    report: &mut FlaCompatibilityReport,
) {
    let options = SwfExportOptions {
        publish: options.clone(),
        strict,
    };
    if let Err(error) = Companions::default().prepare_inner(project, &options, Some(report)) {
        report.push(
            "swf_companion_unavailable",
            FlaCompatibilityCategory::MediaAndSound,
            FlaCompatibilityStatus::Blocking,
            "project.resources",
            error.to_string(),
        );
    }
}

impl Companions {
    pub(super) fn prepare<'a>(
        &mut self,
        project: &'a Project,
        options: &SwfExportOptions,
    ) -> Result<Cow<'a, Project>, ExportError> {
        self.prepare_inner(project, options, None)
    }

    fn prepare_inner<'a>(
        &mut self,
        project: &'a Project,
        options: &SwfExportOptions,
        mut checking: Option<&mut FlaCompatibilityReport>,
    ) -> Result<Cow<'a, Project>, ExportError> {
        if options.publish.scriptless_mode {
            return Ok(Cow::Borrowed(project));
        }
        let resources: HashMap<_, _> = project
            .resources
            .iter()
            .filter_map(|r| external_kind(r).map(|k| (r.path.as_str(), (r, k))))
            .collect();
        if resources.is_empty() {
            return Ok(Cow::Borrowed(project));
        }
        // Select the same code as the bytecode compiler. A skipped foreign
        // script must never cause otherwise unused resources to be deployed.
        let allowed = |lang: ScriptLanguage| {
            lang.is_actionscript()
                && matches!(lang, ScriptLanguage::ActionScript3)
                    == options.publish.profile.is_avm2()
                && project.script_language.is_none_or(|primary| {
                    project
                        .script_disposition_for(
                            primary,
                            project.also_compile_compatible_scripts,
                            lang,
                        )
                        .is_compiled()
                })
        };
        let mut view = Cow::Borrowed(project);
        let mut checked = HashSet::new();
        let mut rewrite = |src: &str,
                           lang: ScriptLanguage|
         -> Result<Option<String>, ExportError> {
            if !allowed(lang) {
                return Ok(None);
            }
            let matches = find_literals(src, &resources);
            if matches.is_empty() {
                return Ok(None);
            }
            if let Some(report) = checking.as_deref_mut() {
                for (_, resource, kind) in matches {
                    if !checked.insert(&resource.path) {
                        continue;
                    }
                    let data = resource.decoded_bundle_slice().map_err(|e| e.to_string());
                    let result = data.and_then(|data| match kind {
                        "wav" | "avi" | "mp4" if options.strict => Err(
                            "Strict SWF export cannot transcode this media. Supply MP3 or FLV."
                                .into(),
                        ),
                        "wav" | "avi" | "mp4" if crate::detect_ffmpeg().is_none() => Err(
                            "Install FFmpeg or supply a player-compatible MP3 or FLV file.".into(),
                        ),
                        "bundle" => {
                            let child =
                                recover_child(data, &resource.path).map_err(|e| e.to_string())?;
                            let child_report = preflight_swf_export(&child, options);
                            if let Some(first) = child_report.items.iter().find(|i| {
                                i.disposition.is_blocking()
                                    || i.code == "swf_skipped_foreign_script"
                            }) {
                                Err(format!(
                                    "Child movie at {} cannot be published. {}",
                                    first.location, first.message
                                ))
                            } else {
                                Ok(())
                            }
                        }
                        _ => Ok(()),
                    });
                    if let Err(reason) = result {
                        report.push(
                            "swf_companion_unavailable",
                            FlaCompatibilityCategory::MediaAndSound,
                            FlaCompatibilityStatus::Blocking,
                            format!("resource:{}", resource.path),
                            format!(
                                "Cannot publish '{}' beside the SWF. {reason}",
                                resource.path
                            ),
                        );
                    }
                }
                return Ok(None);
            }
            let mut out = String::with_capacity(src.len());
            let mut pos = 0;
            for (range, r, kind) in matches {
                if !self.urls.contains_key(&r.path) {
                    let bytes = r.decoded_bundle_slice().map_err(|e| {
                        ExportError::Options(format!("Cannot publish '{}': {e}", r.path))
                    })?;
                    let (ext, output) = match kind {
                        "bundle" => ("swf", self.child(bytes, options, &r.path)?),
                        "wav" | "avi" | "mp4" => {
                            if options.strict {
                                return Err(ExportError::Options(format!(
                                    "Strict SWF export cannot transcode '{}'. Supply MP3 or FLV.",
                                    r.path
                                )));
                            }
                            transcode(bytes, kind, &r.path)?
                        }
                        _ => (kind, bytes.to_vec()),
                    };
                    let filename = format!("nf-{}.{}", crate::sha256_hex(&output), ext);
                    self.files.entry(filename.clone()).or_insert(output);
                    self.urls.insert(r.path.clone(), filename);
                }
                out.push_str(&src[pos..range.start]);
                out.push_str(&self.urls[&r.path]);
                pos = range.end;
            }
            out.push_str(&src[pos..]);
            Ok(Some(out))
        };
        for (i, unit) in project.sources.iter().enumerate() {
            if let Some(s) = rewrite(&unit.source, unit.language)? {
                view.to_mut().sources[i].source = s;
            }
        }
        for (i, symbol) in project.symbols.iter().enumerate() {
            for (j, frame) in symbol.timeline.scripts.iter().enumerate() {
                if let Some(s) = rewrite(&frame.script.source, frame.script.language)? {
                    view.to_mut().symbols[i].timeline.scripts[j].script.source = s;
                }
            }
            for (j, layer) in symbol.timeline.layers.iter().enumerate() {
                if !layer_emitted(layer) {
                    continue;
                }
                for (k, key) in layer.keyframes.iter().enumerate() {
                    for (n, item) in key.elements.iter().enumerate() {
                        for (m, os) in item.scripts.iter().enumerate() {
                            if let Some(s) = rewrite(&os.script.source, os.script.language)? {
                                view.to_mut().symbols[i].timeline.layers[j].keyframes[k].elements
                                    [n]
                                    .scripts[m]
                                    .script
                                    .source = s;
                            }
                        }
                    }
                }
            }
        }
        Ok(view)
    }

    fn child(
        &mut self,
        bytes: &[u8],
        options: &SwfExportOptions,
        path: &str,
    ) -> Result<Vec<u8>, ExportError> {
        let child = recover_child(bytes, path)?;
        let mut nested = Self::default();
        let published = publication_view(&child, options.publish.movie.export_hidden_layers);
        let view = nested.prepare(&published, options)?;
        let prefix = format!(
            "_NF{}_",
            &crate::sha256_hex(&serde_json::to_vec(&child)?)[..16]
        );
        let (bytes, report, bitmap_bytes) =
            compile_movie(&view, &options.publish, options.strict, &prefix, None)
                .map_err(|e| ExportError::Options(format!("Cannot compile child '{path}': {e}")))?;
        if report
            .items
            .iter()
            .any(|i| i.code == "swf_skipped_foreign_script")
        {
            return Err(ExportError::Options(format!(
                "Child '{path}' has scripts outside its selected language. Publish it separately."
            )));
        }
        neoflash_import::verify_swf_publication(&bytes, bitmap_bytes)
            .map_err(|e| ExportError::RoundTripVerification(format!("Child '{path}': {e}")))?;
        self.files.extend(nested.files);
        Ok(bytes)
    }

    pub(super) fn publish(
        self,
        dest: &Path,
        bytes: &[u8],
        report: &mut FlaCompatibilityReport,
        sizes: Option<&str>,
    ) -> Result<(), ExportError> {
        if self.files.is_empty() && sizes.is_none() {
            return Ok(crate::atomic_write(dest, bytes)?);
        }
        let parent = dest.parent().unwrap_or_else(|| Path::new("."));
        let mut staged = Vec::new();
        let mut guards = Vec::new();
        if let Some(text) = sizes {
            let path = size_report::destination(dest)?;
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && self.files.keys().any(|key| key.eq_ignore_ascii_case(name))
            {
                return Err(ExportError::Options(
                    "SWF size report collides with a companion file.".into(),
                ));
            }
            let tmp = crate::reserve_temp_file(&path, text.as_bytes())?;
            guards.push(crate::TemporaryPathGuard::new(tmp.clone()));
            staged.push((tmp, path));
        }
        for (name, data) in self.files {
            let path = parent.join(&name);
            if dest
                .file_name()
                .and_then(|v| v.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case(&name))
            {
                return Err(ExportError::Options(
                    "SWF destination collides with one of its companion files.".into(),
                ));
            }
            match fs::symlink_metadata(&path) {
                Ok(m)
                    if m.is_file() && m.len() == data.len() as u64 && fs::read(&path)? == data =>
                {
                    continue;
                }
                Ok(_) => {
                    return Err(ExportError::Options(format!(
                        "Refusing to overwrite an unrelated file at '{}'.",
                        path.display()
                    )));
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            }
            let tmp = crate::reserve_temp_file(&path, &data)?;
            guards.push(crate::TemporaryPathGuard::new(tmp.clone()));
            staged.push((tmp, path));
        }
        let tmp = crate::reserve_temp_file(dest, bytes)?;
        guards.push(crate::TemporaryPathGuard::new(tmp.clone()));
        staged.push((tmp, dest.to_owned()));
        crate::commit_staged_files_atomically(&staged)?;
        for (src, name) in self.urls {
            report.push(
                "swf_linked_resource",
                FlaCompatibilityCategory::MediaAndSound,
                FlaCompatibilityStatus::Converted,
                format!("resource:{src}"),
                format!("Deploy '{name}' beside the SWF for requests to '{src}'."),
            );
        }
        Ok(())
    }
}

fn transcode(bytes: &[u8], kind: &str, path: &str) -> Result<(&'static str, Vec<u8>), ExportError> {
    use std::{
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let error = |why: &str| {
        ExportError::Options(format!("Cannot convert '{path}' for SWF playback. {why}"))
    };
    let ffmpeg = crate::detect_ffmpeg()
        .ok_or_else(|| error("Install FFmpeg or supply a player-compatible MP3 or FLV file."))?;
    let dir = tempfile::tempdir()?;
    let input = dir.path().join("input");
    let output = dir.path().join("output");
    fs::write(&input, bytes)?;
    let audio = kind == "wav";
    let ext = if audio { "mp3" } else { "flv" };
    // Force a local demuxer. No resource URL, path, playlist, codec options or
    // output names from a document are passed to the subprocess.
    let mut cmd = Command::new(ffmpeg);
    cmd.args([
        "-nostdin",
        "-hide_banner",
        "-loglevel",
        "error",
        "-protocol_whitelist",
        "file",
        "-f",
        if kind == "mp4" { "mov" } else { kind },
        "-i",
    ])
    .arg(input)
    .args(["-map_metadata", "-1", "-threads", "1"]);
    if audio {
        cmd.args(["-map", "0:a:0", "-vn", "-id3v2_version", "0"]);
    } else {
        cmd.args([
            "-map", "0:v:0", "-map", "0:a:0?", "-c:v", "flv", "-q:v", "3", "-pix_fmt", "yuv420p",
        ]);
    }
    const LIMIT: u64 = 128 * 1024 * 1024;
    let mut process = cmd
        .args([
            "-c:a",
            "libmp3lame",
            "-ar",
            "44100",
            "-ac",
            "2",
            "-b:a",
            "160k",
            "-f",
            ext,
        ])
        .arg(&output)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = process.try_wait()? {
            if !status.success() {
                return Err(error(
                    "FFmpeg could not decode the bundled media or encode it as MP3 or FLV.",
                ));
            }
            break;
        }
        if start.elapsed() > Duration::from_secs(120)
            || fs::metadata(&output).is_ok_and(|m| m.len() > LIMIT)
        {
            let _ = process.kill();
            let _ = process.wait();
            return Err(error("Conversion exceeded 120 seconds or 128 MiB."));
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    if !(1..=LIMIT).contains(&fs::metadata(&output)?.len()) {
        return Err(error("No usable output within the 128 MiB limit."));
    }
    let data = fs::read(output)?;
    if (!audio && !data.starts_with(b"FLV"))
        || (audio && !data.starts_with(b"ID3") && !data.starts_with(&[0xff]))
    {
        return Err(error("FFmpeg produced an unexpected media format."));
    }
    Ok((ext, data))
}
