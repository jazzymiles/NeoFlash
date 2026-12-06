//! Project metadata sidecars, shared libraries, publish settings, and layer utilities.

use super::*;

impl Project {
    /// Deterministic migration rule for pre-`R-102` documents where `script_language` is `None`.
    pub fn infer_script_language(&self) -> ScriptLanguage {
        fn count_lang(counts: &mut [usize; 5], lang: ScriptLanguage) {
            if let Some(idx) = ScriptLanguage::PROJECT_ORDER
                .iter()
                .position(|&candidate| candidate == lang)
            {
                counts[idx] += 1;
            }
        }
        let mut counts = [0usize; 5];
        for unit in &self.sources {
            if !unit.source.trim().is_empty() {
                count_lang(&mut counts, unit.language);
            }
        }
        for symbol in &self.symbols {
            for fs in &symbol.timeline.scripts {
                if !fs.script.source.trim().is_empty() {
                    count_lang(&mut counts, fs.script.language);
                }
            }
            for layer in &symbol.timeline.layers {
                for key in &layer.keyframes {
                    for el in &key.elements {
                        for os in &el.scripts {
                            if !os.script.source.trim().is_empty() {
                                count_lang(&mut counts, os.script.language);
                            }
                        }
                    }
                }
            }
        }
        let max_count = counts.iter().copied().max().unwrap_or(0);
        if max_count > 0
            && let Some(idx) = counts.iter().position(|&count| count == max_count)
        {
            return ScriptLanguage::PROJECT_ORDER[idx];
        }
        if self
            .document_class
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || self.symbols.iter().any(|sym| {
                sym.class_name
                    .as_deref()
                    .is_some_and(|s| !s.trim().is_empty())
            })
        {
            return ScriptLanguage::ActionScript3;
        }
        if self.symbols.iter().any(|sym| {
            sym.linkage_id
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
        }) {
            return ScriptLanguage::ActionScript2;
        }
        if !self.sources.is_empty() {
            for unit in &self.sources {
                count_lang(&mut counts, unit.language);
            }
            let max_empty = counts.iter().copied().max().unwrap_or(0);
            if max_empty > 0
                && let Some(idx) = counts.iter().position(|&count| count == max_empty)
            {
                return ScriptLanguage::PROJECT_ORDER[idx];
            }
        }
        for res in &self.resources {
            if let Some((_, ext)) = res.path.rsplit_once('.') {
                if ext.eq_ignore_ascii_case("ts")
                    || ext.eq_ignore_ascii_case("mts")
                    || ext.eq_ignore_ascii_case("cts")
                    || ext.eq_ignore_ascii_case("tsx")
                {
                    return ScriptLanguage::TypeScript;
                }
                if ext.eq_ignore_ascii_case("js")
                    || ext.eq_ignore_ascii_case("mjs")
                    || ext.eq_ignore_ascii_case("cjs")
                    || ext.eq_ignore_ascii_case("jsx")
                {
                    return ScriptLanguage::JavaScript;
                }
                if ext.eq_ignore_ascii_case("as") {
                    return ScriptLanguage::ActionScript2;
                }
            }
        }
        ScriptLanguage::ActionScript3
    }

    /// Effective project script language (`script_language` when set, else `infer_script_language()`).
    pub fn effective_script_language(&self) -> ScriptLanguage {
        self.script_language
            .unwrap_or_else(|| self.infer_script_language())
    }

    /// Compile/publish disposition of `script_lang` under `proj_lang` and `also_compile_compat`.
    pub fn script_disposition_for(
        &self,
        proj_lang: ScriptLanguage,
        also_compile_compat: bool,
        script_lang: ScriptLanguage,
    ) -> ScriptDisposition {
        if script_lang == proj_lang {
            ScriptDisposition::CompiledPrimary
        } else if also_compile_compat && proj_lang.compatible_language() == Some(script_lang) {
            ScriptDisposition::CompiledCompatibleWithWarning
        } else {
            ScriptDisposition::SkippedForeign
        }
    }

    /// Count every `SourceUnit` and every non-empty `FrameScript` / `ObjectScript` whose language
    /// differs from `proj_lang`, partitioned by `also_compile_compat`.
    pub fn foreign_script_counts_for(
        &self,
        proj_lang: ScriptLanguage,
        also_compile_compat: bool,
    ) -> ForeignScriptCounts {
        let mut compiled_with_warning = 0usize;
        let mut skipped = 0usize;
        let mut record = |lang: ScriptLanguage| match self.script_disposition_for(
            proj_lang,
            also_compile_compat,
            lang,
        ) {
            ScriptDisposition::CompiledPrimary => {}
            ScriptDisposition::CompiledCompatibleWithWarning => compiled_with_warning += 1,
            ScriptDisposition::SkippedForeign => skipped += 1,
        };
        for unit in &self.sources {
            record(unit.language);
        }
        for symbol in &self.symbols {
            for fs in &symbol.timeline.scripts {
                if !fs.script.source.trim().is_empty() {
                    record(fs.script.language);
                }
            }
            for layer in &symbol.timeline.layers {
                for key in &layer.keyframes {
                    for el in &key.elements {
                        for os in &el.scripts {
                            if !os.script.source.trim().is_empty() {
                                record(os.script.language);
                            }
                        }
                    }
                }
            }
        }
        ForeignScriptCounts {
            compiled_with_warning,
            skipped,
            compatible_language: proj_lang.compatible_language(),
        }
    }

