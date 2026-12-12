//! Local HTML inputs and the single-document representation of a publication.
use super::*;
use neoflash_core::{ResourcePayload, ResourceUnit, VideoDeploymentMode};
use std::collections::BTreeMap;
use std::io::Read;

const HEADER: &str = "<!doctype html>\n<!-- NeoFlash standalone HTML v1 -->\n";

pub fn is_html_file_path(path: &Path) -> bool {
    !path.is_dir()
        && path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("html") || e.eq_ignore_ascii_case("htm"))
}

pub(crate) fn is_owned(path: &Path) -> bool {
    if !fs::symlink_metadata(path).is_ok_and(|m| m.is_file()) {
        return false;
    }
    let mut prefix = [0; HEADER.len()];
    fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut prefix))
        .is_ok()
        && prefix == HEADER.as_bytes()
}

pub(crate) fn is_single(files: &[(String, Vec<u8>)]) -> bool {
    matches!(files, [(name, bytes)] if name == "index.html" && bytes.starts_with(HEADER.as_bytes()))
}

/// An opt-in media/data directory, never inferred from untrusted ActionScript URLs.
/// Do not follow symlinks, collect hidden files or attach editable source documents.
pub(crate) fn read_local_files(
    root: Option<&Path>,
) -> Result<BTreeMap<String, String>, ExportError> {
    let mut files = BTreeMap::new();
    let Some(root) = root else { return Ok(files) };
    if !fs::symlink_metadata(root)?.is_dir() {
        return Err(ExportError::Options(
            "Local assets must be a directory, not a link.".into(),
        ));
    }
    let mut pending = vec![root.to_path_buf()];
    let mut budget = 512 * 1024 * 1024u64;
    let mut visited = 0;
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            visited += 1;
            if visited > 16384 {
                return Err(ExportError::Options(
                    "Choose a smaller local assets directory (at most 16384 entries).".into(),
                ));
            }
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            let typ = entry.file_type()?;
            let path = entry.path();
            if typ.is_dir() {
                pending.push(path);
                continue;
            }
            if !typ.is_file() {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if !matches!(
                ext.as_str(),
                "swf"
                    | "jpg"
                    | "jpeg"
                    | "png"
                    | "webp"
                    | "gif"
                    | "svg"
                    | "avif"
                    | "avi"
                    | "flv"
                    | "f4v"
                    | "mp4"
                    | "m4v"
                    | "webm"
                    | "ogv"
                    | "mp3"
                    | "ogg"
                    | "wav"
                    | "m4a"
                    | "aac"
                    | "flac"
                    | "json"
                    | "xml"
                    | "txt"
                    | "csv"
                    | "bin"
                    | "vtt"
                    | "srt"
                    | "woff"
                    | "woff2"
                    | "ttf"
                    | "otf"
            ) {
                continue;
            }
            let name = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .ok_or_else(|| ExportError::Options("Local asset filenames must be UTF-8.".into()))?
                .replace(std::path::MAIN_SEPARATOR, "/");
            validate_package_relative_path(&name)?;
            let limit = budget.min(if ext == "swf" { 64 } else { 16 } * 1024 * 1024);
            let mut raw = Vec::new();
            fs::File::open(&path)?
                .take(limit + 1)
                .read_to_end(&mut raw)?;
            if raw.len() as u64 > limit {
                return Err(ExportError::Options(format!(
                    "Local asset '{name}' exceeds the portable limit (16 MiB per file, 64 MiB per SWF, 512 MiB total)."
                )));
            }
            budget -= raw.len() as u64;
            files.insert(name, STANDARD.encode(raw));
        }
    }
    Ok(files)
}

/// Legacy sites often keep a .flv address after replacing the file with browser media.
/// Use the same header tests as the timeline validator for both preview and publication.
pub fn native_video_mime(header: &[u8]) -> Option<&'static str> {
    if header.len() >= 12 && &header[4..8] == b"ftyp" {
        Some("video/mp4")
    } else if header.starts_with(&[0x1a, 0x45, 0xdf, 0xa3]) {
        Some("video/webm")
    } else if header.starts_with(b"OggS") {
        Some("video/ogg")
    } else {
        None
    }
}

