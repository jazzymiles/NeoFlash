//! Format-specific graphic resource mergers and document preparers.

use super::*;

pub(crate) fn merge_graphic_resources(
    project: &mut Project,
    graphic: &mut PreparedGraphic,
) -> Result<(), String> {
    let mut item = PreparedImportGraphic::from(PreparedGraphic {
        name: std::mem::take(&mut graphic.name),
        width: graphic.width,
        height: graphic.height,
        elements: std::mem::take(&mut graphic.elements),
        vector_effects: std::mem::take(&mut graphic.vector_effects),
        resources: std::mem::take(&mut graphic.resources),
        notice: graphic.notice.take(),
    });
    merge_import_graphic_resources(project, &mut item)?;
    *graphic = item.graphic;
    Ok(())
}

pub(super) fn validate_timeline_bitmap_resources(
    timeline: &Timeline,
    ids: &HashMap<String, String>,
) -> Result<(), String> {
    for layer in &timeline.layers {
        for key in &layer.keyframes {
            for fill in &key.bitmap_fills {
                if !ids.contains_key(&fill.resource_id) {
                    return Err("Missing imported image bytes.".into());
                }
            }
            for element in &key.elements {
                if let ElementKind::Bitmap { resource_id, .. } = &element.kind
                    && !ids.contains_key(resource_id)
                {
                    return Err("Missing imported image bytes.".into());
                }
            }
        }
    }
    Ok(())
}

pub(super) fn merge_import_graphic_resources(
    project: &mut Project,
    item: &mut PreparedImportGraphic,
) -> Result<(), String> {
    let graphic = &mut item.graphic;
    let mut ids = HashMap::new();
    for mut unit in std::mem::take(&mut graphic.resources) {
        if let Some(existing) = project
            .resources
            .iter()
            .find(|old| old.media_type == unit.media_type && old.data_base64 == unit.data_base64)
        {
            ids.insert(unit.id, existing.id.clone());
            continue;
        }
        let old_id = unit.id.clone();
        if project.resources.iter().any(|old| old.id == unit.id) {
            unit.id = new_id("res");
        }
        let original = unit.path.clone();
        let (stem, extension) = original
            .rsplit_once('.')
            .map(|(s, e)| (s, format!(".{e}")))
            .unwrap_or((&original, String::new()));
        let mut suffix = 2;
        while project
            .resources
            .iter()
            .any(|old| old.path.eq_ignore_ascii_case(&unit.path))
        {
            unit.path = format!("{stem}-{suffix}{extension}");
            suffix += 1;
        }
        ids.insert(old_id, unit.id.clone());
        project.resources.push(unit);
    }
    for element in &mut graphic.elements {
        if let ElementKind::Bitmap { resource_id, .. } = &mut element.kind {
            *resource_id = ids
                .get(resource_id)
                .ok_or("Missing imported image bytes.")?
                .clone();
        }
    }
    if let Some(timeline) = &mut item.timeline_override {
        validate_timeline_bitmap_resources(timeline, &ids)?;
        timeline.remap_resource_ids(&ids);
    }
    for helper in &mut item.helper_symbols {
        validate_timeline_bitmap_resources(&helper.timeline, &ids)?;
        helper.timeline.remap_resource_ids(&ids);
    }
    Ok(())
}

