//! Atomic file staging, destination marker guards, bounded `.nflash` file readers, and path identity checks.

use super::*;

pub(crate) fn has_non_ignorable_dir_entries(dir: &Path) -> std::io::Result<bool> {
    if !dir.exists() {
        return Ok(false);
    }
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if entry.file_name() != ".DS_Store" {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn read_neoflash_marker_files(dir: &Path) -> Option<Vec<String>> {
    let text = fs::read_to_string(dir.join(MARKER)).ok()?;
    let marker = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    if marker["generator"] != "NeoFlash" || marker["format_version"] != 1 {
        return None;
    }
    let names = marker["files"].as_array()?;
    let files: Vec<String> = names
        .iter()
        .map(|name| name.as_str().map(str::to_owned))
        .collect::<Option<_>>()?;
    validate_package_path_set(files.iter().map(String::as_str)).ok()?;
    Some(files)
}

pub(crate) fn is_neoflash_native_banner_html(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.len() > 16 * 1024 * 1024 {
        return false;
    }
    let Ok(text) = fs::read_to_string(path) else {
        return false;
    };
    text.contains("<meta name=\"ad.size\"")
        && text.contains("id=\"nf-ad\"")
        && text.contains("window.clickTag")
}

pub(crate) fn is_neoflash_native_banner_dir(dir: &Path) -> std::io::Result<bool> {
    if !dir.is_dir() {
        return Ok(false);
    }
    let mut found_banner = false;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if name == ".DS_Store" {
            continue;
        }
        let Some(name_str) = name.to_str() else {
            return Ok(false);
        };
        if name_str.eq_ignore_ascii_case("index.html")
            && is_neoflash_native_banner_html(&entry.path())
        {
            found_banner = true;
        } else {
            return Ok(false);
        }
    }
    Ok(found_banner)
}

pub(crate) fn cleanup_stale_package_files(
    output_dir: &Path,
    previous_files: &[String],
    keep_lower: &BTreeSet<String>,
) {
    for stale in previous_files {
        // A case-only rename addresses the same file on the default macOS filesystem. Never
        // delete the freshly written spelling while cleaning the marker's previous spelling.
        if validate_package_relative_path(stale).is_ok()
            && !keep_lower.contains(&stale.to_lowercase())
        {
            let _ = fs::remove_file(output_dir.join(stale));
        }
    }
    let _ = fs::remove_dir(output_dir.join("assets"));
}

pub(crate) fn previous_package_files(output_dir: &Path) -> Result<Vec<String>, ExportError> {
    if !has_non_ignorable_dir_entries(output_dir)? {
        return Ok(Vec::new());
    }
    if let Some(marker_files) = read_neoflash_marker_files(output_dir) {
        return Ok(marker_files);
    }
    if is_neoflash_native_banner_dir(output_dir)? {
        return Ok(vec!["index.html".to_owned()]);
    }
    Err(ExportError::Destination(output_dir.display().to_string()))
}

/// Verify that `output_dir` is empty or contains only a previous NeoFlash-managed package.
///
/// This read-only check is shared with headless transactions so they can reject an unowned or
/// malformed destination before recursively snapshotting it.
pub fn preflight_package_output_dir(output_dir: &Path) -> Result<(), ExportError> {
    previous_package_files(output_dir).map(|_| ())
}

/// Writes generated files (index.html last) into a NeoFlash-owned folder and removes files an
/// earlier export there generated that this one no longer has.
pub(crate) fn write_package(
    output_dir: &Path,
    files: &[(String, Vec<u8>)],
    name: &str,
    kind: &str,
) -> Result<PathBuf, ExportError> {
    validate_package_file_names(files)?;
    let previous_files = previous_package_files(output_dir)?;
    // Verify that every planned destination (and any existing non-directory prefix component) is
    // owned by the previous NeoFlash package manifest so user-authored files beside a module-only
    // export (such as a custom `index.html`) are never overwritten (`IO-62`).
    let owned_previous: BTreeSet<String> = previous_files
        .iter()
        .map(|f| f.replace('\\', "/").to_lowercase())
        .collect();
    for (file, _) in files {
        let norm = file.replace('\\', "/");
        let target = output_dir.join(&norm);
        if fs::symlink_metadata(&target).is_ok() && !owned_previous.contains(&norm.to_lowercase()) {
            return Err(ExportError::Destination(target.display().to_string()));
        }
        let mut rel_prefix = PathBuf::new();
        let parts: Vec<&str> = norm.split('/').collect();
        if parts.len() > 1 {
            for seg in &parts[..parts.len() - 1] {
                rel_prefix.push(seg);
                let anc = output_dir.join(&rel_prefix);
                if let Ok(meta) = fs::symlink_metadata(&anc)
                    && !meta.file_type().is_dir()
                {
                    let anc_norm = rel_prefix
                        .to_string_lossy()
                        .replace('\\', "/")
                        .to_lowercase();
                    if !owned_previous.contains(&anc_norm) {
                        return Err(ExportError::Destination(anc.display().to_string()));
                    }
                }
            }
        }
    }
    fs::create_dir_all(output_dir)?;
    let current_names: BTreeSet<String> =
        files.iter().map(|(name, _)| name.to_lowercase()).collect();
    let marker = package_marker(files, name, kind)?;
    // Stage every generated file in sibling temp files before replacing any existing output file,
    // so an I/O error mid-package never leaves a half-overwritten build behind.
    let (last, rest) = files
        .split_last()
        .expect("a package always has an index file");
    let mut staged: Vec<(PathBuf, PathBuf)> = Vec::with_capacity(files.len() + 1);
    let mut created_dirs = Vec::new();
    let stage_result = (|| -> std::io::Result<()> {
        for (file, bytes) in rest {
            let target = output_dir.join(file);
            ensure_export_dir_tracked(
                target.parent().unwrap_or_else(|| Path::new(".")),
                &mut created_dirs,
            )?;
            let temp = reserve_temp_file(&target, bytes)?;
            staged.push((temp, target));
        }
        let marker_target = output_dir.join(MARKER);
        let marker_temp = reserve_temp_file(&marker_target, &marker)?;
        staged.push((marker_temp, marker_target));
        let last_target = output_dir.join(&last.0);
        let last_temp = reserve_temp_file(&last_target, &last.1)?;
        staged.push((last_temp, last_target));
        Ok(())
    })();
    if let Err(err) = stage_result {
        for (temp, _) in staged {
            let _ = fs::remove_file(temp);
        }
        cleanup_created_export_dirs(&mut created_dirs);
        return Err(ExportError::Io(err));
    }
    if let Err(err) = commit_staged_files_atomically(&staged) {
        for (temp, _) in &staged {
            let _ = fs::remove_file(temp);
        }
        cleanup_created_export_dirs(&mut created_dirs);
        return Err(ExportError::Io(err));
    }
    cleanup_stale_package_files(output_dir, &previous_files, &current_names);
    Ok(output_dir.join(&last.0))
}

pub(crate) fn ensure_export_dir_tracked(
    dir: &Path,
    created_dirs: &mut Vec<PathBuf>,
) -> std::io::Result<()> {
    if dir.as_os_str().is_empty() || dir.is_dir() {
        return Ok(());
    }
    let mut missing = Vec::new();
    let mut current = Some(dir);
    while let Some(path) = current {
        if path.as_os_str().is_empty() || path.exists() {
            break;
        }
        missing.push(path.to_path_buf());
        current = path.parent();
    }
    for path in missing.into_iter().rev() {
        match fs::create_dir(&path) {
            Ok(()) => created_dirs.push(path),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir() => {}
            Err(err) => return Err(err),
        }
    }
    if dir.is_dir() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotADirectory,
            format!("export parent '{}' is not a directory", dir.display()),
        ))
    }
}

