//! Foreign script policy diagnostics, skipped-script stripping, script compilation, and publish sanitization.

use super::*;

/// Inspects a project for graphics features that cannot be represented as pure semantic HTML/SVG
/// in [`HtmlRenderMode::Dom`] and will therefore render inside scoped `<canvas>` islands (`T-307`).
pub fn dom_publish_diagnostics(project: &Project) -> Vec<String> {
    let mut diagnostics = Vec::new();
    for symbol in &project.symbols {
        let mut has_filters = false;
        let mut has_non_css_blend = false;
        let mut has_bitmap_fill = false;
        for layer in &symbol.timeline.layers {
            if !layer.properties.filters.is_empty() {
                has_filters = true;
            }
            for key in &layer.keyframes {
                if !key.filters.is_empty() {
                    has_filters = true;
                }
                if !key.bitmap_fills.is_empty() {
                    has_bitmap_fill = true;
                }
                for element in &key.elements {
                    if !element.filters.is_empty() {
                        has_filters = true;
                    }
                    if matches!(
                        element.blend_mode,
                        neoflash_core::BlendMode::Add
                            | neoflash_core::BlendMode::Subtract
                            | neoflash_core::BlendMode::Invert
                            | neoflash_core::BlendMode::Alpha
                            | neoflash_core::BlendMode::Erase
                    ) {
                        has_non_css_blend = true;
                    }
                }
            }
        }
        let mut reasons = Vec::new();
        if has_filters {
            reasons.push("bitmap filters");
        }
        if has_non_css_blend {
            reasons.push("composited blend modes");
        }
        if has_bitmap_fill {
            reasons.push("bitmap pattern fills");
        }
        if !reasons.is_empty() {
            diagnostics.push(format!(
                "DOM publish mode: symbol '{}' uses {} that cannot be expressed as pure semantic DOM; rendering affected artwork in scoped <canvas> islands.",
                symbol.name,
                reasons.join(", ")
            ));
        }
    }
    diagnostics
}

#[derive(Serialize)]
pub(crate) struct ProgramBundle<'a> {
    pub(crate) code: &'a str,
    pub(crate) class_names: &'a [String],
    pub(crate) source_url: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_map: Option<&'a neoflash_script::SourceMap>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) source_locations: Vec<neoflash_script::RuntimeSourceLocation>,
}

