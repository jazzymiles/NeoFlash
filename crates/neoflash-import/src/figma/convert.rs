#![forbid(unsafe_code)]
//! Lowering [`FigmaDoc`] into layered [`neoflash_core::Project`] compositions, multi-page scenes,
//! bounded bitmap resources, and reusable Library `MovieClip` symbols (`T-249`, `T-312`).

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::{DynamicImage, GenericImageView, ImageEncoder, ImageFormat, ImageReader, Limits};
use neoflash_core::MAX_BITMAP_DIMENSION;

use super::page_layout::PageLayout;
use super::*;

/// Maximum distinct bitmap resources imported into `Project.resources` (`validation.rs` caps at 256).
mod assets_and_paints;
mod reflow;
mod symbols;

use assets_and_paints::*;
use reflow::*;

const MAX_IMPORTED_BITMAPS: usize = 256;
/// Directly placed bitmaps reserve mutable runtime buffers; vector paints can read their encoded Library image.
const MAX_PLACED_BITMAP_PIXELS: u64 = neoflash_core::MAX_BITMAP_BYTES as u64 / 4;
/// Safe ceiling for total raw encoded image bytes in `Project.resources` (`46 MiB < 64 MiB` and `< 128 MiB` JSON).
const MAX_TOTAL_IMAGE_RAW_BYTES: usize = 46 * 1024 * 1024;
/// Safe ceiling for a single encoded image resource (`14 MiB < 16 MiB`).
const MAX_SINGLE_IMAGE_RAW_BYTES: usize = 14 * 1024 * 1024;
/// Safe ceiling for total symbols in `Project.symbols` (`< 10,000` validation limit).
const MAX_PROJECT_SYMBOLS: usize = 9_200;
/// Safe ceiling for cached overridden component variants.
const MAX_VARIANT_SYMBOLS: usize = 2_400;
/// Safe ceiling for total authored `Element` records (`< 100,000` validation limit).
const MAX_AUTHORED_ELEMENTS: usize = 92_000;
/// Safe ceiling for expanded scene nodes across flattened scenes (`< 100,000` `evaluate::MAX_NODES`).
const MAX_EXPANDED_SCENE_NODES: usize = 90_000;
/// Safe ceiling for symbol nesting depth (`< 64` `evaluate::MAX_DEPTH`).
const MAX_SYMBOL_GRAPH_DEPTH: usize = 52;
/// Hard step ceiling per Auto Layout reflow pass so cyclic or diamond `INSTANCE` DAGs always finish in milliseconds.
const MAX_REFLOW_STEPS: usize = 100_000;

struct ReflowCtx {
    remaining_steps: usize,
    visiting_masters: HashSet<String>,
    hug_memo: HashMap<u64, (f64, f64)>,
}

impl ReflowCtx {
    fn new() -> Self {
        Self {
            remaining_steps: MAX_REFLOW_STEPS,
            visiting_masters: HashSet::new(),
            hug_memo: HashMap::new(),
        }
    }
}

trait MasterNodeRef {
    fn as_figma_node(&self) -> &FigmaNode;
}

impl MasterNodeRef for FigmaNode {
    #[inline]
    fn as_figma_node(&self) -> &FigmaNode {
        self
    }
}

impl MasterNodeRef for &FigmaNode {
    #[inline]
    fn as_figma_node(&self) -> &FigmaNode {
        self
    }
}

#[derive(Clone)]
struct BuiltSymbolInfo {
    symbol_id: String,
    width: f64,
    height: f64,
    expanded_nodes: usize,
    graph_depth: usize,
}

struct FigmaBuildCtx<'a, 'b> {
    options: &'a FigmaImportOptions,
    master_nodes: HashMap<String, &'b FigmaNode>,
    component_symbols: HashMap<String, BuiltSymbolInfo>,
    building_components: HashSet<String>,
    variant_cache: HashMap<u64, BuiltSymbolInfo>,
    reflow_ctx: ReflowCtx,
    image_resources: HashMap<String, (String, u32, u32)>,
    project: &'a mut Project,
    report: &'a mut ImportReport,
    authored_elements: usize,
    page_truncated: bool,
    warned_element_budget: bool,
    warned_expanded_budget: bool,
    warned_symbol_budget: bool,
    warned_override_budget: bool,
}

impl<'a, 'b> FigmaBuildCtx<'a, 'b> {
    fn warn_page_limit(&mut self, page: &FigmaNode, skipped: bool) {
        let outcome = if skipped {
            "Skipped this page"
        } else {
            "Imported only part of this page"
        };
        self.report.warning(
            if skipped { "figma-page-skipped" } else { "figma-page-truncated" },
            format!("{} ({})", page.name, page.id),
            format!("{outcome} because the selection exceeds NeoFlash's project size limits. Import this page separately or select fewer pages."),
        );
    }

    fn retain_page(&mut self, page: &FigmaNode, expanded_nodes: usize) -> bool {
        if !std::mem::take(&mut self.page_truncated) {
            return true;
        }
        self.warn_page_limit(page, expanded_nodes == 0);
        expanded_nodes > 0
    }

    fn lookup_image(&mut self, image_ref: &str, location: &str) -> Option<(String, u32, u32)> {
        if let Some(found) = self.image_resources.get(image_ref) {
            return Some(found.clone());
        }
        let low = image_ref.to_ascii_lowercase();
        if let Some(found) = self.image_resources.get(&low) {
            return Some(found.clone());
        }
        self.report.warning(
            "figma-missing-image-asset",
            location.to_owned(),
            format!("Figma image fill '{image_ref}' is unavailable or skipped; converted to placeholder shape."),
        );
        None
    }

