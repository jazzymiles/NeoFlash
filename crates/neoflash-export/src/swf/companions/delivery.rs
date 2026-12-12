//! Check the entire tree before creating directories or staging any bytes.
use super::*;
use std::path::PathBuf;

#[derive(Default)]
struct NewDirs(Vec<PathBuf>);

impl Drop for NewDirs {
    fn drop(&mut self) {
        for path in self.0.iter().rev() {
            // Only remove directories we created, and only while empty.
            let _ = fs::remove_dir(path);
        }
    }
}

fn metadata(path: &Path) -> Result<Option<fs::Metadata>, ExportError> {
    match fs::symlink_metadata(path) {
        Ok(info) if info.is_symlink() => Err(ExportError::Options(format!(
            "Refusing to follow an SWF publication symlink at '{}'.",
            path.display()
        ))),
        Ok(info) => Ok(Some(info)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn check_directory(path: &Path, missing: &mut BTreeSet<PathBuf>) -> Result<(), ExportError> {
    match metadata(path)? {
        Some(info) if !info.is_dir() => Err(ExportError::Options(format!(
            "SWF publication expected a folder at '{}'.",
            path.display()
        ))),
        Some(_) => Ok(()),
        None => {
            missing.insert(path.to_owned());
            Ok(())
        }
    }
}

pub(super) fn write(
    dest: &Path,
    bytes: &[u8],
    sizes: Option<&str>,
    files: &BTreeMap<String, Arc<[u8]>>,
) -> Result<(), ExportError> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut missing = BTreeSet::new();
    check_directory(parent, &mut missing)?;
    if missing.contains(parent) {
        for ancestor in parent
            .ancestors()
            .skip(1)
            .take_while(|p| !p.as_os_str().is_empty())
        {
            check_directory(ancestor, &mut missing)?;
            if !missing.contains(ancestor) {
                break;
            }
        }
    }
    if metadata(dest)?.is_some_and(|info| !info.is_file()) {
        return Err(ExportError::Options(format!(
            "The SWF destination '{}' is not a regular file.",
            dest.display()
        )));
    }
    let report = sizes.map(|_| size_report::destination(dest)).transpose()?;
    for target in std::iter::once(dest).chain(report.as_deref()) {
        if let Some(name) = target.file_name().and_then(|n| n.to_str())
            && files
                .keys()
                .any(|key| crate::package_paths_collide(key, name))
        {
            return Err(ExportError::Options(format!(
                "SWF output '{name}' collides with a companion file or folder."
            )));
        }
    }
    let mut pending = Vec::new();
    for (name, data) in files {
        let path = parent.join(name);
        let mut dir = parent.to_owned();
        for part in name.split('/').take(name.matches('/').count()) {
            dir.push(part);
            check_directory(&dir, &mut missing)?;
        }
        if let Some(info) = metadata(&path)? {
            if info.is_file()
                && info.len() == data.len() as u64
                && fs::read(&path)?.as_slice() == data.as_ref()
            {
                continue;
            }
            return Err(ExportError::Options(format!(
                "Refusing to overwrite an unrelated file at '{}'.",
                path.display()
            )));
        }
        pending.push((path, data.as_ref()));
    }
    if let (Some(text), Some(path)) = (sizes, report) {
        pending.push((path, text.as_bytes()));
    }
    pending.push((dest.to_owned(), bytes));
    let mut dirs = NewDirs::default();
    for path in missing {
        fs::create_dir(&path)?;
        dirs.0.push(path);
    }
    let mut staged = Vec::new();
    let mut guards = Vec::new();
    for (path, data) in pending {
        let tmp = crate::reserve_temp_file(&path, data)?;
        guards.push(crate::TemporaryPathGuard::new(tmp.clone()));
        staged.push((tmp, path));
    }
    crate::commit_staged_files_atomically(&staged)?;
    dirs.0.clear();
    Ok(())
}
