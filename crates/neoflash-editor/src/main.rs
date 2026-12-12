#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod accessibility_bridge;
#[allow(dead_code)]
mod ai_connections;
mod app;
mod authoring_modify;
mod authoring_symbols;
mod authoring_tools;
mod bitmap_trace;
mod bitmaps;
mod build_info;
mod clipboard;
mod code_tools;
mod commands;
mod debugger;
#[cfg(all(test, any(unix, windows)))]
mod debugger_browser_tests;
mod debugger_protocol;
mod debugger_sources;
#[cfg(unix)]
mod debugger_transport;
#[cfg(windows)]
#[path = "debugger_transport_windows.rs"]
mod debugger_transport;
#[cfg(all(test, not(windows)))]
mod debugger_transport_windows;
mod detached;
mod dock_grid;
mod document_chrome;
mod document_sessions;
mod fonts;
mod graphic_import;
mod headless;
mod layer_controls;
mod macos_menu;
mod native_quit;
mod native_screens;
mod native_windows;
mod notifications;
mod output_paths;
mod output_pipeline;
mod paint_controls;
mod panels;
mod platform_open;
mod tool_preferences;
mod workspace_dialogs;
pub(crate) use panels::library;
mod preview;
mod publish_controller;
mod recovery;
mod resources;
mod save_as_panel;
mod script_api;
mod selection;
mod shell;
mod snapping;
mod sources;
mod stage;
mod stage_clipping;
mod stage_cursor;
mod stage_mapping;
mod stage_primitives;
mod stage_selection;
mod stage_text_edit;
mod stage_view;
mod svg_graphics;
mod symbol_dialog;
mod symbol_edit;
mod tablet_input;
mod text_boxes;
mod theme;
mod timeline_commands;
mod timeline_edit;
mod timeline_motion;
mod timeline_motion_curve;
mod timeline_paint;
mod timeline_preview;
mod timeline_shape_hints;
mod timeline_sound;
mod transform_geometry;
mod ui_icons;
mod updater;
mod vector;
mod video_cache;
#[allow(dead_code)]
mod windows_platform;
mod workspace;
mod workspace_presets;

#[cfg(test)]
mod ai_workflow_tests;
#[cfg(test)]
mod beta_feedback_tests;
#[cfg(test)]
mod clipboard_tests;
#[cfg(test)]
mod detached_tests;
#[cfg(test)]
mod document_sessions_tests;
#[cfg(test)]
mod macos_menu_tests;
#[cfg(test)]
mod output_pipeline_tests;
#[cfg(test)]
mod panel_tests;
#[cfg(test)]
mod script_language_policy_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod stage_view_tests;
#[cfg(test)]
mod symbol_edit_tests;
#[cfg(test)]
mod t455_convert_and_xcode_tests;
#[cfg(test)]
mod t474_media_drag_and_drop_tests;
#[cfg(test)]
mod t507_intel_bench_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod timeline_commands_tests;
#[cfg(test)]
mod timeline_motion_curve_tests;
#[cfg(test)]
mod timeline_motion_tests;
#[cfg(test)]
mod timeline_panels_tests;
#[cfg(test)]
mod timeline_regression_tests;
#[cfg(test)]
mod timeline_shape_hints_tests;
#[cfg(test)]
mod timeline_sound_tests;
#[cfg(test)]
mod transform_gesture_tests;
#[cfg(test)]
mod updater_tests;
#[cfg(test)]
mod vector_gesture_tests;
#[cfg(test)]
mod workspace_editor_tests;

#[test]
#[cfg(target_os = "macos")]
fn t289_native_build_includes_metal_backend() {
    assert!(wgpu::Instance::enabled_backend_features().contains(wgpu::Backends::METAL));
}

#[test]
#[cfg(target_os = "macos")]
fn t349_macos_wgpu_options_disable_indirect_call_validation() {
    let options = native_wgpu_options();
    let eframe::egui_wgpu::WgpuSetup::CreateNew(create_new) = options.wgpu_setup else {
        panic!("expected WgpuSetup::CreateNew");
    };
    assert!(
        !create_new
            .instance_descriptor
            .flags
            .contains(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL),
        "VALIDATION_INDIRECT_CALL must stay disabled on macOS so Tier-1 Argument Buffer Intel GPUs (e.g. Intel Iris Pro on macOS 12 Monterey) do not crash MTLCompilerService in AirEmulateArgumentBuffers.cpp"
    );
}

