//! Opt-in bare-metal GPU rendering, Retina physical-pixel alignment, Stage/Timeline cursor &
//! hit-testing accuracy, and subsystem throughput suite (`T-507`).
//!
//! Run with:
//! `NEOFLASH_BENCH_OUT_DIR=target/artifacts/t507-bench cargo test --release -p neoflash-editor t507_bare_metal_gpu_perf_and_cursor_hit_test_suite -- --ignored --nocapture`

use crate::{
    app::{Editor, Tool},
    snapping::Snapper,
    stage::hit_item_with_slop,
    stage_cursor::{resize_cursor, tool_cursor, tool_cursor_precise},
    stage_mapping::StageMapping,
    theme::ThemeMode,
    workspace::{PanelId, WindowGeometry},
};
use eframe::egui::{self, Event, Pos2, Rect, Vec2};
use eframe::egui_wgpu::{Renderer, RendererOptions, ScreenDescriptor};
use neoflash_core::*;
use serde_json::json;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::pin,
    task::{Context, Poll, Waker},
    time::Instant,
};

fn block_on_future<F: Future>(fut: F) -> F::Output {
    let mut cx = Context::from_waker(Waker::noop());
    let mut fut = pin!(fut);
    loop {
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(val) => return val,
            Poll::Pending => std::thread::yield_now(),
        }
    }
}

fn make_ui_context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_fonts(neoflash_ui::typography::font_definitions());
    crate::theme::initialize_editor_style(&ctx);
    crate::workspace::WorkspacePrefs::default()
        .theme
        .apply(&ctx);
    ctx
}

fn repo_root() -> PathBuf {
    if let Ok(explicit) = std::env::var("NEOFLASH_REPO_ROOT") {
        let p = PathBuf::from(explicit);
        if p.is_dir() {
            return p;
        }
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap_or_else(|_| PathBuf::from("."))
}

fn run_editor_frame(
    editor: &mut Editor,
    ctx: &egui::Context,
    logical_size: Vec2,
    ppp: f32,
    time: f64,
    focused: bool,
    events: Vec<Event>,
) -> egui::FullOutput {
    let raw = egui::RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, logical_size)),
        viewports: std::iter::once((
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                native_pixels_per_point: Some(ppp),
                inner_rect: Some(Rect::from_min_size(Pos2::ZERO, logical_size)),
                outer_rect: Some(Rect::from_min_size(Pos2::ZERO, logical_size)),
                focused: Some(focused),
                ..Default::default()
            },
        ))
        .collect(),
        focused,
        time: Some(time),
        events,
        ..Default::default()
    };
    ctx.run(raw, |ctx| {
        editor.workspace.theme.apply(ctx);
        editor.apply_density(ctx);
        editor.shortcuts(ctx);
        editor.menu(ctx);
        editor.status_bar(ctx);
        editor.bitmap_textures.begin_frame(&editor.project);
        editor.prepare_docked_panel_focus(ctx);
        if !editor.panels_hidden {
            editor.dock_grid(ctx);
        }
        editor.document_bar(ctx);
        editor.stage(ctx);
        editor.reconcile_stage_cursor_after_overlays(ctx);
    })
}

struct OffscreenGpuSurface {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

impl OffscreenGpuSurface {
    fn new(device: &wgpu::Device, width: u32, height: u32, label: &str) -> Self {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[wgpu::TextureFormat::Rgba8Unorm],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Self {
            texture,
            view,
            width,
            height,
        }
    }