/// Use the same offline codecs as Library video. Bound conversions to one clip at a time.
/// The alias points into a private namespace so a sibling MP4 cannot be overwritten.
pub(crate) fn convert_local_video(
    files: &mut BTreeMap<String, String>,
    published: &Project,
    aliases: &mut BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) -> Result<(), ExportError> {
    let names = files
        .keys()
        .filter(|name| {
            let lower = name.to_ascii_lowercase();
            lower.ends_with(".flv") || lower.ends_with(".f4v") || lower.ends_with(".avi")
        })
        .cloned()
        .collect::<Vec<_>>();
    for path in names {
        let raw = STANDARD
            .decode(&files[&path])
            .map_err(|e| ExportError::Options(e.to_string()))?;
        let (ext, encoded) = if let Some(native) = native_video_mime(&raw) {
            (
                native.trim_start_matches("video/"),
                files.remove(&path).unwrap(),
            )
        } else {
            let mime = if neoflash_core::timeline_video::is_flv_bytes(&raw) {
                "video/x-flv"
            } else if neoflash_core::is_avi_bytes(&raw) {
                "video/x-msvideo"
            } else {
                warnings.push(format!(
                    "Local video '{path}' has an invalid container header."
                ));
                continue;
            };
            let mut media = Project::blank();
            media.resources.push(
                ResourceUnit::from_bytes("local", &path, mime, &raw)
                    .map_err(|e| ExportError::Options(e.to_string()))?,
            );
            let (notes, converted) = transcode_avi_resources_for_html5(&mut media);
            warnings.extend(notes);
            if !converted.contains_key(&path) {
                continue;
            }
            files.remove(&path);
            let clip = &media.resources[0];
            (
                if clip.media_type == "video/webm" {
                    "webm"
                } else {
                    "mp4"
                },
                clip.data_base64.to_string(),
            )
        };
        let name = format!("__nfmedia/{}.{ext}", neoflash_core::sha256_hex(&raw));
        if published.resources.iter().any(|r| r.path == name) {
            return Err(ExportError::Options(format!(
                "Local video alias conflicts with '{name}'."
            )));
        }
        if files.get(&name).is_some_and(|s| *s != encoded) {
            return Err(ExportError::Options(format!(
                "Local video alias conflicts with '{name}'."
            )));
        }
        files.insert(name.clone(), encoded);
        aliases.insert(path, name);
    }
    Ok(())
}

// Resolve the authored deployment before editing either the span or its resource.
// A URL-only video can be supplied by the explicitly selected asset directory.
pub(crate) fn embed_videos(
    project: &mut Project,
    local: &mut BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) -> Result<(), ExportError> {
    let sources = neoflash_core::timeline_video_sources(project);
    let mut paths = BTreeMap::new();
    for (id, spec) in sources {
        if spec.mode == VideoDeploymentMode::Embedded {
            continue;
        }
        let path = spec.url_or_path;
        let index = project.resources.iter().position(|r| r.id == id);
        let already_embedded = index.is_some_and(|i| !project.resources[i].data_base64.is_empty());
        if !already_embedded && spec.mode == VideoDeploymentMode::Progressive {
            warnings.push(format!("Progressive video '{id}' still requires its HTTP(S) server. Import its bytes for offline playback."));
            continue;
        }
        if !already_embedded {
            let encoded = local.get(&path).ok_or_else(|| ExportError::Options(format!(
                "Missing local video '{path}'. Import the media or select its parent folder in Local assets.")))?;
            let bytes = STANDARD
                .decode(encoded)
                .map_err(|e| ExportError::Options(e.to_string()))?;
            if let Some(i) = index {
                project.resources[i].data_base64 = ResourcePayload::from_bytes(bytes);
            } else {
                let rid = format!("html-video-{}", project.resources.len());
                project.resources.push(
                    ResourceUnit::from_bytes(&rid, &path, &spec.mime_type, &bytes)
                        .map_err(|e| ExportError::Options(e.to_string()))?,
                );
                paths.insert(path.clone(), rid);
            }
        }
        if let Some(i) = index {
            project.resources[i].video_source = None;
            if project.resources[i].path == path {
                local.remove(&path);
            }
        }
    }
    for key in project
        .symbols
        .iter_mut()
        .flat_map(|s| &mut s.timeline.layers)
        .flat_map(|l| &mut l.keyframes)
    {
        let Some(span) = &mut key.video else { continue };
        if span.resource.is_empty()
            && let Some(path) = &span.external_path
            && let Some(id) = paths.get(path)
        {
            span.resource = id.clone();
        }
        if project
            .resources
            .iter()
            .any(|r| r.id == span.resource && !r.data_base64.is_empty())
        {
            span.deployment = VideoDeploymentMode::Embedded;
            span.external_path = None;
            span.stream_url = None;
        }
    }
    for path in paths.keys() {
        local.remove(path);
    }
    Ok(())
}

