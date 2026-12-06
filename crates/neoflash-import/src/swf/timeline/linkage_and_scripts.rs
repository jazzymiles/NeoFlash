//! SWF symbol linkage, AVM1/AVM2 class & script attachment, and provenance metadata.

use super::*;

pub(super) fn attach_stream_sound(
    snapshots: &mut [FrameSnapshot],
    pending_sounds: &mut Vec<FrameSound>,
    start_frame: u32,
    fs: FrameSound,
) {
    if let Some(snap) = snapshots.get_mut(start_frame as usize) {
        snap.sounds.push(fs);
    } else {
        pending_sounds.push(fs);
    }
}

pub(super) fn prepend_frame_script(
    timeline: &mut Timeline,
    frame: u32,
    lang: ScriptLanguage,
    code: String,
) {
    if frame >= timeline.frame_count {
        return;
    }
    if let Some(existing) = timeline.scripts.iter_mut().find(|s| s.frame == frame) {
        existing.script.source = format!("{code}\n\n{}", existing.script.source);
    } else {
        timeline.scripts.insert(
            0,
            FrameScript {
                layer: None,
                frame,
                script: Script {
                    language: lang,
                    source: code,
                },
            },
        );
    }
}

pub(super) fn normalized_scene_ranges(
    meta: &[(u32, String)],
    total_frames: usize,
) -> Vec<(usize, usize, String)> {
    if meta.is_empty() || total_frames == 0 {
        return Vec::new();
    }
    let mut sorted: Vec<(usize, String)> = meta
        .iter()
        .filter_map(|(off, name)| {
            let idx = *off as usize;
            (idx < total_frames).then(|| {
                let clean = if name.trim().is_empty() {
                    "Scene".to_owned()
                } else {
                    name.trim().to_owned()
                };
                (idx, clean)
            })
        })
        .collect();
    sorted.sort_by_key(|(idx, _)| *idx);
    sorted.dedup_by_key(|(idx, _)| *idx);
    if sorted.first().is_none_or(|(idx, _)| *idx != 0) {
        sorted.insert(0, (0, "Scene 1".into()));
    }
    let mut out = Vec::with_capacity(sorted.len());
    for i in 0..sorted.len() {
        let start = sorted[i].0;
        let end = sorted.get(i + 1).map_or(total_frames, |(next, _)| *next);
        if start < end {
            out.push((start, end, sorted[i].1.clone()));
        }
    }
    out
}

pub(super) fn is_valid_class_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 1024
        && name.split('.').all(|part| {
            !part.is_empty()
                && part.chars().enumerate().all(|(i, c)| {
                    c == '_' || c == '$' || c.is_alphabetic() || (i > 0 && c.is_numeric())
                })
        })
}

pub(super) fn char_symbol_id(characters: &HashMap<u16, SwfCharacter>, cid: u16) -> Option<Id> {
    match characters.get(&cid)? {
        SwfCharacter::GraphicSymbol { symbol_id, .. }
        | SwfCharacter::Button { symbol_id, .. }
        | SwfCharacter::Sprite { symbol_id, .. } => Some(symbol_id.clone()),
        SwfCharacter::InlineText {
            fallback_symbol_id, ..
        } => fallback_symbol_id.clone(),
        SwfCharacter::InlineVideo {
            fallback_symbol_id, ..
        } => Some(fallback_symbol_id.clone()),
    }
}

