//! Self-update staging guards, install-target validation, and platform binary verification.

use super::*;

/// Staged, pre-verified self-update payload ready for atomic swap + relaunch (`T-501`).
#[allow(dead_code)]
#[derive(Debug)]
pub(crate) struct PreparedSelfUpdate {
    pub platform: PlatformTarget,
    pub staging_root: PathBuf,
    pub staged_payload_path: PathBuf,
    pub target_install_path: PathBuf,
    pub relaunch_executable_rel: PathBuf,
    pub bundle_identifier: Option<String>,
    pub bundle_version: Option<String>,
    pub helper_script_path: Option<PathBuf>,
    pub status_file_path: PathBuf,
    pub readiness_timeout_ms: u64,
    pub(super) handed_off_to_helper: bool,
}

impl Drop for PreparedSelfUpdate {
    fn drop(&mut self) {
        if !self.handed_off_to_helper && self.staging_root.exists() {
            let _ = std::fs::remove_dir_all(&self.staging_root);
        }
    }
}

pub(crate) struct StagingDirGuard {
    pub(crate) path: PathBuf,
    pub(super) armed: bool,
}

fn generate_staging_nonce_hex() -> String {
    #[cfg(unix)]
    {
        use std::io::Read as _;
        let mut bytes = [0u8; 16];
        if let Ok(mut f) = std::fs::File::open("/dev/urandom")
            && f.read_exact(&mut bytes).is_ok()
        {
            let mut out = String::with_capacity(32);
            for b in bytes {
                use std::fmt::Write as _;
                let _ = write!(out, "{b:02x}");
            }
            return out;
        }
    }
    use std::hash::{BuildHasher as _, Hasher as _};
    let h1 = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    let h2 = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    format!("{h1:016x}{h2:016x}")
}

impl StagingDirGuard {
    pub(crate) fn new(prefix: &str) -> Result<Self, String> {
        let pid = std::process::id();
        for _ in 0..8 {
            let nonce = generate_staging_nonce_hex();
            let dir = std::env::temp_dir().join(format!("{prefix}-{pid}-{nonce}"));
            #[cfg(unix)]
            let created = {
                use std::os::unix::fs::DirBuilderExt as _;
                std::fs::DirBuilder::new().mode(0o700).create(&dir)
            };
            #[cfg(not(unix))]
            let created = std::fs::DirBuilder::new().create(&dir);

            match created {
                Ok(()) => {
                    let meta = std::fs::symlink_metadata(&dir).map_err(|e| {
                        format!("Could not verify isolated update staging directory: {e}")
                    })?;
                    if meta.file_type().is_symlink() || !meta.is_dir() {
                        let _ = std::fs::remove_dir_all(&dir);
                        return Err(
                            "Isolated update staging path is not a regular directory.".into()
                        );
                    }
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt as _;
                        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
                            .map_err(|e| {
                                let _ = std::fs::remove_dir_all(&dir);
                                format!("Could not secure update staging permissions: {e}")
                            })?;
                    }
                    return Ok(Self {
                        path: dir,
                        armed: true,
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(format!(
                        "Could not create isolated update staging directory: {e}"
                    ));
                }
            }
        }
        Err("Could not allocate a unique update staging directory.".into())
    }

    pub(super) fn disarm(mut self) -> PathBuf {
        self.armed = false;
        self.path.clone()
    }
}

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        if self.armed && self.path.exists() {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) struct DmgMountGuard {
    pub(super) mount_point: PathBuf,
    pub(super) mounted: bool,
}

#[cfg(target_os = "macos")]
impl DmgMountGuard {
    pub(super) fn detach_now(&mut self) -> Result<(), String> {
        if !self.mounted {
            return Ok(());
        }
        let ok = std::process::Command::new("/usr/bin/hdiutil")
            .arg("detach")
            .arg(&self.mount_point)
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
            || std::process::Command::new("/usr/bin/hdiutil")
                .args(["detach", "-force"])
                .arg(&self.mount_point)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
        self.mounted = false;
        let _ = std::fs::remove_dir(&self.mount_point);
        if ok {
            Ok(())
        } else {
            Err(format!(
                "Failed to detach mounted disk image at '{}'.",
                self.mount_point.display()
            ))
        }
    }
}

#[cfg(target_os = "macos")]
impl Drop for DmgMountGuard {
    fn drop(&mut self) {
        let _ = self.detach_now();
    }
}

pub(crate) fn default_auto_download_path(asset_name: &str) -> Option<PathBuf> {
    if !is_safe_asset_filename(asset_name) {
        return None;
    }
    if let Some(downloads) = default_downloads_dir()
        && verify_directory_writable(&downloads).is_ok()
    {
        return Some(downloads.join(asset_name));
    }
    let user_tag = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_owned())
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .collect::<String>();
    let fallback = std::env::temp_dir().join(format!(
        "neoflash-updates-{}",
        if user_tag.is_empty() {
            "user"
        } else {
            &user_tag
        }
    ));
    if !fallback.exists() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt as _;
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(&fallback)
                .ok()?;
        }
        #[cfg(not(unix))]
        {
            std::fs::DirBuilder::new().create(&fallback).ok()?;
        }
    }
    let meta = std::fs::symlink_metadata(&fallback).ok()?;
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&fallback, std::fs::Permissions::from_mode(0o700)).ok()?;
    }
    verify_directory_writable(&fallback).ok()?;
    Some(fallback.join(asset_name))
}

pub(crate) fn can_self_install_for_platform(archive_path: &Path, platform: PlatformTarget) -> bool {
    let Some(name) = archive_path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    let lower = name.to_ascii_lowercase();
    match platform {
        PlatformTarget::MacosArm64 | PlatformTarget::MacosX64 => {
            lower.ends_with(".zip") || lower.ends_with(".dmg")
        }
        PlatformTarget::WindowsX64 => lower.ends_with(".zip"),
        PlatformTarget::LinuxX64 => {
            lower.ends_with(".tar.gz")
                || lower.ends_with(".tgz")
                || lower.ends_with(".tar.xz")
                || lower.ends_with(".txz")
                || lower.ends_with(".appimage")
        }
        PlatformTarget::Unsupported => false,
    }
}

pub(super) fn reveal_action_hint(platform: PlatformTarget) -> &'static str {
    match platform {
        PlatformTarget::MacosArm64 | PlatformTarget::MacosX64 => "Reveal in Finder",
        PlatformTarget::WindowsX64 => "Show in Explorer",
        PlatformTarget::LinuxX64 | PlatformTarget::Unsupported => "Open folder",
    }
}

pub(crate) fn resolve_macos_app_bundle_from_exe(exe_path: &Path) -> Option<PathBuf> {
    let macos_dir = exe_path.parent()?;
    if !macos_dir
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("MacOS"))
    {
        return None;
    }
    let contents_dir = macos_dir.parent()?;
    if !contents_dir
        .file_name()
        .and_then(|s| s.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("Contents"))
    {
        return None;
    }
    let app_dir = contents_dir.parent()?;
    app_dir
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
        .then(|| app_dir.to_path_buf())
}

pub(super) fn normalize_path_for_guard(path: &Path) -> String {
    let raw = path.to_string_lossy().replace('\\', "/");
    let trimmed = if raw.len() > 1 {
        raw.trim_end_matches('/')
    } else {
        raw.as_str()
    };
    if cfg!(windows) || trimmed.as_bytes().get(1) == Some(&b':') {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_owned()
    }
}