/// Native `wgpu` configuration shared by the editor and standalone UI Studio.
///
/// 1. `egui-wgpu` never issues indirect draws or dispatches, yet `wgpu` enables
///    [`wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL`] by default even in release builds. On Intel
///    Macs with Tier-1 Metal Argument Buffers (such as Haswell `Intel Iris Pro` / `Metal GPUFamily
///    macOS 1` on macOS 12 Monterey), `wgpu_core::indirect_validation`'s internal compute shader
///    aborts Apple's `MTLCompilerService` (`AirEmulateArgumentBuffers.cpp:997`), and on Windows /
///    Linux it adds unnecessary shader-compile and validation overhead (`T-349`, `T-504`).
/// 2. Unless overridden via `WGPU_BACKEND` or `WGPU_ADAPTER_NAME`, native adapter selection
///    deterministically prefers hardware GPUs (`DX12` -> `Vulkan` -> `GL` on Windows, `Metal` on
///    macOS, `Vulkan` -> `GL` on Linux) strictly ahead of CPU software rasterizers such as
///    Windows `Microsoft Basic Render Driver` (`d3d10warp.dll`) on Direct3D 12 Resource-Binding
///    Tier-1 GPUs (`T-504`).
fn native_wgpu_options() -> eframe::egui_wgpu::WgpuConfiguration {
    let mut config = eframe::egui_wgpu::WgpuConfiguration::default();
    if cfg!(any(target_os = "windows", target_os = "linux"))
        && std::env::var_os("WGPU_PRESENT_MODE").is_none()
    {
        // Windows DWM and Linux Wayland/X11 compositors composite redirected window surfaces
        // tear-free on VBlank, whereas `PresentMode::Fifo` (`wglSwapIntervalEXT(1)` /
        // `eglSwapInterval(1)`) on OpenGL/EGL blocks the single shared context mutex once per open
        // viewport (cutting multi-window drag/cursor frame rate to `60 / N` Hz) and stalls on
        // occluded Wayland surfaces (`T-505`, `T-513`). `AutoNoVsync` resolves through `wgpu-core`
        // to `Immediate` on WGL/EGL and `Mailbox` / `Fifo` on DX12/Vulkan.
        config.present_mode = wgpu::PresentMode::AutoNoVsync;
    }
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut create_new) = config.wgpu_setup {
        create_new
            .instance_descriptor
            .flags
            .remove(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL);
        if std::env::var_os("WGPU_BACKEND").is_none()
            && std::env::var_os("WGPU_ADAPTER_NAME").is_none()
        {
            let prefer_low_power =
                matches!(create_new.power_preference, wgpu::PowerPreference::LowPower);
            create_new.native_adapter_selector = Some(std::sync::Arc::new(
                move |adapters: &[wgpu::Adapter], surface: Option<&wgpu::Surface<'_>>| {
                    adapters
                        .iter()
                        .filter(|adapter| {
                            surface.is_none_or(|surf| adapter.is_surface_supported(surf))
                        })
                        .min_by_key(|adapter| {
                            windows_platform::rank_native_wgpu_adapter(
                                &adapter.get_info(),
                                prefer_low_power,
                                std::env::consts::OS,
                            )
                        })
                        .cloned()
                        .ok_or_else(|| {
                            format!(
                                "No compatible wgpu adapter found among {} enumerated adapter(s)",
                                adapters.len()
                            )
                        })
                },
            ));
        }
    }
    config
}

#[test]
#[cfg(target_os = "windows")]
fn t289_native_build_includes_windows_primary_backends() {
    let backends = wgpu::Instance::enabled_backend_features();
    assert!(backends.contains(wgpu::Backends::DX12));
    assert!(backends.contains(wgpu::Backends::VULKAN));
    assert!(backends.contains(wgpu::Backends::GL));
}

#[test]
#[cfg(target_os = "linux")]
fn t289_native_build_includes_linux_primary_and_fallback_backends() {
    let backends = wgpu::Instance::enabled_backend_features();
    assert!(backends.contains(wgpu::Backends::VULKAN));
    assert!(backends.contains(wgpu::Backends::GL));
}