pub(super) fn prepare_psd_graphic(
    path: &std::path::Path,
    remaining: &mut usize,
) -> Result<PreparedImportGraphic, String> {
    let display = path.display().to_string();
    let (mut imported, report) =
        neoflash_import::import_psd_path(path, &neoflash_import::PsdImportOptions::default())
            .map_err(|e| format!("{display} [psd-import]: {e}"))?;
    // The PSD parser bounds source bytes itself. Only its portable pixels consume
    // the destination resource budget; large Photoshop containers often have small composites.
    let resource_bytes = imported.resources.iter().map(ResourceUnit::byte_len).sum();
    *remaining = remaining.checked_sub(resource_bytes).ok_or_else(|| {
        format!("{display}: imported PSD pixels exceed the remaining resource budget.")
    })?;
    let root_id = imported.root.clone();
    let root_symbol = imported
        .symbols
        .iter()
        .find(|s| s.id == root_id)
        .cloned()
        .ok_or_else(|| format!("{display}: PSD import produced no root symbol"))?;
    let helper_symbols: Vec<Symbol> = imported
        .symbols
        .into_iter()
        .filter(|s| s.id != root_id)
        .collect();
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("PSD")
        .to_owned();
    Ok(PreparedImportGraphic {
        graphic: PreparedGraphic {
            name,
            width: (imported.width as f64).max(1.0),
            height: (imported.height as f64).max(1.0),
            elements: Vec::new(),
            vector_effects: Vec::new(),
            resources: std::mem::take(&mut imported.resources),
            notice: format_import_diagnostics(&report),
        },
        timeline_override: Some(root_symbol.timeline),
        symbol_kind: SymbolKind::MovieClip,
        playback: InstancePlayback::SingleFrame(0),
        helper_symbols,
    })
}

pub(super) fn prepare_pdf_ai_graphic(
    path: &std::path::Path,
    remaining: &mut usize,
) -> Result<PreparedImportGraphic, String> {
    let display = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|e| format!("{display}: {e}"))?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Vector")
        .to_owned();
    let (mut imported, report) = neoflash_import::import_pdf_ai_with_options(
        &bytes,
        &name,
        &neoflash_import::VectorImportOptions::default(),
    )
    .map_err(|e| format!("{display} [pdf-import]: {e}"))?;
    if report.statistics.elements == 0 {
        return Err(format!(
            "{display} [pdf-no-vector-content]: PDF/AI file contains no importable vector or text operators."
        ));
    }
    let resource_bytes = imported.resources.iter().map(ResourceUnit::byte_len).sum();
    *remaining = remaining.checked_sub(resource_bytes).ok_or_else(|| {
        format!("{display}: imported vector document resources exceed the remaining import budget.")
    })?;
    let root_id = imported.root.clone();
    let root_symbol = imported
        .symbols
        .iter()
        .find(|s| s.id == root_id)
        .cloned()
        .ok_or_else(|| format!("{display}: PDF/AI import produced no root symbol"))?;
    let helper_symbols: Vec<Symbol> = imported
        .symbols
        .into_iter()
        .filter(|s| s.id != root_id)
        .collect();
    Ok(PreparedImportGraphic {
        graphic: PreparedGraphic {
            name,
            width: (imported.width as f64).max(1.0),
            height: (imported.height as f64).max(1.0),
            elements: Vec::new(),
            vector_effects: Vec::new(),
            resources: std::mem::take(&mut imported.resources),
            notice: format_import_diagnostics(&report),
        },
        timeline_override: Some(root_symbol.timeline),
        symbol_kind: SymbolKind::Graphic,
        playback: InstancePlayback::SingleFrame(0),
        helper_symbols,
    })
}

pub(super) fn prepare_fxg_graphic(path: &std::path::Path) -> Result<PreparedImportGraphic, String> {
    let display = path.display().to_string();
    let bytes = std::fs::read(path).map_err(|e| format!("{display}: {e}"))?;
    let xml = std::str::from_utf8(&bytes)
        .map_err(|_| format!("{display} [fxg-utf8]: FXG file must be valid UTF-8 XML"))?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("FXG")
        .to_owned();
    let (mut imported, report) = neoflash_import::import_fxg_str(xml, &name)
        .map_err(|e| format!("{display} [fxg-import]: {e}"))?;
    if report.statistics.elements == 0 && imported.symbols.len() <= 1 {
        return Err(format!(
            "{display} [fxg-empty]: FXG document contains no graphic elements or library definitions."
        ));
    }
    let root_id = imported.root.clone();
    let root_symbol = imported
        .symbols
        .iter()
        .find(|s| s.id == root_id)
        .cloned()
        .ok_or_else(|| format!("{display}: FXG import produced no root symbol"))?;
    let helper_symbols: Vec<Symbol> = imported
        .symbols
        .into_iter()
        .filter(|s| s.id != root_id)
        .collect();
    Ok(PreparedImportGraphic {
        graphic: PreparedGraphic {
            name,
            width: (imported.width as f64).max(1.0),
            height: (imported.height as f64).max(1.0),
            elements: Vec::new(),
            vector_effects: Vec::new(),
            resources: std::mem::take(&mut imported.resources),
            notice: format_import_diagnostics(&report),
        },
        timeline_override: Some(root_symbol.timeline),
        symbol_kind: SymbolKind::Graphic,
        playback: InstancePlayback::SingleFrame(0),
        helper_symbols,
    })
}

