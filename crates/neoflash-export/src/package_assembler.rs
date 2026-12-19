//! HTML5 package preparation, media staging, bundle assembly, module rendering, and HTML shell generation.

use super::*;
use neoflash_core::{ResourceUnit, ResourceVideoSource, VideoDeploymentMode};
use std::collections::{BTreeMap, HashMap};

/// The compiled project and runtime files every size level starts from.
pub(crate) struct Prepared {
    pub(crate) program: neoflash_script::ProjectProgram,
    pub(crate) scripts: Vec<CompiledScript>,
    pub(crate) published: Project,
    pub(crate) scenes: Vec<SceneRange>,
    pub(crate) fonts: FontBundle,
    pub(crate) local_files: BTreeMap<String, String>,
    pub(crate) swf_video_proxies: BTreeMap<String, neoflash_core::swf_video::VideoProxies>,
    pub(crate) external_videos: Vec<neoflash_core::ExternalVideoAsset>,
    pub(crate) sequence_pack_atlas: bool,
    pub(crate) resource_aliases: std::collections::BTreeMap<String, String>,
    pub(crate) warnings: Vec<String>,
    pub(crate) bindings: String,
    pub(crate) wasm: Vec<u8>,
    pub(crate) runtime_id: String,
}

/// An assembled package: files in write order (index.html last) and what went into them.
pub(crate) struct Package {
    pub(crate) files: Vec<(String, Vec<u8>)>,
    pub(crate) level: SizeLevel,
    pub(crate) omitted: Vec<&'static str>,
    pub(crate) wasm_bytes: usize,
    pub(crate) runtime_js_bytes: usize,
    pub(crate) inline_js_gzip: Option<usize>,
    /// Scripts, content, resources and fonts inside `bundle.js`, each compressed on its own.
    pub(crate) embedded: Vec<SizePart>,
    pub(crate) load_summary: LoadSummary,
    pub(crate) size_report: String,
    pub(crate) warnings: Vec<String>,
}

pub(crate) fn reserved_publish_path(path: &str) -> bool {
    const GENERATED: &[&str] = &[
        MARKER,
        BINDINGS_FILE,
        AS_INTRINSICS_FILE,
        WASM_FALLBACK_FILE,
        WASM_FILE,
        RUNTIME_ID_FILE,
        NOTICES_FILE,
        "runtime.js",
        "bundle.js",
        "bundle.js.map",
        MODULE_FILE,
        "sprite_sheet.png",
        "sprite_sheet.json",
        "assets/sprite_sheet.png",
        "assets/sprite_sheet.json",
        "README.txt",
        "index.html",
    ];
    GENERATED
        .iter()
        .any(|name| package_paths_collide(path, name))
        || HOST_MODULES
            .iter()
            .any(|(name, _)| package_paths_collide(path, name))
}

pub(crate) fn package_paths_collide(left: &str, right: &str) -> bool {
    fn component_descendant(path: &str, ancestor: &str) -> bool {
        path.len() > ancestor.len()
            && path.starts_with(ancestor)
            && path.as_bytes().get(ancestor.len()) == Some(&b'/')
    }

    let left = left.to_lowercase();
    let right = right.to_lowercase();
    left == right || component_descendant(&left, &right) || component_descendant(&right, &left)
}

