//! Materialize bundled resources loaded by a movie. SWF's network APIs cannot
//! resolve the author's in-memory library. Only rewrite complete literal URL
//! arguments backed by that library, never source strings in general.
use super::*;
use neoflash_core::{MAX_BUNDLE_RESOURCE_TOTAL_BYTES, MAX_BUNDLE_RESOURCES, ResourceUnit};
use std::borrow::Cow;
use std::fs;

#[derive(Default)]
pub(super) struct Companions {
    check_only: bool,
    files: BTreeMap<String, Vec<u8>>,
    // A logical path belongs to its containing library. Sibling movies may
    // both include "data.xml" without sharing its contents.
    urls: BTreeMap<Vec<String>, String>,
    active: Vec<Vec<String>>,
    output_bytes: usize,
    dynamic_loaders: BTreeSet<(String, String)>,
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
                .is_ok_and(|b| bundle_json(b).is_some()) =>
        {
            Some("bundle")
        }
        _ => None,
    }
}

fn bundle_json(bytes: &[u8]) -> Option<&[u8]> {
    Some(
        bytes
            .trim_ascii_start()
            .strip_prefix(b"globalThis.NeoFlashBundle")?
            .trim_ascii_start()
            .strip_prefix(b"=")?
            .trim_ascii_start(),
    )
}

// Bound both the call stack and the graph, including sibling bundles that
// refer to each other through their containing project's resource library.
const MAX_CHILD_DEPTH: usize = 16;

struct Library<'a> {
    parent: Option<(&'a Library<'a>, &'a str)>,
    resources: HashMap<&'a str, (&'a ResourceUnit, &'static str)>,
}

struct Link<'a> {
    library: &'a Library<'a>,
    resource: &'a ResourceUnit,
    kind: &'static str,
}

impl<'a> Library<'a> {
    fn new(project: &'a Project, parent: Option<(&'a Self, &'a str)>) -> Self {
        let resources = project
            .resources
            .iter()
            .filter_map(|r| external_kind(r).map(|k| (r.path.as_str(), (r, k))))
            .collect();
        Self { parent, resources }
    }

    fn key(&self, path: &str) -> Vec<String> {
        let mut key = vec![path.to_owned()];
        let mut scope = self;
        while let Some((parent, bundle_path)) = scope.parent {
            key.push(bundle_path.to_owned());
            scope = parent;
        }
        key.reverse();
        key
    }

    // Only resolve paths inside the in-memory resource libraries. A child
    // uses its own files first, then paths relative to its published folder.
    fn resolve(&self, method: &str, path: &str) -> Option<Link<'_>> {
        if path.is_empty() || path.starts_with('/') || path.contains([':', '\\']) {
            return None;
        }
        let mut relative = path.to_owned();
        let mut scope = self;
        loop {
            if let Some(key) = local_path(&relative) {
                let mut hit = scope.resources.get(key.as_str());
                if hit.is_none()
                    && let Some(base) = key.strip_suffix("index.html")
                    && (base.is_empty() || base.ends_with('/'))
                {
                    hit = scope
                        .resources
                        .get(format!("{base}bundle.js").as_str())
                        .filter(|(_, kind)| *kind == "bundle");
                }
                if let Some(&(resource, kind)) = hit {
                    return is_loader(method, kind).then_some(Link {
                        library: scope,
                        resource,
                        kind,
                    });
                }
            }
            let (parent, bundle_path) = scope.parent?;
            if let Some((dir, _)) = bundle_path.rsplit_once('/') {
                relative = format!("{dir}/{relative}");
            }
            scope = parent;
        }
    }
}

fn local_path(path: &str) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(part),
        }
    }
    if path.ends_with('/') {
        parts.push("bundle.js");
    }
    Some(parts.join("/"))
}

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

struct Request<'a> {
    range: std::ops::Range<usize>,
    link: Link<'a>,
    suffix: String,
}

