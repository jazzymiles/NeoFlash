//! Precompiled movies cannot be rewritten. Resolve their links against the
//! original library directory, then preserve the runtime's relative URLs.
use super::*;

fn relative_to(movie: &str, path: &str) -> String {
    movie
        .rsplit_once('/')
        .map_or_else(|| path.to_owned(), |(dir, _)| format!("{dir}/{path}"))
}

// URL encoding is not filesystem encoding. Decode only within segments,
// leaving '+' untouched, and never admit an encoded separator or traversal.
fn request_path(url: &str) -> Option<String> {
    let path = url.split(['?', '#']).next()?;
    if path.is_empty() || path.starts_with('/') || path.contains(['\\', ':']) || path.len() > 3072 {
        return None;
    }
    let mut parts = Vec::new();
    for segment in path.split('/') {
        if !segment.contains('%') {
            parts.push(segment.to_owned());
            continue;
        }
        let mut bytes = segment.bytes();
        let mut decoded = Vec::new();
        while let Some(b) = bytes.next() {
            if b == b'%' {
                let hi = char::from(bytes.next()?).to_digit(16)?;
                let lo = char::from(bytes.next()?).to_digit(16)?;
                decoded.push((hi * 16 + lo) as u8);
            } else {
                decoded.push(b);
            }
        }
        let text = String::from_utf8(decoded).ok()?;
        if matches!(text.as_str(), "." | "..") || text.contains(['/', '\\', '?', '#', ':', '%']) {
            return None;
        }
        parts.push(text);
    }
    Some(parts.join("/"))
}

impl Companions {
    pub(super) fn insert_file(&mut self, name: &str, data: Arc<[u8]>) -> Result<(), ExportError> {
        crate::validate_package_relative_path(name)?;
        if let Some((existing_name, previous)) = self
            .files
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            if previous == &data {
                return Ok(());
            }
            return Err(ExportError::Options(format!(
                "Two different SWF companions require '{existing_name}' / '{name}'."
            )));
        }
        self.output_bytes = self.output_bytes.saturating_add(data.len());
        if self.output_bytes > MAX_BUNDLE_RESOURCE_TOTAL_BYTES
            || self.files.len() >= MAX_BUNDLE_RESOURCES
        {
            return Err(ExportError::Options(format!(
                "SWF linked files exceed the 512 MiB or {MAX_BUNDLE_RESOURCES} file budget."
            )));
        }
        self.files.insert(name.to_owned(), data);
        Ok(())
    }

    fn inspect(&mut self, key: &[String], bytes: &[u8]) -> Arc<[(String, String)]> {
        if let Some(calls) = self.inspected.get(key) {
            return calls.clone();
        }
        let location = format!("resource:{}", key.join(" → "));
        let mut calls = BTreeSet::new();
        match neoflash_import::inspect_swf_scripts(bytes) {
            Ok(info) => {
                if info.partial {
                    self.opaque.insert((location.clone(), "Some linked SWF actions could not be inspected. Select any additional files in Publish Settings → SWF.".into()));
                }
                for url in info.imported_movies {
                    calls.insert(("loadMovie".to_owned(), url));
                }
                for source in info.scripts {
                    for call in loader_calls(&source, true, |method| {
                        self.dynamic_loaders
                            .insert((location.clone(), method.to_owned()));
                    }) {
                        calls.insert((call.method, call.url));
                    }
                }
            }
            Err(error) => {
                self.opaque.insert((location, format!("Could not inspect linked SWF actions ({error}). Original bytes retained. Select any additional files in Publish Settings → SWF.")));
            }
        }
        let calls: Arc<[_]> = calls.into_iter().collect::<Vec<_>>().into();
        self.inspected.insert(key.to_vec(), calls.clone());
        calls
    }

    pub(super) fn deploy_named(&mut self, link: Link, output: &str) -> Result<(), ExportError> {
        let key = link.library.key(&link.resource.path);
        if self.active.contains(&key) {
            return Err(ExportError::Options(format!(
                "Cyclic movie request to '{}'.",
                key.join(" → ")
            )));
        }
        if self
            .named
            .get(output)
            .is_some_and(|sources| sources.contains(&key))
        {
            return Ok(());
        }
        if self.active.len() >= MAX_CHILD_DEPTH && link.kind == "swf" {
            return Err(ExportError::Options(format!(
                "Child movie nesting exceeds {MAX_CHILD_DEPTH} levels at '{output}'."
            )));
        }
        if !portable_resource(link.resource) || output.split('/').any(|s| s.starts_with('.')) {
            return Err(ExportError::Options(format!(
                "Cannot deploy '{}' using portable SWF runtime path '{output}'.",
                link.resource.path
            )));
        }
        let bytes = link
            .resource
            .data_base64
            .shared_bytes()
            .ok_or_else(|| ExportError::Options(format!("Missing bytes for '{output}'.")))?;
        // The same shared dependency may belong to multiple chapters. A
        // byte-identical alias needs just one file, but inspect each source
        // because its own relative dependencies may be different.
        if self.files.get(output).is_some_and(|prior| prior != bytes)
            && let Some(previous) = self.named.get(output).and_then(|sources| sources.first())
        {
            return Err(ExportError::Options(format!(
                "SWF runtime path '{output}' requires different files from '{}' and '{}'.",
                previous.join(" → "),
                key.join(" → ")
            )));
        }
        self.insert_file(output, bytes.clone())?;
        self.named
            .entry(output.to_owned())
            .or_default()
            .insert(key.clone());
        if link.kind != "swf" {
            return Ok(());
        }
        let requests = self.inspect(&key, bytes);
        let location = format!("resource:{}", key.join(" → "));
        self.active.push(key);
        for (method, url) in requests.iter() {
            // AVM1 unloadMovie and unloadMovieNum encode a GetURL2 action
            // with an empty URL. They deliberately request no file.
            if url.is_empty() {
                continue;
            }
            let Some(path) = request_path(url) else {
                self.opaque.insert((location.clone(), format!("{method} requests a non-local or non-portable URL. It was left unchanged and was not packaged.")));
                continue;
            };
            // Prefer a sibling in the *source* folder. The identically named
            // asset at the library root might be completely unrelated.
            let source = relative_to(&link.resource.path, &path);
            let Some(next) = link
                .library
                .resolve(method, &source)
                .or_else(|| link.library.resolve(method, &path))
            else {
                if !matches!(method.as_str(), "play" | "load") || path.contains('.') {
                    self.opaque.insert((location.clone(), format!("No matching local file for {method}('{path}'). Add the resource or deploy it separately.")));
                }
                continue;
            };
            // Flash hosts can use either the requesting movie's folder or
            // the main movie's folder. Emit aliases, never edit the bytecode.
            let child = local_path(&relative_to(output, &path));
            let root = local_path(&path);
            if child.is_none() && root.is_none() {
                return Err(ExportError::Options(format!(
                    "SWF request '{path}' from '{output}' would escape the output directory."
                )));
            }
            for alias in child.into_iter().chain(root) {
                self.deploy_named(next, &alias)?;
            }
        }
        self.active.pop();
        Ok(())
    }
}