pub(crate) fn windows_device_name(name: &str) -> bool {
    let base = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_uppercase();
    matches!(
        base.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || base
        .strip_prefix("COM")
        .or_else(|| base.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

pub(crate) fn validate_portable_path_component(component: &str) -> Result<(), String> {
    if component.is_empty() || matches!(component, "." | "..") {
        return Err("path component must not be empty, '.' or '..'".into());
    }
    if component.ends_with([' ', '.']) {
        return Err("path component must not end in a space or dot".into());
    }
    if component.chars().any(|character| {
        character.is_control()
            || matches!(
                character,
                '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*'
            )
    }) {
        return Err("path component contains characters forbidden on Windows".into());
    }
    if component.len() > 255 || component.encode_utf16().count() > 255 {
        return Err("path component exceeds portable filesystem limits".into());
    }
    if windows_device_name(component) {
        return Err("path component is a reserved Windows device name".into());
    }
    Ok(())
}

pub(crate) fn validate_package_relative_path(name: &str) -> Result<(), ExportError> {
    neoflash_core::validate_external_video_path(name).map_err(|reason| {
        ExportError::Options(format!("invalid package file path '{name}': {reason}"))
    })?;
    for component in name.split('/') {
        validate_portable_path_component(component).map_err(|reason| {
            ExportError::Options(format!("invalid package file path '{name}': {reason}"))
        })?;
    }
    if name.eq_ignore_ascii_case(MARKER) {
        return Err(ExportError::Options(format!(
            "package file '{name}' collides with the NeoFlash ownership marker"
        )));
    }
    Ok(())
}

pub(crate) fn validate_package_path_set<'a>(
    names: impl IntoIterator<Item = &'a str>,
) -> Result<(), ExportError> {
    let mut validated: Vec<&str> = Vec::new();
    for name in names {
        validate_package_relative_path(name)?;
        if let Some(previous) = validated
            .iter()
            .find(|previous| package_paths_collide(name, previous))
        {
            return Err(ExportError::Options(format!(
                "package paths '{previous}' and '{name}' collide by name or file/directory prefix"
            )));
        }
        validated.push(name);
    }
    Ok(())
}

pub(crate) fn validate_package_file_names(files: &[(String, Vec<u8>)]) -> Result<(), ExportError> {
    validate_package_path_set(files.iter().map(|(name, _)| name.as_str()))
}

pub(crate) fn read_runtime(runtime_dir: &Path) -> Result<(String, Vec<u8>), ExportError> {
    let bindings_path = runtime_dir.join(BINDINGS_FILE);
    let wasm_path = runtime_dir.join(WASM_FILE);
    let bindings = fs::read_to_string(&bindings_path)
        .map_err(|_| ExportError::MissingRuntime(bindings_path.display().to_string()))?;
    if !bindings.contains("NeoFlashWasm") {
        return Err(ExportError::MissingRuntime(
            "bindings must use --target no-modules --no-modules-global NeoFlashWasm".into(),
        ));
    }
    let wasm = fs::read(&wasm_path)
        .map_err(|_| ExportError::MissingRuntime(wasm_path.display().to_string()))?;
    if !wasm.starts_with(b"\0asm") {
        return Err(ExportError::MissingRuntime(
            "invalid WebAssembly header".into(),
        ));
    }
    Ok((bindings, wasm))
}

pub(crate) fn shared_runtime_id(bindings: &str, wasm: &[u8]) -> String {
    let mut parts: Vec<&[u8]> = vec![
        bindings.as_bytes(),
        wasm,
        HOST.as_bytes(),
        AS_INTRINSICS.as_bytes(),
    ];
    parts.extend(HOST_MODULES.iter().map(|(_, source)| source.as_bytes()));
    publish::runtime_id(&parts)
}

pub(crate) fn prepare(
    project: &Project,
    runtime_dir: &Path,
    font_policy: FontExportPolicy,
    audio_policy: AudioExportPolicy,
) -> Result<Prepared, ExportError> {
    prepare_with_config(project, runtime_dir, font_policy, audio_policy, None)
}

/// The web player accepts both authored scenes and a flattened movie. Its
/// loader validates the serialized project before joining scenes. Combining
/// mutually exclusive layers up front can exceed the per-scene expansion limit.
pub(crate) fn html_project_with_ranges(project: &Project) -> (Project, Vec<SceneRange>) {
    let (flat, ranges) = neoflash_core::flatten_scenes_with_ranges(project);
    let total_frames: u64 = if project.scenes.len() > 1 {
        project
            .scenes
            .iter()
            .filter_map(|id| project.symbol(id))
            .map(|s| u64::from(s.timeline.frame_count))
            .sum()
    } else {
        project
            .symbol(&project.root)
            .map_or(0, |s| u64::from(s.timeline.frame_count))
    };
    let flat_issues = neoflash_core::validate(&flat);
    let only_combined_scene_caps = !flat_issues.is_empty()
        && total_frames <= 1_000_000
        && flat_issues.iter().all(|issue| {
            issue.message.contains("expanded scene may exceed")
                || issue.message.contains("guide count exceeds")
                || issue.message.contains("layer count")
                || issue.message.contains("authored element records")
        });
    if ranges.len() > 1 && only_combined_scene_caps {
        (project.clone(), ranges)
    } else {
        (flat, ranges)
    }
}

pub(crate) fn prepare_with_config(
    project: &Project,
    runtime_dir: &Path,
    font_policy: FontExportPolicy,
    audio_policy: AudioExportPolicy,
    config: Option<&HtmlPublishConfig>,
) -> Result<Prepared, ExportError> {
    let issues = neoflash_core::validate(project);
    if !issues.is_empty() {
        return Err(ExportError::InvalidProject(format!("{issues:?}")));
    }
    if project.scenes.len() > 1 {
        let total_frames: u64 = project
            .scenes
            .iter()
            .filter_map(|id| project.symbol(id))
            .map(|s| u64::from(s.timeline.frame_count))
            .sum();
        if total_frames > 1_000_000 {
            return Err(ExportError::InvalidProject(
                "combined scenes exceed 1000000 frames".into(),
            ));
        }
    }
    let program = neoflash_script::compile_project(project).map_err(|errors| {
        ExportError::Scripts(
            errors
                .into_iter()
                .map(|error| error.to_string())
                .collect::<Vec<_>>()
                .join("\n"),
        )
    })?;
    // Scripts compile from the authored scenes so diagnostics name the scene
    // and its own frame; flattening keeps every script source unchanged.
    let scripts = compile_scripts(project, &program)?;
    let (published, scenes) = html_project_with_ranges(project);
    let (bindings, wasm) = read_runtime(runtime_dir)?;
    let mut published = publishable(&published).unwrap_or(published);
    published.apply_publish_layer_visibility();
    let mut seq_warnings = Vec::new();
    let mut sequence_pack_atlas = false;
    if let Some(cfg) = config {
        let (pack_atlas, warnings) =
            apply_sequence_publish_policy(&mut published, cfg.sequence_policy);
        sequence_pack_atlas = pack_atlas;
        seq_warnings = warnings;
    }
    let mut local_files =
        standalone::read_local_files(config.and_then(|c| c.asset_root.as_deref()))?;
    if config.is_some_and(|c| c.single_file) {
        standalone::embed_videos(&mut published, &mut local_files, &mut seq_warnings)?;
    }
    for res in &published.resources {
        if local_files.remove(&res.path).is_some() {
            seq_warnings.push(format!(
                "Local asset '{}' already exists in the project. Using the project version.",
                res.path
            ));
        }
    }
    let (avi_warnings, mut resource_aliases) = transcode_avi_resources_for_html5(&mut published);
    // Keep requests for original AVI/FLV filenames working after conversion, including
    // URLs composed at run time, without adding the whole folder to the project model.
    standalone::convert_local_video(
        &mut local_files,
        &published,
        &mut resource_aliases,
        &mut seq_warnings,
    )?;
    let external_videos = neoflash_core::try_strip_non_embedded_video_bytes(&mut published)
        .map_err(|e| ExportError::InvalidProject(e.to_string()))?;
    let fonts = apply_font_policy(&mut published, font_policy);
    if matches!(
        font_policy,
        FontExportPolicy::Embed | FontExportPolicy::Subset
    ) {
        // `fonts.css_rules` carries the single canonical `@font-face` base64 payload (`IO-64`);
        // retain lightweight font descriptors (`id`, `path`, `media_type`) without duplicating SFNT/WOFF bytes.
        for res in &mut published.resources {
            if is_font_resource(res) {
                res.data_base64 = neoflash_core::ResourcePayload::empty();
            }
        }
    }
    apply_audio_policy(&mut published, audio_policy)?;
    let default_jpeg_q = config.map(|c| c.jpeg_quality).unwrap_or(80);
    let (_, bitmap_warnings) = apply_bitmap_export_settings(&mut published, default_jpeg_q);
    let runtime_id = shared_runtime_id(&bindings, &wasm);
    let mut warnings = export_warnings(project);
    let swf_video_proxies =
        prepare_swf_video_proxies(&published.resources, &local_files, &mut warnings);
    if config.is_some_and(|c| c.render_mode == HtmlRenderMode::Dom)
        && project.html_render_mode() != HtmlRenderMode::Dom
    {
        warnings.extend(dom_publish_diagnostics(project));
    }
    warnings.extend(avi_warnings);
    warnings.extend(seq_warnings);
    warnings.extend(bitmap_warnings);
    if font_policy == FontExportPolicy::Subset {
        for stats in &fonts.subset_stats {
            if !stats.subset_applied
                && let Some(diagnostic) = &stats.diagnostic
            {
                warnings.push(format!("Font '{}': {}", stats.family, diagnostic));
            }
        }
    }
    warnings.extend(fonts.outline_diagnostics.clone());
    Ok(Prepared {
        program,
        scripts,
        published,
        scenes,
        fonts,
        local_files,
        swf_video_proxies,
        external_videos,
        sequence_pack_atlas,
        resource_aliases,
        warnings,
        bindings,
        wasm,
        runtime_id,
    })
}

pub(crate) fn transcode_avi_resources_for_html5(
    project: &mut Project,
) -> (Vec<String>, std::collections::BTreeMap<String, String>) {
    let mut warnings = Vec::new();
    let ffmpeg = video::detect_ffmpeg();
    let (resource_limit, total_limit) = if project.is_large_bundle() {
        (
            neoflash_core::MAX_BUNDLE_RESOURCE_BYTES,
            neoflash_core::MAX_BUNDLE_RESOURCE_TOTAL_BYTES,
        )
    } else {
        (
            neoflash_core::MAX_RESOURCE_BYTES,
            neoflash_core::MAX_RESOURCE_TOTAL_BYTES,
        )
    };
    let mut available =
        total_limit.saturating_sub(project.resources.iter().map(ResourceUnit::byte_len).sum());
    let mut path_renames: std::collections::BTreeMap<String, String> =
        std::collections::BTreeMap::new();
    let mut used_paths_lower: std::collections::HashSet<String> = project
        .resources
        .iter()
        .map(|r| r.path.to_ascii_lowercase())
        .collect();
    for resource in &mut project.resources {
        let is_avi_mime = resource.media_type.eq_ignore_ascii_case("video/x-msvideo")
            || resource.media_type.eq_ignore_ascii_case("video/avi");
        let is_flv_mime = resource.media_type.eq_ignore_ascii_case("video/x-flv")
            || resource.media_type.eq_ignore_ascii_case("video/flv");
        let Ok(raw_bytes) = resource.decoded_bundle_slice() else {
            continue;
        };
        if raw_bytes.is_empty() {
            continue;
        }
        if (is_flv_mime || is_avi_mime)
            && let Some(mime) = native_video_mime(raw_bytes)
        {
            resource.media_type = mime.to_owned();
            continue;
        }
        let is_avi = is_avi_mime || neoflash_core::is_avi_bytes(raw_bytes);
        let is_flv =
            !is_avi && (is_flv_mime || neoflash_core::timeline_video::is_flv_bytes(raw_bytes));
        if !is_avi && !is_flv {
            continue;
        }
        let Some(ffmpeg_bin) = ffmpeg.as_ref() else {
            if is_flv {
                warnings.push(format!(
                    "FLV video '{}' kept in FLV container (install ffmpeg for H.264 MP4 / VP9 WebM HTML5 transcoding).",
                    resource.path
                ));
            } else {
                warnings.push(format!(
                    "AVI video '{}' kept in RIFF/AVI container (install ffmpeg for H.264 MP4 transcoding; MJPEG/PNG/RGB AVI plays via Canvas fallback).",
                    resource.path
                ));
            }
            continue;
        };
        let use_webm_alpha = is_flv && neoflash_core::timeline_video::flv_has_vp6a_alpha(raw_bytes);
        static AVI_TEMP_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = AVI_TEMP_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp_dir = std::env::temp_dir().join(format!(
            "neoflash-avi-transcode-{}-{nonce}-{seq}",
            std::process::id()
        ));
        if let Err(error) = fs::create_dir(&temp_dir) {
            warnings.push(format!(
                "Could not stage video '{}' for transcoding: {error}. Preserving original container.",
                resource.path
            ));
            continue;
        }
        let _cleanup = TemporaryPathGuard::new(temp_dir.clone());
        let in_path = temp_dir.join(if is_flv { "input.flv" } else { "input.avi" });
        let (target_ext, target_mime) = if use_webm_alpha {
            ("webm", "video/webm")
        } else {
            ("mp4", "video/mp4")
        };
        let out_path = temp_dir.join(format!("output.{target_ext}"));
        let output_limit = resource_limit.min(available + raw_bytes.len());
        let transcoded = fs::write(&in_path, raw_bytes).ok().and_then(|()| {
            let mut cmd = std::process::Command::new(ffmpeg_bin);
            video::configure_media_subprocess_command(&mut cmd, ffmpeg_bin);
            cmd.args([
                "-y",
                "-nostdin",
                "-hide_banner",
                "-loglevel",
                "error",
                "-protocol_whitelist",
                "file",
                "-f",
                if is_flv { "flv" } else { "avi" },
            ]);
            cmd.arg("-i").arg(&in_path);
            if use_webm_alpha {
                cmd.args([
                    "-c:v",
                    "libvpx-vp9",
                    "-b:v",
                    "0",
                    "-crf",
                    "30",
                    "-pix_fmt",
                    "yuva420p",
                    "-c:a",
                    "libopus",
                    "-ar",
                    "48000",
                    "-b:a",
                    "128k",
                ]);
            } else {
                cmd.args([
                    "-vf",
                    "scale=trunc(iw/2)*2:trunc(ih/2)*2",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "veryfast",
                    "-pix_fmt",
                    "yuv420p",
                    "-movflags",
                    "+faststart",
                    "-c:a",
                    "aac",
                    "-ar",
                    "44100",
                    "-b:a",
                    "128k",
                ]);
            }
            let status = cmd.arg(&out_path).status().ok()?;
            if status.success() {
                video::read_bounded_video_file_with_limit(&out_path, &resource.path, output_limit)
                    .ok()
            } else {
                None
            }
        });
        if let Some(out_bytes) = transcoded
            && !out_bytes.is_empty()
        {
            available = available + raw_bytes.len() - out_bytes.len();
            let old_path = resource.path.clone();
            used_paths_lower.remove(&old_path.to_ascii_lowercase());
            let stem = old_path
                .strip_suffix(".avi")
                .or_else(|| old_path.strip_suffix(".AVI"))
                .or_else(|| old_path.strip_suffix(".flv"))
                .or_else(|| old_path.strip_suffix(".FLV"))
                .unwrap_or(&old_path);
            let mut next_path = format!("{stem}.{target_ext}");
            let mut seq = 2usize;
            while next_path != old_path
                && (used_paths_lower.contains(&next_path.to_ascii_lowercase())
                    || path_renames.values().any(|v| v == &next_path))
            {
                next_path = format!("{stem}-{seq}.{target_ext}");
                seq += 1;
            }
            used_paths_lower.insert(next_path.to_ascii_lowercase());
            path_renames.insert(old_path, next_path.clone());
            resource.path = next_path;
            resource.media_type = target_mime.to_owned();
            resource.data_base64 = neoflash_core::ResourcePayload::from_bytes(out_bytes);
        } else if is_flv {
            warnings.push(format!(
                "FLV video '{}' could not be transcoded to {target_mime} by ffmpeg; preserving FLV container.",
                resource.path
            ));
        } else {
            warnings.push(format!(
                "AVI video '{}' could not be transcoded to H.264 MP4 by ffmpeg; preserving RIFF/AVI fallback.",
                resource.path
            ));
        }
    }
    if !path_renames.is_empty() {
        for symbol in &mut project.symbols {
            for layer in &mut symbol.timeline.layers {
                for key in &mut layer.keyframes {
                    if let Some(video) = &mut key.video
                        && let Some(ext) = &mut video.external_path
                        && let Some(next) = path_renames.get(ext)
                    {
                        *ext = next.clone();
                    }
                }
            }
        }
    }
    (warnings, path_renames)
}

fn validate_video_path(path: &str) -> Result<(), ExportError> {
    neoflash_core::validate_external_video_path(path).map_err(ExportError::Options)?;
    if reserved_publish_path(path) {
        return Err(ExportError::Options(format!(
            "external video path '{path}' collides with a generated package file"
        )));
    }
    Ok(())
}

fn media_asset_name(
    resource: &ResourceUnit,
    digest: [u8; 32],
    used: &mut BTreeSet<String>,
) -> String {
    let file = resource.path.rsplit('/').next().unwrap_or(&resource.id);
    let (stem, extension) = file.rsplit_once('.').unwrap_or((file, ""));
    let stem: String = stem
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let stem = if stem.is_empty() { "media" } else { &stem };
    let ext = if !extension.is_empty() && extension.bytes().all(|c| c.is_ascii_alphanumeric()) {
        extension.to_ascii_lowercase()
    } else {
        let mime = resource.media_type.to_ascii_lowercase();
        if mime.contains("mpeg") || mime.contains("mp3") {
            "mp3"
        } else if mime.contains("wav") {
            "wav"
        } else if mime.contains("ogg") {
            "ogg"
        } else if mime.contains("webm") {
            "webm"
        } else if mime.contains("flv") {
            "flv"
        } else if mime.contains("avi") || mime.contains("msvideo") {
            "avi"
        } else {
            "mp4"
        }
        .to_owned()
    };
    let [a, b, c, d, ..] = digest;
    let base = format!("assets/{stem}-{a:02x}{b:02x}{c:02x}{d:02x}");
    let mut path = format!("{base}.{ext}");
    let mut seq = 2;
    while !used.insert(path.to_ascii_lowercase()) {
        path = format!("{base}-{seq}.{ext}");
        seq += 1;
    }
    path
}

/// Relocate explicit and inherited video sources before deriving the package manifest.
/// A single Library item can supply embedded, external and progressive timeline spans.
fn stage_media_assets(
    original: &Project,
    published: &mut Project,
    external_paths: &mut [String],
    files: &mut Vec<(String, Vec<u8>)>,
) -> Result<BTreeMap<String, String>, ExportError> {
    let mut relocated = HashMap::new();
    for path in external_paths.iter_mut() {
        validate_video_path(path)?;
        if !path.to_ascii_lowercase().starts_with("assets/") {
            let next = format!("assets/{path}");
            relocated.insert(std::mem::replace(path, next.clone()), next);
        }
    }

    let mut used: BTreeSet<_> = files
        .iter()
        .map(|(name, _)| name)
        .chain(external_paths.iter())
        .map(|name| name.to_ascii_lowercase())
        .collect();
    let mut by_digest = HashMap::new();
    let mut asset_urls = BTreeMap::new();
    let mut extracted = HashMap::new();
    for resource in &mut published.resources {
        let is_video = resource.is_video();
        if !is_video && !resource.is_audio() {
            continue;
        }
        let bytes = resource
            .decoded_bundle_slice()
            .map_err(|error| ExportError::InvalidProject(format!("{}: {error}", resource.path)))?;
        if bytes.is_empty() {
            if is_video {
                let source = resource
                    .video_source
                    .as_ref()
                    .map_or(&resource.path, |source| &source.source_url_or_path);
                if let Some(path) = relocated.get(source) {
                    resource.video_source = Some(ResourceVideoSource {
                        deployment: VideoDeploymentMode::External,
                        source_url_or_path: path.clone(),
                    });
                    asset_urls.insert(resource.path.clone(), path.clone());
                }
            }
            continue;
        }
        let digest = sha256_bytes(bytes);
        let path = by_digest.entry(digest).or_insert_with(|| {
            let path = media_asset_name(resource, digest, &mut used);
            files.push((path.clone(), bytes.to_vec()));
            path
        });
        asset_urls.insert(resource.path.clone(), path.clone());
        if is_video {
            extracted.insert(resource.id.clone(), path.clone());
            resource.video_source = Some(ResourceVideoSource {
                deployment: VideoDeploymentMode::External,
                source_url_or_path: path.clone(),
            });
        }
        resource.data_base64 = neoflash_core::ResourcePayload::empty();
    }

    if !relocated.is_empty() || !extracted.is_empty() {
        for span in published
            .symbols
            .iter_mut()
            .flat_map(|symbol| &mut symbol.timeline.layers)
            .flat_map(|layer| &mut layer.keyframes)
            .filter_map(|key| key.video.as_mut())
        {
            let Some(source) = neoflash_core::resolve_video_source(original, span) else {
                continue;
            };
            let next = match source.mode {
                VideoDeploymentMode::Embedded => extracted.get(&span.resource),
                VideoDeploymentMode::External => Some(
                    relocated
                        .get(&source.url_or_path)
                        .unwrap_or(&source.url_or_path),
                ),
                VideoDeploymentMode::Progressive => None,
            };
            if let Some(path) = next {
                span.deployment = VideoDeploymentMode::External;
                span.external_path = Some(path.clone());
                span.stream_url = None;
            }
        }
        published.upgrade_format_for_features();
    }
    Ok(asset_urls)
}

pub(crate) fn assemble(
    project: &Project,
    prepared: &Prepared,
    level: &SizeLevel,
) -> Result<Package, ExportError> {
    assemble_with_config(project, prepared, level, None, None)
}

pub(crate) fn assemble_with_config(
    project: &Project,
    prepared: &Prepared,
    level: &SizeLevel,
    config: Option<&HtmlPublishConfig>,
    wrapper: Option<&str>,
) -> Result<Package, ExportError> {
    assemble_with_config_inner(project, prepared, level, config, wrapper, false)
}

pub(crate) fn assemble_with_config_inner(
    project: &Project,
    prepared: &Prepared,
    level: &SizeLevel,
    config: Option<&HtmlPublishConfig>,
    wrapper: Option<&str>,
    compute_embedded_parts: bool,
) -> Result<Package, ExportError> {
    let single_file = config.is_some_and(|c| c.single_file);
    if single_file
        && (matches!(level, SizeLevel::Shared(_))
            || wrapper.is_some()
            || config.is_some_and(|c| !c.include_html))
    {
        return Err(ExportError::Options(
            "Single HTML file requires the built-in HTML wrapper and a local runtime.".into(),
        ));
    }
    let wasm_inline = single_file || level.wasm_inline();
    let shared_url = match level {
        SizeLevel::Shared(url) => {
            Some(publish::validate_runtime_url(url).map_err(ExportError::Options)?)
        }
        _ => None,
    };
    let omitted = if *level == SizeLevel::Compact {
        let sources = HOST_MODULES.iter().copied().collect();
        publish::omitted_modules(&prepared.published, &sources)
    } else {
        Default::default()
    };
    let modules: Vec<(&str, &str)> = HOST_MODULES
        .iter()
        .copied()
        .filter(|(file, _)| !omitted.contains_key(file))
        .collect();
    let stripped;
    let wasm: &[u8] = if *level == SizeLevel::Compact {
        let words = publish::referenced_words(
            modules
                .iter()
                .map(|(_, source)| *source)
                .chain([HOST, prepared.program.code.as_str()])
                .chain(prepared.scripts.iter().map(|script| script.code.as_str())),
        );
        stripped = publish::strip_wasm(&prepared.wasm, &prepared.bindings, &words)
            .map_err(ExportError::MissingRuntime)?;
        &stripped
    } else {
        &prepared.wasm
    };
    let reusable_bindings = wrap_reusable_wasm_bindings(&prepared.bindings);
    let bindings_bytes = reusable_bindings.into_bytes();
    let emit_wasm_fallback =
        shared_url.is_none() && !wasm_inline && !config.is_some_and(|c| c.omit_file_fallback);
    let slim_bundle = level.trims_content() && config.is_none_or(|c| c.minify && !c.source_maps);
    let include_html = config.map(|c| c.include_html).unwrap_or(true);
    let (effective_program_code, program_map_shift) =
        apply_js_publish_transforms(&prepared.program.code, config);
    let effective_program_map = prepared
        .program
        .bundle_source_map
        .as_ref()
        .map(|map| apply_publish_source_map_shift(map, program_map_shift));
    let mut effective_scripts: Vec<CompiledScript> = prepared
        .scripts
        .iter()
        .cloned()
        .map(|mut script| {
            let (code, map_shift) = apply_js_publish_transforms(&script.code, config);
            script.code = code;
            script.source_map = apply_publish_source_map_shift(&script.source_map, map_shift);
            script.source_locations =
                compact_runtime_locations(script.source_map.runtime_locations());
            script
        })
        .collect();
    let precomputed_fallback_map = config
        .is_some_and(|c| c.source_maps)
        .then(|| build_fallback_bundle_source_map(&effective_scripts, &effective_program_code));
    // Without scripts or classes the compiled prelude has nothing to run; the runtime supplies
    // its built-in class lookup instead. Pure JS/TS and scriptless exports never load or embed
    // the ActionScript intrinsics library (`as-intrinsics.js`).
    let scriptless = publish::script_corpus(&prepared.published)
        .trim()
        .is_empty()
        && prepared.program.class_names.is_empty()
        && prepared.program.web_modules.is_empty();
    let has_as_units = prepared
        .published
        .sources
        .iter()
        .any(|u| u.language.is_actionscript())
        || prepared.published.document_class.is_some()
        || prepared
            .published
            .symbols
            .iter()
            .any(|s| s.class_name.is_some())
        || effective_scripts
            .iter()
            .any(|s| s.language.is_actionscript());
    let preserve_preview_locations = has_as_units
        && config.is_none_or(|c| !c.chrome.effective_clean() || !c.minify || c.source_maps);
    let minify_as_units = slim_bundle && !preserve_preview_locations;
    let ships_program = !(level.trims_content() && scriptless);
    let raw_as_prelude = neoflash_script::as_runtime_prelude_js();
    let mut uses_as_prelude = false;
    let effective_program_code = if ships_program && has_as_units {
        let (deduped, hit) = replace_as_prelude_once_with_newlines(
            &effective_program_code,
            &raw_as_prelude,
            !minify_as_units,
        );
        uses_as_prelude |= hit;
        if minify_as_units {
            neoflash_script::minify_function_body_js(&deduped, AS_PRELUDE_MARKER)
        } else {
            deduped
        }
    } else if ships_program && !prepared.program.web_modules.is_empty() {
        let web_only = format!(
            "const __nfProgram = Object.create(null);\n{}\nreturn __nfProgram;",
            prepared.program.web_modules.bundled_code
        );
        let (transformed, _) = apply_js_publish_transforms(&web_only, config);
        if slim_bundle {
            neoflash_script::minify_function_body_js(&transformed, "")
        } else {
            transformed
        }
    } else if ships_program {
        "return { builtins: __nfBuiltins, type: function(n) { if (__nfBuiltins[n]) return __nfBuiltins[n]; if (__nfBuiltins.__nfXML && __nfBuiltins.__nfXML[n]) return __nfBuiltins.__nfXML[n]; if (n === \"flash.utils.Dictionary\") return Map; throw new TypeError(\"Unsupported built-in class \" + n + \".\"); }, is: function(v, n) { var c = __nfBuiltins[n] || (__nfBuiltins.__nfXML && __nfBuiltins.__nfXML[n]); return Boolean(c && typeof c.__nfIs === \"function\" && c.__nfIs(v)); } };".to_owned()
    } else {
        String::new()
    };
    for script in &mut effective_scripts {
        let minify_script = if script.language.is_actionscript() {
            minify_as_units
        } else {
            slim_bundle
        };
        let (deduped, hit) =
            replace_as_prelude_once_with_newlines(&script.code, &raw_as_prelude, !minify_script);
        if hit {
            uses_as_prelude = true;
            script.code = if minify_script {
                neoflash_script::minify_function_body_js(&deduped, AS_PRELUDE_MARKER)
            } else {
                deduped
            };
        } else if minify_script {
            script.code = neoflash_script::minify_function_body_js(&script.code, "");
        }
        if slim_bundle {
            script.source_map =
                neoflash_script::SourceMap::from_segments(None, vec![], vec![], vec![], vec![]);
            if minify_script {
                script.source_locations.clear();
            }
        } else if script.source_map.sources.len() == 1
            && script.source_map.sources[0] == script.location
        {
            script.source_map.sources_content.clear();
        }
    }
    let wrapper_loads_runtime_list = wrapper.is_none_or(|tpl| {
        tpl.contains("$SCRIPT_BUNDLE")
            || tpl.contains("$RUNTIME_SCRIPT")
            || tpl.contains(AS_INTRINSICS_FILE)
    });
    let inline_as_prelude = uses_as_prelude && include_html && !wrapper_loads_runtime_list;
    let emit_as_intrinsics = uses_as_prelude && !inline_as_prelude;
    let bundle_as_prelude = inline_as_prelude.then_some(raw_as_prelude);
    let runtime_js_bytes = if shared_url.is_some() {
        0
    } else {
        bindings_bytes.len()
            + HOST.len()
            + if emit_as_intrinsics {
                AS_INTRINSICS.len()
            } else {
                0
            }
            + modules
                .iter()
                .map(|(_, source)| source.len())
                .sum::<usize>()
    };
    let additional_media_bytes = prepared
        .local_files
        .values()
        .map(String::len)
        .sum::<usize>()
        + prepared
            .swf_video_proxies
            .values()
            .flat_map(|m| m.values())
            .map(|r| r.len())
            .sum::<usize>();
    let figures = RuntimeFigures {
        additional_media_bytes,
        wasm_bytes: if shared_url.is_some() { 0 } else { wasm.len() },
        wasm_inline,
        runtime_js_bytes,
    };
    let (mut size_report, mut load_summary) = size_report_from(
        &prepared.published,
        &prepared.program,
        Some(&effective_program_code),
        &effective_scripts,
        Some(figures),
    )?;
    let omitted_titles: Vec<&'static str> = omitted
        .values()
        .copied()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let mut warnings = prepared.warnings.clone();
    warnings.extend(delivery_tradeoffs(level, &omitted_titles, single_file));
    let source_map_json = if config.is_some_and(|c| c.source_maps) {
        let resolved_map = effective_program_map
            .as_ref()
            .filter(|m| !m.mappings.is_empty())
            .cloned()
            .unwrap_or_else(|| {
                precomputed_fallback_map.unwrap_or_else(|| {
                    build_fallback_bundle_source_map(&effective_scripts, &effective_program_code)
                })
            });
        let mut map_value = serde_json::to_value(&resolved_map)?;
        if let Some(map) = map_value.as_object_mut() {
            // The authored program is evaluated with `sourceURL=neoflash-project.js`; it is not
            // executable lines in bundle.js, where it is only an escaped JSON string.
            map.insert("file".to_owned(), serde_json::json!("neoflash-project.js"));
            map.insert(
                "x_neoflash_scripts".to_owned(),
                serde_json::json!(
                    effective_scripts
                        .iter()
                        .map(|script| &script.location)
                        .collect::<Vec<_>>()
                ),
            );
        }
        let map_json = if config.is_some_and(|c| !c.minify) {
            serde_json::to_string_pretty(&map_value)?
        } else {
            serde_json::to_string(&map_value)?
        };
        Some(map_json)
    } else {
        None
    };
    let mapped_program_code = source_map_json
        .as_ref()
        .filter(|_| ships_program)
        .map(|map| {
            let url = if single_file {
                format!("data:application/json;base64,{}", STANDARD.encode(map))
            } else {
                "bundle.js.map".into()
            };
            format!("{effective_program_code}\n//# sourceMappingURL={url}")
        });
    let program = ships_program.then(|| ProgramBundle {
        code: mapped_program_code
            .as_deref()
            .unwrap_or(&effective_program_code),
        class_names: &prepared.program.class_names,
        source_url: "neoflash-project.js",
        source_map: (!slim_bundle)
            .then_some(effective_program_map.as_ref())
            .flatten(),
        source_locations: if minify_as_units || (slim_bundle && !preserve_preview_locations) {
            Vec::new()
        } else {
            effective_program_map
                .as_ref()
                .map(|map| compact_runtime_locations(map.runtime_locations()))
                .unwrap_or_default()
        },
    });
    let assets_folder = !single_file && config.is_some_and(|c| c.assets_folder);
    let effective_sprite_sheets =
        config.is_some_and(|c| c.sprite_sheets) || prepared.sequence_pack_atlas;
    let mut placed_bitmap_ids = BTreeSet::<String>::new();
    let mut fill_bitmap_ids = BTreeSet::<String>::new();
    for symbol in &prepared.published.symbols {
        for layer in &symbol.timeline.layers {
            for key in &layer.keyframes {
                for el in &key.elements {
                    if let ElementKind::Bitmap { resource_id, .. } = &el.kind {
                        placed_bitmap_ids.insert(resource_id.clone());
                    }
                }
                for bf in &key.bitmap_fills {
                    fill_bitmap_ids.insert(bf.resource_id.clone());
                }
            }
        }
    }
    let packed_sprite_sheet = if effective_sprite_sheets {
        atlas::pack_project_bitmap_resources_sprite_sheet_filtered(
            &prepared.published,
            None,
            config.is_some_and(|c| !c.minify),
        )?
    } else {
        None
    };

    let mut effective_published = prepared.published.clone();
    let mut extra_asset_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut sprite_sheet_bundle: Option<SpriteSheetBundle> = None;

    if let Some((png_bytes, sheet_manifest)) = packed_sprite_sheet {
        let (img_rel, json_rel) = if assets_folder {
            (
                "assets/sprite_sheet.png".to_owned(),
                "assets/sprite_sheet.json".to_owned(),
            )
        } else {
            (
                "sprite_sheet.png".to_owned(),
                "sprite_sheet.json".to_owned(),
            )
        };
        sprite_sheet_bundle = Some(if single_file {
            SpriteSheetBundle {
                image_url: format!("data:image/png;base64,{}", STANDARD.encode(png_bytes)),
                manifest_url: format!(
                    "data:application/json;base64,{}",
                    STANDARD.encode(sheet_manifest)
                ),
            }
        } else {
            extra_asset_files.push((img_rel.clone(), png_bytes));
            extra_asset_files.push((json_rel.clone(), sheet_manifest.into_bytes()));
            SpriteSheetBundle {
                image_url: img_rel,
                manifest_url: json_rel,
            }
        });

        for res in &mut effective_published.resources {
            if res.is_image()
                && placed_bitmap_ids.contains(&res.id)
                && !fill_bitmap_ids.contains(&res.id)
            {
                res.data_base64 = neoflash_core::ResourcePayload::empty();
            }
        }
    }

    // Keep borrowed media in Prepared until each external file is actually added to the package.
    let mut external_paths: Vec<String> = prepared
        .external_videos
        .iter()
        .map(|video| video.relative_path.clone())
        .collect();
    let asset_urls = if assets_folder {
        stage_media_assets(
            &prepared.published,
            &mut effective_published,
            &mut external_paths,
            &mut extra_asset_files,
        )?
    } else {
        BTreeMap::new()
    };
    let effective_video_manifest = neoflash_core::video_manifest_entries(&effective_published);

    if !single_file
        && *level == SizeLevel::Full
        && (sprite_sheet_bundle.is_some()
            || !extra_asset_files.is_empty()
            || !external_paths.is_empty())
    {
        warnings.push(
            "SizeLevel::Full is combined with externalized assets (sprite sheet, assets/ folder or external video); serve the output directory over HTTP(S) rather than moving index.html alone."
                .to_owned(),
        );
    }

    if slim_bundle {
        for src_unit in &mut effective_published.sources {
            src_unit.source.clear();
        }
        let mut key_tokens: std::collections::HashMap<(ScriptLanguage, String), String> =
            std::collections::HashMap::new();
        for (idx, script) in effective_scripts.iter_mut().enumerate() {
            if script.source.len() > 24 {
                let token = format!("/*nf:{idx}*/");
                key_tokens.insert((script.language, script.source.clone()), token.clone());
                script.source = token;
            }
        }
        if !key_tokens.is_empty() {
            for symbol in &mut effective_published.symbols {
                for fs in &mut symbol.timeline.scripts {
                    if let Some(tok) =
                        key_tokens.get(&(fs.script.language, fs.script.source.clone()))
                    {
                        fs.script.source = tok.clone();
                    }
                }
                for layer in &mut symbol.timeline.layers {
                    for key in &mut layer.keyframes {
                        for el in &mut key.elements {
                            for os in &mut el.scripts {
                                if let Some(tok) =
                                    key_tokens.get(&(os.script.language, os.script.source.clone()))
                                {
                                    os.script.source = tok.clone();
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let is_dom_mode = config.is_some_and(|c| c.render_mode == HtmlRenderMode::Dom)
        || (config.is_none() && project.html_render_mode() == HtmlRenderMode::Dom);
    let synthesized_dom_cfg = (config.is_none() && is_dom_mode).then(|| HtmlPublishConfig {
        render_mode: HtmlRenderMode::Dom,
        breakpoints: project.publish_settings().breakpoints,
        ..HtmlPublishConfig::default()
    });
    let effective_config = config.or(synthesized_dom_cfg.as_ref());
    let non_default_config = effective_config.filter(|c| **c != HtmlPublishConfig::default());
    let local_files = &prepared.local_files;
    // Reserve a full-width JSON integer. After assembling the shell, support
    // files and manifest we can fill it once, without changing the file size.
    load_summary.total_package_bytes = usize::MAX;
    let bundle = Bundle {
        swf_video_proxies: &prepared.swf_video_proxies,
        local_files: if single_file {
            &BTreeMap::new()
        } else {
            local_files
        },
        project: &effective_published,
        scenes: prepared.scenes.clone(),
        scripts: effective_scripts.iter().collect(),
        scriptless,
        program,
        as_prelude: bundle_as_prelude.clone(),
        wasm: wasm_inline.then(|| STANDARD.encode(wasm)),
        wasm_url: match (level, &shared_url) {
            _ if wasm_inline => None,
            (_, Some(url)) => Some(format!("{}/{WASM_FILE}", url.trim_end_matches('/'))),
            _ => Some(WASM_FILE.to_owned()),
        },
        runtime_id: shared_url.as_ref().map(|_| prepared.runtime_id.clone()),
        player_config: non_default_config,
        video_manifest: &effective_video_manifest,
        sprite_sheet: sprite_sheet_bundle,
        asset_urls,
        resource_aliases: prepared.resource_aliases.clone(),
        publish: PublishInfo {
            level: level.name(),
            omitted_modules: omitted_titles.clone(),
            render_mode: is_dom_mode.then_some("dom"),
            omit_file_fallback: config.is_some_and(|c| c.omit_file_fallback),
        },
        warnings: &warnings,
        load_summary: &load_summary,
        size_report: &size_report,
        fonts: &prepared.fonts,
    };
    let serialized_bundle = if config.is_some_and(|c| !c.minify) {
        serde_json::to_string_pretty(&bundle)?
    } else {
        serde_json::to_string(&bundle)?
    };
    let bundle_js = || format!("globalThis.NeoFlashBundle = {};\n", serialized_bundle);
    let title = html_escape(&project.name);
    let runtime_src = |file: &str| match &shared_url {
        Some(url) => html_escape(&format!("{}/{file}", url.trim_end_matches('/'))),
        None => file.to_owned(),
    };
    let mut scripts = Vec::new();
    if shared_url.is_some() {
        scripts.push(runtime_src(RUNTIME_ID_FILE));
    }
    scripts.push(runtime_src(BINDINGS_FILE));
    scripts.push("bundle.js".to_owned());
    if emit_as_intrinsics {
        scripts.push(runtime_src(AS_INTRINSICS_FILE));
    }
    scripts.extend(modules.iter().map(|(file, _)| runtime_src(file)));
    scripts.push(runtime_src("runtime.js"));
    let readme = format!(
        "{} — NeoFlash HTML5 export\n\n{}\nThe player and embedded project data need no plugins, SWF or build tools.\nExternal HTTP(S) requests, if used by your scripts, need reachable servers and browser CORS permission. Embedded resources work offline; local filesystem URLs are not a network fallback.\n\nPublishing notes:\n{}\n\nUse scripts in Actions only from authors you trust: JavaScript executes in the browser.\n",
        project.name,
        match level {
            SizeLevel::Full => "Open index.html in a modern browser, or upload this entire folder to static hosting.\nThe shared Rust evaluator and project resources are embedded in bundle.js.".to_owned(),
            SizeLevel::Balanced | SizeLevel::Compact => format!("Open index.html directly from this folder, or upload the entire folder to static hosting.\nOver HTTP(S) the shared Rust evaluator streams from {WASM_FILE}; direct file opening uses the packaged fallback. Project resources are embedded in bundle.js."),
            SizeLevel::Shared(_) => format!("Upload this folder to static hosting. The runtime loads from {}.\nProject resources are embedded in bundle.js.", shared_url.as_deref().unwrap_or_default()),
        },
        warnings.join("\n")
    );

    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    if shared_url.is_none() {
        files.push((BINDINGS_FILE.into(), bindings_bytes));
        if emit_as_intrinsics {
            files.push((AS_INTRINSICS_FILE.into(), AS_INTRINSICS.as_bytes().to_vec()));
        }
        files.push(("runtime.js".into(), HOST.as_bytes().to_vec()));
        for (file, source) in &modules {
            files.push(((*file).into(), source.as_bytes().to_vec()));
        }
        files.push((NOTICES_FILE.into(), ALGORITHM_NOTICES.as_bytes().to_vec()));
        if !wasm_inline {
            files.push((WASM_FILE.into(), wasm.to_vec()));
            if emit_wasm_fallback {
                files.push((
                    WASM_FALLBACK_FILE.into(),
                    format!(
                        "globalThis.NeoFlashWasmBase64 = \"{}\";\n",
                        STANDARD.encode(wasm)
                    )
                    .into_bytes(),
                ));
            }
        }
    }
    if !single_file && let Some(map_json) = source_map_json {
        files.push(("bundle.js.map".into(), map_json.into_bytes()));
    }
    let mut module_assets: Vec<String> = extra_asset_files
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    files.extend(extra_asset_files);
    for (index, (path, ext_vid)) in external_paths
        .iter()
        .zip(&prepared.external_videos)
        .enumerate()
    {
        validate_video_path(path)?;
        if let Some(previous) = external_paths[..index]
            .iter()
            .find(|previous| package_paths_collide(previous, path))
        {
            return Err(ExportError::Options(format!(
                "external video paths '{previous}' and '{path}' collide by name or file/directory prefix"
            )));
        }
        module_assets.push(path.clone());
        if !ext_vid.bytes.is_empty() {
            files.push((path.clone(), ext_vid.bytes.clone()));
        }
    }
    let mut module_runtime_files = Vec::with_capacity(modules.len() + 4);
    if shared_url.is_some() {
        module_runtime_files.push(RUNTIME_ID_FILE);
    }
    module_runtime_files.push(BINDINGS_FILE);
    if emit_as_intrinsics {
        module_runtime_files.push(AS_INTRINSICS_FILE);
    }
    module_runtime_files.extend(modules.iter().map(|(file, _)| *file));
    module_runtime_files.push("runtime.js");
    let module_wasm_url = match (level, &shared_url) {
        (SizeLevel::Full, _) => None,
        (_, Some(url)) => Some(format!("{}/{WASM_FILE}", url.trim_end_matches('/'))),
        _ => Some(WASM_FILE.to_owned()),
    };
    let module_mjs = render_module_mjs(
        project,
        is_dom_mode,
        level,
        shared_url.as_deref(),
        module_wasm_url.as_deref(),
        &module_assets,
        &module_runtime_files,
        config.is_some_and(|c| !c.minify),
    )?;
    let project_json = if (include_html && wrapper.is_some()) || compute_embedded_parts {
        Some(serde_json::to_string(&effective_published)?)
    } else {
        None
    };
    let mut inline_js_gzip = None;
    if single_file {
        if !external_paths.is_empty() || !module_assets.is_empty() {
            return Err(ExportError::Options(
                "Unresolved external media in single HTML file.".into(),
            ));
        }
        let overlay = html::render_accessibility_overlay_nodes_html(
            &html::collect_project_accessibility_items(&effective_published),
        );
        let shell = html_document_with_config(
            &title,
            project.width,
            project.height,
            "",
            &[],
            overlay.trim(),
            effective_config,
        );
        if compute_embedded_parts {
            inline_js_gzip = Some(
                files
                    .iter()
                    .filter(|(name, _)| name.ends_with(".js"))
                    .map(|(_, b)| gzip_len(b))
                    .sum(),
            );
        }
        let html = standalone::render(&shell, &scripts, &files, &serialized_bundle, local_files)?;
        files = vec![("index.html".into(), html)];
    } else if include_html {
        let html = if let Some(template) = wrapper {
            render_custom_html_wrapper(
                template,
                project,
                &scripts,
                project_json.as_deref().unwrap_or_default(),
                &prepared.fonts.css_rules,
            )?
        } else {
            let a11y_overlay_html = html::render_accessibility_overlay_nodes_html(
                &html::collect_project_accessibility_items(&effective_published),
            );
            // `bundle.fonts.css_rules` in `bundle.js` is injected and awaited by `runtime.js`
            // before Frame 0 (`IO-64`), so `index.html` avoids duplicating embedded font base64.
            html_document_with_config(
                &title,
                project.width,
                project.height,
                "",
                &scripts,
                a11y_overlay_html.trim(),
                effective_config,
            )
        };
        files.push(("bundle.js".into(), bundle_js().into_bytes()));
        files.push((MODULE_FILE.into(), module_mjs.into_bytes()));
        files.push(("README.txt".into(), readme.into_bytes()));
        files.push(("index.html".into(), html.into_bytes()));
    } else {
        files.push(("README.txt".into(), readme.into_bytes()));
        files.push((MODULE_FILE.into(), module_mjs.into_bytes()));
        files.push(("bundle.js".into(), bundle_js().into_bytes()));
    }
    validate_package_file_names(&files)?;
    let total = if single_file {
        files[0].1.len()
    } else {
        let total = files.iter().map(|(_, data)| data.len()).sum::<usize>()
            + package_marker(&files, &project.name, "project")?.len();
        let (_, bundle) = files
            .iter_mut()
            .find(|(name, _)| name == "bundle.js")
            .ok_or_else(|| ExportError::MissingRuntime("bundle.js".into()))?;
        stamp_package_bytes(bundle, total)?;
        total
    };
    load_summary.total_package_bytes = total;
    let label = if single_file {
        "Single HTML file"
    } else {
        "HTML5 folder"
    };
    size_report.insert_str(0, &format!("{label}: {total} bytes\n"));

    let embedded = if compute_embedded_parts {
        let project_json_str = project_json.as_deref().unwrap_or_default();
        let mut resources_encoded_len = additional_media_bytes;
        for resource in &effective_published.resources {
            resources_encoded_len += resource.data_base64.len();
        }
        let resources_gzip = if resources_encoded_len == 0 {
            0
        } else {
            struct ByteCountWriter(usize);
            impl std::io::Write for ByteCountWriter {
                fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                    self.0 += buf.len();
                    Ok(buf.len())
                }
                fn flush(&mut self) -> std::io::Result<()> {
                    Ok(())
                }
            }
            use std::io::Write as _;
            let mut encoder =
                flate2::write::GzEncoder::new(ByteCountWriter(0), flate2::Compression::default());
            for resource in &effective_published.resources {
                let _ = write!(encoder, "{}", resource.data_base64);
            }
            for data in prepared.local_files.values() {
                encoder.write_all(data.as_bytes())?;
            }
            for data in prepared.swf_video_proxies.values().flat_map(|v| v.values()) {
                write!(encoder, "{data}")?;
            }
            encoder.finish()?.0
        };
        let content_bytes = project_json_str
            .len()
            .saturating_sub(resources_encoded_len - additional_media_bytes);
        let script_text: String = bundle_as_prelude
            .as_deref()
            .into_iter()
            .chain(ships_program.then_some(effective_program_code.as_str()))
            .chain(effective_scripts.iter().map(|script| script.code.as_str()))
            .collect();
        let fonts_json = serde_json::to_string(&prepared.fonts)?;
        vec![
            SizePart {
                kind: "scripts",
                bytes: script_text.len(),
                gzip_bytes: gzip_len(script_text.as_bytes()),
            },
            SizePart {
                kind: "content",
                bytes: content_bytes,
                gzip_bytes: gzip_len(project_json_str.as_bytes()).saturating_sub(resources_gzip),
            },
            SizePart {
                kind: "resources",
                bytes: resources_encoded_len,
                gzip_bytes: resources_gzip,
            },
            SizePart {
                kind: "fonts",
                bytes: fonts_json.len(),
                gzip_bytes: gzip_len(fonts_json.as_bytes()),
            },
        ]
    } else {
        Vec::new()
    };
    Ok(Package {
        files,
        level: level.clone(),
        omitted: omitted.keys().copied().collect(),
        wasm_bytes: if shared_url.is_some() {
            0
        } else if wasm_inline {
            wasm.len().div_ceil(3) * 4
        } else {
            wasm.len()
        },
        runtime_js_bytes,
        inline_js_gzip,
        embedded,
        load_summary,
        size_report,
        warnings,
    })
}

/// The key is emitted by serde after all project fields. Quotes within
/// authored strings are escaped, so no script or resource is rewritten.
pub(super) fn stamp_package_bytes(bytes: &mut [u8], total: usize) -> Result<(), ExportError> {
    let invalid = || ExportError::Options("Missing package size field in generated bundle.".into());
    let json = std::str::from_utf8(bytes).map_err(|_| invalid())?;
    let (_, tail) = json
        .rsplit_once(r#""total_package_bytes":"#)
        .ok_or_else(invalid)?;
    let digits = tail.trim_start();
    let placeholder = usize::MAX.to_string();
    if !digits.starts_with(&placeholder) {
        return Err(invalid());
    }
    let start = json.len() - digits.len();
    let width = placeholder.len();
    // Leading whitespace is valid JSON. Leading zeroes would not be.
    bytes[start..start + width].copy_from_slice(format!("{total:>width$}").as_bytes());
    Ok(())
}

fn delivery_tradeoffs(level: &SizeLevel, omitted: &[&str], single_file: bool) -> Vec<String> {
    let mut notes = level_tradeoffs(level, omitted);
    if single_file && !notes.is_empty() {
        notes[0] =
            "WebAssembly and media are inline. The entire document transfers before playback."
                .into();
    }
    notes
}

/// What a size level gives up, in words for the publish dialog and the package README.
pub(crate) fn level_tradeoffs(level: &SizeLevel, omitted: &[&str]) -> Vec<String> {
    match level {
        SizeLevel::Full => Vec::new(),
        SizeLevel::Balanced => vec![
            "WebAssembly ships as a separate streaming file for HTTP(S), with a packaged fallback for direct file opening."
                .into(),
        ],
        SizeLevel::Compact if omitted.is_empty() => vec![
            "WebAssembly ships as a separate trimmed file for HTTP(S), with a packaged fallback for direct file opening."
                .into(),
        ],
        SizeLevel::Compact => vec![
            "WebAssembly ships as a separate trimmed file for HTTP(S), with a packaged fallback for direct file opening."
                .into(),
            format!(
                "Left out because the project's scripts never name them: {}. A script that builds such a class name at run time cannot reach it; publish at the Balanced level if one does.",
                omitted.join("; ")
            ),
        ],
        SizeLevel::Shared(url) => vec![
            format!(
                "The runtime loads from {url}: publish it there with the same NeoFlash build, and visitors need network access to it. Cross-origin runtime hosts must allow CORS for WebAssembly."
            ),
        ],
    }
}

pub(crate) fn shared_runtime_package_files(
    bindings: &str,
    wasm: &[u8],
    id: &str,
) -> Vec<(String, Vec<u8>)> {
    let mut files = shared_runtime_files_from(bindings, wasm, id);
    files.push((
        "README.txt".into(),
        format!(
            "NeoFlash shared HTML5 runtime {id}\n\nHost this folder once over HTTP(S) and publish projects at the Shared size level with its URL.\nEvery project checks that it was published against this exact runtime build.\n"
        )
        .into_bytes(),
    ));
    files
}

pub(crate) fn wrap_reusable_wasm_bindings(bindings: &str) -> String {
    const PREFIX: &str = "let NeoFlashWasm = (function(exports) {";
    const SUFFIX: &str = "})({ __proto__: null });";
    let trimmed = bindings.trim_end();
    if let Some(body) = trimmed
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
    {
        format!(
            "globalThis.NeoFlashWasmFactory = globalThis.NeoFlashWasmFactory || function() {{ return (function(exports) {{{body}}})({{ __proto__: null }}); }};\nvar NeoFlashWasm = globalThis.NeoFlashWasm || (globalThis.NeoFlashWasm = globalThis.NeoFlashWasmFactory());\n"
        )
    } else {
        bindings.to_owned()
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_module_mjs(
    project: &Project,
    is_dom_mode: bool,
    level: &SizeLevel,
    shared_url: Option<&str>,
    wasm_url: Option<&str>,
    assets: &[String],
    runtime_files: &[&str],
    pretty: bool,
) -> Result<String, ExportError> {
    let manifest_value = serde_json::json!({
        "name": project.name,
        "width": project.width,
        "height": project.height,
        "fps": project.fps,
        "renderMode": if is_dom_mode { "dom" } else { "canvas" },
        "runtimeLevel": level.name(),
        "runtimeUrl": shared_url,
        "bundle": "bundle.js",
        "wasmUrl": wasm_url,
        "assets": assets,
    });
    let manifest_json = if pretty {
        serde_json::to_string_pretty(&manifest_value)?
    } else {
        serde_json::to_string(&manifest_value)?
    };
    let runtime_files_json = serde_json::to_string(runtime_files)?;
    let shared_url_json = serde_json::to_string(&shared_url)?;
    Ok(format!(
        r#"/* NeoFlash HTML5 publication module (`T-016`). */
const MODULE_DIR_URL = new URL('.', import.meta.url).href;
const SHARED_RUNTIME_URL = {shared_url_json};
const RUNTIME_FILES = Object.freeze({runtime_files_json});

export const manifest = Object.freeze({manifest_json});

const bundleTextCache = new Map();

function pageBaseUrl() {{
  if (typeof document !== 'undefined' && typeof document.baseURI === 'string' && document.baseURI) {{
    return document.baseURI;
  }}
  if (typeof location !== 'undefined' && typeof location.href === 'string' && location.href) {{
    return location.href;
  }}
  return MODULE_DIR_URL;
}}

function resolveDirUrl(raw, fallbackBase) {{
  if (typeof raw !== 'string' || !raw.trim()) return null;
  let spec = raw.trim();
  const clean = spec.split('#')[0].split('?')[0];
  const lastSeg = clean.slice(clean.lastIndexOf('/') + 1);
  if (!clean.endsWith('/') && !/\.[A-Za-z0-9]+$/.test(lastSeg)) {{
    spec += '/';
  }}
  const resolved = new URL(spec, fallbackBase || MODULE_DIR_URL);
  if (!resolved.pathname.endsWith('/')) {{
    resolved.pathname = resolved.pathname.slice(0, resolved.pathname.lastIndexOf('/') + 1);
  }}
  resolved.search = '';
  resolved.hash = '';
  return resolved.href;
}}

function resolveBundleUrl(baseUrl) {{
  const raw = typeof baseUrl === 'string' && baseUrl.trim() ? baseUrl.trim() : import.meta.url;
  const clean = raw.split('#')[0].split('?')[0];
  if (clean.endsWith('/bundle.js') || clean === 'bundle.js') {{
    return new URL(raw, MODULE_DIR_URL).href;
  }}
  const lastSeg = clean.slice(clean.lastIndexOf('/') + 1);
  if (!clean.endsWith('/') && lastSeg && !/\.(?:mjs|js|cjs|html|htm|json)$/i.test(lastSeg)) {{
    return new URL('./bundle.js', new URL(raw + '/', MODULE_DIR_URL).href).href;
  }}
  return new URL('./bundle.js', new URL(raw, MODULE_DIR_URL).href).href;
}}

function parseBundleSource(text) {{
  const trimmed = String(text || '').trim();
  if (!trimmed) throw new TypeError('NeoFlash bundle.js is empty.');
  const prefix = /^(?:\/\*[\s\S]*?\*\/\s*)*(?:globalThis|window|self)\.NeoFlashBundle\s*=\s*/.exec(trimmed);
  const jsonText = prefix
    ? trimmed.slice(prefix[0].length).replace(/(?:;\s*)?(?:\/\/#[^\r\n]*\s*)*$/, '').replace(/;\s*$/, '')
    : trimmed;
  const parsed = JSON.parse(jsonText);
  if (!parsed || typeof parsed !== 'object' || !parsed.project || typeof parsed.project !== 'object') {{
    throw new TypeError('Malformed NeoFlash bundle payload.');
  }}
  return parsed;
}}

async function fetchBundleText(url) {{
  if (url.startsWith('file:') && typeof process !== 'undefined' && process.versions?.node) {{
    const fsSpec = 'node:fs/promises';
    const urlSpec = 'node:url';
    const [fsMod, urlMod] = await Promise.all([import(fsSpec), import(urlSpec)]);
    return fsMod.readFile(urlMod.fileURLToPath(url), 'utf8');
  }}
  const response = await fetch(url);
  if (!response.ok) {{
    throw new Error(`Failed to load NeoFlash bundle (${{url}}: ${{response.status}}).`);
  }}
  return response.text();
}}

export async function loadBundle(baseUrl = import.meta.url) {{
  const bundleUrl = resolveBundleUrl(baseUrl);
  let pending = bundleTextCache.get(bundleUrl);
  if (!pending) {{
    pending = fetchBundleText(bundleUrl).catch(err => {{
      bundleTextCache.delete(bundleUrl);
      throw err;
    }});
    bundleTextCache.set(bundleUrl, pending);
  }}
  return parseBundleSource(await pending);
}}

function runtimeRegistry() {{
  let registry = globalThis.__neoflashRuntimeLoader;
  if (!(registry instanceof Map)) {{
    registry = new Map();
    Object.defineProperty(globalThis, '__neoflashRuntimeLoader', {{
      value: registry,
      configurable: true,
      enumerable: false,
      writable: true,
    }});
  }}
  if (!(registry.files instanceof Map)) {{
    registry.files = new Map();
  }}
  return registry;
}}

export async function ensureRuntime(options = {{}}) {{
  const runtimeBase = options?.runtimeUrl
    ? resolveDirUrl(options.runtimeUrl, pageBaseUrl())
    : (SHARED_RUNTIME_URL ? resolveDirUrl(SHARED_RUNTIME_URL, MODULE_DIR_URL) : MODULE_DIR_URL);
  const registry = runtimeRegistry();
  const missingFiles = RUNTIME_FILES.filter(file => {{
    const fileKey = file === 'runtime-id.js' ? `${{runtimeBase}}${{file}}` : file;
    return !registry.files.has(fileKey);
  }});
  if (registry.has(runtimeBase) && missingFiles.length === 0) {{
    return registry.get(runtimeBase);
  }}

  const priorPromise = registry.get(runtimeBase);
  const loadPromise = (async () => {{
    if (typeof document === 'undefined' || !document.head || typeof document.createElement !== 'function') {{
      if (typeof globalThis.NeoFlash?.mount === 'function') return;
      throw new Error('NeoFlash module ensureRuntime requires a DOM document or preloaded NeoFlash runtime.');
    }}
    if (typeof globalThis.NeoFlash?.mount === 'function') {{
      for (const existing of Array.from(document.scripts || [])) {{
        const rawSrc = existing.getAttribute?.('src') || existing.src || '';
        if (!rawSrc) continue;
        const clean = rawSrc.split('#')[0].split('?')[0];
        const fileName = clean.slice(clean.lastIndexOf('/') + 1);
        if (fileName && fileName !== 'runtime-id.js' && !registry.files.has(fileName)) {{
          registry.files.set(fileName, Promise.resolve());
        }}
      }}
    }}
    globalThis.__neoflashManualMountDepth = (globalThis.__neoflashManualMountDepth || 0) + 1;
    globalThis.__NEOFLASH_MANUAL_MOUNT__ = true;
    try {{
      const pending = priorPromise ? [priorPromise] : [];
      for (const file of RUNTIME_FILES) {{
        const fileKey = file === 'runtime-id.js' ? `${{runtimeBase}}${{file}}` : file;
        let filePromise = registry.files.get(fileKey);
        if (!filePromise) {{
          const src = new URL(file, runtimeBase).href;
          filePromise = new Promise((resolve, reject) => {{
            const el = document.createElement('script');
            el.src = src;
            el.async = false;
            el.dataset.neoflashRuntime = file;
            el.onload = () => resolve();
            el.onerror = () => {{
              registry.files.delete(fileKey);
              el.remove?.();
              reject(new Error(`Failed to load NeoFlash runtime script: ${{src}}`));
            }};
            document.head.appendChild(el);
          }});
          registry.files.set(fileKey, filePromise);
        }}
        pending.push(filePromise);
      }}
      await Promise.all(pending);
    }} finally {{
      globalThis.__neoflashManualMountDepth = Math.max(0, (globalThis.__neoflashManualMountDepth || 1) - 1);
      if (globalThis.__neoflashManualMountDepth === 0) {{
        delete globalThis.__NEOFLASH_MANUAL_MOUNT__;
      }}
    }}
  }})().catch(err => {{
    if (registry.get(runtimeBase) === loadPromise) registry.delete(runtimeBase);
    throw err;
  }});

  registry.set(runtimeBase, loadPromise);
  return loadPromise;
}}

export async function mount(container, options = {{}}) {{
  const [, loadedBundle] = await Promise.all([
    ensureRuntime(options),
    options?.bundle ? Promise.resolve(options.bundle) : loadBundle(options?.baseUrl || MODULE_DIR_URL),
  ]);
  if (loadedBundle && typeof loadedBundle === 'object' && !loadedBundle.as_prelude && typeof globalThis.__neoflashAsIntrinsics === 'string') {{
    Object.defineProperty(loadedBundle, 'as_prelude', {{
      configurable: true,
      enumerable: false,
      writable: true,
      value: globalThis.__neoflashAsIntrinsics,
    }});
  }}
  if (typeof globalThis.NeoFlash?.mount !== 'function') {{
    throw new Error('NeoFlash runtime did not register globalThis.NeoFlash.mount.');
  }}
  const baseUrl = options?.baseUrl
    ? resolveDirUrl(options.baseUrl, pageBaseUrl())
    : MODULE_DIR_URL;
  const runtimeUrl = options?.runtimeUrl
    ? resolveDirUrl(options.runtimeUrl, pageBaseUrl())
    : (SHARED_RUNTIME_URL ? resolveDirUrl(SHARED_RUNTIME_URL, MODULE_DIR_URL) : baseUrl);
  return globalThis.NeoFlash.mount(container, {{
    ...options,
    bundle: loadedBundle,
    baseUrl,
    runtimeUrl,
  }});
}}

export default mount;
"#
    ))
}

pub(crate) fn shared_runtime_files_from(
    bindings: &str,
    wasm: &[u8],
    id: &str,
) -> Vec<(String, Vec<u8>)> {
    let reusable = wrap_reusable_wasm_bindings(bindings);
    let fallback_js = format!(
        "globalThis.NeoFlashWasmBase64 = \"{}\";\n",
        STANDARD.encode(wasm)
    );
    let mut files = vec![
        (
            RUNTIME_ID_FILE.to_owned(),
            format!("globalThis.NeoFlashRuntimeId = \"{id}\";\n").into_bytes(),
        ),
        (BINDINGS_FILE.into(), reusable.into_bytes()),
        (WASM_FALLBACK_FILE.into(), fallback_js.into_bytes()),
        (AS_INTRINSICS_FILE.into(), AS_INTRINSICS.as_bytes().to_vec()),
        ("runtime.js".into(), HOST.as_bytes().to_vec()),
        (WASM_FILE.into(), wasm.to_vec()),
        (NOTICES_FILE.into(), ALGORITHM_NOTICES.as_bytes().to_vec()),
    ];
    files.extend(
        HOST_MODULES
            .iter()
            .map(|(file, source)| ((*file).to_owned(), source.as_bytes().to_vec())),
    );
    files
}

pub(crate) fn measure(
    level: SizeLevel,
    package: &Package,
    name: &str,
    shared: Option<(usize, usize)>,
    cancelled: &mut impl FnMut() -> bool,
) -> Result<Option<SizeEstimate>, ExportError> {
    let single_file = standalone::is_single(&package.files);
    let marker = if single_file {
        Vec::new()
    } else {
        package_marker(&package.files, name, "project")?
    };
    let mut gzip = Vec::with_capacity(package.files.len());
    for (_, bytes) in &package.files {
        if cancelled() {
            return Ok(None);
        }
        gzip.push(gzip_len(bytes));
    }
    let bytes: usize = package
        .files
        .iter()
        .map(|(_, bytes)| bytes.len())
        .sum::<usize>()
        + marker.len();
    let gzip_bytes: usize =
        gzip.iter().sum::<usize>() + if single_file { 0 } else { gzip_len(&marker) };
    let file_gzip = |names: &dyn Fn(&str) -> bool| -> usize {
        package
            .files
            .iter()
            .zip(&gzip)
            .filter(|((name, _), _)| names(name))
            .map(|(_, size)| *size)
            .sum()
    };
    let wasm_gzip = if single_file || package.level.wasm_inline() {
        package
            .files
            .iter()
            .find(|(name, _)| single_file || name == "bundle.js")
            .and_then(|(_, bundle)| {
                let text = std::str::from_utf8(bundle).ok()?;
                let (_, tail) = text.split_once("\"wasm\":")?;
                let start = text.len() - tail.trim_start().strip_prefix('"')?.len();
                let end = start + text[start..].find('"')?;
                Some(gzip_len(&text.as_bytes()[start..end]))
            })
            .unwrap_or_default()
    } else {
        file_gzip(&|name| name == WASM_FILE)
    };
    let runtime_js_gzip = file_gzip(&|name| {
        name.ends_with(".js")
            && name != "bundle.js"
            && name != RUNTIME_ID_FILE
            && name != WASM_FALLBACK_FILE
    });
    let mut parts = vec![
        SizePart {
            kind: "wasm",
            bytes: package.wasm_bytes,
            gzip_bytes: wasm_gzip,
        },
        SizePart {
            kind: "runtime_js",
            bytes: package.runtime_js_bytes,
            gzip_bytes: package.inline_js_gzip.unwrap_or(runtime_js_gzip),
        },
    ];
    if let Some((_, fb_bytes)) = package.files.iter().find(|(n, _)| n == WASM_FALLBACK_FILE) {
        parts.push(SizePart {
            kind: "wasm_fallback",
            bytes: fb_bytes.len(),
            gzip_bytes: file_gzip(&|name| name == WASM_FALLBACK_FILE),
        });
    }
    parts.extend(package.embedded.iter().cloned());
    let is_external_resource =
        |n: &str| n.starts_with("assets/") || n == "sprite_sheet.png" || n == "sprite_sheet.json";
    let ext_res_bytes: usize = package
        .files
        .iter()
        .filter(|(n, _)| is_external_resource(n))
        .map(|(_, b)| b.len())
        .sum();
    if ext_res_bytes > 0 {
        let ext_res_gzip = file_gzip(&is_external_resource);
        parts.push(SizePart {
            kind: "resources",
            bytes: ext_res_bytes,
            gzip_bytes: ext_res_gzip,
        });
    }
    let counted: usize = parts.iter().map(|part| part.bytes).sum();
    let counted_gzip: usize = parts.iter().map(|part| part.gzip_bytes).sum();
    parts.push(SizePart {
        kind: "page",
        bytes: bytes.saturating_sub(counted),
        gzip_bytes: gzip_bytes.saturating_sub(counted_gzip),
    });
    let omitted_titles: BTreeSet<&str> = publish::FAMILIES
        .iter()
        .filter(|family| package.omitted.contains(&family.file))
        .map(|family| family.title)
        .collect();
    let omitted_list: Vec<&str> = omitted_titles.iter().copied().collect();
    Ok((!cancelled()).then_some(SizeEstimate {
        tradeoffs: delivery_tradeoffs(&level, &omitted_list, single_file),
        level,
        files: package.files.len() + usize::from(!single_file),
        bytes,
        gzip_bytes,
        parts,
        shared_runtime_bytes: shared.map(|(bytes, _)| bytes),
        shared_runtime_gzip_bytes: shared.map(|(_, gzip)| gzip),
        omitted_modules: package
            .omitted
            .iter()
            .map(|file| (*file).to_owned())
            .collect(),
    }))
}

pub(crate) fn package_marker(
    files: &[(String, Vec<u8>)],
    name: &str,
    kind: &str,
) -> Result<Vec<u8>, ExportError> {
    let names: Vec<&str> = files.iter().map(|(name, _)| name.as_str()).collect();
    let has_module = files.iter().any(|(file, _)| file == MODULE_FILE);
    let mut marker = serde_json::json!({
        "generator": "NeoFlash",
        "format_version": 1,
        "kind": kind,
        "project": name,
        "files": names,
    });
    if has_module && let Some(map) = marker.as_object_mut() {
        map.insert("module".to_owned(), serde_json::json!(MODULE_FILE));
    }
    Ok(serde_json::to_string_pretty(&marker)?.into_bytes())
}

pub(crate) fn html_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

pub(crate) fn html_document_with_config(
    title: &str,
    width: u32,
    height: u32,
    font_css: &str,
    scripts: &[String],
    a11y_overlay_html: &str,
    config: Option<&HtmlPublishConfig>,
) -> String {
    let script_tags: String = scripts
        .iter()
        .map(|src| format!("  <script defer src=\"{src}\"></script>\n"))
        .collect();
    let font_rules = if font_css.is_empty() {
        String::new()
    } else {
        format!("\n    {font_css}")
    };
    let clean = config.is_some_and(|c| c.chrome.effective_clean());
    let body_attr = if clean { " data-clean=\"true\"" } else { "" };
    let footer_attr = if clean { " hidden" } else { "" };
    let transport_attr = if config.is_some_and(|c| !c.chrome.show_controls) {
        " hidden"
    } else {
        ""
    };
    let status_attr = if config.is_some_and(|c| !c.chrome.show_fps) {
        " hidden"
    } else {
        ""
    };
    let load_attr = if config.is_some_and(|c| !c.chrome.show_load_summary) {
        " hidden"
    } else {
        ""
    };
    let trace_attr = if config.is_some_and(|c| !c.chrome.show_trace) {
        " hidden"
    } else {
        ""
    };
    let loading_attr = if config.is_some_and(|c| !c.preloader) {
        " hidden style=\"display:none\""
    } else {
        ""
    };
    let fullscreen_attr = if config.is_some_and(|c| !c.allow_fullscreen) {
        " hidden"
    } else {
        ""
    };
    let canvas_accel_attr = match config.map(|c| c.acceleration) {
        Some(HtmlAcceleration::GpuWebGl) => " data-acceleration=\"gpu_web_gl\"",
        Some(HtmlAcceleration::Canvas2d) => " data-acceleration=\"canvas2d\"",
        Some(HtmlAcceleration::Software) => " data-acceleration=\"software\"",
        None => "",
    };
    let canvas_output_attr = if config.is_some_and(|c| c.chrome.relay_output_to_host) {
        " data-neoflash-output-endpoint=\"/__neoflash/output\""
    } else {
        ""
    };
    let display_name = if let Some(cfg) = config {
        if cfg.chrome.show_dimensions && !clean {
            format!("{title} · {width}×{height}")
        } else {
            title.to_owned()
        }
    } else {
        title.to_owned()
    };
    let template_css = match config
        .map(|c| c.template)
        .unwrap_or(HtmlTemplate::Responsive)
    {
        HtmlTemplate::Responsive => "",
        HtmlTemplate::FixedStage => "\n    #stage-surface { border: 1px solid #ffffff1a; }",
        HtmlTemplate::Centered => "\n    #stage-surface { border-radius: 6px; overflow: hidden; }",
        HtmlTemplate::Fullscreen => {
            "\n    body { background: #000; }\n    #stage-surface { box-shadow: none; }"
        }
    };
    let clean_css = "\n    body[data-clean=\"true\"] { grid-template-rows: minmax(0,1fr); }\n    body[data-clean=\"true\"] > footer { display: none !important; }\n    body[data-clean=\"true\"] #stage-surface { box-shadow: none; }";
    let is_dom_mode = config.is_some_and(|c| c.render_mode == HtmlRenderMode::Dom);
    let body_render_attr = if is_dom_mode {
        " data-render-mode=\"dom\""
    } else {
        ""
    };
    let dom_css = if is_dom_mode {
        "\n    body[data-render-mode=\"dom\"] #stage { position: absolute; inset: 0; pointer-events: none; opacity: 0; visibility: hidden; }\n    #stage-dom-root[data-nf-hide-cursor], #stage-dom-root[data-nf-hide-cursor] * { cursor: none !important; }\n    #stage-dom-root { position: absolute; inset: 0; display: block; width: 100%; height: 100%; overflow: hidden; transform-origin: 0 0; }\n    .nf-dom-scene { position: absolute; left: 0; top: 0; width: 100%; height: 100%; transform-origin: 0 0; pointer-events: auto; }\n    .nf-dom-container { position: absolute; left: 0; top: 0; transform-origin: 0 0; pointer-events: none; }\n    .nf-dom-button { position: absolute; left: 0; top: 0; transform-origin: 0 0; padding: 0; margin: 0; border: 0; border-radius: 0; background: transparent; color: inherit; min-height: 0; pointer-events: auto; cursor: pointer; text-align: left; }\n    .nf-dom-button:hover, .nf-dom-button:disabled { background: transparent; }\n    .nf-dom-button:focus-visible { outline: 2px solid #7ba9ef; outline-offset: 2px; }\n    .nf-dom-text { position: absolute; left: 0; top: 0; transform-origin: 0 0; margin: 0; padding: 0; line-height: 1.2; }\n    .nf-dom-input { position: absolute; left: 0; top: 0; transform-origin: 0 0; margin: 0; box-sizing: border-box; pointer-events: auto; }\n    .nf-dom-input:focus-visible { outline: 2px solid #7ba9ef; outline-offset: 1px; }\n    .nf-dom-svg { position: absolute; left: 0; top: 0; overflow: visible; transform-origin: 0 0; pointer-events: none; }\n    .nf-dom-bitmap, .nf-dom-video, .nf-dom-canvas-island { position: absolute; left: 0; top: 0; transform-origin: 0 0; pointer-events: none; }"
    } else {
        ""
    };
    let stage_markup = if is_dom_mode {
        let dom_scale = config
            .map(|c| c.scale_mode.as_flash_scale_mode())
            .unwrap_or("showAll");
        let dom_align = config.map(|c| c.stage_align.as_flash_code()).unwrap_or("");
        format!(
            "<canvas id=\"stage\"{canvas_accel_attr}{canvas_output_attr} aria-hidden=\"true\"></canvas><neoflash-stage id=\"stage-dom-root\" data-render-mode=\"dom\" width=\"{width}\" height=\"{height}\" scale-mode=\"{dom_scale}\" align=\"{dom_align}\"></neoflash-stage><div id=\"semantic-layer\"></div>"
        )
    } else {
        format!(
            "<canvas id=\"stage\"{canvas_accel_attr}{canvas_output_attr} aria-label=\"{title}\"></canvas><div id=\"semantic-layer\"></div>{a11y_overlay_html}"
        )
    };
    format!(
        r##"<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title}</title>
  <style>
    :root {{ color-scheme: dark; font: 13px system-ui, sans-serif; }}
    * {{ box-sizing: border-box; }}
    body {{ margin: 0; background: #25272b; color: #d2d6dd; height: 100vh; height: 100dvh; display: grid; grid-template-rows: minmax(0,1fr) auto; overflow: hidden; }}
    #viewport {{ position: relative; overflow: hidden; min-height: 0; min-width: 0; overscroll-behavior: contain; touch-action: pan-x pan-y; outline: none; }}
    #viewport:focus {{ outline: none; }}
    #viewport:fullscreen, #viewport:-webkit-full-screen {{ background: #000; width: 100vw; height: 100vh; overflow: hidden; }}
    #stage-space {{ position: relative; }}
    #stage-surface {{ position: absolute; box-shadow: 0 12px 48px #0005; }}{clean_css}{template_css}
    #stage-surface[data-loading="true"] {{ visibility: hidden; pointer-events: none; box-shadow: none; }}
    canvas {{ display: block; width: 100%; height: 100%; outline: none; }}
    [data-neoflash-text-input] {{ outline: none; scrollbar-width: none; -ms-overflow-style: none; }}
    [data-neoflash-text-input]::-webkit-scrollbar {{ display: none; width: 0; height: 0; }}
    #semantic-layer {{ position: absolute; inset: 0; pointer-events: none; }}
    #stage-a11y-overlay {{ position: absolute; inset: 0; pointer-events: none; overflow: hidden; }}
    footer {{ display: flex; flex-wrap: wrap; align-items: center; gap: 8px 12px; padding: 8px 16px; border-top: 1px solid #ffffff12; min-width: 0; }}
    .transport {{ display: flex; flex-wrap: wrap; align-items: center; gap: 8px; }}
    button, select {{ background: #34373e; color: #f3f4f6; border: 1px solid #555a64; border-radius: 4px; font: inherit; padding: 7px 12px; cursor: pointer; min-height: 34px; }}
    button:hover {{ background: #464c58; }}
    button:focus-visible, select:focus-visible {{ outline: 2px solid #7ba9ef; outline-offset: 2px; }}
    button[aria-pressed="true"] {{ background: #405779; }}
    .semantic-target {{ position: absolute; pointer-events: none; padding: 0; margin: 0; border: 0; border-radius: 3px; background: transparent; color: transparent; min-height: 0; font-size: 0; }}
    .semantic-target:hover, .semantic-target:disabled {{ background: transparent; }}
    .semantic-target:focus-visible {{ outline: 3px solid #d4e9ff; outline-offset: 3px; box-shadow: 0 0 0 6px #183d71; }}
    .pan-mode, .pan-mode canvas {{ cursor: grab; }}
    .preview-info {{ display: flex; flex-wrap: wrap; gap: 4px 12px; min-width: min(9em, 100%); flex: 1; }}
    #name {{ overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }}
    #audio-status {{ color: #c6d8ef; }}
    #status {{ font-variant-numeric: tabular-nums; color: #a5acb7; white-space: nowrap; }}
    #load-info {{ font-variant-numeric: tabular-nums; color: #9db4d0; white-space: nowrap; }}
    #trace {{ flex-basis: 100%; min-width: 0; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; line-height: 1.35; min-height: 1.35em; color: #c6d8ef; }}
    #size-report {{ position: fixed; inset: 24px 24px 72px 24px; max-height: calc(100vh - 96px); overflow: auto; margin: 0; z-index: 2; padding: 20px 24px; border: 1px solid #555a64; border-radius: 6px; background: #1d1f24f2; color: #d8dee9; font: 12px/1.45 ui-monospace, SFMono-Regular, Menlo, monospace; white-space: pre; display: none; box-shadow: 0 16px 48px #0009; }}
    #error {{ position: fixed; inset: 24px; max-height: 60vh; overflow: auto; margin: auto; z-index: 2; padding: 24px; border: 1px solid #f19393; background: #351d22; color: #ffe0e0; white-space: pre-wrap; display: none; }}
    #loading {{ position: fixed; inset: 0; display: grid; place-items: center; pointer-events: none; }}
    @media (max-width: 600px) {{ footer {{ padding: 8px; }} .transport {{ gap: 6px; }} .preview-info {{ flex-basis: 100%; }} #name {{ display: none; }} }}{dom_css}{font_rules}
  </style>
{script_tags}</head>
<body{body_render_attr}{body_attr}>
  <main id="viewport" tabindex="-1" aria-label="Project preview"><div id="stage-space"><div id="stage-surface" data-loading="true" role="group" aria-label="{title}">{stage_markup}</div></div></main>
  <footer{footer_attr}><div class="transport" aria-label="Preview controls"{transport_attr}><button id="toggle" type="button">Pause</button><button id="restart" type="button">Restart</button><select id="zoom" aria-label="Preview zoom"><option value="fit">Fit</option><option value="0.25">25%</option><option value="0.5">50%</option><option value="0.75">75%</option><option value="1">100%</option><option value="1.5">150%</option><option value="2">200%</option><option value="4">400%</option></select><button id="pan" type="button" aria-pressed="false" title="Drag the stage to pan. Touch scrolling also works.">Pan</button><button id="fullscreen-toggle" type="button" aria-pressed="false" title="Toggle fullscreen stage"{fullscreen_attr}>Fullscreen</button><button id="audio-toggle" type="button" hidden>Enable audio</button><button id="report-toggle" type="button" aria-pressed="false" title="Show project weight and loaded assets breakdown" hidden>Size report</button></div><div class="preview-info"><span id="name">{display_name}</span><span id="status"{status_attr}></span><span id="load-info"{load_attr}></span><span id="audio-status" role="status" aria-live="polite" aria-atomic="true" hidden></span><span id="trace" role="status" aria-live="polite" aria-atomic="true"{trace_attr}></span></div></footer>
  <div id="loading" role="status"{loading_attr}>Loading project…</div><pre id="size-report" aria-label="Project size and load report"></pre><pre id="error" role="alert"></pre>
</body>
</html>
"##
    )
}

/// Escape XML text / double-quoted attribute characters (`T-260` shared export helper).
pub(crate) fn xml_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}