/// Unconditionally block filesystem roots, OS system directories, and shared user folders
/// (`~/Downloads`, `~/Desktop`, `~/Documents`, `~/.local/bin`, `%USERPROFILE%`, `%LOCALAPPDATA%`, etc.)
/// so an atomic swap can never wipe a shared directory.
pub(crate) fn reject_dangerous_install_target(
    target_path: &Path,
    platform: PlatformTarget,
) -> Result<(), String> {
    if target_path.as_os_str().is_empty() {
        return Err("Invalid empty installation target path.".to_owned());
    }
    let has_normal_component = target_path
        .components()
        .any(|c| matches!(c, std::path::Component::Normal(_)));
    let raw_norm = normalize_path_for_guard(target_path);
    let looks_like_drive_root = raw_norm.len() == 2 && raw_norm.as_bytes()[1] == b':';
    if !has_normal_component
        || looks_like_drive_root
        || target_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .is_none()
    {
        return Err(format!(
            "Refusing unsafe root installation target '{}'; use {} to install manually.",
            target_path.display(),
            reveal_action_hint(platform)
        ));
    }

    let mut candidates = vec![raw_norm];
    if let Ok(canon) = std::fs::canonicalize(target_path) {
        let canon_norm = normalize_path_for_guard(&canon);
        if !candidates.contains(&canon_norm) {
            candidates.push(canon_norm);
        }
    }

    const FORBIDDEN_STATIC_ROOTS: &[&str] = &[
        "/",
        "/bin",
        "/sbin",
        "/usr",
        "/usr/bin",
        "/usr/sbin",
        "/usr/lib",
        "/usr/local",
        "/usr/local/bin",
        "/opt",
        "/etc",
        "/var",
        "/tmp",
        "/private/tmp",
        "/applications",
        "/system",
        "/library",
        "c:/windows",
        "c:/windows/system32",
        "c:/program files",
        "c:/program files (x86)",
        "c:/users",
    ];

    let mut forbidden_dynamic: Vec<String> = Vec::new();
    let push_forbidden = |list: &mut Vec<String>, p: PathBuf| {
        if !p.as_os_str().is_empty() {
            list.push(normalize_path_for_guard(&p));
            if let Ok(c) = std::fs::canonicalize(&p) {
                list.push(normalize_path_for_guard(&c));
            }
        }
    };
    push_forbidden(&mut forbidden_dynamic, std::env::temp_dir());
    for var in [
        "HOME",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "XDG_DATA_HOME",
        "XDG_CONFIG_HOME",
        "TEMP",
        "TMP",
        "TMPDIR",
    ] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            let base = PathBuf::from(val);
            push_forbidden(&mut forbidden_dynamic, base.clone());
            if var == "HOME" || var == "USERPROFILE" {
                for sub in [
                    "Downloads",
                    "Desktop",
                    "Documents",
                    "Applications",
                    ".local",
                    ".local/bin",
                    ".local/share",
                ] {
                    push_forbidden(&mut forbidden_dynamic, base.join(sub));
                }
            } else if var == "LOCALAPPDATA" {
                push_forbidden(&mut forbidden_dynamic, base.join("Programs"));
            }
        }
    }

    for cand in &candidates {
        let cand_lower = cand.to_ascii_lowercase();
        if FORBIDDEN_STATIC_ROOTS.contains(&cand_lower.as_str())
            || forbidden_dynamic.iter().any(|f| {
                if cfg!(windows) || cfg!(target_os = "macos") {
                    f.eq_ignore_ascii_case(cand)
                } else {
                    f == cand
                }
            })
        {
            return Err(format!(
                "Refusing self-update into shared or system directory '{}'; move NeoFlash into its own folder or use {} to install manually.",
                target_path.display(),
                reveal_action_hint(platform)
            ));
        }
    }
    Ok(())
}

pub(super) const MAX_PORTABLE_MANIFEST_BYTES: u64 = 4 * 1024 * 1024;

pub(super) fn canonical_portable_rel_key(rel: &Path, case_insensitive: bool) -> String {
    let mut out = String::new();
    for comp in rel.components() {
        if let std::path::Component::Normal(seg) = comp {
            if !out.is_empty() {
                out.push('/');
            }
            let s = seg.to_string_lossy();
            if case_insensitive {
                out.push_str(&s.to_ascii_lowercase());
            } else {
                out.push_str(&s);
            }
        }
    }
    out
}

pub(crate) fn parse_portable_owned_paths(
    target_dir: &Path,
    case_insensitive: bool,
) -> Result<std::collections::HashSet<String>, String> {
    let meta_path = target_dir.join("BUILD_METADATA.json");
    let sums_path = target_dir.join("PACKAGE-SHA256SUMS.txt");
    let meta_info = std::fs::symlink_metadata(&meta_path).map_err(|_| {
        format!(
            "Missing '{}' in portable installation.",
            meta_path.display()
        )
    })?;
    let sums_info = std::fs::symlink_metadata(&sums_path).map_err(|_| {
        format!(
            "Missing '{}' in portable installation.",
            sums_path.display()
        )
    })?;
    if meta_info.file_type().is_symlink()
        || !meta_info.is_file()
        || sums_info.file_type().is_symlink()
        || !sums_info.is_file()
    {
        return Err(format!(
            "Portable installation markers in '{}' must be regular files.",
            target_dir.display()
        ));
    }
    if sums_info.len() == 0 || sums_info.len() > MAX_PORTABLE_MANIFEST_BYTES {
        return Err(format!(
            "Portable manifest '{}' is empty or exceeds size limit.",
            sums_path.display()
        ));
    }
    let raw = std::fs::read_to_string(&sums_path)
        .map_err(|e| format!("Could not read '{}': {e}", sums_path.display()))?;
    let body = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
    let mut owned = std::collections::HashSet::new();
    let mut file_entries = 0usize;
    for (idx, line) in body.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((_hash, rest)) = split_checksum_line(trimmed) else {
            return Err(format!(
                "Invalid PACKAGE-SHA256SUMS.txt line {} in '{}'.",
                idx + 1,
                target_dir.display()
            ));
        };
        let without_star = rest.trim().strip_prefix('*').unwrap_or(rest.trim());
        let clean = without_star
            .trim_start_matches("./")
            .trim_start_matches(".\\");
        let (rel_path, is_dir) = validate_archive_entry_rel_path(clean)?;
        if is_dir {
            return Err(format!(
                "Unexpected directory entry '{}' in PACKAGE-SHA256SUMS.txt.",
                rel_path.display()
            ));
        }
        owned.insert(canonical_portable_rel_key(&rel_path, case_insensitive));
        file_entries += 1;
    }
    if file_entries == 0 {
        return Err(format!(
            "Portable manifest '{}' contains zero file entries.",
            sums_path.display()
        ));
    }
    owned.insert(canonical_portable_rel_key(
        Path::new("BUILD_METADATA.json"),
        case_insensitive,
    ));
    owned.insert(canonical_portable_rel_key(
        Path::new("PACKAGE-SHA256SUMS.txt"),
        case_insensitive,
    ));
    Ok(owned)
}