    /// Borrow `self` when `script_language` is already set, or materialize a copy with
    /// `script_language = Some(self.infer_script_language())` and `format_version >= 6`.
    pub fn with_resolved_script_language(&self) -> std::borrow::Cow<'_, Self> {
        if self.script_language.is_some() {
            std::borrow::Cow::Borrowed(self)
        } else {
            let mut resolved = self.clone();
            resolved.script_language = Some(self.infer_script_language());
            resolved.upgrade_format_for_features();
            std::borrow::Cow::Owned(resolved)
        }
    }

    pub fn has_program(&self) -> bool {
        !self.sources.is_empty()
            || self.document_class.is_some()
            || self
                .symbols
                .iter()
                .any(|symbol| symbol.class_name.is_some() || symbol.linkage_id.is_some())
    }

    /// Old documents remain version 1 until project-level code is authored.
    pub fn enable_program(&mut self) {
        self.format_version = self.format_version.max(2);
    }

    pub fn symbol(&self, id: &str) -> Option<&Symbol> {
        self.symbols.iter().find(|s| s.id == id)
    }
    pub fn symbol_mut(&mut self, id: &str) -> Option<&mut Symbol> {
        self.symbols.iter_mut().find(|s| s.id == id)
    }
    pub fn resource(&self, id: &str) -> Option<&crate::ResourceUnit> {
        self.resources.iter().find(|r| r.id == id)
    }
    pub fn resource_mut(&mut self, id: &str) -> Option<&mut crate::ResourceUnit> {
        self.resources.iter_mut().find(|r| r.id == id)
    }
    pub fn collect_external_video_assets(&self) -> Vec<crate::ExternalVideoAsset> {
        crate::collect_external_video_assets(self)
    }
    pub fn video_manifest_entries(&self) -> Vec<crate::VideoManifestEntry> {
        crate::video_manifest_entries(self)
    }
    pub fn strip_non_embedded_video_bytes(&mut self) -> Vec<crate::ExternalVideoAsset> {
        crate::strip_non_embedded_video_bytes(self)
    }

    pub const SWATCHES_RESOURCE_PATH: &'static str = "palette/swatches.json";

    /// Document-specific custom colour swatches stored portably in the project.
    pub fn custom_swatches(&self) -> Vec<Color> {
        let Some(unit) = self
            .resources
            .iter()
            .find(|r| r.path.eq_ignore_ascii_case(Self::SWATCHES_RESOURCE_PATH))
        else {
            return Vec::new();
        };
        let Ok(bytes) = unit.decoded_bytes() else {
            return Vec::new();
        };
        serde_json::from_slice::<Vec<Color>>(&bytes).unwrap_or_default()
    }

    /// Persist document-specific custom colour swatches in the project.
    pub fn set_custom_swatches(&mut self, swatches: &[Color]) {
        if swatches.is_empty() {
            self.resources
                .retain(|r| !r.path.eq_ignore_ascii_case(Self::SWATCHES_RESOURCE_PATH));
            return;
        }
        let Ok(bytes) = serde_json::to_vec(swatches) else {
            return;
        };
        let existing_id = self
            .resources
            .iter()
            .find(|r| r.path.eq_ignore_ascii_case(Self::SWATCHES_RESOURCE_PATH))
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("resource"));
        let Ok(unit) = crate::ResourceUnit::from_bytes(
            existing_id,
            Self::SWATCHES_RESOURCE_PATH,
            "application/json",
            &bytes,
        ) else {
            return;
        };
        if let Some(slot) = self
            .resources
            .iter_mut()
            .find(|r| r.path.eq_ignore_ascii_case(Self::SWATCHES_RESOURCE_PATH))
        {
            *slot = unit;
        } else {
            self.resources.push(unit);
        }
        self.format_version = self.format_version.max(3);
    }

    /// Collect every occupied document identity across `self` (root, scenes, symbols, layers,
    /// groups, elements, sources, resources, swatches, and vector styles) for collision-free
    /// synthetic ID allocation (`ED-44`).
    #[must_use]
    pub fn collect_all_ids(&self) -> std::collections::HashSet<Id> {
        let mut ids = std::collections::HashSet::new();
        ids.insert(self.root.clone());
        ids.extend(self.scenes.iter().cloned());
        for sym in &self.symbols {
            ids.insert(sym.id.clone());
            for layer in &sym.timeline.layers {
                ids.insert(layer.id.clone());
                for grp in &layer.properties.groups {
                    ids.insert(grp.id.clone());
                }
                for key in &layer.keyframes {
                    for el in &key.elements {
                        ids.insert(el.id.clone());
                    }
                    for marker in &key.markers {
                        ids.insert(marker.id.clone());
                    }
                    for arm in &key.ik_armatures {
                        ids.insert(arm.id.clone());
                        for bone in &arm.bones {
                            ids.insert(bone.id.clone());
                        }
                    }
                }
            }
        }
        for src in &self.sources {
            ids.insert(src.id.clone());
        }
        for res in &self.resources {
            ids.insert(res.id.clone());
        }
        ids
    }

    pub const GLOBAL_SWATCHES_RESOURCE_PATH: &'static str = "palette/global_swatches.json";
    pub const VECTOR_STYLES_RESOURCE_PATH: &'static str = "palette/vector_styles.json";
    pub const DOCUMENT_ACCESSIBILITY_RESOURCE_PATH: &'static str = "accessibility/document.json";
    pub const SHARED_LIBRARIES_RESOURCE_PATH: &'static str = "library/shared_libraries.json";
    pub const PUBLISH_SETTINGS_RESOURCE_PATH: &'static str = "publish/settings.json";
    pub const PUBLISH_PROFILES_RESOURCE_PATH: &'static str = "publish/profiles.json";
    pub const FONTS_METADATA_RESOURCE_PATH: &'static str = "neoflash/fonts.json";
    pub const FONT_EMBEDDING_RESOURCE_PATH: &'static str = "fonts/embedding.json";

    /// Returns `true` when `path` is a reserved internal NeoFlash document metadata or provenance
    /// sidecar path (`ED-43`).
    pub fn is_reserved_internal_resource_path(path: &str) -> bool {
        is_reserved_internal_resource_path(path)
    }

    /// Returns `true` when `res` is an internal NeoFlash document metadata or provenance
    /// sidecar rather than a user-imported media/data asset.
    pub fn is_internal_metadata_resource(res: &crate::ResourceUnit) -> bool {
        is_reserved_internal_resource_path(&res.path)
    }

    /// Shared Library linkage entries stored portably in the project (`T-128`).
    pub fn shared_libraries(&self) -> Vec<SharedLibraryLinkage> {
        let Some(unit) = self.resources.iter().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::SHARED_LIBRARIES_RESOURCE_PATH)
        }) else {
            return Vec::new();
        };
        let Ok(bytes) = unit.decoded_bytes() else {
            return Vec::new();
        };
        serde_json::from_slice::<Vec<SharedLibraryLinkage>>(&bytes).unwrap_or_default()
    }

    /// Shared Library linkage metadata for `symbol_id` (`T-128`).
    pub fn shared_library(&self, symbol_id: &str) -> Option<SharedLibraryLinkage> {
        self.shared_libraries()
            .into_iter()
            .find(|entry| entry.symbol_id == symbol_id)
    }

    /// Set or clear Shared Library linkage metadata for `symbol_id` (`T-128`).
    pub fn set_shared_library(&mut self, symbol_id: &str, linkage: Option<SharedLibraryLinkage>) {
        let mut entries = self.shared_libraries();
        entries.retain(|entry| entry.symbol_id != symbol_id);
        if let Some(mut item) = linkage {
            item.symbol_id = symbol_id.to_owned();
            entries.push(item);
        }
        if entries.is_empty() {
            self.resources.retain(|r| {
                !r.path
                    .eq_ignore_ascii_case(Self::SHARED_LIBRARIES_RESOURCE_PATH)
            });
            return;
        }
        let Ok(bytes) = serde_json::to_vec(&entries) else {
            return;
        };
        let existing_id = self
            .resources
            .iter()
            .find(|r| {
                r.path
                    .eq_ignore_ascii_case(Self::SHARED_LIBRARIES_RESOURCE_PATH)
            })
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("resource"));
        let Ok(unit) = crate::ResourceUnit::from_bytes(
            existing_id,
            Self::SHARED_LIBRARIES_RESOURCE_PATH,
            "application/json",
            &bytes,
        ) else {
            return;
        };
        if let Some(slot) = self.resources.iter_mut().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::SHARED_LIBRARIES_RESOURCE_PATH)
        }) {
            *slot = unit;
        } else {
            self.resources.push(unit);
        }
        self.format_version = self.format_version.max(3);
    }

    /// Synchronize imported Shared Library symbols in `self` from `donor` (`T-128`, `T-231`).
    ///
    /// Matches symbols with `import_for_runtime == true` against exported symbols in `donor`
    /// (by `linkage_id` or `name`), updating the local symbol's `kind`, `timeline`, and
    /// non-colliding `class_name` while preserving its local `id` so existing instances remain
    /// valid, and transitively importing any nested sub-symbols, resources, global swatches, and
    /// vector styles with collision-safe IDs and paths.
    pub fn resolve_shared_library_symbols(&mut self, donor: &Project) -> usize {
        self.resolve_shared_library_symbols_inner(donor, |_| true, false, true)
    }

    /// Synchronize imported Shared Library symbols in `self` from `donor` with an explicit
    /// recipient-URL predicate `donor_source_match` and `only_auto_update` gate (`ED-45`).
    pub fn resolve_shared_library_symbols_filtered<F>(
        &mut self,
        donor: &Project,
        mut donor_source_match: F,
        only_auto_update: bool,
    ) -> usize
    where
        F: FnMut(&SharedLibraryLinkage) -> bool,
    {
        self.resolve_shared_library_symbols_inner(
            donor,
            &mut donor_source_match,
            only_auto_update,
            false,
        )
    }

    /// Synchronize only `always_update == true` Shared Library symbols whose `url` strictly
    /// matches `donor_identity` (or the donor symbol's exported `SharedLibraryLinkage.url` when
    /// `donor_identity` is `None`, `ED-45`).
    pub fn sync_shared_library_for_open(
        &mut self,
        donor: &Project,
        donor_identity: Option<&str>,
    ) -> usize {
        if let Some(donor_id) = donor_identity {
            let norm_donor = normalize_shared_library_url(donor_id);
            if norm_donor.is_empty() {
                return 0;
            }
            self.resolve_shared_library_symbols_inner(
                donor,
                |entry| {
                    let norm_entry = normalize_shared_library_url(&entry.url);
                    !norm_entry.is_empty() && norm_entry == norm_donor
                },
                true,
                false,
            )
        } else {
            let donor_exports = donor.shared_libraries();
            self.resolve_shared_library_symbols_inner(
                donor,
                |entry| {
                    let norm_entry = normalize_shared_library_url(&entry.url);
                    !norm_entry.is_empty()
                        && donor_exports.iter().any(|de| {
                            de.export_for_runtime
                                && !de.url.trim().is_empty()
                                && normalize_shared_library_url(&de.url) == norm_entry
                        })
                },
                true,
                true,
            )
        }
    }

    fn resolve_shared_library_symbols_inner<F>(
        &mut self,
        donor: &Project,
        mut donor_source_match: F,
        only_auto_update: bool,
        check_donor_export_url_mismatch: bool,
    ) -> usize
    where
        F: FnMut(&SharedLibraryLinkage) -> bool,
    {
        use std::collections::{BTreeMap, HashMap, HashSet};

        let imports: Vec<SharedLibraryLinkage> = self
            .shared_libraries()
            .into_iter()
            .filter(|entry| {
                entry.import_for_runtime
                    && (!only_auto_update || entry.always_update)
                    && donor_source_match(entry)
            })
            .collect();
        if imports.is_empty() {
            return 0;
        }
        let donor_exports = donor.shared_libraries();
        let mut matched_roots: Vec<(Id, Symbol)> = Vec::new();
        for import_entry in imports {
            let Some(local_sym) = self
                .symbols
                .iter()
                .find(|s| s.id == import_entry.symbol_id)
                .cloned()
            else {
                continue;
            };
            if self.is_scene(&local_sym.id) {
                continue;
            }
            let norm_import_url = normalize_shared_library_url(&import_entry.url);
            let donor_sym = donor
                .symbols
                .iter()
                .find(|ds| {
                    if donor.is_scene(&ds.id) {
                        return false;
                    }
                    let matching_export = donor_exports
                        .iter()
                        .find(|de| de.symbol_id == ds.id && de.export_for_runtime);
                    let is_exported = matching_export.is_some() || ds.linkage_id.is_some();
                    if !is_exported {
                        return false;
                    }
                    if check_donor_export_url_mismatch
                        && !norm_import_url.is_empty()
                        && let Some(de) = matching_export
                    {
                        let norm_de_url = normalize_shared_library_url(&de.url);
                        if !norm_de_url.is_empty() && norm_de_url != norm_import_url {
                            return false;
                        }
                    }
                    if let (Some(l_link), Some(d_link)) =
                        (local_sym.linkage_id.as_deref(), ds.linkage_id.as_deref())
                        && l_link == d_link
                    {
                        return true;
                    }
                    ds.name == local_sym.name
                        || ds.linkage_id.as_deref() == Some(local_sym.name.as_str())
                })
                .cloned();
            if let Some(ds) = donor_sym
                && !matched_roots.iter().any(|(lid, _)| lid == &local_sym.id)
            {
                matched_roots.push((local_sym.id, ds));
            }
        }
        if matched_roots.is_empty() {
            return 0;
        }

        // Collect transitive symbol, resource, swatch, and style dependencies in `donor`.
        let mut sym_map: BTreeMap<Id, Id> = BTreeMap::new();
        for (local_id, donor_sym) in &matched_roots {
            sym_map.insert(donor_sym.id.clone(), local_id.clone());
        }
        let mut visited_donor_syms: HashSet<Id> = HashSet::new();
        let mut extra_donor_syms: Vec<Symbol> = Vec::new();
        let mut needed_resources: Vec<Id> = Vec::new();
        let mut seen_resources: HashSet<Id> = HashSet::new();
        let mut needed_swatches: Vec<Id> = Vec::new();
        let mut seen_swatches: HashSet<Id> = HashSet::new();
        let mut needed_styles: Vec<Id> = Vec::new();
        let mut seen_styles: HashSet<Id> = HashSet::new();

        let mut stack: Vec<Symbol> = matched_roots.iter().map(|(_, ds)| ds.clone()).collect();
        while let Some(curr) = stack.pop() {
            if !visited_donor_syms.insert(curr.id.clone()) {
                continue;
            }
            if !matched_roots.iter().any(|(_, ds)| ds.id == curr.id) {
                extra_donor_syms.push(curr.clone());
            }
            for layer in &curr.timeline.layers {
                for kf in &layer.keyframes {
                    if let Some(snd) = &kf.sound
                        && seen_resources.insert(snd.resource.clone())
                    {
                        needed_resources.push(snd.resource.clone());
                    }
                    if let Some(vid) = &kf.video
                        && seen_resources.insert(vid.resource.clone())
                    {
                        needed_resources.push(vid.resource.clone());
                    }
                    for bf in &kf.bitmap_fills {
                        if seen_resources.insert(bf.resource_id.clone()) {
                            needed_resources.push(bf.resource_id.clone());
                        }
                    }
                    for app in &kf.appearances {
                        for sw in app.fill_swatch_id.iter().chain(app.stroke_swatch_id.iter()) {
                            if seen_swatches.insert(sw.clone()) {
                                needed_swatches.push(sw.clone());
                            }
                        }
                        if let Some(st) = &app.style_id
                            && seen_styles.insert(st.clone())
                        {
                            needed_styles.push(st.clone());
                        }
                        for entry in &app.entries {
                            let sw_opt = match entry {
                                AppearancePaintEntry::Fill { swatch_id, .. }
                                | AppearancePaintEntry::Stroke { swatch_id, .. } => swatch_id,
                            };
                            if let Some(sw) = sw_opt
                                && seen_swatches.insert(sw.clone())
                            {
                                needed_swatches.push(sw.clone());
                            }
                        }
                    }
                    for el in &kf.elements {
                        match &el.kind {
                            ElementKind::Instance { symbol_id, .. } => {
                                if !donor.is_scene(symbol_id)
                                    && let Some(child_sym) = donor.symbol(symbol_id)
                                {
                                    stack.push(child_sym.clone());
                                }
                            }
                            ElementKind::Bitmap { resource_id, .. }
                                if seen_resources.insert(resource_id.clone()) =>
                            {
                                needed_resources.push(resource_id.clone());
                            }
                            _ => {}
                        }
                    }
                }
            }
        }

        // Determine target IDs for nested helper symbols (reusing previously synced helpers when
        // name + kind match, and never overwriting unrelated local symbols).
        let mut replaced_symbol_ids: HashSet<Id> =
            matched_roots.iter().map(|(lid, _)| lid.clone()).collect();
        for helper in &extra_donor_syms {
            if sym_map.contains_key(&helper.id) {
                continue;
            }
            let shared_candidate = format!("shared-{}", helper.id);
            let reusable = self
                .symbols
                .iter()
                .find(|s| {
                    !self.is_scene(&s.id)
                        && !replaced_symbol_ids.contains(&s.id)
                        && (s.id == helper.id || s.id == shared_candidate)
                        && s.name == helper.name
                        && s.kind == helper.kind
                })
                .map(|s| s.id.clone());
            if let Some(existing_id) = reusable {
                replaced_symbol_ids.insert(existing_id.clone());
                sym_map.insert(helper.id.clone(), existing_id);
            }
        }

        // Collect occupied IDs across `self`, excluding internal timeline IDs of symbols whose
        // timelines are about to be replaced.
        let mut occupied_ids: HashSet<Id> = HashSet::new();
        occupied_ids.insert(self.root.clone());
        occupied_ids.extend(self.scenes.iter().cloned());
        for sym in &self.symbols {
            occupied_ids.insert(sym.id.clone());
            if !replaced_symbol_ids.contains(&sym.id) {
                for layer in &sym.timeline.layers {
                    occupied_ids.insert(layer.id.clone());
                    for g in &layer.properties.groups {
                        occupied_ids.insert(g.id.clone());
                    }
                    for kf in &layer.keyframes {
                        for el in &kf.elements {
                            occupied_ids.insert(el.id.clone());
                        }
                    }
                }
            }
        }
        for res in &self.resources {
            occupied_ids.insert(res.id.clone());
        }
        for sw in self.global_swatches() {
            occupied_ids.insert(sw.id);
        }
        for st in self.vector_styles() {
            occupied_ids.insert(st.id);
        }

        let alloc_id = |prefix: &str, preferred: Option<&str>, occupied: &mut HashSet<Id>| -> Id {
            if let Some(pref) = preferred
                && !pref.is_empty()
                && occupied.insert(pref.to_owned())
            {
                return pref.to_owned();
            }
            let stem = preferred.filter(|p| !p.is_empty()).unwrap_or(prefix);
            let first = format!("shared-{stem}");
            if occupied.insert(first.clone()) {
                return first;
            }
            let mut n = 2usize;
            loop {
                let cand = format!("shared-{stem}-{n}");
                if occupied.insert(cand.clone()) {
                    return cand;
                }
                n += 1;
            }
        };

        for helper in &extra_donor_syms {
            if !sym_map.contains_key(&helper.id) {
                let target_id = alloc_id("sym", Some(&helper.id), &mut occupied_ids);
                sym_map.insert(helper.id.clone(), target_id);
            }
        }

        // Import/deduplicate referenced resources.
        let mut occupied_paths: HashSet<String> = self
            .resources
            .iter()
            .map(|r| r.path.to_ascii_lowercase())
            .collect();
        let mut res_map: BTreeMap<Id, Id> = BTreeMap::new();
        for res_id in &needed_resources {
            let Some(donor_res) = donor.resources.iter().find(|r| r.id == *res_id) else {
                continue;
            };
            if donor_res
                .path
                .eq_ignore_ascii_case(Self::SHARED_LIBRARIES_RESOURCE_PATH)
            {
                continue;
            }
            if let Some(existing) = self.resources.iter().find(|r| {
                r.media_type == donor_res.media_type && r.data_base64 == donor_res.data_base64
            }) {
                res_map.insert(res_id.clone(), existing.id.clone());
                continue;
            }
            let new_id = alloc_id("res", Some(&donor_res.id), &mut occupied_ids);
            let new_path = if occupied_paths.insert(donor_res.path.to_ascii_lowercase()) {
                donor_res.path.clone()
            } else {
                let (stem, ext) = match donor_res.path.rsplit_once('.') {
                    Some((s, e)) => (s, format!(".{e}")),
                    None => (donor_res.path.as_str(), String::new()),
                };
                let mut candidate_path = format!("{stem}-{new_id}{ext}");
                let mut n = 2usize;
                while !occupied_paths.insert(candidate_path.to_ascii_lowercase()) {
                    candidate_path = format!("{stem}-{new_id}-{n}{ext}");
                    n += 1;
                }
                candidate_path
            };
            let mut imported = donor_res.clone();
            imported.id = new_id.clone();
            imported.path = new_path;
            self.resources.push(imported);
            res_map.insert(res_id.clone(), new_id);
        }

        // Import/deduplicate referenced global swatches and vector styles.
        let mut swatch_map: HashMap<Id, Id> = HashMap::new();
        if !needed_swatches.is_empty() {
            let donor_swatches = donor.global_swatches();
            let mut local_swatches = self.global_swatches();
            let mut changed_swatches = false;
            for sw_id in &needed_swatches {
                let Some(dsw) = donor_swatches.iter().find(|s| s.id == *sw_id) else {
                    continue;
                };
                if let Some(existing) = local_swatches
                    .iter()
                    .find(|s| s.name == dsw.name && s.color == dsw.color)
                {
                    swatch_map.insert(sw_id.clone(), existing.id.clone());
                    continue;
                }
                let new_id = alloc_id("swatch", Some(sw_id), &mut occupied_ids);
                let mut copy = dsw.clone();
                copy.id = new_id.clone();
                local_swatches.push(copy);
                swatch_map.insert(sw_id.clone(), new_id);
                changed_swatches = true;
            }
            if changed_swatches {
                self.set_global_swatches(&local_swatches);
            }
        }

        let mut style_map: HashMap<Id, Id> = HashMap::new();
        if !needed_styles.is_empty() {
            let donor_styles = donor.vector_styles();
            let mut local_styles = self.vector_styles();
            let mut changed_styles = false;
            for st_id in &needed_styles {
                let Some(dst) = donor_styles.iter().find(|s| s.id == *st_id) else {
                    continue;
                };
                if let Some(existing) = local_styles.iter().find(|s| s == &dst) {
                    style_map.insert(st_id.clone(), existing.id.clone());
                    continue;
                }
                let new_id = alloc_id("style", Some(st_id), &mut occupied_ids);
                let mut copy = dst.clone();
                copy.id = new_id.clone();
                local_styles.push(copy);
                style_map.insert(st_id.clone(), new_id);
                changed_styles = true;
            }
            if changed_styles {
                self.set_vector_styles(&local_styles);
            }
        }

        let remap_timeline = |mut tl: Timeline,
                              occupied: &mut HashSet<Id>,
                              sym_map: &BTreeMap<Id, Id>,
                              res_map: &BTreeMap<Id, Id>,
                              swatch_map: &HashMap<Id, Id>,
                              style_map: &HashMap<Id, Id>|
         -> Timeline {
            let mut layer_map: HashMap<Id, Id> = HashMap::with_capacity(tl.layers.len());
            for layer in &tl.layers {
                let next_lid = alloc_id("layer", Some(&layer.id), occupied);
                layer_map.insert(layer.id.clone(), next_lid);
            }
            for layer in &mut tl.layers {
                let mut elem_map: HashMap<Id, Id> = HashMap::new();
                for kf in &layer.keyframes {
                    for el in &kf.elements {
                        elem_map
                            .entry(el.id.clone())
                            .or_insert_with(|| alloc_id("object", Some(&el.id), occupied));
                    }
                    for arm in &kf.ik_armatures {
                        elem_map
                            .entry(arm.id.clone())
                            .or_insert_with(|| alloc_id("ik", Some(&arm.id), occupied));
                        for bone in &arm.bones {
                            elem_map
                                .entry(bone.id.clone())
                                .or_insert_with(|| alloc_id("bone", Some(&bone.id), occupied));
                        }
                    }
                }
                if let Some(lid) = layer_map.get(&layer.id) {
                    layer.id = lid.clone();
                }
                layer.properties.parent = layer
                    .properties
                    .parent
                    .as_ref()
                    .and_then(|id| layer_map.get(id).cloned());
                layer.properties.mask = layer
                    .properties
                    .mask
                    .as_ref()
                    .and_then(|id| layer_map.get(id).cloned());
                layer.properties.motion_guide = layer
                    .properties
                    .motion_guide
                    .as_ref()
                    .and_then(|id| layer_map.get(id).cloned());
                layer.properties.linked_layer = layer
                    .properties
                    .linked_layer
                    .as_ref()
                    .and_then(|id| layer_map.get(id).cloned());
                for group in &mut layer.properties.groups {
                    group.id = alloc_id("group", Some(&group.id), occupied);
                    for member in &mut group.members {
                        if let Some(eid) = elem_map.get(member) {
                            *member = eid.clone();
                        }
                    }
                }
                for kf in &mut layer.keyframes {
                    kf.remap_all_ids(&elem_map, Some(sym_map), Some(res_map));
                    for app in &mut kf.appearances {
                        if let Some(sw) = &mut app.fill_swatch_id
                            && let Some(mapped) = swatch_map.get(sw)
                        {
                            *sw = mapped.clone();
                        }
                        if let Some(sw) = &mut app.stroke_swatch_id
                            && let Some(mapped) = swatch_map.get(sw)
                        {
                            *sw = mapped.clone();
                        }
                        if let Some(st) = &mut app.style_id
                            && let Some(mapped) = style_map.get(st)
                        {
                            *st = mapped.clone();
                        }
                        for entry in &mut app.entries {
                            let sw_opt = match entry {
                                AppearancePaintEntry::Fill { swatch_id, .. }
                                | AppearancePaintEntry::Stroke { swatch_id, .. } => swatch_id,
                            };
                            if let Some(sw) = sw_opt
                                && let Some(mapped) = swatch_map.get(sw)
                            {
                                *sw = mapped.clone();
                            }
                        }
                    }
                }
            }
            for script in &mut tl.scripts {
                if let Some(lid) = &mut script.layer
                    && let Some(mapped) = layer_map.get(lid)
                {
                    *lid = mapped.clone();
                }
            }
            tl
        };

        let mut occupied_linkages: HashSet<String> = self
            .symbols
            .iter()
            .filter_map(|s| s.linkage_id.clone())
            .collect();
        let mut occupied_classes: HashSet<String> = self
            .symbols
            .iter()
            .filter_map(|s| s.class_name.clone())
            .collect();

        // Install or update nested helper symbols first so root symbol references validate cleanly.
        for helper in extra_donor_syms.into_iter().rev() {
            let Some(target_id) = sym_map.get(&helper.id).cloned() else {
                continue;
            };
            let remapped_tl = remap_timeline(
                helper.timeline.clone(),
                &mut occupied_ids,
                &sym_map,
                &res_map,
                &swatch_map,
                &style_map,
            );
            if let Some(existing) = self.symbols.iter_mut().find(|s| s.id == target_id) {
                existing.kind = helper.kind;
                existing.timeline = remapped_tl;
            } else {
                let mut imported = helper;
                imported.id = target_id;
                imported.timeline = remapped_tl;
                if let Some(link) = &imported.linkage_id
                    && !occupied_linkages.insert(link.clone())
                {
                    imported.linkage_id = None;
                }
                if let Some(cls) = &imported.class_name
                    && !occupied_classes.insert(cls.clone())
                {
                    imported.class_name = None;
                }
                if !imported.folder.is_empty() {
                    let _ = self.add_library_folder(&imported.folder);
                }
                self.symbols.push(imported);
            }
        }

        // Update matched root symbols while preserving their local symbol IDs.
        let mut updated = 0usize;
        for (local_id, donor_sym) in matched_roots {
            let remapped_tl = remap_timeline(
                donor_sym.timeline,
                &mut occupied_ids,
                &sym_map,
                &res_map,
                &swatch_map,
                &style_map,
            );
            let class_taken_elsewhere = donor_sym.class_name.as_ref().is_some_and(|cls| {
                self.symbols
                    .iter()
                    .any(|s| s.id != local_id && s.class_name.as_ref() == Some(cls))
            });
            if let Some(target_sym) = self.symbols.iter_mut().find(|s| s.id == local_id) {
                target_sym.kind = donor_sym.kind;
                target_sym.timeline = remapped_tl;
                if let Some(cls) = donor_sym.class_name
                    && !class_taken_elsewhere
                {
                    occupied_classes.insert(cls.clone());
                    target_sym.class_name = Some(cls);
                }
                updated += 1;
            }
        }
        if updated > 0 {
            self.format_version = self.format_version.max(donor.format_version).max(3);
            self.upgrade_format_for_features();
        }
        updated
    }

    /// Document-level accessibility settings (auto-label, title, description, reading order, `T-117`).
    pub fn document_accessibility(&self) -> crate::DocumentAccessibility {
        let Some(unit) = self.resources.iter().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::DOCUMENT_ACCESSIBILITY_RESOURCE_PATH)
        }) else {
            return crate::DocumentAccessibility::default();
        };
        let Ok(bytes) = unit.decoded_bytes() else {
            return crate::DocumentAccessibility::default();
        };
        serde_json::from_slice::<crate::DocumentAccessibility>(&bytes).unwrap_or_default()
    }

    /// Persist document-level accessibility settings in the project (`T-117`).
    pub fn set_document_accessibility(&mut self, doc_acc: &crate::DocumentAccessibility) {
        if doc_acc.is_default() {
            self.resources.retain(|r| {
                !r.path
                    .eq_ignore_ascii_case(Self::DOCUMENT_ACCESSIBILITY_RESOURCE_PATH)
            });
            return;
        }
        let Ok(bytes) = serde_json::to_vec(doc_acc) else {
            return;
        };
        let existing_id = self
            .resources
            .iter()
            .find(|r| {
                r.path
                    .eq_ignore_ascii_case(Self::DOCUMENT_ACCESSIBILITY_RESOURCE_PATH)
            })
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("resource"));
        let Ok(unit) = crate::ResourceUnit::from_bytes(
            existing_id,
            Self::DOCUMENT_ACCESSIBILITY_RESOURCE_PATH,
            "application/json",
            &bytes,
        ) else {
            return;
        };
        if let Some(slot) = self.resources.iter_mut().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::DOCUMENT_ACCESSIBILITY_RESOURCE_PATH)
        }) {
            *slot = unit;
        } else {
            self.resources.push(unit);
        }
        self.format_version = self.format_version.max(3);
    }

    /// Document-level HTML5 publish settings (`render_mode`, `breakpoints`, `T-307`).
    pub fn publish_settings(&self) -> PublishSettings {
        let Some(unit) = self.resources.iter().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::PUBLISH_SETTINGS_RESOURCE_PATH)
        }) else {
            return PublishSettings::default();
        };
        let Ok(bytes) = unit.decoded_bytes() else {
            return PublishSettings::default();
        };
        serde_json::from_slice::<PublishSettings>(&bytes).unwrap_or_default()
    }

    /// Persist document-level HTML5 publish settings (`T-307`).
    /// Removes the internal resource when settings equal [`PublishSettings::default`] so default
    /// Canvas documents remain byte-for-byte compatible.
    pub fn set_publish_settings(&mut self, settings: &PublishSettings) {
        let prev_saved_ver = self
            .resources
            .iter()
            .find(|r| {
                r.path
                    .eq_ignore_ascii_case(Self::PUBLISH_SETTINGS_RESOURCE_PATH)
            })
            .and_then(|r| r.decoded_bytes().ok())
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.get("prev_format_version")?.as_u64())
            .map(|v| v as u32);

        if settings.is_default() {
            self.resources.retain(|r| {
                !r.path
                    .eq_ignore_ascii_case(Self::PUBLISH_SETTINGS_RESOURCE_PATH)
            });
            if let Some(prev) = prev_saved_ver
                && self.resources.is_empty()
                && self.format_version == 3
            {
                self.format_version = prev;
            }
            return;
        }
        let Ok(mut val) = serde_json::to_value(settings) else {
            return;
        };
        if let Some(prev) =
            prev_saved_ver.or_else(|| (self.format_version < 3).then_some(self.format_version))
            && let Some(obj) = val.as_object_mut()
        {
            obj.insert("prev_format_version".into(), serde_json::Value::from(prev));
        }
        let Ok(bytes) = serde_json::to_vec(&val) else {
            return;
        };
        let existing_id = self
            .resources
            .iter()
            .find(|r| {
                r.path
                    .eq_ignore_ascii_case(Self::PUBLISH_SETTINGS_RESOURCE_PATH)
            })
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("resource"));
        let Ok(unit) = crate::ResourceUnit::from_bytes(
            existing_id,
            Self::PUBLISH_SETTINGS_RESOURCE_PATH,
            "application/json",
            &bytes,
        ) else {
            return;
        };
        if let Some(slot) = self.resources.iter_mut().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::PUBLISH_SETTINGS_RESOURCE_PATH)
        }) {
            *slot = unit;
        } else {
            self.resources.push(unit);
        }
        self.format_version = self.format_version.max(3);
    }

    /// Resolved HTML5 stage rendering mode stored on this document (`Canvas` default, `T-307`).
    pub fn html_render_mode(&self) -> HtmlRenderMode {
        self.publish_settings().render_mode
    }

    /// Set the document's HTML5 stage rendering mode (`Canvas` or `Dom`, `T-307`).
    pub fn set_html_render_mode(&mut self, render_mode: HtmlRenderMode) {
        let mut settings = self.publish_settings();
        settings.render_mode = render_mode;
        self.set_publish_settings(&settings);
    }

    /// Whether this document opted into large `.nflash` bundle resource limits (`128 MiB` per
    /// resource, `512 MiB` total resources, `4096` resources, serialized as `NFLASHB1` when
    /// exceeding inline JSON limits, `T-471`).
    pub fn is_large_bundle(&self) -> bool {
        self.publish_settings().large_bundle
    }

    /// Enable or disable large `.nflash` bundle resource limits on this document (`T-471`).
    pub fn set_large_bundle(&mut self, large_bundle: bool) {
        let mut settings = self.publish_settings();
        settings.large_bundle = large_bundle;
        self.set_publish_settings(&settings);
    }

    /// Document-level named global colour swatches linked to elements (T-114).
    pub fn global_swatches(&self) -> Vec<GlobalSwatch> {
        let Some(unit) = self.resources.iter().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::GLOBAL_SWATCHES_RESOURCE_PATH)
        }) else {
            return Vec::new();
        };
        let Ok(bytes) = unit.decoded_bytes() else {
            return Vec::new();
        };
        serde_json::from_slice::<Vec<GlobalSwatch>>(&bytes).unwrap_or_default()
    }

    /// Persist named global colour swatches in the project (T-114).
    pub fn set_global_swatches(&mut self, swatches: &[GlobalSwatch]) {
        if swatches.is_empty() {
            self.resources.retain(|r| {
                !r.path
                    .eq_ignore_ascii_case(Self::GLOBAL_SWATCHES_RESOURCE_PATH)
            });
            return;
        }
        let Ok(bytes) = serde_json::to_vec(swatches) else {
            return;
        };
        let existing_id = self
            .resources
            .iter()
            .find(|r| {
                r.path
                    .eq_ignore_ascii_case(Self::GLOBAL_SWATCHES_RESOURCE_PATH)
            })
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("resource"));
        let Ok(unit) = crate::ResourceUnit::from_bytes(
            existing_id,
            Self::GLOBAL_SWATCHES_RESOURCE_PATH,
            "application/json",
            &bytes,
        ) else {
            return;
        };
        if let Some(slot) = self.resources.iter_mut().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::GLOBAL_SWATCHES_RESOURCE_PATH)
        }) {
            *slot = unit;
        } else {
            self.resources.push(unit);
        }
        self.format_version = self.format_version.max(3);
    }

    /// Update a global swatch's colour and propagate the change to all elements and appearance stacks linked to `swatch_id` (T-114).
    pub fn update_global_swatch_color(&mut self, swatch_id: &str, new_color: Color) -> usize {
        let mut swatches = self.global_swatches();
        if let Some(sw) = swatches.iter_mut().find(|s| s.id == swatch_id) {
            sw.color = new_color;
        } else {
            swatches.push(GlobalSwatch {
                id: swatch_id.to_owned(),
                name: swatch_id.to_owned(),
                color: new_color,
            });
        }
        self.set_global_swatches(&swatches);
        let mut updated = 0usize;
        for symbol in &mut self.symbols {
            for layer in &mut symbol.timeline.layers {
                for key in &mut layer.keyframes {
                    for app in &mut key.appearances {
                        let fill_linked = app.fill_swatch_id.as_deref() == Some(swatch_id);
                        let stroke_linked = app.stroke_swatch_id.as_deref() == Some(swatch_id);
                        if (fill_linked || stroke_linked)
                            && let Some(el) =
                                key.elements.iter_mut().find(|e| e.id == app.element_id)
                        {
                            match &mut el.kind {
                                ElementKind::Rectangle { fill, stroke, .. }
                                | ElementKind::Ellipse { fill, stroke, .. }
                                | ElementKind::Path { fill, stroke, .. }
                                | ElementKind::PaintedPath { fill, stroke, .. } => {
                                    if fill_linked {
                                        *fill = new_color;
                                        updated += 1;
                                    }
                                    if stroke_linked {
                                        *stroke = new_color;
                                        updated += 1;
                                    }
                                }
                                ElementKind::Text { color, .. } if fill_linked => {
                                    *color = new_color;
                                    updated += 1;
                                }
                                _ => {}
                            }
                        }
                        for entry in &mut app.entries {
                            match entry {
                                AppearancePaintEntry::Fill {
                                    color,
                                    swatch_id: sid,
                                    ..
                                }
                                | AppearancePaintEntry::Stroke {
                                    color,
                                    swatch_id: sid,
                                    ..
                                } if sid.as_deref() == Some(swatch_id) => {
                                    *color = new_color;
                                    updated += 1;
                                }
                                _ => {}
                            }
                        }
                    }
                }
            }
        }
        updated
    }

    /// Document-level reusable vector styles (T-114).
    pub fn vector_styles(&self) -> Vec<VectorStyle> {
        let Some(unit) = self.resources.iter().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::VECTOR_STYLES_RESOURCE_PATH)
        }) else {
            return Vec::new();
        };
        let Ok(bytes) = unit.decoded_bytes() else {
            return Vec::new();
        };
        serde_json::from_slice::<Vec<VectorStyle>>(&bytes).unwrap_or_default()
    }

    /// Persist reusable vector styles in the project (T-114).
    pub fn set_vector_styles(&mut self, styles: &[VectorStyle]) {
        if styles.is_empty() {
            self.resources.retain(|r| {
                !r.path
                    .eq_ignore_ascii_case(Self::VECTOR_STYLES_RESOURCE_PATH)
            });
            return;
        }
        let Ok(bytes) = serde_json::to_vec(styles) else {
            return;
        };
        let existing_id = self
            .resources
            .iter()
            .find(|r| {
                r.path
                    .eq_ignore_ascii_case(Self::VECTOR_STYLES_RESOURCE_PATH)
            })
            .map(|r| r.id.clone())
            .unwrap_or_else(|| new_id("resource"));
        let Ok(unit) = crate::ResourceUnit::from_bytes(
            existing_id,
            Self::VECTOR_STYLES_RESOURCE_PATH,
            "application/json",
            &bytes,
        ) else {
            return;
        };
        if let Some(slot) = self.resources.iter_mut().find(|r| {
            r.path
                .eq_ignore_ascii_case(Self::VECTOR_STYLES_RESOURCE_PATH)
        }) {
            *slot = unit;
        } else {
            self.resources.push(unit);
        }
        self.format_version = self.format_version.max(3);
    }

    /// Propagate a named `VectorStyle` to all elements linked to `style_id` across the project (T-114).
    pub fn apply_vector_style_to_project(&mut self, style_id: &str) -> usize {
        let Some(style) = self.vector_styles().into_iter().find(|s| s.id == style_id) else {
            return 0;
        };
        let mut count = 0usize;
        for symbol in &mut self.symbols {
            for layer in &mut symbol.timeline.layers {
                for key in &mut layer.keyframes {
                    for app in &mut key.appearances {
                        if app.style_id.as_deref() == Some(style_id) {
                            style.apply_to_appearance(app);
                            if let Some(el) =
                                key.elements.iter_mut().find(|e| e.id == app.element_id)
                                && style.apply_to_element(el)
                            {
                                count += 1;
                            }
                        }
                    }
                }
            }
        }
        count
    }
}

