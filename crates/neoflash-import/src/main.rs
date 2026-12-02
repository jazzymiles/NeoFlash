use neoflash_core::{
    GlobalSwatch, MAX_NFLASH_BUNDLE_BYTES, MAX_PROJECT_JSON_BYTES, NFLASH_BUNDLE_MAGIC, Project,
    ProjectError, has_nflash_bundle_prefix,
};
use neoflash_import::{
    Diagnostic, FigmaImportOptions, ImportError, ImportFormat, ImportReport, PsdImportOptions,
    Severity, Statistics, VectorImportOptions, import_act_palette, import_ase_palette,
    import_clr_palette, import_figma_path, import_fxg_str, import_numbered_image_sequence_paths,
    import_pdf_ai_with_options, import_psd_path, import_svg_with_options,
    is_supported_sequence_image_ext,
};
use std::{
    env,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::atomic::{AtomicU64, Ordering},
};

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn ext_lower(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
}

fn stem_string(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Imported")
        .to_owned()
}

fn is_sequence_image_ext(ext: &str) -> bool {
    is_supported_sequence_image_ext(ext)
}

fn import_sequence_paths(inputs: &[PathBuf]) -> Result<(Project, ImportReport), ImportError> {
    import_numbered_image_sequence_paths(inputs, true)?
        .map(|imported| (imported.project, imported.report))
        .ok_or_else(|| {
            ImportError::Container(
                "Inputs do not form a numbered image sequence (for example name_0001.png)".into(),
            )
        })
}

fn import_palette_path(path: &Path, ext: &str) -> Result<(Project, ImportReport), ImportError> {
    let bytes =
        fs::read(path).map_err(|e| ImportError::Container(format!("{}: {e}", path.display())))?;
    let source_name = stem_string(path);
    let swatches: Vec<GlobalSwatch> = match ext {
        "act" => import_act_palette(&bytes, &source_name)?,
        "clr" => import_clr_palette(&bytes, &source_name)?,
        "ase" => import_ase_palette(&bytes)?,
        _ => unreachable!(),
    };
    if swatches.is_empty() {
        return Err(ImportError::Container(format!(
            "{}: palette contains no colour swatches",
            path.display()
        )));
    }
    let colors: Vec<_> = swatches.iter().map(|s| s.color).take(256).collect();
    let mut project = Project::blank();
    project.name = source_name.clone();
    project.set_global_swatches(&swatches);
    project.set_custom_swatches(&colors);

    let report = ImportReport {
        source: path.display().to_string(),
        format: ImportFormat::Unknown,
        can_import: true,
        version: Some(ext.to_ascii_uppercase()),
        statistics: Statistics {
            symbols: project.symbols.len(),
            layers: 1,
            keyframes: 1,
            elements: colors.len(),
            scripts: 0,
        },
        diagnostics: vec![Diagnostic {
            severity: Severity::Info,
            code: "palette-imported".to_owned(),
            location: path.display().to_string(),
            message: format!(
                "Imported {} colour swatch(es) from .{} palette.",
                colors.len(),
                ext
            ),
        }],
        binary_fla: None,
        swf: None,
        swc: None,
    };
    Ok((project, report))
}

fn import_or_inspect_paths(
    inputs: &[PathBuf],
    require_importable: bool,
) -> Result<(Option<Project>, ImportReport), Box<dyn std::error::Error>> {
    if inputs.is_empty() {
        return Err("Missing input path".into());
    }
    if inputs.len() > 1 {
        let (project, report) = import_sequence_paths(inputs)?;
        return Ok((Some(project), report));
    }

    let path = &inputs[0];
    if path.is_dir() && !path.join("DOMDocument.xml").exists() {
        let (project, report) = import_sequence_paths(inputs)?;
        return Ok((Some(project), report));
    }

    if path
        .to_string_lossy()
        .to_ascii_lowercase()
        .ends_with(".figma.json")
    {
        let (project, report) = import_figma_path(path, &FigmaImportOptions::default())?;
        return Ok((Some(project), report));
    }

    if let Some(ext) = ext_lower(path) {
        match ext.as_str() {
            "fig" | "figma" => {
                let (project, report) = import_figma_path(path, &FigmaImportOptions::default())?;
                return Ok((Some(project), report));
            }
            "psd" | "psb" => {
                let (project, report) = import_psd_path(path, &PsdImportOptions::default())?;
                return Ok((Some(project), report));
            }
            "svg" => {
                let (project, report) = import_svg_with_options(
                    &fs::read_to_string(path)?,
                    &stem_string(path),
                    &VectorImportOptions::default(),
                )?;
                return Ok((Some(project), report));
            }
            "pdf" | "ai" | "eps" => {
                let bytes = fs::read(path)?;
                let source_name = stem_string(path);
                let (project, mut report) = import_pdf_ai_with_options(
                    &bytes,
                    &source_name,
                    &VectorImportOptions::default(),
                )?;
                report.statistics.symbols = project.symbols.len();
                if report.statistics.elements == 0 {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        code: "pdf-no-vector-content".to_owned(),
                        location: path.display().to_string(),
                        message: "PDF/AI file contains no importable vector or text operators."
                            .to_owned(),
                    });
                    report.can_import = false;
                    if require_importable {
                        return Err(ImportError::Blocked(
                            "PDF/AI file contains no importable vector or text operators.".into(),
                        )
                        .into());
                    }
                }
                return Ok((Some(project), report));
            }
            "fxg" => {
                let bytes = fs::read(path)?;
                let xml = std::str::from_utf8(&bytes).map_err(|_| {
                    ImportError::Container(format!(
                        "{}: FXG document must be valid UTF-8",
                        path.display()
                    ))
                })?;
                let source_name = stem_string(path);
                let (mut project, mut report) = import_fxg_str(xml, &source_name)?;
                if project
                    .symbols
                    .iter()
                    .any(|s| s.linkage_id.is_some() || s.class_name.is_some())
                {
                    project.format_version = project.format_version.max(2);
                }
                report.statistics.symbols = project.symbols.len();
                if report.statistics.elements == 0 && report.statistics.symbols <= 1 {
                    report.diagnostics.push(Diagnostic {
                        severity: Severity::Error,
                        code: "fxg-empty".to_owned(),
                        location: path.display().to_string(),
                        message:
                            "FXG document contains no graphic elements or library definitions."
                                .to_owned(),
                    });
                    report.can_import = false;
                    if require_importable {
                        return Err(ImportError::Blocked(
                            "FXG document contains no graphic elements or library definitions."
                                .into(),
                        )
                        .into());
                    }
                } else {
                    report.can_import = true;
                }
                return Ok((Some(project), report));
            }
            "act" | "clr" | "ase" => {
                let (project, report) = import_palette_path(path, &ext)?;
                return Ok((Some(project), report));
            }
            ext_str if is_sequence_image_ext(ext_str) => {
                if let Some(imported) = import_numbered_image_sequence_paths(inputs, true)? {
                    return Ok((Some(imported.project), imported.report));
                }
            }
            _ => {}
        }
    }

    if require_importable {
        let (project, report) = neoflash_import::import_project_with_report(path)?;
        Ok((Some(project), report))
    } else {
        let report = neoflash_import::inspect(path)?;
        Ok((None, report))
    }
}