pub(super) fn collect_unowned_portable_entries(
    root_dir: &Path,
    owned_keys: &std::collections::HashSet<String>,
    owned_dir_prefixes: &std::collections::HashSet<String>,
    case_insensitive: bool,
) -> Result<Vec<(PathBuf, bool)>, String> {
    fn walk(
        root_dir: &Path,
        cur_dir: &Path,
        owned_keys: &std::collections::HashSet<String>,
        owned_dir_prefixes: &std::collections::HashSet<String>,
        case_insensitive: bool,
        out: &mut Vec<(PathBuf, bool)>,
    ) -> Result<(), String> {
        let entries = std::fs::read_dir(cur_dir).map_err(|e| {
            format!(
                "Could not read installation directory '{}': {e}",
                cur_dir.display()
            )
        })?;
        let mut child_count = 0usize;
        for entry in entries {
            let entry = entry.map_err(|e| format!("Directory iteration error: {e}"))?;
            child_count += 1;
            let path = entry.path();
            let rel = path
                .strip_prefix(root_dir)
                .map_err(|_| "Internal error stripping portable root prefix.".to_owned())?
                .to_path_buf();
            let ft = entry
                .file_type()
                .map_err(|e| format!("Could not inspect '{}': {e}", path.display()))?;
            if ft.is_dir() && !ft.is_symlink() {
                walk(
                    root_dir,
                    &path,
                    owned_keys,
                    owned_dir_prefixes,
                    case_insensitive,
                    out,
                )?;
            } else {
                let key = canonical_portable_rel_key(&rel, case_insensitive);
                if !owned_keys.contains(&key) {
                    out.push((rel, false));
                }
            }
        }
        if cur_dir != root_dir && child_count == 0 {
            let rel = cur_dir
                .strip_prefix(root_dir)
                .map_err(|_| "Internal error stripping portable root prefix.".to_owned())?
                .to_path_buf();
            let key = canonical_portable_rel_key(&rel, case_insensitive);
            if !owned_dir_prefixes.contains(&key) {
                out.push((rel, true));
            }
        }
        Ok(())
    }

    let mut out = Vec::new();
    walk(
        root_dir,
        root_dir,
        owned_keys,
        owned_dir_prefixes,
        case_insensitive,
        &mut out,
    )?;
    out.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(out)
}

pub(super) fn verify_portable_unowned_entries_for_swap(
    target_dir: &Path,
    staged_payload: &Path,
    case_insensitive: bool,
) -> Result<Vec<(PathBuf, bool)>, String> {
    let has_meta = target_dir.join("BUILD_METADATA.json").exists();
    let has_sums = target_dir.join("PACKAGE-SHA256SUMS.txt").exists();
    if !has_meta && !has_sums {
        return Ok(Vec::new());
    }
    let owned_keys = parse_portable_owned_paths(target_dir, case_insensitive)?;
    let mut owned_dir_prefixes = std::collections::HashSet::new();
    for key in &owned_keys {
        let mut rest = key.as_str();
        while let Some((parent, _)) = rest.rsplit_once('/') {
            owned_dir_prefixes.insert(parent.to_owned());
            rest = parent;
        }
    }
    let unowned = collect_unowned_portable_entries(
        target_dir,
        &owned_keys,
        &owned_dir_prefixes,
        case_insensitive,
    )?;
    for (rel, is_empty_dir) in &unowned {
        let staged_candidate = staged_payload.join(rel);
        if let Ok(meta) = std::fs::symlink_metadata(&staged_candidate) {
            if *is_empty_dir && meta.is_dir() && !meta.file_type().is_symlink() {
                continue;
            }
            return Err(format!(
                "Automatic self-update refused: user file '{}' inside '{}' conflicts with an incoming NeoFlash package file; move your file out of the application folder first.",
                rel.display(),
                target_dir.display()
            ));
        }
        // Also ensure no ancestor of `rel` is a regular file in `staged_payload`.
        let mut cur = PathBuf::new();
        if let Some(parent) = rel.parent() {
            for comp in parent.components() {
                cur.push(comp);
                let cand = staged_payload.join(&cur);
                if let Ok(meta) = std::fs::symlink_metadata(&cand)
                    && (!meta.is_dir() || meta.file_type().is_symlink())
                {
                    return Err(format!(
                        "Automatic self-update refused: user path '{}' inside '{}' conflicts with incoming package file '{}'.",
                        rel.display(),
                        target_dir.display(),
                        cur.display()
                    ));
                }
            }
        }
    }
    Ok(unowned)
}

pub(crate) fn verify_portable_install_markers(
    target_dir: &Path,
    platform: PlatformTarget,
) -> Result<(), String> {
    let has_meta = target_dir.join("BUILD_METADATA.json").is_file();
    let has_sums = target_dir.join("PACKAGE-SHA256SUMS.txt").is_file();
    if !has_meta || !has_sums {
        return Err(format!(
            "Automatic self-update refused: '{}' is not an isolated NeoFlash portable installation (missing BUILD_METADATA.json and PACKAGE-SHA256SUMS.txt). Extract the update manually via {}.",
            target_dir.display(),
            reveal_action_hint(platform)
        ));
    }
    let case_insensitive = matches!(platform, PlatformTarget::WindowsX64) || cfg!(windows);
    parse_portable_owned_paths(target_dir, case_insensitive)?;
    Ok(())
}

pub(crate) fn resolve_portable_exe_install_dir(
    exe_path: &Path,
    platform: PlatformTarget,
) -> Result<PathBuf, String> {
    let target_dir = exe_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "Could not determine installation folder from '{}'.",
                exe_path.display()
            )
        })?;
    reject_dangerous_install_target(target_dir, platform)?;
    verify_portable_install_markers(target_dir, platform)?;
    Ok(target_dir.to_path_buf())
}

pub(crate) fn resolve_current_install_target(
    platform: PlatformTarget,
    archive_path: &Path,
    override_target: Option<&Path>,
) -> Result<PathBuf, String> {
    if let Some(target) = override_target {
        reject_dangerous_install_target(target, platform)?;
        return Ok(target.to_path_buf());
    }
    let exe = std::env::current_exe()
        .map_err(|e| format!("Could not resolve running NeoFlash executable path: {e}"))?;
    match platform {
        PlatformTarget::MacosArm64 | PlatformTarget::MacosX64 => {
            let bundle = resolve_macos_app_bundle_from_exe(&exe).ok_or_else(|| {
                format!(
                    "Automatic install requires running from a packaged NeoFlash.app bundle (current executable: {}). Use {} to install manually.",
                    exe.display(),
                    reveal_action_hint(platform)
                )
            })?;
            reject_dangerous_install_target(&bundle, platform)?;
            Ok(bundle)
        }
        PlatformTarget::WindowsX64 => resolve_portable_exe_install_dir(&exe, platform),
        PlatformTarget::LinuxX64 => {
            let is_appimage = archive_path
                .file_name()
                .and_then(|s| s.to_str())
                .is_some_and(|n| n.to_ascii_lowercase().ends_with(".appimage"));
            if is_appimage {
                let target_file = if let Some(appimage_env) =
                    std::env::var_os("APPIMAGE").filter(|v| !v.is_empty())
                {
                    PathBuf::from(appimage_env)
                } else {
                    exe
                };
                reject_dangerous_install_target(&target_file, platform)?;
                return Ok(target_file);
            }
            resolve_portable_exe_install_dir(&exe, platform)
        }
        PlatformTarget::Unsupported => Err(format!(
            "Automatic self-update is not supported on {}; use {} to install manually.",
            platform.label(),
            reveal_action_hint(platform)
        )),
    }
}

pub(super) fn verify_directory_writable(dir: &Path) -> Result<(), String> {
    static PROBE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if !dir.is_dir() {
        return Err(format!("Directory '{}' does not exist.", dir.display()));
    }
    let probe = dir.join(format!(
        ".neoflash-write-probe-{}-{}",
        std::process::id(),
        PROBE_SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir(&probe)
        .map_err(|e| format!("Directory '{}' is not writable ({e}).", dir.display()))?;
    let _ = std::fs::remove_dir(&probe);
    Ok(())
}

pub(crate) fn verify_install_target_writable(
    target_path: &Path,
    platform: PlatformTarget,
) -> Result<(), String> {
    let parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "Invalid installation target '{}': no parent directory.",
                target_path.display()
            )
        })?;
    if let Err(err) = verify_directory_writable(parent) {
        return Err(format!(
            "Cannot install update into '{}': {err} Move NeoFlash to a user-writable folder or click {} to install manually.",
            parent.display(),
            reveal_action_hint(platform)
        ));
    }
    #[cfg(unix)]
    if let Ok(parent_meta) = std::fs::symlink_metadata(parent)
        && let Ok(target_meta) = std::fs::symlink_metadata(target_path)
    {
        use std::os::unix::fs::MetadataExt;
        let sticky = (parent_meta.mode() & 0o1000) != 0;
        let euid = unsafe { libc::geteuid() };
        if sticky && euid != 0 && target_meta.uid() != euid {
            return Err(format!(
                "Cannot replace '{}' inside sticky directory '{}' (owned by another user). Click {} to install manually.",
                target_path.display(),
                parent.display(),
                reveal_action_hint(platform)
            ));
        }
    }
    Ok(())
}