impl Layer {
    pub fn published_visible(&self) -> bool {
        self.visible || self.properties.publish_when_hidden
    }

    /// Property keyframes left outside a motion tween by an edit become ordinary
    /// keyframes holding their stored pose (they then start their own span).
    pub fn normalize_motion_keys(&mut self) {
        self.keyframes.sort_by_key(|key| key.frame);
        let mut in_motion = false;
        let mut motion_ids = HashSet::new();
        for key in &mut self.keyframes {
            if key.keyed_properties.is_some() && !in_motion {
                key.keyed_properties = None;
                key.motion_keys = None;
            }
            if !(key.tween.is_some() && key.tween_kind == TweenKind::Shape) {
                key.shape_hints.clear();
            }
            if key.keyed_properties.is_none() {
                in_motion = key.tween.is_some() && key.tween_kind == TweenKind::Motion;
                let in_classic = key.tween.is_some() && key.tween_kind == TweenKind::Classic;
                key.motion_keys = None;
                key.roving = false;
                motion_ids.clear();
                if in_motion {
                    motion_ids.extend(key.elements.iter().map(|element| element.id.clone()));
                    key.motion_tracks
                        .retain(|track| motion_ids.contains(&track.element_id));
                } else {
                    key.motion_tracks.clear();
                }
                if !in_motion {
                    key.property_eases.clear();
                    key.motion_path = None;
                    if !in_classic {
                        key.sync_symbols = false;
                        key.snap_to_guide = false;
                    }
                }
                if !in_classic {
                    key.classic_rotate_turns = 0;
                    key.classic_rotate_dir = ClassicRotateDirection::Auto;
                }
                if !in_classic && !in_motion {
                    key.tween_scale = true;
                }
            } else {
                key.motion_tracks.clear();
                key.property_eases.clear();
                key.motion_path = None;
                key.sync_symbols = false;
                key.snap_to_guide = false;
                key.classic_rotate_turns = 0;
                key.classic_rotate_dir = ClassicRotateDirection::Auto;
                key.tween_scale = true;
                if let Some(keys) = &mut key.motion_keys {
                    let placed: HashSet<_> = key
                        .elements
                        .iter()
                        .map(|element| element.id.as_str())
                        .collect();
                    for object_key in keys.iter_mut() {
                        object_key.properties = TweenProperty::ALL
                            .into_iter()
                            .filter(|property| object_key.properties.contains(property))
                            .collect();
                        if !object_key.properties.contains(&TweenProperty::X)
                            && !object_key.properties.contains(&TweenProperty::Y)
                        {
                            object_key.roving = false;
                        }
                    }
                    keys.retain(|object_key| {
                        !object_key.properties.is_empty()
                            && motion_ids.contains(&object_key.element_id)
                            && placed.contains(object_key.element_id.as_str())
                    });
                    key.roving = false;
                    key.sync_motion_key_union();
                } else {
                    let has_pos = key.keyed_properties.as_ref().is_some_and(|props| {
                        props.contains(&TweenProperty::X) || props.contains(&TweenProperty::Y)
                    });
                    if !has_pos {
                        key.roving = false;
                    }
                }
            }
        }
    }
    pub fn key_at(&self, frame: u32) -> Option<&Keyframe> {
        if self.properties.end_frame.is_some_and(|end| frame >= end) {
            return None;
        }
        self.keyframes
            .iter()
            .filter(|k| k.frame <= frame)
            .max_by_key(|k| k.frame)
    }
    pub fn key_at_mut(&mut self, frame: u32) -> Option<&mut Keyframe> {
        if self.properties.end_frame.is_some_and(|end| frame >= end) {
            return None;
        }
        self.keyframes
            .iter_mut()
            .filter(|k| k.frame <= frame)
            .max_by_key(|k| k.frame)
    }