    fn map_blend_mode(&mut self, raw: &str, location: &str) -> BlendMode {
        if !self.options.preserve_blend_modes {
            return BlendMode::Normal;
        }
        match raw {
            "" | "PASS_THROUGH" | "NORMAL" => BlendMode::Normal,
            "MULTIPLY" | "LINEAR_BURN" | "COLOR_BURN" => BlendMode::Multiply,
            "SCREEN" => BlendMode::Screen,
            "LIGHTEN" => BlendMode::Lighten,
            "DARKEN" => BlendMode::Darken,
            "DIFFERENCE" | "EXCLUSION" => BlendMode::Difference,
            "LINEAR_DODGE" | "ADD" | "COLOR_DODGE" | "PLUS_LIGHTER" => BlendMode::Add,
            "OVERLAY" | "SOFT_LIGHT" => BlendMode::Overlay,
            "HARD_LIGHT" => BlendMode::Hardlight,
            other => {
                self.report.warning(
                    "figma-blend-approximated",
                    location.to_owned(),
                    format!("Figma blend mode '{other}' approximated to Normal."),
                );
                BlendMode::Normal
            }
        }
    }

    fn map_effects(&mut self, effects: &[FigmaEffect], location: &str) -> Vec<FilterSpec> {
        let mut out = Vec::new();
        for eff in effects {
            match eff {
                FigmaEffect::DropShadow {
                    color,
                    offset_x,
                    offset_y,
                    radius,
                    inner,
                } => {
                    let distance = offset_x.hypot(*offset_y);
                    let angle = offset_y.atan2(*offset_x).to_degrees();
                    let rgb = (u32::from(color[0]) << 16)
                        | (u32::from(color[1]) << 8)
                        | u32::from(color[2]);
                    let alpha = (f64::from(color[3]) / 255.0).clamp(0.0, 1.0);
                    out.push(FilterSpec::DropShadow {
                        distance: distance.clamp(0.0, 255.0),
                        angle,
                        color: rgb,
                        alpha,
                        blur_x: (*radius).clamp(0.0, 255.0),
                        blur_y: (*radius).clamp(0.0, 255.0),
                        strength: 1.0,
                        quality: 2,
                        inner: *inner,
                        knockout: false,
                        hide_object: false,
                    });
                }
                FigmaEffect::LayerBlur { radius } => {
                    if radius.is_finite() && *radius > 0.0 {
                        out.push(FilterSpec::Blur {
                            blur_x: (*radius).clamp(0.0, 255.0),
                            blur_y: (*radius).clamp(0.0, 255.0),
                            quality: 2,
                        });
                    }
                }
                FigmaEffect::BackgroundBlur { radius } => {
                    if radius.is_finite() && *radius > 0.0 {
                        self.report.warning(
                            "figma-background-blur-approximated",
                            location.to_owned(),
                            format!(
                                "Figma BACKGROUND_BLUR ({radius:.1}px) approximated as editable layer Blur filter (backdrop-only compositing is not isolated from underlying layers)."
                            ),
                        );
                        out.push(FilterSpec::Blur {
                            blur_x: (*radius).clamp(0.0, 255.0),
                            blur_y: (*radius).clamp(0.0, 255.0),
                            quality: 2,
                        });
                    }
                }
            }
        }
        out.truncate(neoflash_core::MAX_OBJECT_FILTERS);
        out
    }

    fn node_transform(&self, node: &FigmaNode, offset_x: f64, offset_y: f64) -> Transform {
        let mut tf = Transform {
            x: node.x - offset_x,
            y: node.y - offset_y,
            rotation: node.rotation_deg,
            ..Transform::default()
        };

        if let Some([a, b, c, d, tx, ty]) = node.relative_transform
            && [a, b, c, d, tx, ty].iter().all(|v| v.is_finite())
        {
            tf.x = tx - offset_x;
            tf.y = ty - offset_y;
            let sx = a.hypot(b);
            let sy_abs = c.hypot(d);
            let det = a * d - b * c;
            let sign = if det < 0.0 { -1.0 } else { 1.0 };
            if sx > 1e-6 && sy_abs > 1e-6 {
                let rot = b.atan2(a).to_degrees();
                let y_angle = (-c * sign).atan2(d * sign).to_degrees();
                let mut skew = y_angle - rot;
                while skew <= -180.0 {
                    skew += 360.0;
                }
                while skew > 180.0 {
                    skew -= 360.0;
                }
                tf.rotation = if rot.abs() < 1e-5 { 0.0 } else { rot };
                tf.scale_x = if (sx - 1.0).abs() < 1e-5 { 1.0 } else { sx };
                let sy = sy_abs * sign;
                tf.scale_y = if (sy - 1.0).abs() < 1e-5 { 1.0 } else { sy };
                if skew.abs() > 1e-4 && skew.abs() < 89.9 {
                    tf.skew = skew;
                } else {
                    tf.skew = 0.0;
                }
            }
        }

        let finite_or = |v: f64, def: f64| if v.is_finite() { v } else { def };
        tf.x = finite_or(tf.x, 0.0).clamp(-100_000.0, 100_000.0);
        tf.y = finite_or(tf.y, 0.0).clamp(-100_000.0, 100_000.0);
        tf.scale_x = finite_or(tf.scale_x, 1.0).clamp(-1000.0, 1000.0);
        if tf.scale_x.abs() < 1e-4 {
            tf.scale_x = if tf.scale_x.is_sign_negative() {
                -1e-4
            } else {
                1e-4
            };
        }
        tf.scale_y = finite_or(tf.scale_y, 1.0).clamp(-1000.0, 1000.0);
        if tf.scale_y.abs() < 1e-4 {
            tf.scale_y = if tf.scale_y.is_sign_negative() {
                -1e-4
            } else {
                1e-4
            };
        }
        tf.rotation = finite_or(tf.rotation, 0.0).rem_euclid(360.0);
        tf.skew = finite_or(tf.skew, 0.0).clamp(-89.9, 89.9);
        tf.alpha = finite_or(node.opacity, 1.0).clamp(0.0, 1.0);
        tf
    }