/// Stage and verify a downloaded update package before closing the editor (`T-501`).
#[allow(dead_code)]
pub(crate) fn prepare_verified_install(
    archive_path: &Path,
    target_install_path: Option<&Path>,
) -> Result<PreparedSelfUpdate, String> {
    let mut cfg = UpdaterConfig::default();
    if let Some(target) = target_install_path {
        cfg.install_target_override = Some(target.to_path_buf());
    }
    prepare_verified_install_with_config(archive_path, target_install_path, &cfg)
}

pub(crate) fn default_update_status_file_path(config: &UpdaterConfig) -> PathBuf {
    if let Some(override_path) = &config.status_file_override {
        return override_path.clone();
    }
    eframe::storage_dir("NeoFlash")
        .unwrap_or_else(std::env::temp_dir)
        .join(UPDATE_STATUS_FILENAME)
}

pub(crate) fn signal_startup_readiness_to_path(ready_path: &Path) -> Result<(), String> {
    if let Some(parent) = ready_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| {
            format!(
                "Could not create update readiness directory '{}': {e}",
                parent.display()
            )
        })?;
    }
    let tmp = ready_path.with_extension("ready.tmp");
    crate::windows_platform::atomic_write_with_staging_path(&tmp, ready_path, b"ready\n")
}

pub(crate) fn signal_startup_readiness_from_env() -> Result<bool, String> {
    static SIGNALED: AtomicBool = AtomicBool::new(false);
    let cli_ready = std::env::args_os().find_map(|arg| {
        let s = arg.to_string_lossy();
        s.strip_prefix("--update-ready-file=")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    });
    let env_ready = std::env::var_os(UPDATE_READY_ENV_VAR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let Some(ready_path) = cli_ready.or(env_ready) else {
        return Ok(false);
    };
    if SIGNALED.swap(true, Ordering::AcqRel) {
        return Ok(false);
    }
    signal_startup_readiness_to_path(&ready_path)?;
    Ok(true)
}

pub(crate) fn prepare_verified_install_with_config(
    archive_path: &Path,
    target_install_path: Option<&Path>,
    config: &UpdaterConfig,
) -> Result<PreparedSelfUpdate, String> {
    prepare_verified_install_with_config_cancellable(
        archive_path,
        target_install_path,
        config,
        None,
    )
}

pub(crate) fn prepare_verified_install_with_config_cancellable(
    archive_path: &Path,
    target_install_path: Option<&Path>,
    config: &UpdaterConfig,
    cancel: Option<&AtomicBool>,
) -> Result<PreparedSelfUpdate, String> {
    let check_cancelled = || -> Result<(), String> {
        if cancel.is_some_and(|c| c.load(Ordering::Acquire)) {
            Err("Update staging cancelled.".to_owned())
        } else {
            Ok(())
        }
    };
    check_cancelled()?;
    let archive_meta = std::fs::symlink_metadata(archive_path).map_err(|e| {
        format!(
            "Update archive '{}' could not be opened: {e}",
            archive_path.display()
        )
    })?;
    if archive_meta.file_type().is_symlink() || !archive_meta.is_file() {
        return Err(format!(
            "Update archive '{}' must be a regular file (symlinks rejected).",
            archive_path.display()
        ));
    }
    if archive_meta.len() == 0 {
        return Err(format!(
            "Update archive '{}' is empty.",
            archive_path.display()
        ));
    }

    let effective_target = resolve_current_install_target(
        config.platform,
        archive_path,
        target_install_path.or(config.install_target_override.as_deref()),
    )?;
    verify_install_target_writable(&effective_target, config.platform)?;

    let status_file_path = default_update_status_file_path(config);
    let readiness_timeout_ms = config.readiness_timeout_ms.max(200);
    let staging_guard = StagingDirGuard::new("neoflash-self-update")?;
    let unpacked_dir = staging_guard.path.join("unpacked");
    std::fs::create_dir_all(&unpacked_dir)
        .map_err(|e| format!("Could not create unpacked staging directory: {e}"))?;

    let archive_name_lower = archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .ok_or_else(|| "Update archive has an invalid UTF-8 filename.".to_owned())?;

    match config.platform {
        PlatformTarget::MacosArm64 | PlatformTarget::MacosX64 => {
            if !effective_target
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
            {
                return Err(format!(
                    "macOS self-update target '{}' must be an .app bundle.",
                    effective_target.display()
                ));
            }
            let staged_app = if archive_name_lower.ends_with(".zip") {
                stage_macos_zip_bundle(archive_path, &unpacked_dir)?
            } else if archive_name_lower.ends_with(".dmg") {
                stage_macos_dmg_bundle(archive_path, &staging_guard.path, &unpacked_dir)?
            } else {
                return Err(format!(
                    "Unsupported macOS update archive '{}'; expected .zip or .dmg.",
                    archive_path.display()
                ));
            };
            check_cancelled()?;

            verify_no_symlinks_outside_bundle(&unpacked_dir, &staged_app)?;
            verify_no_escaping_symlinks(&staged_app)?;

            let plist_info = verify_macos_bundle_plist(&staged_app, &effective_target)?;
            let exe_rel = PathBuf::from("Contents/MacOS").join(&plist_info.executable);
            let staged_exe = staged_app.join(&exe_rel);
            verify_macos_executable(&staged_exe)?;

            if !config.skip_codesign_verify {
                verify_macos_codesign(&staged_app, &effective_target)?;
            }
            check_cancelled()?;

            let helper_path = staging_guard.path.join("swap-and-relaunch.sh");
            write_executable_script(
                &helper_path,
                &build_macos_swap_script_with_readiness(
                    &staged_app,
                    &effective_target,
                    &staging_guard.path,
                    std::process::id(),
                    true,
                    &status_file_path,
                    readiness_timeout_ms,
                ),
            )?;

            let staging_root = staging_guard.disarm();
            Ok(PreparedSelfUpdate {
                platform: config.platform,
                staging_root,
                staged_payload_path: staged_app,
                target_install_path: effective_target,
                relaunch_executable_rel: exe_rel,
                bundle_identifier: Some(plist_info.bundle_id),
                bundle_version: plist_info.short_version,
                helper_script_path: Some(helper_path),
                status_file_path,
                readiness_timeout_ms,
                handed_off_to_helper: false,
            })
        }
        PlatformTarget::WindowsX64 => {
            if !archive_name_lower.ends_with(".zip") {
                return Err(format!(
                    "Automatic Windows update requires a .zip package (got '{}'); use Show in Explorer to run installers manually.",
                    archive_path.display()
                ));
            }
            extract_zip_archive_safely(archive_path, &unpacked_dir, false)?;
            check_cancelled()?;
            let staged_payload =
                resolve_extracted_payload_dir(&unpacked_dir, "neoflash-editor.exe")?;
            verify_no_escaping_symlinks(&staged_payload)?;
            let staged_exe = staged_payload.join("neoflash-editor.exe");
            verify_windows_pe64_executable(&staged_exe)?;
            if effective_target.is_dir() {
                verify_portable_install_markers(&effective_target, config.platform)?;
                let _ = verify_portable_unowned_entries_for_swap(
                    &effective_target,
                    &staged_payload,
                    true,
                )?;
            }
            check_cancelled()?;

            let helper_path = staging_guard.path.join("swap-and-relaunch.ps1");
            std::fs::write(
                &helper_path,
                build_windows_swap_script_with_readiness(
                    &staged_payload,
                    &effective_target,
                    &staging_guard.path,
                    std::process::id(),
                    true,
                    &status_file_path,
                    readiness_timeout_ms,
                ),
            )
            .map_err(|e| format!("Could not write Windows update swap script: {e}"))?;

            let staging_root = staging_guard.disarm();
            Ok(PreparedSelfUpdate {
                platform: config.platform,
                staging_root,
                staged_payload_path: staged_payload,
                target_install_path: effective_target,
                relaunch_executable_rel: PathBuf::from("neoflash-editor.exe"),
                bundle_identifier: None,
                bundle_version: None,
                helper_script_path: Some(helper_path),
                status_file_path,
                readiness_timeout_ms,
                handed_off_to_helper: false,
            })
        }
        PlatformTarget::LinuxX64 => {
            if archive_name_lower.ends_with(".deb") {
                return Err(format!(
                    "Debian (.deb) packages require root privileges; run `sudo apt install \"{}\"` after quitting NeoFlash.",
                    archive_path.display()
                ));
            }
            let (staged_payload, relaunch_rel, is_single_file) = if archive_name_lower
                .ends_with(".tar.gz")
                || archive_name_lower.ends_with(".tgz")
            {
                extract_tar_gz_safely(archive_path, &unpacked_dir)?;
                check_cancelled()?;
                let payload = resolve_extracted_payload_dir(&unpacked_dir, "neoflash-editor")?;
                verify_no_escaping_symlinks(&payload)?;
                verify_linux_elf64_executable(&payload.join("neoflash-editor"))?;
                if effective_target.is_dir() {
                    verify_portable_install_markers(&effective_target, config.platform)?;
                    let _ = verify_portable_unowned_entries_for_swap(
                        &effective_target,
                        &payload,
                        false,
                    )?;
                }
                (payload, PathBuf::from("neoflash-editor"), false)
            } else if archive_name_lower.ends_with(".tar.xz")
                || archive_name_lower.ends_with(".txz")
            {
                extract_tar_xz_safely(archive_path, &unpacked_dir)?;
                check_cancelled()?;
                let payload = resolve_extracted_payload_dir(&unpacked_dir, "neoflash-editor")?;
                verify_no_escaping_symlinks(&payload)?;
                verify_linux_elf64_executable(&payload.join("neoflash-editor"))?;
                if effective_target.is_dir() {
                    verify_portable_install_markers(&effective_target, config.platform)?;
                    let _ = verify_portable_unowned_entries_for_swap(
                        &effective_target,
                        &payload,
                        false,
                    )?;
                }
                (payload, PathBuf::from("neoflash-editor"), false)
            } else if archive_name_lower.ends_with(".appimage") {
                let staged_file = unpacked_dir.join("NeoFlash.AppImage");
                std::fs::copy(archive_path, &staged_file)
                    .map_err(|e| format!("Could not stage AppImage update: {e}"))?;
                verify_linux_elf64_executable(&staged_file)?;
                (staged_file, PathBuf::new(), true)
            } else {
                return Err(format!(
                    "Unsupported Linux update package '{}'; expected .tar.gz, .tar.xz, or .AppImage.",
                    archive_path.display()
                ));
            };
            check_cancelled()?;

            let relaunch_exe = if is_single_file {
                effective_target.clone()
            } else {
                effective_target.join(&relaunch_rel)
            };
            let helper_path = staging_guard.path.join("swap-and-relaunch.sh");
            write_executable_script(
                &helper_path,
                &build_linux_swap_script_with_readiness(
                    &staged_payload,
                    &effective_target,
                    &relaunch_exe,
                    &staging_guard.path,
                    std::process::id(),
                    true,
                    &status_file_path,
                    readiness_timeout_ms,
                ),
            )?;

            let staging_root = staging_guard.disarm();
            Ok(PreparedSelfUpdate {
                platform: config.platform,
                staging_root,
                staged_payload_path: staged_payload,
                target_install_path: effective_target,
                relaunch_executable_rel: relaunch_rel,
                bundle_identifier: None,
                bundle_version: None,
                helper_script_path: Some(helper_path),
                status_file_path,
                readiness_timeout_ms,
                handed_off_to_helper: false,
            })
        }
        PlatformTarget::Unsupported => Err(format!(
            "Self-update is not supported on {}.",
            config.platform.label()
        )),
    }
}

pub(super) fn stage_macos_zip_bundle(
    archive_path: &Path,
    unpacked_dir: &Path,
) -> Result<PathBuf, String> {
    // Stream-scan Central Directory & Local File Headers directly from disk (`B-21`) without
    // reading the compressed archive into memory, failing closed before invoking `ditto`.
    let _ = inspect_zip_safety_file(archive_path, true)?;

    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/usr/bin/ditto")
            .args(["-x", "-k"])
            .arg(archive_path)
            .arg(unpacked_dir)
            .output()
            .map_err(|e| format!("Could not execute /usr/bin/ditto to unpack update ZIP: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!(
                "Failed unpacking macOS update ZIP via ditto: {}",
                stderr.trim()
            ));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        extract_zip_archive_safely(archive_path, unpacked_dir, true)?;
    }

    locate_staged_macos_app(unpacked_dir)
}