    /// Bake all IK armatures across `start_frame..=end_frame` into ordinary keyframes with solved bone transforms (T-113).
    pub fn bake_ik_span_to_keyframes(&mut self, start_frame: u32, end_frame: u32) -> usize {
        self.bake_ik_span_to_keyframes_at_fps(start_frame, end_frame, 24.0)
    }

    /// Bake IK armatures using the document frame rate for property-expression evaluation.
    pub fn bake_ik_span_to_keyframes_at_fps(
        &mut self,
        start_frame: u32,
        end_frame: u32,
        fps: f64,
    ) -> usize {
        if end_frame < start_frame {
            return 0;
        }
        let mut sampled_frames = Vec::new();
        for f in start_frame..=end_frame {
            let elements = crate::evaluate::sample_layer_at_fps(self, f, fps);
            sampled_frames.push((f, elements));
        }
        let mut baked = 0usize;
        for (f, elements) in sampled_frames {
            if let Some(existing) = self.keyframes.iter_mut().find(|k| k.frame == f) {
                existing.elements = elements;
                existing.tween = None;
                existing.keyed_properties = None;
                existing.ik_armatures.clear();
                existing.ik_joint_specs.clear();
                existing.ik_skins.clear();
            } else {
                self.keyframes.push(Keyframe {
                    frame: f,
                    elements,
                    ..Default::default()
                });
            }
            baked += 1;
        }
        self.normalize_motion_keys();
        baked
    }
}