    fn fallback_shape_commands(
        &self,
        node: &FigmaNode,
    ) -> (Vec<PathCommand>, Option<PrimitiveOptions>) {
        let w = (if node.width.is_finite() {
            node.width
        } else {
            100.0
        })
        .clamp(1.0, 32_768.0);
        let h = (if node.height.is_finite() {
            node.height
        } else {
            100.0
        })
        .clamp(1.0, 32_768.0);
        match node.node_type.as_str() {
            "ELLIPSE" => {
                if let Some(arc) = node.arc_data {
                    let s_deg = if arc.start_angle_rad.is_finite() {
                        arc.start_angle_rad.to_degrees().rem_euclid(360.0)
                    } else {
                        0.0
                    };
                    let span_rad = (arc.end_angle_rad - arc.start_angle_rad).abs();
                    let e_deg = if !arc.end_angle_rad.is_finite()
                        || span_rad >= std::f64::consts::TAU - 1e-4
                    {
                        360.0
                    } else {
                        arc.end_angle_rad.to_degrees().rem_euclid(360.0)
                    };
                    let oval_opts = OvalOptions {
                        start_angle: s_deg,
                        end_angle: e_deg,
                        inner_radius: (if arc.inner_radius_ratio.is_finite() {
                            arc.inner_radius_ratio * 100.0
                        } else {
                            0.0
                        })
                        .clamp(0.0, 99.0),
                        close_path: true,
                    };
                    (
                        oval_path_commands(w, h, oval_opts),
                        (!oval_opts.is_default()).then_some(PrimitiveOptions::Oval(oval_opts)),
                    )
                } else {
                    (oval_path_commands(w, h, OvalOptions::default()), None)
                }
            }
            "STAR" => {
                let pts = node.point_count.unwrap_or(5).clamp(3, 32);
                let inner = node
                    .star_inner_radius
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.382)
                    .clamp(0.05, 0.95);
                let (cmds, _) = polystar_path_commands(
                    [w * 0.5, h * 0.5],
                    w.min(h) * 0.5,
                    -std::f64::consts::FRAC_PI_2,
                    pts,
                    true,
                    inner,
                );
                (cmds, None)
            }
            "REGULAR_POLYGON" => {
                let pts = node.point_count.unwrap_or(5).clamp(3, 32);
                let (cmds, _) = polystar_path_commands(
                    [w * 0.5, h * 0.5],
                    w.min(h) * 0.5,
                    -std::f64::consts::FRAC_PI_2,
                    pts,
                    false,
                    0.5,
                );
                (cmds, None)
            }
            "LINE" => (
                vec![
                    PathCommand::MoveTo { x: 0.0, y: 0.0 },
                    PathCommand::LineTo { x: w, y: 0.0 },
                ],
                None,
            ),
            _ => {
                let max_r = 0.5 * w.min(h);
                let clamp_r = |v: f64| {
                    if v.is_finite() {
                        v.clamp(0.0, max_r)
                    } else {
                        0.0
                    }
                };
                // Convert Figma `[tl, tr, br, bl]` -> NeoFlash `[tl, tr, bl, br]`.
                let [tl, tr, br, bl] = node.corner_radii.map(clamp_r);
                let nf_radii = [tl, tr, bl, br];
                if nf_radii.iter().any(|&v| v > 0.0) {
                    let rect_opts = RectangleOptions {
                        corner_radii: nf_radii,
                        corners_locked: (nf_radii[0] - nf_radii[1]).abs() < 1e-6
                            && (nf_radii[0] - nf_radii[2]).abs() < 1e-6
                            && (nf_radii[0] - nf_radii[3]).abs() < 1e-6,
                    };
                    (
                        rectangle_path_commands(w, h, rect_opts),
                        (!rect_opts.is_default()).then_some(PrimitiveOptions::Rectangle(rect_opts)),
                    )
                } else {
                    (
                        rectangle_path_commands(w, h, RectangleOptions::default()),
                        None,
                    )
                }
            }
        }
    }
}