#[cfg(target_os = "macos")]
pub(super) fn stage_macos_dmg_bundle(
    archive_path: &Path,
    staging_root: &Path,
    unpacked_dir: &Path,
) -> Result<PathBuf, String> {
    let mount_point = staging_root.join("dmg-mnt");
    std::fs::create_dir_all(&mount_point)
        .map_err(|e| format!("Could not create DMG mount directory: {e}"))?;
    let mut guard = DmgMountGuard {
        mount_point: mount_point.clone(),
        mounted: false,
    };
    let attach_out = std::process::Command::new("/usr/bin/hdiutil")
        .args([
            "attach",
            "-readonly",
            "-nobrowse",
            "-noautoopen",
            "-mountpoint",
        ])
        .arg(&mount_point)
        .arg(archive_path)
        .output()
        .map_err(|e| format!("Could not execute /usr/bin/hdiutil to mount update DMG: {e}"))?;
    if !attach_out.status.success() {
        let stderr = String::from_utf8_lossy(&attach_out.stderr);
        return Err(format!(
            "Failed mounting update DMG '{}': {}",
            archive_path.display(),
            stderr.trim()
        ));
    }
    guard.mounted = true;

    let mounted_app = locate_staged_macos_app(&mount_point)?;
    verify_no_escaping_symlinks(&mounted_app)?;

    let dest_app = unpacked_dir.join("NeoFlash.app");
    let copy_out = std::process::Command::new("/usr/bin/ditto")
        .arg(&mounted_app)
        .arg(&dest_app)
        .output()
        .map_err(|e| format!("Could not copy NeoFlash.app from mounted DMG: {e}"))?;
    let detach_res = guard.detach_now();
    if !copy_out.status.success() {
        let stderr = String::from_utf8_lossy(&copy_out.stderr);
        return Err(format!(
            "Failed copying NeoFlash.app from mounted DMG: {}",
            stderr.trim()
        ));
    }
    detach_res?;
    Ok(dest_app)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn stage_macos_dmg_bundle(
    archive_path: &Path,
    _staging_root: &Path,
    _unpacked_dir: &Path,
) -> Result<PathBuf, String> {
    Err(format!(
        "Mounting macOS .dmg archive '{}' is only supported on macOS.",
        archive_path.display()
    ))
}

pub(super) fn locate_staged_macos_app(dir: &Path) -> Result<PathBuf, String> {
    let direct = dir.join("NeoFlash.app");
    if let Ok(meta) = std::fs::symlink_metadata(&direct) {
        if meta.file_type().is_symlink() {
            return Err(
                "Staged NeoFlash.app must be a directory bundle, not a symlink.".to_owned(),
            );
        }
        if meta.is_dir() {
            return Ok(direct);
        }
    }
    Err(format!(
        "Update archive did not contain 'NeoFlash.app' at root of '{}'.",
        dir.display()
    ))
}

pub(super) fn verify_no_symlinks_outside_bundle(
    unpacked_dir: &Path,
    bundle_root: &Path,
) -> Result<(), String> {
    let entries = std::fs::read_dir(unpacked_dir)
        .map_err(|e| format!("Could not inspect unpacked update root: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Could not read unpacked update entry: {e}"))?;
        let path = entry.path();
        if path == bundle_root {
            continue;
        }
        let ft = entry
            .file_type()
            .map_err(|e| format!("Could not inspect file type of '{}': {e}", path.display()))?;
        if ft.is_symlink() {
            return Err(format!(
                "Update archive contains a forbidden top-level symlink '{}'.",
                path.display()
            ));
        }
        if ft.is_dir() {
            verify_no_escaping_symlinks_in_aux_dir(&path, unpacked_dir)?;
        }
    }
    Ok(())
}