/// HTML5 stage rendering backend (`Canvas` default, `Dom` for websites and applications, `T-307`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HtmlRenderMode {
    /// Traditional Canvas 2D display-list rendering (default).
    #[default]
    Canvas,
    /// Interactive DOM stage backed by live HTML/SVG elements, two-way forms, and scoped `<canvas>` islands.
    Dom,
}

impl HtmlRenderMode {
    pub const ALL: [Self; 2] = [Self::Canvas, Self::Dom];

    pub const fn is_default(&self) -> bool {
        matches!(self, Self::Canvas)
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Canvas => "canvas",
            Self::Dom => "dom",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Canvas => "Canvas 2D",
            Self::Dom => "DOM (Websites & Apps)",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "canvas" | "canvas2d" | "canvas_2d" => Ok(Self::Canvas),
            "dom" | "html_dom" | "html-dom" => Ok(Self::Dom),
            other => Err(format!(
                "Unknown HTML5 render mode '{other}'. Use 'canvas' or 'dom'."
            )),
        }
    }
}

/// Responsive viewport breakpoint rule for HTML5 DOM/Canvas layout (`T-307`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishBreakpoint {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_height: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub align: Option<String>,
}

/// Portable document-level HTML5 & native target publish settings (`T-307`, `T-455`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishSettings {
    #[serde(default, skip_serializing_if = "HtmlRenderMode::is_default")]
    pub render_mode: HtmlRenderMode,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breakpoints: Vec<PublishBreakpoint>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub xcode_swift_target: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub large_bundle: bool,
}