pub(super) fn apply_linkage_and_abc(
    project: &mut Project,
    characters: &HashMap<u16, SwfCharacter>,
    exports: &[(u16, String)],
    symbol_classes: &[(u16, String)],
    abc_classes: Vec<RecoveredAs3Class>,
    _location: &str,
    _report: &mut ImportReport,
) {
    let mut pure_timeline_classes: HashMap<String, Vec<(u32, String)>> = HashMap::new();
    for cls in &abc_classes {
        if cls.is_pure_timeline_class {
            pure_timeline_classes.insert(
                cls.qualified_name.clone(),
                cls.timeline_frame_scripts.clone(),
            );
        }
    }

    let mut used_export_ids: HashSet<String> = HashSet::new();
    let mut used_exported_classes: HashSet<String> = HashSet::new();

    // 1. Apply AVM1 `ExportAssets`
    for (cid, raw_linkage) in exports {
        let clean: String = raw_linkage
            .chars()
            .filter(|c| !c.is_control())
            .take(512)
            .collect();
        if clean.is_empty() || !used_export_ids.insert(clean.clone()) {
            continue;
        }
        let Some(sym_id) = char_symbol_id(characters, *cid) else {
            continue;
        };
        if sym_id == project.root {
            continue;
        }
        if let Some(sym) = project.symbol_mut(&sym_id) {
            if sym.kind == SymbolKind::Graphic {
                sym.kind = SymbolKind::MovieClip;
            }
            sym.linkage_id = Some(clean.clone());
            // Rename generic `"Sprite N"` to the readable export identifier!
            if sym.name.starts_with("Sprite ") || sym.name.starts_with("Button ") {
                sym.name = clean;
            }
        }
    }

    // 2. Apply AVM2 `SymbolClass`
    let mut omitted_pure_classes: HashSet<String> = HashSet::new();
    for (cid, raw_class) in symbol_classes {
        if !is_valid_class_name(raw_class) {
            continue;
        }
        if *cid == 0 {
            if let Some(fscripts) = pure_timeline_classes.get(raw_class) {
                attach_root_as3_frame_scripts(project, fscripts);
                omitted_pure_classes.insert(raw_class.clone());
            } else if project.document_class.is_none() {
                project.document_class = Some(raw_class.clone());
            }
            continue;
        }

        let Some(sym_id) = char_symbol_id(characters, *cid) else {
            continue;
        };
        if sym_id == project.root {
            continue;
        }
        if let Some(fscripts) = pure_timeline_classes.get(raw_class) {
            if let Some(sym) = project.symbol_mut(&sym_id) {
                if sym.kind == SymbolKind::Graphic {
                    sym.kind = SymbolKind::MovieClip;
                }
                attach_as3_frame_scripts(&mut sym.timeline, fscripts);
            }
            omitted_pure_classes.insert(raw_class.clone());
            continue;
        }

        if !used_exported_classes.insert(raw_class.clone()) {
            continue;
        }
        if let Some(sym) = project.symbol_mut(&sym_id) {
            if sym.kind == SymbolKind::Graphic {
                sym.kind = SymbolKind::MovieClip;
            }
            sym.class_name = Some(raw_class.clone());
            if sym.linkage_id.is_none() && used_export_ids.insert(raw_class.clone()) {
                sym.linkage_id = Some(raw_class.clone());
            }
            let short = raw_class.rsplit('.').next().unwrap_or(raw_class);
            if sym.name.starts_with("Sprite ") || sym.name.starts_with("Button ") {
                sym.name = short.to_owned();
            }
        }
    }

    // Also handle Flash SWFs that omit `SymbolClass(0, ...MainTimeline)` when `MainTimeline` is a pure timeline class.
    for (qname, fscripts) in &pure_timeline_classes {
        if (qname.ends_with(".MainTimeline") || qname == "MainTimeline")
            && !omitted_pure_classes.contains(qname)
        {
            attach_root_as3_frame_scripts(project, fscripts);
            omitted_pure_classes.insert(qname.clone());
        }
    }

    // 3. Populate `project.sources` with decompiled `.as` files (excluding omitted auto-generated timeline classes).
    let mut used_paths_lower: HashSet<String> = project
        .sources
        .iter()
        .map(|u| u.path.to_lowercase())
        .collect();
    let mut total_src_bytes: usize = project.sources.iter().map(|u| u.source.len()).sum();
    for (idx, cls) in abc_classes.into_iter().enumerate() {
        if omitted_pure_classes.contains(&cls.qualified_name) {
            continue;
        }
        if cls.source.len() > 1_048_576
            || total_src_bytes + cls.source.len() > 16 * 1024 * 1024
            || project.sources.len() >= 4096
        {
            break;
        }
        let mut path = cls.source_path;
        if !used_paths_lower.insert(path.to_lowercase()) {
            path = format!("{}-{idx}.as", path.strip_suffix(".as").unwrap_or(&path));
            if !used_paths_lower.insert(path.to_lowercase()) {
                continue;
            }
        }
        total_src_bytes += cls.source.len();
        project.sources.push(SourceUnit {
            id: format!("swf-as3-src-{}", idx + 1),
            path,
            language: ScriptLanguage::ActionScript3,
            source: cls.source,
        });
    }
}

pub(super) fn collect_placed_symbol_ids(
    root_snapshots: &[FrameSnapshot],
    symbols: &[Symbol],
    characters: &HashMap<u16, SwfCharacter>,
) -> HashSet<Id> {
    let mut placed = HashSet::new();
    for snap in root_snapshots {
        for slot in snap.slots.values() {
            if let Some(symbol_id) = char_symbol_id(characters, slot.character_id) {
                placed.insert(symbol_id);
            }
        }
    }
    for sym in symbols {
        for layer in &sym.timeline.layers {
            for kf in &layer.keyframes {
                for el in &kf.elements {
                    if let ElementKind::Instance { symbol_id, .. } = &el.kind {
                        placed.insert(symbol_id.clone());
                    }
                }
            }
        }
    }
    placed
}

pub(super) fn is_empty_carrier_sprite_symbol(sym: &Symbol) -> bool {
    sym.timeline.frame_count <= 1
        && sym.timeline.scripts.is_empty()
        && sym.timeline.layers.iter().all(|l| {
            l.keyframes
                .iter()
                .all(|kf| kf.elements.is_empty() && kf.sound.is_none())
        })
}

pub(super) struct ReconstructedAs2Class {
    pub(super) short_name: String,
    pub(super) full_name: String,
    pub(super) super_name: Option<String>,
    pub(super) ctor: Option<(String, String)>,
    pub(super) methods: Vec<(bool, String, String, String)>,
    pub(super) fields: Vec<(bool, String, Option<String>)>,
}

pub(super) fn split_top_level_avm1_chunks(src: &str) -> Vec<String> {
    let mut chunks = Vec::new();
    let mut cur = String::new();
    let mut brace_depth = 0usize;
    let mut in_str: Option<char> = None;
    let mut escaped = false;
    let mut chars = src.chars().peekable();
    while let Some(c) = chars.next() {
        cur.push(c);
        if let Some(q) = in_str {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                in_str = None;
            }
            continue;
        }
        if c == '"' || c == '\'' {
            in_str = Some(c);
            continue;
        }
        if c == '/' && chars.peek() == Some(&'*') {
            if let Some(star) = chars.next() {
                cur.push(star);
            }
            while let Some(cc) = chars.next() {
                cur.push(cc);
                if cc == '*' && chars.peek() == Some(&'/') {
                    if let Some(slash) = chars.next() {
                        cur.push(slash);
                    }
                    break;
                }
            }
            if brace_depth == 0 && chars.peek().is_none_or(|n| *n == '\n') {
                let trimmed = cur.trim();
                if !trimmed.is_empty() {
                    chunks.push(trimmed.to_owned());
                }
                cur.clear();
            }
            continue;
        }
        if c == '{' {
            brace_depth += 1;
        } else if c == '}' {
            brace_depth = brace_depth.saturating_sub(1);
            if brace_depth == 0 && chars.peek().is_none_or(|n| *n == '\n' || *n == ';') {
                if chars.peek() == Some(&';')
                    && let Some(semi) = chars.next()
                {
                    cur.push(semi);
                }
                let trimmed = cur.trim();
                if !trimmed.is_empty() {
                    chunks.push(trimmed.to_owned());
                }
                cur.clear();
            }
        } else if c == '\n' && brace_depth == 0 {
            let trimmed = cur.trim();
            if !trimmed.is_empty() {
                chunks.push(trimmed.to_owned());
            }
            cur.clear();
        }
    }
    let rem = cur.trim();
    if !rem.is_empty() {
        chunks.push(rem.to_owned());
    }
    chunks
}