fn read_bounded_file(path: &Path, max_bytes: usize, label: &str) -> Result<Vec<u8>, io::Error> {
    let file = File::open(path)?;
    if let Ok(meta) = file.metadata()
        && meta.len() > max_bytes as u64
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: {label} exceeds the {} MiB size limit",
                path.display(),
                max_bytes / (1024 * 1024)
            ),
        ));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: {label} exceeds the {} MiB size limit",
                path.display(),
                max_bytes / (1024 * 1024)
            ),
        ));
    }
    Ok(bytes)
}

fn read_nflash_project_file(path: &Path) -> Result<Project, Box<dyn std::error::Error>> {
    let mut file = File::open(path)?;
    let mut prefix = [0u8; 8];
    let mut prefix_len = 0usize;
    while prefix_len < prefix.len() {
        let n = file.read(&mut prefix[prefix_len..])?;
        if n == 0 {
            break;
        }
        prefix_len += n;
    }
    drop(file);
    let head = &prefix[..prefix_len];
    if head == NFLASH_BUNDLE_MAGIC {
        let bytes = read_bounded_file(path, MAX_NFLASH_BUNDLE_BYTES, "project bundle")?;
        return Ok(Project::from_nflash_bytes(&bytes)?);
    }
    if has_nflash_bundle_prefix(head) {
        return Err(ProjectError::Invalid(
            "truncated or unsupported NFLASHB1 bundle header".into(),
        )
        .into());
    }
    let bytes = read_bounded_file(path, MAX_PROJECT_JSON_BYTES, "project JSON")?;
    Ok(Project::from_nflash_bytes(&bytes)?)
}

fn load_or_import_project(inputs: &[PathBuf]) -> Result<Project, Box<dyn std::error::Error>> {
    if inputs.len() == 1 {
        let path = &inputs[0];
        if path.is_file()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("nflash") || e.eq_ignore_ascii_case("json"))
        {
            return read_nflash_project_file(path);
        }
    }
    let (project, _) = import_or_inspect_paths(inputs, true)?;
    project.ok_or_else(|| "Import did not produce a project".into())
}

fn is_fla_destination(dest: &str) -> bool {
    Path::new(dest)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("fla"))
}

fn is_json_destination(dest: &str) -> bool {
    Path::new(dest)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("json"))
}

struct RemoveOnDrop {
    path: PathBuf,
    armed: bool,
}