pub(super) fn build_project_from_figma_doc(
    mut doc: FigmaDoc,
    images: &mut FigmaImageArchive<'_>,
    options: &FigmaImportOptions,
    source_label: &str,
) -> Result<(Project, ImportReport), ImportError> {
    reflow_figma_doc(&mut doc);
    let mut project = Project::blank();
    project.name = sanitize_symbol_name(&doc.name);
    // Each static design page occupies exactly one frame, including the root scene.
    let root = project.root.clone();
    if let Some(scene) = project.symbol_mut(&root) {
        scene.timeline.frame_count = 1;
    }
    let mut report = ImportReport {
        source: source_label.to_owned(),
        format: ImportFormat::Figma,
        version: Some(if doc.version_label.is_empty() {
            "Figma".into()
        } else {
            doc.version_label.clone()
        }),
        can_import: false,
        statistics: Statistics::default(),
        diagnostics: Vec::new(),
        binary_fla: None,
        swf: None,
        swc: None,
    };

    if doc.pages.is_empty() {
        return Err(ImportError::Blocked(
            "Figma document contains no importable pages or frames.".into(),
        ));
    }

    // Separate user-visible `CANVAS` pages from Figma's hidden `Internal Only Canvas`!
    let all_user_pages: Vec<&FigmaNode> = {
        let non_internal: Vec<&FigmaNode> = doc.pages.iter().filter(|p| !p.internal_only).collect();
        if !non_internal.is_empty() {
            non_internal
        } else {
            doc.pages.iter().collect()
        }
    };

    let user_pages: Vec<&FigmaNode> = if let Some(sel_ids) = &options.selected_page_ids {
        if sel_ids.is_empty() {
            return Err(ImportError::Blocked(
                "No Figma pages were selected for import.".into(),
            ));
        }
        let mut by_id: HashMap<&str, &FigmaNode> = HashMap::with_capacity(all_user_pages.len());
        for &p in &all_user_pages {
            by_id.entry(p.id.as_str()).or_insert(p);
        }
        let mut chosen = Vec::with_capacity(sel_ids.len());
        let mut seen_ids = HashSet::new();
        for sid in sel_ids {
            if let Some(&page) = by_id.get(sid.as_str())
                && seen_ids.insert(sid.as_str())
            {
                chosen.push(page);
            }
        }
        if chosen.is_empty() {
            return Err(ImportError::Blocked(
                "None of the selected Figma page IDs exist in the document.".into(),
            ));
        }
        chosen
    } else {
        all_user_pages
    };

    let page_key = |page: &FigmaNode| std::ptr::from_ref(page) as usize;
    let mut layouts = HashMap::with_capacity(user_pages.len());
    let mut stage = (0, 0);
    for &page in &user_pages {
        let layout = PageLayout::measure(page, options.import_hidden_layers);
        if options.resize_stage_to_artboard
            && (page.visible || options.import_hidden_layers || options.selected_page_ids.is_some())
        {
            let (width, height) = layout.stage_extent();
            stage = (stage.0.max(width), stage.1.max(height));
            if layout.scale() < 1.0 {
                report.warning(
                    "figma-page-fitted-to-stage",
                    format!("{} ({})", page.name, page.id),
                    format!("Fit the complete {:.0} × {:.0} Figma page to {width} × {height} stage pixels at {:.2}% scale.", layout.width, layout.height, layout.scale() * 100.0),
                );
            }
        }
        layouts.insert(page_key(page), layout);
    }
    if stage != (0, 0) {
        project.width = stage.0.max(1);
        project.height = stage.1.max(1);
    }

    // Collect master `COMPONENT` / `SYMBOL` definitions across ALL pages (including `Internal Only Canvas`).
    let mut master_nodes: HashMap<String, &FigmaNode> = HashMap::new();
    let mut ordered_master_ids: Vec<String> = Vec::new();
    for page in &doc.pages {
        collect_master_nodes(page, &mut master_nodes, &mut ordered_master_ids, 0);
    }

    let selective =
        options.selected_page_ids.is_some() || options.page_mapping == FigmaPageMapping::Layers;

    let mut ctx = FigmaBuildCtx {
        options,
        master_nodes,
        component_symbols: HashMap::new(),
        building_components: HashSet::new(),
        variant_cache: HashMap::new(),
        reflow_ctx: ReflowCtx::new(),
        image_resources: HashMap::new(),
        project: &mut project,
        report: &mut report,
        authored_elements: 0,
        page_truncated: false,
        warned_element_budget: false,
        warned_expanded_budget: false,
        warned_symbol_budget: false,
        warned_override_budget: false,
    };

    // Lazily load, deduplicate, and downscale ONLY referenced embedded bitmap assets!
    prepare_referenced_images(
        &doc,
        &user_pages,
        &ordered_master_ids,
        selective,
        images,
        &mut ctx,
    );

    // Pre-materialize library components up to a safe cap ONLY in non-selective legacy `Scenes` mode
    // so uninstantiated components appear in design-system imports without slowing down page-selective
    // or 1-page-per-layer imports.
    if !selective {
        for cid in ordered_master_ids.into_iter().take(1_500) {
            if ctx.project.symbols.len() >= MAX_PROJECT_SYMBOLS / 2
                || ctx.authored_elements >= MAX_AUTHORED_ELEMENTS / 2
            {
                break;
            }
            let _ = ctx.ensure_component_symbol(&cid);
        }
    }

    ctx.page_truncated = false;
    match options.page_mapping {
        FigmaPageMapping::Layers => {
            let pages_for_layers: Vec<&FigmaNode> = if options.selected_page_ids.is_some() {
                user_pages.clone()
            } else {
                let vis: Vec<&FigmaNode> = user_pages
                    .iter()
                    .copied()
                    .filter(|p| p.visible || options.import_hidden_layers)
                    .collect();
                if vis.is_empty() {
                    vec![user_pages[0]]
                } else {
                    vis
                }
            };

            let mut expanded_used = 1usize;
            let mut page_layers = Vec::with_capacity(pages_for_layers.len());
            for (idx, page) in pages_for_layers.into_iter().enumerate() {
                let rem = MAX_EXPANDED_SCENE_NODES.saturating_sub(expanded_used);
                if rem == 0 || ctx.authored_elements >= MAX_AUTHORED_ELEMENTS {
                    ctx.warn_page_limit(page, true);
                    continue;
                }
                let (layer, p_exp) = ctx.build_single_layer_for_page(
                    page,
                    layouts[&page_key(page)],
                    idx,
                    idx == 0,
                    rem,
                );
                expanded_used = expanded_used.saturating_add(p_exp);
                if ctx.retain_page(page, p_exp) {
                    page_layers.push(layer);
                    ctx.report.statistics.layers += 1;
                    ctx.report.statistics.keyframes += 1;
                }
            }
            let root_id = ctx.project.root.clone();
            if let Some(root_sym) = ctx.project.symbol_mut(&root_id)
                && !page_layers.is_empty()
            {
                root_sym.timeline.layers = page_layers;
            }
        }
        FigmaPageMapping::Scenes => {
            let mut scene_pages = user_pages.iter().copied().filter(|p| {
                options.selected_page_ids.is_some() || p.visible || options.import_hidden_layers
            });
            let primary_page = scene_pages.next().unwrap_or(user_pages[0]);

            // Separate scenes are never evaluated at the same time.
            let scene_budget = MAX_EXPANDED_SCENE_NODES - 1;
            let (root_layers, root_exp) = ctx.build_page_layers(
                primary_page,
                layouts[&page_key(primary_page)],
                true,
                scene_budget,
            );
            ctx.retain_page(primary_page, root_exp);

            let root_id = ctx.project.root.clone();
            if let Some(root_sym) = ctx.project.symbol_mut(&root_id) {
                if (user_pages.len() > 1 || !doc.path_budget_skipped.is_empty())
                    && !primary_page.name.trim().is_empty()
                {
                    root_sym.name = sanitize_symbol_name(&primary_page.name);
                }
                if !root_layers.is_empty() {
                    root_sym.timeline.layers = root_layers;
                }
            }

            // Even an empty design page is an editable scene in the source page order.
            let mut scene_ids = vec![root_id];
            for (idx, extra_page) in scene_pages.enumerate() {
                if ctx.project.symbols.len() >= MAX_PROJECT_SYMBOLS
                    || ctx.authored_elements >= MAX_AUTHORED_ELEMENTS
                {
                    ctx.warn_page_limit(extra_page, true);
                    continue;
                }
                let (mut page_layers, p_exp) = ctx.build_page_layers(
                    extra_page,
                    layouts[&page_key(extra_page)],
                    false,
                    scene_budget,
                );
                if !ctx.retain_page(extra_page, p_exp) {
                    continue;
                }
                if page_layers.is_empty() {
                    page_layers.push(Layer {
                        id: new_id("layer"),
                        name: "Layer 1".into(),
                        visible: true,
                        locked: false,
                        keyframes: vec![Keyframe::default()],
                        properties: LayerProperties::default(),
                    });
                }
                let scene_id = new_id("figscene");
                let fallback_title = format!("Page {}", idx + 2);
                let scene_title = if extra_page.name.trim().is_empty() {
                    &fallback_title
                } else {
                    extra_page.name.as_str()
                };
                ctx.project.symbols.push(Symbol {
                    id: scene_id.clone(),
                    name: sanitize_symbol_name(scene_title),
                    folder: String::new(),
                    kind: SymbolKind::MovieClip,
                    timeline: Timeline {
                        frame_count: 1,
                        layers: page_layers,
                        scripts: Vec::new(),
                        guides: Vec::new(),
                    },
                    class_name: None,
                    linkage_id: None,
                });
                scene_ids.push(scene_id);
            }
            if scene_ids.len() > 1 {
                ctx.project.scenes = scene_ids;
            }
        }
    }

    for location in doc.path_budget_skipped {
        report.warning(
            "figma-page-skipped",
            location,
            "Skipped this page because the selected pages exceed the vector command budget. Import this page separately or select fewer pages.",
        );
    }
    finalize_figma_project_format(&mut project);
    project.validate().map_err(|e| {
        ImportError::Blocked(format!("Imported Figma composition failed validation: {e}"))
    })?;
    report.statistics.symbols = project.symbols.len();
    report.diagnostics.push(Diagnostic {
        severity: Severity::Info,
        code: "figma-composition-imported".into(),
        location: source_label.to_owned(),
        message: format!(
            "Imported Figma composition '{}' into {} layer(s), {} symbol(s) and {} element(s).",
            project.name,
            report.statistics.layers,
            report.statistics.symbols,
            report.statistics.elements
        ),
    });
    report.can_import = true;
    Ok((project, report))
}