pub(super) fn parse_fn_header_and_body(text: &str) -> Option<(String, String)> {
    let rest = text.strip_prefix("function(")?;
    let close_paren = rest.find(") {")?;
    let params = rest[..close_paren].trim().to_owned();
    let after_open = &rest[close_paren + 3..];
    let body_raw = after_open
        .strip_suffix("};")
        .or_else(|| after_open.strip_suffix('}'))?;
    Some((params, dedent_four_spaces(body_raw)))
}

pub(super) fn dedent_four_spaces(body: &str) -> String {
    let trimmed = body.trim_matches('\n');
    if trimmed.trim().is_empty() {
        return String::new();
    }
    trimmed
        .lines()
        .map(|line| line.strip_prefix("    ").unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn collect_this_field_idents_in_as2(
    code: &str,
    out: &mut std::collections::BTreeSet<String>,
) {
    let bytes = code.as_bytes();
    let mut i = 0usize;
    let mut in_str: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = Some(b);
            i += 1;
            continue;
        }
        if i + 5 < bytes.len()
            && &bytes[i..i + 5] == b"this."
            && (i == 0
                || !(bytes[i - 1].is_ascii_alphanumeric()
                    || bytes[i - 1] == b'_'
                    || bytes[i - 1] == b'$'))
        {
            let start = i + 5;
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'$')
            {
                end += 1;
            }
            if end > start {
                // Skip method calls `this.foo(...)` — only record property accesses/assignments.
                let mut look = end;
                while look < bytes.len() && bytes[look].is_ascii_whitespace() {
                    look += 1;
                }
                if bytes.get(look) != Some(&b'(')
                    && let Ok(ident) = std::str::from_utf8(&bytes[start..end])
                {
                    out.insert(ident.to_owned());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
}

pub(super) fn try_reconstruct_avm1_init_classes(
    src: &str,
    hint_qname: Option<&str>,
) -> Option<Vec<(String, String)>> {
    let chunks = split_top_level_avm1_chunks(src);
    if chunks.is_empty() {
        return None;
    }
    let mut classes: Vec<ReconstructedAs2Class> = Vec::new();
    let find_or_insert = |classes: &mut Vec<ReconstructedAs2Class>,
                          short_or_qname: &str,
                          hint: Option<&str>|
     -> Option<usize> {
        let clean = short_or_qname
            .strip_prefix("_global.")
            .unwrap_or(short_or_qname);
        if !is_valid_class_name(clean) {
            return None;
        }
        let short = clean.rsplit('.').next().unwrap_or(clean);
        if let Some(pos) = classes
            .iter()
            .position(|c| c.short_name == short || c.full_name == clean)
        {
            if clean.contains('.') && !classes[pos].full_name.contains('.') {
                classes[pos].full_name = clean.to_owned();
            }
            return Some(pos);
        }
        let full = if clean.contains('.') {
            clean.to_owned()
        } else if let Some(hq) = hint
            && (hq == short || hq.ends_with(&format!(".{short}")))
        {
            hq.to_owned()
        } else {
            short.to_owned()
        };
        classes.push(ReconstructedAs2Class {
            short_name: short.to_owned(),
            full_name: full,
            super_name: None,
            ctor: None,
            methods: Vec::new(),
            fields: Vec::new(),
        });
        Some(classes.len() - 1)
    };

    for chunk in chunks {
        if chunk.starts_with("var __reg") && chunk.ends_with(';') && !chunk.contains('=') {
            continue;
        }
        if chunk.starts_with("ASSetPropFlags(") && chunk.ends_with(");") {
            continue;
        }
        if chunk.starts_with("if (")
            && chunk.contains("_global.")
            && (chunk.contains("{}") || chunk.contains("new Object()"))
        {
            continue;
        }
        if let Some(inner) = chunk
            .strip_prefix("/* ")
            .and_then(|s| s.strip_suffix(" */"))
            && let Some((sub, sup)) = inner.split_once(" extends ")
        {
            let sub_clean = sub.trim().strip_prefix("_global.").unwrap_or(sub.trim());
            let sup_clean = sup.trim().strip_prefix("_global.").unwrap_or(sup.trim());
            if is_valid_class_name(sub_clean)
                && is_valid_class_name(sup_clean)
                && let Some(idx) = find_or_insert(&mut classes, sub_clean, hint_qname)
            {
                classes[idx].super_name = Some(sup_clean.to_owned());
                continue;
            }
            return None;
        }
        if let Some(rest) = chunk.strip_prefix("function ") {
            let open_paren = rest.find('(')?;
            let fn_name = rest[..open_paren].trim();
            if !is_valid_class_name(fn_name) || fn_name.contains('.') {
                return None;
            }
            let close_paren = rest[open_paren + 1..].find(") {")? + open_paren + 1;
            let params = rest[open_paren + 1..close_paren].trim().to_owned();
            let after_open = &rest[close_paren + 3..];
            let body_raw = after_open.strip_suffix('}')?;
            let idx = find_or_insert(&mut classes, fn_name, hint_qname)?;
            classes[idx].ctor = Some((params, dedent_four_spaces(body_raw)));
            continue;
        }
        // Handle `_global.<pkg>.<Class> = <Class>;` or `_global.<pkg>.<Class> = function(...) { ... };`
        if let Some(eq_pos) = chunk.find(" = ") {
            let lhs_raw = chunk[..eq_pos].trim();
            let rhs_raw = chunk[eq_pos + 3..].trim();
            let lhs = lhs_raw.strip_prefix("var ").map_or(lhs_raw, str::trim);
            if let Some(qname) = lhs.strip_prefix("_global.")
                && is_valid_class_name(qname)
            {
                if let Some((params, body)) = parse_fn_header_and_body(rhs_raw) {
                    let idx = find_or_insert(&mut classes, qname, hint_qname)?;
                    classes[idx].full_name = qname.to_owned();
                    classes[idx].ctor = Some((params, body));
                    continue;
                }
                if let Some(rhs_ident) = rhs_raw.strip_suffix(';') {
                    let rhs_clean = rhs_ident.trim();
                    let short = qname.rsplit('.').next().unwrap_or(qname);
                    if rhs_clean == short
                        && let Some(idx) = find_or_insert(&mut classes, qname, hint_qname)
                    {
                        classes[idx].full_name = qname.to_owned();
                        continue;
                    }
                }
            }
            // Prototype member: `<Target>.prototype.<member> = ...`
            if let Some((target_raw, member_raw)) = lhs.split_once(".prototype.") {
                let target = target_raw.strip_prefix("_global.").unwrap_or(target_raw);
                let member = member_raw.trim();
                if is_valid_class_name(target)
                    && is_valid_class_name(member)
                    && !member.contains('.')
                    && let Some(idx) = classes
                        .iter()
                        .position(|c| c.short_name == target || c.full_name == target)
                {
                    if let Some((params, body)) = parse_fn_header_and_body(rhs_raw) {
                        classes[idx]
                            .methods
                            .push((false, member.to_owned(), params, body));
                        continue;
                    }
                    if let Some(expr) = rhs_raw.strip_suffix(';') {
                        classes[idx].fields.push((
                            false,
                            member.to_owned(),
                            Some(expr.trim().to_owned()),
                        ));
                        continue;
                    }
                }
                return None;
            }
            // Static member: `<Target>.<member> = ...`
            if let Some((target_raw, member_raw)) = lhs.rsplit_once('.') {
                let target = target_raw.strip_prefix("_global.").unwrap_or(target_raw);
                let member = member_raw.trim();
                if member != "prototype"
                    && is_valid_class_name(target)
                    && is_valid_class_name(member)
                    && !member.contains('.')
                    && let Some(idx) = classes
                        .iter()
                        .position(|c| c.short_name == target || c.full_name == target)
                {
                    if let Some((params, body)) = parse_fn_header_and_body(rhs_raw) {
                        classes[idx]
                            .methods
                            .push((true, member.to_owned(), params, body));
                        continue;
                    }
                    if let Some(expr) = rhs_raw.strip_suffix(';') {
                        classes[idx].fields.push((
                            true,
                            member.to_owned(),
                            Some(expr.trim().to_owned()),
                        ));
                        continue;
                    }
                }
            }
        }
        return None;
    }

    if classes.is_empty() || classes.iter().any(|c| c.ctor.is_none()) {
        return None;
    }

    let mut out = Vec::with_capacity(classes.len());
    for cls in classes {
        let (ctor_params, ctor_body) = cls.ctor?;
        let mut declared_names: HashSet<String> = HashSet::new();
        for (_, m_name, _, _) in &cls.methods {
            declared_names.insert(m_name.clone());
        }
        for (_, f_name, _) in &cls.fields {
            declared_names.insert(f_name.clone());
        }
        let mut inferred_props = std::collections::BTreeSet::new();
        collect_this_field_idents_in_as2(&ctor_body, &mut inferred_props);
        for (is_static, _, _, m_body) in &cls.methods {
            if !*is_static {
                collect_this_field_idents_in_as2(m_body, &mut inferred_props);
            }
        }

        let mut buf = String::new();
        buf.push_str("dynamic class ");
        buf.push_str(&cls.full_name);
        if let Some(sup) = &cls.super_name {
            buf.push_str(" extends ");
            buf.push_str(sup);
        }
        buf.push_str(" {\n");
        for (is_static, f_name, f_init) in &cls.fields {
            buf.push_str(if *is_static {
                "    public static var "
            } else {
                "    public var "
            });
            buf.push_str(f_name);
            if let Some(init) = f_init {
                buf.push_str(" = ");
                buf.push_str(init);
            }
            buf.push_str(";\n");
        }
        for prop in inferred_props {
            if declared_names.contains(&prop) || prop.starts_with('_') && cls.super_name.is_some() {
                continue;
            }
            buf.push_str("    public var ");
            buf.push_str(&prop);
            buf.push_str(";\n");
        }
        buf.push_str("    public function ");
        buf.push_str(&cls.short_name);
        buf.push('(');
        buf.push_str(&ctor_params);
        buf.push_str(") {\n");
        if !ctor_body.is_empty() {
            for line in ctor_body.lines() {
                buf.push_str("        ");
                buf.push_str(line);
                buf.push('\n');
            }
        }
        buf.push_str("    }\n");
        for (is_static, m_name, m_params, m_body) in &cls.methods {
            buf.push_str(if *is_static {
                "    public static function "
            } else {
                "    public function "
            });
            buf.push_str(m_name);
            buf.push('(');
            buf.push_str(m_params);
            buf.push_str(") {\n");
            if !m_body.is_empty() {
                for line in m_body.lines() {
                    buf.push_str("        ");
                    buf.push_str(line);
                    buf.push('\n');
                }
            }
            buf.push_str("    }\n");
        }
        buf.push_str("}\n");
        out.push((cls.full_name, buf));
    }
    Some(out)
}

pub(super) const AS2_FLASH_PACKAGE_IMPORTS: &[(&str, &str)] = &[
    ("BitmapData", "flash.display.BitmapData"),
    ("ExternalInterface", "flash.external.ExternalInterface"),
    ("BevelFilter", "flash.filters.BevelFilter"),
    ("BitmapFilter", "flash.filters.BitmapFilter"),
    ("BlurFilter", "flash.filters.BlurFilter"),
    ("ColorMatrixFilter", "flash.filters.ColorMatrixFilter"),
    ("ConvolutionFilter", "flash.filters.ConvolutionFilter"),
    (
        "DisplacementMapFilter",
        "flash.filters.DisplacementMapFilter",
    ),
    ("DropShadowFilter", "flash.filters.DropShadowFilter"),
    ("GlowFilter", "flash.filters.GlowFilter"),
    ("GradientBevelFilter", "flash.filters.GradientBevelFilter"),
    ("GradientGlowFilter", "flash.filters.GradientGlowFilter"),
    ("ColorTransform", "flash.geom.ColorTransform"),
    ("Matrix", "flash.geom.Matrix"),
    ("Point", "flash.geom.Point"),
    ("Rectangle", "flash.geom.Rectangle"),
    ("Transform", "flash.geom.Transform"),
    ("FileReference", "flash.net.FileReference"),
    ("FileReferenceList", "flash.net.FileReferenceList"),
    ("TextRenderer", "flash.text.TextRenderer"),
    ("Tween", "mx.transitions.Tween"),
];

pub(super) fn extract_unqualified_as2_idents(source: &str) -> (HashSet<String>, HashSet<String>) {
    let mut referenced = HashSet::new();
    let mut locally_declared = HashSet::new();
    let bytes = source.as_bytes();
    let mut i = 0usize;
    let mut in_str: Option<u8> = None;
    let mut prev_ident: Option<String> = None;
    let mut prev_was_dot = false;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' {
            in_str = Some(b);
            prev_ident = None;
            prev_was_dot = false;
            i += 1;
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = i;
            i += 1;
            while i < bytes.len()
                && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$')
            {
                i += 1;
            }
            if let Ok(ident) = std::str::from_utf8(&bytes[start..i]) {
                if !prev_was_dot {
                    referenced.insert(ident.to_owned());
                    if matches!(prev_ident.as_deref(), Some("var" | "function")) {
                        locally_declared.insert(ident.to_owned());
                    }
                }
                prev_ident = Some(ident.to_owned());
            }
            prev_was_dot = false;
            continue;
        }
        prev_was_dot = b == b'.';
        prev_ident = None;
        i += 1;
    }
    (referenced, locally_declared)
}

pub(super) fn prepend_missing_as2_imports(
    source: &mut String,
    own_short_name: Option<&str>,
    available_imports: &[(String, String)],
) {
    let (referenced, locally_declared) = extract_unqualified_as2_idents(source);
    let mut header = String::new();
    for (short, qname) in available_imports {
        if own_short_name == Some(short.as_str()) {
            continue;
        }
        if !referenced.contains(short) || locally_declared.contains(short) {
            continue;
        }
        let import_stmt = format!("import {qname};");
        if source.contains(&import_stmt) {
            continue;
        }
        header.push_str(&import_stmt);
        header.push('\n');
    }
    if !header.is_empty() {
        header.push_str(source);
        *source = header;
    }
}

pub(super) fn synthesize_avm1_imports_on_project(project: &mut Project) {
    let mut short_counts: HashMap<String, usize> = HashMap::new();
    let mut source_qnames: Vec<(usize, String, String)> = Vec::new();
    for (idx, unit) in project.sources.iter().enumerate() {
        if unit.language != ScriptLanguage::ActionScript2 {
            continue;
        }
        let qname = unit
            .path
            .trim_end_matches(".as")
            .replace('\\', "/")
            .trim_matches('/')
            .replace('/', ".");
        if !qname.contains('.') || !is_valid_class_name(&qname) {
            continue;
        }
        let short = qname.rsplit('.').next().unwrap_or(&qname).to_owned();
        *short_counts.entry(short.clone()).or_insert(0) += 1;
        source_qnames.push((idx, short, qname));
    }

    let mut available_imports: Vec<(String, String)> = AS2_FLASH_PACKAGE_IMPORTS
        .iter()
        .map(|(s, q)| ((*s).to_owned(), (*q).to_owned()))
        .collect();
    for (_, short, qname) in &source_qnames {
        if short_counts.get(short).copied() == Some(1)
            && !available_imports.iter().any(|(s, _)| s == short)
        {
            available_imports.push((short.clone(), qname.clone()));
        }
    }
    available_imports.sort_by(|a, b| a.1.cmp(&b.1));

    for unit in &mut project.sources {
        if unit.language == ScriptLanguage::ActionScript2 {
            let own_short = unit
                .path
                .trim_end_matches(".as")
                .rsplit(['/', '\\'])
                .next()
                .map(str::to_owned);
            prepend_missing_as2_imports(&mut unit.source, own_short.as_deref(), &available_imports);
        }
    }
    for sym in &mut project.symbols {
        for fs in &mut sym.timeline.scripts {
            if fs.script.language == ScriptLanguage::ActionScript2 {
                prepend_missing_as2_imports(&mut fs.script.source, None, &available_imports);
            }
        }
    }
}

pub(super) fn attach_root_as3_frame_scripts(project: &mut Project, fscripts: &[(u32, String)]) {
    if project.scenes.len() > 1 {
        let mut ranges: Vec<(Id, u32, u32)> = Vec::with_capacity(project.scenes.len());
        let mut offset = 0u32;
        for scene_id in project.scenes.clone() {
            if let Some(sym) = project.symbol(&scene_id) {
                let len = sym.timeline.frame_count.max(1);
                ranges.push((scene_id, offset, offset.saturating_add(len)));
                offset = offset.saturating_add(len);
            }
        }
        for (scene_id, start, end) in ranges {
            let local_scripts: Vec<(u32, String)> = fscripts
                .iter()
                .filter(|(f, _)| *f >= start && *f < end)
                .map(|(f, code)| (*f - start, code.clone()))
                .collect();
            if !local_scripts.is_empty()
                && let Some(sym) = project.symbol_mut(&scene_id)
            {
                attach_as3_frame_scripts(&mut sym.timeline, &local_scripts);
            }
        }
    } else if let Some(root_sym) = project.symbol_mut(&project.root.clone()) {
        attach_as3_frame_scripts(&mut root_sym.timeline, fscripts);
    }
}

pub(super) fn attach_as3_frame_scripts(timeline: &mut Timeline, fscripts: &[(u32, String)]) {
    for (frame, code) in fscripts {
        if *frame < timeline.frame_count && !code.trim().is_empty() {
            if let Some(existing) = timeline.scripts.iter_mut().find(|s| s.frame == *frame) {
                existing.script.language = ScriptLanguage::ActionScript3;
                existing.script.source.push_str("\n\n");
                existing.script.source.push_str(code);
            } else {
                timeline.scripts.push(FrameScript {
                    layer: None,
                    frame: *frame,
                    script: Script {
                        language: ScriptLanguage::ActionScript3,
                        source: code.clone(),
                    },
                });
            }
        }
    }
    timeline.scripts.sort_by_key(|s| s.frame);
}

pub(super) fn embed_swf_provenance_and_source(
    project: &mut Project,
    container: &SwfContainer,
    inspection: &SwfInspection,
    mut resource_bytes_total: usize,
    location: &str,
    report: &mut ImportReport,
) {
    let raw = &container.raw_bytes;
    let fnv = fnv1a_64(raw);
    let prov_json = serde_json::json!({
        "format": "swf",
        "swf_version": container.swf_version,
        "compression": inspection.compression,
        "raw_bytes": raw.len(),
        "declared_file_length": container.declared_file_length,
        "fnv1a64": format!("{fnv:016x}"),
        "stage_bounds_twips": inspection.stage_bounds_twips,
        "frame_rate": inspection.frame_rate,
        "frame_count": inspection.frame_count,
        "as3_flag": inspection.as3_flag,
        "tags": inspection.tags,
    });
    if let Ok(prov_bytes) = serde_json::to_vec_pretty(&prov_json)
        && prov_bytes.len() <= MAX_RESOURCE_BYTES
        && project.resources.len() < MAX_RESOURCES
        && resource_bytes_total + prov_bytes.len() <= MAX_RESOURCE_TOTAL_BYTES
        && let Ok(unit) = ResourceUnit::from_bytes(
            "swf-provenance",
            "legacy/swf-provenance.json",
            "application/json",
            &prov_bytes,
        )
    {
        resource_bytes_total += prov_bytes.len();
        project.resources.push(unit);
    }

    // Embed original `legacy/source.swf` when <= 16 MiB and total resources remain <= 48 MiB
    // so base64 expansion stays safely under `MAX_PROJECT_JSON_BYTES` (128 MiB).
    let safe_embed_ceiling = 48 * 1024 * 1024;
    if !raw.is_empty()
        && raw.len() <= MAX_RESOURCE_BYTES
        && project.resources.len() < MAX_RESOURCES
        && resource_bytes_total + raw.len() <= safe_embed_ceiling
        && let Ok(unit) = ResourceUnit::from_bytes(
            "swf-original-source",
            "legacy/source.swf",
            "application/x-shockwave-flash",
            raw,
        )
    {
        project.resources.push(unit);
    } else if !raw.is_empty() {
        report.warning(
            "swf_source_not_embedded",
            location,
            format!(
                "Original SWF ({} bytes) exceeds single-resource (16 MiB) or document budget; provenance digest ({fnv:016x}) was recorded without embedding raw SWF bytes.",
                raw.len()
            ),
        );
    }
}

pub(super) fn finalize_project_format_version(project: &mut Project) {
    project.format_version = 1;
    if project.has_program() {
        project.enable_program();
    }
    if !project.resources.is_empty() {
        project.format_version = project.format_version.max(3);
    }
    let uses_v4 = !project.library_folders.is_empty()
        || project.symbols.iter().any(|s| {
            !s.folder.is_empty() || s.timeline.layers.iter().any(|l| !l.properties.is_default())
        });
    if uses_v4 {
        project.format_version = project.format_version.max(4);
    }
    let uses_v5 = project.symbols.iter().any(|s| {
        s.timeline.layers.iter().any(|l| {
            l.properties.end_frame.is_some()
                || l.keyframes.iter().any(|k| {
                    matches!(k.tween, Some(Easing::Flash { .. }))
                        || k.elements.iter().any(|e| {
                            e.transform.skew != 0.0
                                || !e.transform.color_transform.is_identity()
                                || matches!(e.kind, ElementKind::PaintedPath { .. })
                        })
                })
        })
    });
    if uses_v5 {
        project.format_version = project.format_version.max(5);
    }
    project.upgrade_format_for_features();
}

pub(super) fn populate_project_statistics(project: &Project, report: &mut ImportReport) {
    report.statistics.symbols = project.symbols.len();
    report.statistics.layers = project
        .symbols
        .iter()
        .map(|s| s.timeline.layers.len())
        .sum();
    report.statistics.keyframes = project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .map(|l| l.keyframes.len())
        .sum();
    report.statistics.elements = project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .flat_map(|l| &l.keyframes)
        .map(|k| k.elements.len())
        .sum();
    let timeline_scripts: usize = project
        .symbols
        .iter()
        .map(|s| s.timeline.scripts.len())
        .sum();
    let object_scripts: usize = project
        .symbols
        .iter()
        .flat_map(|s| &s.timeline.layers)
        .flat_map(|l| &l.keyframes)
        .flat_map(|k| &k.elements)
        .map(|e| e.scripts.len())
        .sum();
    report.statistics.scripts = timeline_scripts + object_scripts + project.sources.len();
}

pub(super) fn parse_hex_rgb(hex: &str) -> Option<Color> {
    let s = hex.strip_prefix('#')?;
    if s.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&s[0..2], 16).ok()?;
    let g = u8::from_str_radix(&s[2..4], 16).ok()?;
    let b = u8::from_str_radix(&s[4..6], 16).ok()?;
    Some([r, g, b, 255])
}

