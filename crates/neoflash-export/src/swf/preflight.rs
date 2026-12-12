//! SWF compatibility preflight diagnostics (`preflight_swf_publish`).

use super::*;

mod structure;

fn as3_spec_extends_target(
    spec: &AbcClassSpec,
    known: &BTreeMap<String, AbcClassSpec>,
    target_pkg: &str,
    target_name: &str,
) -> bool {
    let mut cur = spec;
    for _ in 0..32 {
        if cur.super_pkg == target_pkg && cur.super_name == target_name {
            return true;
        }
        let sup_qname = if cur.super_pkg.is_empty() {
            cur.super_name.clone()
        } else {
            format!("{}.{}", cur.super_pkg, cur.super_name)
        };
        if let Some(next) = known.get(&sup_qname) {
            cur = next;
        } else if let Some(next) = known.values().find(|c| c.class_name == cur.super_name) {
            cur = next;
        } else {
            break;
        }
    }
    false
}

fn arity_compatible(
    impl_min: usize,
    impl_max: Option<usize>,
    req_min: usize,
    req_max: Option<usize>,
) -> bool {
    impl_min <= req_min
        && match (impl_max, req_max) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(im), Some(rm)) => im >= rm,
        }
}

fn format_arity_range(min_arity: usize, max_arity: Option<usize>) -> String {
    match max_arity {
        None => format!("{min_arity}.."),
        Some(mx) if mx == min_arity => format!("{min_arity}"),
        Some(mx) => format!("{min_arity}..={mx}"),
    }
}

fn collect_required_interface_methods(
    iface_qname: &str,
    known: &BTreeMap<String, AbcClassSpec>,
    out: &mut Vec<(String, AbcMethodMeta)>,
    seen: &mut HashSet<String>,
) {
    if !seen.insert(iface_qname.to_owned()) {
        return;
    }
    let Some(ispec) = known.get(iface_qname) else {
        return;
    };
    if !ispec.is_interface {
        return;
    }
    for (m_name, _, m_meta) in &ispec.interface_methods {
        if !out.iter().any(|(n, _)| n == m_name) {
            out.push((m_name.clone(), m_meta.clone()));
        }
    }
    for (spkg, sname) in &ispec.interfaces {
        let sq = if spkg.is_empty() {
            sname.clone()
        } else {
            format!("{spkg}.{sname}")
        };
        collect_required_interface_methods(&sq, known, out, seen);
    }
}