fn finalize_figma_project_format(project: &mut Project) {
    if !project.resources.is_empty() {
        project.format_version = project.format_version.max(3);
    }
    if !project.library_folders.is_empty()
        || project.symbols.iter().any(|s| {
            !s.folder.is_empty() || s.timeline.layers.iter().any(|l| !l.properties.is_default())
        })
    {
        project.format_version = project.format_version.max(4);
    }
    if project.symbols.iter().any(|s| {
        s.timeline.layers.iter().any(|l| {
            l.properties.end_frame.is_some()
                || l.keyframes.iter().any(|k| {
                    k.elements.iter().any(|e| {
                        e.transform.skew != 0.0
                            || !e.transform.color_transform.is_identity()
                            || matches!(e.kind, ElementKind::PaintedPath { .. })
                    })
                })
        })
    }) {
        project.format_version = project.format_version.max(5);
    }
    project.upgrade_format_for_features();
}

fn clipboard_node_local_matrix(node: &FigmaNode) -> [f64; 6] {
    node.relative_transform
        .filter(|matrix| matrix.iter().all(|v| v.is_finite()))
        .unwrap_or_else(|| {
            let (sin, cos) = node.rotation_deg.to_radians().sin_cos();
            [cos, sin, -sin, cos, node.x, node.y]
        })
}