    fn readback_rgba(&self, device: &wgpu::Device, queue: &wgpu::Queue) -> Vec<u8> {
        let unpadded_bytes_per_row = self.width * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(align) * align;
        let buf_size = u64::from(padded_bytes_per_row) * u64::from(self.height);
        let read_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("t507_readback"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("t507_readback_enc"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &read_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bytes_per_row),
                    rows_per_image: Some(self.height),
                },
            },
            wgpu::Extent3d {
                width: self.width,
                height: self.height,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let slice = read_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .expect("wgpu poll readback");
        rx.recv().unwrap().expect("map readback buffer");
        let mapped = slice.get_mapped_range();
        let mut rgba = Vec::with_capacity((self.width * self.height * 4) as usize);
        for row in 0..self.height as usize {
            let start = row * padded_bytes_per_row as usize;
            rgba.extend_from_slice(&mapped[start..start + unpadded_bytes_per_row as usize]);
        }
        drop(mapped);
        read_buf.unmap();
        rgba
    }
}

fn render_full_output_to_surface(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    renderer: &mut Renderer,
    ctx: &egui::Context,
    output: egui::FullOutput,
    surface: &OffscreenGpuSurface,
    ppp: f32,
) -> usize {
    for (id, delta) in &output.textures_delta.set {
        renderer.update_texture(device, queue, *id, delta);
    }
    let primitives = ctx.tessellate(output.shapes, ppp);
    let prim_count = primitives.len();
    let desc = ScreenDescriptor {
        size_in_pixels: [surface.width, surface.height],
        pixels_per_point: ppp,
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("t507_render_enc"),
    });
    let mut cmd_bufs = renderer.update_buffers(device, queue, &mut encoder, &primitives, &desc);
    {
        let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("t507_egui_pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &surface.view,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: 0.08,
                        g: 0.08,
                        b: 0.09,
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        let mut static_pass = pass.forget_lifetime();
        renderer.render(&mut static_pass, &primitives, &desc);
    }
    cmd_bufs.push(encoder.finish());
    queue.submit(cmd_bufs);
    for id in &output.textures_delta.free {
        renderer.free_texture(id);
    }
    prim_count
}

#[test]
#[ignore]
fn t507_bare_metal_gpu_perf_and_cursor_hit_test_suite() {
    let out_dir = std::env::var("NEOFLASH_BENCH_OUT_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir().join("neoflash-t507-bench"));
    std::fs::create_dir_all(&out_dir).expect("create bench out dir");
    let root_dir = repo_root();

    // -------------------------------------------------------------------------
    // 1. Hardware GPU Adapter & Shader Pipeline Initialization
    // -------------------------------------------------------------------------
    let wgpu_opts = crate::native_wgpu_options();
    let eframe::egui_wgpu::WgpuSetup::CreateNew(create_new) = wgpu_opts.wgpu_setup else {
        panic!("expected WgpuSetup::CreateNew");
    };
    assert!(
        !create_new
            .instance_descriptor
            .flags
            .contains(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL),
        "VALIDATION_INDIRECT_CALL must stay disabled"
    );
    let instance = wgpu::Instance::new(&create_new.instance_descriptor);
    let adapters = instance.enumerate_adapters(wgpu::Backends::all());
    assert!(!adapters.is_empty(), "expected at least 1 wgpu adapter");
    let adapter = if let Some(selector) = &create_new.native_adapter_selector {
        selector(&adapters, None).expect("native_adapter_selector picked adapter")
    } else {
        adapters[0].clone()
    };
    let adapter_info = adapter.get_info();
    assert_ne!(
        adapter_info.device_type,
        wgpu::DeviceType::Cpu,
        "must select hardware GPU rather than CPU rasterizer: {adapter_info:?}"
    );
    let (device, queue) = block_on_future(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("t507_device"),
        required_features: wgpu::Features::empty(),
        required_limits: wgpu::Limits::downlevel_defaults().using_resolution(adapter.limits()),
        memory_hints: wgpu::MemoryHints::Performance,
        trace: wgpu::Trace::Off,
        experimental_features: wgpu::ExperimentalFeatures::disabled(),
    }))
    .expect("request hardware wgpu device");

    let mut renderer = Renderer::new(
        &device,
        wgpu::TextureFormat::Rgba8Unorm,
        RendererOptions::default(),
    );