impl PublishSettings {
    pub fn is_default(&self) -> bool {
        self.render_mode.is_default()
            && self.breakpoints.is_empty()
            && !self.xcode_swift_target
            && !self.large_bundle
    }
}

impl Project {
    /// Create a ready-to-build Xcode / Swift scene preset (`T-455`) with liquid-stage resizing
    /// on root Frame 0 and a self-documenting `SwiftHost.as` native bridge proxy contract.
    pub fn new_xcode_swift_scene(
        width: u32,
        height: u32,
        fps: u32,
        language: ScriptLanguage,
    ) -> Self {
        let lang = match language {
            ScriptLanguage::ActionScript2 => ScriptLanguage::ActionScript2,
            _ => ScriptLanguage::ActionScript3,
        };
        let safe_w = width.clamp(1, 65535);
        let safe_h = height.clamp(1, 65535);
        let safe_fps = fps.clamp(1, 1000);

        let mut project = Self::blank();
        project.name = "Untitled Xcode Scene".into();
        project.width = safe_w;
        project.height = safe_h;
        project.fps = safe_fps;
        project.script_language = Some(lang);
        project.set_publish_settings(&PublishSettings {
            xcode_swift_target: true,
            ..Default::default()
        });

        let swift_host_source = match lang {
            ScriptLanguage::ActionScript2 => [
                "// SwiftHost.as — Native Xcode / Swift Proxy Contract [Experimental]",
                "// 1) Static methods in SwiftHost (and direct SwiftHost.<fn> / fscommand / ExternalInterface.call proxies) generate empty stubs on @MainActor protocol SwiftHostProtocol in Xcode (App/AppSwiftHost.swift).",
                "// 2) Bodies inside SwiftHost.as execute as local mocks during Test Movie in NeoFlash and are stripped on Xcode export.",
                "// 3) Parameters and return types must use portable data types (int, uint, Number, Boolean, String, Array, Object).",
                "class SwiftHost {",
                "    public static function notifySceneReady(width:Number, height:Number):Void {",
                "        trace(\"[SwiftHost Mock] notifySceneReady(\" + width + \", \" + height + \")\");",
                "    }",
                "",
                "    public static function hapticImpact(style:String):Void {",
                "        trace(\"[SwiftHost Mock] hapticImpact(\" + style + \")\");",
                "    }",
                "}",
                "",
            ]
            .join("\n"),
            _ => [
                "// SwiftHost.as — Native Xcode / Swift Proxy Contract [Experimental]",
                "// 1) Static methods in SwiftHost (and direct SwiftHost.<fn> / fscommand / ExternalInterface.call proxies) generate empty stubs on @MainActor protocol SwiftHostProtocol in Xcode (App/AppSwiftHost.swift).",
                "// 2) Bodies inside SwiftHost.as execute as local mocks during Test Movie in NeoFlash and are stripped on Xcode export.",
                "// 3) Parameters and return types must use portable data types (int, uint, Number, Boolean, String, Array, Object).",
                "package {",
                "    public class SwiftHost {",
                "        public static function notifySceneReady(width:Number, height:Number):void {",
                "            trace(\"[SwiftHost Mock] notifySceneReady(\" + width + \", \" + height + \")\");",
                "        }",
                "",
                "        public static function hapticImpact(style:String):void {",
                "            trace(\"[SwiftHost Mock] hapticImpact(\" + style + \")\");",
                "        }",
                "    }",
                "}",
                "",
            ]
            .join("\n"),
        };

        project.sources.push(SourceUnit {
            id: new_id("source"),
            path: "SwiftHost.as".into(),
            language: lang,
            source: swift_host_source,
        });

        let frame0_source = match lang {
            ScriptLanguage::ActionScript2 => format!(
                "Stage.scaleMode = \"noScale\";\n\
Stage.align = \"TL\";\n\
\n\
var designWidth:Number = {safe_w};\n\
var designHeight:Number = {safe_h};\n\
\n\
function relayout(w:Number, h:Number):Void {{\n\
    var scaleFactor:Number = Math.min(w / designWidth, h / designHeight);\n\
    if (scaleFactor <= 0) {{\n\
        scaleFactor = 1;\n\
    }}\n\
}}\n\
\n\
this.onResize = function():Void {{\n\
    relayout(Stage.width, Stage.height);\n\
}};\n\
Stage.addListener(this);\n\
\n\
var initialWidth:Number = Stage.width > 0 ? Stage.width : designWidth;\n\
var initialHeight:Number = Stage.height > 0 ? Stage.height : designHeight;\n\
relayout(initialWidth, initialHeight);\n\
SwiftHost.notifySceneReady(initialWidth, initialHeight);\n"
            ),
            _ => format!(
                "import flash.events.Event;\n\
\n\
var designWidth:Number = {safe_w};\n\
var designHeight:Number = {safe_h};\n\
\n\
function relayout(w:Number, h:Number):void {{\n\
    var scaleFactor:Number = Math.min(w / designWidth, h / designHeight);\n\
    if (scaleFactor <= 0) {{\n\
        scaleFactor = 1;\n\
    }}\n\
}}\n\
\n\
function onStageResize(event:Event):void {{\n\
    if (stage != null) {{\n\
        relayout(stage.stageWidth, stage.stageHeight);\n\
    }}\n\
}}\n\
\n\
if (stage != null) {{\n\
    stage.scaleMode = \"noScale\";\n\
    stage.align = \"TL\";\n\
    stage.addEventListener(Event.RESIZE, onStageResize);\n\
    relayout(stage.stageWidth, stage.stageHeight);\n\
    SwiftHost.notifySceneReady(stage.stageWidth, stage.stageHeight);\n\
}} else {{\n\
    relayout(designWidth, designHeight);\n\
    SwiftHost.notifySceneReady(designWidth, designHeight);\n\
}}\n"
            ),
        };

        let root_id = project.root.clone();
        if let Some(root_sym) = project.symbol_mut(&root_id) {
            let layer0_id = root_sym.timeline.layers.first().map(|l| l.id.clone());
            root_sym.timeline.scripts.push(FrameScript {
                layer: layer0_id,
                frame: 0,
                script: Script {
                    language: lang,
                    source: frame0_source,
                },
            });
        }

        project.enable_program();
        project.upgrade_format_for_features();
        project
    }
}