pub(super) fn prepare_sequence_graphic(
    imported: neoflash_import::ImportedNumberedImageSequence,
    placement: neoflash_import::ImageSequencePlacement,
    remaining: &mut usize,
) -> Result<PreparedImportGraphic, String> {
    let neoflash_import::ImportedNumberedImageSequence {
        mut project,
        report,
        detection: _,
        paths: _,
    } = imported;
    freshen_imported_project_ids(&mut project, "seq");
    let resource_bytes = project
        .resources
        .iter()
        .try_fold(0usize, |total, resource| {
            total.checked_add(resource.byte_len())
        })
        .ok_or_else(|| "Image sequence resource byte count overflowed.".to_owned())?;
    if resource_bytes > *remaining {
        return Err("Image sequence exceeds remaining import budget.".into());
    }
    *remaining -= resource_bytes;
    let seq_name = project.name.clone();
    let (w, h) = (project.width, project.height);
    let root_id = project.root.clone();
    let source_symbol = project
        .symbols
        .iter()
        .find(|s| s.id != root_id)
        .or_else(|| project.symbols.iter().find(|s| s.id == root_id))
        .cloned()
        .ok_or_else(|| "Image sequence import produced no sequence symbol".to_owned())?;
    let (symbol_kind, playback) = match placement {
        neoflash_import::ImageSequencePlacement::ConvertToMovieClip => {
            (SymbolKind::MovieClip, InstancePlayback::Independent)
        }
        neoflash_import::ImageSequencePlacement::ConvertToGraphicSymbol
        | neoflash_import::ImageSequencePlacement::KeyframesOnSingleLayer
        | neoflash_import::ImageSequencePlacement::SeparateLayers => {
            (SymbolKind::Graphic, InstancePlayback::Loop)
        }
    };

    Ok(PreparedImportGraphic {
        graphic: PreparedGraphic {
            name: seq_name,
            width: f64::from(w),
            height: f64::from(h),
            elements: Vec::new(),
            vector_effects: Vec::new(),
            resources: std::mem::take(&mut project.resources),
            notice: format_import_diagnostics(&report),
        },
        timeline_override: Some(source_symbol.timeline),
        symbol_kind,
        playback,
        helper_symbols: Vec::new(),
    })
}

pub(super) fn freshen_imported_project_ids(imported: &mut Project, prefix: &str) {
    imported.freshen_all_ids(false, |kind| new_id(&format!("{prefix}-{kind}")));
}

/// A placed document has one instance on the host timeline. Keep each original
/// scene editable in the library and reference it at its own time in that instance.
pub(crate) fn wrap_imported_scenes(project: &mut Project, name: &str) -> Result<(), String> {
    if project.scenes.len() <= 1 {
        return Ok(());
    }
    let mut frame_count = 0u32;
    let mut keyframes = Vec::with_capacity(project.scenes.len());
    for id in &project.scenes {
        let scene = project
            .symbol(id)
            .ok_or_else(|| format!("Missing imported scene '{id}'."))?;
        keyframes.push(Keyframe {
            frame: frame_count,
            label: scene.name.clone(),
            elements: vec![Element {
                id: new_id("instance"),
                kind: ElementKind::Instance {
                    symbol_id: id.clone(),
                    playback: InstancePlayback::PlayOnce,
                },
                ..Default::default()
            }],
            ..Default::default()
        });
        frame_count = frame_count
            .checked_add(scene.timeline.frame_count)
            .filter(|&n| n <= Timeline::MAX_FRAMES)
            .ok_or("Imported scenes exceed the maximum duration of a single clip.")?;
    }
    project.scenes.clear();
    project.root = new_id("clip");
    project.symbols.push(Symbol {
        id: project.root.clone(),
        name: name.to_owned(),
        folder: String::new(),
        kind: SymbolKind::MovieClip,
        linkage_id: None,
        class_name: None,
        timeline: Timeline {
            frame_count,
            layers: vec![Layer {
                id: new_id("layer"),
                name: "Scenes".into(),
                visible: true,
                locked: false,
                keyframes,
                properties: Default::default(),
            }],
            scripts: vec![],
            guides: vec![],
        },
    });
    Ok(())
}

