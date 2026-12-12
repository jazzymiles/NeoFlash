use neoflash_core::Project;
use neoflash_export::{
    AepOptions, AtlasFormat, AtlasOptions, AudioExportOptions, AudioExportPolicy, AudioFormat,
    BannerOptions, FontExportPolicy, HtmlPublishConfig, HtmlRenderMode, HtmlScaleMode,
    HtmlStageAlign, ImageExportFormat, ImageExportOptions, ImageExportRange, LottieOptions,
    NetworkPreset, NetworkStartupEstimate, PlannedExportOutputs, PublishDeliveryRoute,
    PublishOptions, PublishProfile, SizeLevel, SvgOptions, VideoFormat, VideoOptions,
    XcodeExportOptions, XcodeScriptBundle, commit_staged_files_atomically, export_profile_json,
    export_xcode_project, import_profile_json, load_cli_project_source, load_profiles_from_project,
    path_is_inside_dir, paths_refer_to_same_file, reserve_temp_file, resolve_atlas_output_paths,
    resolve_builtin_publish_profile, resolve_criteo_output_path, simulate_network_startup,
};
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// Structured output returned by [`run_with_args`] for CLI execution and integration tests.
#[derive(Clone, Debug, Default)]
pub struct CliRunOutput {
    pub exported_index: Option<PathBuf>,
    pub exported_profile_path: Option<PathBuf>,
    pub exported_xcodeproj: Option<PathBuf>,
    pub active_profile: Option<PublishProfile>,
    pub network_estimate: Option<NetworkStartupEstimate>,
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    run_with_args(env::args().skip(1)).map(|_| ())
}

fn run_xcode_subcommand<I>(mut args: I) -> Result<CliRunOutput, Box<dyn std::error::Error>>
where
    I: Iterator<Item = String>,
{
    let mut source: Option<PathBuf> = None;
    let mut demo = false;
    let mut output = PathBuf::from("target/artifacts/xcode");
    let mut options = XcodeExportOptions::default();
    let mut scripts_json_path: Option<PathBuf> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => demo = true,
            "--output" | "--out" | "-o" => {
                output = PathBuf::from(args.next().ok_or("--output requires a directory")?);
            }
            "--bundle-id-prefix" => {
                options.bundle_identifier_prefix = args
                    .next()
                    .ok_or("--bundle-id-prefix requires a reverse-DNS prefix")?;
            }
            "--overwrite-app-shell" => {
                options.overwrite_app_shell = true;
            }
            "--jpeg-quality" => {
                options.jpeg_quality = args
                    .next()
                    .ok_or("--jpeg-quality requires an integer 1..=100")?
                    .parse()?;
            }
            "--scripts-json" => {
                scripts_json_path = Some(PathBuf::from(
                    args.next()
                        .ok_or("--scripts-json requires an XcodeScriptBundle JSON path")?,
                ));
            }
            "--help" | "-h" => {
                println!(
                    "neoflash-export xcode (<project.nflash> | --demo) [--output DIR] [--bundle-id-prefix PREFIX] [--overwrite-app-shell] [--jpeg-quality 1..100] [--scripts-json FILE.json]  [Experimental]"
                );
                return Ok(CliRunOutput::default());
            }
            _ if arg.starts_with('-') => {
                return Err(format!("Unknown xcode option: {arg}").into());
            }
            _ => {
                if source.replace(PathBuf::from(arg)).is_some() {
                    return Err("Supply one source project".into());
                }
            }
        }
    }

    if demo && source.is_some() {
        return Err("Choose a project or --demo".into());
    }
    if options.base_dir.is_none() {
        options.base_dir = source
            .as_ref()
            .and_then(|p| p.parent())
            .filter(|p| !p.as_os_str().is_empty())
            .map(std::path::Path::to_path_buf);
    }
    let mut planned = PlannedExportOutputs::default();
    planned.add_owned_dir(&output);
    enforce_cli_output_preflight(source.as_deref(), None, &planned)?;

    let project = if demo {
        Project::demo()
    } else {
        let path = source.ok_or("Supply a project or --demo")?;
        load_cli_project_source(&path)?
            .with_resolved_script_language()
            .into_owned()
    };
    let scripts: Option<XcodeScriptBundle> = match scripts_json_path {
        Some(path) => Some(serde_json::from_str(&fs::read_to_string(path)?)?),
        None => None,
    };
    let report = export_xcode_project(&project, &output, &options, scripts.as_ref())?;
    println!(
        "Xcode project export [Experimental]: {} (scheme {}, {} symbols, {} resources)",
        report.xcodeproj_path.display(),
        report.scheme_name,
        report.symbol_count,
        report.resource_files.len()
    );
    for item in &report.preflight_items {
        eprintln!("Note [{} @ {}]: {}", item.code, item.location, item.message);
    }
    Ok(CliRunOutput {
        exported_xcodeproj: Some(report.xcodeproj_path),
        ..CliRunOutput::default()
    })
}