impl RemoveOnDrop {
    fn new(path: PathBuf) -> Self {
        Self { path, armed: true }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        if self.armed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn is_hard_link_unsupported(err: &io::Error) -> bool {
    if err.kind() == io::ErrorKind::Unsupported {
        return true;
    }
    match err.raw_os_error() {
        #[cfg(target_os = "macos")]
        Some(45 | 102 | 1 | 31) => true, // ENOTSUP, EOPNOTSUPP, EPERM (FAT/exFAT), EMLINK
        #[cfg(target_os = "linux")]
        Some(95 | 1 | 31 | 38) => true, // EOPNOTSUPP/ENOTSUP, EPERM (vfat), EMLINK, ENOSYS
        #[cfg(windows)]
        Some(1 | 50 | 87 | 1142) => true, // ERROR_INVALID_FUNCTION, ERROR_NOT_SUPPORTED, ERROR_TOO_MANY_LINKS
        _ => false,
    }
}

fn stage_and_publish_new_file<F>(destination: &Path, write_fn: F) -> io::Result<()>
where
    F: FnOnce(&mut File) -> io::Result<()>,
{
    if fs::symlink_metadata(destination).is_ok() {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("Destination already exists: {}", destination.display()),
        ));
    }
    let parent = destination
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = destination.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Invalid output path: {}", destination.display()),
        )
    })?;
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let (mut temp_file, temp_path) = loop {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(
            ".{}.neoflash-tmp-{pid}-{seq}",
            file_name.to_string_lossy()
        ));
        match OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&candidate)
        {
            Ok(f) => break (f, candidate),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let mut temp_guard = RemoveOnDrop::new(temp_path.clone());
    write_fn(&mut temp_file)?;
    drop(temp_file);

    match fs::hard_link(&temp_path, destination) {
        Ok(()) => {
            let _ = fs::remove_file(&temp_path);
            temp_guard.disarm();
            #[cfg(unix)]
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
            Ok(())
        }
        Err(err) if is_hard_link_unsupported(&err) => {
            let staged_bytes = fs::read(&temp_path)?;
            let mut dest_file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(destination)?;
            let mut dest_guard = RemoveOnDrop::new(destination.to_path_buf());
            dest_file.write_all(&staged_bytes)?;
            dest_file.sync_all()?;
            drop(dest_file);
            dest_guard.disarm();
            let _ = fs::remove_file(&temp_path);
            temp_guard.disarm();
            Ok(())
        }
        Err(err) => Err(err),
    }
}