// The compiler lexer distinguishes literal arguments (including string +
// string) from comments, quoted examples and dynamic expressions.
fn find_literals<'a>(
    source: &str,
    library: &'a Library<'a>,
    mut dynamic: impl FnMut(&str),
) -> Vec<Request<'a>> {
    let mut found = Vec::new();
    if !source.contains("loadMovie")
        && !source.contains("loadClip")
        && ((library.parent.is_none() && library.resources.is_empty())
            || !source.contains(['\'', '"']))
    {
        return found;
    }
    let Ok((tokens, offsets)) = tokenize_swf_script_with_offsets(source) else {
        return found;
    };
    for (i, win) in tokens.windows(3).enumerate() {
        let [SwfToken::Ident(method), SwfToken::LParen, arg] = win else {
            continue;
        };
        let movie = matches!(method.as_str(), "loadMovie" | "loadMovieNum" | "loadClip");
        if !movie
            && !matches!(
                method.as_str(),
                "load" | "loadVariables" | "loadVariablesNum" | "loadSound" | "play" | "URLRequest"
            )
        {
            continue;
        }
        let SwfToken::Str(first) = arg else {
            if movie
                && !matches!(arg, SwfToken::RParen)
                && !(i > 0 && matches!(&tokens[i-1], SwfToken::Ident(id) if id == "function"))
            {
                dynamic(method);
            }
            continue;
        };
        let mut value = first.clone();
        let mut end = i + 3;
        while let [SwfToken::Plus, SwfToken::Str(part), ..] = &tokens[end..] {
            value.push_str(part);
            end += 2;
        }
        if !matches!(tokens.get(end), Some(SwfToken::RParen | SwfToken::Comma)) {
            if movie {
                dynamic(method);
            }
            continue;
        }
        let (path, suffix) = value.split_at(value.find(['?', '#']).unwrap_or(value.len()));
        if let Some(link) = library.resolve(method, path) {
            found.push(Request {
                range: offsets[i + 2]..offsets[end],
                link,
                suffix: suffix.to_owned(),
            });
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
    let raw = std::str::from_utf8(bundle_json(bytes).ok_or_else(|| {
        ExportError::Options(format!("Invalid child bundle header in '{path}'."))
    })?)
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
    let mut companions = Companions {
        check_only: true,
        ..Default::default()
    };
    if let Err(error) = companions.prepare(project, &options) {
        let location = companions
            .active
            .last()
            .map(|key| format!("resource:{}", key.join(" → ")))
            .unwrap_or_else(|| "project.resources".into());
        report.push(
            "swf_companion_unavailable",
            FlaCompatibilityCategory::MediaAndSound,
            FlaCompatibilityStatus::Blocking,
            location,
            error.to_string(),
        );
    }
    companions.report_dynamic_loaders(report);
}

impl Companions {
    fn report_dynamic_loaders(&self, report: &mut FlaCompatibilityReport) {
        for (location, method) in &self.dynamic_loaders {
            report.push(
                "swf_dynamic_movie_url",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Omitted,
                location,
                format!(
                    "{method} resolves its URL at runtime. Automatic packaging was skipped for this request. Deploy the requested movies separately or use literal paths to bundled resources."
                ),
            );
        }
    }

    pub(super) fn prepare<'a>(
        &mut self,
        project: &'a Project,
        options: &SwfExportOptions,
    ) -> Result<Cow<'a, Project>, ExportError> {
        self.prepare_inner(project, options, &Library::new(project, None))
            .map_err(|error| {
                if self.active.is_empty() {
                    return error;
                }
                let chain = self
                    .active
                    .iter()
                    .filter_map(|key| key.last().map(String::as_str))
                    .collect::<Vec<_>>()
                    .join(" → ");
                ExportError::Options(format!("Cannot publish '{chain}' beside the SWF. {error}"))
            })
    }

    fn prepare_inner<'a>(
        &mut self,
        project: &'a Project,
        options: &SwfExportOptions,
        library: &Library,
    ) -> Result<Cow<'a, Project>, ExportError> {
        if options.publish.scriptless_mode {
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
        let mut rewrite = |src: &str,
                           lang: ScriptLanguage,
                           location: &str|
         -> Result<Option<String>, ExportError> {
            if !allowed(lang) {
                return Ok(None);
            }
            // The slim HTML packager replaces longer sources with dispatch
            // keys. A key alone would compile as an empty ActionScript.
            if library.parent.is_some()
                && src
                    .strip_prefix("/*nf:")
                    .and_then(|s| s.strip_suffix("*/"))
                    .is_some_and(|index| index.parse::<usize>().is_ok())
            {
                return Err(ExportError::Options(format!(
                    "Missing ActionScript source at {location}. Republish the child bundle with minification disabled or supply its compiled SWF."
                )));
            }
            let matches = find_literals(src, library, |method| {
                self.dynamic_loaders
                    .insert((library.key(location).join(" → "), method.to_owned()));
            });
            if matches.is_empty() {
                return Ok(None);
            }
            let mut out = String::new();
            let mut pos = 0;
            for Request {
                range,
                link,
                suffix,
            } in matches
            {
                let filename = self.visit(link, options)?;
                if self.check_only {
                    continue;
                }
                out.push_str(&src[pos..range.start]);
                out.push_str(&serde_json::to_string(&format!("{filename}{suffix}"))?);
                pos = range.end;
            }
            if self.check_only {
                return Ok(None);
            }
            out.push_str(&src[pos..]);
            Ok(Some(out))
        };
        for (i, unit) in project.sources.iter().enumerate() {
            if let Some(s) = rewrite(&unit.source, unit.language, &unit.path)? {
                view.to_mut().sources[i].source = s;
            }
        }
        for (i, symbol) in project.symbols.iter().enumerate() {
            for (j, frame) in symbol.timeline.scripts.iter().enumerate() {
                if let Some(s) = rewrite(
                    &frame.script.source,
                    frame.script.language,
                    &format!(
                        "symbol:{}/frame:{}",
                        symbol.id,
                        frame.frame.saturating_add(1)
                    ),
                )? {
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
                            if let Some(s) = rewrite(
                                &os.script.source,
                                os.script.language,
                                &format!(
                                    "symbol:{}/layer:{}/frame:{}/object:{}",
                                    symbol.id,
                                    layer.id,
                                    key.frame.saturating_add(1),
                                    item.id
                                ),
                            )? {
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

    fn visit(&mut self, link: Link, options: &SwfExportOptions) -> Result<String, ExportError> {
        let key = link.library.key(&link.resource.path);
        if let Some(filename) = self.urls.get(&key) {
            return Ok(filename.clone());
        }
        if self.active.contains(&key) {
            return Err(ExportError::Options(format!(
                "Cyclic movie request to '{}'.",
                key.join(" → ")
            )));
        }
        if self.active.len() >= MAX_CHILD_DEPTH && link.kind == "bundle" {
            return Err(ExportError::Options(format!(
                "Child movie nesting exceeds {MAX_CHILD_DEPTH} levels at '{}'.",
                key.join(" → ")
            )));
        }
        if self.active.len() + self.urls.len() >= MAX_BUNDLE_RESOURCES {
            return Err(ExportError::Options(format!(
                "SWF publication exceeds {MAX_BUNDLE_RESOURCES} linked resources."
            )));
        }
        self.active.push(key.clone());
        // Stop on the first failure, retaining the complete dependency
        // chain for diagnostics in both preflight and file publication.
        let name = self.materialize(link, options)?;
        self.active.pop();
        self.urls.insert(key, name.clone());
        Ok(name)
    }

    fn materialize(
        &mut self,
        link: Link,
        options: &SwfExportOptions,
    ) -> Result<String, ExportError> {
        let path = &link.resource.path;
        let bytes = link
            .resource
            .decoded_bundle_slice()
            .map_err(|e| ExportError::Options(e.to_string()))?;
        let (ext, output) = match link.kind {
            "bundle" => {
                let child = recover_child(bytes, path)?;
                let published =
                    publication_view(&child, options.publish.movie.export_hidden_layers);
                let child_library = Library::new(&published, Some((link.library, path)));
                if self.check_only {
                    let report = preflight::preflight_swf_publish_inner(
                        &published,
                        &options.publish,
                        options.strict,
                    );
                    if let Some(first) = report.items.iter().find(|i| {
                        i.disposition.is_blocking() || i.code == "swf_skipped_foreign_script"
                    }) {
                        return Err(ExportError::Options(format!(
                            "Child movie at {} cannot be published. {}",
                            first.location, first.message
                        )));
                    }
                    self.prepare_inner(&published, options, &child_library)?;
                    return Ok(String::new());
                }
                let view = self.prepare_inner(&published, options, &child_library)?;
                let prefix = format!(
                    "_NF{}_",
                    &crate::sha256_hex(&serde_json::to_vec(&*view)?)[..16]
                );
                let (movie, report, bitmap_bytes) =
                    compile_movie(&view, &options.publish, options.strict, &prefix, None)?;
                if report
                    .items
                    .iter()
                    .any(|i| i.code == "swf_skipped_foreign_script")
                {
                    return Err(ExportError::Options(format!(
                        "Child '{path}' has scripts outside its selected language. Publish it separately."
                    )));
                }
                neoflash_import::verify_swf_publication(&movie, bitmap_bytes).map_err(|e| {
                    ExportError::RoundTripVerification(format!("Child '{path}': {e}"))
                })?;
                ("swf", movie)
            }
            "wav" | "avi" | "mp4" => {
                if options.strict {
                    return Err(ExportError::Options(format!(
                        "Strict SWF export cannot transcode '{path}'. Supply MP3 or FLV."
                    )));
                }
                if self.check_only {
                    if crate::detect_ffmpeg().is_none() {
                        return Err(ExportError::Options(
                            "Install FFmpeg or supply a player-compatible MP3 or FLV file.".into(),
                        ));
                    }
                    return Ok(String::new());
                }
                transcode(bytes, link.kind, path)?
            }
            _ if self.check_only => return Ok(String::new()),
            _ => (link.kind, bytes.to_vec()),
        };
        let filename = format!("nf-{}.{}", crate::sha256_hex(&output), ext);
        if !self.files.contains_key(&filename) {
            self.output_bytes = self.output_bytes.saturating_add(output.len());
            if self.output_bytes > MAX_BUNDLE_RESOURCE_TOTAL_BYTES {
                return Err(ExportError::Options(
                    "SWF linked files exceed the 512 MiB project resource budget.".into(),
                ));
            }
            self.files.insert(filename.clone(), output);
        }
        Ok(filename)
    }

    pub(super) fn publish(
        self,
        dest: &Path,
        bytes: &[u8],
        report: &mut FlaCompatibilityReport,
        sizes: Option<&str>,
    ) -> Result<(), ExportError> {
        self.report_dynamic_loaders(report);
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
        for (key, name) in self.urls {
            let src = key.join(" → ");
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

#[cfg(test)]
mod tests;