pub(super) fn prepare_imported_figma_project(
    path: &std::path::Path,
    mut imported: Project,
    report: &neoflash_import::ImportReport,
    remaining: &mut usize,
) -> Result<PreparedImportGraphic, String> {
    let display = path.display().to_string();
    let resource_bytes = imported
        .resources
        .iter()
        .try_fold(0usize, |total, resource| {
            total.checked_add(resource.byte_len())
        })
        .ok_or_else(|| format!("{display}: Figma resource byte count overflowed."))?;
    if resource_bytes > *remaining {
        return Err(format!(
            "{display}: imported Figma resources exceed remaining import budget."
        ));
    }
    *remaining -= resource_bytes;
    freshen_imported_project_ids(&mut imported, "fig");
    wrap_imported_scenes(
        &mut imported,
        &path.file_stem().unwrap_or_default().to_string_lossy(),
    )?;
    let root_id = imported.root.clone();
    let root_symbol = imported
        .symbols
        .iter()
        .find(|s| s.id == root_id)
        .cloned()
        .ok_or_else(|| format!("{display}: Figma import produced no root symbol"))?;
    let helper_symbols: Vec<Symbol> = imported
        .symbols
        .into_iter()
        .filter(|s| s.id != root_id)
        .collect();
    let raw_stem = path
        .file_name()
        .and_then(|s| s.to_str())
        .and_then(|n| {
            n.strip_suffix(".figma.json")
                .or_else(|| n.strip_suffix(".FIGMA.JSON"))
        })
        .or_else(|| path.file_stem().and_then(|s| s.to_str()))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Figma");
    Ok(PreparedImportGraphic {
        graphic: PreparedGraphic {
            name: raw_stem.to_owned(),
            width: (imported.width as f64).max(1.0),
            height: (imported.height as f64).max(1.0),
            elements: Vec::new(),
            vector_effects: Vec::new(),
            resources: std::mem::take(&mut imported.resources),
            notice: format_import_diagnostics(report),
        },
        timeline_override: Some(root_symbol.timeline),
        symbol_kind: SymbolKind::MovieClip,
        playback: InstancePlayback::SingleFrame(0),
        helper_symbols,
    })
}

pub(super) fn prepare_figma_graphic(
    path: &std::path::Path,
    remaining: &mut usize,
) -> Result<PreparedImportGraphic, String> {
    let display = path.display().to_string();
    let (imported, report) =
        neoflash_import::import_figma_path(path, &neoflash_import::FigmaImportOptions::default())
            .map_err(|e| format!("{display} [figma-import]: {e}"))?;
    prepare_imported_figma_project(path, imported, &report, remaining)
}

pub(super) fn prepare_swf_graphic(
    path: &std::path::Path,
    remaining: &mut usize,
) -> Result<PreparedImportGraphic, String> {
    let display = path.display().to_string();
    let meta = std::fs::metadata(path).map_err(|e| format!("{display}: {e}"))?;
    let len = usize::try_from(meta.len()).unwrap_or(usize::MAX);
    if len > *remaining {
        return Err(format!(
            "{display}: file size exceeds remaining import budget."
        ));
    }
    *remaining = remaining.saturating_sub(len);
    let (mut imported, report) = neoflash_import::import_project_with_report(path)
        .map_err(|e| format!("{display} [swf-import]: {e}"))?;
    freshen_imported_project_ids(&mut imported, "swf");
    let root_id = imported.root.clone();
    let root_symbol = imported
        .symbols
        .iter()
        .find(|s| s.id == root_id)
        .cloned()
        .ok_or_else(|| format!("{display}: SWF import produced no root symbol"))?;
    let helper_symbols: Vec<Symbol> = imported
        .symbols
        .into_iter()
        .filter(|s| s.id != root_id)
        .collect();
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("SWF")
        .to_owned();
    Ok(PreparedImportGraphic {
        graphic: PreparedGraphic {
            name,
            width: (imported.width as f64).max(1.0),
            height: (imported.height as f64).max(1.0),
            elements: Vec::new(),
            vector_effects: Vec::new(),
            resources: std::mem::take(&mut imported.resources),
            notice: format_import_diagnostics(&report),
        },
        timeline_override: Some(root_symbol.timeline),
        symbol_kind: SymbolKind::MovieClip,
        playback: InstancePlayback::Independent,
        helper_symbols,
    })
}