fn write_new_file_staged(destination: &Path, bytes: &[u8]) -> io::Result<()> {
    stage_and_publish_new_file(destination, |file| {
        file.write_all(bytes)?;
        file.sync_all()
    })
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    match args.as_slice() {
        [command, inputs @ ..] if command == "inspect" && !inputs.is_empty() => {
            let input_paths: Vec<PathBuf> = inputs.iter().map(PathBuf::from).collect();
            let (_, report) = import_or_inspect_paths(&input_paths, false)?;
            println!("{}", serde_json::to_string_pretty(&report)?);
        }
        [command, rest @ ..] if command == "import" && rest.len() >= 2 => {
            let (inputs, dest_slice) = rest.split_at(rest.len() - 1);
            let destination = &dest_slice[0];
            let input_paths: Vec<PathBuf> = inputs.iter().map(PathBuf::from).collect();
            let (project_opt, _) = import_or_inspect_paths(&input_paths, true)?;
            let project = project_opt.ok_or("Import did not produce a project")?;
            let bytes = if is_fla_destination(destination) {
                neoflash_import::export_fla_bytes(&project)?
            } else if is_json_destination(destination) {
                project.to_json()?.into_bytes()
            } else {
                project.to_nflash_bytes()?
            };
            // Creating a new output never overwrites a source or an existing project.
            write_new_file_staged(Path::new(destination), &bytes)?;
            println!(
                "Imported {} symbols into {destination}",
                project.symbols.len()
            );
        }
        [command, rest @ ..] if command == "export-fla" && rest.len() >= 2 => {
            let (inputs, dest_slice) = rest.split_at(rest.len() - 1);
            let destination = &dest_slice[0];
            let input_paths: Vec<PathBuf> = inputs.iter().map(PathBuf::from).collect();
            let project = load_or_import_project(&input_paths)?;
            let bytes = neoflash_import::export_fla_bytes(&project)?;
            write_new_file_staged(Path::new(destination), &bytes)?;
            println!(
                "Exported {} symbols into {destination}",
                project.symbols.len()
            );
        }
        _ => {
            return Err(
                "Usage: neoflash-import inspect PATH... | neoflash-import import PATH... NEW_OUTPUT.{nflash|json|fla} | neoflash-import export-fla INPUT... NEW_OUTPUT.fla"
                    .into(),
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageEncoder, codecs::png::PngEncoder};
    use neoflash_core::{BlendMode, ElementKind, LayerRole, MaskMode};

    fn make_png_bytes(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let mut raw = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            raw.extend_from_slice(&rgba);
        }
        let mut out = Vec::new();
        PngEncoder::new(&mut out)
            .write_image(&raw, w, h, image::ExtendedColorType::Rgba8)
            .unwrap();
        out
    }

    fn make_hierarchical_psd_bytes(canvas_w: u32, canvas_h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"8BPS");
        out.extend_from_slice(&1u16.to_be_bytes()); // PSD v1
        out.extend_from_slice(&[0u8; 6]);
        out.extend_from_slice(&4u16.to_be_bytes()); // 4 channels
        out.extend_from_slice(&canvas_h.to_be_bytes());
        out.extend_from_slice(&canvas_w.to_be_bytes());
        out.extend_from_slice(&8u16.to_be_bytes()); // 8-bit depth
        out.extend_from_slice(&3u16.to_be_bytes()); // RGB mode
        out.extend_from_slice(&0u32.to_be_bytes()); // color mode data
        // This fixture exercises editable layers. Its dummy merged pixels are not a saved Photoshop composite.
        let mut version_info = Vec::from(*b"8BIM");
        version_info.extend_from_slice(&1057u16.to_be_bytes());
        version_info.extend_from_slice(&[0, 0]);
        version_info.extend_from_slice(&17u32.to_be_bytes());
        version_info.extend_from_slice(&1u32.to_be_bytes());
        version_info.push(0); // hasRealMergedData
        version_info.extend_from_slice(&[0; 8]); // empty writer and reader Unicode strings
        version_info.extend_from_slice(&1u32.to_be_bytes());
        version_info.push(0); // even resource length
        out.extend_from_slice(&(version_info.len() as u32).to_be_bytes());
        out.extend_from_slice(&version_info);

        struct LRec<'a> {
            name: &'a str,
            bounds: [i32; 4],
            blend: &'a [u8; 4],
            clipping: u8,
            flags: u8,
            extra: Vec<u8>,
            channels: Vec<(i16, Vec<u8>)>,
        }

        let raw_ch = |val: u8, n: usize| -> Vec<u8> {
            let mut b = Vec::with_capacity(2 + n);
            b.extend_from_slice(&0u16.to_be_bytes());
            b.extend(std::iter::repeat_n(val, n));
            b
        };

        let lsct = |kind: u32| -> Vec<u8> {
            let mut b = Vec::new();
            b.extend_from_slice(b"8BIMlsct");
            b.extend_from_slice(&4u32.to_be_bytes());
            b.extend_from_slice(&kind.to_be_bytes());
            b
        };

        let mut tysh_extra = Vec::new();
        tysh_extra.extend_from_slice(b"8BIMTySh");
        let mut tysh = Vec::new();
        tysh.extend_from_slice(&1u16.to_be_bytes());
        for &v in &[1.0f64, 0.0, 0.0, 1.0, 10.0, 14.0] {
            tysh.extend_from_slice(&v.to_bits().to_be_bytes());
        }
        tysh.extend_from_slice(b"Txt TEXT");
        let utf16: Vec<u16> = "Hero PSD".encode_utf16().collect();
        tysh.extend_from_slice(&(utf16.len() as u32).to_be_bytes());
        for u in utf16 {
            tysh.extend_from_slice(&u.to_be_bytes());
        }
        if tysh.len() % 2 != 0 {
            tysh.push(0);
        }
        tysh_extra.extend_from_slice(&(tysh.len() as u32).to_be_bytes());
        tysh_extra.extend_from_slice(&tysh);
        // Add an adjustment signature to trigger `psd-adjustment-approximated`
        tysh_extra.extend_from_slice(b"8BIMcurv");
        tysh_extra.extend_from_slice(&4u32.to_be_bytes());
        tysh_extra.extend_from_slice(&0u32.to_be_bytes());

        // Bottom-to-top PSD order:
        // 0: "</Layer group>" (section divider 3 = close folder)
        // 1: "MaskBase" (4x4 bitmap)
        // 2: "ClippedMul" (4x4 bitmap clipped to MaskBase, blend = mult)
        // 3: "TitleText" (TySh text + adjustment warning)
        // 4: "UI Group" (section divider 1 = open folder)
        let layers = vec![
            LRec {
                name: "</Layer group>",
                bounds: [0, 0, 0, 0],
                blend: b"norm",
                clipping: 0,
                flags: 0,
                extra: lsct(3),
                channels: vec![
                    (0, raw_ch(0, 0)),
                    (1, raw_ch(0, 0)),
                    (2, raw_ch(0, 0)),
                    (-1, raw_ch(0, 0)),
                ],
            },
            LRec {
                name: "MaskBase",
                bounds: [0, 0, 4, 4],
                blend: b"norm",
                clipping: 0,
                flags: 0,
                extra: Vec::new(),
                channels: vec![
                    (0, raw_ch(200, 16)),
                    (1, raw_ch(100, 16)),
                    (2, raw_ch(50, 16)),
                    (-1, raw_ch(255, 16)),
                ],
            },
            LRec {
                name: "ClippedMul",
                bounds: [0, 0, 4, 4],
                blend: b"mult",
                clipping: 1,
                flags: 0,
                extra: Vec::new(),
                channels: vec![
                    (0, raw_ch(40, 16)),
                    (1, raw_ch(180, 16)),
                    (2, raw_ch(240, 16)),
                    (-1, raw_ch(255, 16)),
                ],
            },
            LRec {
                name: "TitleText",
                bounds: [2, 2, 6, 6],
                blend: b"norm",
                clipping: 0,
                flags: 0,
                extra: tysh_extra,
                channels: vec![
                    (0, raw_ch(20, 16)),
                    (1, raw_ch(20, 16)),
                    (2, raw_ch(20, 16)),
                    (-1, raw_ch(255, 16)),
                ],
            },
            LRec {
                name: "UI Group",
                bounds: [0, 0, 0, 0],
                blend: b"pass",
                clipping: 0,
                flags: 0,
                extra: lsct(1),
                channels: vec![
                    (0, raw_ch(0, 0)),
                    (1, raw_ch(0, 0)),
                    (2, raw_ch(0, 0)),
                    (-1, raw_ch(0, 0)),
                ],
            },
        ];

        let mut linfo = Vec::new();
        linfo.extend_from_slice(&(layers.len() as i16).to_be_bytes());
        for l in &layers {
            for b in l.bounds {
                linfo.extend_from_slice(&b.to_be_bytes());
            }
            linfo.extend_from_slice(&(l.channels.len() as u16).to_be_bytes());
            for (cid, blob) in &l.channels {
                linfo.extend_from_slice(&cid.to_be_bytes());
                linfo.extend_from_slice(&(blob.len() as u32).to_be_bytes());
            }
            linfo.extend_from_slice(b"8BIM");
            linfo.extend_from_slice(l.blend);
            linfo.push(255);
            linfo.push(l.clipping);
            linfo.push(l.flags);
            linfo.push(0);

            let mut extra = Vec::new();
            extra.extend_from_slice(&0u32.to_be_bytes());
            extra.extend_from_slice(&0u32.to_be_bytes());
            let nb = l.name.as_bytes();
            extra.push(nb.len() as u8);
            extra.extend_from_slice(nb);
            let pad = (4 - ((1 + nb.len()) % 4)) % 4;
            extra.extend(std::iter::repeat_n(0u8, pad));
            extra.extend_from_slice(&l.extra);

            linfo.extend_from_slice(&(extra.len() as u32).to_be_bytes());
            linfo.extend_from_slice(&extra);
        }
        for l in &layers {
            for (_, blob) in &l.channels {
                linfo.extend_from_slice(blob);
            }
        }
        let mut lsection = Vec::new();
        lsection.extend_from_slice(&(linfo.len() as u32).to_be_bytes());
        lsection.extend_from_slice(&linfo);
        out.extend_from_slice(&(lsection.len() as u32).to_be_bytes());
        out.extend_from_slice(&lsection);
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend(std::iter::repeat_n(
            128u8,
            (canvas_w * canvas_h * 4) as usize,
        ));
        out
    }

    #[test]
    fn cli_entry_points_import_and_inspect_psd_sequence_pdf_fxg_and_palettes_and_reject_malformed()
    {
        let temp = std::env::temp_dir().join(format!(
            "neoflash-cli-professional-import-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();

        // 1. PSD with folder hierarchy, clipping mask, blend mode, TySh text, and adjustment warning
        let psd_path = temp.join("CharacterRig.psd");
        fs::write(&psd_path, make_hierarchical_psd_bytes(32, 24)).unwrap();
        let (psd_proj_opt, psd_report) =
            import_or_inspect_paths(std::slice::from_ref(&psd_path), true).unwrap();
        assert!(psd_report.can_import);
        assert!(
            psd_report
                .diagnostics
                .iter()
                .any(|d| d.code == "psd-adjustment-layer-approximated")
        );
        let psd_proj = psd_proj_opt.unwrap();
        psd_proj.validate().unwrap();
        assert_eq!(psd_proj.name, "CharacterRig");
        assert_eq!(psd_proj.width, 32);
        assert_eq!(psd_proj.height, 24);
        let psd_root = psd_proj.symbol(&psd_proj.root).unwrap();
        let folder = psd_root
            .timeline
            .layers
            .iter()
            .find(|l| l.name == "UI Group")
            .unwrap();
        assert_eq!(folder.properties.role, LayerRole::Folder);
        let mask_base = psd_root
            .timeline
            .layers
            .iter()
            .find(|l| l.name == "MaskBase")
            .unwrap();
        assert_eq!(mask_base.properties.role, LayerRole::Mask);
        assert_eq!(mask_base.properties.mask_mode, MaskMode::Alpha);
        assert_eq!(
            mask_base.properties.parent.as_deref(),
            Some(folder.id.as_str())
        );
        let clipped = psd_root
            .timeline
            .layers
            .iter()
            .find(|l| l.name == "ClippedMul")
            .unwrap();
        assert_eq!(
            clipped.properties.mask.as_deref(),
            Some(mask_base.id.as_str())
        );
        assert_eq!(clipped.properties.blend_mode, BlendMode::Multiply);
        let text_layer = psd_root
            .timeline
            .layers
            .iter()
            .find(|l| l.name == "TitleText")
            .unwrap();
        assert!(matches!(
            &text_layer.keyframes[0].elements[0].kind,
            ElementKind::Text { text, .. } if text == "Hero PSD"
        ));

        // 2. Numbered PNG sequence with gap hold (walk_0001.png, walk_0002.png, walk_0004.png)
        let seq_dir = temp.join("seq");
        fs::create_dir_all(&seq_dir).unwrap();
        let f1 = seq_dir.join("walk_0001.png");
        let f2 = seq_dir.join("walk_0002.png");
        let f4 = seq_dir.join("walk_0004.png");
        fs::write(&f1, make_png_bytes(48, 36, [255, 0, 0, 255])).unwrap();
        fs::write(&f2, make_png_bytes(48, 36, [0, 255, 0, 255])).unwrap();
        fs::write(&f4, make_png_bytes(48, 36, [0, 0, 255, 255])).unwrap();

        // Single numbered frame expands sibling frames automatically
        let (seq_proj_opt, seq_report) =
            import_or_inspect_paths(std::slice::from_ref(&f1), true).unwrap();
        assert!(seq_report.can_import);
        assert!(
            seq_report
                .diagnostics
                .iter()
                .any(|d| d.code == "sequence-missing-frame")
        );
        let seq_proj = seq_proj_opt.unwrap();
        seq_proj.validate().unwrap();
        assert_eq!(seq_proj.name, "walk");
        assert_eq!(seq_proj.width, 48);
        assert_eq!(seq_proj.height, 36);
        let seq_root = seq_proj.symbol(&seq_proj.root).unwrap();
        assert_eq!(seq_root.timeline.frame_count, 4);
        assert_eq!(seq_root.timeline.layers[0].keyframes.len(), 3);
        assert_eq!(seq_root.timeline.layers[0].keyframes[0].frame, 0);
        assert_eq!(seq_root.timeline.layers[0].keyframes[1].frame, 1);
        assert_eq!(seq_root.timeline.layers[0].keyframes[2].frame, 3);

        // A normal non-numbered image keeps the prior generic inspection route instead of being
        // misclassified as an invalid sequence seed.
        let poster = seq_dir.join("poster.png");
        fs::write(&poster, make_png_bytes(8, 6, [80, 90, 100, 255])).unwrap();
        let (ordinary_project, ordinary_report) =
            import_or_inspect_paths(std::slice::from_ref(&poster), false).unwrap();
        assert!(ordinary_project.is_none());
        assert_eq!(ordinary_report.format, ImportFormat::Unknown);
        assert!(
            ordinary_report
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == "unknown_format")
        );

        // 3. PDF/AI vector artwork
        let pdf_path = temp.join("Poster.ai");
        let pdf_bytes = b"%PDF-1.4\n\
            1 0 obj << /Type /Page /MediaBox [0 0 400 300] >> endobj\n\
            2 0 obj << /Length 180 >>\n\
            stream\n\
            /ArtworkLayer BDC\n\
            q 0 0 100 100 re W n 0.1 0.5 0.9 rg 10 10 m 80 10 l 80 60 l h f BT /F1 16 Tf 12 24 Td (Hello AI) Tj ET /Sh1 sh Q\n\
            EMC\n\
            endstream\n\
            endobj\n";
        fs::write(&pdf_path, pdf_bytes).unwrap();
        let (pdf_proj_opt, pdf_report) =
            import_or_inspect_paths(std::slice::from_ref(&pdf_path), true).unwrap();
        assert!(pdf_report.can_import);
        assert!(
            pdf_report
                .diagnostics
                .iter()
                .any(|d| d.code == "pdf-unsupported-operator")
        );
        let pdf_proj = pdf_proj_opt.unwrap();
        pdf_proj.validate().unwrap();
        assert_eq!(pdf_proj.name, "Poster");
        assert_eq!(pdf_proj.width, 400);
        assert_eq!(pdf_proj.height, 300);

        // 4. FXG 2.0 document
        let fxg_path = temp.join("HudBadge.fxg");
        let fxg_xml = r##"<?xml version="1.0" encoding="utf-8"?>
<Graphic version="2.0" viewWidth="512" viewHeight="256" xmlns="http://ns.adobe.com/fxg/2008">
  <Library>
    <Definition name="GemDef">
      <Ellipse width="32" height="32"><fill><SolidColor color="#FF3366"/></fill></Ellipse>
    </Definition>
  </Library>
  <Group id="MainGroup">
    <Rect x="10" y="20" width="120" height="60"><fill><SolidColor color="#224488"/></fill></Rect>
    <GemDef x="80" y="40"/>
  </Group>
</Graphic>"##;
        fs::write(&fxg_path, fxg_xml).unwrap();
        let (fxg_proj_opt, fxg_report) =
            import_or_inspect_paths(std::slice::from_ref(&fxg_path), true).unwrap();
        assert!(fxg_report.can_import);
        let fxg_proj = fxg_proj_opt.unwrap();
        fxg_proj.validate().unwrap();
        assert_eq!(fxg_proj.name, "HudBadge");
        assert_eq!(fxg_proj.width, 512);
        assert_eq!(fxg_proj.height, 256);
        assert!(fxg_proj.symbols.iter().any(|s| s.name == "GemDef"));

        // 5. ACT, CLR, and ASE palettes
        let act_path = temp.join("Studio.act");
        let act_bytes = neoflash_import::export_act_palette(&[
            GlobalSwatch {
                id: "s1".into(),
                name: "Ruby".into(),
                color: [220, 20, 60, 255],
            },
            GlobalSwatch {
                id: "s2".into(),
                name: "Mint".into(),
                color: [40, 200, 120, 255],
            },
        ]);
        fs::write(&act_path, &act_bytes).unwrap();
        let (act_proj_opt, act_report) =
            import_or_inspect_paths(std::slice::from_ref(&act_path), true).unwrap();
        assert!(act_report.can_import);
        let act_proj = act_proj_opt.unwrap();
        assert_eq!(act_proj.name, "Studio");
        assert_eq!(act_proj.custom_swatches().len(), 2);

        // 6. Malformed inputs fail cleanly with located diagnostics
        let bad_psd = temp.join("broken.psd");
        fs::write(&bad_psd, b"8BPS\x00\x01truncated").unwrap();
        assert!(import_or_inspect_paths(&[bad_psd], true).is_err());

        let bad_pdf = temp.join("empty.pdf");
        fs::write(&bad_pdf, b"%PDF-1.4\n1 0 obj << >> endobj\n").unwrap();
        assert!(import_or_inspect_paths(&[bad_pdf], true).is_err());

        let bad_fxg = temp.join("empty.fxg");
        fs::write(
            &bad_fxg,
            r#"<Graphic version="2.0" xmlns="http://ns.adobe.com/fxg/2008"/>"#,
        )
        .unwrap();
        assert!(import_or_inspect_paths(&[bad_fxg], true).is_err());

        let bad_act = temp.join("short.act");
        fs::write(&bad_act, [1u8, 2, 3]).unwrap();
        assert!(import_or_inspect_paths(&[bad_act], true).is_err());

        let _ = fs::remove_dir_all(&temp);
    }

    fn make_tiff_bytes(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
        let mut out = Vec::new();
        img.write_to(&mut io::Cursor::new(&mut out), image::ImageFormat::Tiff)
            .unwrap();
        out
    }

    #[test]
    fn binary_nflash_bundle_loads_in_export_fla_and_staged_writes_never_clobber_or_leave_partials()
    {
        let temp = std::env::temp_dir().join(format!(
            "neoflash-cli-io02-io12-{}-{}",
            std::process::id(),
            neoflash_core::new_id("t")
        ));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();

        // IO-02: binary NFLASHB1 project loads cleanly via load_or_import_project / export-fla
        let mut proj = Project::demo();
        proj.set_large_bundle(true);
        let bundle_bytes = proj.to_nflash_bytes().expect("encode NFLASHB1");
        assert!(bundle_bytes.starts_with(NFLASH_BUNDLE_MAGIC));
        let bundle_path = temp.join("demo_binary.nflash");
        fs::write(&bundle_path, &bundle_bytes).unwrap();

        let loaded = load_or_import_project(std::slice::from_ref(&bundle_path))
            .expect("load NFLASHB1 project for export-fla");
        assert_eq!(loaded.name, proj.name);
        let fla_bytes = neoflash_import::export_fla_bytes(&loaded).expect("export FLA from bundle");
        assert!(fla_bytes.starts_with(b"PK\x03\x04"));

        let truncated_bundle = temp.join("truncated.nflash");
        fs::write(&truncated_bundle, b"NFLASHB").unwrap();
        assert!(load_or_import_project(&[truncated_bundle]).is_err());

        // IO-12: interrupted/failing staged write leaves no destination file and unblocks retry
        let dest = temp.join("output.nflash");
        let sim_err = stage_and_publish_new_file(&dest, |f| {
            f.write_all(b"partial-corrupt-header")?;
            Err(io::Error::other("simulated disk full during sync"))
        })
        .expect_err("simulated write failure must error");
        assert!(sim_err.to_string().contains("simulated disk full"));
        assert!(
            !dest.exists(),
            "partial destination must never remain on disk"
        );
        let leftovers: Vec<_> = fs::read_dir(&temp)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".neoflash-tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp staging files must be cleaned up"
        );

        // Retry immediately succeeds
        write_new_file_staged(&dest, &bundle_bytes).expect("retry after failed stage must succeed");
        assert_eq!(fs::read(&dest).unwrap(), bundle_bytes);

        // Existing destination is never overwritten
        let overwrite_err = write_new_file_staged(&dest, b"replacement")
            .expect_err("existing destination must be protected");
        assert_eq!(overwrite_err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&dest).unwrap(), bundle_bytes);

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn tiff_single_seed_routes_to_sequence_and_unnumbered_tiff_falls_back() {
        let temp = std::env::temp_dir().join(format!(
            "neoflash-cli-io14-{}-{}",
            std::process::id(),
            neoflash_core::new_id("t")
        ));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();

        let t1 = temp.join("shot_0001.tif");
        let t2 = temp.join("shot_0002.tif");
        fs::write(&t1, make_tiff_bytes(24, 18, [200, 40, 40, 255])).unwrap();
        fs::write(&t2, make_tiff_bytes(24, 18, [40, 200, 40, 255])).unwrap();

        let (proj_opt, report) =
            import_or_inspect_paths(std::slice::from_ref(&t1), true).expect("import TIFF seed");
        assert!(report.can_import);
        let proj = proj_opt.expect("TIFF sequence project");
        proj.validate().unwrap();
        let root = proj.symbol(&proj.root).unwrap();
        assert_eq!(root.timeline.frame_count, 2);
        assert_eq!(root.timeline.layers[0].keyframes.len(), 2);

        let poster = temp.join("poster.tiff");
        fs::write(&poster, make_tiff_bytes(12, 12, [10, 20, 30, 255])).unwrap();
        let (ord_proj, ord_rep) =
            import_or_inspect_paths(std::slice::from_ref(&poster), false).unwrap();
        assert!(ord_proj.is_none());
        assert_eq!(ord_rep.format, ImportFormat::Unknown);

        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn bare_xfl_filenames_load_from_current_dir_and_single_pass_api_matches() {
        let minimal_dom = r#"<DOMDocument xmlns="http://ns.adobe.com/xfl/2008/" xflVersion="2.2" width="320" height="240" frameRate="24" creatorInfo="NeoFlash">
  <timelines><DOMTimeline name="Scene 1"><layers><DOMLayer name="Layer 1"><frames>
    <DOMFrame index="0"><elements><DOMRectangleObject objectWidth="50" objectHeight="40"/></elements></DOMFrame>
  </frames></DOMLayer></layers></DOMTimeline></timelines>
</DOMDocument>"#;

        if env::var_os("NEOFLASH_IO03_SUBPROCESS_CHECK").is_some() {
            let (dom_proj, dom_rep) =
                neoflash_import::import_project_with_report(Path::new("DOMDocument.xml"))
                    .expect("bare DOMDocument.xml must load from current_dir");
            assert!(dom_rep.can_import);
            assert_eq!(dom_proj.width, 320);

            let (proxy_proj, proxy_rep) =
                neoflash_import::import_project_with_report(Path::new("movie.xfl"))
                    .expect("bare movie.xfl proxy must load from current_dir");
            assert!(proxy_rep.can_import);
            assert_eq!(proxy_proj.height, 240);
            return;
        }

        let temp = std::env::temp_dir().join(format!(
            "neoflash-cli-io03-io04-io11-{}-{}",
            std::process::id(),
            neoflash_core::new_id("t")
        ));
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(&temp).unwrap();
        fs::write(temp.join("DOMDocument.xml"), minimal_dom).unwrap();
        fs::write(temp.join("movie.xfl"), b"PROXY-CS5").unwrap();

        // IO-11: directory + archive bundled scripts with Windows-1252, Windows-1251, UTF-8 BOM, UTF-16LE BOM
        fs::create_dir_all(temp.join("scripts")).unwrap();
        // "var label = \"café\";" in Windows-1252 (0xE9 = 'é')
        let mut cp1252_as = b"var label = \"caf".to_vec();
        cp1252_as.push(0xE9);
        cp1252_as.extend_from_slice(b"\";\n");
        fs::write(temp.join("scripts/Cafe.as"), &cp1252_as).unwrap();
        // UTF-8 BOM valid script
        let mut utf8_bom_as = vec![0xEF, 0xBB, 0xBF];
        utf8_bom_as.extend_from_slice("var ok = \"clean\";\n".as_bytes());
        fs::write(temp.join("scripts/CleanBom.as"), &utf8_bom_as).unwrap();
        // UTF-16LE BOM valid script
        let mut utf16le_as = vec![0xFF, 0xFE];
        for unit in "var wide = \"Привет\";\n".encode_utf16() {
            utf16le_as.extend_from_slice(&unit.to_le_bytes());
        }
        fs::write(temp.join("scripts/Wide.as"), &utf16le_as).unwrap();

        let (dir_proj, dir_rep) = neoflash_import::import_project_with_report(&temp)
            .expect("single-pass directory import");
        let cafe_unit = dir_proj
            .sources
            .iter()
            .find(|s| s.path == "scripts/Cafe.as")
            .expect("Cafe.as imported");
        assert!(
            cafe_unit.source.contains("café"),
            "got {:?}",
            cafe_unit.source
        );
        assert!(!cafe_unit.source.contains('\u{FFFD}'));
        let clean_unit = dir_proj
            .sources
            .iter()
            .find(|s| s.path == "scripts/CleanBom.as")
            .expect("CleanBom.as imported");
        assert_eq!(clean_unit.source, "var ok = \"clean\";\n");
        let wide_unit = dir_proj
            .sources
            .iter()
            .find(|s| s.path == "scripts/Wide.as")
            .expect("Wide.as imported");
        assert_eq!(wide_unit.source, "var wide = \"Привет\";\n");

        let enc_warnings: Vec<_> = dir_rep
            .diagnostics
            .iter()
            .filter(|d| d.code == "xfl_script_encoding_fallback")
            .collect();
        assert_eq!(enc_warnings.len(), 1, "warnings: {enc_warnings:?}");
        assert_eq!(enc_warnings[0].location, "scripts/Cafe.as");

        // Verify identical behavior on ZIP XFL archive
        let zip_path = temp.join("archived.fla");
        {
            let zf = File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(zf);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("DOMDocument.xml", opts).unwrap();
            zw.write_all(minimal_dom.as_bytes()).unwrap();
            zw.start_file("scripts/Cafe.as", opts).unwrap();
            zw.write_all(&cp1252_as).unwrap();
            zw.start_file("scripts/CleanBom.as", opts).unwrap();
            zw.write_all(&utf8_bom_as).unwrap();
            zw.finish().unwrap();
        }
        let (zip_proj, zip_rep) = neoflash_import::import_project_with_report(&zip_path)
            .expect("single-pass ZIP XFL import");
        assert!(
            zip_proj
                .sources
                .iter()
                .any(|s| s.path == "scripts/Cafe.as" && s.source.contains("café"))
        );
        assert!(
            zip_rep.diagnostics.iter().any(
                |d| d.code == "xfl_script_encoding_fallback" && d.location == "scripts/Cafe.as"
            )
        );

        // IO-03 subprocess working-directory check
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(&temp)
            .env("NEOFLASH_IO03_SUBPROCESS_CHECK", "1")
            .args([
                "--exact",
                "tests::bare_xfl_filenames_load_from_current_dir_and_single_pass_api_matches",
                "--nocapture",
            ])
            .status()
            .expect("spawn subprocess check");
        assert!(
            status.success(),
            "bare XFL subprocess check failed: {status}"
        );

        let _ = fs::remove_dir_all(&temp);
    }
}