/// Reports current publish limitations before the user exports their work, excluding located
/// foreign-script policy warnings when a caller (`Compiler errors`) already emits script-located
/// rows for them.
pub fn export_warnings_without_foreign_scripts(project: &Project) -> Vec<String> {
    let embedded = embedded_font_families(project);
    let mut fonts = BTreeSet::new();
    let mut warnings = Vec::new();
    for symbol in &project.symbols {
        for layer in &symbol.timeline.layers {
            for key in &layer.keyframes {
                for element in &key.elements {
                    match &element.kind {
                        ElementKind::Text { font_family, .. } => {
                            fonts.insert(font_family.clone());
                        }
                        ElementKind::TextBox { format, .. } => {
                            let embedded_only = format
                                .field_options()
                                .is_some_and(|options| options.embed_fonts);
                            if embedded_only {
                                if !has_embedded_font_face(
                                    project,
                                    &format.font,
                                    format.bold,
                                    format.italic,
                                ) {
                                    let style = match (format.bold, format.italic) {
                                        (true, true) => "Bold Italic",
                                        (true, false) => "Bold",
                                        (false, true) => "Italic",
                                        (false, false) => "Regular",
                                    };
                                    let field = if element.name.trim().is_empty() {
                                        element.id.as_str()
                                    } else {
                                        element.name.as_str()
                                    };
                                    warnings.push(format!(
                                        "Text field '{field}' requires embedded font '{}' ({style}), but no matching embedded face is configured. Select the field, open Properties ▸ Embed font ▸ Embedding…, and add that face before publishing; embedded-only text can otherwise be blank.",
                                        format.font
                                    ));
                                }
                            } else {
                                fonts.insert(format.font.clone());
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    warnings.extend(
        fonts
            .into_iter()
            .filter(|font| !embedded.contains(&font.to_ascii_lowercase()))
            .map(|font| format!(
                "Font '{font}' is referenced by name, not embedded. Visitors need this font installed; otherwise the browser uses a fallback."
            )),
    );
    let mut placed_or_linked_resources = BTreeSet::<String>::new();
    for symbol in &project.symbols {
        for layer in &symbol.timeline.layers {
            for key in &layer.keyframes {
                for element in &key.elements {
                    if let ElementKind::Bitmap { resource_id, .. } = &element.kind {
                        placed_or_linked_resources.insert(resource_id.clone());
                    }
                }
                for fill in &key.bitmap_fills {
                    placed_or_linked_resources.insert(fill.resource_id.clone());
                }
                if let Some(sound) = &key.sound {
                    placed_or_linked_resources.insert(sound.resource.clone());
                }
                if let Some(video) = &key.video {
                    placed_or_linked_resources.insert(video.resource.clone());
                }
            }
        }
    }
    let script_corpus = publish::script_corpus(project);
    if !script_corpus.trim().is_empty() {
        let script_literals = extract_script_string_literals(&script_corpus);
        for res in &project.resources {
            if is_font_resource(res)
                || Project::is_internal_metadata_resource(res)
                || crate::fla_preflight::is_internal_provenance_resource(res)
            {
                continue;
            }
            let normalized = res
                .path
                .trim()
                .replace('\\', "/")
                .trim_start_matches("./")
                .trim_start_matches('/')
                .to_owned();
            let basename = normalized.rsplit('/').next().unwrap_or(&normalized);
            let stem = basename
                .rsplit_once('.')
                .map(|(s, _)| s)
                .unwrap_or(basename);
            let first_dot_stem = basename.split_once('.').map(|(s, _)| s).unwrap_or(basename);
            let referenced = [
                res.id.as_str(),
                normalized.as_str(),
                basename,
                stem,
                first_dot_stem,
            ]
            .into_iter()
            .filter(|cand| !cand.is_empty())
            .any(|cand| script_literals.contains(cand));
            if referenced {
                placed_or_linked_resources.insert(res.id.clone());
            }
        }
    }
    let unreferenced_non_font_resources = project
        .resources
        .iter()
        .filter(|res| {
            !is_font_resource(res)
                && !Project::is_internal_metadata_resource(res)
                && !crate::fla_preflight::is_internal_provenance_resource(res)
                && !placed_or_linked_resources.contains(&res.id)
        })
        .count();
    if unreferenced_non_font_resources > 0 {
        warnings.push(format!("{} project resource(s) are embedded and available by their relative paths. Embedding bytes alone does not create display placements or install fonts.", unreferenced_non_font_resources));
    }
    if project.html_render_mode() == HtmlRenderMode::Dom {
        warnings.extend(dom_publish_diagnostics(project));
    }
    warnings
}

pub(crate) fn extract_script_string_literals(corpus: &str) -> BTreeSet<String> {
    let mut literals = BTreeSet::new();
    let bytes = corpus.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                continue;
            }
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            i += 1;
            let start = i;
            let mut out = String::new();
            let mut has_escape = false;
            let mut closed = false;
            while i < bytes.len() {
                let c = bytes[i];
                if c == b'\\' && i + 1 < bytes.len() {
                    if !has_escape {
                        out.push_str(&corpus[start..i]);
                        has_escape = true;
                    }
                    let esc = bytes[i + 1];
                    match esc {
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'\\' => out.push('\\'),
                        b'"' => out.push('"'),
                        b'\'' => out.push('\''),
                        _ => {
                            if let Some(ch) = corpus[i + 1..].chars().next() {
                                out.push(ch);
                                i += 1 + ch.len_utf8();
                                continue;
                            }
                        }
                    }
                    i += 2;
                    continue;
                }
                if c == quote {
                    if !has_escape {
                        out.push_str(&corpus[start..i]);
                    }
                    closed = true;
                    i += 1;
                    break;
                }
                if c == b'\n' || c == b'\r' {
                    break;
                }
                if has_escape && let Some(ch) = corpus[i..].chars().next() {
                    out.push(ch);
                    i += ch.len_utf8();
                    continue;
                }
                i += 1;
            }
            if closed && !out.is_empty() {
                literals.insert(out);
            }
            continue;
        }
        i += 1;
    }
    literals
}

/// Reports current publish limitations before the user exports their work.
pub fn export_warnings(project: &Project) -> Vec<String> {
    let mut warnings = export_warnings_without_foreign_scripts(project);
    for (loc, msg, _) in foreign_script_policy_entries(project) {
        warnings.push(format!("{loc}: {msg}"));
    }
    warnings
}

pub(crate) fn foreign_script_policy_entries(project: &Project) -> Vec<(String, String, bool)> {
    let Some(proj_lang) = project.script_language else {
        return Vec::new();
    };
    let also_compat = project.also_compile_compatible_scripts;
    let mut entries = Vec::new();
    let mut record = |loc: String, lang: neoflash_core::ScriptLanguage| match project
        .script_disposition_for(proj_lang, also_compat, lang)
    {
        neoflash_core::ScriptDisposition::CompiledPrimary => {}
        neoflash_core::ScriptDisposition::CompiledCompatibleWithWarning => {
            entries.push((
                loc,
                format!(
                    "Compiled as compatible language: script is {}, project uses {}.",
                    lang.display_label(),
                    proj_lang.display_label()
                ),
                false,
            ));
        }
        neoflash_core::ScriptDisposition::SkippedForeign => {
            entries.push((
                loc,
                format!(
                    "Skipped when publishing: script is {}, project uses {}.",
                    lang.display_label(),
                    proj_lang.display_label()
                ),
                true,
            ));
        }
    };
    for unit in &project.sources {
        record(unit.path.clone(), unit.language);
    }
    for symbol in &project.symbols {
        for frame in &symbol.timeline.scripts {
            if !frame.script.source.trim().is_empty() {
                record(
                    format!("{} / frame {}", symbol.name, frame.frame + 1),
                    frame.script.language,
                );
            }
        }
        for layer in &symbol.timeline.layers {
            for key in &layer.keyframes {
                for element in &key.elements {
                    for handler in &element.scripts {
                        if !handler.script.source.trim().is_empty() {
                            let elem_label = if element.name.trim().is_empty() {
                                element.id.as_str()
                            } else {
                                element.name.as_str()
                            };
                            record(
                                format!(
                                    "{} / {} / frame {} / {} / {:?}",
                                    symbol.name,
                                    layer.name,
                                    key.frame + 1,
                                    elem_label,
                                    handler.event
                                ),
                                handler.script.language,
                            );
                        }
                    }
                }
            }
        }
    }
    entries
}

pub(crate) fn source_unit_defines_class(unit: &neoflash_core::SourceUnit, short: &str) -> bool {
    if short.is_empty() {
        return false;
    }
    if unit.language.is_actionscript()
        && unit
            .path
            .rsplit(['/', '\\'])
            .next()
            .and_then(|file| file.strip_suffix(".as"))
            .is_some_and(|stem| stem == short)
    {
        return true;
    }
    let needle = format!("class {short}");
    let mut rest = unit.source.as_str();
    while let Some(pos) = rest.find(&needle) {
        let before_ok = pos == 0
            || !rest[..pos]
                .chars()
                .next_back()
                .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$');
        let after = &rest[pos + needle.len()..];
        let after_ok = !after
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$');
        if before_ok && after_ok {
            return true;
        }
        rest = &rest[pos + 5..];
    }
    false
}

pub(crate) fn strip_skipped_foreign_scripts(project: &Project) -> std::borrow::Cow<'_, Project> {
    let Some(proj_lang) = project.script_language else {
        return std::borrow::Cow::Borrowed(project);
    };
    let also_compat = project.also_compile_compatible_scripts;
    let is_skipped = |lang: neoflash_core::ScriptLanguage| {
        !project
            .script_disposition_for(proj_lang, also_compat, lang)
            .is_compiled()
    };
    let has_skipped = project.sources.iter().any(|u| is_skipped(u.language))
        || project.symbols.iter().any(|s| {
            s.timeline
                .scripts
                .iter()
                .any(|fs| is_skipped(fs.script.language))
                || s.timeline.layers.iter().any(|l| {
                    l.keyframes.iter().any(|k| {
                        k.elements
                            .iter()
                            .any(|e| e.scripts.iter().any(|os| is_skipped(os.script.language)))
                    })
                })
        });
    if !has_skipped {
        return std::borrow::Cow::Borrowed(project);
    }
    let skipped_units: Vec<&neoflash_core::SourceUnit> = project
        .sources
        .iter()
        .filter(|u| is_skipped(u.language))
        .collect();
    let mut copy = project.clone();
    copy.sources.retain(|u| !is_skipped(u.language));
    if !skipped_units.is_empty() {
        let defined_only_in_skipped = |qname: &str| {
            let short = qname.rsplit('.').next().unwrap_or(qname).trim();
            !short.is_empty()
                && skipped_units
                    .iter()
                    .any(|u| source_unit_defines_class(u, short))
                && !copy
                    .sources
                    .iter()
                    .any(|u| source_unit_defines_class(u, short))
        };
        if copy
            .document_class
            .as_deref()
            .is_some_and(defined_only_in_skipped)
        {
            copy.document_class = None;
        }
        for sym in &mut copy.symbols {
            if sym
                .class_name
                .as_deref()
                .is_some_and(defined_only_in_skipped)
            {
                sym.class_name = None;
            }
        }
    }
    for sym in &mut copy.symbols {
        sym.timeline
            .scripts
            .retain(|fs| !is_skipped(fs.script.language));
        for layer in &mut sym.timeline.layers {
            for key in &mut layer.keyframes {
                for el in &mut key.elements {
                    el.scripts.retain(|os| !is_skipped(os.script.language));
                }
            }
        }
    }
    std::borrow::Cow::Owned(copy)
}

pub(crate) fn compile_scripts(
    project: &Project,
    program: &neoflash_script::ProjectProgram,
) -> Result<Vec<CompiledScript>, ExportError> {
    let mut scripts: Vec<CompiledScript> = Vec::new();
    let mut failures = Vec::new();
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    let mut add = |script: &Script, location: String| {
        if script.source.trim().is_empty() {
            return;
        }
        if let Some(proj_lang) = project.script_language
            && !project
                .script_disposition_for(
                    proj_lang,
                    project.also_compile_compatible_scripts,
                    script.language,
                )
                .is_compiled()
        {
            return;
        }
        let key = serde_json::to_string(script).expect("Script contains only serializable strings");
        if let Some(&index) = seen.get(&key) {
            if !scripts[index].locations.contains(&location) {
                scripts[index].locations.push(location);
            }
            return;
        }
        let source_url = format!("neoflash-script-{}.js", scripts.len());
        match neoflash_script::compile_with_program_source_map(script, program, &location) {
            Ok(compiled) => {
                seen.insert(key, scripts.len());
                scripts.push(CompiledScript {
                    language: script.language,
                    source: script.source.clone(),
                    code: compiled.code,
                    locations: vec![location.clone()],
                    location,
                    source_url,
                    source_locations: compiled.source_map.runtime_locations(),
                    source_map: compiled.source_map,
                });
            }
            Err(errors) => {
                for error in errors {
                    failures.push(format!(
                        "{location}, line {}, column {}: {}",
                        error.line, error.column, error.message
                    ));
                }
            }
        }
    };
    for symbol in &project.symbols {
        for frame in &symbol.timeline.scripts {
            add(
                &frame.script,
                format!("{} / frame {}", symbol.name, frame.frame + 1),
            );
        }
        for layer in &symbol.timeline.layers {
            for key in &layer.keyframes {
                for element in &key.elements {
                    for handler in &element.scripts {
                        add(
                            &handler.script,
                            format!(
                                "{} / {} / frame {} / {} / {:?}",
                                symbol.name,
                                layer.name,
                                key.frame + 1,
                                element.name,
                                handler.event
                            ),
                        );
                    }
                }
            }
        }
    }
    // Runtime dispatch currently identifies script text, not its authored placement.
    // Give deduplicated text an honest shared identity instead of claiming the first frame.
    for (index, script) in scripts.iter_mut().enumerate() {
        if script.locations.len() > 1 {
            let name = format!("Shared script {}", index + 1);
            for source in &mut script.source_map.sources {
                if *source == script.location {
                    *source = name.clone();
                }
            }
            for location in &mut script.source_locations {
                if location.source == script.location {
                    location.source = name.clone();
                }
            }
            script.location = name;
        }
    }
    if failures.is_empty() {
        Ok(scripts)
    } else {
        Err(ExportError::Scripts(failures.join("\n")))
    }
}

/// Authoring-only data that never reaches the published bundle: ruler guides, internal
/// FLA/SWF/SWC import provenance chunks, and foreign scripts skipped by `R-102` policy.
/// Returns a stripped copy only when there is something to strip.
pub(crate) fn publishable(project: &Project) -> Option<Project> {
    let has_guides = project
        .symbols
        .iter()
        .any(|symbol| !symbol.timeline.guides.is_empty());
    let has_provenance = project
        .resources
        .iter()
        .any(crate::fla_preflight::is_internal_provenance_resource);
    let stripped = strip_skipped_foreign_scripts(project);
    if !has_guides && !has_provenance && matches!(stripped, std::borrow::Cow::Borrowed(_)) {
        return None;
    }
    let mut copy = stripped.into_owned();
    if has_guides {
        for symbol in &mut copy.symbols {
            symbol.timeline.guides.clear();
        }
    }
    if has_provenance {
        copy.resources
            .retain(|res| !crate::fla_preflight::is_internal_provenance_resource(res));
    }
    Some(copy)
}

#[cfg(test)]
mod skipped_foreign_export_tests {
    use super::*;
    use neoflash_core::{FrameScript, Script, ScriptLanguage, SourceUnit};

    #[test]
    fn strip_skipped_foreign_scripts_clears_inline_class_declarations_and_omits_unused_modules() {
        let mut project = Project::blank();
        project.script_language = Some(ScriptLanguage::JavaScript);
        project.also_compile_compatible_scripts = false;
        project.document_class = Some("app.LegacyMain".into());

        // Filename stem `bundle_classes` does NOT match `LegacyMain` or `EnemyClip`,
        // so `class <short>` matching inside skipped source units is required.
        project.sources.push(SourceUnit {
            id: "as3_bundle".into(),
            path: "src/bundle_classes.as".into(),
            language: ScriptLanguage::ActionScript3,
            source: "package app { public class LegacyMain {} public class EnemyClip {} }".into(),
        });
        // Skipped foreign AS2 frame script referencing XML/ExternalInterface must NOT keep
        // those optional host modules in `SizeLevel::Compact` or count toward `published`.
        project.symbols[0].class_name = Some("app.EnemyClip".into());
        project.symbols[0].timeline.scripts.push(FrameScript {
            layer: None,
            frame: 0,
            script: Script {
                language: ScriptLanguage::ActionScript2,
                source: "var doc = new XML('<x/>'); ExternalInterface.call('ping');".into(),
            },
        });

        let stripped = strip_skipped_foreign_scripts(&project);
        assert_eq!(stripped.document_class, None);
        assert_eq!(stripped.symbols[0].class_name, None);
        assert!(stripped.sources.is_empty());
        assert!(stripped.symbols[0].timeline.scripts.is_empty());
        assert!(publish::script_corpus(&stripped).trim().is_empty());

        let sources = HOST_MODULES.iter().copied().collect();
        let omitted = publish::omitted_modules(&stripped, &sources);
        assert!(
            omitted.contains_key("xml.js") && omitted.contains_key("external.js"),
            "Compact module pruning on stripped project should omit xml.js and external.js, got: {:?}",
            omitted.keys().collect::<Vec<_>>()
        );
    }

    fn build_synthetic_vp6_flv(vp6a_alpha: bool) -> Vec<u8> {
        fn amf_num(out: &mut Vec<u8>, key: &str, val: f64) {
            out.extend_from_slice(&(key.len() as u16).to_be_bytes());
            out.extend_from_slice(key.as_bytes());
            out.push(0x00);
            out.extend_from_slice(&val.to_be_bytes());
        }
        let mut vp6_raw = vec![0x41_u8, 0x46, 0x00, 0x20, 1, 1, 1, 1];
        vp6_raw.extend_from_slice(&[0_u8; 64]);
        let (tag_hdr, codec_id, pkt_body) = if vp6a_alpha {
            let mut body = vec![0x00_u8, 0x00, 0x00, vp6_raw.len() as u8];
            body.extend_from_slice(&vp6_raw);
            body.extend_from_slice(&vp6_raw);
            (0x15_u8, 5.0, body)
        } else {
            let mut body = vec![0x00_u8];
            body.extend_from_slice(&vp6_raw);
            (0x14_u8, 4.0, body)
        };
        let mut flv = Vec::new();
        flv.extend_from_slice(b"FLV\x01\x01\x00\x00\x00\x09");
        flv.extend_from_slice(&0_u32.to_be_bytes()); // PrevTagSize0 = 0
        let mut meta = Vec::new();
        meta.push(0x02);
        meta.extend_from_slice(&10_u16.to_be_bytes());
        meta.extend_from_slice(b"onMetaData");
        meta.push(0x08);
        meta.extend_from_slice(&5_u32.to_be_bytes());
        amf_num(&mut meta, "duration", 0.04);
        amf_num(&mut meta, "width", 16.0);
        amf_num(&mut meta, "height", 16.0);
        amf_num(&mut meta, "framerate", 25.0);
        amf_num(&mut meta, "videocodecid", codec_id);
        meta.extend_from_slice(&[0x00, 0x00, 0x09]);
        let meta_size = meta.len() as u32;
        flv.push(18);
        flv.extend_from_slice(&meta_size.to_be_bytes()[1..4]);
        flv.extend_from_slice(&[0; 7]);
        flv.extend_from_slice(&meta);
        flv.extend_from_slice(&(11 + meta_size).to_be_bytes());

        let data_size = (1 + pkt_body.len()) as u32;
        flv.push(9); // Video tag
        flv.extend_from_slice(&data_size.to_be_bytes()[1..4]);
        flv.extend_from_slice(&[0, 0, 0, 0]); // Timestamp = 0ms
        flv.extend_from_slice(&[0, 0, 0]); // StreamID = 0
        flv.push(tag_hdr);
        flv.extend_from_slice(&pkt_body);
        flv.extend_from_slice(&(11 + data_size).to_be_bytes());
        flv
    }

    #[test]
    fn flv_video_resources_decode_for_stage_transcode_for_html5_and_export_to_xfl() {
        use neoflash_core::ResourceUnit;

        let vp6_flv = build_synthetic_vp6_flv(false);
        let vp6a_flv = build_synthetic_vp6_flv(true);

        // 1. Native Stage / offline export decode path (`decode_video_stream_bytes`) — pure Rust,
        //    no FFmpeg dependency required for FLV Sorenson Spark, ScreenVideo, VP6, or VP6A!
        let decoded =
            crate::video::decode_video_stream_bytes("legacy-video-1", "video/x-flv", &vp6_flv)
                .expect("decode VP6 FLV stream in pure Rust");
        assert_eq!(decoded.width, 16);
        assert_eq!(decoded.height, 16);
        assert_eq!(decoded.frames.len(), 1);

        let decoded_alpha =
            crate::video::decode_video_stream_bytes("legacy-video-2", "video/x-flv", &vp6a_flv)
                .expect("decode VP6A FLV stream in pure Rust");
        assert_eq!(decoded_alpha.width, 16);
        assert_eq!(decoded_alpha.height, 16);
        assert_eq!(decoded_alpha.logical_frame_count(), 1);
        assert_eq!(decoded_alpha.frames.len(), 1);

        // 2. HTML5 transcode: VP6 -> MP4 (video/mp4), VP6A -> WebM (video/webm with alpha).
        let mut project = Project::blank();
        project.resources.push(
            ResourceUnit::from_bytes(
                "legacy-video-1",
                "legacy/videos/1/clip.flv",
                "video/x-flv",
                &vp6_flv,
            )
            .unwrap(),
        );
        project.resources.push(
            ResourceUnit::from_bytes(
                "legacy-video-2",
                "legacy/videos/2/alpha.flv",
                "video/x-flv",
                &vp6a_flv,
            )
            .unwrap(),
        );
        let mut transcoded = project.clone();
        let (transcode_warnings, _) = transcode_avi_resources_for_html5(&mut transcoded);
        if crate::video::detect_ffmpeg().is_some() {
            assert!(transcode_warnings.is_empty(), "{transcode_warnings:?}");
            let mp4_res = transcoded.resource("legacy-video-1").unwrap();
            assert_eq!(mp4_res.media_type, "video/mp4");
            assert!(mp4_res.path.ends_with(".mp4"));
            let mp4_bytes = mp4_res.decoded_bytes().unwrap();
            assert!(mp4_bytes.len() >= 12 && &mp4_bytes[4..8] == b"ftyp");

            let webm_res = transcoded.resource("legacy-video-2").unwrap();
            assert_eq!(webm_res.media_type, "video/webm");
            assert!(webm_res.path.ends_with(".webm"));
            let webm_bytes = webm_res.decoded_bytes().unwrap();
            assert!(webm_bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]));
        }

        // 3. `fla_preflight::export_fla_bytes_with_profile` succeeds with 0 blocking items
        //    on FLV video + Keyframe.video + linked sound + multi-part `legacy/source.fla.part00`.
        let wav_bytes = [
            b'R', b'I', b'F', b'F', 44, 0, 0, 0, b'W', b'A', b'V', b'E', b'f', b'm', b't', b' ',
            16, 0, 0, 0, 1, 0, 1, 0, 0x44, 0xAC, 0, 0, 0x88, 0x58, 1, 0, 2, 0, 16, 0, b'd', b'a',
            b't', b'a', 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        ];
        project.resources.push(
            ResourceUnit::from_bytes(
                "ClickSound",
                "legacy/sounds/1/click.wav",
                "audio/wav",
                &wav_bytes,
            )
            .unwrap(),
        );
        project.resources.push(
            ResourceUnit::from_bytes(
                "fla-original-0",
                "legacy/source.fla.part00",
                "application/octet-stream",
                b"chunk0",
            )
            .unwrap(),
        );
        project.symbols[0].timeline.layers[0].keyframes[0].video =
            Some(neoflash_core::TimelineVideoSpan {
                resource: "legacy-video-1".into(),
                sync: neoflash_core::VideoSyncMode::Event,
                start_offset_ms: 100,
                ..Default::default()
            });
        project.symbols[0].timeline.layers[0].keyframes[0]
            .elements
            .push(neoflash_core::Element {
                id: "vid-el-1".into(),
                kind: neoflash_core::ElementKind::Video {
                    width: 16.0,
                    height: 16.0,
                },
                ..Default::default()
            });
        let (_, fla_rep) = crate::fla_preflight::export_fla_bytes_with_profile(
            &project,
            crate::fla_preflight::FlaTargetProfile::AnimateCC,
            &crate::fla_preflight::FlaExportOptions::default(),
        )
        .expect("export_fla_bytes_with_profile on FLV + trimmed span + part00");
        assert!(!fla_rep.has_blocking(), "{:?}", fla_rep.items);
    }
}