pub(super) fn prepare_graphic(unit: ResourceUnit, name: String) -> Result<PreparedGraphic, String> {
    let mut graphic = match unit.media_type.as_str() {
        "image/svg+xml" => crate::svg_graphics::prepare_svg(unit)?,
        "image/png" | "image/jpeg" | "image/webp" | "image/gif" | "image/bmp" | "image/tiff" => {
            let image = unit.decode_image().map_err(|e| e.to_string())?;
            PreparedGraphic {
                name: name.clone(),
                width: image.width as f64,
                height: image.height as f64,
                elements: vec![Element {
                    id: new_id("object"),
                    name: name.clone(),
                    transform: Transform::default(),
                    kind: ElementKind::Bitmap {
                        resource_id: unit.id.clone(),
                        width: image.width,
                        height: image.height,
                        smoothing: true,
                    },
                    scripts: vec![],
                    accessibility: None,
                    ..Element::default()
                }],
                vector_effects: Vec::new(),
                resources: vec![unit],
                notice: None,
            }
        }
        _ => {
            return Err(format!(
                "{}: use SVG, PNG, JPEG, WebP, GIF, BMP or TIFF for Stage graphics.",
                name
            ));
        }
    };
    graphic.name = name;
    Ok(graphic)
}

pub(crate) fn import_svg_project_from_path(
    path: &std::path::Path,
) -> Result<(Project, Vec<String>), String> {
    let mut unit = crate::resources::read_resource(path, MAX_RESOURCE_TOTAL_BYTES)?;
    if unit.media_type != "image/svg+xml" {
        unit.media_type = "image/svg+xml".into();
    }
    let mut graphic = crate::svg_graphics::prepare_svg(unit)?;
    let name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("SVG")
        .to_owned();
    let mut project = Project::blank();
    project.name = name;
    project.width = graphic.width.round().clamp(1.0, 65_535.0) as u32;
    project.height = graphic.height.round().clamp(1.0, 65_535.0) as u32;
    project.format_version = project.format_version.max(3);
    merge_graphic_resources(&mut project, &mut graphic)?;
    let root_id = project.root.clone();
    if let Some(root_sym) = project.symbol_mut(&root_id)
        && let Some(layer) = root_sym.timeline.layers.first_mut()
    {
        layer.name = "SVG".into();
        if let Some(kf) = layer.keyframes.first_mut() {
            kf.elements = graphic.elements;
            kf.vector_effects = graphic.vector_effects;
        }
    }
    crate::timeline_commands::upgrade_all_format_versions(&mut project);
    project.validate().map_err(|e| e.to_string())?;
    let mut notices = Vec::new();
    if let Some(notice) = graphic.notice {
        notices.push(notice);
    }
    Ok((project, notices))
}

pub(crate) fn drop_window_is_front(ctx: &egui::Context, local: Pos2) -> bool {
    let Some(inner) = ctx.input(|input| input.viewport().inner_rect) else {
        return true;
    };
    let root = inner * ctx.zoom_factor();
    let global = (local + inner.min.to_vec2()) * ctx.zoom_factor();
    match crate::native_screens::front_dock_window_at(global, None, &[], false) {
        None => true,
        Some(None) => false,
        Some(Some(crate::native_screens::NativeDockWindow::Main(_))) => {
            ctx.viewport_id() == egui::ViewportId::ROOT
        }
        Some(Some(crate::native_screens::NativeDockWindow::Floating { rect, .. })) => {
            root.min.distance(rect.min) < 8. && root.max.distance(rect.max) < 8.
        }
    }
}