/// Returns `true` when `path` is a reserved internal NeoFlash document metadata or provenance
/// sidecar path (`ED-43`).
#[must_use]
pub fn is_reserved_internal_resource_path(path: &str) -> bool {
    let normalized_cow: std::borrow::Cow<'_, str> = if path.contains('\\') {
        std::borrow::Cow::Owned(path.replace('\\', "/"))
    } else {
        std::borrow::Cow::Borrowed(path)
    };
    let p = normalized_cow.trim().trim_start_matches('/');
    p.eq_ignore_ascii_case(Project::SWATCHES_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::GLOBAL_SWATCHES_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::VECTOR_STYLES_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::DOCUMENT_ACCESSIBILITY_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::SHARED_LIBRARIES_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::PUBLISH_SETTINGS_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::PUBLISH_PROFILES_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::FONTS_METADATA_RESOURCE_PATH)
        || p.eq_ignore_ascii_case(Project::FONT_EMBEDDING_RESOURCE_PATH)
        || p.get(..9)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("neoflash/"))
}

/// Canonicalize a Shared Library `url` / identity string for deterministic source matching (`ED-45`).
#[must_use]
pub fn normalize_shared_library_url(url: &str) -> String {
    let trimmed = url.trim().replace('\\', "/");
    if trimmed.is_empty() {
        return String::new();
    }
    if let Some((scheme, rest)) = trimmed.split_once("://") {
        let mut parts: Vec<&str> = Vec::new();
        for seg in rest.split('/') {
            if seg.is_empty() || seg == "." {
                continue;
            }
            parts.push(seg);
        }
        return format!("{}://{}", scheme.to_ascii_lowercase(), parts.join("/")).to_lowercase();
    }
    let leading_slash = trimmed.starts_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        parts.push(seg);
    }
    let joined = parts.join("/");
    if leading_slash && !joined.is_empty() {
        format!("/{joined}").to_lowercase()
    } else {
        joined.to_lowercase()
    }
}