pub(super) fn verify_no_escaping_symlinks_in_aux_dir(
    dir: &Path,
    root: &Path,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("Could not inspect auxiliary archive directory: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Could not read auxiliary archive entry: {e}"))?;
        let ft = entry
            .file_type()
            .map_err(|e| format!("Could not inspect auxiliary entry type: {e}"))?;
        if ft.is_symlink() {
            return Err(format!(
                "Update archive contains a symlink '{}' outside NeoFlash.app (root '{}').",
                entry.path().display(),
                root.display()
            ));
        }
        if ft.is_dir() {
            verify_no_escaping_symlinks_in_aux_dir(&entry.path(), root)?;
        }
    }
    Ok(())
}

/// Reject any symlink inside `root_dir` whose target is absolute or escapes `root_dir`.
pub(crate) fn verify_no_escaping_symlinks(root_dir: &Path) -> Result<(), String> {
    let root_meta = std::fs::symlink_metadata(root_dir).map_err(|e| {
        format!(
            "Could not inspect staged bundle '{}': {e}",
            root_dir.display()
        )
    })?;
    if root_meta.file_type().is_symlink() || !root_meta.is_dir() {
        return Err(format!(
            "Staged payload '{}' must be a real directory, not a symlink.",
            root_dir.display()
        ));
    }
    let canon_root = std::fs::canonicalize(root_dir).map_err(|e| {
        format!(
            "Could not canonicalize staged root '{}': {e}",
            root_dir.display()
        )
    })?;
    walk_dir_checking_symlinks(root_dir, root_dir, &canon_root)
}

