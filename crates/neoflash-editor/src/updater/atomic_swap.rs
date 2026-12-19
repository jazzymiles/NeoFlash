//! Atomic bundle swap, rollback path reservation, and platform relaunch script builders.

use super::*;

pub(crate) fn rollback_path_for_target(
    target_path: &Path,
    pid_tag: u32,
) -> Result<PathBuf, String> {
    let parent = target_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            format!(
                "Target '{}' has no parent directory.",
                target_path.display()
            )
        })?;
    let file_name = target_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("Target '{}' has invalid filename.", target_path.display()))?;
    Ok(parent.join(format!("{file_name}.rollback-{pid_tag}")))
}

pub(super) fn remove_path_any(path: &Path) -> std::io::Result<()> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    if meta.is_dir() && !meta.file_type().is_symlink() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

pub(super) fn copy_payload_same_fs(src: &Path, dst: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(src)
        .map_err(|e| format!("Staged payload '{}' missing: {e}", src.display()))?;
    if meta.file_type().is_symlink() {
        return Err(format!(
            "Refusing to copy symlink root '{}'.",
            src.display()
        ));
    }
    if meta.is_file() {
        std::fs::copy(src, dst)
            .map_err(|e| format!("Failed copying staged binary to '{}': {e}", dst.display()))?;
        #[cfg(unix)]
        {
            let _ = std::fs::set_permissions(dst, meta.permissions());
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        let out = std::process::Command::new("/usr/bin/ditto")
            .arg(src)
            .arg(dst)
            .output()
            .map_err(|e| format!("Could not execute ditto for cross-volume staging: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "ditto failed copying staged bundle: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        copy_dir_recursive_no_escape(src, dst)
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn copy_dir_recursive_no_escape(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst)
        .map_err(|e| format!("Could not create '{}': {e}", dst.display()))?;
    let entries =
        std::fs::read_dir(src).map_err(|e| format!("Could not read '{}': {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Directory iteration error: {e}"))?;
        let s_path = entry.path();
        let d_path = dst.join(entry.file_name());
        let ft = entry
            .file_type()
            .map_err(|e| format!("File type error on '{}': {e}", s_path.display()))?;
        if ft.is_symlink() {
            return Err(format!(
                "Refusing unexpected symlink '{}' during swap.",
                s_path.display()
            ));
        }
        if ft.is_dir() {
            copy_dir_recursive_no_escape(&s_path, &d_path)?;
        } else {
            std::fs::copy(&s_path, &d_path)
                .map_err(|e| format!("Could not copy '{}': {e}", s_path.display()))?;
            #[cfg(unix)]
            if let Ok(meta) = std::fs::metadata(&s_path) {
                let _ = std::fs::set_permissions(&d_path, meta.permissions());
            }
        }
    }
    Ok(())
}

pub(super) fn move_staged_into_target(
    staged_payload: &Path,
    target_path: &Path,
    pid_tag: u32,
) -> Result<(), String> {
    if std::fs::symlink_metadata(staged_payload).is_err() {
        return Err(format!(
            "Staged payload '{}' does not exist.",
            staged_payload.display()
        ));
    }
    match std::fs::rename(staged_payload, target_path) {
        Ok(()) => Ok(()),
        Err(err) => {
            let is_cross_device = err.raw_os_error() == Some(18) || err.raw_os_error() == Some(17);
            if !is_cross_device {
                return Err(format!(
                    "Could not move staged update '{}' into '{}': {err}",
                    staged_payload.display(),
                    target_path.display()
                ));
            }
            let parent = target_path.parent().ok_or_else(|| {
                format!(
                    "Target '{}' lacks a parent directory.",
                    target_path.display()
                )
            })?;
            let name = target_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("NeoFlash");
            let incoming = parent.join(format!(".{name}.incoming-{pid_tag}"));
            let _ = remove_path_any(&incoming);
            if let Err(copy_err) = copy_payload_same_fs(staged_payload, &incoming) {
                let _ = remove_path_any(&incoming);
                return Err(copy_err);
            }
            std::fs::rename(&incoming, target_path).map_err(|ren_err| {
                let _ = remove_path_any(&incoming);
                format!(
                    "Could not activate incoming bundle at '{}': {ren_err}",
                    target_path.display()
                )
            })
        }
    }
}

/// Synchronously swap `staged_payload` into `target_path` with `.rollback-<pid>` safety (`T-501`, `B-19`).
///
/// Moves existing `target_path` -> `<target>.rollback-<pid>`, moves `staged_payload` -> `target_path`,
/// carries forward any unowned user files/folders in portable installs (`B-19`), removes
/// `.rollback-<pid>` on success, or restores `<target>.rollback-<pid>` -> `target_path` on error.
pub(crate) fn apply_staged_bundle_swap(
    staged_payload: &Path,
    target_path: &Path,
    pid_tag: u32,
) -> Result<(), String> {
    let rollback_path = rollback_path_for_target(target_path, pid_tag)?;
    let existing_meta = std::fs::symlink_metadata(target_path).ok();
    let had_existing = existing_meta.is_some();
    let is_app_bundle = target_path
        .extension()
        .and_then(|s| s.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
    let is_portable_dir = existing_meta
        .as_ref()
        .is_some_and(|m| m.is_dir() && !m.file_type().is_symlink() && !is_app_bundle);

    let unowned_portable = if is_portable_dir && std::fs::symlink_metadata(staged_payload).is_ok() {
        let is_non_empty = std::fs::read_dir(target_path)
            .ok()
            .and_then(|mut it| it.next())
            .is_some();
        if is_non_empty {
            verify_portable_install_markers(target_path, PlatformTarget::current())?;
        }
        let looks_windows = target_path.join("neoflash-editor.exe").exists()
            || staged_payload.join("neoflash-editor.exe").exists()
            || cfg!(windows);
        verify_portable_unowned_entries_for_swap(target_path, staged_payload, looks_windows)?
    } else {
        Vec::new()
    };

    if had_existing && std::fs::symlink_metadata(&rollback_path).is_ok() {
        remove_path_any(&rollback_path).map_err(|e| {
            format!(
                "Could not clear stale rollback path '{}': {e}",
                rollback_path.display()
            )
        })?;
    }

    if had_existing {
        std::fs::rename(target_path, &rollback_path).map_err(|e| {
            format!(
                "Could not stage rollback backup '{}': {e}",
                rollback_path.display()
            )
        })?;
    }

    if let Err(swap_err) = move_staged_into_target(staged_payload, target_path, pid_tag) {
        let _ = remove_path_any(target_path);
        if had_existing && let Err(restore_err) = std::fs::rename(&rollback_path, target_path) {
            return Err(format!(
                "{swap_err}; CRITICAL: rollback from '{}' also failed: {restore_err}",
                rollback_path.display()
            ));
        }
        return Err(format!(
            "{swap_err} (existing installation restored from rollback backup)."
        ));
    }

    if !unowned_portable.is_empty() {
        let mut moved_rels: Vec<PathBuf> = Vec::new();
        let mut carry_err: Option<String> = None;
        for (rel, is_empty_dir) in &unowned_portable {
            let dst = target_path.join(rel);
            if *is_empty_dir {
                if let Err(e) = std::fs::create_dir_all(&dst) {
                    carry_err = Some(format!(
                        "Could not preserve user directory '{}': {e}",
                        dst.display()
                    ));
                    break;
                }
                continue;
            }
            if let Some(parent) = dst.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                carry_err = Some(format!(
                    "Could not create parent directory '{}' for user file: {e}",
                    parent.display()
                ));
                break;
            }
            let src = rollback_path.join(rel);
            if let Err(e) = std::fs::rename(&src, &dst) {
                carry_err = Some(format!(
                    "Could not preserve user file '{}' during portable update: {e}",
                    rel.display()
                ));
                break;
            }
            moved_rels.push(rel.clone());
        }
        if let Some(err_msg) = carry_err {
            for rel in moved_rels.iter().rev() {
                let _ = std::fs::rename(target_path.join(rel), rollback_path.join(rel));
            }
            let _ = remove_path_any(target_path);
            if had_existing && let Err(restore_err) = std::fs::rename(&rollback_path, target_path) {
                return Err(format!(
                    "{err_msg}; CRITICAL: rollback from '{}' also failed: {restore_err}",
                    rollback_path.display()
                ));
            }
            return Err(format!(
                "{err_msg} (existing installation restored from rollback backup)."
            ));
        }
    }

    if had_existing {
        let _ = remove_path_any(&rollback_path);
    }
    Ok(())
}

pub(super) fn sh_single_quote(raw: &Path) -> String {
    let s = raw.to_string_lossy();
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub(super) fn ps_single_quote(raw: &Path) -> String {
    let s = raw.to_string_lossy();
    format!("'{}'", s.replace('\'', "''"))
}

pub(super) fn sh_single_quote_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

pub(super) fn ps_single_quote_str(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub(super) fn render_failure_status_json(target_path: &Path) -> String {
    let rec = UpdateRelaunchStatus {
        failed: true,
        target_path: target_path.display().to_string(),
        version: None,
        message: format!(
            "Update at '{}' failed to launch; restored previous NeoFlash installation from rollback backup.",
            target_path.display()
        ),
        timestamp_unix: crate::recovery::unix_now_secs(),
    };
    serde_json::to_string(&rec).unwrap_or_else(|_| {
        "{\"failed\":true,\"target_path\":\"\",\"version\":null,\"message\":\"Update failed to launch; restored previous installation.\",\"timestamp_unix\":0}".to_owned()
    })
}

#[allow(dead_code)]
pub(crate) fn build_macos_swap_script(
    staged_app: &Path,
    target_app: &Path,
    staging_root: &Path,
    wait_pid: u32,
    relaunch: bool,
) -> String {
    let default_status = default_update_status_file_path(&UpdaterConfig::default());
    build_macos_swap_script_with_readiness(
        staged_app,
        target_app,
        staging_root,
        wait_pid,
        relaunch,
        &default_status,
        15_000,
    )
}

pub(crate) fn build_macos_swap_script_with_readiness(
    staged_app: &Path,
    target_app: &Path,
    staging_root: &Path,
    wait_pid: u32,
    relaunch: bool,
    status_file: &Path,
    readiness_timeout_ms: u64,
) -> String {
    let rollback = rollback_path_for_target(target_app, wait_pid)
        .unwrap_or_else(|_| target_app.with_extension(format!("app.rollback-{wait_pid}")));
    let ready_file = staging_root.join("relaunch.ready");
    let ready_ticks = readiness_timeout_ms.max(200).div_ceil(100);
    let failure_json = render_failure_status_json(target_app);
    let relaunch_flag = if relaunch { "1" } else { "0" };
    format!(
        "#!/bin/sh\n\
         set -eu\n\
         WAIT_PID={wait_pid}\n\
         STAGED={staged}\n\
         TARGET={target}\n\
         ROLLBACK={rollback}\n\
         STAGE_ROOT={stage_root}\n\
         READY_FILE={ready_file}\n\
         STATUS_FILE={status_file}\n\
         FAILURE_JSON={failure_json}\n\
         READY_TICKS={ready_ticks}\n\
         RELAUNCH={relaunch_flag}\n\
         cleanup() {{ rm -rf \"$STAGE_ROOT\" 2>/dev/null || true; }}\n\
         trap cleanup EXIT\n\
         write_failure_status() {{\n\
           STATUS_DIR=$(dirname \"$STATUS_FILE\")\n\
           mkdir -p \"$STATUS_DIR\" 2>/dev/null || true\n\
           printf '%s\\n' \"$FAILURE_JSON\" > \"$STATUS_FILE\"\n\
         }}\n\
         elapsed=0\n\
         while kill -0 \"$WAIT_PID\" 2>/dev/null; do\n\
           sleep 0.1\n\
           elapsed=$((elapsed + 1))\n\
           if [ \"$elapsed\" -ge 300 ]; then\n\
             exit 1\n\
           fi\n\
         done\n\
         had_existing=0\n\
         if [ -e \"$TARGET\" ]; then\n\
           had_existing=1\n\
           rm -rf \"$ROLLBACK\" 2>/dev/null || true\n\
           mv \"$TARGET\" \"$ROLLBACK\"\n\
         fi\n\
         if ! mv \"$STAGED\" \"$TARGET\" 2>/dev/null; then\n\
           if ! /usr/bin/ditto \"$STAGED\" \"$TARGET\" 2>/dev/null; then\n\
             rm -rf \"$TARGET\" 2>/dev/null || true\n\
             if [ \"$had_existing\" -eq 1 ] && [ -e \"$ROLLBACK\" ]; then\n\
               mv \"$ROLLBACK\" \"$TARGET\"\n\
             fi\n\
             write_failure_status\n\
             exit 1\n\
           fi\n\
         fi\n\
         if [ \"$RELAUNCH\" != \"1\" ]; then\n\
           rm -rf \"$ROLLBACK\" 2>/dev/null || true\n\
           exit 0\n\
         fi\n\
         rm -f \"$READY_FILE\" 2>/dev/null || true\n\
         BUNDLE_EXE=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' \"$TARGET/Contents/Info.plist\" 2>/dev/null || printf 'neoflash-editor')\n\
         case \"$BUNDLE_EXE\" in \"\"|*/*|*\\\\*|..|.) BUNDLE_EXE=\"neoflash-editor\" ;; esac\n\
         RELAUNCH_EXE=\"$TARGET/Contents/MacOS/$BUNDLE_EXE\"\n\
         launch_ok=0\n\
         CHILD_PID=\"\"\n\
         if [ -x \"$RELAUNCH_EXE\" ]; then\n\
           NEOFLASH_UPDATE_READY_FILE=\"$READY_FILE\" \"$RELAUNCH_EXE\" >/dev/null 2>&1 &\n\
           CHILD_PID=$!\n\
           launch_ok=1\n\
         fi\n\
         ready_confirmed=0\n\
         if [ \"$launch_ok\" -eq 1 ]; then\n\
           tick=0\n\
           while [ \"$tick\" -lt \"$READY_TICKS\" ]; do\n\
             if [ -f \"$READY_FILE\" ]; then\n\
               ready_confirmed=1\n\
               break\n\
             fi\n\
             if ! kill -0 \"$CHILD_PID\" 2>/dev/null; then\n\
               if [ -f \"$READY_FILE\" ]; then\n\
                 ready_confirmed=1\n\
               fi\n\
               break\n\
             fi\n\
             sleep 0.1\n\
             tick=$((tick + 1))\n\
           done\n\
         fi\n\
         if [ \"$ready_confirmed\" -eq 1 ]; then\n\
           rm -rf \"$ROLLBACK\" 2>/dev/null || true\n\
           rm -f \"$STATUS_FILE\" 2>/dev/null || true\n\
           exit 0\n\
         fi\n\
         if [ -n \"$CHILD_PID\" ]; then\n\
           kill \"$CHILD_PID\" 2>/dev/null || true\n\
         fi\n\
         rm -rf \"$TARGET\" 2>/dev/null || true\n\
         if [ \"$had_existing\" -eq 1 ] && [ -e \"$ROLLBACK\" ]; then\n\
           mv \"$ROLLBACK\" \"$TARGET\"\n\
         fi\n\
         write_failure_status\n\
         exit 1\n",
        staged = sh_single_quote(staged_app),
        target = sh_single_quote(target_app),
        rollback = sh_single_quote(&rollback),
        stage_root = sh_single_quote(staging_root),
        ready_file = sh_single_quote(&ready_file),
        status_file = sh_single_quote(status_file),
        failure_json = sh_single_quote_str(&failure_json),
    )
}

#[allow(dead_code)]
pub(crate) fn build_windows_swap_script(
    staged_payload: &Path,
    target_dir: &Path,
    staging_root: &Path,
    wait_pid: u32,
    relaunch: bool,
) -> String {
    let default_status = default_update_status_file_path(&UpdaterConfig::default());
    build_windows_swap_script_with_readiness(
        staged_payload,
        target_dir,
        staging_root,
        wait_pid,
        relaunch,
        &default_status,
        15_000,
    )
}

pub(crate) fn build_windows_swap_script_with_readiness(
    staged_payload: &Path,
    target_dir: &Path,
    staging_root: &Path,
    wait_pid: u32,
    relaunch: bool,
    status_file: &Path,
    readiness_timeout_ms: u64,
) -> String {
    let rollback = rollback_path_for_target(target_dir, wait_pid)
        .unwrap_or_else(|_| target_dir.with_extension(format!("rollback-{wait_pid}")));
    let incoming = target_dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .and_then(|parent| {
            target_dir
                .file_name()
                .and_then(|s| s.to_str())
                .map(|name| parent.join(format!("{name}.incoming-{wait_pid}")))
        })
        .unwrap_or_else(|| target_dir.with_extension(format!("incoming-{wait_pid}")));
    let ready_file = staging_root.join("relaunch.ready");
    let ready_ticks = readiness_timeout_ms.max(200).div_ceil(100);
    let failure_json = render_failure_status_json(target_dir);
    let relaunch_bool = if relaunch { "$true" } else { "$false" };
    format!(
        "Set-StrictMode -Version Latest\n\
         $ErrorActionPreference = 'Stop'\n\
         $WaitPid = {wait_pid}\n\
         $Staged = {staged}\n\
         $Target = {target}\n\
         $Incoming = {incoming}\n\
         $Rollback = {rollback}\n\
         $StageRoot = {stage_root}\n\
         $ReadyFile = {ready_file}\n\
         $StatusFile = {status_file}\n\
         $FailureJson = {failure_json}\n\
         $ReadyTicks = {ready_ticks}\n\
         $Relaunch = {relaunch_bool}\n\
         try {{\n\
             $proc = Get-Process -Id $WaitPid -ErrorAction SilentlyContinue\n\
             if ($null -ne $proc) {{\n\
                 if (-not $proc.WaitForExit(30000)) {{\n\
                     exit 1\n\
                 }}\n\
             }}\n\
             if (Test-Path -LiteralPath $Incoming) {{\n\
                 Remove-Item -LiteralPath $Incoming -Recurse -Force\n\
             }}\n\
             Copy-Item -LiteralPath $Staged -Destination $Incoming -Recurse -Force\n\
             if (-not (Test-Path -LiteralPath (Join-Path $Incoming 'neoflash-editor.exe') -PathType Leaf)) {{\n\
                 Remove-Item -LiteralPath $Incoming -Recurse -Force -ErrorAction SilentlyContinue\n\
                 throw 'Cross-volume staging failed: missing neoflash-editor.exe'\n\
             }}\n\
             $hadExisting = Test-Path -LiteralPath $Target\n\
             if ($hadExisting) {{\n\
                 if (Test-Path -LiteralPath $Rollback) {{\n\
                     Remove-Item -LiteralPath $Rollback -Recurse -Force\n\
                 }}\n\
                 Move-Item -LiteralPath $Target -Destination $Rollback -Force\n\
             }}\n\
             try {{\n\
                 Move-Item -LiteralPath $Incoming -Destination $Target -Force\n\
             }} catch {{\n\
                 Remove-Item -LiteralPath $Incoming -Recurse -Force -ErrorAction SilentlyContinue\n\
                 if (Test-Path -LiteralPath $Target) {{\n\
                     Remove-Item -LiteralPath $Target -Recurse -Force -ErrorAction SilentlyContinue\n\
                 }}\n\
                 if ($hadExisting -and (Test-Path -LiteralPath $Rollback)) {{\n\
                     Move-Item -LiteralPath $Rollback -Destination $Target -Force\n\
                 }}\n\
                 $statusDir = Split-Path -Parent $StatusFile\n\
                 if (-not [string]::IsNullOrEmpty($statusDir)) {{\n\
                     New-Item -ItemType Directory -Path $statusDir -Force | Out-Null\n\
                 }}\n\
                 Set-Content -LiteralPath $StatusFile -Value $FailureJson -Encoding UTF8\n\
                 throw\n\
             }}\n\
             $sumsFile = Join-Path $Rollback 'PACKAGE-SHA256SUMS.txt'\n\
             if ($hadExisting -and (Test-Path -LiteralPath $sumsFile -PathType Leaf) -and (Test-Path -LiteralPath $Target -PathType Container)) {{\n\
                 $ownedSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::OrdinalIgnoreCase)\n\
                 [void]$ownedSet.Add('BUILD_METADATA.json')\n\
                 [void]$ownedSet.Add('PACKAGE-SHA256SUMS.txt')\n\
                 foreach ($rawLine in [System.IO.File]::ReadAllLines($sumsFile)) {{\n\
                     $t = $rawLine.Trim()\n\
                     if ($t.Length -gt 64 -and (-not $t.StartsWith('#'))) {{\n\
                         $idx = $t.IndexOfAny([char[]]@(' ', \"`t\"))\n\
                         if ($idx -eq 64) {{\n\
                             $relPart = $t.Substring($idx).Trim().TrimStart('*').Replace('\\', '/').TrimStart('./')\n\
                             if ($relPart.Length -gt 0) {{ [void]$ownedSet.Add($relPart) }}\n\
                         }}\n\
                     }}\n\
                 }}\n\
                 $rbPrefix = $Rollback.TrimEnd('\\', '/') + [System.IO.Path]::DirectorySeparatorChar\n\
                 foreach ($item in @(Get-ChildItem -LiteralPath $Rollback -Recurse -Force)) {{\n\
                     $relWin = $item.FullName.Substring($rbPrefix.Length)\n\
                     $relNorm = $relWin.Replace('\\', '/')\n\
                     if (-not $item.PSIsContainer) {{\n\
                         if (-not $ownedSet.Contains($relNorm)) {{\n\
                             $dstPath = Join-Path $Target $relWin\n\
                             if (-not (Test-Path -LiteralPath $dstPath)) {{\n\
                                 $dstDir = Split-Path -Parent $dstPath\n\
                                 if (-not [string]::IsNullOrEmpty($dstDir)) {{\n\
                                     New-Item -ItemType Directory -Path $dstDir -Force | Out-Null\n\
                                 }}\n\
                                 try {{\n\
                                     New-Item -ItemType HardLink -Path $dstPath -Target $item.FullName -ErrorAction Stop | Out-Null\n\
                                 }} catch {{\n\
                                     Copy-Item -LiteralPath $item.FullName -Destination $dstPath -Force\n\
                                 }}\n\
                             }}\n\
                         }}\n\
                     }} elseif (@(Get-ChildItem -LiteralPath $item.FullName -Force).Count -eq 0) {{\n\
                         $dstDir = Join-Path $Target $relWin\n\
                         if (-not (Test-Path -LiteralPath $dstDir)) {{\n\
                             New-Item -ItemType Directory -Path $dstDir -Force | Out-Null\n\
                         }}\n\
                     }}\n\
                 }}\n\
             }}\n\
             if (-not $Relaunch) {{\n\
                 if ($hadExisting -and (Test-Path -LiteralPath $Rollback)) {{\n\
                     Remove-Item -LiteralPath $Rollback -Recurse -Force -ErrorAction SilentlyContinue\n\
                 }}\n\
             }} else {{\n\
                 $readyConfirmed = $false\n\
                 $child = $null\n\
                 try {{\n\
                     if (Test-Path -LiteralPath $ReadyFile) {{\n\
                         Remove-Item -LiteralPath $ReadyFile -Force -ErrorAction SilentlyContinue\n\
                     }}\n\
                     $exe = Join-Path $Target 'neoflash-editor.exe'\n\
                     $env:NEOFLASH_UPDATE_READY_FILE = $ReadyFile\n\
                     $child = Start-Process -FilePath $exe -WorkingDirectory $Target -PassThru\n\
                     $ticks = 0\n\
                     while ($ticks -lt $ReadyTicks) {{\n\
                         if (Test-Path -LiteralPath $ReadyFile -PathType Leaf) {{\n\
                             $readyConfirmed = $true\n\
                             break\n\
                         }}\n\
                         if ($child.HasExited) {{\n\
                             if (Test-Path -LiteralPath $ReadyFile -PathType Leaf) {{\n\
                                 $readyConfirmed = $true\n\
                             }}\n\
                             break\n\
                         }}\n\
                         Start-Sleep -Milliseconds 100\n\
                         $ticks += 1\n\
                     }}\n\
                 }} catch {{\n\
                     $readyConfirmed = $false\n\
                 }} finally {{\n\
                     Remove-Item Env:NEOFLASH_UPDATE_READY_FILE -ErrorAction SilentlyContinue\n\
                 }}\n\
                 if ($readyConfirmed) {{\n\
                     if ($hadExisting -and (Test-Path -LiteralPath $Rollback)) {{\n\
                         Remove-Item -LiteralPath $Rollback -Recurse -Force -ErrorAction SilentlyContinue\n\
                     }}\n\
                     if (Test-Path -LiteralPath $StatusFile) {{\n\
                         Remove-Item -LiteralPath $StatusFile -Force -ErrorAction SilentlyContinue\n\
                     }}\n\
                 }} else {{\n\
                     if ($null -ne $child -and (-not $child.HasExited)) {{\n\
                         Stop-Process -Id $child.Id -Force -ErrorAction SilentlyContinue\n\
                     }}\n\
                     if (Test-Path -LiteralPath $Target) {{\n\
                         Remove-Item -LiteralPath $Target -Recurse -Force -ErrorAction SilentlyContinue\n\
                     }}\n\
                     if ($hadExisting -and (Test-Path -LiteralPath $Rollback)) {{\n\
                         Move-Item -LiteralPath $Rollback -Destination $Target -Force\n\
                     }}\n\
                     $statusDir = Split-Path -Parent $StatusFile\n\
                     if (-not [string]::IsNullOrEmpty($statusDir)) {{\n\
                         New-Item -ItemType Directory -Path $statusDir -Force | Out-Null\n\
                     }}\n\
                     Set-Content -LiteralPath $StatusFile -Value $FailureJson -Encoding UTF8\n\
                     exit 1\n\
                 }}\n\
             }}\n\
         }} finally {{\n\
             Remove-Item -LiteralPath $StageRoot -Recurse -Force -ErrorAction SilentlyContinue\n\
         }}\n",
        staged = ps_single_quote(staged_payload),
        target = ps_single_quote(target_dir),
        incoming = ps_single_quote(&incoming),
        rollback = ps_single_quote(&rollback),
        stage_root = ps_single_quote(staging_root),
        ready_file = ps_single_quote(&ready_file),
        status_file = ps_single_quote(status_file),
        failure_json = ps_single_quote_str(&failure_json),
    )
}

#[allow(dead_code)]
pub(crate) fn build_linux_swap_script(
    staged_payload: &Path,
    target_path: &Path,
    relaunch_exe: &Path,
    staging_root: &Path,
    wait_pid: u32,
    relaunch: bool,
) -> String {
    let default_status = default_update_status_file_path(&UpdaterConfig::default());
    build_linux_swap_script_with_readiness(
        staged_payload,
        target_path,
        relaunch_exe,
        staging_root,
        wait_pid,
        relaunch,
        &default_status,
        15_000,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_linux_swap_script_with_readiness(
    staged_payload: &Path,
    target_path: &Path,
    relaunch_exe: &Path,
    staging_root: &Path,
    wait_pid: u32,
    relaunch: bool,
    status_file: &Path,
    readiness_timeout_ms: u64,
) -> String {
    let rollback = rollback_path_for_target(target_path, wait_pid)
        .unwrap_or_else(|_| target_path.with_extension(format!("rollback-{wait_pid}")));
    let ready_file = staging_root.join("relaunch.ready");
    let ready_ticks = readiness_timeout_ms.max(200).div_ceil(100);
    let failure_json = render_failure_status_json(target_path);
    let relaunch_flag = if relaunch { "1" } else { "0" };
    format!(
        "#!/bin/sh\n\
         set -eu\n\
         WAIT_PID={wait_pid}\n\
         STAGED={staged}\n\
         TARGET={target}\n\
         ROLLBACK={rollback}\n\
         RELAUNCH_EXE={relaunch_exe}\n\
         STAGE_ROOT={stage_root}\n\
         READY_FILE={ready_file}\n\
         STATUS_FILE={status_file}\n\
         FAILURE_JSON={failure_json}\n\
         READY_TICKS={ready_ticks}\n\
         RELAUNCH={relaunch_flag}\n\
         cleanup() {{ rm -rf \"$STAGE_ROOT\" 2>/dev/null || true; }}\n\
         trap cleanup EXIT\n\
         write_failure_status() {{\n\
           STATUS_DIR=$(dirname \"$STATUS_FILE\")\n\
           mkdir -p \"$STATUS_DIR\" 2>/dev/null || true\n\
           printf '%s\\n' \"$FAILURE_JSON\" > \"$STATUS_FILE\"\n\
         }}\n\
         elapsed=0\n\
         while kill -0 \"$WAIT_PID\" 2>/dev/null; do\n\
           sleep 0.1\n\
           elapsed=$((elapsed + 1))\n\
           if [ \"$elapsed\" -ge 300 ]; then\n\
             exit 1\n\
           fi\n\
         done\n\
         had_existing=0\n\
         if [ -e \"$TARGET\" ]; then\n\
           had_existing=1\n\
           rm -rf \"$ROLLBACK\" 2>/dev/null || true\n\
           mv \"$TARGET\" \"$ROLLBACK\"\n\
         fi\n\
         if ! mv \"$STAGED\" \"$TARGET\" 2>/dev/null; then\n\
           if ! cp -a \"$STAGED\" \"$TARGET\" 2>/dev/null; then\n\
             rm -rf \"$TARGET\" 2>/dev/null || true\n\
             if [ \"$had_existing\" -eq 1 ] && [ -e \"$ROLLBACK\" ]; then\n\
               mv \"$ROLLBACK\" \"$TARGET\"\n\
             fi\n\
             write_failure_status\n\
             exit 1\n\
           fi\n\
         fi\n\
         if [ \"$had_existing\" -eq 1 ] && [ -d \"$ROLLBACK\" ] && [ -f \"$ROLLBACK/PACKAGE-SHA256SUMS.txt\" ] && [ -d \"$TARGET\" ]; then\n\
           OWNED_LIST=\"$STAGE_ROOT/owned-manifest.txt\"\n\
           {{\n\
             printf 'BUILD_METADATA.json\\nPACKAGE-SHA256SUMS.txt\\n'\n\
             tr -d '\\r' < \"$ROLLBACK/PACKAGE-SHA256SUMS.txt\" | sed \\\n\
                 -e '/^[[:space:]]*$/d' -e '/^[[:space:]]*#/d' \\\n\
                 -e 's/^[0-9A-Fa-f]\\{{64\\}}[[:space:]][[:space:]]*//' \\\n\
                 -e 's/^\\*//' -e 's/^\\.\\///'\n\
           }} > \"$OWNED_LIST\"\n\
           (\n\
             cd \"$ROLLBACK\"\n\
             find . \\( -type f -o -type l \\) | while IFS= read -r rel_dot; do\n\
               rel=\"${{rel_dot#./}}\"\n\
               if ! grep -Fqx -- \"$rel\" \"$OWNED_LIST\" 2>/dev/null; then\n\
                 if [ ! -e \"$TARGET/$rel\" ] && [ ! -L \"$TARGET/$rel\" ]; then\n\
                   mkdir -p \"$(dirname \"$TARGET/$rel\")\"\n\
                   ln \"$ROLLBACK/$rel\" \"$TARGET/$rel\" 2>/dev/null || cp -Pp \"$ROLLBACK/$rel\" \"$TARGET/$rel\"\n\
                 fi\n\
               fi\n\
             done\n\
             find . -type d | while IFS= read -r d_dot; do\n\
               [ \"$d_dot\" = \".\" ] && continue\n\
               rel_d=\"${{d_dot#./}}\"\n\
               if [ -z \"$(ls -A \"$ROLLBACK/$rel_d\" 2>/dev/null)\" ]; then\n\
                 if ! grep -Fq -- \"$rel_d/\" \"$OWNED_LIST\" 2>/dev/null && [ ! -e \"$TARGET/$rel_d\" ]; then\n\
                   mkdir -p \"$TARGET/$rel_d\"\n\
                 fi\n\
               fi\n\
             done\n\
           )\n\
         fi\n\
         if [ \"$RELAUNCH\" != \"1\" ]; then\n\
           rm -rf \"$ROLLBACK\" 2>/dev/null || true\n\
           exit 0\n\
         fi\n\
         rm -f \"$READY_FILE\" 2>/dev/null || true\n\
         launch_ok=0\n\
         CHILD_PID=\"\"\n\
         if [ -x \"$RELAUNCH_EXE\" ]; then\n\
           NEOFLASH_UPDATE_READY_FILE=\"$READY_FILE\" \"$RELAUNCH_EXE\" >/dev/null 2>&1 &\n\
           CHILD_PID=$!\n\
           launch_ok=1\n\
         fi\n\
         ready_confirmed=0\n\
         if [ \"$launch_ok\" -eq 1 ]; then\n\
           tick=0\n\
           while [ \"$tick\" -lt \"$READY_TICKS\" ]; do\n\
             if [ -f \"$READY_FILE\" ]; then\n\
               ready_confirmed=1\n\
               break\n\
             fi\n\
             if ! kill -0 \"$CHILD_PID\" 2>/dev/null; then\n\
               if [ -f \"$READY_FILE\" ]; then\n\
                 ready_confirmed=1\n\
               fi\n\
               break\n\
             fi\n\
             sleep 0.1\n\
             tick=$((tick + 1))\n\
           done\n\
         fi\n\
         if [ \"$ready_confirmed\" -eq 1 ]; then\n\
           rm -rf \"$ROLLBACK\" 2>/dev/null || true\n\
           rm -f \"$STATUS_FILE\" 2>/dev/null || true\n\
           exit 0\n\
         fi\n\
         if [ -n \"$CHILD_PID\" ]; then\n\
           kill \"$CHILD_PID\" 2>/dev/null || true\n\
         fi\n\
         rm -rf \"$TARGET\" 2>/dev/null || true\n\
         if [ \"$had_existing\" -eq 1 ] && [ -e \"$ROLLBACK\" ]; then\n\
           mv \"$ROLLBACK\" \"$TARGET\"\n\
         fi\n\
         write_failure_status\n\
         exit 1\n",
        staged = sh_single_quote(staged_payload),
        target = sh_single_quote(target_path),
        rollback = sh_single_quote(&rollback),
        relaunch_exe = sh_single_quote(relaunch_exe),
        stage_root = sh_single_quote(staging_root),
        ready_file = sh_single_quote(&ready_file),
        status_file = sh_single_quote(status_file),
        failure_json = sh_single_quote_str(&failure_json),
    )
}

pub(super) fn write_executable_script(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content)
        .map_err(|e| format!("Could not write helper script '{}': {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).map_err(|e| {
            format!(
                "Could not mark helper script '{}' executable: {e}",
                path.display()
            )
        })?;
    }
    Ok(())
}

/// Spawn a detached OS swap-after-PID-exit helper and transfer staging cleanup ownership to it.
pub(crate) fn spawn_atomic_replace_and_relaunch(
    prepared: &mut PreparedSelfUpdate,
    wait_pid: u32,
    relaunch: bool,
) -> Result<PathBuf, String> {
    use std::process::{Command, Stdio};

    let script_path = match prepared.platform {
        PlatformTarget::MacosArm64 | PlatformTarget::MacosX64 => {
            let path = prepared.staging_root.join("swap-and-relaunch.sh");
            write_executable_script(
                &path,
                &build_macos_swap_script_with_readiness(
                    &prepared.staged_payload_path,
                    &prepared.target_install_path,
                    &prepared.staging_root,
                    wait_pid,
                    relaunch,
                    &prepared.status_file_path,
                    prepared.readiness_timeout_ms,
                ),
            )?;
            let mut cmd = Command::new("/bin/sh");
            cmd.arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            cmd.spawn()
                .map_err(|e| format!("Could not launch macOS update helper: {e}"))?;
            path
        }
        PlatformTarget::WindowsX64 => {
            let path = prepared.staging_root.join("swap-and-relaunch.ps1");
            std::fs::write(
                &path,
                build_windows_swap_script_with_readiness(
                    &prepared.staged_payload_path,
                    &prepared.target_install_path,
                    &prepared.staging_root,
                    wait_pid,
                    relaunch,
                    &prepared.status_file_path,
                    prepared.readiness_timeout_ms,
                ),
            )
            .map_err(|e| format!("Could not write Windows update helper: {e}"))?;
            let mut cmd = Command::new("powershell.exe");
            cmd.args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-File",
            ])
            .arg(&path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                const DETACHED_PROCESS: u32 = 0x0000_0008;
                cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
            }
            cmd.spawn()
                .map_err(|e| format!("Could not launch Windows update helper: {e}"))?;
            path
        }
        PlatformTarget::LinuxX64 => {
            let relaunch_exe = if prepared.relaunch_executable_rel.as_os_str().is_empty() {
                prepared.target_install_path.clone()
            } else {
                prepared
                    .target_install_path
                    .join(&prepared.relaunch_executable_rel)
            };
            let path = prepared.staging_root.join("swap-and-relaunch.sh");
            write_executable_script(
                &path,
                &build_linux_swap_script_with_readiness(
                    &prepared.staged_payload_path,
                    &prepared.target_install_path,
                    &relaunch_exe,
                    &prepared.staging_root,
                    wait_pid,
                    relaunch,
                    &prepared.status_file_path,
                    prepared.readiness_timeout_ms,
                ),
            )?;
            let mut cmd = Command::new("/bin/sh");
            cmd.arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                cmd.process_group(0);
            }
            cmd.spawn()
                .map_err(|e| format!("Could not launch Linux update helper: {e}"))?;
            path
        }
        PlatformTarget::Unsupported => {
            return Err("Unsupported platform for self-update.".to_owned());
        }
    };

    prepared.helper_script_path = Some(script_path.clone());
    prepared.handed_off_to_helper = true;
    Ok(script_path)
}