fn include_transformed_rect(
    bounds: &mut Option<neoflash_core::PathBounds>,
    matrix: [f64; 6],
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
) {
    let [a, b, c, d, tx, ty] = matrix;
    for (u, v) in [(x0, y0), (x1, y0), (x1, y1), (x0, y1)] {
        let px = a * u + c * v + tx;
        let py = b * u + d * v + ty;
        if px.is_finite() && py.is_finite() {
            let bb = bounds.get_or_insert(neoflash_core::PathBounds {
                x_min: px,
                x_max: px,
                y_min: py,
                y_max: py,
            });
            bb.x_min = bb.x_min.min(px);
            bb.y_min = bb.y_min.min(py);
            bb.x_max = bb.x_max.max(px);
            bb.y_max = bb.y_max.max(py);
        }
    }
}

fn measure_clipboard_node_bounds(
    bounds: &mut Option<neoflash_core::PathBounds>,
    node: &FigmaNode,
    parent: [f64; 6],
    include_hidden: bool,
    top: bool,
    depth: usize,
) {
    if depth > 64 || (!node.visible && !include_hidden) {
        return;
    }
    let matrix = neoflash_core::affine_multiply(parent, clipboard_node_local_matrix(node));
    let mut used_vector_paths = false;
    if node.children.is_empty()
        && matches!(
            node.node_type.as_str(),
            "VECTOR" | "BOOLEAN_OPERATION" | "LINE" | "STAR" | "REGULAR_POLYGON"
        )
        && (!node.fill_paths.is_empty() || !node.stroke_paths.is_empty())
    {
        let mut local_path_bb: Option<neoflash_core::PathBounds> = None;
        for (cmds, _) in &node.fill_paths {
            if let Ok(Some(pb)) = neoflash_core::path_bounds(cmds) {
                let dst = local_path_bb.get_or_insert(pb);
                dst.x_min = dst.x_min.min(pb.x_min);
                dst.y_min = dst.y_min.min(pb.y_min);
                dst.x_max = dst.x_max.max(pb.x_max);
                dst.y_max = dst.y_max.max(pb.y_max);
            }
        }
        for (cmds, _) in &node.stroke_paths {
            if let Ok(Some(pb)) = neoflash_core::path_bounds(cmds) {
                let dst = local_path_bb.get_or_insert(pb);
                dst.x_min = dst.x_min.min(pb.x_min);
                dst.y_min = dst.y_min.min(pb.y_min);
                dst.x_max = dst.x_max.max(pb.x_max);
                dst.y_max = dst.y_max.max(pb.y_max);
            }
        }
        if let Some(pb) = local_path_bb {
            include_transformed_rect(bounds, matrix, pb.x_min, pb.y_min, pb.x_max, pb.y_max);
            used_vector_paths = true;
        }
    }

    if !used_vector_paths {
        let is_group_without_paint = node.node_type == "GROUP"
            && !node.children.is_empty()
            && node.fills.is_empty()
            && node.strokes.is_empty()
            && node.effects.is_empty();
        let visible_bounds = !is_group_without_paint
            && (top
                || node.clips_content
                || node.children.is_empty()
                || !node.fills.is_empty()
                || !node.strokes.is_empty()
                || !node.effects.is_empty());
        if visible_bounds {
            include_transformed_rect(
                bounds,
                matrix,
                0.0,
                0.0,
                node.width.max(0.0),
                node.height.max(0.0),
            );
        }
    }

    if !node.clips_content {
        for child in &node.children {
            measure_clipboard_node_bounds(bounds, child, matrix, include_hidden, false, depth + 1);
        }
    }
}

pub(super) fn collect_unresolved_image_refs(
    doc: &FigmaDoc,
    existing: &BTreeMap<String, Vec<u8>>,
) -> Vec<String> {
    let user_pages: Vec<&FigmaNode> = {
        let non_internal: Vec<&FigmaNode> = doc.pages.iter().filter(|p| !p.internal_only).collect();
        if non_internal.is_empty() {
            doc.pages.iter().collect()
        } else {
            non_internal
        }
    };
    let mut master_nodes: HashMap<String, &FigmaNode> = HashMap::new();
    let mut ordered_master_ids: Vec<String> = Vec::new();
    for page in &doc.pages {
        collect_master_nodes(page, &mut master_nodes, &mut ordered_master_ids, 0);
    }
    let mut refs = ReferencedImages::default();
    let mut visited_masters = HashSet::new();
    let mut ref_masters = Vec::new();
    for &page in &user_pages {
        collect_referenced_image_keys(page, true, true, &mut refs);
        collect_transitively_referenced_masters(
            page,
            true,
            false,
            &master_nodes,
            &mut visited_masters,
            &mut ref_masters,
        );
    }
    for mnode in ref_masters {
        collect_referenced_image_keys(mnode, true, true, &mut refs);
    }
    refs.ordered
        .into_iter()
        .filter(|key| {
            let low = key.to_ascii_lowercase();
            !existing.contains_key(key) && !existing.contains_key(&low)
        })
        .collect()
}

pub(super) type FigmaClipboardProjectResult = (
    Project,
    ImportReport,
    Option<neoflash_core::PathBounds>,
    Option<neoflash_core::PathBounds>,
);