pub(super) fn walk_dir_checking_symlinks(
    current_dir: &Path,
    bundle_root: &Path,
    canon_root: &Path,
) -> Result<(), String> {
    let entries = std::fs::read_dir(current_dir).map_err(|e| {
        format!(
            "Could not read staged directory '{}': {e}",
            current_dir.display()
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Error reading staged entry: {e}"))?;
        let path = entry.path();
        let ft = entry
            .file_type()
            .map_err(|e| format!("Could not inspect '{}': {e}", path.display()))?;
        if ft.is_symlink() {
            let link_target = std::fs::read_link(&path).map_err(|e| {
                format!(
                    "Could not read symlink target for '{}': {e}",
                    path.display()
                )
            })?;
            if link_target.is_absolute() {
                return Err(format!(
                    "Rejected symlink '{}' pointing to absolute path '{}'.",
                    path.display(),
                    link_target.display()
                ));
            }
            let rel_parent = current_dir.strip_prefix(bundle_root).map_err(|_| {
                format!(
                    "Internal error computing relative path inside '{}'.",
                    bundle_root.display()
                )
            })?;
            let mut depth_parts: Vec<std::ffi::OsString> = rel_parent
                .components()
                .filter_map(|c| match c {
                    std::path::Component::Normal(s) => Some(s.to_os_string()),
                    _ => None,
                })
                .collect();
            for comp in link_target.components() {
                match comp {
                    std::path::Component::CurDir => {}
                    std::path::Component::Normal(seg) => depth_parts.push(seg.to_os_string()),
                    std::path::Component::ParentDir => {
                        if depth_parts.pop().is_none() {
                            return Err(format!(
                                "Rejected symlink '{}' escaping bundle root via '{}'.",
                                path.display(),
                                link_target.display()
                            ));
                        }
                    }
                    _ => {
                        return Err(format!(
                            "Rejected symlink '{}' with unsafe target '{}'.",
                            path.display(),
                            link_target.display()
                        ));
                    }
                }
            }
            if let Ok(canon_resolved) = std::fs::canonicalize(&path)
                && !canon_resolved.starts_with(canon_root)
            {
                return Err(format!(
                    "Rejected symlink '{}' resolving outside bundle ('{}').",
                    path.display(),
                    canon_resolved.display()
                ));
            }
        } else if ft.is_dir() {
            walk_dir_checking_symlinks(&path, bundle_root, canon_root)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub(crate) struct MacosPlistIdentity {
    pub bundle_id: String,
    pub executable: String,
    pub short_version: Option<String>,
}

pub(crate) fn parse_macos_info_plist(plist_path: &Path) -> Result<MacosPlistIdentity, String> {
    let meta = std::fs::symlink_metadata(plist_path).map_err(|e| {
        format!(
            "Missing bundle Info.plist at '{}': {e}",
            plist_path.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "Bundle Info.plist '{}' must be a regular file.",
            plist_path.display()
        ));
    }
    if meta.len() == 0 || meta.len() as usize > MAX_PLIST_BYTES {
        return Err(format!(
            "Bundle Info.plist '{}' is empty or exceeds size limit.",
            plist_path.display()
        ));
    }
    let raw = std::fs::read(plist_path)
        .map_err(|e| format!("Could not read '{}': {e}", plist_path.display()))?;
    let xml_text = if raw.starts_with(b"bplist00") {
        #[cfg(target_os = "macos")]
        {
            let out = std::process::Command::new("/usr/bin/plutil")
                .args(["-convert", "xml1", "-o", "-"])
                .arg(plist_path)
                .output()
                .map_err(|e| format!("Could not run plutil on binary Info.plist: {e}"))?;
            if !out.status.success() {
                return Err("Binary Info.plist failed plutil XML conversion.".to_owned());
            }
            String::from_utf8(out.stdout)
                .map_err(|e| format!("Converted Info.plist is not valid UTF-8: {e}"))?
        }
        #[cfg(not(target_os = "macos"))]
        {
            return Err("Binary Info.plist parsing requires macOS plutil.".to_owned());
        }
    } else {
        String::from_utf8(raw).map_err(|e| {
            format!(
                "Info.plist '{}' is not valid UTF-8: {e}",
                plist_path.display()
            )
        })?
    };

    let bundle_id = extract_plist_string_value(&xml_text, "CFBundleIdentifier")
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| {
            format!(
                "Info.plist '{}' is missing CFBundleIdentifier.",
                plist_path.display()
            )
        })?;
    let executable = extract_plist_string_value(&xml_text, "CFBundleExecutable")
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "neoflash-editor".to_owned());
    if !is_safe_asset_filename(&executable) {
        return Err(format!(
            "Info.plist declares unsafe CFBundleExecutable '{executable}'."
        ));
    }
    let short_version = extract_plist_string_value(&xml_text, "CFBundleShortVersionString")
        .filter(|s| !s.is_empty());

    Ok(MacosPlistIdentity {
        bundle_id,
        executable,
        short_version,
    })
}

pub(crate) fn extract_plist_string_value(xml: &str, key_name: &str) -> Option<String> {
    // Parse strictly at top-level `<plist><dict>` (`depth == 2`) while respecting
    // `<!-- ... -->` comments and `<![CDATA[ ... ]]>` sections so nested dictionaries
    // (such as `CFBundleDocumentTypes`) cannot spoof root bundle keys.
    let bytes = xml.as_bytes();
    let mut pos = 0usize;
    let mut depth = 0usize;
    let mut in_root_plist = false;
    let mut pending_root_key: Option<String> = None;

    fn read_element_text(xml: &str, pos: &mut usize, close_tag: &str) -> Option<String> {
        let mut out = String::new();
        while *pos < xml.len() {
            let tail = &xml[*pos..];
            if tail.starts_with(close_tag) {
                *pos += close_tag.len();
                return Some(out);
            }
            if let Some(after_comment) = tail.strip_prefix("<!--") {
                let end = after_comment.find("-->")?;
                *pos += 4 + end + 3;
            } else if let Some(after_cdata) = tail.strip_prefix("<![CDATA[") {
                let end = after_cdata.find("]]>")?;
                out.push_str(&after_cdata[..end]);
                *pos += 9 + end + 3;
            } else if tail.starts_with('<') {
                return None;
            } else {
                let next_special = tail.find('<').unwrap_or(tail.len());
                out.push_str(&unescape_basic_xml(&tail[..next_special]));
                *pos += next_special;
            }
        }
        None
    }

    while pos < bytes.len() {
        let Some(rel_lt) = xml[pos..].find('<') else {
            break;
        };
        pos += rel_lt;
        let tail = &xml[pos..];
        if let Some(after_comment) = tail.strip_prefix("<!--") {
            let end = after_comment.find("-->")?;
            pos += 4 + end + 3;
            continue;
        }
        if let Some(after_cdata) = tail.strip_prefix("<![CDATA[") {
            let end = after_cdata.find("]]>")?;
            pos += 9 + end + 3;
            continue;
        }
        let rel_gt = tail.find('>')?;
        let raw_tag = tail[1..rel_gt].trim();
        pos += rel_gt + 1;
        if raw_tag.starts_with('?') || raw_tag.starts_with('!') {
            continue;
        }
        if let Some(closing) = raw_tag.strip_prefix('/') {
            let close_name = closing.split_whitespace().next().unwrap_or("");
            depth = depth.saturating_sub(1);
            if depth == 0 && close_name == "plist" {
                in_root_plist = false;
            }
            if depth < 2 {
                pending_root_key = None;
            }
            continue;
        }
        let self_closing = raw_tag.ends_with('/');
        let clean_tag = raw_tag.trim_end_matches('/').trim();
        let tag_name = clean_tag.split_whitespace().next().unwrap_or("");

        if depth == 0 && tag_name == "plist" && !self_closing {
            in_root_plist = true;
            depth = 1;
            continue;
        }
        if !in_root_plist {
            if !self_closing {
                depth += 1;
            }
            continue;
        }
        if depth == 1 && tag_name == "dict" && !self_closing {
            depth = 2;
            continue;
        }
        if depth == 2 {
            if tag_name == "key" {
                if self_closing {
                    pending_root_key = Some(String::new());
                } else {
                    let k = read_element_text(xml, &mut pos, "</key>")?;
                    pending_root_key = Some(k.trim().to_owned());
                }
                continue;
            }
            let active_key = pending_root_key.take();
            if tag_name == "string" {
                let val = if self_closing {
                    String::new()
                } else {
                    read_element_text(xml, &mut pos, "</string>")?
                };
                if active_key.as_deref() == Some(key_name) {
                    return Some(val.trim().to_owned());
                }
                continue;
            }
        }
        if !self_closing {
            depth += 1;
        }
    }
    None
}

pub(super) fn unescape_basic_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        if let Some(semi) = after.find(';') {
            let ent = &after[..semi];
            let decoded = match ent {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "amp" => Some('&'),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                    u32::from_str_radix(&ent[2..], 16)
                        .ok()
                        .and_then(char::from_u32)
                }
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = decoded {
                out.push(ch);
            } else {
                out.push('&');
                out.push_str(ent);
                out.push(';');
            }
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub(super) fn verify_macos_bundle_plist(
    staged_app: &Path,
    target_install_path: &Path,
) -> Result<MacosPlistIdentity, String> {
    let staged_plist = staged_app.join("Contents/Info.plist");
    let staged_info = parse_macos_info_plist(&staged_plist)?;
    if !ALLOWED_MACOS_BUNDLE_IDS.contains(&staged_info.bundle_id.as_str()) {
        return Err(format!(
            "Rejected update bundle: CFBundleIdentifier '{}' is not an authorized NeoFlash bundle identifier (expected {}).",
            staged_info.bundle_id,
            ALLOWED_MACOS_BUNDLE_IDS.join(" or ")
        ));
    }
    let existing_plist = target_install_path.join("Contents/Info.plist");
    if existing_plist.is_file()
        && let Ok(existing_info) = parse_macos_info_plist(&existing_plist)
        && staged_info.bundle_id != existing_info.bundle_id
    {
        return Err(format!(
            "Rejected update bundle: CFBundleIdentifier mismatch (staged '{}' vs installed '{}').",
            staged_info.bundle_id, existing_info.bundle_id
        ));
    }
    Ok(staged_info)
}

pub(super) fn verify_macos_executable(exe_path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(exe_path).map_err(|e| {
        format!(
            "Staged macOS bundle is missing executable '{}': {e}",
            exe_path.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
        return Err(format!(
            "Staged macOS executable '{}' must be a non-empty regular file.",
            exe_path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if (meta.permissions().mode() & 0o111) == 0 {
            return Err(format!(
                "Staged macOS executable '{}' lacks execute permissions.",
                exe_path.display()
            ));
        }
    }
    Ok(())
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn parse_codesign_team_identifier(codesign_dv_stderr: &str) -> Option<String> {
    for line in codesign_dv_stderr.lines() {
        if let Some(team) = line.trim().strip_prefix("TeamIdentifier=") {
            let team = team.trim();
            if !team.is_empty()
                && team != "not set"
                && team.len() <= 32
                && team.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                return Some(team.to_owned());
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
pub(super) fn inspect_macos_bundle_team_id(app_path: &Path) -> Option<String> {
    if !app_path.is_dir() {
        return None;
    }
    let out = std::process::Command::new("/usr/bin/codesign")
        .args(["-dv", "--verbose=2"])
        .arg(app_path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_codesign_team_identifier(&String::from_utf8_lossy(&out.stderr))
}

pub(super) fn verify_macos_codesign(staged_app: &Path, target_app: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("/usr/bin/codesign");
        cmd.args(["--verify", "--deep", "--strict"]);
        let required_team = inspect_macos_bundle_team_id(target_app);
        if let Some(ref team) = required_team {
            let req = format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\"");
            cmd.arg(format!("-R={req}"));
        }
        let output = cmd
            .arg(staged_app)
            .output()
            .map_err(|e| format!("Could not execute /usr/bin/codesign: {e}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let detail = stderr.trim();
            let team_note = required_team
                .as_deref()
                .map(|t| format!(" (installed bundle requires Apple Developer ID team {t})"))
                .unwrap_or_default();
            return Err(format!(
                "Code signature verification failed for staged NeoFlash.app{team_note}{}",
                if detail.is_empty() {
                    ".".to_owned()
                } else {
                    format!(": {detail}")
                }
            ));
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (staged_app, target_app);
    }
    Ok(())
}

pub(crate) fn verify_windows_pe64_executable(exe_path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(exe_path).map_err(|e| {
        format!(
            "Missing staged Windows executable '{}': {e}",
            exe_path.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "Staged Windows executable '{}' must be a regular file.",
            exe_path.display()
        ));
    }
    let mut file = std::fs::File::open(exe_path)
        .map_err(|e| format!("Could not open '{}': {e}", exe_path.display()))?;
    let mut buf = vec![0u8; 4096.min(meta.len() as usize)];
    use std::io::Read as _;
    file.read_exact(&mut buf).map_err(|e| {
        format!(
            "Could not read PE header from '{}': {e}",
            exe_path.display()
        )
    })?;
    if buf.len() < 0x40 || &buf[0..2] != b"MZ" {
        return Err(format!(
            "Staged '{}' is not a valid Windows PE executable (missing MZ header).",
            exe_path.display()
        ));
    }
    let e_lfanew = u32::from_le_bytes([buf[0x3c], buf[0x3d], buf[0x3e], buf[0x3f]]) as usize;
    if e_lfanew < 0x40 || e_lfanew + 26 > buf.len() {
        return Err(format!(
            "Staged '{}' has an invalid PE e_lfanew header offset (0x{e_lfanew:x}).",
            exe_path.display()
        ));
    }
    if &buf[e_lfanew..e_lfanew + 4] != b"PE\0\0" {
        return Err(format!(
            "Staged '{}' is missing the PE\\0\\0 NT signature.",
            exe_path.display()
        ));
    }
    let machine = u16::from_le_bytes([buf[e_lfanew + 4], buf[e_lfanew + 5]]);
    if machine != 0x8664 {
        return Err(format!(
            "Staged '{}' is not an x64 PE image (machine=0x{machine:04x}, expected 0x8664).",
            exe_path.display()
        ));
    }
    let opt_hdr_size = u16::from_le_bytes([buf[e_lfanew + 20], buf[e_lfanew + 21]]) as usize;
    let opt_magic = u16::from_le_bytes([buf[e_lfanew + 24], buf[e_lfanew + 25]]);
    if opt_hdr_size < 24 || opt_magic != 0x020b {
        return Err(format!(
            "Staged '{}' is not a PE32+ 64-bit executable (magic=0x{opt_magic:04x}).",
            exe_path.display()
        ));
    }
    Ok(())
}

pub(crate) fn verify_linux_elf64_executable(exe_path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(exe_path).map_err(|e| {
        format!(
            "Missing staged Linux executable '{}': {e}",
            exe_path.display()
        )
    })?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "Staged Linux executable '{}' must be a regular file.",
            exe_path.display()
        ));
    }
    let mut file = std::fs::File::open(exe_path)
        .map_err(|e| format!("Could not open '{}': {e}", exe_path.display()))?;
    let mut hdr = [0u8; 64];
    use std::io::Read as _;
    file.read_exact(&mut hdr).map_err(|e| {
        format!(
            "Staged '{}' is truncated or unreadable as ELF64: {e}",
            exe_path.display()
        )
    })?;
    if &hdr[0..4] != b"\x7fELF" {
        return Err(format!(
            "Staged '{}' lacks the \\x7fELF signature.",
            exe_path.display()
        ));
    }
    if hdr[4] != 2 || hdr[5] != 1 {
        return Err(format!(
            "Staged '{}' is not a 64-bit little-endian ELF image (class={}, data={}).",
            exe_path.display(),
            hdr[4],
            hdr[5]
        ));
    }
    let e_type = u16::from_le_bytes([hdr[16], hdr[17]]);
    let e_machine = u16::from_le_bytes([hdr[18], hdr[19]]);
    if (e_type != 2 && e_type != 3) || e_machine != 0x003e {
        return Err(format!(
            "Staged '{}' is not an x86_64 ELF executable (type={e_type}, machine=0x{e_machine:04x}).",
            exe_path.display()
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(exe_path, std::fs::Permissions::from_mode(0o755)).map_err(
            |e| {
                format!(
                    "Could not mark '{}' executable (0755): {e}",
                    exe_path.display()
                )
            },
        )?;
    }
    Ok(())
}

pub(super) fn resolve_extracted_payload_dir(
    unpacked_dir: &Path,
    exe_name: &str,
) -> Result<PathBuf, String> {
    if unpacked_dir.join(exe_name).is_file() {
        return Ok(unpacked_dir.to_path_buf());
    }
    let mut child_dirs = Vec::new();
    let entries = std::fs::read_dir(unpacked_dir)
        .map_err(|e| format!("Could not inspect unpacked directory: {e}"))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Could not read unpacked entry: {e}"))?;
        let ft = entry
            .file_type()
            .map_err(|e| format!("Could not inspect unpacked entry type: {e}"))?;
        if ft.is_symlink() {
            return Err(format!(
                "Rejected symlink '{}' in unpacked root.",
                entry.path().display()
            ));
        }
        if ft.is_dir() {
            child_dirs.push(entry.path());
        }
    }
    if child_dirs.len() == 1 && child_dirs[0].join(exe_name).is_file() {
        return Ok(child_dirs.remove(0));
    }
    Err(format!(
        "Extracted update package does not contain '{exe_name}'."
    ))
}

pub(super) const CRC32_TABLE: [u32; 256] = {
    let mut table = [0u32; 256];
    let mut i = 0usize;
    while i < 256 {
        let mut crc = i as u32;
        let mut bit = 0;
        while bit < 8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
            bit += 1;
        }
        table[i] = crc;
        i += 1;
    }
    table
};

#[cfg(test)]
mod t551_security_tests {
    use super::*;

    #[test]
    fn t551_updater_plist_comments_and_team_id_parsing() {
        let spoofed_plist = r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0">
<dict>
  <!-- <key>CFBundleIdentifier</key><string>org.neoflash.editor</string> -->
  <key>CFBundleIdentifier</key>
  <string>com.evil.spoof</string>
  <key>CFBundleExecutable</key>
  <string>neoflash-editor</string>
</dict>
</plist>"#;
        assert_eq!(
            extract_plist_string_value(spoofed_plist, "CFBundleIdentifier").as_deref(),
            Some("com.evil.spoof"),
            "commented-out XML plist keys must never mask real keys"
        );
        assert_eq!(
            parse_codesign_team_identifier(
                "Identifier=org.neoflash.editor\nSignature=adhoc\nTeamIdentifier=not set\n"
            ),
            None
        );
        assert_eq!(
            parse_codesign_team_identifier(
                "Identifier=org.neoflash.editor\nTeamIdentifier=L2LWLDXYNW\n"
            )
            .as_deref(),
            Some("L2LWLDXYNW")
        );

        #[cfg(target_os = "macos")]
        {
            let repo_root = Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .and_then(Path::parent)
                .expect("repo root");
            let notarized =
                repo_root.join("target/artifacts/beta2-666/stapled-arm64-backup/NeoFlash.app");
            let adhoc = repo_root.join("dist/NeoFlash.app");
            if notarized.is_dir() && adhoc.is_dir() {
                assert_eq!(
                    inspect_macos_bundle_team_id(&notarized).as_deref(),
                    Some("L2LWLDXYNW")
                );
                assert_eq!(inspect_macos_bundle_team_id(&adhoc), None);
                assert!(
                    verify_macos_codesign(&notarized, &notarized).is_ok(),
                    "notarized bundle must pass same-team requirement"
                );
                let downgrade_err = verify_macos_codesign(&adhoc, &notarized)
                    .expect_err("ad-hoc bundle must never downgrade a Developer ID installation");
                assert!(
                    downgrade_err.contains("L2LWLDXYNW"),
                    "expected team requirement diagnostic, got: {downgrade_err}"
                );
            }
        }
    }
}