pub(crate) fn cleanup_created_export_dirs(created_dirs: &mut Vec<PathBuf>) {
    for dir in created_dirs.drain(..).rev() {
        let _ = fs::remove_dir(dir);
    }
}

#[derive(Debug)]
pub(crate) struct PublishedFileState {
    target: PathBuf,
    backup: Option<PathBuf>,
}

/// Commit a set of sibling-staged files as one rollback-capable transaction.
///
/// Renaming a staged file is atomic by itself, but a package contains several files. Backing up
/// each existing target lets a later rename failure restore every file already replaced. Staged
/// files that have not moved remain owned by the caller and may be removed normally.
pub fn commit_staged_files_atomically(staged_files: &[(PathBuf, PathBuf)]) -> std::io::Result<()> {
    commit_staged_files_atomically_impl(staged_files, true)
}

pub(crate) fn commit_staged_files_atomically_impl(
    staged_files: &[(PathBuf, PathBuf)],
    sync_parent_dirs: bool,
) -> std::io::Result<()> {
    // Keep the short backup/replace window invisible to another exporter in this process. This is
    // especially important on Windows, where replacing an existing destination needs two renames.
    static COMMIT_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _commit_guard = COMMIT_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);

    for (_, target) in staged_files {
        match fs::symlink_metadata(target) {
            Ok(metadata) if metadata.file_type().is_dir() => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::IsADirectory,
                    format!(
                        "cannot replace export file '{}' because it is a directory",
                        target.display()
                    ),
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
        }
    }

    // A single output needs no package rollback. Use the platform's one-step replacement so an
    // external reader always sees either the old file or the new file, never an absent target.
    // The backup transaction below is reserved for sets where a later rename may need to restore
    // files already published.
    if let [(temp, target)] = staged_files {
        replace_staged_file_atomically(temp, target, sync_parent_dirs)?;
        if sync_parent_dirs
            && let Some(parent) = target.parent()
            && !parent.as_os_str().is_empty()
            && let Ok(dir_file) = fs::File::open(parent)
        {
            let _ = dir_file.sync_all();
        }
        return Ok(());
    }

    let mut published = Vec::with_capacity(staged_files.len());
    for (temp, target) in staged_files {
        let backup = match fs::symlink_metadata(target) {
            Ok(metadata) if metadata.file_type().is_dir() => {
                let err = std::io::Error::new(
                    std::io::ErrorKind::IsADirectory,
                    format!(
                        "cannot replace export file '{}' because it is a directory",
                        target.display()
                    ),
                );
                return Err(with_rollback_result(err, &mut published));
            }
            Ok(_) => {
                let backup = match reserve_backup_path(target) {
                    Ok(path) => path,
                    Err(err) => return Err(with_rollback_result(err, &mut published)),
                };
                if let Err(err) = fs::rename(target, &backup) {
                    return Err(with_rollback_result(err, &mut published));
                }
                Some(backup)
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
            Err(err) => return Err(with_rollback_result(err, &mut published)),
        };

        published.push(PublishedFileState {
            target: target.clone(),
            backup,
        });
        if let Err(err) = fs::rename(temp, target) {
            return Err(with_rollback_result(err, &mut published));
        }
    }

    let mut touched_parents = BTreeSet::new();
    for state in &published {
        if let Some(backup) = &state.backup {
            let _ = fs::remove_file(backup);
        }
        if let Some(parent) = state.target.parent()
            && !parent.as_os_str().is_empty()
        {
            touched_parents.insert(parent.to_path_buf());
        }
    }
    if sync_parent_dirs {
        for parent in touched_parents {
            if let Ok(dir_file) = fs::File::open(parent) {
                let _ = dir_file.sync_all();
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn replace_staged_file_atomically(
    source: &Path,
    target: &Path,
    write_through: bool,
) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt as _;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    unsafe extern "system" {
        fn MoveFileExW(
            existing_file_name: *const u16,
            new_file_name: *const u16,
            flags: u32,
        ) -> i32;
    }

    // Canonicalizing the existing adjacent parent yields a verbatim (`\\?\`) path on Windows,
    // retaining Unicode and long-path support even when the final target does not exist yet.
    let adjacent_absolute = |path: &Path| -> std::io::Result<PathBuf> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let name = path.file_name().ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("export path '{}' has no file name", path.display()),
            )
        })?;
        Ok(fs::canonicalize(parent)?.join(name))
    };
    let source = adjacent_absolute(source)?;
    let target = adjacent_absolute(target)?;
    let source_wide: Vec<u16> = source
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let target_wide: Vec<u16> = target
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let flags = MOVEFILE_REPLACE_EXISTING
        | if write_through {
            MOVEFILE_WRITE_THROUGH
        } else {
            0
        };

    // SAFETY: both UTF-16 buffers are NUL-terminated and remain alive for the call. Staging file
    // handles are closed by `reserve_temp_file` or the caller before this function is entered.
    if unsafe { MoveFileExW(source_wide.as_ptr(), target_wide.as_ptr(), flags) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn replace_staged_file_atomically(
    source: &Path,
    target: &Path,
    _write_through: bool,
) -> std::io::Result<()> {
    fs::rename(source, target)
}

pub(crate) fn reserve_backup_path(target: &Path) -> std::io::Result<PathBuf> {
    static BACKUP_ID: AtomicU64 = AtomicU64::new(1);
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let name = target
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("output");
    for _ in 0..32 {
        let candidate = parent.join(format!(
            ".{name}.neoflash-{}-{}.backup",
            std::process::id(),
            BACKUP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::symlink_metadata(&candidate) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(candidate),
            Ok(_) => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not reserve a unique export backup file",
    ))
}

pub(crate) fn with_rollback_result(
    original: std::io::Error,
    published: &mut Vec<PublishedFileState>,
) -> std::io::Error {
    let mut rollback_errors = Vec::new();
    for state in published.drain(..).rev() {
        match fs::remove_file(&state.target) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => rollback_errors.push(format!(
                "could not remove replacement '{}': {err}",
                state.target.display()
            )),
        }
        if let Some(backup) = state.backup
            && let Err(err) = fs::rename(&backup, &state.target)
        {
            rollback_errors.push(format!(
                "could not restore '{}' from '{}': {err}",
                state.target.display(),
                backup.display()
            ));
        }
    }
    if rollback_errors.is_empty() {
        original
    } else {
        std::io::Error::new(
            original.kind(),
            format!(
                "{original}; rollback also failed: {}",
                rollback_errors.join("; ")
            ),
        )
    }
}

pub fn reserve_temp_file(path: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    static TEMP_ID: AtomicU64 = AtomicU64::new(1);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .unwrap_or("output");
    for _ in 0..32 {
        let temp = parent.join(format!(
            ".{name}.neoflash-{}-{}.tmp",
            std::process::id(),
            TEMP_ID.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = match OpenOptions::new().write(true).create_new(true).open(&temp) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        };
        let write_result = (|| {
            file.write_all(bytes)?;
            file.flush()
        })();
        drop(file);
        if let Err(err) = write_result {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
        return Ok(temp);
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not reserve a unique temporary export file",
    ))
}

/// Write `bytes` to `path` atomically by staging in a sibling temp file and renaming.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temp = reserve_temp_file(path, bytes)?;
    // Single-file frame/sequence writers may call this thousands of times; the sibling rename is
    // atomic without forcing a directory fsync for each frame.
    let result = commit_staged_files_atomically_impl(&[(temp.clone(), path.to_path_buf())], false);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Structured error returned by [`read_nflash_project_file`] and [`load_cli_project_source`] (`IO-02`).
#[derive(Debug, Error)]
pub enum NflashFileReadError {
    #[error("Failed to read project '{}': {source}", path.display())]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("{label} '{}' exceeds the {limit_mib} MiB encoded input limit", path.display())]
    LimitExceeded {
        path: PathBuf,
        label: &'static str,
        limit_mib: usize,
    },
    #[error("Failed loading '{}': truncated or unsupported NFLASHB1 bundle header", path.display())]
    TruncatedBundleHeader { path: PathBuf },
    #[error("Failed loading '{}': {source}", path.display())]
    Project {
        path: PathBuf,
        #[source]
        source: neoflash_core::ProjectError,
    },
    #[error("Failed importing '{}': {source}", path.display())]
    Import {
        path: PathBuf,
        #[source]
        source: neoflash_import::ImportError,
    },
}

/// Bounded, format-aware `.nflash` project loader (`IO-02`).
///
/// Peeks the first 8 bytes of `path`, enforces `MAX_NFLASH_BUNDLE_BYTES` (`640 MiB`) for `NFLASHB1`
/// binary bundles and `MAX_PROJECT_JSON_BYTES` (`128 MiB`) for UTF-8 JSON documents, rejects
/// truncated `NFLASHB*` headers, and decodes + upgrades older format versions via
/// [`Project::from_nflash_bytes`].
pub fn read_nflash_project_file(path: &Path) -> Result<Project, NflashFileReadError> {
    use std::io::Read as _;

    let mut file = fs::File::open(path).map_err(|source| NflashFileReadError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let declared_len = file
        .metadata()
        .map_err(|source| NflashFileReadError::Io {
            path: path.to_path_buf(),
            source,
        })?
        .len();

    let mut prefix = [0u8; 8];
    let mut prefix_len = 0usize;
    while prefix_len < prefix.len() {
        match file.read(&mut prefix[prefix_len..]) {
            Ok(0) => break,
            Ok(n) => prefix_len += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(source) => {
                return Err(NflashFileReadError::Io {
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
    }

    let head = &prefix[..prefix_len];
    let (max_bytes, label) = if head == neoflash_core::NFLASH_BUNDLE_MAGIC {
        (neoflash_core::MAX_NFLASH_BUNDLE_BYTES, "PROJECT BUNDLE")
    } else if neoflash_core::has_nflash_bundle_prefix(head) {
        return Err(NflashFileReadError::TruncatedBundleHeader {
            path: path.to_path_buf(),
        });
    } else {
        (neoflash_core::MAX_PROJECT_JSON_BYTES, "PROJECT")
    };

    if declared_len > max_bytes as u64 {
        return Err(NflashFileReadError::LimitExceeded {
            path: path.to_path_buf(),
            label,
            limit_mib: max_bytes / (1024 * 1024),
        });
    }

    let initial_cap = usize::try_from(declared_len)
        .unwrap_or(max_bytes)
        .min(max_bytes)
        .max(prefix_len);
    let mut bytes = Vec::with_capacity(initial_cap);
    bytes.extend_from_slice(head);
    let remaining_budget = max_bytes.saturating_sub(prefix_len) as u64;
    file.take(remaining_budget + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| NflashFileReadError::Io {
            path: path.to_path_buf(),
            source,
        })?;
    if bytes.len() > max_bytes {
        return Err(NflashFileReadError::LimitExceeded {
            path: path.to_path_buf(),
            label,
            limit_mib: max_bytes / (1024 * 1024),
        });
    }

    Project::from_nflash_bytes(&bytes).map_err(|source| NflashFileReadError::Project {
        path: path.to_path_buf(),
        source,
    })
}

/// True when `path` designates a `.fla`, `.xfl` (archive, proxy, or directory), `DOMDocument.xml`,
/// or `.swf` interchange source rather than a `.nflash` document.
#[must_use]
pub fn is_interchange_project_path(path: &Path) -> bool {
    path.is_dir()
        || path
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("DOMDocument.xml"))
        || path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| {
                ext.eq_ignore_ascii_case("fla")
                    || ext.eq_ignore_ascii_case("xfl")
                    || ext.eq_ignore_ascii_case("swf")
            })
}

/// Load a CLI source project from either `.nflash` (JSON or `NFLASHB1` binary bundle) or
/// `.fla`/`.xfl`/`DOMDocument.xml`/`.swf` (`IO-02`).
pub fn load_cli_project_source(path: &Path) -> Result<Project, NflashFileReadError> {
    if is_interchange_project_path(path) {
        neoflash_import::import_project(path).map_err(|source| NflashFileReadError::Import {
            path: path.to_path_buf(),
            source,
        })
    } else {
        read_nflash_project_file(path)
    }
}

pub(crate) fn normalize_lexical_abs(path: &Path) -> PathBuf {
    use std::path::Component;
    let abs = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join(path)
    };
    let mut out = PathBuf::new();
    for comp in abs.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                let _ = out.pop();
            }
            Component::Normal(seg) => out.push(seg),
        }
    }
    out
}

pub(crate) fn canonicalize_existing_or_ancestors(path: &Path) -> PathBuf {
    use std::path::Component;
    let lex = normalize_lexical_abs(path);
    if let Ok(canon) = fs::canonicalize(&lex) {
        return canon;
    }
    // If `lex` itself is a dangling symlink, follow one hop relative to its parent before walking up.
    if let Ok(target) = fs::read_link(&lex) {
        let resolved = if target.is_absolute() {
            target
        } else {
            lex.parent().unwrap_or_else(|| Path::new("/")).join(target)
        };
        let norm = normalize_lexical_abs(&resolved);
        if norm != lex {
            return canonicalize_existing_or_ancestors(&norm);
        }
    }
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor: &Path = &lex;
    while let Some(parent) = cursor.parent() {
        if let Some(name) = cursor.file_name() {
            tail.push(name.to_os_string());
        }
        if parent.as_os_str().is_empty() {
            break;
        }
        if let Ok(mut canon_parent) = fs::canonicalize(parent) {
            for seg in tail.into_iter().rev() {
                canon_parent.push(seg);
            }
            let mut collapsed = PathBuf::new();
            for comp in canon_parent.components() {
                match comp {
                    Component::Prefix(p) => collapsed.push(p.as_os_str()),
                    Component::RootDir => collapsed.push(comp.as_os_str()),
                    Component::CurDir => {}
                    Component::ParentDir => {
                        let _ = collapsed.pop();
                    }
                    Component::Normal(seg) => collapsed.push(seg),
                }
            }
            return collapsed;
        }
        cursor = parent;
    }
    lex
}

#[cfg(unix)]
pub(crate) fn same_os_file_identity(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt as _;
    if let (Ok(ma), Ok(mb)) = (fs::metadata(a), fs::metadata(b)) {
        ma.dev() == mb.dev() && ma.ino() == mb.ino()
    } else {
        false
    }
}

#[cfg(windows)]
pub(crate) fn windows_file_identity(path: &Path) -> Option<(u64, u64)> {
    use std::ffi::c_void;
    use std::mem::MaybeUninit;
    use std::os::windows::io::AsRawHandle as _;

    #[repr(C)]
    struct FileTime {
        low_date_time: u32,
        high_date_time: u32,
    }

    #[repr(C)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }

    unsafe extern "system" {
        fn GetFileInformationByHandle(
            file: *mut c_void,
            information: *mut ByHandleFileInformation,
        ) -> i32;
    }

    let file = fs::File::open(path).ok()?;
    let mut info = MaybeUninit::<ByHandleFileInformation>::uninit();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), info.as_mut_ptr()) } == 0 {
        return None;
    }
    let info = unsafe { info.assume_init() };
    let idx = (u64::from(info.file_index_high) << 32) | u64::from(info.file_index_low);
    (idx != 0).then_some((u64::from(info.volume_serial_number), idx))
}