pub(crate) fn render(
    shell: &str,
    scripts: &[String],
    files: &[(String, Vec<u8>)],
    bundle: &str,
    local: &BTreeMap<String, String>,
) -> Result<Vec<u8>, ExportError> {
    let shell = shell
        .strip_prefix("<!doctype html>\n")
        .and_then(|s| s.strip_suffix("</body>\n</html>\n"))
        .ok_or_else(|| ExportError::Options("Missing standalone HTML insertion point.".into()))?;
    let mut html = String::with_capacity(
        shell.len()
            + bundle.len()
            + files.iter().map(|(_, b)| b.len()).sum::<usize>()
            + local.values().map(String::len).sum::<usize>(),
    );
    html.push_str(HEADER);
    html.push_str(shell);
    html.push_str("<template id=\"neoflash-notices\">");
    html.push_str(&html_escape(ALGORITHM_NOTICES));
    html.push_str("</template>\n");
    // Classic inline scripts run immediately, so insert after the DOM in original defer order.
    let mut json_range = 0..0;
    for name in scripts {
        if name == "bundle.js" {
            // Escape '<' only in JSON (including comments and mixed-case script terminators).
            // JSON.parse preserves authored keys such as "__proto__" as ordinary data.
            html.push_str("<script id=\"neoflash-project\" type=\"application/json\">");
            let start = html.len();
            push_json(&mut html, bundle);
            json_range = start..html.len();
            html.push_str("</script>\n<script>globalThis.NeoFlashBundle=JSON.parse(document.getElementById('neoflash-project').textContent);document.getElementById('neoflash-project').remove();</script>\n");
            if !local.is_empty() {
                html.push_str(
                    "<script>globalThis.NeoFlashBundle.local_files=Object.create(null);</script>\n",
                );
                // Individual segments keep large folders below JS engine string/parser limits.
                for (path, data) in local {
                    html.push_str("<script>globalThis.NeoFlashBundle.local_files[");
                    push_json(&mut html, &serde_json::to_string(path)?);
                    html.push_str("]=\"");
                    html.push_str(data);
                    html.push_str("\";document.currentScript.remove();</script>\n");
                }
            }
            continue;
        }
        let source = files
            .iter()
            .find(|(n, _)| n == name)
            .ok_or_else(|| ExportError::MissingRuntime(name.clone()))?;
        let source = std::str::from_utf8(&source.1)
            .map_err(|_| ExportError::MissingRuntime(name.clone()))?;
        // Never rewrite JS operators, string literals or template strings in host modules.
        if source.contains("<!--") || source.to_ascii_lowercase().contains("</script") {
            html.push_str("<script src=\"data:text/javascript;charset=utf-8;base64,");
            STANDARD.encode_string(source, &mut html);
            html.push_str("\"></script>\n");
        } else {
            html.push_str("<script>\n");
            html.push_str(source);
            html.push_str("\n</script>\n");
        }
    }
    html.push_str("</body>\n</html>\n");
    let total = html.len();
    let mut bytes = html.into_bytes();
    package_assembler::stamp_package_bytes(&mut bytes[json_range], total)?;
    Ok(bytes)
}

fn push_json(out: &mut String, s: &str) {
    let mut parts = s.split('<');
    out.push_str(parts.next().unwrap_or_default());
    for part in parts {
        out.push_str("\\u003c");
        out.push_str(part);
    }
}