/// Reserve `preferred` if unused (and `<= 256` bytes without NUL), otherwise append a numeric
/// suffix (`-2`, `-3`, …) to produce a unique, valid document identity (`ED-44`).
pub fn reserve_synthetic_id(occupied: &mut std::collections::HashSet<Id>, preferred: Id) -> Id {
    if !preferred.is_empty()
        && preferred.len() <= 256
        && !preferred.contains('\0')
        && occupied.insert(preferred.clone())
    {
        return preferred;
    }
    let base: String = preferred.chars().filter(|&c| c != '\0').take(240).collect();
    let stem = if base.is_empty() {
        "element"
    } else {
        base.as_str()
    };
    for suffix in 2_u32.. {
        let candidate = format!("{stem}-{suffix}");
        if candidate.len() <= 256 && occupied.insert(candidate.clone()) {
            return candidate;
        }
    }
    unreachable!("bounded document identity space always leaves a free synthetic ID")
}

#[cfg(test)]
mod xcode_swift_scene_tests {
    use super::*;

    #[test]
    fn default_publish_settings_omit_xcode_swift_target_resource() {
        let mut p = Project::blank();
        assert!(!p.publish_settings().xcode_swift_target);
        assert!(PublishSettings::default().is_default());
        let before = p.to_json().expect("valid blank project");
        p.set_publish_settings(&PublishSettings::default());
        let after = p.to_json().expect("valid blank project");
        assert_eq!(before, after);
    }

    #[test]
    fn new_xcode_swift_scene_as3_and_as2_validate_and_round_trip() {
        for (input_lang, expected_lang) in [
            (ScriptLanguage::ActionScript3, ScriptLanguage::ActionScript3),
            (ScriptLanguage::ActionScript2, ScriptLanguage::ActionScript2),
            (ScriptLanguage::JavaScript, ScriptLanguage::ActionScript3),
        ] {
            let scene = Project::new_xcode_swift_scene(393, 852, 60, input_lang);
            scene.validate().expect("xcode swift scene must validate");
            assert_eq!(scene.name, "Untitled Xcode Scene");
            assert_eq!(scene.width, 393);
            assert_eq!(scene.height, 852);
            assert_eq!(scene.fps, 60);
            assert_eq!(scene.script_language, Some(expected_lang));
            assert!(scene.publish_settings().xcode_swift_target);

            let host_unit = scene
                .sources
                .iter()
                .find(|u| u.path == "SwiftHost.as")
                .expect("SwiftHost.as source unit");
            assert_eq!(host_unit.language, expected_lang);
            assert!(
                host_unit
                    .source
                    .contains("@MainActor protocol SwiftHostProtocol")
            );
            assert!(host_unit.source.contains("notifySceneReady"));
            assert!(host_unit.source.contains("hapticImpact"));
            assert!(host_unit.source.contains("[SwiftHost Mock]"));

            let root = scene.symbol(&scene.root).expect("root symbol");
            assert_eq!(root.timeline.scripts.len(), 1);
            let fs = &root.timeline.scripts[0];
            assert_eq!(fs.frame, 0);
            assert_eq!(
                fs.layer.as_deref(),
                Some(root.timeline.layers[0].id.as_str())
            );
            assert_eq!(fs.script.language, expected_lang);
            assert!(fs.script.source.contains("noScale"));
            assert!(fs.script.source.contains("TL"));
            assert!(fs.script.source.contains("function relayout"));
            assert!(fs.script.source.contains("SwiftHost.notifySceneReady"));

            let json = scene.to_json().expect("serialize");
            let loaded = Project::from_json(&json).expect("deserialize");
            assert_eq!(loaded, scene);
            assert!(loaded.publish_settings().xcode_swift_target);
        }
    }
}
