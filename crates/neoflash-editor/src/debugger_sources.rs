//! Read existing export metadata without changing publishing contracts.
use crate::debugger_protocol::DebugSource;
use neoflash_core::ScriptLanguage;
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
pub(crate) struct ScriptOrigin {
    pub(crate) language: ScriptLanguage,
    pub(crate) source: String,
    pub(crate) location: String,
}

#[derive(Deserialize)]
struct BundleScriptUnit {
    language: ScriptLanguage,
    source: String,
    location: String,
    code: String,
    source_url: String,
    #[serde(default)]
    source_locations: Vec<neoflash_script::RuntimeSourceLocation>,
}

#[derive(Deserialize)]
struct BundleUnit {
    code: String,
    source_url: String,
    #[serde(default)]
    source_locations: Vec<neoflash_script::RuntimeSourceLocation>,
}

#[derive(Deserialize)]
struct DebugBundle {
    scripts: Vec<BundleScriptUnit>,
    program: Option<BundleUnit>,
    #[serde(default)]
    as_prelude: Option<String>,
}

fn hydrate_as_prelude(code: &str, prelude: &str) -> String {
    const MARKER: &str = "/*__NF_AS_PRELUDE__*/";
    if prelude.is_empty() {
        return code.to_owned();
    }
    let Some(idx) = code.find(MARKER) else {
        return code.to_owned();
    };
    let mut nl_count = prelude.bytes().filter(|&b| b == b'\n').count();
    let bytes = code.as_bytes();
    let mut end = idx + MARKER.len();
    while nl_count > 0 && bytes.get(end) == Some(&b'\n') {
        end += 1;
        nl_count -= 1;
    }
    let mut out = String::with_capacity(code.len() - (end - idx) + prelude.len());
    out.push_str(&code[..idx]);
    out.push_str(prelude);
    out.push_str(&code[end..]);
    out
}

pub(crate) fn read_export_sources(
    index: &Path,
) -> Result<(Vec<DebugSource>, Vec<ScriptOrigin>), String> {
    let file = index.with_file_name("bundle.js");
    if std::fs::metadata(&file).map_err(|e| e.to_string())?.len() > 128 * 1024 * 1024 {
        return Err("Debug bundle exceeds the 128 MiB metadata limit.".into());
    }
    let text = std::fs::read_to_string(file).map_err(|e| e.to_string())?;
    let json = text
        .strip_prefix("globalThis.NeoFlashBundle = ")
        .and_then(|s| s.strip_suffix(";\n"))
        .ok_or("Unsupported Test Movie bundle format")?;
    let bundle: DebugBundle = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let fallback_prelude = neoflash_script::as_runtime_prelude_js();
    let prelude = bundle.as_prelude.as_deref().unwrap_or(&fallback_prelude);
    let mut origins = Vec::with_capacity(bundle.scripts.len());
    let mut sources =
        Vec::with_capacity(bundle.scripts.len() + usize::from(bundle.program.is_some()));
    for unit in bundle.scripts {
        origins.push(ScriptOrigin {
            language: unit.language,
            source: unit.source,
            location: unit.location,
        });
        sources.push(DebugSource {
            source_url: unit.source_url,
            code: hydrate_as_prelude(&unit.code, prelude),
            locations: unit.source_locations,
        });
    }
    if let Some(prog) = bundle.program {
        sources.push(DebugSource {
            source_url: prog.source_url,
            code: hydrate_as_prelude(&prog.code, prelude),
            locations: prog.source_locations,
        });
    }
    Ok((sources, origins))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn t513_read_export_sources_accepts_omitted_empty_program_source_locations() {
        let dir = std::env::temp_dir().join(format!(
            "neoflash-t513-dbg-sources-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let index = dir.join("index.html");
        let bundle = dir.join("bundle.js");
        let payload = serde_json::json!({
            "scripts": [{
                "language": "action_script2",
                "source": "trace(1);",
                "code": "trace(1);",
                "location": "Scene 1:Frame 1",
                "source_url": "neoflash-script-0.js"
            }],
            "program": {
                "code": "// no external classes",
                "class_names": [],
                "source_url": "neoflash-project.js"
            }
        });
        std::fs::write(&index, "<!doctype html>").unwrap();
        std::fs::write(&bundle, format!("globalThis.NeoFlashBundle = {payload};\n")).unwrap();

        let (sources, origins) = read_export_sources(&index).expect("omitted source_locations ok");
        assert_eq!(origins.len(), 1);
        assert_eq!(sources.len(), 2);
        assert!(sources[0].locations.is_empty());
        assert!(sources[1].locations.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