pub(super) fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::{AuthoredBitmapFill, BlendMode, FillRule, PathCommand};

    #[test]
    fn inline_single_use_dictionary_shape_preserves_placement_and_bitmap_paint() {
        let drawing = ElementKind::Path {
            commands: vec![
                PathCommand::MoveTo { x: 0.0, y: 0.0 },
                PathCommand::LineTo { x: 12.0, y: 0.0 },
                PathCommand::LineTo { x: 12.0, y: 8.0 },
                PathCommand::Close,
            ],
            fill_rule: FillRule::NonZero,
            fill: [255; 4],
            stroke: [0; 4],
            stroke_width: 0.0,
        };
        let shape = |id: &str| Symbol {
            id: id.into(),
            name: id.into(),
            folder: "Shapes".into(),
            kind: SymbolKind::Graphic,
            timeline: single_frame_timeline(
                id,
                vec![Element {
                    kind: drawing.clone(),
                    ..Default::default()
                }],
            ),
            class_name: None,
            linkage_id: None,
        };
        let mut single = shape("single");
        let frame = &mut single.timeline.layers[0].keyframes[0];
        let mut brush = AuthoredBitmapFill {
            element_id: frame.elements[0].id.clone(),
            resource_id: "gradient-texture".into(),
            matrix: [0.5, 0.1, -0.2, 1.5, 7.0, 2.0],
            repeat: false,
            smoothing: true,
        };
        frame.bitmap_fills.push(brush.clone());
        let shared = shape("shared");
        let mut linked = shape("linked");
        linked.linkage_id = Some("ExportedDrawing".into());
        let mut project = Project::blank();
        let placement = |id: &str, symbol_id: &str| Element {
            id: id.into(),
            name: format!("named-{id}"),
            kind: ElementKind::Instance {
                symbol_id: symbol_id.into(),
                playback: InstancePlayback::SingleFrame(0),
            },
            ..Default::default()
        };
        let mut first = placement("photo", "single");
        first.transform.x = 42.0;
        first.transform.rotation = 27.0;
        first.blend_mode = BlendMode::Multiply;
        let mut expected = vec![
            first,
            placement("copy-a", "shared"),
            placement("copy-b", "shared"),
            placement("export", "linked"),
        ];
        project.symbols[0].timeline.layers[0].keyframes[0].elements = expected.clone();
        expected[0].kind = drawing;
        brush.element_id.clone_from(&expected[0].id);

        // Exceed the real library limit by one. Shared and linked candidates appear first.
        project
            .symbols
            .extend([shared.clone(), linked.clone(), single]);
        let mut unused = shared.clone();
        unused.timeline.layers.clear();
        for i in project.symbols.len()..10_001 {
            unused.id = format!("unused-{i}");
            project.symbols.push(unused.clone());
        }
        let mut report = ImportReport {
            source: "fixture.swf".into(),
            format: crate::ImportFormat::Swf,
            version: None,
            can_import: true,
            statistics: Default::default(),
            diagnostics: Vec::new(),
            binary_fla: None,
            swf: None,
            swc: None,
        };
        inline_single_use_dictionary_shapes(&mut project, &mut report, "fixture.swf");

        assert_eq!(project.symbols.len(), 10_000);
        assert!(project.symbol("single").is_none());
        assert_eq!(project.symbol("shared"), Some(&shared));
        assert_eq!(project.symbol("linked"), Some(&linked));
        let frame = &project.symbols[0].timeline.layers[0].keyframes[0];
        assert_eq!(frame.elements, expected);
        assert_eq!(frame.bitmap_fills, [brush]);
        assert_eq!(report.diagnostics.len(), 1);
        assert_eq!(report.diagnostics[0].code, "swf_inline_single_use_shapes");
    }

    #[test]
    fn io27_nested_button_in_sprite_and_sprite_in_button_materialize_and_missing_char_warns() {
        fn push_swf_tag(out: &mut Vec<u8>, code: u16, payload: &[u8]) {
            if payload.len() < 63 {
                let hdr = (code << 6) | (payload.len() as u16);
                out.extend_from_slice(&hdr.to_le_bytes());
            } else {
                let hdr = (code << 6) | 0x3F;
                out.extend_from_slice(&hdr.to_le_bytes());
                out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            }
            out.extend_from_slice(payload);
        }

        // Minimal DefineShape (tag 2) id=1: empty bounds (0x00) + 1 solid red fill + 4-edge box?
        // Even simpler: DefineEditText (tag 37) id=1 so character #1 is registered with a trivial byte header!
        // DefineEditText(id=1, bounds=0x00 (1 byte: nbits=0 => 5 bits 0 padded = 1 byte), flags=0x0000):
        let edit_text_1 = [1u8, 0, 0, 0, 0];

        // DefineButton (tag 7) id=2:
        //   button_id=2,
        //   record: flags=0x0F (Up|Over|Down|Hit), char_id=1, depth=1, identity matrix (0x00),
        //   end_records=0x00,
        //   AVM1 actions: ActionPush string "btn2_click", ActionTrace (0x26), End (0x00)
        let mut btn2 = Vec::new();
        btn2.extend_from_slice(&2u16.to_le_bytes());
        btn2.push(0x0F);
        btn2.extend_from_slice(&1u16.to_le_bytes());
        btn2.extend_from_slice(&1u16.to_le_bytes());
        btn2.push(0x00); // identity matrix
        btn2.push(0x00); // end button records
        let msg = b"btn2_click\0";
        btn2.push(0x96); // ActionPush
        btn2.extend_from_slice(&((1 + msg.len()) as u16).to_le_bytes());
        btn2.push(0x00); // type 0 = string
        btn2.extend_from_slice(msg);
        btn2.push(0x26); // ActionTrace
        btn2.push(0x00); // End actions

        // DefineSprite (tag 39) id=3:
        //   places Button #2 at depth 1 AND dangling undefined character #999 at depth 2, ShowFrame, End.
        let mut spr3_tags = Vec::new();
        // PlaceObject2 (tag 26): flags=0x06 (HasMatrix | HasCharacter), depth=1, char_id=2, matrix=0x00
        let mut po_btn = Vec::new();
        po_btn.push(0x06);
        po_btn.extend_from_slice(&1u16.to_le_bytes());
        po_btn.extend_from_slice(&2u16.to_le_bytes());
        po_btn.push(0x00);
        push_swf_tag(&mut spr3_tags, 26, &po_btn);

        let mut po_dangling = Vec::new();
        po_dangling.push(0x06);
        po_dangling.extend_from_slice(&2u16.to_le_bytes());
        po_dangling.extend_from_slice(&999u16.to_le_bytes());
        po_dangling.push(0x00);
        push_swf_tag(&mut spr3_tags, 26, &po_dangling);

        push_swf_tag(&mut spr3_tags, 1, &[]); // ShowFrame
        push_swf_tag(&mut spr3_tags, 0, &[]); // End

        let mut spr3 = Vec::new();
        spr3.extend_from_slice(&3u16.to_le_bytes());
        spr3.extend_from_slice(&1u16.to_le_bytes()); // frame_count = 1
        spr3.extend_from_slice(&spr3_tags);

        // DefineButton (tag 7) id=4 placing Sprite #3 (Sprite-in-Button):
        let mut btn4 = Vec::new();
        btn4.extend_from_slice(&4u16.to_le_bytes());
        btn4.push(0x0F);
        btn4.extend_from_slice(&3u16.to_le_bytes()); // char_id = 3 (Sprite 3)
        btn4.extend_from_slice(&1u16.to_le_bytes());
        btn4.push(0x00);
        btn4.push(0x00);
        btn4.push(0x00);

        // Root tags: DefineEditText(1), DefineButton(2), DefineSprite(3), DefineButton(4), PlaceObject2(3 at d1), PlaceObject2(4 at d2), ShowFrame, End
        let mut root_tags = Vec::new();
        push_swf_tag(&mut root_tags, 37, &edit_text_1);
        push_swf_tag(&mut root_tags, 7, &btn2);
        push_swf_tag(&mut root_tags, 39, &spr3);
        push_swf_tag(&mut root_tags, 7, &btn4);
        let mut po_spr3 = vec![0x06];
        po_spr3.extend_from_slice(&1u16.to_le_bytes());
        po_spr3.extend_from_slice(&3u16.to_le_bytes());
        po_spr3.push(0x00);
        push_swf_tag(&mut root_tags, 26, &po_spr3);
        let mut po_btn4 = vec![0x06];
        po_btn4.extend_from_slice(&2u16.to_le_bytes());
        po_btn4.extend_from_slice(&4u16.to_le_bytes());
        po_btn4.push(0x00);
        push_swf_tag(&mut root_tags, 26, &po_btn4);
        push_swf_tag(&mut root_tags, 1, &[]);
        push_swf_tag(&mut root_tags, 0, &[]);

        // SWF8 FWS header: "FWS", version=8, file_length, RECT(nbits=0 => 0x00), fps=24.0 (0x00, 24), frame_count=1
        let mut swf = Vec::new();
        swf.extend_from_slice(b"FWS\x08");
        swf.extend_from_slice(&0u32.to_le_bytes()); // patched below
        swf.push(0x00); // empty stage RECT (5 zero bits padded to 1 byte)
        swf.extend_from_slice(&[0x00, 24]); // 24.0 fps
        swf.extend_from_slice(&1u16.to_le_bytes()); // 1 frame
        swf.extend_from_slice(&root_tags);
        let len = swf.len() as u32;
        swf[4..8].copy_from_slice(&len.to_le_bytes());

        let tmp = std::env::temp_dir().join(format!("neoflash-io27-{}.swf", std::process::id()));
        std::fs::write(&tmp, &swf).unwrap();
        let (project, report) = crate::import_project_with_report(&tmp).expect("import io27 SWF");
        let _ = std::fs::remove_file(&tmp);
        project.validate().expect("imported project validates");

        let btn2_sym = project
            .symbols
            .iter()
            .find(|s| s.name == "Button 2")
            .expect("Button 2 symbol exists");
        let spr3_sym = project
            .symbols
            .iter()
            .find(|s| s.name == "Sprite 3")
            .expect("Sprite 3 symbol exists");
        let btn4_sym = project
            .symbols
            .iter()
            .find(|s| s.name == "Button 4")
            .expect("Button 4 symbol exists");

        // Sprite 3 must contain the nested Button 2 placement AND its Click handler script!
        let placed_btn2 = spr3_sym
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
            .find(|el| matches!(&el.kind, ElementKind::Instance { symbol_id, .. } if symbol_id == &btn2_sym.id))
            .expect("Button 2 must be materialized inside Sprite 3");
        assert!(
            placed_btn2
                .scripts
                .iter()
                .any(|s| s.script.source.contains("btn2_click")),
            "Button 2 instance scripts must attach inside Sprite 3: {:?}",
            placed_btn2.scripts
        );

        // Button 4 must contain the nested Sprite 3 placement!
        let has_spr3_in_btn4 = btn4_sym
            .timeline
            .layers
            .iter()
            .flat_map(|l| &l.keyframes)
            .flat_map(|k| &k.elements)
            .any(|el| matches!(&el.kind, ElementKind::Instance { symbol_id, .. } if symbol_id == &spr3_sym.id));
        assert!(
            has_spr3_in_btn4,
            "Sprite 3 must be materialized inside Button 4"
        );

        // Dangling character #999 at Sprite 3 depth 2 must emit a located `swf_missing_character` warning!
        assert!(
            report.diagnostics.iter().any(|d| {
                d.code == "swf_missing_character" && d.location.contains("swf-sym-3:depth-2")
            }),
            "expected located swf_missing_character diagnostic, got {:?}",
            report.diagnostics
        );
    }
}