/// Build a 1:1 (`scale = 1.0`) NeoFlash [`Project`] from a Figma clipboard `fig-kiwi` document
/// without auto-downscaling or artboard-dissolving, preserving exact editable vectors, strokes,
/// gradients, corner radii, editable text, filters, clipping masks, and `Internal Only Canvas`
/// component symbols.
pub(super) fn build_clipboard_project_from_figma_doc(
    mut doc: FigmaDoc,
    images: &mut FigmaImageArchive<'_>,
    source_label: &str,
) -> Result<FigmaClipboardProjectResult, ImportError> {
    reflow_figma_doc(&mut doc);
    let options = FigmaImportOptions {
        layer_mapping: FigmaLayerMapping::TimelineLayers,
        import_hidden_layers: true,
        preserve_masks: true,
        preserve_blend_modes: true,
        resize_stage_to_artboard: false,
        selected_page_ids: None,
        page_mapping: FigmaPageMapping::Layers,
    };

    let mut project = Project::blank();
    project.name = sanitize_symbol_name(&doc.name);
    let root = project.root.clone();
    if let Some(scene) = project.symbol_mut(&root) {
        scene.timeline.frame_count = 1;
    }

    let mut report = ImportReport {
        source: source_label.to_owned(),
        format: ImportFormat::Figma,
        version: Some(if doc.version_label.is_empty() {
            "Figma Clipboard".into()
        } else {
            doc.version_label.clone()
        }),
        can_import: false,
        statistics: Statistics::default(),
        diagnostics: Vec::new(),
        binary_fla: None,
        swf: None,
        swc: None,
    };

    if doc.pages.is_empty() {
        return Err(ImportError::Blocked(
            "Figma clipboard payload contains no pages or nodes.".into(),
        ));
    }

    let user_pages: Vec<&FigmaNode> = {
        let non_internal: Vec<&FigmaNode> = doc.pages.iter().filter(|p| !p.internal_only).collect();
        if non_internal.is_empty() {
            doc.pages.iter().collect()
        } else {
            non_internal
        }
    };

    let any_visible_top = user_pages
        .iter()
        .flat_map(|p| &p.children)
        .any(|c| c.visible);
    let include_hidden_top = !any_visible_top;

    let mut figma_bounds: Option<neoflash_core::PathBounds> = None;
    let identity = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for &page in &user_pages {
        for child in &page.children {
            if !child.visible && !include_hidden_top {
                continue;
            }
            measure_clipboard_node_bounds(&mut figma_bounds, child, identity, true, true, 0);
        }
    }

    // Keep exact Figma canvas coordinates directly whenever within [-50_000, 50_000];
    // if copied from far out beyond 50_000 on Figma's infinite canvas, rebase by `x_min, y_min`
    // so `node_transform` never clamps extreme offsets while preserving exact 1:1 relative geometry.
    let coord_offset = match figma_bounds {
        Some(bb)
            if bb.x_min.abs() <= 50_000.0
                && bb.x_max.abs() <= 50_000.0
                && bb.y_min.abs() <= 50_000.0
                && bb.y_max.abs() <= 50_000.0 =>
        {
            [0.0, 0.0]
        }
        Some(bb) => [bb.x_min, bb.y_min],
        None => [0.0, 0.0],
    };

    if let Some(bb) = figma_bounds {
        project.width = bb.width().ceil().clamp(1.0, 8192.0) as u32;
        project.height = bb.height().ceil().clamp(1.0, 8192.0) as u32;
    }

    let mut master_nodes: HashMap<String, &FigmaNode> = HashMap::new();
    let mut ordered_master_ids: Vec<String> = Vec::new();
    for page in &doc.pages {
        collect_master_nodes(page, &mut master_nodes, &mut ordered_master_ids, 0);
    }

    let mut ctx = FigmaBuildCtx {
        options: &options,
        master_nodes,
        component_symbols: HashMap::new(),
        building_components: HashSet::new(),
        variant_cache: HashMap::new(),
        reflow_ctx: ReflowCtx::new(),
        image_resources: HashMap::new(),
        project: &mut project,
        report: &mut report,
        authored_elements: 0,
        page_truncated: false,
        warned_element_budget: false,
        warned_expanded_budget: false,
        warned_symbol_budget: false,
        warned_override_budget: false,
    };

    prepare_referenced_images(
        &doc,
        &user_pages,
        &ordered_master_ids,
        true,
        images,
        &mut ctx,
    );

    let mut all_elements = Vec::new();
    let mut all_bfs = Vec::new();
    let mut all_vfs = Vec::new();
    let mut expanded_used = 1usize;

    for &page in &user_pages {
        let top_children: Vec<&FigmaNode> = page
            .children
            .iter()
            .filter(|n| n.visible || include_hidden_top)
            .collect();
        if top_children.is_empty() {
            continue;
        }
        let page_name = if page.name.trim().is_empty() {
            "Figma Paste"
        } else {
            page.name.as_str()
        };
        let has_canvas_root_mask = top_children.iter().any(|child| child.is_mask);
        if has_canvas_root_mask && ctx.project.symbols.len() < MAX_PROJECT_SYMBOLS {
            let mut page_bb = None;
            for &child in &top_children {
                measure_clipboard_node_bounds(&mut page_bb, child, identity, true, true, 0);
            }
            let raw_origin = page_bb.map_or([0.0, 0.0], |bb| [bb.x_min, bb.y_min]);
            let rem = MAX_EXPANDED_SCENE_NODES.saturating_sub(expanded_used);
            let (sub_layers, exp, _) = ctx.build_layers_for_children(
                &page.children,
                raw_origin[0],
                raw_origin[1],
                None,
                page_name,
                rem,
                2,
            );
            if !sub_layers.is_empty() {
                let sym_id = new_id("figclip");
                ctx.project.symbols.push(Symbol {
                    id: sym_id.clone(),
                    name: sanitize_symbol_name(page_name),
                    folder: "Figma Layers".into(),
                    kind: SymbolKind::MovieClip,
                    timeline: Timeline {
                        frame_count: 1,
                        layers: sub_layers,
                        scripts: Vec::new(),
                        guides: Vec::new(),
                    },
                    class_name: None,
                    linkage_id: None,
                });
                ctx.report.statistics.symbols = ctx.project.symbols.len();
                all_elements.push(Element {
                    id: new_id("el"),
                    name: sanitize_instance_name(page_name),
                    transform: Transform {
                        x: raw_origin[0] - coord_offset[0],
                        y: raw_origin[1] - coord_offset[1],
                        ..Transform::default()
                    },
                    kind: ElementKind::Instance {
                        symbol_id: sym_id,
                        playback: InstancePlayback::Independent,
                    },
                    ..Element::default()
                });
                ctx.authored_elements += 1;
                ctx.report.statistics.elements += 1;
                expanded_used = expanded_used.saturating_add(exp);
            }
        } else {
            for child in top_children {
                if ctx.authored_elements >= MAX_AUTHORED_ELEMENTS {
                    break;
                }
                let rem = MAX_EXPANDED_SCENE_NODES.saturating_sub(expanded_used);
                if rem == 0 {
                    break;
                }
                let loc = format!("{page_name} / {}", child.name);
                let (mut els, c_exp, _) = ctx.convert_leaf_to_elements(
                    child,
                    coord_offset[0],
                    coord_offset[1],
                    &loc,
                    rem,
                    2,
                    &mut all_bfs,
                    &mut all_vfs,
                );
                if include_hidden_top && !child.visible {
                    for el in &mut els {
                        el.visible = true;
                    }
                }
                expanded_used = expanded_used.saturating_add(c_exp);
                all_elements.extend(els);
            }
        }
    }

    if all_elements.is_empty() {
        return Err(ImportError::Blocked(
            "Figma clipboard selection contains no supported visual elements.".into(),
        ));
    }

    let root_id = project.root.clone();
    if let Some(root_sym) = project.symbol_mut(&root_id) {
        root_sym.timeline.layers = vec![Layer {
            id: new_id("layer"),
            name: "Figma Clipboard".into(),
            visible: true,
            locked: false,
            keyframes: vec![Keyframe {
                frame: 0,
                elements: all_elements,
                bitmap_fills: all_bfs,
                vector_effects: all_vfs,
                ..Keyframe::default()
            }],
            properties: LayerProperties::default(),
        }];
    }
    report.statistics.layers += 1;
    report.statistics.keyframes += 1;

    finalize_figma_project_format(&mut project);
    project.validate().map_err(|e| {
        ImportError::Blocked(format!("Imported Figma clipboard failed validation: {e}"))
    })?;
    report.statistics.symbols = project.symbols.len();
    report.diagnostics.push(Diagnostic {
        severity: Severity::Info,
        code: "figma-clipboard-imported".into(),
        location: source_label.to_owned(),
        message: format!(
            "Imported Figma clipboard '{}' at 1:1 scale ({} symbol(s), {} element(s)).",
            project.name, report.statistics.symbols, report.statistics.elements
        ),
    });
    report.can_import = true;

    let local_bounds = figma_bounds.map(|bb| neoflash_core::PathBounds {
        x_min: bb.x_min - coord_offset[0],
        x_max: bb.x_max - coord_offset[0],
        y_min: bb.y_min - coord_offset[1],
        y_max: bb.y_max - coord_offset[1],
    });

    Ok((project, report, figma_bounds, local_bounds))
}