#[cfg(windows)]
pub(crate) fn same_os_file_identity(a: &Path, b: &Path) -> bool {
    matches!((windows_file_identity(a), windows_file_identity(b)), (Some(ia), Some(ib)) if ia == ib)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn same_os_file_identity(_a: &Path, _b: &Path) -> bool {
    false
}

pub(crate) fn resolved_paths_equal(ra: &Path, rb: &Path) -> bool {
    #[cfg(windows)]
    {
        ra.to_string_lossy()
            .eq_ignore_ascii_case(&rb.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        ra == rb
    }
}

/// True when `a` and `b` refer to the same file or filesystem alias (identical path, relative `./`
/// alias, symlink, hardlink, broken symlink target, or canonical ancestor + tail match) (`IO-01`).
#[must_use]
pub fn paths_refer_to_same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    if same_os_file_identity(a, b) {
        return true;
    }
    if normalize_lexical_abs(a) == normalize_lexical_abs(b) {
        return true;
    }
    let ra = canonicalize_existing_or_ancestors(a);
    let rb = canonicalize_existing_or_ancestors(b);
    resolved_paths_equal(&ra, &rb)
}

/// True when `candidate` refers to `dir` itself or any path nested inside `dir` (resolving
/// symlinks and canonical existing ancestors for not-yet-created subdirectories/files) (`IO-01`).
#[must_use]
pub fn path_is_inside_dir(candidate: &Path, dir: &Path) -> bool {
    if dir.as_os_str().is_empty() || candidate.as_os_str().is_empty() {
        return false;
    }
    if paths_refer_to_same_file(candidate, dir) {
        return true;
    }
    let cand_resolved = canonicalize_existing_or_ancestors(candidate);
    let dir_resolved = canonicalize_existing_or_ancestors(dir);
    #[cfg(windows)]
    {
        let mut cand_comps = cand_resolved.components();
        for dir_comp in dir_resolved.components() {
            let Some(cand_comp) = cand_comps.next() else {
                return false;
            };
            if !cand_comp
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&dir_comp.as_os_str().to_string_lossy())
            {
                return false;
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        if cand_resolved.starts_with(&dir_resolved) {
            return true;
        }
        // Also detect hardlinks where `candidate` is hardlinked to an entry directly inside `dir`.
        if dir.is_dir()
            && fs::metadata(candidate).is_ok_and(|m| m.is_file())
            && let Ok(entries) = fs::read_dir(dir)
        {
            for entry in entries.take(512).flatten() {
                if same_os_file_identity(candidate, &entry.path()) {
                    return true;
                }
            }
        }
        false
    }
}

/// Planned output set for source-overwrite (`IO-01`) and compound `--export-profile` collision
/// (`IO-07`) preflight checks across standalone and headless CLIs.
#[derive(Clone, Debug, Default)]
pub struct PlannedExportOutputs {
    pub files: Vec<PathBuf>,
    /// `(directory, stem, extensions, include_plain)` for numbered sequence / multi-page atlas outputs.
    pub numbered_families: Vec<(PathBuf, String, Vec<String>, bool)>,
    pub owned_dirs: Vec<PathBuf>,
}

pub(crate) fn filename_matches_numbered_family(
    name: &std::ffi::OsStr,
    stem: &str,
    extensions: &[String],
    include_plain: bool,
) -> bool {
    let Some(name_str) = name.to_str() else {
        return false;
    };
    let Some((base, ext)) = name_str.rsplit_once('.') else {
        return false;
    };
    if !extensions.iter().any(|c| ext.eq_ignore_ascii_case(c)) {
        return false;
    }
    if include_plain && base.eq_ignore_ascii_case(stem) {
        return true;
    }
    let Some(prefix) = base.get(..stem.len()) else {
        return false;
    };
    let Some(suffix) = base.get(stem.len()..) else {
        return false;
    };
    prefix.eq_ignore_ascii_case(stem)
        && suffix
            .strip_prefix('_')
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

impl PlannedExportOutputs {
    pub fn add_file(&mut self, path: impl Into<PathBuf>) {
        self.files.push(path.into());
    }

    pub fn add_owned_dir(&mut self, dir: impl Into<PathBuf>) {
        self.owned_dirs.push(dir.into());
    }

    pub fn add_numbered_family(
        &mut self,
        directory: impl Into<PathBuf>,
        stem: impl Into<String>,
        extensions: impl IntoIterator<Item = impl Into<String>>,
        include_plain: bool,
    ) {
        self.numbered_families.push((
            directory.into(),
            stem.into(),
            extensions.into_iter().map(Into::into).collect(),
            include_plain,
        ));
    }

    /// Returns the colliding planned path if `candidate` aliases any planned output file/member
    /// or lies inside (or contains) any planned owned output directory.
    #[must_use]
    pub fn find_collision(&self, candidate: &Path) -> Option<PathBuf> {
        for f in &self.files {
            if paths_refer_to_same_file(candidate, f) {
                return Some(f.clone());
            }
        }
        for dir in &self.owned_dirs {
            if path_is_inside_dir(candidate, dir) || path_is_inside_dir(dir, candidate) {
                return Some(dir.clone());
            }
        }
        for (directory, stem, extensions, include_plain) in &self.numbered_families {
            let cand_resolved = canonicalize_existing_or_ancestors(candidate);
            if let (Some(cand_parent), Some(cand_name)) =
                (cand_resolved.parent(), cand_resolved.file_name())
            {
                let dir_resolved = canonicalize_existing_or_ancestors(directory);
                if resolved_paths_equal(cand_parent, &dir_resolved)
                    && filename_matches_numbered_family(cand_name, stem, extensions, *include_plain)
                {
                    return Some(directory.join(cand_name));
                }
            }
            // Also check hardlinks/symlinks to any already-existing member of this numbered family.
            if directory.is_dir()
                && let Ok(entries) = fs::read_dir(directory)
            {
                for entry in entries.flatten() {
                    if filename_matches_numbered_family(
                        &entry.file_name(),
                        stem,
                        extensions,
                        *include_plain,
                    ) && paths_refer_to_same_file(candidate, &entry.path())
                    {
                        return Some(entry.path());
                    }
                }
            }
        }
        if candidate.is_dir() {
            for f in &self.files {
                if path_is_inside_dir(f, candidate) {
                    return Some(f.clone());
                }
            }
            for (directory, _, _, _) in &self.numbered_families {
                if path_is_inside_dir(directory, candidate) {
                    return Some(directory.clone());
                }
            }
        }
        None
    }
}