fn validate_as3_oop_hierarchy(
    raw_known: &BTreeMap<String, AbcClassSpec>,
    source_loc_by_qname: &BTreeMap<String, String>,
    report: &mut FlaCompatibilityReport,
) {
    let resolved_specs =
        order_and_resolve_abc_classes(&raw_known.values().cloned().collect::<Vec<_>>());
    let mut known_resolved = BTreeMap::new();
    for s in resolved_specs {
        let qn = if s.pkg.is_empty() {
            s.class_name.clone()
        } else {
            format!("{}.{}", s.pkg, s.class_name)
        };
        known_resolved.insert(qn, s);
    }
    let known = &known_resolved;

    for qname in raw_known.keys() {
        let Some(spec) = known.get(qname) else {
            continue;
        };
        let loc = source_loc_by_qname
            .get(qname)
            .cloned()
            .unwrap_or_else(|| format!("class:{qname}"));
        if spec.is_interface {
            for (ipkg, iname) in &spec.interfaces {
                let iqname = if ipkg.is_empty() {
                    iname.clone()
                } else {
                    format!("{ipkg}.{iname}")
                };
                if iqname == *qname {
                    report.push(
                        "swf_as3_cyclic_inheritance",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        loc.clone(),
                        format!("AS3 interface '{qname}' cannot extend itself."),
                    );
                } else if let Some(target) = known.get(&iqname)
                    && !target.is_interface
                {
                    report.push(
                        "swf_as3_interface_extends_class",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        loc.clone(),
                        format!(
                            "AS3 interface '{qname}' cannot extend non-interface class '{iqname}'."
                        ),
                    );
                }
            }
            continue;
        }

        let mut cur = spec;
        let mut chain_seen = HashSet::new();
        chain_seen.insert(qname.clone());
        let mut all_public_methods: HashMap<String, AbcMethodMeta> = HashMap::new();
        let mut ancestor_public_methods: HashMap<String, (String, AbcMethodMeta)> = HashMap::new();
        let mut reaches_builtin_display = false;
        let mut is_self = true;
        let cur_qname_fn = |c: &AbcClassSpec| -> String {
            if c.pkg.is_empty() {
                c.class_name.clone()
            } else {
                format!("{}.{}", c.pkg, c.class_name)
            }
        };
        loop {
            let cur_qn = cur_qname_fn(cur);
            for (m_name, _, _) in &cur.extra_methods {
                let meta = cur.method_meta.get(m_name).cloned().unwrap_or_default();
                if meta.is_private {
                    continue;
                }
                all_public_methods
                    .entry(m_name.clone())
                    .or_insert_with(|| meta.clone());
                if !is_self {
                    ancestor_public_methods
                        .entry(m_name.clone())
                        .or_insert_with(|| (cur_qn.clone(), meta));
                }
            }
            is_self = false;
            if cur.super_name.is_empty() || (cur.super_pkg.is_empty() && cur.super_name == "Object")
            {
                break;
            }
            let sqname = if cur.super_pkg.is_empty() {
                cur.super_name.clone()
            } else {
                format!("{}.{}", cur.super_pkg, cur.super_name)
            };
            if !chain_seen.insert(sqname.clone()) {
                report.push(
                    "swf_as3_cyclic_inheritance",
                    FlaCompatibilityCategory::Scripts,
                    FlaCompatibilityStatus::Blocking,
                    loc.clone(),
                    format!("Cyclic AS3 inheritance detected involving class '{qname}'."),
                );
                break;
            }
            if let Some(sup_spec) = known.get(&sqname) {
                if sup_spec.is_interface {
                    report.push(
                        "swf_as3_class_extends_interface",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        loc.clone(),
                        format!(
                            "AS3 class '{qname}' cannot use 'extends' with interface '{sqname}'; use 'implements' instead."
                        ),
                    );
                    break;
                }
                cur = sup_spec;
            } else {
                reaches_builtin_display = true;
                break;
            }
        }

        for (m_name, _, _) in &spec.extra_methods {
            let meta = spec.method_meta.get(m_name).cloned().unwrap_or_default();
            if meta.is_private {
                continue;
            }
            if let Some((anc_qn, anc_meta)) = ancestor_public_methods.get(m_name) {
                if !meta.is_override {
                    report.push(
                        "swf_as3_missing_override",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        loc.clone(),
                        format!(
                            "AS3 method '{qname}.{m_name}' overrides '{anc_qn}.{m_name}' and must be declared with 'override'."
                        ),
                    );
                }
                if !arity_compatible(
                    meta.min_arity,
                    meta.max_arity,
                    anc_meta.min_arity,
                    anc_meta.max_arity,
                ) {
                    report.push(
                        "swf_as3_incompatible_method_arity",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        loc.clone(),
                        format!(
                            "AS3 override '{qname}.{m_name}' accepts {} argument(s), incompatible with base method '{anc_qn}.{m_name}' ({} argument(s)).",
                            format_arity_range(meta.min_arity, meta.max_arity),
                            format_arity_range(anc_meta.min_arity, anc_meta.max_arity),
                        ),
                    );
                }
            } else if meta.is_override && !reaches_builtin_display {
                let builtin_object_method = matches!(
                    m_name.as_str(),
                    "toString"
                        | "valueOf"
                        | "hasOwnProperty"
                        | "isPrototypeOf"
                        | "propertyIsEnumerable"
                );
                if !builtin_object_method {
                    report.push(
                        "swf_as3_invalid_override",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        loc.clone(),
                        format!(
                            "AS3 method '{qname}.{m_name}' is marked 'override' but no inherited method '{m_name}' exists on its superclass chain."
                        ),
                    );
                }
            }
        }

        for (ipkg, iname) in &spec.interfaces {
            let iqname = if ipkg.is_empty() {
                iname.clone()
            } else {
                format!("{ipkg}.{iname}")
            };
            if let Some(iface_spec) = known.get(&iqname) {
                if !iface_spec.is_interface {
                    report.push(
                        "swf_as3_implements_non_interface",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        loc.clone(),
                        format!(
                            "AS3 class '{qname}' cannot use 'implements' with non-interface class '{iqname}'."
                        ),
                    );
                } else {
                    let mut req_methods = Vec::new();
                    let mut seen_ifaces = HashSet::new();
                    collect_required_interface_methods(
                        &iqname,
                        known,
                        &mut req_methods,
                        &mut seen_ifaces,
                    );
                    for (req_m, req_meta) in req_methods {
                        let inherited_builtin = (reaches_builtin_display
                            && is_avm2_inherited_builtin_member(&req_m))
                            || matches!(
                                req_m.as_str(),
                                "toString"
                                    | "valueOf"
                                    | "hasOwnProperty"
                                    | "isPrototypeOf"
                                    | "propertyIsEnumerable"
                                    | "setPropertyIsEnumerable"
                            );
                        if let Some(impl_meta) = all_public_methods.get(&req_m) {
                            if !arity_compatible(
                                impl_meta.min_arity,
                                impl_meta.max_arity,
                                req_meta.min_arity,
                                req_meta.max_arity,
                            ) {
                                report.push(
                                    "swf_as3_incompatible_method_arity",
                                    FlaCompatibilityCategory::Scripts,
                                    FlaCompatibilityStatus::Blocking,
                                    loc.clone(),
                                    format!(
                                        "AS3 class '{qname}' method '{req_m}' accepts {} argument(s), incompatible with interface '{iqname}.{req_m}' ({} argument(s)).",
                                        format_arity_range(impl_meta.min_arity, impl_meta.max_arity),
                                        format_arity_range(req_meta.min_arity, req_meta.max_arity),
                                    ),
                                );
                            }
                        } else if !inherited_builtin {
                            report.push(
                                "swf_as3_unimplemented_interface_method",
                                FlaCompatibilityCategory::Scripts,
                                FlaCompatibilityStatus::Blocking,
                                loc.clone(),
                                format!(
                                    "AS3 class '{qname}' implements '{iqname}' but does not implement required method '{req_m}'."
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
}

#[must_use]
pub(super) fn preflight_swf_publish_inner(
    project: &Project,
    options: &SwfPublishOptions,
    strict: bool,
) -> FlaCompatibilityReport {
    let video_plan = embedded_video::VideoPlan::prepare(project);
    preflight_swf_publish_inner_with_prepared(project, options, strict, None, &video_plan)
}

#[must_use]
pub(super) fn preflight_swf_publish_inner_with_prepared(
    project: &Project,
    options: &SwfPublishOptions,
    strict: bool,
    prepared_opt: Option<&PreparedSwfProjectScripts>,
    video_plan: &embedded_video::VideoPlan,
) -> FlaCompatibilityReport {
    let equivalent_fla_profile = match options.profile {
        SwfPublishProfile::FlashPlayer8Avm1 => FlaTargetProfile::LegacyFlash8,
        SwfPublishProfile::FlashPlayer9Avm2 => FlaTargetProfile::LegacyFlashCS4,
        SwfPublishProfile::FlashPlayer10Avm2 => FlaTargetProfile::FlashCS6,
    };
    let mut report = FlaCompatibilityReport::new(equivalent_fla_profile);
    structure::check(project, &mut report);
    if report.has_blocking() {
        return report;
    }
    let published_project_cow = crate::strip_skipped_foreign_scripts(project);

    // 1. Document settings & scenes
    if let Err(message) = movie_settings::validate(&options.movie) {
        report.push(
            "swf_movie_settings_invalid",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Blocking,
            "SwfPublishOptions.movie",
            message,
        );
    }
    let effective_swf_version = options.effective_swf_version();
    if effective_swf_version < options.profile.swf_version() {
        report.push(
            "swf_version_override_below_profile",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Blocking,
            "SwfPublishOptions.swf_version_override",
            format!(
                "SWF version override {} is older than {:?} (minimum SWF version {}).",
                effective_swf_version,
                options.profile,
                options.profile.swf_version()
            ),
        );
    } else if options.compression == SwfCompression::LzmaZws && effective_swf_version < 13 {
        report.push(
            "swf_lzma_version_mismatch",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Blocking,
            "SwfPublishOptions.compression",
            format!(
                "LZMA (ZWS) compression requires SWF version 13 or later (Flash Player 11.4+), which is incompatible with {:?} (SWF version {}). Choose Deflate (CWS), Uncompressed (FWS), or set swf_version_override >= 13.",
                options.profile, effective_swf_version
            ),
        );
    } else if !(1..=65535).contains(&project.width) || !(1..=65535).contains(&project.height) {
        report.push(
            "swf_stage_size_limit",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Blocking,
            "project.stage",
            format!(
                "Set stage width and height between 1 and 65535 pixels (got {} × {}).",
                project.width, project.height
            ),
        );
    } else {
        report.push(
            "swf_document_header",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Exact,
            format!("project:{}", project.name),
            format!(
                "SWF v{} header {}x{} px ({}x{} twips), profile {:?} ({:?}).",
                effective_swf_version,
                project.width,
                project.height,
                project.width.saturating_mul(20),
                project.height.saturating_mul(20),
                options.profile,
                options.compression
            ),
        );
    }
    if !(1..=255).contains(&project.fps) {
        report.push(
            "swf_frame_rate_limit",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Blocking,
            format!("project:{}", project.name),
            format!(
                "Project frame rate is {} fps; this SWF writer can represent integer frame rates from 1 through 255 without changing playback speed.",
                project.fps
            ),
        );
    } else {
        report.push(
            "swf_frame_rate_exact",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Exact,
            "Project.fps",
            format!("Frame rate {} fps is represented exactly.", project.fps),
        );
    }

    if project.scenes.len() > 1 {
        report.push(
            "swf_scenes_flattened",
            FlaCompatibilityCategory::Scenes,
            FlaCompatibilityStatus::Converted,
            "project.scenes",
            format!(
                "{} scenes are flattened into the root SWF timeline and indexed via DefineSceneAndFrameLabelData.",
                project.scenes.len()
            ),
        );
    }

    let (flattened_project, _) = flatten_scenes_with_ranges(project);
    let root_has_timeline = flattened_project
        .symbol(&flattened_project.root)
        .is_some_and(|root| {
            if project.scenes.len() > 1
                && let Err(issue) = avm2_events::check_layout(&root.timeline, options)
            {
                push_swf_layout_issue(&mut report, "project.scenes".to_owned(), true, issue);
            }
            root.timeline.frame_count > 1
                || root
                    .timeline
                    .scripts
                    .iter()
                    .any(|s| s.script.language == ScriptLanguage::ActionScript3)
        });

    let (used_bitmaps, used_sounds, avm1_linked_resources) =
        used_swf_media_resources(published_project_cow.as_ref(), options);
    let mut used_avm1_linkages: BTreeMap<String, String> = BTreeMap::new();
    for resource in project
        .resources
        .iter()
        .filter(|resource| avm1_linked_resources.contains(&resource.id))
    {
        let location = format!("resource:{}", resource.id);
        for alias in swf_resource_linkage_aliases(resource) {
            if let Some(previous) = used_avm1_linkages.insert(alias.clone(), location.clone()) {
                report.push(
                    "swf_duplicate_linkage_id",
                    FlaCompatibilityCategory::SymbolsAndLibrary,
                    FlaCompatibilityStatus::Blocking,
                    location.clone(),
                    format!(
                        "AVM1 library-media linkage alias '{alias}' is ambiguous (already used at {previous}). Rename the resource ID or file stem before publishing."
                    ),
                );
            }
        }
    }
    if let Some(quality) = options.movie.jpeg_quality
        && !(1..=100).contains(&quality)
    {
        report.push(
            "swf_jpeg_quality",
            FlaCompatibilityCategory::DocumentSettings,
            FlaCompatibilityStatus::Blocking,
            "SwfPublishOptions.movie.jpeg_quality",
            format!("Set movie JPEG quality between 1 and 100 (got {quality})."),
        );
    }
    for resource_id in used_bitmaps {
        let location = format!("resource:{resource_id}");
        let Some(resource) = project.resource(&resource_id) else {
            report.push(
                "swf_bitmap_resource_missing",
                FlaCompatibilityCategory::MediaAndSound,
                FlaCompatibilityStatus::Blocking,
                location,
                format!("Placed bitmap references missing resource '{resource_id}'."),
            );
            continue;
        };
        match resource.decode_image() {
            Ok(_) => {
                let (code, status, encoding) = match jpeg::encoding(resource, &options.movie) {
                    jpeg::Encoding::Lossless => (
                        "swf_bitmap_lossless",
                        FlaCompatibilityStatus::Exact,
                        "DefineBitsLossless2".to_owned(),
                    ),
                    jpeg::Encoding::Original => (
                        "swf_bitmap_jpeg",
                        FlaCompatibilityStatus::Exact,
                        "DefineBitsJPEG2".to_owned(),
                    ),
                    jpeg::Encoding::Quality(quality) if !(1..=100).contains(&quality) => {
                        report.push(
                            "swf_jpeg_quality",
                            FlaCompatibilityCategory::MediaAndSound,
                            FlaCompatibilityStatus::Blocking,
                            location,
                            format!(
                                "Set JPEG quality for '{}' between 1 and 100 (got {quality}).",
                                resource.path
                            ),
                        );
                        continue;
                    }
                    jpeg::Encoding::Quality(quality) => (
                        "swf_bitmap_jpeg_reencoded",
                        FlaCompatibilityStatus::Converted,
                        format!("DefineBitsJPEG2 (re-encoded at JPEG quality {quality})"),
                    ),
                };
                report.push(
                    code,
                    FlaCompatibilityCategory::MediaAndSound,
                    status,
                    location,
                    format!(
                        "Bitmap '{}' embeds as {encoding}{}.",
                        resource.path,
                        if avm1_linked_resources.contains(&resource_id) {
                            format!(
                                " and exports AVM1 aliases [{}] for BitmapData.loadBitmap",
                                swf_resource_linkage_aliases(resource).join(", ")
                            )
                        } else {
                            String::new()
                        }
                    ),
                );
            }
            Err(error) => report.push(
                "swf_bitmap_data_unsupported",
                FlaCompatibilityCategory::MediaAndSound,
                FlaCompatibilityStatus::Blocking,
                location,
                format!("Bitmap '{}' cannot be decoded: {error}", resource.path),
            ),
        }
    }
    let mut converted_pcm_bytes = 0u64;
    let mut sound_info = BTreeMap::new();
    for (resource_id, usage) in used_sounds {
        let location = format!("resource:{resource_id}");
        let Some(resource) = project.resource(&resource_id) else {
            report.push(
                "swf_sound_resource_missing",
                FlaCompatibilityCategory::MediaAndSound,
                FlaCompatibilityStatus::Blocking,
                location,
                format!("SWF sound references missing resource '{resource_id}'."),
            );
            continue;
        };
        let is_supported_codec = resource.media_type.eq_ignore_ascii_case("audio/wav")
            || resource.media_type.eq_ignore_ascii_case("audio/x-wav")
            || resource.media_type.eq_ignore_ascii_case("audio/wave")
            || resource.media_type.eq_ignore_ascii_case("audio/mpeg")
            || resource.media_type.eq_ignore_ascii_case("audio/mp3");
        if !is_supported_codec {
            report.push(
                "swf_sound_codec_unsupported",
                FlaCompatibilityCategory::MediaAndSound,
                FlaCompatibilityStatus::Blocking,
                location,
                format!(
                    "Sound resource '{}' uses {}; this SWF writer currently embeds only proven PCM WAV and MP3 layouts. Convert it to a supported WAV or MP3 first.",
                    resource.path, resource.media_type
                ),
            );
            continue;
        }
        let Ok(raw) = resource.decoded_slice() else {
            report.push(
                "swf_sound_data_invalid",
                FlaCompatibilityCategory::MediaAndSound,
                FlaCompatibilityStatus::Blocking,
                location,
                format!(
                    "Sound resource '{}' has invalid resource data.",
                    resource.path
                ),
            );
            continue;
        };
        audio_settings::preflight(&mut report, &usage, &options.movie, &location, strict);
        let all_transcoded = audio_settings::all_transcoded(&usage, &options.movie);
        let mut mp3_frames = Vec::new();
        let analyzed = if usage.stream && options.movie.audio_stream == SwfAudioEncoding::Original {
            audio_settings::inspect_source(&resource.media_type, raw, false, |frame| {
                mp3_frames.push(frame)
            })
        } else if all_transcoded {
            audio_settings::inspect_source(&resource.media_type, raw, true, |_| {})
        } else {
            analyze_swf_sound_resource(&resource.media_type, raw)
        };
        match analyzed {
            Ok(info) => {
                sound_info.insert(resource_id.clone(), (info, mp3_frames));
                let decode_stream = usage.stream && options.movie.audio_stream != SwfAudioEncoding::Original;
                let decode_event = usage.event && options.movie.audio_event != SwfAudioEncoding::Original;
                if info.mp3 && (decode_stream || decode_event) {
                    // Decoded streams stay live together until all timelines
                    // are built. Event-only audio can be released immediately.
                    let decoded = audio_settings::decoded_mp3_bytes(&info);
                    if decode_stream {
                        converted_pcm_bytes = converted_pcm_bytes.saturating_add(decoded);
                    }
                    if decoded.max(converted_pcm_bytes) > neoflash_core::MAX_RESOURCE_TOTAL_BYTES as u64 {
                        report.push(
                            "swf_sound_mp3_decode_limit",
                            FlaCompatibilityCategory::MediaAndSound,
                            FlaCompatibilityStatus::Blocking,
                            location,
                            "Decoded MP3 audio exceeds the 64 MiB SWF media budget. Shorten the sounds or select Original.",
                        );
                        continue;
                    }
                }
                let aliases = if avm1_linked_resources.contains(&resource_id) {
                    format!(
                        " and exports AVM1 aliases [{}] for Sound.attachSound",
                        swf_resource_linkage_aliases(resource).join(", ")
                    )
                } else {
                    String::new()
                };
                let layout = if info.stereo { "stereo" } else { "mono" };
                if let Some(source) = info.conversion {
                    converted_pcm_bytes = converted_pcm_bytes.saturating_add(info.converted_bytes());
                    let (status, note) = if converted_pcm_bytes > neoflash_core::MAX_RESOURCE_TOTAL_BYTES as u64 {
                        (FlaCompatibilityStatus::Blocking, " Converted PCM exceeds the 64 MiB SWF media budget. Shorten sounds or use native-rate WAV files.")
                    } else if strict {
                        (FlaCompatibilityStatus::Blocking, " Strict export requires native SWF PCM. Convert the source first or disable strict mode.")
                    } else {
                        (FlaCompatibilityStatus::Converted, "")
                    };
                    report.push(
                        "swf_sound_pcm_conversion",
                        FlaCompatibilityCategory::MediaAndSound,
                        status,
                        location,
                        format!(
                            "Sound '{}' requires conversion from {} Hz, {}-bit PCM to {} Hz, 16-bit PCM ({} sample frames, {layout}){aliases}.{note}",
                            resource.path, source.rate, source.bits, info.sample_rate, info.sample_count,
                        ),
                    );
                } else if !all_transcoded {
                    report.push(
                        "swf_sound_embedded",
                        FlaCompatibilityCategory::MediaAndSound,
                        FlaCompatibilityStatus::Exact,
                        location,
                        format!(
                            "Sound resource '{}' is embedded with {} samples at {} Hz ({layout}){aliases}.",
                            resource.path, info.sample_count, info.sample_rate,
                        ),
                    );
                }
            }
            Err(issue) => report.push(
                "swf_sound_layout_unsupported",
                FlaCompatibilityCategory::MediaAndSound,
                FlaCompatibilityStatus::Blocking,
                location,
                format!(
                    "Sound resource '{}' cannot be embedded without changing or corrupting it: {issue}",
                    resource.path
                ),
            ),
        }
    }

    // Track script languages for mixed-VM detection & SymbolClass/linkage uniqueness
    for (loc, msg, skipped) in crate::foreign_script_policy_entries(project) {
        if options.scriptless_mode && !skipped {
            continue;
        }
        report.push(
            if skipped {
                "swf_skipped_foreign_script"
            } else {
                "swf_compatible_script_compiled"
            },
            FlaCompatibilityCategory::Scripts,
            if skipped {
                FlaCompatibilityStatus::Omitted
            } else {
                FlaCompatibilityStatus::Converted
            },
            loc,
            msg,
        );
    }
    let project = published_project_cow.as_ref();
    let owned_prepared;
    let prepared_scripts = match prepared_opt {
        Some(p) => p,
        None => {
            owned_prepared = PreparedSwfProjectScripts::prepare(project);
            &owned_prepared
        }
    };

    let mut has_avm1_scripts = false;
    let mut has_avm2_scripts = false;
    let mut parsed_external_as3_classes: BTreeMap<String, AbcClassSpec> = BTreeMap::new();
    let mut source_loc_by_qname: BTreeMap<String, String> = BTreeMap::new();
    let mut used_avm2_symbol_classes: BTreeMap<String, String> = BTreeMap::new();

    // 2. Inspect external sources first so class definitions are available for document/symbol validation
    for (idx, src) in project.sources.iter().enumerate() {
        let loc = format!("sources[{idx}]:{}", src.path);
        if options.scriptless_mode && src.language.is_actionscript() {
            report.push(
                "swf_source_omitted",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Omitted,
                loc,
                format!("Visuals Only omits source '{}'.", src.path),
            );
            continue;
        }
        match src.language {
            ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
                report.push(
                    "swf_js_ts_source_unsupported",
                    FlaCompatibilityCategory::Scripts,
                    if options.scriptless_mode {
                        FlaCompatibilityStatus::Omitted
                    } else {
                        FlaCompatibilityStatus::Blocking
                    },
                    loc,
                    format!(
                        "{:?} source '{}' cannot be compiled into SWF AVM bytecode.",
                        src.language, src.path
                    ),
                );
            }
            ScriptLanguage::ActionScript3 => {
                has_avm2_scripts = true;
                let (is_included_snippet, parsed_spec, compile_issue) =
                    if let Some(prep) = prepared_scripts.as3_sources_by_idx.get(&idx) {
                        match (&prep.expanded, &prep.parsed_spec) {
                            (Err(err), _) => (false, None, Some(err.clone())),
                            (Ok(_), Some(Err(err))) => {
                                (prep.is_included_snippet, None, Some(err.clone()))
                            }
                            (Ok(_), Some(Ok(raw_spec))) => {
                                match prepared_scripts.validate_spec(raw_spec) {
                                    Ok(validated) => (
                                        prep.is_included_snippet,
                                        (!prep.is_included_snippet).then_some(validated),
                                        None,
                                    ),
                                    Err(err) => (prep.is_included_snippet, None, Some(err)),
                                }
                            }
                            (Ok(_), None) => (prep.is_included_snippet, None, None),
                        }
                    } else {
                        (false, None, None)
                    };
                let duplicate_qname = if compile_issue.is_none()
                    && options.profile.is_avm2()
                    && !options.scriptless_mode
                    && let Some(spec) = &parsed_spec
                {
                    let qname = if spec.pkg.is_empty() {
                        spec.class_name.clone()
                    } else {
                        format!("{}.{}", spec.pkg, spec.class_name)
                    };
                    match parsed_external_as3_classes.entry(qname.clone()) {
                        std::collections::btree_map::Entry::Occupied(entry) => {
                            Some(entry.key().clone())
                        }
                        std::collections::btree_map::Entry::Vacant(entry) => {
                            entry.insert(spec.clone());
                            source_loc_by_qname.insert(qname, loc.clone());
                            None
                        }
                    }
                } else {
                    None
                };
                report.push(
                    if duplicate_qname.is_some() {
                        "swf_duplicate_as3_class"
                    } else if options.profile.is_avm2() && compile_issue.is_none() {
                        if is_included_snippet {
                            "swf_as3_included_source"
                        } else {
                            "swf_as3_source_doabc"
                        }
                    } else if options.profile.is_avm2() {
                        "swf_as3_source_unsupported_syntax"
                    } else {
                        "swf_as3_source_in_avm1"
                    },
                    FlaCompatibilityCategory::Scripts,
                    if options.scriptless_mode {
                        FlaCompatibilityStatus::Omitted
                    } else if options.profile.is_avm2()
                        && compile_issue.is_none()
                        && duplicate_qname.is_none()
                    {
                        FlaCompatibilityStatus::Exact
                    } else {
                        FlaCompatibilityStatus::Blocking
                    },
                    loc,
                    if let Some(qname) = duplicate_qname {
                        format!("Duplicate AS3 class definition '{qname}' in project sources.")
                    } else if options.profile.is_avm2() && compile_issue.is_none() {
                        if is_included_snippet {
                            format!(
                                "AS3 include source '{}' expanded into referencing script(s).",
                                src.path
                            )
                        } else {
                            format!("AS3 source '{}' compiled into DoABC2 tag.", src.path)
                        }
                    } else if let Some(issue) = compile_issue {
                        format!(
                            "AS3 source '{}' cannot be compiled losslessly: {issue}.",
                            src.path
                        )
                    } else {
                        format!(
                            "AS3 source '{}' requires FlashPlayer9Avm2 or FlashPlayer10Avm2.",
                            src.path
                        )
                    },
                );
            }
            ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2 => {
                has_avm1_scripts = true;
                let compile_issue = prepared_scripts.validate_script_source(
                    src.language,
                    &src.path,
                    &src.source,
                    true,
                    false,
                );
                report.push(
                    if !options.profile.is_avm2() && compile_issue.is_none() {
                        "swf_avm1_source"
                    } else if !options.profile.is_avm2() {
                        "swf_avm1_source_unsupported_syntax"
                    } else {
                        "swf_avm1_source_in_avm2"
                    },
                    FlaCompatibilityCategory::Scripts,
                    if options.scriptless_mode {
                        FlaCompatibilityStatus::Omitted
                    } else if !options.profile.is_avm2() && compile_issue.is_none() {
                        FlaCompatibilityStatus::Exact
                    } else {
                        FlaCompatibilityStatus::Blocking
                    },
                    loc,
                    if !options.profile.is_avm2() && compile_issue.is_none() {
                        format!("AVM1 source '{}' compiled into DoInitAction.", src.path)
                    } else if let Some(issue) = compile_issue {
                        format!(
                            "AS1/AS2 source '{}' cannot be compiled losslessly: {issue}.",
                            src.path
                        )
                    } else {
                        format!(
                            "AS1/AS2 source '{}' cannot run in an AVM2 SWF movie.",
                            src.path
                        )
                    },
                );
            }
        }
    }

    if !parsed_external_as3_classes.is_empty() {
        let raw_specs: Vec<AbcClassSpec> = parsed_external_as3_classes.values().cloned().collect();
        let resolved_specs = order_and_resolve_abc_classes(&raw_specs);
        parsed_external_as3_classes = resolved_specs
            .into_iter()
            .map(|spec| {
                let qname = if spec.pkg.is_empty() {
                    spec.class_name.clone()
                } else {
                    format!("{}.{}", spec.pkg, spec.class_name)
                };
                (qname, spec)
            })
            .collect();
        if options.profile.is_avm2() && !options.scriptless_mode {
            validate_as3_oop_hierarchy(
                &parsed_external_as3_classes,
                &source_loc_by_qname,
                &mut report,
            );
        }
    }

    let avm1_classes = if !options.profile.is_avm2() && !options.scriptless_mode {
        match avm1_project_init(project, prepared_scripts, false) {
            Ok(init) => init.movie_clips,
            Err(error) => {
                if !report
                    .items
                    .iter()
                    .any(|item| item.code == "swf_avm1_source_unsupported_syntax")
                {
                    report.push(
                        "swf_avm1_class_initialization",
                        FlaCompatibilityCategory::Scripts,
                        FlaCompatibilityStatus::Blocking,
                        "project.sources",
                        format!("AVM1 class initialization failed: {error}"),
                    );
                }
                BTreeSet::new()
            }
        }
    } else {
        BTreeSet::new()
    };

    if let Some(doc_cls) = &project.document_class
        && !doc_cls.trim().is_empty()
    {
        let clean = doc_cls.trim();
        let is_avm1 = avm1_classes.contains(clean);
        has_avm2_scripts |= !is_avm1;
        if is_avm1 {
            report.push(
                "swf_avm1_document_class",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Converted,
                "project.document_class",
                format!("AS2 MovieClip '{clean}' initializes the root before its frame scripts."),
            );
        } else if !options.profile.is_avm2() {
            report.push(
                "swf_document_class_avm1_unsupported",
                FlaCompatibilityCategory::Scripts,
                if options.scriptless_mode {
                    FlaCompatibilityStatus::Omitted
                } else {
                    FlaCompatibilityStatus::Blocking
                },
                "project.document_class",
                format!(
                    "Document class '{clean}' requires an AS2 source extending MovieClip for Flash Player 8, or an AVM2 profile for AS3."
                ),
            );
        } else if options.scriptless_mode {
            report.push(
                "swf_document_class_omitted",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Omitted,
                "project.document_class",
                format!("Document class '{clean}' is omitted in scriptless_mode."),
            );
        } else if !is_valid_as3_qname(clean) {
            report.push(
                "swf_invalid_document_class",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Blocking,
                "project.document_class",
                format!("Document class '{clean}' is not a valid ActionScript 3 class name."),
            );
        } else if let Some(ext_spec) = parsed_external_as3_classes.get(clean)
            && ext_spec.is_interface
        {
            report.push(
                "swf_document_class_is_interface",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Blocking,
                "project.document_class",
                format!(
                    "Document class '{clean}' is an ActionScript 3 interface and cannot be instantiated as the root timeline."
                ),
            );
        } else if let Some(ext_spec) = parsed_external_as3_classes.get(clean)
            && root_has_timeline
            && !as3_spec_extends_target(
                ext_spec,
                &parsed_external_as3_classes,
                "flash.display",
                "MovieClip",
            )
        {
            report.push(
                "swf_document_class_requires_movieclip",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Blocking,
                "project.document_class",
                format!(
                    "Document class '{clean}' extends {}.{} but main timeline has multiple frames or frame scripts requiring flash.display.MovieClip.",
                    ext_spec.super_pkg, ext_spec.super_name
                ),
            );
        } else {
            used_avm2_symbol_classes.insert(clean.to_owned(), "project.document_class".to_owned());
            report.push(
                "swf_document_class",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Exact,
                "project.document_class",
                format!("Document class '{clean}' bound to root via SymbolClass (ID 0)."),
            );
        }
    }

    // 3. Inspect symbols, timelines, elements, tweens, and scripts
    let font_issues = check_project_font3_support(project, options);
    let mut outline_fonts = SwfOutlineFonts::default();
    let mut scene_stream_bytes = 0u64;
    for sym in &project.symbols {
        let sym_loc = format!("symbol:{}", sym.name);
        video::preflight_component(project, sym, options, &mut report, &sym_loc);
        if let Err(issue) = avm2_events::check_layout(&sym.timeline, options) {
            push_swf_layout_issue(&mut report, sym_loc.clone(), false, issue);
        }

        let trimmed_class = sym
            .class_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let trimmed_linkage = sym
            .linkage_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let has_as3_sym_scripts = sym
            .timeline
            .scripts
            .iter()
            .any(|s| s.script.language == ScriptLanguage::ActionScript3);

        if let Some(cls) = trimmed_class {
            let is_avm1 = avm1_classes.contains(cls) && sym.kind == SymbolKind::MovieClip;
            has_avm2_scripts |= !is_avm1;
            if is_avm1 {
                report.push(
                    "swf_avm1_symbol_class",
                    FlaCompatibilityCategory::SymbolsAndLibrary,
                    FlaCompatibilityStatus::Converted,
                    sym_loc.clone(),
                    format!("AS2 MovieClip '{cls}' is bound through Object.registerClass."),
                );
            } else if !options.profile.is_avm2() {
                report.push(
                    "swf_symbol_class_in_avm1",
                    FlaCompatibilityCategory::SymbolsAndLibrary,
                    if options.scriptless_mode {
                        FlaCompatibilityStatus::Omitted
                    } else {
                        FlaCompatibilityStatus::Blocking
                    },
                    sym_loc.clone(),
                    format!("Symbol class '{cls}' requires an AS2 MovieClip subclass on a MovieClip symbol, or an AVM2 profile for AS3."),
                );
            } else if !options.scriptless_mode {
                if !is_valid_as3_qname(cls) {
                    report.push(
                        "swf_invalid_symbol_class",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Blocking,
                        sym_loc.clone(),
                        format!("Symbol class '{cls}' is not a valid ActionScript 3 class name."),
                    );
                } else if sym.kind == SymbolKind::Graphic {
                    report.push(
                        "swf_graphic_symbol_class_unsupported",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Blocking,
                        sym_loc.clone(),
                        format!(
                            "Graphic symbol '{}' cannot be bound to AS3 class '{cls}'; convert it to MovieClip or Button.",
                            sym.name
                        ),
                    );
                } else if let Some(prev_loc) =
                    used_avm2_symbol_classes.insert(cls.to_owned(), sym_loc.clone())
                {
                    report.push(
                        "swf_duplicate_symbol_class",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Blocking,
                        sym_loc.clone(),
                        format!("Duplicate AVM2 SymbolClass '{cls}' also bound at {prev_loc}."),
                    );
                } else if let Some(ext_spec) = parsed_external_as3_classes.get(cls) {
                    if ext_spec.is_interface {
                        report.push(
                            "swf_symbol_class_is_interface",
                            FlaCompatibilityCategory::SymbolsAndLibrary,
                            FlaCompatibilityStatus::Blocking,
                            sym_loc.clone(),
                            format!(
                                "Symbol class '{cls}' is an ActionScript 3 interface and cannot be bound to symbol '{}'.",
                                sym.name
                            ),
                        );
                    } else if sym.kind == SymbolKind::MovieClip
                        && (has_as3_sym_scripts || sym.timeline.frame_count > 1)
                        && !as3_spec_extends_target(
                            ext_spec,
                            &parsed_external_as3_classes,
                            "flash.display",
                            "MovieClip",
                        )
                    {
                        report.push(
                            "swf_symbol_class_requires_movieclip",
                            FlaCompatibilityCategory::SymbolsAndLibrary,
                            FlaCompatibilityStatus::Blocking,
                            sym_loc.clone(),
                            format!(
                                "Symbol class '{cls}' extends {}.{} but symbol timeline has multiple frames or frame scripts requiring flash.display.MovieClip.",
                                ext_spec.super_pkg, ext_spec.super_name
                            ),
                        );
                    } else if sym.kind == SymbolKind::Button
                        && !as3_spec_extends_target(
                            ext_spec,
                            &parsed_external_as3_classes,
                            "flash.display",
                            "SimpleButton",
                        )
                    {
                        report.push(
                            "swf_button_class_requires_simplebutton",
                            FlaCompatibilityCategory::SymbolsAndLibrary,
                            FlaCompatibilityStatus::Blocking,
                            sym_loc.clone(),
                            format!(
                                "Button symbol class '{cls}' extends {}.{} instead of flash.display.SimpleButton.",
                                ext_spec.super_pkg, ext_spec.super_name
                            ),
                        );
                    }
                }
            }
        }

        if let Some(link) = trimmed_linkage {
            if !options.profile.is_avm2() {
                if let Some(prev_loc) = used_avm1_linkages.insert(link.to_owned(), sym_loc.clone())
                {
                    report.push(
                        "swf_duplicate_linkage_id",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Blocking,
                        sym_loc.clone(),
                        format!(
                            "Duplicate AVM1 ExportAssets linkage identifier '{link}' (already used at {prev_loc})."
                        ),
                    );
                }
            } else if !options.scriptless_mode {
                if sym.kind == SymbolKind::Graphic {
                    report.push(
                        "swf_graphic_linkage_unsupported",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Blocking,
                        sym_loc.clone(),
                        format!(
                            "Graphic symbol '{}' cannot export linkage identifier '{link}' in AVM2 SWF.",
                            sym.name
                        ),
                    );
                } else if let Some(cls) = trimmed_class {
                    if cls != link {
                        report.push(
                            "swf_avm2_linkage_superseded_by_class",
                            FlaCompatibilityCategory::SymbolsAndLibrary,
                            FlaCompatibilityStatus::Omitted,
                            sym_loc.clone(),
                            format!(
                                "Symbol '{}' defines AVM1 linkage_id '{link}' alongside AS3 class_name '{cls}'; AVM2 SymbolClass binds '{cls}' and omits the AVM1 linkage identifier.",
                                sym.name
                            ),
                        );
                    }
                } else if !is_valid_as3_qname(link) && !is_dynamic_linkage(link) {
                    report.push(
                        "swf_avm2_invalid_linkage_class",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Blocking,
                        sym_loc.clone(),
                        format!(
                            "Linkage identifier '{link}' on '{}' is not a valid AS3 SymbolClass name.",
                            sym.name
                        ),
                    );
                } else if let Some(prev_loc) =
                    used_avm2_symbol_classes.insert(link.to_owned(), sym_loc.clone())
                {
                    report.push(
                        "swf_duplicate_symbol_class",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Blocking,
                        sym_loc.clone(),
                        format!("Duplicate AVM2 SymbolClass '{link}' also bound at {prev_loc}."),
                    );
                } else {
                    report.push(
                        "swf_avm2_linkage_to_symbol_class",
                        FlaCompatibilityCategory::SymbolsAndLibrary,
                        FlaCompatibilityStatus::Converted,
                        sym_loc.clone(),
                        format!(
                            "Linkage identifier '{link}' exported as AVM2 SymbolClass subclass."
                        ),
                    );
                }
            }
        }

        if !sym.timeline.scripts.is_empty() && !options.scriptless_mode {
            if sym.kind == SymbolKind::Button {
                report.push(
                    "swf_button_frame_script_unsupported",
                    FlaCompatibilityCategory::Scripts,
                    FlaCompatibilityStatus::Blocking,
                    sym_loc.clone(),
                    format!(
                        "Button symbol '{}' cannot execute timeline frame scripts inside DefineButton2; attach click scripts on the Button instance instead.",
                        sym.name
                    ),
                );
            } else if sym.kind == SymbolKind::Graphic {
                report.push(
                    "swf_graphic_frame_script_unsupported",
                    FlaCompatibilityCategory::Scripts,
                    FlaCompatibilityStatus::Blocking,
                    sym_loc.clone(),
                    format!(
                        "Graphic symbol '{}' cannot contain timeline frame scripts; convert it to MovieClip.",
                        sym.name
                    ),
                );
            }
        }

        for fs in &sym.timeline.scripts {
            let fs_loc = format!("{sym_loc}:frame[{}].script", fs.frame);
            match fs.script.language {
                ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
                    report.push(
                        "swf_js_ts_frame_script",
                        FlaCompatibilityCategory::Scripts,
                        if options.scriptless_mode {
                            FlaCompatibilityStatus::Omitted
                        } else {
                            FlaCompatibilityStatus::Blocking
                        },
                        fs_loc,
                        format!(
                            "{:?} frame script cannot be compiled to SWF bytecode.",
                            fs.script.language
                        ),
                    );
                }
                ScriptLanguage::ActionScript3 => {
                    has_avm2_scripts = true;
                    let compile_issue = prepared_scripts.validate_script_source(
                        fs.script.language,
                        "",
                        &fs.script.source,
                        false,
                        false,
                    );
                    report.push(
                        if options.profile.is_avm2() && compile_issue.is_none() {
                            "swf_avm2_frame_script"
                        } else if options.profile.is_avm2() {
                            "swf_avm2_frame_script_unsupported_syntax"
                        } else {
                            "swf_avm2_frame_script_in_avm1"
                        },
                        FlaCompatibilityCategory::Scripts,
                        if options.scriptless_mode {
                            FlaCompatibilityStatus::Omitted
                        } else if options.profile.is_avm2() && compile_issue.is_none() {
                            FlaCompatibilityStatus::Exact
                        } else {
                            FlaCompatibilityStatus::Blocking
                        },
                        fs_loc,
                        if options.scriptless_mode {
                            "Visuals Only omits this frame script.".to_owned()
                        } else if (fs.script.language == ScriptLanguage::ActionScript3) != options.profile.is_avm2() {
                            "Choose Flash Player 8 for AS1/AS2 or Flash Player 9/10 for AS3 to run this frame script.".to_owned()
                        } else {compile_issue.map_or_else(
                            || {
                                "AS3 frame script compiled into AVM2 addFrameScript method."
                                    .to_owned()
                            },
                            |issue| {
                                format!("AS3 frame script cannot be compiled losslessly: {issue}.")
                            },
                        )},
                    );
                }
                ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2 => {
                    has_avm1_scripts = true;
                    let compile_issue = prepared_scripts.validate_script_source(
                        fs.script.language,
                        "",
                        &fs.script.source,
                        false,
                        false,
                    );
                    report.push(
                        if !options.profile.is_avm2() && compile_issue.is_none() {
                            "swf_avm1_frame_script"
                        } else if !options.profile.is_avm2() {
                            "swf_avm1_frame_script_unsupported_syntax"
                        } else {
                            "swf_avm1_frame_script_in_avm2"
                        },
                        FlaCompatibilityCategory::Scripts,
                        if options.scriptless_mode {
                            FlaCompatibilityStatus::Omitted
                        } else if !options.profile.is_avm2() && compile_issue.is_none() {
                            FlaCompatibilityStatus::Exact
                        } else {
                            FlaCompatibilityStatus::Blocking
                        },
                        fs_loc,
                        if options.scriptless_mode {
                            "Visuals Only omits this frame script.".to_owned()
                        } else if (fs.script.language == ScriptLanguage::ActionScript3) != options.profile.is_avm2() {
                            "Choose Flash Player 8 for AS1/AS2 or Flash Player 9/10 for AS3 to run this frame script.".to_owned()
                        } else {compile_issue.map_or_else(
                            || "AS1/AS2 frame script compiled into AVM1 DoAction tag.".to_owned(),
                            |issue| {
                                format!(
                                    "AS1/AS2 frame script cannot be compiled losslessly: {issue}."
                                )
                            },
                        )},
                    );
                }
            }
        }

        let mut timeline_stream_occupied: HashSet<u32> = HashSet::new();
        // Scenes are written to one root timeline and share its budget.
        let mut local_stream_bytes = 0u64;
        let stream_bytes = if project.scenes.contains(&sym.id) {
            &mut scene_stream_bytes
        } else {
            &mut local_stream_bytes
        };
        let sym_total_frames = sym.timeline.frame_count.max(1);
        for layer in &sym.timeline.layers {
            let bake_video = crate::video_frames::bakeable(project, layer);
            let layer_loc = format!("{sym_loc}:layer:{}", layer.name);
            let layer_has_authored_content = layer
                .keyframes
                .iter()
                .any(|k| !k.elements.is_empty() || k.sound.is_some());
            if !layer.visible {
                if layer_has_authored_content {
                    report.push(
                        "swf_hidden_layer_excluded",
                        FlaCompatibilityCategory::LayersAndMasks,
                        FlaCompatibilityStatus::Omitted,
                        layer_loc.clone(),
                        format!(
                            "Artwork and sounds on hidden layer '{}' are excluded from published SWF output.",
                            layer.name
                        ),
                    );
                }
                continue;
            }
            if layer.properties.role == LayerRole::Guide {
                if layer_has_authored_content {
                    report.push(
                        "swf_guide_layer_excluded",
                        FlaCompatibilityCategory::LayersAndMasks,
                        FlaCompatibilityStatus::Omitted,
                        layer_loc.clone(),
                        format!(
                            "Guide layer '{}' graphics and sounds are omitted from SWF (motion guide paths remain baked into guided tweens).",
                            layer.name
                        ),
                    );
                }
                continue;
            }
            let blend = layer.properties.blend_mode;
            let layer_filters = layer
                .properties
                .filters
                .iter()
                .filter(|f| f.is_enabled())
                .count();
            let has_effects = layer_filters > 0 || !blend.is_normal();
            // A group blend cannot be distributed to overlapping children.
            // Alpha/Erase and folder isolation require a compositing parent.
            let needs_group = has_effects
                && (layer.properties.role != LayerRole::Normal
                    || matches!(blend, BlendMode::Alpha | BlendMode::Erase)
                    || layer.keyframes.iter().any(|key| {
                        key.elements.len() > 1
                            || (blend == BlendMode::Layer
                                && key.elements.iter().any(|el| !el.blend_mode.is_normal()))
                    }));
            if needs_group
                || layer.properties.z_depth.abs() > 1e-6
                || layer.properties.attach_to_camera
            {
                report.push(
                    "swf_layer_effects_unsupported",
                    FlaCompatibilityCategory::FiltersAndBlends,
                    FlaCompatibilityStatus::Blocking,
                    layer_loc.clone(),
                    format!(
                        "Layer '{}' requires grouped compositing, depth, or camera attachment. Convert grouped artwork to one symbol before SWF publication.",
                        layer.name
                    ),
                );
            }

            for (k_idx, kf) in layer.keyframes.iter().enumerate() {
                let kf_loc = format!("{layer_loc}:frame[{}]", kf.frame);
                if !kf.filters.is_empty() {
                    report.push(
                        "swf_keyframe_filters_unsupported",
                        FlaCompatibilityCategory::FiltersAndBlends,
                        FlaCompatibilityStatus::Blocking,
                        kf_loc.clone(),
                        "Keyframe-level filter stacks are not represented in SWF PlaceObject3."
                            .to_owned(),
                    );
                }
                if let Some(span) = &kf.video
                    && let Some(issue) = video_plan.errors.get(&span.resource)
                {
                    report.push(
                        "swf_invalid_video_stream",
                        FlaCompatibilityCategory::MediaAndSound,
                        FlaCompatibilityStatus::Blocking,
                        kf_loc.clone(),
                        format!("Cannot embed video '{}'. {issue}", span.resource),
                    );
                } else if bake_video && kf.video.is_some() && video_plan.handles(layer) {
                    report.push(
                        "swf_video_stream",
                        FlaCompatibilityCategory::MediaAndSound,
                        FlaCompatibilityStatus::Exact,
                        kf_loc.clone(),
                        "Embedded video uses the original compressed frames and timeline-controlled playback.".to_owned(),
                    );
                } else if bake_video && kf.video.is_some() {
                    report.push("swf_video_bitmap_frames",FlaCompatibilityCategory::MediaAndSound,FlaCompatibilityStatus::Baked,kf_loc.clone(),
                        "Embedded video is converted to timed bitmap frames. Its unmuted soundtrack uses StartSound at the start of the span; seeking the SWF timeline cannot reposition this sound.".to_owned());
                } else if kf.video.is_some() {
                    report.push(
                        "swf_video_unsupported",
                        FlaCompatibilityCategory::MediaAndSound,
                        FlaCompatibilityStatus::Blocking,
                        kf_loc.clone(),
                        "Timeline frame video streams are not supported by the SWF publisher."
                            .to_owned(),
                    );
                }
                for fill in &kf.bitmap_fills {
                    let supported_target = kf.elements.iter().any(|el| {
                        el.id == fill.element_id
                            && matches!(
                                el.kind,
                                ElementKind::Rectangle { .. }
                                    | ElementKind::Ellipse { .. }
                                    | ElementKind::Path { .. }
                                    | ElementKind::PaintedPath { .. }
                            )
                    });
                    // A MATRIX stores at most 31 signed bits. Bitmap scale/rotation use
                    // 16.16 fixed-point in twips per pixel, translation uses integer twips.
                    let in_range = fill.matrix.iter().enumerate().all(|(i, v)| {
                        let encoded = (v * if i < 4 { 20. * 65536. } else { 20. }).round();
                        (-1_073_741_824. ..=1_073_741_823.).contains(&encoded)
                    });
                    let supported = supported_target && in_range;
                    report.push(
                        if supported { "swf_bitmap_fill" } else { "swf_bitmap_fill_unrepresentable" },
                        FlaCompatibilityCategory::ShapesAndPaints,
                        if supported { FlaCompatibilityStatus::Exact } else { FlaCompatibilityStatus::Blocking },
                        format!("{kf_loc}:element:{}", fill.element_id),
                        if supported { "Shape uses a native transformed bitmap fill." } else { "Bitmap fill requires a vector shape and a transform within the SWF MATRIX range." },
                    );
                }
                if kf.camera.is_some() {
                    report.push(
                        "swf_camera_unsupported",
                        FlaCompatibilityCategory::AnimationAndRigging,
                        FlaCompatibilityStatus::Blocking,
                        kf_loc.clone(),
                        "Keyframe camera poses are not supported by SWF output.".to_owned(),
                    );
                }
                // Normal timeline placements are sampled by the shared evaluator.
                // Button state records still read raw keyframes and cannot carry rigs.
                if !kf.ik_armatures.is_empty() || !kf.asset_warps.is_empty() {
                    let failure = if !options.bake_unsupported_tweens {
                        Some("Enable baking to publish an IK or Asset Warp pose.".to_owned())
                    } else if sym.kind == SymbolKind::Button {
                        Some(
                            "Bake IK and Asset Warp in button states to ordinary artwork first."
                                .to_owned(),
                        )
                    } else {
                        kf.asset_warps.iter().find_map(|rig| {
                            let Some(element) = kf.elements.iter().find(|e| e.id == rig.element_id)
                            else {
                                return Some(format!(
                                    "Asset Warp target '{}' was not found.",
                                    rig.element_id
                                ));
                            };
                            neoflash_core::try_apply_asset_warp_to_element(element, rig)
                                .err()
                                .map(|e| {
                                    format!("Cannot bake Asset Warp on '{}': {e}", rig.element_id)
                                })
                        })
                    };
                    if let Some(reason) = failure {
                        report.push(
                            "swf_rig_unsupported",
                            FlaCompatibilityCategory::AnimationAndRigging,
                            FlaCompatibilityStatus::Blocking,
                            kf_loc.clone(),
                            reason,
                        );
                    } else {
                        report.push("swf_rig_baked",FlaCompatibilityCategory::AnimationAndRigging,
                            FlaCompatibilityStatus::Baked,kf_loc.clone(),
                            "Each frame uses the evaluated rig pose, including element transforms and deformed artwork.");
                    }
                }
                if let Some(snd) = &kf.sound {
                    if snd
                        .in_point
                        .into_iter()
                        .chain(snd.out_point)
                        .any(|t| !(0.0..=FrameSound::MAX_SOUND_TRIM_SECONDS).contains(&t))
                        || snd
                            .out_point
                            .is_some_and(|t| t <= snd.in_point.unwrap_or(0.0))
                    {
                        report.push(
                            "swf_sound_trim_invalid",
                            FlaCompatibilityCategory::MediaAndSound,
                            FlaCompatibilityStatus::Blocking,
                            kf_loc.clone(),
                            format!("Sound trim points must be in 0..={} seconds, with the end later than the start.", FrameSound::MAX_SOUND_TRIM_SECONDS),
                        );
                    }
                    if !(1..=FrameSound::MAX_LOOPS).contains(&snd.loops) {
                        report.push(
                            "swf_sound_loops_invalid",
                            FlaCompatibilityCategory::MediaAndSound,
                            FlaCompatibilityStatus::Blocking,
                            &kf_loc,
                            format!("Set sound repeats between 1 and {}.", FrameSound::MAX_LOOPS),
                        );
                    }
                    if snd.sync == SoundSync::Stream && sym.kind == SymbolKind::Button {
                        report.push("swf_button_stream_unsupported", FlaCompatibilityCategory::MediaAndSound,
                            FlaCompatibilityStatus::Blocking, &kf_loc,
                            "A button state cannot contain streaming sound. Choose Event or move the sound to a MovieClip timeline.");
                    } else if snd.sync == SoundSync::Stream
                        && let Some((info, mp3_frames)) = sound_info.get(&snd.resource)
                    {
                        let eff_end = layer
                            .properties
                            .end_frame
                            .unwrap_or(sym_total_frames)
                            .min(sym_total_frames);
                        let span_end = layer.keyframes[k_idx + 1..]
                            .iter()
                            .find(|nk| nk.sound.is_some())
                            .map_or(eff_end, |nk| nk.frame.min(eff_end));
                        let encoding = options.movie.audio_stream;
                        let extent = StreamExtent::new(
                            snd,
                            info,
                            span_end.saturating_sub(kf.frame),
                            project.fps,
                            encoding,
                        );
                        let span_end = kf.frame + extent.frames;
                        let overlaps =
                            (kf.frame..span_end).any(|f| timeline_stream_occupied.contains(&f));
                        if extent.frames == 0 {
                            report.push("swf_stream_trim_empty", FlaCompatibilityCategory::MediaAndSound,
                                FlaCompatibilityStatus::Blocking, &kf_loc,
                                "The stream has no playable samples. Move the trim range inside the sound and its layer exposure.");
                        } else if overlaps {
                            report.push(
                                "swf_overlapping_stream_sounds_approximated",
                                FlaCompatibilityCategory::MediaAndSound,
                                FlaCompatibilityStatus::Approximated,
                                kf_loc.clone(),
                                "Overlapping timeline Stream sound on the same timeline falls back to StartSound (tag 15) because SWF provides one SoundStreamHead2 channel per timeline."
                                    .to_owned(),
                            );
                        } else {
                            timeline_stream_occupied.extend(kf.frame..span_end);
                            *stream_bytes =
                                stream_bytes.saturating_add(extent.media_bytes(mp3_frames));
                            if *stream_bytes > neoflash_core::MAX_RESOURCE_TOTAL_BYTES as u64 {
                                report.push(if mp3_frames.is_empty() { "swf_stream_pcm_limit" } else { "swf_stream_mp3_limit" }, FlaCompatibilityCategory::MediaAndSound,
                                    FlaCompatibilityStatus::Blocking, &kf_loc,
                                    "Audio streams on this timeline exceed 64 MiB. Shorten spans or reduce repeats.");
                            }
                            let (status, message) = if options.movie.audio_stream
                                != SwfAudioEncoding::Original
                            {
                                (
                                    FlaCompatibilityStatus::Converted,
                                    "Stream trim, repeats and volume are rendered before encoding MP3 SoundStreamBlocks.",
                                )
                            } else if info.mp3
                                && (extent.packet_rounding || sound::mixes_envelope(snd))
                            {
                                (
                                    FlaCompatibilityStatus::Approximated,
                                    "Original MP3 stream blocks preserve whole packets only, without volume envelopes. Select MP3 encoding to render volume and trim points.",
                                )
                            } else if !info.mp3 && sound::mixes_envelope(snd) {
                                (
                                    FlaCompatibilityStatus::Converted,
                                    "The volume envelope is applied to stereo PCM samples in each SoundStreamBlock.",
                                )
                            } else {
                                (
                                    FlaCompatibilityStatus::Exact,
                                    "Timeline Stream sound encoded as SoundStreamHead2 and per-frame SoundStreamBlock tags.",
                                )
                            };
                            report.push(
                                "swf_stream_sound",
                                FlaCompatibilityCategory::MediaAndSound,
                                status,
                                kf_loc.clone(),
                                message,
                            );
                        }
                    }
                }
                if let Some(easing) = &kf.tween {
                    match kf.tween_kind {
                        TweenKind::Motion => {
                            if !options.bake_unsupported_tweens {
                                report.push(
                                    "swf_motion_tween_requires_baking",
                                    FlaCompatibilityCategory::AnimationAndRigging,
                                    FlaCompatibilityStatus::Blocking,
                                    &kf_loc,
                                    "Enable baking or convert the motion tween to keyframes before SWF publication.",
                                );
                            } else {
                                report.push(
                                    "swf_motion_tween_baked",
                                    FlaCompatibilityCategory::AnimationAndRigging,
                                    FlaCompatibilityStatus::Baked,
                                    &kf_loc,
                                    "Motion tween span evaluated into frame-by-frame SWF display-list placements.",
                                );
                            }
                        }
                        TweenKind::Shape => {
                            let can_morph = layer
                                .keyframes
                                .get(k_idx + 1)
                                .is_some_and(|next| can_morph_keys(kf, next));
                            report.push(
                                if can_morph {
                                    "swf_define_morph_shape"
                                } else if !options.bake_unsupported_tweens {
                                    "swf_shape_tween_requires_baking"
                                } else {
                                    "swf_shape_tween_baked"
                                },
                                FlaCompatibilityCategory::AnimationAndRigging,
                                if can_morph {
                                    FlaCompatibilityStatus::Exact
                                } else if options.bake_unsupported_tweens {
                                    FlaCompatibilityStatus::Baked
                                } else {
                                    FlaCompatibilityStatus::Blocking
                                },
                                kf_loc.clone(),
                                if can_morph {
                                    "Shape tween compiled into DefineMorphShape / DefineMorphShape2 (tags 46/84) with per-frame ratio."
                                        .to_owned()
                                } else if !options.bake_unsupported_tweens {
                                    "This shape tween cannot use a native SWF morph. Enable baking or convert the span to keyframes.".to_owned()
                                } else {
                                    "Shape tween sampled into separate shapes for each frame to preserve its geometry, paint and timing."
                                        .to_owned()
                                },
                            );
                        }
                        TweenKind::Classic => {
                            let status = if matches!(easing, Easing::CubicBezier { .. })
                                && !options.bake_unsupported_tweens
                            {
                                FlaCompatibilityStatus::Approximated
                            } else {
                                FlaCompatibilityStatus::Exact
                            };
                            report.push(
                                "swf_classic_tween",
                                FlaCompatibilityCategory::AnimationAndRigging,
                                status,
                                kf_loc.clone(),
                                "Classic tween compiled into per-frame PlaceObject2 matrix/cxform updates."
                                    .to_owned(),
                            );
                        }
                    }
                }

                for el in &kf.elements {
                    let el_loc = format!("{kf_loc}:element:{}", el.id);
                    let eff_kind = el.effective_symbol_kind(project);
                    let valid_object_script_host =
                        matches!(eff_kind, Some(SymbolKind::MovieClip | SymbolKind::Button));
                    let is_button_host = eff_kind == Some(SymbolKind::Button);

                    for os in &el.scripts {
                        match os.script.language {
                            ScriptLanguage::JavaScript | ScriptLanguage::TypeScript => {
                                report.push(
                                    "swf_js_ts_object_script",
                                    FlaCompatibilityCategory::Scripts,
                                    if options.scriptless_mode {
                                        FlaCompatibilityStatus::Omitted
                                    } else {
                                        FlaCompatibilityStatus::Blocking
                                    },
                                    format!("{el_loc}:script"),
                                    "JS/TS object script cannot be compiled into SWF.".to_owned(),
                                );
                            }
                            ScriptLanguage::ActionScript3 => {
                                has_avm2_scripts = true;
                                let (code, status, message) = if options.scriptless_mode {
                                    (
                                        "swf_avm2_object_script",
                                        FlaCompatibilityStatus::Omitted,
                                        "Object script omitted by Visuals Only.".to_owned(),
                                    )
                                } else if !options.profile.is_avm2() {
                                    (
                                        "swf_avm2_object_script_in_avm1",
                                        FlaCompatibilityStatus::Blocking,
                                        "AS3 object scripts require Flash Player 9 or 10 (AVM2)."
                                            .to_owned(),
                                    )
                                } else if sym.kind != SymbolKind::MovieClip {
                                    ("swf_avm2_object_script_invalid_owner", FlaCompatibilityStatus::Blocking, "AS3 object scripts need a live parent timeline. Convert the containing Graphic or Button to MovieClip.".to_owned())
                                } else if let Some(err) = prepared_scripts.validate_script_source(
                                    os.script.language,
                                    "",
                                    &os.script.source,
                                    false,
                                    true,
                                ) {
                                    (
                                        "swf_avm2_object_script_invalid",
                                        FlaCompatibilityStatus::Blocking,
                                        format!(
                                            "AS3 {:?} listener cannot compile: {err}",
                                            os.event
                                        ),
                                    )
                                } else {
                                    (
                                        "swf_avm2_object_script",
                                        FlaCompatibilityStatus::Exact,
                                        format!(
                                            "AS3 {:?} compiled as a placement event listener.",
                                            os.event
                                        ),
                                    )
                                };
                                report.push(
                                    code,
                                    FlaCompatibilityCategory::Scripts,
                                    status,
                                    format!("{el_loc}:script"),
                                    message,
                                );
                            }
                            ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2 => {
                                has_avm1_scripts = true;
                                if !options.scriptless_mode && !valid_object_script_host {
                                    report.push(
                                        "swf_object_script_invalid_host",
                                        FlaCompatibilityCategory::Scripts,
                                        FlaCompatibilityStatus::Blocking,
                                        format!("{el_loc}:script"),
                                        format!(
                                            "AVM1 object script on '{}' requires a MovieClip or Button instance.",
                                            el.name
                                        ),
                                    );
                                    continue;
                                }
                                // Compile the placement as a unit below. A second generic
                                // script pass would flatten handlers and duplicate failures.
                                if options.scriptless_mode || options.profile.is_avm2() {
                                    report.push(
                                        "swf_avm1_object_script_in_avm2",
                                        FlaCompatibilityCategory::Scripts,
                                        if options.scriptless_mode {
                                            FlaCompatibilityStatus::Omitted
                                        } else {
                                            FlaCompatibilityStatus::Blocking
                                        },
                                        format!("{el_loc}:script"),
                                        if options.scriptless_mode {
                                            "Object script omitted by Visuals Only.".to_owned()
                                        } else {
                                            "AS1/AS2 object scripts require Flash Player 8 (AVM1)."
                                                .to_owned()
                                        },
                                    );
                                }
                            }
                        }
                    }
                    if !options.profile.is_avm2()
                        && !options.scriptless_mode
                        && valid_object_script_host
                        && el.scripts.iter().any(|os| {
                            matches!(
                                os.script.language,
                                ScriptLanguage::ActionScript1 | ScriptLanguage::ActionScript2
                            )
                        })
                    {
                        let outcome = if is_button_host {
                            compile_button_actions(project, &el.scripts, false)
                                .map(|_| "Button handlers compiled to BUTTONCONDACTION.")
                                .map_err(ButtonActionError::diagnostic)
                        } else {
                            encode_clip_actions(project, &el.scripts, false)
                                .map(|_| "MovieClip handlers compiled to CLIPACTIONS.")
                                .map_err(|issue| ("swf_avm1_clip_action_invalid", issue))
                        };
                        let (code, status, message) = match outcome {
                            Ok(message) => (
                                "swf_avm1_object_script",
                                FlaCompatibilityStatus::Exact,
                                message.to_owned(),
                            ),
                            Err((code, issue)) => (code, FlaCompatibilityStatus::Blocking, issue),
                        };
                        report.push(
                            code,
                            FlaCompatibilityCategory::Scripts,
                            status,
                            format!("{el_loc}:script"),
                            message,
                        );
                    }

                    if layer_filters > 0
                        && el.filters.len() + layer_filters > neoflash_core::MAX_OBJECT_FILTERS
                    {
                        report.push(
                            "swf_filter_count_limit",
                            FlaCompatibilityCategory::FiltersAndBlends,
                            FlaCompatibilityStatus::Blocking,
                            el_loc.clone(),
                            format!(
                                "Element '{}' and its layer exceed the {}-filter evaluation limit. Reduce the stack before publishing.",
                                el.name, neoflash_core::MAX_OBJECT_FILTERS
                            ),
                        );
                    }
                    let active_filters: Vec<&FilterSpec> = el
                        .filters
                        .iter()
                        .chain(&layer.properties.filters)
                        .filter(|f| f.is_enabled())
                        .collect();
                    if active_filters.len() > 16 {
                        report.push(
                            "swf_filter_count_limit",
                            FlaCompatibilityCategory::FiltersAndBlends,
                            FlaCompatibilityStatus::Blocking,
                            el_loc.clone(),
                            format!(
                                "Element '{}' has {} enabled filters; SWF PlaceObject3 supports at most 16 filters.",
                                el.name,
                                active_filters.len()
                            ),
                        );
                    }
                    for filter in active_filters {
                        // Core encodes runtime-only filters in tagged
                        // Convolution records. They are never SWF kernels.
                        if filter.as_shader().is_some() || filter.as_displacement().is_some() {
                            report.push(
                                "swf_runtime_filter_unsupported",
                                FlaCompatibilityCategory::FiltersAndBlends,
                                FlaCompatibilityStatus::Blocking,
                                &el_loc,
                                "SWF placement filters cannot store Shader or Displacement Map. Disable the filter or rasterize its result.",
                            );
                            continue;
                        }
                        if let Err(error) = filter.validate() {
                            report.push(
                                "swf_invalid_filter",
                                FlaCompatibilityCategory::FiltersAndBlends,
                                FlaCompatibilityStatus::Blocking,
                                &el_loc,
                                format!("Cannot encode this SWF filter. {error}"),
                            );
                            continue;
                        }
                        let grad_stops = match filter {
                            FilterSpec::GradientGlow {
                                colors,
                                alphas,
                                ratios,
                                ..
                            }
                            | FilterSpec::GradientBevel {
                                colors,
                                alphas,
                                ratios,
                                ..
                            } => Some(colors.len().min(alphas.len()).min(ratios.len())),
                            _ => None,
                        };
                        if let Some(n) = grad_stops
                            && !(1..=16).contains(&n)
                        {
                            report.push(
                                "swf_filter_gradient_stop_limit",
                                FlaCompatibilityCategory::FiltersAndBlends,
                                FlaCompatibilityStatus::Blocking,
                                el_loc.clone(),
                                format!(
                                    "Gradient filter on '{}' has {n} stops; SWF requires 1..=16.",
                                    el.name
                                ),
                            );
                        }
                    }

                    if el.name.contains('\0') {
                        report.push(
                            "swf_invalid_instance_name",
                            FlaCompatibilityCategory::SymbolsAndLibrary,
                            FlaCompatibilityStatus::Blocking,
                            &el_loc,
                            "Remove NUL characters from this SWF instance name.",
                        );
                    }
                    let matrix = transform_matrix(el.transform);
                    if matrix.iter().enumerate().any(|(i, v)| {
                        let encoded = (v * if i < 4 { 65536.0 } else { 20.0 }).round();
                        !(-1_073_741_824. ..=1_073_741_823.).contains(&encoded)
                    }) {
                        report.push(
                            "swf_placement_transform",
                            FlaCompatibilityCategory::AnimationAndRigging,
                            FlaCompatibilityStatus::Blocking,
                            &el_loc,
                            "Reduce the placement translation or scale to fit a 31-bit SWF MATRIX.",
                        );
                    }
                    match &el.kind {
                        ElementKind::Bitmap { width, height, .. }
                            if *width == 0
                                || *height == 0
                                || *width > neoflash_core::MAX_BITMAP_DIMENSION
                                || *height > neoflash_core::MAX_BITMAP_DIMENSION =>
                        {
                            report.push("swf_bitmap_dimensions", FlaCompatibilityCategory::MediaAndSound,
                                FlaCompatibilityStatus::Blocking, &el_loc,
                                format!("Set bitmap dimensions in 1..={} pixels and resize the instance with its transform.", neoflash_core::MAX_BITMAP_DIMENSION));
                        }
                        ElementKind::Video { width, height } if kf.video.is_none() => {
                            if let Err(message) = video::dimensions(*width, *height) {
                                report.push(
                                    "swf_video_dimensions",
                                    FlaCompatibilityCategory::MediaAndSound,
                                    FlaCompatibilityStatus::Blocking,
                                    el_loc,
                                    message,
                                );
                            }
                        }
                        ElementKind::Instance { symbol_id, .. }
                            if project.symbol(symbol_id).is_none() =>
                        {
                            report.push(
                                "swf_missing_symbol_ref",
                                FlaCompatibilityCategory::SymbolsAndLibrary,
                                FlaCompatibilityStatus::Blocking,
                                el_loc,
                                format!(
                                    "Element '{}' references missing symbol '{symbol_id}'.",
                                    el.name
                                ),
                            );
                        }
                        ElementKind::PaintedPath {
                            fill_gradient,
                            stroke_gradient,
                            ..
                        } => {
                            for grad in [fill_gradient.as_ref(), stroke_gradient.as_ref()]
                                .into_iter()
                                .flatten()
                            {
                                if grad.stops.is_empty() || (strict && grad.stops.len() > 15) {
                                    report.push(
                                        "swf_gradient_stop_count_limit",
                                        FlaCompatibilityCategory::ShapesAndPaints,
                                        FlaCompatibilityStatus::Blocking,
                                        el_loc.clone(),
                                        format!(
                                            "Shape gradient has {} stops, outside SWF supported range (1..=15).",
                                            grad.stops.len()
                                        ),
                                    );
                                } else if grad.stops.len() > 15 {
                                    report.push(
                                        "swf_gradient_stops_approximated",
                                        FlaCompatibilityCategory::ShapesAndPaints,
                                        FlaCompatibilityStatus::Approximated,
                                        el_loc.clone(),
                                        format!(
                                            "Shape gradient with {} stops resampled to 15 monotonic SWF GRADRECORD stops (preserving exact endpoints).",
                                            grad.stops.len()
                                        ),
                                    );
                                }
                            }
                            if !el.stroke_width_profile().is_default() {
                                report.push(
                                    "swf_variable_width_stroke",
                                    FlaCompatibilityCategory::ShapesAndPaints,
                                    if options.expand_variable_width_strokes {
                                        FlaCompatibilityStatus::Baked
                                    } else {
                                        FlaCompatibilityStatus::Approximated
                                    },
                                    el_loc.clone(),
                                    if options.expand_variable_width_strokes {
                                        "Variable-width stroke expanded into a closed filled contour for SWF."
                                    } else {
                                        "The stroke uses a constant width. Enable variable-width stroke expansion to preserve the profile."
                                    },
                                );
                            }
                        }
                        ElementKind::Path { .. } => {
                            if !el.stroke_width_profile().is_default() {
                                report.push(
                                    "swf_variable_width_stroke",
                                    FlaCompatibilityCategory::ShapesAndPaints,
                                    if options.expand_variable_width_strokes {
                                        FlaCompatibilityStatus::Baked
                                    } else {
                                        FlaCompatibilityStatus::Approximated
                                    },
                                    el_loc.clone(),
                                    if options.expand_variable_width_strokes {
                                        "Variable-width stroke expanded into a closed filled contour for SWF."
                                    } else {
                                        "The stroke uses a constant width. Enable variable-width stroke expansion to preserve the profile."
                                    },
                                );
                            }
                        }
                        ElementKind::TextBox { .. } | ElementKind::Text { .. } => {
                            if prepared_opt.is_none()
                                && text::outline(el, options)
                                && let Err(error) =
                                    swf_text_outline(project, el, &mut outline_fonts)
                            {
                                report.push(
                                    "swf_text_outline_failed",
                                    FlaCompatibilityCategory::TextAndFonts,
                                    FlaCompatibilityStatus::Blocking,
                                    &el_loc,
                                    format!("Cannot outline this field. {error}"),
                                );
                                continue;
                            }
                            text::preflight(
                                el,
                                options,
                                strict,
                                &font_issues,
                                &mut report,
                                &el_loc,
                            );
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    if has_avm1_scripts && !options.scriptless_mode {
        let stripped = strip_script_comments(&crate::publish::script_corpus(project));
        if avm1_calls_mouse_pointer_lock(&stripped) {
            report.push(
                "swf_avm1_html5_pointer_lock_ignored",
                FlaCompatibilityCategory::Scripts,
                FlaCompatibilityStatus::Approximated,
                "project",
                "Mouse.lock()/Mouse.unlock() is an HTML5 Pointer Lock host extension; standalone Flash Player 8 AVM1 evaluates it as a no-op."
                    .to_owned(),
            );
        }
    }

    if has_avm1_scripts && has_avm2_scripts && !options.scriptless_mode {
        report.push(
            "swf_mixed_avm1_avm2_scripts",
            FlaCompatibilityCategory::Scripts,
            FlaCompatibilityStatus::Blocking,
            "project",
            "Project mixes AVM1 (AS1/AS2) and AVM2 (AS3) scripts; enable scriptless_mode or unify script language before SWF publish."
                .to_owned(),
        );
    }

    outline_fonts.report_substitutions(&mut report);
    if strict {
        enforce_strict(&mut report);
    }
    if report.can_proceed() {
        companions::check(project, options, strict, &mut report);
    }
    report
}

/// Approximations and explicit lossy encoders are never exact. Intentional
/// exclusions (hidden layers, Visuals Only) are independent publish choices.
pub(super) fn enforce_strict(report: &mut FlaCompatibilityReport) {
    for item in &mut report.items {
        if item.disposition == FlaCompatibilityStatus::Approximated
            || matches!(
                item.code.as_str(),
                "swf_bitmap_jpeg_reencoded" | "swf_video_bitmap_frames"
            )
        {
            item.disposition = FlaCompatibilityStatus::Blocking;
            item.message.push_str(" Strict SWF export disallows this approximation. Adjust the content or disable strict mode.");
        }
    }
}

fn strip_script_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i += 2;
                while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
                    i += 1;
                }
                continue;
            }
            if bytes[i + 1] == b'*' {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
                out.push(' ');
                continue;
            }
        }
        if b == b'"' || b == b'\'' {
            let quote = b;
            out.push(b as char);
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    if let Some(ch) = src[i..].chars().next() {
                        out.push(ch);
                        i += ch.len_utf8();
                    }
                    if i < bytes.len()
                        && let Some(ch2) = src[i..].chars().next()
                    {
                        out.push(ch2);
                        i += ch2.len_utf8();
                    }
                    continue;
                }
                let c = bytes[i];
                if let Some(ch) = src[i..].chars().next() {
                    out.push(ch);
                    i += ch.len_utf8();
                } else {
                    i += 1;
                }
                if c == quote || c == b'\n' || c == b'\r' {
                    break;
                }
            }
            continue;
        }
        if let Some(ch) = src[i..].chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            i += 1;
        }
    }
    out
}

fn avm1_calls_mouse_pointer_lock(code_no_comments: &str) -> bool {
    let compact: String = code_no_comments
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    [
        "Mouse.lock(",
        "Mouse.unlock(",
        "Mouse[\"lock\"](",
        "Mouse['lock'](",
        "Mouse[\"unlock\"](",
        "Mouse['unlock'](",
    ]
    .iter()
    .any(|pat| compact.contains(pat))
}

// A generated ABC QName is looked up by string. A legacy linkage can contain
// hyphens even though a class declaration in an ActionScript source file cannot.
// Keep the original name so getDefinitionByName still resolves the symbol.
fn is_dynamic_linkage(link: &str) -> bool {
    let (pkg, name) = link
        .rsplit_once('.')
        .map_or((None, link), |(pkg, name)| (Some(pkg), name));
    pkg.is_none_or(is_valid_as3_qname)
        && name.contains('-')
        && is_valid_as3_qname(&name.replace('-', "_"))
}