/// Window/Dock icon (`assets/app-icon`, generated by `scripts/build-app-icon.py`).
///
/// eframe replaces the Dock icon with its own default at runtime unless an icon is supplied. Inside a macOS `.app`
/// the bundle icon must win (it carries the light/dark/tinted variants), so the empty icon is passed, which eframe
/// treats as "leave the application icon alone". The Windows window uses the same inset as its ICO.
fn app_icon() -> std::sync::Arc<eframe::egui::IconData> {
    let in_app_bundle = cfg!(target_os = "macos")
        && std::env::current_exe()
            .ok()
            .is_some_and(|path| path.to_string_lossy().contains(".app/Contents/MacOS/"));
    if in_app_bundle {
        return std::sync::Arc::new(eframe::egui::IconData::default());
    }
    std::sync::Arc::new(
        eframe::icon_data::from_png_bytes(if cfg!(target_os = "windows") {
            include_bytes!("../assets/app-icon/windows/window-icon.png")
        } else {
            include_bytes!("../assets/app-icon/window-icon.png")
        })
        .unwrap_or_default(),
    )
}

fn main() -> eframe::Result {
    // On Windows (`windows_subsystem = "windows"`), Explorer/Desktop launches open zero console
    // windows while interactive `cmd.exe` / PowerShell CLI invocations attach cleanly to the
    // parent console without disturbing already-redirected pipe/file handles (`T-496C`).
    windows_platform::attach_parent_console_for_cli_if_needed();

    // Headless CLI, `NEOFLASH_HEADLESS=1`, `--help`/`-h`, and `--version`/`-V` MUST execute and
    // terminate here BEFORE any `eframe`/`winit`/`AppKit` (`NSApplication`) or macOS menu setup
    // so invoking `NeoFlash.app/Contents/MacOS/neoflash-editor --headless ...` from scripts or CI
    // never creates a Dock icon or touches windowing APIs (`T-321`).
    if let Some(exit_code) = headless::maybe_run_from_env() {
        std::process::exit(exit_code);
    }

    // `NEOFLASH_WINDOW=1920x1080` fixes the window size (screenshots, design comparison) and stops
    // eframe from restoring the last window geometry.
    let fixed = shell::fixed_window_size();
    let is_ui_studio_standalone = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().into_owned()))
        .is_some_and(|name| name.contains("ui-studio"))
        || std::env::var_os("NEOFLASH_UI_STUDIO").is_some();

    if is_ui_studio_standalone {
        return eframe::run_native(
            "NeoFlash UI Studio",
            eframe::NativeOptions {
                viewport: eframe::egui::ViewportBuilder::default()
                    .with_title("NeoFlash UI Studio — Interactive Layout & Design System")
                    .with_inner_size(fixed.unwrap_or([1480.0, 920.0]))
                    .with_min_inner_size([1024.0, 680.0])
                    .with_icon(app_icon()),
                persist_window: fixed.is_none(),
                persistence_path: std::env::var_os("NEOFLASH_SCREENSHOT")
                    .map(|path| std::path::PathBuf::from(path).with_extension("state.ron")),
                wgpu_options: native_wgpu_options(),
                ..Default::default()
            },
            Box::new(|cc| Ok(Box::new(panels::ui_studio::StandaloneUiStudioApp::new(cc)))),
        );
    }

    macos_menu::install_prelaunch_hooks();

    eframe::run_native(
        "NeoFlash",
        eframe::NativeOptions {
            viewport: eframe::egui::ViewportBuilder::default()
                .with_title("NeoFlash — Classic workspace")
                .with_inner_size(fixed.unwrap_or([1440.0, 960.0]))
                .with_min_inner_size([1024.0, 720.0])
                .with_icon(app_icon()),
            persist_window: fixed.is_none(),
            // Native acceptance must not replace the user's saved workspace.
            persistence_path: std::env::var_os("NEOFLASH_SCREENSHOT")
                .map(|path| std::path::PathBuf::from(path).with_extension("state.ron")),
            wgpu_options: native_wgpu_options(),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(app::Editor::new(cc)))),
    )
}