fn collect_master_nodes<'b>(
    node: &'b FigmaNode,
    master_nodes: &mut HashMap<String, &'b FigmaNode>,
    ordered_ids: &mut Vec<String>,
    depth: usize,
) {
    if depth > 64 {
        return;
    }
    if matches!(node.node_type.as_str(), "COMPONENT" | "SYMBOL")
        && !node.is_state_group
        && !master_nodes.contains_key(&node.id)
    {
        master_nodes.insert(node.id.clone(), node);
        ordered_ids.push(node.id.clone());
    }
    for child in &node.children {
        collect_master_nodes(child, master_nodes, ordered_ids, depth + 1);
    }
}

impl FigmaNode {
    fn is_rectangular(&self) -> bool {
        matches!(
            self.node_type.as_str(),
            "RECTANGLE" | "ROUNDED_RECTANGLE" | "FRAME" | "COMPONENT" | "SYMBOL" | "SECTION"
        )
    }

    fn may_use_bitmap_instance(&self, scale_mode: &str, image_transform: Option<[f64; 6]>) -> bool {
        self.is_rectangular()
            && self.fill_paths.is_empty()
            && self.corner_radii.iter().all(|&r| r <= 0.0)
            && !matches!(scale_mode, "TILE" | "CROP" | "STRETCH" | "FIT")
            && image_transform.is_none_or(is_identity_uv_matrix)
    }

    fn uses_bitmap_instance(
        &self,
        iw: u32,
        ih: u32,
        scale_mode: &str,
        image_transform: Option<[f64; 6]>,
    ) -> bool {
        if !self.may_use_bitmap_instance(scale_mode, image_transform)
            || iw == 0
            || ih == 0
            || self.width <= 0.0
            || self.height <= 0.0
        {
            return false;
        }
        let shape_aspect = self.width / self.height;
        let img_aspect = f64::from(iw) / f64::from(ih);
        shape_aspect.is_finite()
            && img_aspect.is_finite()
            && (shape_aspect - img_aspect).abs() <= 1e-3
    }
}