pub fn run_with_args<I, S>(raw_args: I) -> Result<CliRunOutput, Box<dyn std::error::Error>>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut args = raw_args.into_iter().map(Into::into).peekable();
    if args.peek().is_some_and(|first| first == "xcode") {
        let _ = args.next();
        return run_xcode_subcommand(args);
    }
    let mut source = None;
    let mut demo = false;
    let mut clean = false;
    let mut preview = false;
    let mut size_report = false;
    let mut size_estimate = false;
    let mut has_output = false;
    let mut has_size_level = false;
    let mut level = "full".to_owned();
    let mut runtime_url = None;
    let mut shared_runtime = None;
    let mut desktop_output = None;
    let mut lottie_output = None;
    let mut video_output = None;
    let mut audio_output = None;
    let mut svg_output = None;
    let mut atlas_output = None;
    let mut atlas_format_override: Option<AtlasFormat> = None;
    let mut atlas_extrude: u32 = 0;
    let mut banner_output: Option<PathBuf> = None;
    let mut banner_max_gzip: Option<usize> = None;
    let mut aep_output: Option<PathBuf> = None;
    let mut sequence_output: Option<PathBuf> = None;
    let mut audio_format = None;
    let mut symbol_query = None;
    let mut lottie_pretty = false;
    let mut scale_mode: Option<HtmlScaleMode> = None;
    let mut stage_align: Option<HtmlStageAlign> = None;
    let mut allow_fullscreen: Option<bool> = None;
    let mut render_mode: Option<HtmlRenderMode> = None;
    let mut pack_sprite_sheets = false;
    let mut assets_folder = false;
    let mut single_file = false;
    let mut asset_root = None;
    let mut export_profile_path: Option<PathBuf> = None;
    let mut import_profile_path: Option<PathBuf> = None;
    let mut profile_selector: Option<String> = None;
    let mut simulate_network_preset: Option<NetworkPreset> = None;
    let mut output = PathBuf::from("target/artifacts/html5");
    let mut runtime = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/web-runtime");
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--demo" => demo = true,
            "--clean" => clean = true,
            "--preview" => preview = true,
            "--size-report" => size_report = true,
            "--size-estimate" => size_estimate = true,
            "--pretty" => lottie_pretty = true,
            "--export-profile" => {
                export_profile_path = Some(PathBuf::from(
                    args.next()
                        .ok_or("--export-profile requires an output .json file path")?,
                ));
            }
            "--import-profile" => {
                import_profile_path = Some(PathBuf::from(
                    args.next()
                        .ok_or("--import-profile requires an input .json file path")?,
                ));
            }
            "--profile" => {
                profile_selector = Some(
                    args.next()
                        .ok_or("--profile requires a profile name or ID")?,
                );
            }
            "--simulate-network" => {
                let raw = args.next().ok_or(
                    "--simulate-network requires a preset (fast-3g|slow-3g|cable|offline-local|<kbps>/<rtt_ms>)",
                )?;
                simulate_network_preset = Some(NetworkPreset::parse(&raw)?);
            }
            "--desktop" => {
                desktop_output = Some(PathBuf::from(
                    args.next()
                        .ok_or("--desktop requires an output directory")?,
                ))
            }
            "--lottie" => {
                lottie_output = Some(PathBuf::from(
                    args.next()
                        .ok_or("--lottie requires an output .json or .lottie file")?,
                ))
            }
            "--video" => {
                video_output = Some(PathBuf::from(
                    args.next().ok_or("--video requires an output file path")?,
                ))
            }
            "--audio" => {
                audio_output = Some(PathBuf::from(
                    args.next()
                        .ok_or("--audio requires an output .wav/.mp3/.ogg/.flac/.m4a/.aac file")?,
                ))
            }
            "--svg" => {
                svg_output = Some(PathBuf::from(
                    args.next().ok_or("--svg requires an output .svg file")?,
                ))
            }
            "--atlas" | "--sprite-sheet" => {
                atlas_output = Some(PathBuf::from(
                    args.next()
                        .ok_or("--atlas requires an output .json, .xml, or .css file")?,
                ))
            }
            "--atlas-format" => {
                let raw = args
                    .next()
                    .ok_or("--atlas-format requires json-hash|json-array|starling|easeljs|css")?;
                atlas_format_override = Some(match raw.to_ascii_lowercase().as_str() {
                    "json" | "json-hash" | "json_hash" | "hash" => AtlasFormat::JsonHash,
                    "json-array" | "json_array" | "array" => AtlasFormat::JsonArray,
                    "xml" | "starling" | "starling-xml" => AtlasFormat::StarlingXml,
                    "easel" | "easeljs" | "createjs" => AtlasFormat::EaselJs,
                    "css" => AtlasFormat::Css,
                    other => return Err(format!("Unsupported --atlas-format: {other}").into()),
                });
            }
            "--atlas-extrude" => {
                atlas_extrude = args
                    .next()
                    .ok_or("--atlas-extrude requires a pixel count")?
                    .parse()?;
            }
            "--banner" => {
                banner_output = Some(PathBuf::from(
                    args.next()
                        .ok_or("--banner requires an output .html file")?,
                ));
            }
            "--banner-max-gzip" => {
                banner_max_gzip = Some(
                    args.next()
                        .ok_or("--banner-max-gzip requires a byte limit")?
                        .parse()?,
                );
            }
            "--aep" | "--after-effects" => {
                aep_output = Some(PathBuf::from(
                    args.next()
                        .ok_or("--aep requires an output .aep, .aepx, or .jsx file")?,
                ));
            }
            "--sequence" => {
                sequence_output = Some(PathBuf::from(
                    args.next()
                        .ok_or("--sequence requires an output base file path")?,
                ));
            }
            "--audio-format" => {
                let fmt = args
                    .next()
                    .ok_or("--audio-format requires wav|mp3|ogg|flac|aac")?;
                audio_format = Some(AudioFormat::parse(&fmt)?);
            }
            "--symbol" => {
                symbol_query = Some(args.next().ok_or("--symbol requires a symbol ID or name")?)
            }
            "--output" => {
                has_output = true;
                output = PathBuf::from(args.next().ok_or("--output requires a directory")?)
            }
            "--runtime" => {
                runtime = PathBuf::from(args.next().ok_or("--runtime requires a directory")?)
            }
            "--size-level" => {
                has_size_level = true;
                level = args.next().ok_or("--size-level requires a level")?;
            }
            "--runtime-url" => {
                runtime_url = Some(args.next().ok_or("--runtime-url requires a URL")?)
            }
            "--shared-runtime" => {
                shared_runtime = Some(PathBuf::from(
                    args.next().ok_or("--shared-runtime requires a directory")?,
                ))
            }
            "--scale-mode" => {
                let raw = args.next().ok_or("--scale-mode requires a mode")?;
                scale_mode = Some(match raw.to_ascii_lowercase().as_str() {
                    "fit" | "fit_keep_ratio" | "showall" | "show_all" => {
                        HtmlScaleMode::FitKeepRatio
                    }
                    "no-scale" | "no_scale" | "noscale" | "100%" => HtmlScaleMode::NoScale,
                    "exact-fit" | "exact_fit" | "exactfit" | "stretch" => HtmlScaleMode::ExactFit,
                    "fill-crop" | "fill_crop" | "noborder" | "no_border" => HtmlScaleMode::FillCrop,
                    other => return Err(format!("Unsupported --scale-mode: {other}").into()),
                });
            }
            "--stage-align" => {
                let raw = args.next().ok_or("--stage-align requires an alignment")?;
                stage_align = Some(match raw.to_ascii_uppercase().as_str() {
                    "" | "C" | "CENTER" => HtmlStageAlign::Center,
                    "T" | "TOP" => HtmlStageAlign::Top,
                    "B" | "BOTTOM" => HtmlStageAlign::Bottom,
                    "L" | "LEFT" => HtmlStageAlign::Left,
                    "R" | "RIGHT" => HtmlStageAlign::Right,
                    "TL" | "LT" | "TOP_LEFT" | "TOP-LEFT" => HtmlStageAlign::TopLeft,
                    "TR" | "RT" | "TOP_RIGHT" | "TOP-RIGHT" => HtmlStageAlign::TopRight,
                    "BL" | "LB" | "BOTTOM_LEFT" | "BOTTOM-LEFT" => HtmlStageAlign::BottomLeft,
                    "BR" | "RB" | "BOTTOM_RIGHT" | "BOTTOM-RIGHT" => HtmlStageAlign::BottomRight,
                    other => return Err(format!("Unsupported --stage-align: {other}").into()),
                });
            }
            "--no-fullscreen" => allow_fullscreen = Some(false),
            "--allow-fullscreen" => allow_fullscreen = Some(true),
            "--render-mode" => {
                let raw = args
                    .next()
                    .ok_or("--render-mode requires 'canvas' or 'dom'")?;
                render_mode = Some(HtmlRenderMode::parse(&raw)?);
            }
            "--pack-sprite-sheet" | "--sprite-sheets" => pack_sprite_sheets = true,
            "--assets-folder" => assets_folder = true,
            "--single-file" => single_file = true,
            "--asset-root" => {
                asset_root = Some(PathBuf::from(
                    args.next().ok_or("--asset-root requires a directory")?,
                ))
            }
            "--help" | "-h" => {
                println!(
                    "neoflash-export <project.nflash> | --demo [--output DIR|FILE.html] [--single-file] [--asset-root DIR] [--runtime DIR] [--size-report]\n  [--size-level full|balanced|compact|shared] [--runtime-url URL] [--size-estimate]\n  [--export-profile FILE.json] [--import-profile FILE.json] [--profile NAME_OR_ID]\n  [--simulate-network fast-3g|slow-3g|cable|offline-local|<kbps>/<rtt_ms>]\n  [--svg FILE.svg] [--sequence DIR|FILE.png|.jpg|.webp|.gif|.bmp|.svg|.pdf|.psd|.ai]\n  [--atlas FILE.json|.xml|.css|.png|.jpg|.webp] [--atlas-format json-hash|json-array|starling|easeljs|css] [--atlas-extrude PIXELS]\n  [--aep FILE.jsx|.aep|.aepx] [--lottie FILE.json|.lottie] [--symbol ID_OR_NAME] [--pretty]\n  [--video FILE.mp4|.webm|.mov|.gif|.png] [--audio FILE.wav|.mp3|.ogg|.flac|.m4a|.aac] [--audio-format wav|mp3|ogg|flac|aac]\nneoflash-export xcode (<project.nflash> | --demo) [--output DIR] [--bundle-id-prefix PREFIX] [--overwrite-app-shell] [--jpeg-quality 1..100] [--scripts-json FILE.json]  [Experimental]\nneoflash-export --shared-runtime DIR [--runtime DIR]"
                );
                return Ok(CliRunOutput::default());
            }
            _ if arg.starts_with('-') => return Err(format!("Unknown option: {arg}").into()),
            _ => {
                if source.replace(PathBuf::from(arg)).is_some() {
                    return Err("Supply one source project".into());
                }
            }
        }
    }
    if (single_file || asset_root.is_some())
        && (shared_runtime.is_some()
            || desktop_output.is_some()
            || lottie_output.is_some()
            || video_output.is_some()
            || audio_output.is_some()
            || svg_output.is_some()
            || atlas_output.is_some()
            || banner_output.is_some()
            || aep_output.is_some()
            || sequence_output.is_some())
    {
        return Err("--single-file and --asset-root are HTML5 options".into());
    }
    if let Some(dir) = shared_runtime {
        let folder = neoflash_export::export_shared_runtime(&dir, &runtime)?;
        println!("Shared HTML5 runtime: {}", folder.display());
        return Ok(CliRunOutput::default());
    }
    if demo && source.is_some() {
        return Err("Choose a project or --demo".into());
    }
    let source_path_for_guards = source.clone();
    let source_base_dir = source
        .as_ref()
        .and_then(|p| p.parent())
        .filter(|p| !p.as_os_str().is_empty())
        .map(std::path::Path::to_path_buf);
    let project = if demo {
        Project::demo()
    } else {
        let path = source.ok_or("Supply a project or --demo")?;
        if let Some(ref prof_out) = export_profile_path
            && (paths_refer_to_same_file(&path, prof_out)
                || (path.is_dir() && path_is_inside_dir(prof_out, &path)))
        {
            return Err(format!(
                "Refusing to overwrite source project '{}' with --export-profile '{}'",
                path.display(),
                prof_out.display()
            )
            .into());
        }
        load_cli_project_source(&path)?
    };
    // Resolve the documented ID-or-name argument once. The lower-level image,
    // SVG, atlas and composition exporters require an exact symbol ID.
    let symbol_id = symbol_query
        .as_deref()
        .map(|query| {
            if let Some(symbol) = project.symbol(query) {
                return Ok(symbol.id.clone());
            }
            let mut matches = project.symbols.iter().filter(|s| s.name == query);
            let symbol = matches
                .next()
                .ok_or_else(|| format!("Symbol '{query}' was not found"))?;
            if matches.next().is_some() {
                return Err(format!(
                    "Multiple symbols named '{query}'. Use --symbol with an ID."
                ));
            }
            Ok(symbol.id.clone())
        })
        .transpose()?;
    if let Some(desktop_dir) = desktop_output {
        let mut planned = PlannedExportOutputs::default();
        planned.add_owned_dir(&desktop_dir);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let options = PublishOptions {
            fonts: FontExportPolicy::Embed,
            size: SizeLevel::Full,
            audio: AudioExportPolicy::Original,
        };
        let export_res = neoflash_export::export_desktop_app(
            &project,
            &desktop_dir,
            &runtime,
            &options,
            &HtmlPublishConfig::clean_publish_default(),
        );
        let app_dir = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!("Desktop app export: {}", app_dir.display());
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(svg_path) = svg_output {
        let mut planned = PlannedExportOutputs::default();
        planned.add_file(&svg_path);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let export_res = neoflash_export::export_project_svg(
            &project,
            &svg_path,
            &SvgOptions {
                symbol_id: symbol_id.clone(),
                ..SvgOptions::default()
            },
        );
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!(
            "SVG export: {} ({} elements, {} defs, {}x{})",
            svg_path.display(),
            report.element_count,
            report.defs_count,
            report.width,
            report.height
        );
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(banner_path) = banner_output {
        let mut planned = PlannedExportOutputs::default();
        plan_cli_banner_outputs(&banner_path, &mut planned);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let mut opts = BannerOptions::default();
        if let Some(max_gz) = banner_max_gzip {
            opts.max_gzip_bytes = Some(max_gz);
        }
        let export_res = neoflash_export::export_native_banner_html(&project, &banner_path, &opts);
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!(
            "Native HTML5 banner: {} ({} bytes raw, {} bytes gzip, {} frames)",
            report.html_path.display(),
            report.raw_bytes,
            report.gzip_bytes,
            report.frame_count
        );
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(aep_path) = aep_output {
        let mut planned = PlannedExportOutputs::default();
        plan_cli_aep_outputs(&aep_path, &mut planned);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let export_res = neoflash_export::export_project_aep(
            &project,
            &aep_path,
            &AepOptions {
                symbol: symbol_id.clone(),
                base_dir: source_base_dir.clone(),
                ..AepOptions::default()
            },
        );
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        let total_layers = report.vector_shape_layer_count
            + report.text_layer_count
            + report.precomp_layer_count
            + report.footage_layer_count;
        println!(
            "After Effects export: {} ({} comps, {} layers, {} expressions, {} markers, {} footage)",
            report.output_path.display(),
            report.composition_count,
            total_layers,
            report.expression_count,
            report.marker_count,
            report.footage_files.len()
        );
        for diag in &report.diagnostics {
            eprintln!("Note [{} @ {}]: {}", diag.code, diag.location, diag.message);
        }
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(seq_path) = sequence_output {
        let (format, seq_path) = ImageExportFormat::sequence_target(&seq_path, None)?;
        let mut planned = PlannedExportOutputs::default();
        plan_cli_sequence_outputs(&seq_path, format.extension(), &mut planned);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let mut opts = ImageExportOptions::for_project(&project, 0);
        opts.format = format;
        opts.symbol_id = symbol_id;
        opts.range = ImageExportRange::WholeMovie;
        let export_res = neoflash_export::export_project_image(&project, &seq_path, &opts);
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!(
            "Sequence export: {} file(s) ({} bytes, {}x{}, {})",
            report.files.len(),
            report.total_bytes,
            report.width,
            report.height,
            report.format.label()
        );
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(atlas_path) = atlas_output {
        let ext = atlas_path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("json")
            .to_ascii_lowercase();
        let format = atlas_format_override.unwrap_or(match ext.as_str() {
            "xml" => AtlasFormat::StarlingXml,
            "css" => AtlasFormat::Css,
            _ => AtlasFormat::JsonHash,
        });
        let atlas_opts = AtlasOptions {
            image_format: neoflash_export::AtlasImageFormat::from_output_path(&atlas_path),
            symbol_id: symbol_id.clone(),
            format,
            extrude: atlas_extrude,
            ..AtlasOptions::default()
        };
        let (img_path, meta_path, stem, img_ext) =
            resolve_atlas_output_paths(&atlas_path, &atlas_opts);
        let parent = atlas_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        let mut planned = PlannedExportOutputs::default();
        planned.add_file(&meta_path);
        planned.add_file(&img_path);
        planned.add_numbered_family(parent, stem, [img_ext], true);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let export_res = neoflash_export::export_project_atlas(&project, &atlas_path, &atlas_opts);
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!(
            "Atlas export: {} + {} ({}x{}, {} frames, {} unique)",
            report.image_path.display(),
            report.metadata_path.display(),
            report.sheet_width,
            report.sheet_height,
            report.frame_count,
            report.unique_sprites
        );
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(lottie_path) = lottie_output {
        let mut planned = PlannedExportOutputs::default();
        planned.add_file(&lottie_path);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let export_res = neoflash_export::export_project_lottie(
            &project,
            &lottie_path,
            &LottieOptions {
                symbol: symbol_id,
                pretty: lottie_pretty,
                ..LottieOptions::default()
            },
        );
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!(
            "Lottie export: {} ({} bytes, {} layers, {} frames)",
            lottie_path.display(),
            report.bytes,
            report.layer_count,
            report.frame_count
        );
        for warning in &report.warnings {
            eprintln!("Note: {warning}");
        }
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(video_path) = video_output {
        let inferred_format = VideoFormat::from_path(&video_path);
        let mut planned = PlannedExportOutputs::default();
        if inferred_format == Some(VideoFormat::PngSequence) {
            let parent = video_path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let stem = cli_sequence_stem(&video_path);
            planned.add_file(&video_path);
            planned.add_file(parent.join(".neoflash-sequences.json"));
            planned.add_numbered_family(parent, stem, ["png", "wav"], true);
        } else {
            planned.add_file(&video_path);
        }
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let format = VideoFormat::from_output_path(&video_path)?;
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let export_res = neoflash_export::export_project_video(
            &project,
            &video_path,
            &VideoOptions {
                format,
                codec: format.default_codec(),
                symbol: symbol_id,
                base_dir: source_base_dir,
                ..VideoOptions::default()
            },
        );
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!(
            "Video export: {} ({} bytes, {} frames, {}x{})",
            report.output_path.display(),
            report.bytes,
            report.frame_count,
            report.width,
            report.height
        );
        for warning in &report.warnings {
            eprintln!("Note: {warning}");
        }
        return Ok(cli_output_with_profile(staged_prof));
    }
    if let Some(audio_path) = audio_output {
        let mut planned = PlannedExportOutputs::default();
        planned.add_file(&audio_path);
        enforce_cli_output_preflight(
            source_path_for_guards.as_deref(),
            export_profile_path.as_deref(),
            &planned,
        )?;
        let inferred_format = match audio_format {
            Some(format) => format,
            None => AudioFormat::from_output_path(&audio_path)?,
        };
        let staged_prof = stage_cli_profile_if_requested(
            &project,
            export_profile_path.as_deref(),
            import_profile_path.as_deref(),
            profile_selector.as_deref(),
            runtime_url.as_deref(),
            has_size_level,
            &level,
            simulate_network_preset,
            render_mode,
        )?;
        let export_res = neoflash_export::export_project_audio(
            &project,
            &audio_path,
            &AudioExportOptions {
                format: inferred_format,
                ..AudioExportOptions::default()
            },
        );
        let report = finalize_with_staged_profile(export_res, staged_prof.as_ref())?;
        println!(
            "Audio export: {} ({} bytes, {:.1} s, {} Hz, {} ch, {})",
            audio_path.display(),
            report.bytes,
            report.duration_seconds,
            report.sample_rate,
            report.channels,
            report.format.label()
        );
        return Ok(cli_output_with_profile(staged_prof));
    }
    if size_report && !has_output {
        print!("{}", neoflash_export::format_size_report(&project)?);
        return Ok(CliRunOutput::default());
    }

    // Resolve active PublishProfile from --import-profile, stored project profiles, built-in presets, or CLI flags.
    let mut active_profile = resolve_cli_active_profile(
        &project,
        import_profile_path.as_deref(),
        profile_selector.as_deref(),
        runtime_url.as_deref(),
        has_size_level,
        &level,
        simulate_network_preset,
        render_mode,
    )?;

    active_profile.single_file |= single_file;
    if active_profile.single_file {
        active_profile.validate()?;
        if assets_folder {
            return Err("--assets-folder conflicts with --single-file".into());
        }
    }
    if asset_root.is_some()
        && active_profile.effective_delivery_route() != PublishDeliveryRoute::Html5
    {
        return Err("--asset-root requires an HTML5 target".into());
    }
    let mut cfg = if clean {
        HtmlPublishConfig::clean_publish_default()
    } else if preview {
        HtmlPublishConfig::preview_host_default()
    } else {
        HtmlPublishConfig::default()
    };
    cfg.single_file = active_profile.single_file;
    cfg.asset_root = asset_root;
    if let Some(sm) = scale_mode {
        cfg.scale_mode = sm;
    }
    if let Some(sa) = stage_align {
        cfg.stage_align = sa;
    }
    if let Some(fs_ok) = allow_fullscreen {
        cfg.allow_fullscreen = fs_ok;
    }
    cfg.render_mode = render_mode.unwrap_or_else(|| {
        if active_profile.render_mode != HtmlRenderMode::Canvas {
            active_profile.render_mode
        } else {
            project.html_render_mode()
        }
    });
    cfg.sprite_sheets = pack_sprite_sheets;
    cfg.assets_folder = assets_folder;
    if size_estimate && (cfg.single_file || cfg.asset_root.is_some()) {
        let estimate = neoflash_export::estimate_publish_options_cancellable_with_config(
            &project,
            &runtime,
            &active_profile.options,
            &cfg,
            || false,
        )?;
        println!("{}", serde_json::to_string_pretty(&estimate)?);
        return Ok(CliRunOutput::default());
    }
    if size_estimate {
        let url = runtime_url
            .as_deref()
            .unwrap_or("https://example.com/neoflash-runtime");
        let estimates = neoflash_export::estimate_publish_sizes(
            &project,
            &runtime,
            FontExportPolicy::Embed,
            url,
        )?;
        println!("{}", serde_json::to_string_pretty(&estimates)?);
        return Ok(CliRunOutput::default());
    }
    let mut cli_out = CliRunOutput {
        active_profile: Some(active_profile.clone()),
        ..CliRunOutput::default()
    };

    let effective_route = active_profile.effective_delivery_route();
    let profile_only =
        export_profile_path.is_some() && !has_output && simulate_network_preset.is_none();
    let simulate_only_without_runtime = simulate_network_preset.is_some()
        && !has_output
        && !runtime.join("neoflash_web.js").is_file()
        && matches!(
            effective_route,
            PublishDeliveryRoute::Html5 | PublishDeliveryRoute::DesktopApp
        );
    let runs_primary_export = !profile_only && !simulate_only_without_runtime;

    let mut planned = PlannedExportOutputs::default();
    if runs_primary_export {
        match effective_route {
            PublishDeliveryRoute::CriteoZip => {
                let archive = resolve_criteo_output_path(&project, &output)?;
                planned.add_file(archive);
            }
            PublishDeliveryRoute::NativeBanner => {
                plan_cli_banner_outputs(&output, &mut planned);
            }
            PublishDeliveryRoute::DesktopApp => {
                planned.add_owned_dir(&output);
            }
            PublishDeliveryRoute::Html5 => {
                if active_profile.single_file && neoflash_export::is_html_file_path(&output) {
                    planned.add_file(&output);
                } else {
                    planned.add_owned_dir(&output);
                }
                if !active_profile.single_file && simulate_network_preset.is_some() {
                    planned.add_file(output.join("network-simulation.json"));
                }
            }
        }
    }
    enforce_cli_output_preflight(
        source_path_for_guards.as_deref(),
        export_profile_path.as_deref(),
        &planned,
    )?;

    let staged_prof = if let Some(ref prof_out) = export_profile_path {
        Some(stage_profile_json(prof_out, &active_profile)?)
    } else {
        None
    };

    let run_res = (|| -> Result<CliRunOutput, Box<dyn std::error::Error>> {
        if profile_only {
            commit_staged_profile(staged_prof.as_ref())?;
            if let Some(ref prof_out) = export_profile_path {
                println!("Publish profile JSON: {}", prof_out.display());
                cli_out.exported_profile_path = Some(prof_out.clone());
            }
            return Ok(cli_out);
        }

        if let Some(preset) = simulate_network_preset {
            active_profile.network_profile.preset = preset;
            let sim_report = simulate_network_startup(&project, &active_profile)?;
            println!("Network startup simulation: {}", sim_report.summary_line());
            cli_out.network_estimate = Some(sim_report);
            if simulate_only_without_runtime {
                commit_staged_profile(staged_prof.as_ref())?;
                if let Some(ref prof_out) = export_profile_path {
                    println!("Publish profile JSON: {}", prof_out.display());
                    cli_out.exported_profile_path = Some(prof_out.clone());
                }
                return Ok(cli_out);
            }
        }

        let options = active_profile.options.clone();
        let host_override = clean
            || preview
            || scale_mode.is_some()
            || stage_align.is_some()
            || allow_fullscreen.is_some()
            || render_mode.is_some();
        let index = match effective_route {
            PublishDeliveryRoute::CriteoZip => {
                let archive = resolve_criteo_output_path(&project, &output)?;
                let budget = active_profile
                    .criteo_max_zip_kib
                    .map(|kib| kib as usize * 1024)
                    .unwrap_or(neoflash_export::DEFAULT_CRITEO_MAX_ZIP_BYTES);
                let report = neoflash_export::export_criteo_banner_zip(&project, &archive, budget)?;
                if size_report {
                    println!(
                        "Criteo ZIP: {} bytes (HTML: {} bytes)",
                        report.zip_bytes, report.html_bytes
                    );
                }
                archive
            }
            PublishDeliveryRoute::NativeBanner => {
                let mut opts = BannerOptions::default();
                if let Some(max_gz) = banner_max_gzip {
                    opts.max_gzip_bytes = Some(max_gz);
                }
                let report = neoflash_export::export_native_banner_html(&project, &output, &opts)?;
                if size_report {
                    println!("Banner HTML: {} bytes", report.raw_bytes);
                }
                report.html_path
            }
            PublishDeliveryRoute::DesktopApp => {
                let mut cfg = HtmlPublishConfig::clean_publish_default();
                if let Some(rm) = render_mode {
                    cfg.render_mode = rm;
                } else if active_profile.render_mode != HtmlRenderMode::Canvas {
                    cfg.render_mode = active_profile.render_mode;
                } else {
                    cfg.render_mode = project.html_render_mode();
                }
                neoflash_export::export_desktop_app(&project, &output, &runtime, &options, &cfg)?
            }
            PublishDeliveryRoute::Html5 => {
                let result = neoflash_export::export_html_with_report(
                    &project,
                    &output,
                    &runtime,
                    &options,
                    &cfg,
                    active_profile
                        .html_template
                        .as_deref()
                        .filter(|_| !host_override),
                )?;
                for warning in result.warnings {
                    eprintln!("Note: {warning}");
                }
                if size_report {
                    print!("{}", result.size_report);
                }
                result.index_path
            }
        };

        if effective_route == PublishDeliveryRoute::Html5
            && !active_profile.single_file
            && let Some(ref estimate) = cli_out.network_estimate
        {
            let sim_path = output.join("network-simulation.json");
            neoflash_export::atomic_write(
                &sim_path,
                serde_json::to_string_pretty(estimate)?.as_bytes(),
            )?;
        }

        commit_staged_profile(staged_prof.as_ref())?;
        if let Some(ref prof_out) = export_profile_path {
            println!("Publish profile JSON: {}", prof_out.display());
            cli_out.exported_profile_path = Some(prof_out.clone());
        }

        println!("HTML5 export: {}", index.display());
        cli_out.exported_index = Some(index);
        if size_report && effective_route != PublishDeliveryRoute::Html5 {
            let report = neoflash_export::format_size_report(&project)?;
            print!("{report}");
        }
        if effective_route != PublishDeliveryRoute::Html5 {
            for warning in neoflash_export::export_warnings(&project) {
                eprintln!("Note: {warning}");
            }
        }
        Ok(cli_out)
    })();

    if let Err(err) = run_res {
        cleanup_staged_profile(staged_prof.as_ref());
        return Err(err);
    }
    run_res
}

struct StagedProfileWrite {
    temp_path: PathBuf,
    target_path: PathBuf,
    profile: PublishProfile,
}

fn cli_output_with_profile(staged: Option<StagedProfileWrite>) -> CliRunOutput {
    match staged {
        Some(sp) => CliRunOutput {
            exported_profile_path: Some(sp.target_path),
            active_profile: Some(sp.profile),
            ..CliRunOutput::default()
        },
        None => CliRunOutput::default(),
    }
}

#[allow(clippy::too_many_arguments)]
fn resolve_cli_active_profile(
    project: &Project,
    import_profile_path: Option<&Path>,
    profile_selector: Option<&str>,
    runtime_url: Option<&str>,
    has_size_level: bool,
    level: &str,
    simulate_network_preset: Option<NetworkPreset>,
    render_mode: Option<HtmlRenderMode>,
) -> Result<PublishProfile, Box<dyn std::error::Error>> {
    let mut loaded_stored_or_preset = false;
    let mut active_profile = if let Some(import_path) = import_profile_path {
        let raw_json = fs::read_to_string(import_path)?;
        loaded_stored_or_preset = true;
        import_profile_json(&raw_json)?
    } else {
        let (stored_profiles, active_id) = load_profiles_from_project(project)?;
        if let Some(selector) = profile_selector {
            loaded_stored_or_preset = true;
            if let Some(found) = stored_profiles
                .into_iter()
                .find(|p| p.id == selector || p.name.eq_ignore_ascii_case(selector))
            {
                found
            } else if let Some(builtin) = resolve_builtin_publish_profile(selector, runtime_url)? {
                builtin
            } else {
                return Err(format!(
                    "Publish profile '{selector}' not found in project or built-in presets"
                )
                .into());
            }
        } else if let Some(ref act_id) = active_id {
            if let Some(found) = stored_profiles
                .iter()
                .find(|p| p.id == *act_id)
                .cloned()
                .or_else(|| stored_profiles.into_iter().next())
            {
                loaded_stored_or_preset = true;
                found
            } else {
                PublishProfile::default()
            }
        } else if let Some(first) = stored_profiles.into_iter().next() {
            loaded_stored_or_preset = true;
            first
        } else {
            PublishProfile::default()
        }
    };

    if has_size_level || !loaded_stored_or_preset {
        active_profile.options.size = SizeLevel::parse(level, runtime_url)?;
    }
    if let Some(preset) = simulate_network_preset {
        active_profile.network_profile.preset = preset;
    }
    if let Some(rm) = render_mode {
        active_profile.render_mode = rm;
    }
    Ok(active_profile)
}

#[allow(clippy::too_many_arguments)]
fn stage_cli_profile_if_requested(
    project: &Project,
    export_profile_path: Option<&Path>,
    import_profile_path: Option<&Path>,
    profile_selector: Option<&str>,
    runtime_url: Option<&str>,
    has_size_level: bool,
    level: &str,
    simulate_network_preset: Option<NetworkPreset>,
    render_mode: Option<HtmlRenderMode>,
) -> Result<Option<StagedProfileWrite>, Box<dyn std::error::Error>> {
    let Some(prof_out) = export_profile_path else {
        return Ok(None);
    };
    let profile = resolve_cli_active_profile(
        project,
        import_profile_path,
        profile_selector,
        runtime_url,
        has_size_level,
        level,
        simulate_network_preset,
        render_mode,
    )?;
    Ok(Some(stage_profile_json(prof_out, &profile)?))
}

fn stage_profile_json(
    dst: &Path,
    profile: &PublishProfile,
) -> Result<StagedProfileWrite, Box<dyn std::error::Error>> {
    if fs::symlink_metadata(dst).is_ok_and(|m| m.file_type().is_dir()) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::IsADirectory,
            format!(
                "cannot replace export profile '{}' because it is a directory",
                dst.display()
            ),
        )
        .into());
    }
    let json = export_profile_json(profile)?;
    let temp_path = reserve_temp_file(dst, json.as_bytes())?;
    Ok(StagedProfileWrite {
        temp_path,
        target_path: dst.to_path_buf(),
        profile: profile.clone(),
    })
}

fn commit_staged_profile(
    staged: Option<&StagedProfileWrite>,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(sp) = staged {
        commit_staged_files_atomically(&[(sp.temp_path.clone(), sp.target_path.clone())])?;
    }
    Ok(())
}

fn cleanup_staged_profile(staged: Option<&StagedProfileWrite>) {
    if let Some(sp) = staged {
        let _ = fs::remove_file(&sp.temp_path);
    }
}

fn finalize_with_staged_profile<T, E>(
    export_res: Result<T, E>,
    staged: Option<&StagedProfileWrite>,
) -> Result<T, Box<dyn std::error::Error>>
where
    E: Into<Box<dyn std::error::Error>>,
{
    match export_res {
        Ok(val) => {
            if let Err(commit_err) = commit_staged_profile(staged) {
                cleanup_staged_profile(staged);
                return Err(commit_err);
            }
            if let Some(sp) = staged {
                println!("Publish profile JSON: {}", sp.target_path.display());
            }
            Ok(val)
        }
        Err(err) => {
            cleanup_staged_profile(staged);
            Err(err.into())
        }
    }
}

fn enforce_cli_output_preflight(
    source_path: Option<&Path>,
    export_profile_path: Option<&Path>,
    planned: &PlannedExportOutputs,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(src) = source_path {
        if let Some(colliding) = planned.find_collision(src) {
            return Err(format!(
                "Refusing to overwrite source project '{}' with export output '{}'",
                src.display(),
                colliding.display()
            )
            .into());
        }
        if let Some(prof) = export_profile_path
            && (paths_refer_to_same_file(src, prof)
                || (src.is_dir() && path_is_inside_dir(prof, src)))
        {
            return Err(format!(
                "Refusing to overwrite source project '{}' with --export-profile '{}'",
                src.display(),
                prof.display()
            )
            .into());
        }
    }
    if let Some(prof) = export_profile_path
        && let Some(colliding) = planned.find_collision(prof)
    {
        return Err(format!(
            "Refusing colliding --export-profile '{}' with export output '{}'",
            prof.display(),
            colliding.display()
        )
        .into());
    }
    Ok(())
}

fn plan_cli_banner_outputs(banner_path: &Path, planned: &mut PlannedExportOutputs) {
    let is_dir_target = banner_path.is_dir() || banner_path.extension().is_none();
    let final_path = if is_dir_target {
        planned.add_owned_dir(banner_path);
        banner_path.join("index.html")
    } else {
        banner_path.to_path_buf()
    };
    planned.add_file(&final_path);
    if final_path
        .file_name()
        .is_some_and(|n| n.eq_ignore_ascii_case("index.html"))
    {
        let dir = final_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        planned.add_file(dir.join("neoflash-export.json"));
        planned.add_owned_dir(dir.join("assets"));
    }
}

fn plan_cli_aep_outputs(aep_path: &Path, planned: &mut PlannedExportOutputs) {
    let aep = aep_path.with_extension("aep");
    let builder_only = aep_path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsx"));
    if !builder_only {
        planned.add_file(&aep);
        planned.add_file(aep.with_extension("aepx"));
    }
    planned.add_file(aep.with_extension("jsx"));
    let stem = aep
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("project");
    let parent = aep_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    planned.add_owned_dir(parent.join(format!("{stem}_Footage")));
}

fn cli_sequence_stem(path: &Path) -> String {
    let raw = path
        .file_stem()
        .and_then(|v| v.to_str())
        .filter(|v| !v.is_empty())
        .unwrap_or("frame");
    raw.strip_suffix("_0001")
        .filter(|v| !v.is_empty())
        .unwrap_or(raw)
        .to_owned()
}

fn plan_cli_sequence_outputs(base: &Path, ext: &str, planned: &mut PlannedExportOutputs) {
    let dir = base
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let stem = cli_sequence_stem(base);
    planned.add_file(base.with_extension(ext));
    planned.add_file(dir.join(".neoflash-sequences.json"));
    planned.add_numbered_family(dir, stem, [ext], true);
}

fn main() {
    if let Err(error) = run() {
        eprintln!("{error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use neoflash_core::new_id;
    use neoflash_export::{NetworkSimulationProfile, store_profiles_in_project};

    #[test]
    fn cli_export_import_profile_and_simulate_network_alongside_package() {
        let tmp = env::temp_dir().join(format!(
            "neoflash-cli-profile-sim-{}-{}",
            std::process::id(),
            new_id("cli")
        ));
        let rt_dir = tmp.join("runtime");
        let out_dir = tmp.join("dist");
        fs::create_dir_all(&rt_dir).unwrap();
        fs::write(rt_dir.join("neoflash_web.js"), "var NeoFlashWasm;").unwrap();
        fs::write(rt_dir.join("neoflash_web_bg.wasm"), b"\0asm\x01\0\0\0").unwrap();

        let mut project = Project::demo();
        let mut custom_profile = PublishProfile::new(
            "Studio Compact",
            PublishOptions {
                fonts: FontExportPolicy::Subset,
                size: SizeLevel::Compact,
                audio: AudioExportPolicy::Mp3_96,
            },
        );
        custom_profile.html_template = Some(
            "<!doctype html><html><head><title>Profile:$TITLE</title>$SCRIPT_BUNDLE\n$RUNTIME_SCRIPT</head><body><canvas id=\"stage\" width=\"$WIDTH\" height=\"$HEIGHT\"></canvas></body></html>"
                .into(),
        );
        custom_profile.network_profile = NetworkSimulationProfile {
            preset: NetworkPreset::Slow3G,
            delayed_assets: Vec::new(),
            extra_asset_delay_ms: 0,
        };
        store_profiles_in_project(
            &mut project,
            std::slice::from_ref(&custom_profile),
            Some(&custom_profile.id),
        )
        .unwrap();

        let proj_path = tmp.join("project.nflash");
        fs::write(&proj_path, serde_json::to_string_pretty(&project).unwrap()).unwrap();

        // 1. Export active profile JSON via --export-profile
        let exported_profile_json_path = tmp.join("exported-profile.json");
        let export_res = run_with_args([
            proj_path.to_str().unwrap(),
            "--export-profile",
            exported_profile_json_path.to_str().unwrap(),
        ])
        .expect("CLI --export-profile");
        assert_eq!(
            export_res.exported_profile_path.as_deref(),
            Some(exported_profile_json_path.as_path())
        );
        let roundtrip_profile =
            import_profile_json(&fs::read_to_string(&exported_profile_json_path).unwrap())
                .expect("valid exported profile JSON");
        assert_eq!(roundtrip_profile.name, "Studio Compact");
        assert_eq!(roundtrip_profile.options.size, SizeLevel::Compact);

        // 2. Import profile JSON via --import-profile and simulate network startup (--simulate-network)
        // alongside exported HTML5 package
        let blank_proj_path = tmp.join("blank.nflash");
        fs::write(
            &blank_proj_path,
            serde_json::to_string_pretty(&Project::demo()).unwrap(),
        )
        .unwrap();

        for (preset_flag, expected_preset) in [
            ("slow-3g", NetworkPreset::Slow3G),
            ("fast-3g", NetworkPreset::Fast3G),
            ("cable", NetworkPreset::Cable5Mbps),
            ("offline-local", NetworkPreset::OfflineLocal),
            (
                "2400/60",
                NetworkPreset::Custom {
                    bandwidth_kbps: 2400,
                    latency_ms: 60,
                },
            ),
        ] {
            let sub_out = out_dir.join(preset_flag.replace('/', "_"));
            let run_out = run_with_args([
                blank_proj_path.to_str().unwrap(),
                "--import-profile",
                exported_profile_json_path.to_str().unwrap(),
                "--simulate-network",
                preset_flag,
                "--output",
                sub_out.to_str().unwrap(),
                "--runtime",
                rt_dir.to_str().unwrap(),
            ])
            .expect("CLI --import-profile and --simulate-network");

            let index_path = run_out.exported_index.expect("exported index.html");
            assert!(index_path.is_file());
            let html = fs::read_to_string(&index_path).unwrap();
            assert!(
                html.contains("<title>Profile:"),
                "imported profile HTML template must be applied"
            );

            let estimate = run_out
                .network_estimate
                .expect("NetworkStartupEstimate returned");
            assert_eq!(estimate.preset, expected_preset);
            assert!(estimate.initial_html_js_wasm_bytes > 0);
            assert!(sub_out.join("network-simulation.json").is_file());
        }

        // Asset layout changes the package without taking ownership of the profile's HTML.
        custom_profile.options.audio = AudioExportPolicy::Original;
        custom_profile.html_template = Some(
            "<title>Profile:$TITLE</title>$RUNTIME_SCRIPT<canvas id='stage'></canvas><script type='application/json' id='published'>$PROJECT_JSON</script>".into(),
        );
        fs::write(
            &exported_profile_json_path,
            export_profile_json(&custom_profile).unwrap(),
        )
        .unwrap();
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/animation/midnight-express.nflash");
        let assets = tmp.join("profile-assets");
        run_with_args([
            source.to_str().unwrap(),
            "--import-profile",
            exported_profile_json_path.to_str().unwrap(),
            "--size-level",
            "shared",
            "--runtime-url",
            "../player",
            "--assets-folder",
            "--pack-sprite-sheet",
            "--runtime",
            rt_dir.to_str().unwrap(),
            "--output",
            assets.to_str().unwrap(),
        ])
        .unwrap();
        let html = fs::read_to_string(assets.join("index.html")).unwrap();
        assert!(html.contains("<title>Profile:"));
        assert!(html.contains("src=\"../player/runtime.js\""));
        assert!(html.contains("src=\"bundle.js\""));
        let (_, block) = html.split_once("id='published'>").unwrap();
        let (payload, _) = block.split_once("</script>").unwrap();
        let embedded: serde_json::Value = serde_json::from_str(payload).unwrap();
        let raw = fs::read_to_string(assets.join("bundle.js")).unwrap();
        let json = raw
            .strip_prefix("globalThis.NeoFlashBundle = ")
            .unwrap()
            .strip_suffix(";\n")
            .unwrap();
        let bundle: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(embedded, bundle["project"]);
        assert_eq!(
            bundle["sprite_sheet"]["image_url"],
            "assets/sprite_sheet.png"
        );
        assert!(assets.join("assets/sprite_sheet.png").is_file());
        let audio_url = bundle["asset_urls"]["audio/whistle.wav"].as_str().unwrap();
        assert!(audio_url.starts_with("assets/") && assets.join(audio_url).is_file());

        project.set_html_render_mode(HtmlRenderMode::Dom);
        fs::write(&proj_path, project.to_json().unwrap()).unwrap();
        let canvas_out = tmp.join("canvas");
        run_with_args([
            proj_path.to_str().unwrap(),
            "--render-mode",
            "canvas",
            "--size-level",
            "full",
            "--runtime",
            rt_dir.to_str().unwrap(),
            "--output",
            canvas_out.to_str().unwrap(),
        ])
        .unwrap();
        let html = fs::read_to_string(canvas_out.join("index.html")).unwrap();
        assert!(html.contains("<canvas id=\"stage\""));
        assert!(!html.contains("<title>Profile:"));
        assert!(!html.contains("<neoflash-stage"));

        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn cli_xcode_subcommand_exports_valid_xcodeproj() {
        let tmp = env::temp_dir().join(format!(
            "neoflash-cli-xcode-{}-{}",
            std::process::id(),
            new_id("cli-xcode")
        ));
        let out_dir = tmp.join("XcodeOut");
        let res = run_with_args([
            "xcode",
            "--demo",
            "--output",
            out_dir.to_str().unwrap(),
            "--bundle-id-prefix",
            "org.neoflash.test",
            "--jpeg-quality",
            "90",
        ])
        .expect("CLI xcode subcommand");
        let xcodeproj = res.exported_xcodeproj.expect("exported .xcodeproj path");
        assert!(xcodeproj.join("project.pbxproj").is_file());
        assert!(
            out_dir
                .join("Generated/NeoFlashKit/NFDisplayList.swift")
                .is_file()
        );
        assert!(
            out_dir
                .join("Generated/Scenes/GeneratedScenes.swift")
                .is_file()
        );
        assert!(out_dir.join("App/ContentView.swift").is_file());
        assert!(out_dir.join("App/AppSwiftHost.swift").is_file());
        let _ = fs::remove_dir_all(tmp);
    }

    #[test]
    fn cli_export_profile_rejects_overwriting_source_project_and_aliases() {
        let tmp = env::temp_dir().join(format!(
            "neoflash-cli-profile-guard-{}-{}",
            std::process::id(),
            new_id("cli-guard")
        ));
        fs::create_dir_all(&tmp).unwrap();
        let proj_path = tmp.join("source.nflash");
        let original_bytes = Project::demo().to_json().unwrap().into_bytes();
        fs::write(&proj_path, &original_bytes).unwrap();

        let err = run_with_args([
            proj_path.to_str().unwrap(),
            "--export-profile",
            proj_path.to_str().unwrap(),
        ])
        .expect_err("identical input and --export-profile must be rejected");
        assert!(err.to_string().contains("Refusing to overwrite"));
        assert_eq!(fs::read(&proj_path).unwrap(), original_bytes);

        #[cfg(unix)]
        {
            let link_path = tmp.join("alias-source.nflash");
            std::os::unix::fs::symlink(&proj_path, &link_path).unwrap();
            let alias_err = run_with_args([
                proj_path.to_str().unwrap(),
                "--export-profile",
                link_path.to_str().unwrap(),
            ])
            .expect_err("symlink alias to source project must be rejected");
            assert!(alias_err.to_string().contains("Refusing to overwrite"));
            assert_eq!(fs::read(&proj_path).unwrap(), original_bytes);
        }

        let valid_profile_path = tmp.join("publish-profile.json");
        run_with_args([
            proj_path.to_str().unwrap(),
            "--export-profile",
            valid_profile_path.to_str().unwrap(),
        ])
        .expect("distinct JSON profile path succeeds");
        assert!(valid_profile_path.is_file());
        let saved_profile_bytes = fs::read(&valid_profile_path).unwrap();
        assert_eq!(fs::read(&proj_path).unwrap(), original_bytes);

        // [P2-01]: A failed write (e.g. directory collision) preserves existing profile & source bytes.
        let dir_collision = tmp.join("dir-target.json");
        fs::create_dir_all(&dir_collision).unwrap();
        assert!(
            run_with_args([
                proj_path.to_str().unwrap(),
                "--export-profile",
                dir_collision.to_str().unwrap(),
            ])
            .is_err()
        );
        assert_eq!(fs::read(&valid_profile_path).unwrap(), saved_profile_bytes);
        assert_eq!(fs::read(&proj_path).unwrap(), original_bytes);
        let _ = fs::remove_dir_all(tmp);
    }
}