    // -------------------------------------------------------------------------
    // 2. Pillar A1 — Physical GPU Pixel-Readback Alignment (1.0x, 1.5x, 2.0x Retina)
    // -------------------------------------------------------------------------
    let mut dpi_alignment_reports = Vec::new();
    for (phys_w, phys_h, ppp, label) in [
        (1920u32, 1080u32, 1.0f32, "windowed_1080p_1x"),
        (2160u32, 1350u32, 1.5f32, "resized_1350p_1_5x"),
        (2880u32, 1800u32, 2.0f32, "retina_1800p_2x"),
    ] {
        let logical = Vec2::new(phys_w as f32 / ppp, phys_h as f32 / ppp);
        let ctx = make_ui_context();
        let mut project = Project::blank();
        project.background = [255, 255, 255, 255];
        let target_stage_pos = [220.0f64, 160.0f64];
        let target_stage_size = [24.0f64, 24.0f64];
        let root_sym = project.root.clone();
        project.symbol_mut(&root_sym).unwrap().timeline.layers[0].keyframes[0].elements =
            vec![Element {
                id: "t507_marker".into(),
                name: "marker".into(),
                transform: Transform {
                    x: target_stage_pos[0],
                    y: target_stage_pos[1],
                    ..Transform::default()
                },
                kind: ElementKind::Rectangle {
                    width: target_stage_size[0],
                    height: target_stage_size[1],
                    fill: [255, 0, 85, 255],
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                merge: true,
                ..Element::default()
            }];

        let mut editor = Editor::from_project(&ctx, project);
        editor.stage_view.prefs.grid_show = false;
        editor.stage_view.prefs.guides_show = false;
        let surface = OffscreenGpuSurface::new(&device, phys_w, phys_h, label);
        // 2 passes so egui font/layout + Stage auto-fit settle identically to live startup
        for pass in 0..2 {
            let out = run_editor_frame(
                &mut editor,
                &ctx,
                logical,
                ppp,
                pass as f64 * 0.016,
                true,
                vec![],
            );
            render_full_output_to_surface(&device, &queue, &mut renderer, &ctx, out, &surface, ppp);
        }
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .unwrap();

        let mapping = editor.edit_stage_mapping().unwrap();
        let origin = editor.stage_view.origin;
        let zoom = editor.zoom;
        let expected_min_pt = mapping.edit_to_screen(
            origin,
            zoom,
            Pos2::new(target_stage_pos[0] as f32, target_stage_pos[1] as f32),
        );
        let expected_max_pt = mapping.edit_to_screen(
            origin,
            zoom,
            Pos2::new(
                (target_stage_pos[0] + target_stage_size[0]) as f32,
                (target_stage_pos[1] + target_stage_size[1]) as f32,
            ),
        );
        let expected_center_px = [
            (expected_min_pt.x + expected_max_pt.x) * 0.5 * ppp,
            (expected_min_pt.y + expected_max_pt.y) * 0.5 * ppp,
        ];

        let rgba = surface.readback_rgba(&device, &queue);
        let canvas = editor.stage_view.canvas;
        let x0 = ((canvas.min.x * ppp).floor().max(0.0) as u32).min(phys_w);
        let y0 = ((canvas.min.y * ppp).floor().max(0.0) as u32).min(phys_h);
        let x1 = ((canvas.max.x * ppp).ceil().max(0.0) as u32).min(phys_w);
        let y1 = ((canvas.max.y * ppp).ceil().max(0.0) as u32).min(phys_h);
        let mut min_x = u32::MAX;
        let mut min_y = u32::MAX;
        let mut max_x = 0u32;
        let mut max_y = 0u32;
        let mut matched_px = 0usize;
        for py in y0..y1 {
            for px in x0..x1 {
                let idx = ((py * phys_w + px) * 4) as usize;
                let (r, g, b) = (rgba[idx], rgba[idx + 1], rgba[idx + 2]);
                if r >= 235 && g <= 25 && (65..=105).contains(&b) {
                    min_x = min_x.min(px);
                    min_y = min_y.min(py);
                    max_x = max_x.max(px);
                    max_y = max_y.max(py);
                    matched_px += 1;
                }
            }
        }
        assert!(matched_px > 16, "{label}: marker pixels not found on Stage");
        let actual_center_px = [
            (min_x as f32 + max_x as f32 + 1.0) * 0.5,
            (min_y as f32 + max_y as f32 + 1.0) * 0.5,
        ];
        let delta_px = [
            actual_center_px[0] - expected_center_px[0],
            actual_center_px[1] - expected_center_px[1],
        ];
        assert!(
            delta_px[0].abs() <= 1.0 && delta_px[1].abs() <= 1.0,
            "{label}: GPU rendered marker center {actual_center_px:?} drifted from mouse coordinate {expected_center_px:?} by {delta_px:?} px"
        );
        dpi_alignment_reports.push(json!({
            "mode": label,
            "physical_px": [phys_w, phys_h],
            "pixels_per_point": ppp,
            "expected_center_px": expected_center_px,
            "actual_center_px": actual_center_px,
            "delta_px": delta_px,
            "matched_marker_pixels": matched_px,
        }));
    }

    // -------------------------------------------------------------------------
    // 3. Pillar A2 — StageMapping Sub-Point Affine & Rotated/Skewed Round-Trip
    // -------------------------------------------------------------------------
    let mut max_mapping_err_pt = 0.0f32;
    let transforms = [
        [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
        [0.8660254, 0.5, -0.5, 0.8660254, 145.25, -82.5],
        [-1.35, 0.42, 0.28, 0.92, -310.0, 205.75],
        [2.25, -0.35, -0.15, -0.85, 480.0, 270.0],
    ];
    for mat in transforms {
        let mapping = StageMapping::try_new(mat).expect("invertible StageMapping");
        for zoom in [0.25f32, 0.5, 1.0, 1.5, 2.0, 4.0, 8.0] {
            let origin = Pos2::new(312.5, 184.25);
            for sx in [-240.0f32, 0.0, 137.5, 512.75, 959.5] {
                for sy in [-120.0f32, 0.0, 88.25, 340.5, 539.75] {
                    let edit_pt = Pos2::new(sx, sy);
                    let screen_pt = mapping.edit_to_screen(origin, zoom, edit_pt);
                    let back_pt = mapping.screen_to_edit(origin, zoom, screen_pt);
                    let err = edit_pt.distance(back_pt);
                    max_mapping_err_pt = max_mapping_err_pt.max(err);
                }
            }
        }
    }
    assert!(
        max_mapping_err_pt < 2e-3,
        "StageMapping round-trip exceeded sub-point budget: {max_mapping_err_pt}"
    );

    // -------------------------------------------------------------------------
    // 4. Pillar A3 — Interactive Stage Tool::Rectangle Draw, Hit-Test & Snapping
    // -------------------------------------------------------------------------
    let draw_hit_report = {
        let ctx = make_ui_context();
        let mut editor = Editor::from_project(&ctx, Project::blank());
        editor.stage_view.prefs.grid_snap = false;
        editor.stage_view.prefs.guides_snap = false;
        editor.stage_view.prefs.objects_snap = false;
        editor.stage_view.prefs.pixels_snap = false;
        editor.set_tool(Tool::Rectangle);
        let logical = Vec2::new(1440.0, 900.0);
        let _ = run_editor_frame(&mut editor, &ctx, logical, 2.0, 0.0, true, vec![]);
        let _ = run_editor_frame(&mut editor, &ctx, logical, 2.0, 0.016, true, vec![]);

        let origin = editor.stage_view.origin;
        let zoom = editor.zoom;
        let mapping = editor.edit_stage_mapping().unwrap();
        let want_min = Pos2::new(120.0, 95.0);
        let want_max = Pos2::new(310.0, 235.0);
        let p0 = mapping.edit_to_screen(origin, zoom, want_min);
        let p1 = mapping.edit_to_screen(origin, zoom, want_max);
        assert!(
            editor.stage_view.canvas.contains(p0) && editor.stage_view.canvas.contains(p1),
            "target gesture points must lie inside Stage canvas"
        );

        let _ = run_editor_frame(
            &mut editor,
            &ctx,
            logical,
            2.0,
            0.032,
            true,
            vec![
                Event::PointerMoved(p0),
                Event::PointerButton {
                    pos: p0,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let _ = run_editor_frame(
            &mut editor,
            &ctx,
            logical,
            2.0,
            0.048,
            true,
            vec![Event::PointerMoved(p1)],
        );
        let _ = run_editor_frame(
            &mut editor,
            &ctx,
            logical,
            2.0,
            0.064,
            true,
            vec![
                Event::PointerMoved(p1),
                Event::PointerButton {
                    pos: p1,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );

        let els = &editor.symbol().timeline.layers[0].keyframes[0].elements;
        assert_eq!(els.len(), 1, "Tool::Rectangle drag must author 1 shape");
        let scene = evaluate(&editor.project, editor.symbol_id(), editor.frame);
        let painter = ctx.layer_painter(egui::LayerId::background());
        let world_b = crate::stage::world_bounds(&scene[0], &painter);
        let geom_err_pt = (world_b.min - want_min)
            .length()
            .max((world_b.max - want_max).length());
        assert!(
            geom_err_pt < 0.05,
            "authored Stage rectangle {world_b:?} drifted from cursor gesture {want_min:?}..{want_max:?} by {geom_err_pt} pt"
        );

        // Hit-test inside vs outside 1pt border + thin stroke precision:
        let inside_hit = hit_item_with_slop(&scene[0], &painter, Pos2::new(121.0, 96.0), zoom, 0.0);
        let outside_miss =
            !hit_item_with_slop(&scene[0], &painter, Pos2::new(118.5, 95.0), zoom, 0.0);
        assert!(
            inside_hit && outside_miss,
            "sub-point Stage hit_item precision failed"
        );

        // Snapper priority: Guides > Objects > Grid > Pixels
        let snapper = Snapper {
            guides_x: vec![100.0],
            guides_y: vec![],
            guide_tolerance: [4.5, 4.5],
            objects_x: vec![101.0],
            objects_y: vec![200.0],
            object_tolerance: [4.5, 4.5],
            grid: Some(([10.0, 10.0], [4.5, 4.5])),
            pixel_tolerance: Some([0.5, 0.5]),
        };
        let snapped = snapper.point([102.0, 198.5]);
        assert_eq!(
            snapped.point,
            [100.0, 200.0],
            "Guide must win on X and Object must win on Y"
        );

        // Custom cursors + floating panel exact edge & collapsed header check:
        assert_eq!(tool_cursor(Tool::Pen).name, "pen");
        assert_eq!(tool_cursor_precise(Tool::Pen, true).name, "crosshair");
        assert_eq!(resize_cursor(Vec2::new(1.0, 1.0)).name, "resize-d1");
        editor.detached.root_inner = Some(Rect::from_min_size(Pos2::ZERO, logical));
        editor.workspace.float_panel(
            PanelId::Tools,
            Some(WindowGeometry {
                outer_position: [20.0, 80.0],
                inner_size: [64.0, 420.0],
            }),
        );
        editor.workspace.panels.tools = true;
        let tools_geom = editor.workspace.floating[0].geometry.unwrap();
        let tools_right = tools_geom.outer_position[0] + tools_geom.inner_size[0];
        let inside_tools = editor.pointer_over_floating_panel(&ctx, Pos2::new(40.0, 200.0));
        let stage_1pt_outside_tools =
            !editor.pointer_over_floating_panel(&ctx, Pos2::new(tools_right + 1.0, 200.0));
        editor.workspace.collapsed_floating.insert(PanelId::Tools);
        let stage_below_collapsed_tools =
            !editor.pointer_over_floating_panel(&ctx, Pos2::new(40.0, 200.0));
        assert!(inside_tools && stage_1pt_outside_tools && stage_below_collapsed_tools);

        json!({
            "rectangle_authored_geom_err_pt": geom_err_pt,
            "inside_1pt_hit": inside_hit,
            "outside_1_5pt_miss": outside_miss,
            "snapper_priority_guides_over_objects_over_grid": true,
            "floating_panel_exact_edge_and_collapsed_cursor": true,
        })
    };

    // -------------------------------------------------------------------------
    // 5. Pillar B1 & B2 — Bare-Metal Retina 2880x1800 Single & Multi-Window FPS
    // -------------------------------------------------------------------------
    let retina_surface = OffscreenGpuSurface::new(&device, 2880, 1800, "retina_root_2880x1800");
    let tools_surface = OffscreenGpuSurface::new(&device, 96, 840, "retina_tools_96x840");
    let output_surface = OffscreenGpuSurface::new(&device, 960, 520, "retina_output_960x520");
    let color_surface = OffscreenGpuSurface::new(&device, 600, 640, "retina_color_600x640");

    let mut scene_fps_reports = Vec::new();
    let bench_projects: Vec<(&str, Project)> = {
        let mut list = vec![("demo", Project::demo())];
        for (id, rel) in [
            (
                "timeline_tweens",
                "examples/animation/timeline-tweens.nflash",
            ),
            ("xcom_as3", "examples/games/xcom-as3.nflash"),
            ("simcity_ts", "examples/games/simcity-ts.nflash"),
            ("fallout_as2", "examples/games/fallout-as2.nflash"),
        ] {
            let p = root_dir.join(rel);
            if let Ok(bytes) = std::fs::read(&p)
                && let Ok(proj) = Project::from_nflash_bytes(&bytes)
            {
                list.push((id, proj));
            }
        }
        list
    };

    let frames_per_scene = 60usize;
    for (scene_id, proj) in &bench_projects {
        let ctx = make_ui_context();
        let mut editor = Editor::from_project(&ctx, proj.clone());
        let logical = Vec2::new(1440.0, 900.0);
        let total_frames = editor.symbol().timeline.frame_count.max(1);
        // Warmup 4 frames
        for w in 0..4 {
            let out = run_editor_frame(
                &mut editor,
                &ctx,
                logical,
                2.0,
                w as f64 * 0.016,
                true,
                vec![],
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut renderer,
                &ctx,
                out,
                &retina_surface,
                2.0,
            );
        }
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .unwrap();

        let t0 = Instant::now();
        let mut last_prims = 0usize;
        for f in 0..frames_per_scene {
            editor.frame = (f as u32) % total_frames;
            let hover = Pos2::new(520.0 + (f % 40) as f32 * 3.0, 320.0 + (f % 25) as f32 * 2.0);
            let out = run_editor_frame(
                &mut editor,
                &ctx,
                logical,
                2.0,
                0.1 + f as f64 * 0.016,
                true,
                vec![Event::PointerMoved(hover)],
            );
            last_prims = render_full_output_to_surface(
                &device,
                &queue,
                &mut renderer,
                &ctx,
                out,
                &retina_surface,
                2.0,
            );
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: None,
                })
                .unwrap();
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let avg_ms = elapsed_ms / frames_per_scene as f64;
        let fps = 1000.0 / avg_ms;

        if *scene_id == "xcom_as3" || *scene_id == "demo" {
            let rgba = retina_surface.readback_rgba(&device, &queue);
            if let Some(img) = image::RgbaImage::from_raw(2880, 1800, rgba) {
                let _ = img.save(out_dir.join(format!("retina-dark-{scene_id}.png")));
            }
            if *scene_id == "demo" {
                editor.workspace.theme = ThemeMode::Light;
                for w in 0..2 {
                    let out = run_editor_frame(
                        &mut editor,
                        &ctx,
                        logical,
                        2.0,
                        2.0 + w as f64 * 0.016,
                        true,
                        vec![],
                    );
                    render_full_output_to_surface(
                        &device,
                        &queue,
                        &mut renderer,
                        &ctx,
                        out,
                        &retina_surface,
                        2.0,
                    );
                }
                device
                    .poll(wgpu::PollType::Wait {
                        submission_index: None,
                        timeout: None,
                    })
                    .unwrap();
                let light_rgba = retina_surface.readback_rgba(&device, &queue);
                if let Some(img) = image::RgbaImage::from_raw(2880, 1800, light_rgba) {
                    let _ = img.save(out_dir.join("retina-light-demo.png"));
                }
            }
        }

        scene_fps_reports.push(json!({
            "scene": scene_id,
            "frames": frames_per_scene,
            "total_ms": (elapsed_ms * 100.0).round() / 100.0,
            "avg_frame_ms": (avg_ms * 100.0).round() / 100.0,
            "fps": (fps * 10.0).round() / 10.0,
            "clipped_primitives": last_prims,
        }));
    }

    // Multi-window 4-surface Retina Metal benchmark (Root + Tools + Output + Color):
    let multi_window_report = {
        let ctx_root = make_ui_context();
        let ctx_tools = make_ui_context();
        let ctx_output = make_ui_context();
        let ctx_color = make_ui_context();
        let mut editor = Editor::from_project(&ctx_root, bench_projects[0].1.clone());
        let mut r_tools = Renderer::new(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            RendererOptions::default(),
        );
        let mut r_out = Renderer::new(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            RendererOptions::default(),
        );
        let mut r_col = Renderer::new(
            &device,
            wgpu::TextureFormat::Rgba8Unorm,
            RendererOptions::default(),
        );

        let run_aux =
            |aux_ctx: &egui::Context, size: Vec2, panel: PanelId, ed: &mut Editor, t: f64| {
                aux_ctx.run(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
                        time: Some(t),
                        ..Default::default()
                    },
                    |ui_ctx| {
                        ed.apply_density(ui_ctx);
                        egui::CentralPanel::default().show(ui_ctx, |ui| match panel {
                            PanelId::Tools => ed.tools_contents(ui),
                            PanelId::Output => ed.output_panel(ui),
                            PanelId::Color => ed.color_panel_ui(ui),
                            _ => {}
                        });
                    },
                )
            };

        // Warmup
        for w in 0..3 {
            let t = w as f64 * 0.016;
            let o0 = run_editor_frame(
                &mut editor,
                &ctx_root,
                Vec2::new(1440.0, 900.0),
                2.0,
                t,
                true,
                vec![],
            );
            let o1 = run_aux(
                &ctx_tools,
                Vec2::new(48.0, 420.0),
                PanelId::Tools,
                &mut editor,
                t,
            );
            let o2 = run_aux(
                &ctx_output,
                Vec2::new(480.0, 260.0),
                PanelId::Output,
                &mut editor,
                t,
            );
            let o3 = run_aux(
                &ctx_color,
                Vec2::new(300.0, 320.0),
                PanelId::Color,
                &mut editor,
                t,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut renderer,
                &ctx_root,
                o0,
                &retina_surface,
                2.0,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut r_tools,
                &ctx_tools,
                o1,
                &tools_surface,
                2.0,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut r_out,
                &ctx_output,
                o2,
                &output_surface,
                2.0,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut r_col,
                &ctx_color,
                o3,
                &color_surface,
                2.0,
            );
        }
        device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .unwrap();

        let t0 = Instant::now();
        let multi_frames = 60usize;
        for f in 0..multi_frames {
            let t = 1.0 + f as f64 * 0.016;
            let hover = Pos2::new(480.0 + (f % 50) as f32 * 4.0, 300.0 + (f % 30) as f32 * 3.0);
            let o0 = run_editor_frame(
                &mut editor,
                &ctx_root,
                Vec2::new(1440.0, 900.0),
                2.0,
                t,
                true,
                vec![Event::PointerMoved(hover)],
            );
            let o1 = run_aux(
                &ctx_tools,
                Vec2::new(48.0, 420.0),
                PanelId::Tools,
                &mut editor,
                t,
            );
            let o2 = run_aux(
                &ctx_output,
                Vec2::new(480.0, 260.0),
                PanelId::Output,
                &mut editor,
                t,
            );
            let o3 = run_aux(
                &ctx_color,
                Vec2::new(300.0, 320.0),
                PanelId::Color,
                &mut editor,
                t,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut renderer,
                &ctx_root,
                o0,
                &retina_surface,
                2.0,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut r_tools,
                &ctx_tools,
                o1,
                &tools_surface,
                2.0,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut r_out,
                &ctx_output,
                o2,
                &output_surface,
                2.0,
            );
            render_full_output_to_surface(
                &device,
                &queue,
                &mut r_col,
                &ctx_color,
                o3,
                &color_surface,
                2.0,
            );
            device
                .poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: None,
                })
                .unwrap();
        }
        let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let avg_ms = total_ms / multi_frames as f64;
        json!({
            "viewports": ["Root(2880x1800)", "Tools(96x840)", "Output(960x520)", "Color(600x640)"],
            "frames": multi_frames,
            "total_ms": (total_ms * 100.0).round() / 100.0,
            "avg_frame_ms": (avg_ms * 100.0).round() / 100.0,
            "fps": (1000.0 / avg_ms * 10.0).round() / 10.0,
        })
    };

    // -------------------------------------------------------------------------
    // 6. Pillar B3–B6 — 60k Merge Remerge, 1k-Layer Timeline, Mesh Gradient, Publish
    // -------------------------------------------------------------------------
    let remerge_60k_ms = {
        let count = 60_000usize;
        let mut elements = Vec::with_capacity(count);
        let mut moved_ids = Vec::with_capacity(count);
        for index in 0..count {
            let x = (index % 1_000) as f64 * 3.0;
            let y = (index / 1_000) as f64 * 2.5;
            let id = format!("m-{index}");
            moved_ids.push(id.clone());
            elements.push(Element {
                id,
                name: String::new(),
                transform: Transform {
                    x: 0.75,
                    y: -3.5,
                    ..Transform::default()
                },
                kind: ElementKind::Path {
                    commands: vec![
                        PathCommand::MoveTo { x, y },
                        PathCommand::LineTo { x: x + 1.25, y },
                        PathCommand::LineTo {
                            x: x + 1.25,
                            y: y + 0.75,
                        },
                        PathCommand::LineTo { x, y: y + 0.75 },
                        PathCommand::Close,
                    ],
                    fill: [40, 120, 220, 255],
                    fill_rule: FillRule::NonZero,
                    stroke: [0, 0, 0, 0],
                    stroke_width: 0.0,
                },
                merge: true,
                ..Element::default()
            });
        }
        let t0 = Instant::now();
        let res = remerge_moved_elements_in_keyframe(&mut elements, &moved_ids);
        let ms = t0.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(res.len(), count);
        (ms * 100.0).round() / 100.0
    };

    let timeline_1000_layers_ms = {
        let ctx = make_ui_context();
        let mut proj = Project::blank();
        let root_id = proj.root.clone();
        proj.symbol_mut(&root_id).unwrap().timeline.layers = (0..1_000)
            .map(|i| Layer {
                id: format!("l_{i}"),
                name: format!("Layer {}", i + 1),
                visible: true,
                locked: false,
                keyframes: vec![Keyframe {
                    frame: 0,
                    ..Default::default()
                }],
                properties: LayerProperties::default(),
            })
            .collect();
        let mut editor = Editor::from_project(&ctx, proj);
        let _ = run_editor_frame(
            &mut editor,
            &ctx,
            Vec2::new(1440.0, 900.0),
            2.0,
            0.0,
            true,
            vec![],
        );
        let t0 = Instant::now();
        for f in 0..20 {
            let _ = run_editor_frame(
                &mut editor,
                &ctx,
                Vec2::new(1440.0, 900.0),
                2.0,
                0.1 + f as f64 * 0.016,
                true,
                vec![],
            );
        }
        (t0.elapsed().as_secs_f64() * 1000.0 / 20.0 * 100.0).round() / 100.0
    };

    let mesh_and_export_report = {
        let svg_mesh = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="300" viewBox="0 0 400 300">
          <defs>
            <meshgradient id="mg" x="20" y="20" gradientUnits="userSpaceOnUse">
              <meshrow>
                <meshpatch>
                  <stop path="l 180,0" stop-color="#ff3366"/>
                  <stop path="l 0,130" stop-color="#ffcc00"/>
                  <stop path="l -180,0" stop-color="#33ccff"/>
                  <stop path="l 0,-130" stop-color="#6633ff"/>
                </meshpatch>
              </meshrow>
            </meshgradient>
          </defs>
          <ellipse cx="110" cy="85" rx="90" ry="65" fill="url(#mg)"/>
        </svg>"##;
        let t_imp = Instant::now();
        let (imported_proj, _rep) = neoflash_import::import_svg_with_options(
            svg_mesh,
            "mesh.svg",
            &neoflash_import::VectorImportOptions::default(),
        )
        .expect("import SVG2 meshgradient");
        let import_ms = t_imp.elapsed().as_secs_f64() * 1000.0;
        assert!(imported_proj.format_version >= 16);

        let t_pdf = Instant::now();
        let pdf_bytes = neoflash_export::export_clipboard_pdf(&imported_proj, None, 0, None)
            .expect("export vector mesh PDF");
        let pdf_ms = t_pdf.elapsed().as_secs_f64() * 1000.0;
        std::fs::write(out_dir.join("mesh-roundtrip.pdf"), &pdf_bytes).unwrap();
        assert!(
            pdf_bytes.windows(12).any(|w| w == b"/ShadingType"),
            "exported PDF must preserve vector /ShadingType"
        );

        let runtime_dir = root_dir.join("target/web-runtime");
        let mut publish_timings = Vec::new();
        for (_, (id, proj)) in bench_projects
            .iter()
            .enumerate()
            .filter(|(_, (id, _))| matches!(*id, "xcom_as3" | "simcity_ts" | "fallout_as2"))
        {
            let h5_dir = out_dir.join(format!("html5-{id}"));
            let t0 = Instant::now();
            neoflash_export::export_project(proj, &h5_dir, &runtime_dir)
                .expect("export HTML5 bundle");
            let html5_ms = t0.elapsed().as_secs_f64() * 1000.0;
            publish_timings.push(json!({
                "project": id,
                "html5_export_ms": (html5_ms * 100.0).round() / 100.0,
            }));
        }

        let mut video_timings = Vec::new();
        if neoflash_export::detect_ffmpeg().is_some()
            && let Some((_, tweens_proj)) = bench_projects
                .iter()
                .find(|(id, _)| *id == "timeline_tweens")
        {
            for (label, fmt, codec) in [
                (
                    "mp4_h264",
                    neoflash_export::VideoFormat::Mp4,
                    neoflash_export::VideoCodec::H264,
                ),
                (
                    "mp4_h265_hevc",
                    neoflash_export::VideoFormat::Mp4,
                    neoflash_export::VideoCodec::H265,
                ),
                (
                    "mov_prores",
                    neoflash_export::VideoFormat::Mov,
                    neoflash_export::VideoCodec::ProRes,
                ),
                (
                    "webm_vp9",
                    neoflash_export::VideoFormat::WebM,
                    neoflash_export::VideoCodec::Vp9,
                ),
            ] {
                let ext = fmt.extension();
                let vpath = out_dir.join(format!("video-{label}.{ext}"));
                let t0 = Instant::now();
                let rep = neoflash_export::export_project_video(
                    tweens_proj,
                    &vpath,
                    &neoflash_export::VideoOptions {
                        format: fmt,
                        codec,
                        from_frame: 1,
                        to_frame: Some(24),
                        include_audio: false,
                        ..neoflash_export::VideoOptions::default()
                    },
                )
                .unwrap_or_else(|e| panic!("video export {label} failed: {e}"));
                let v_ms = t0.elapsed().as_secs_f64() * 1000.0;
                assert!(rep.bytes > 256, "{label}: output file too small");
                video_timings.push(json!({
                    "codec": label,
                    "frames": rep.frame_count,
                    "bytes": rep.bytes,
                    "elapsed_ms": (v_ms * 100.0).round() / 100.0,
                    "fps": ((f64::from(rep.frame_count) / (v_ms / 1000.0)) * 10.0).round() / 10.0,
                    "warnings": rep.warnings,
                }));
            }
        }

        json!({
            "svg2_mesh_import_ms": (import_ms * 100.0).round() / 100.0,
            "vector_pdf_mesh_export_ms": (pdf_ms * 100.0).round() / 100.0,
            "pdf_preserves_vector_shading": true,
            "flagship_html5_exports": publish_timings,
            "video_codec_exports_24f_960x540": video_timings,
        })
    };

    let summary = json!({
        "arch": std::env::consts::ARCH,
        "os": std::env::consts::OS,
        "gpu_adapter": {
            "name": adapter_info.name,
            "backend": format!("{:?}", adapter_info.backend),
            "device_type": format!("{:?}", adapter_info.device_type),
            "driver": adapter_info.driver,
            "driver_info": adapter_info.driver_info,
        },
        "pillar_a_cursor_and_hit_testing": {
            "dpi_surface_pixel_alignment": dpi_alignment_reports,
            "stage_mapping_max_roundtrip_err_pt": max_mapping_err_pt,
            "interactive_draw_hit_and_snap": draw_hit_report,
        },
        "pillar_b_performance": {
            "single_window_retina_2880x1800": scene_fps_reports,
            "multi_window_4_viewports_retina": multi_window_report,
            "merge_60000_shapes_remerge_ms": remerge_60k_ms,
            "timeline_1000_layers_avg_frame_ms": timeline_1000_layers_ms,
            "mesh_and_publish_ms": mesh_and_export_report,
        },
    });

    let report_path = out_dir.join("bench-report.json");
    std::fs::write(
        &report_path,
        serde_json::to_string_pretty(&summary).unwrap() + "\n",
    )
    .expect("write bench-report.json");
    println!("=== T-507 BARE-METAL BENCHMARK & HIT-TEST REPORT ===");
    println!("{}", serde_json::to_string_pretty(&summary).unwrap());
}
