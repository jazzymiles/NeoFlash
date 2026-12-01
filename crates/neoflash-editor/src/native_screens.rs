//! Read-only native screen/pointer coordinates; no window mutation or document access.
use crate::workspace::ScreenRect;

/// Continue an already captured panel gesture after the pointer leaves its
/// viewport. Winit may omit MouseInput release after CursorLeft clears its
/// local pointer position. AppKit supplies global logical points, not pixels.
#[cfg(all(target_os = "macos", not(test)))]
pub fn pointer_state() -> Option<(eframe::egui::Pos2, bool)> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSEvent, NSScreen};
    let main_thread = MainThreadMarker::new()?;
    let screens = NSScreen::screens(main_thread);
    let primary = screens.iter().next()?;
    let primary_frame = primary.frame();
    let point = NSEvent::mouseLocation();
    let position = eframe::egui::pos2(
        point.x as f32,
        (primary_frame.origin.y + primary_frame.size.height - point.y) as f32,
    );
    position
        .is_finite()
        .then(|| (position, NSEvent::pressedMouseButtons() & 1 != 0))
}

#[cfg(all(target_os = "windows", not(test)))]
pub fn pointer_state() -> Option<(eframe::egui::Pos2, bool)> {
    win32_screens::pointer_state()
}

#[cfg(any(not(any(target_os = "macos", target_os = "windows")), test))]
pub fn pointer_state() -> Option<(eframe::egui::Pos2, bool)> {
    None
}

/// Identity and content rectangle of the frontmost NeoFlash window under a desktop point.
#[cfg_attr(
    any(test, not(any(target_os = "macos", target_os = "windows"))),
    allow(dead_code)
)]
#[derive(Clone, Debug, PartialEq)]
pub enum NativeDockWindow {
    Main(eframe::egui::Rect),
    Floating {
        rect: eframe::egui::Rect,
        title: Option<String>,
    },
}

impl NativeDockWindow {
    #[allow(dead_code)]
    pub fn rect(&self) -> eframe::egui::Rect {
        match self {
            Self::Main(rect) | Self::Floating { rect, .. } => *rect,
        }
    }
}

/// Frontmost native content rectangle under a desktop point. `None` means the
/// platform cannot answer; `Some(None)` means desktop or another application.
/// This prevents a drop from going through a floating window into the root.
#[allow(dead_code)]
pub fn front_window_at(position: eframe::egui::Pos2) -> Option<Option<eframe::egui::Rect>> {
    front_dock_window_at(position, None, &[], false).map(|window| window.map(|found| found.rect()))
}

/// Like [`front_window_at`], but distinguishes the root NeoFlash window from floating panels and
/// skips a floating panel window that is currently being dragged in its entirety so the receiving
/// window underneath it can accept dock drops.
#[cfg(all(target_os = "macos", not(test)))]
pub fn front_dock_window_at(
    position: eframe::egui::Pos2,
    excluded_title: Option<&str>,
    excluded_rects: &[eframe::egui::Rect],
    exclude_all_floating: bool,
) -> Option<Option<NativeDockWindow>> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSEvent, NSScreen, NSWindow};
    let main_thread = MainThreadMarker::new()?;
    let screens = NSScreen::screens(main_thread);
    let primary = screens.iter().next()?.frame();
    let primary_top = primary.origin.y + primary.size.height;
    let mut cocoa_point = NSEvent::mouseLocation();
    cocoa_point.x = f64::from(position.x);
    cocoa_point.y = primary_top - f64::from(position.y);
    let app = NSApplication::sharedApplication(main_thread);
    let root_number = crate::native_windows::root_window_number();
    let mut below = 0;
    for _ in 0..32 {
        let number = NSWindow::windowNumberAtPoint_belowWindowWithWindowNumber(
            cocoa_point,
            below,
            main_thread,
        );
        if number <= 0 {
            return Some(None);
        }
        let Some(window) = app.windowWithWindowNumber(number) else {
            return Some(None);
        };
        if !window.isVisible() || window.isMiniaturized() {
            below = number;
            continue;
        }
        let content = window.contentRectForFrameRect(window.frame());
        let Some(area) = cocoa_work_area(
            primary_top,
            [content.origin.x, content.origin.y],
            [content.size.width, content.size.height],
        ) else {
            return Some(None);
        };
        let rect = eframe::egui::Rect::from_min_size(
            eframe::egui::pos2(area.origin[0], area.origin[1]),
            eframe::egui::vec2(area.size[0], area.size[1]),
        );
        if root_number > 0 && number == root_number {
            return Some(Some(NativeDockWindow::Main(rect)));
        }
        let title = crate::native_windows::floating_window_title_for_number(number).or_else(|| {
            let raw = window.title().to_string();
            (!raw.is_empty()).then_some(raw)
        });
        if exclude_all_floating
            || excluded_title.is_some_and(|ex| title.as_deref() == Some(ex))
            || excluded_rects.iter().any(|ex| {
                rect.min.distance(ex.min) < 28. && (rect.width() - ex.width()).abs() < 28.
            })
        {
            below = number;
            continue;
        }
        return Some(Some(NativeDockWindow::Floating { rect, title }));
    }
    Some(None)
}

#[cfg(all(target_os = "windows", not(test)))]
pub fn front_dock_window_at(
    position: eframe::egui::Pos2,
    excluded_title: Option<&str>,
    excluded_rects: &[eframe::egui::Rect],
    exclude_all_floating: bool,
) -> Option<Option<NativeDockWindow>> {
    win32_screens::front_dock_window_at(
        position,
        excluded_title,
        excluded_rects,
        exclude_all_floating,
    )
}

#[cfg(any(not(any(target_os = "macos", target_os = "windows")), test))]
pub fn front_dock_window_at(
    _position: eframe::egui::Pos2,
    _excluded_title: Option<&str>,
    _excluded_rects: &[eframe::egui::Rect],
    _exclude_all_floating: bool,
) -> Option<Option<NativeDockWindow>> {
    None
}

/// Empty means the caller must use its known root-window rectangle as fallback.
/// Cocoa screens use global OS logical points, regardless of Retina scale.
#[cfg(all(target_os = "macos", not(test)))]
pub fn available_work_areas() -> Vec<ScreenRect> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::NSScreen;
    let Some(main_thread) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = NSScreen::screens(main_thread);
    // NSScreen.screens[0] contains the menu bar and defines the desktop origin.
    // NSScreen.mainScreen instead follows the active window: never use it here.
    let Some(primary) = screens.iter().next() else {
        return Vec::new();
    };
    let frame = primary.frame();
    let primary_top = frame.origin.y + frame.size.height;
    if !primary_top.is_finite() {
        return Vec::new();
    };
    screens
        .iter()
        .take(64)
        .filter_map(|screen| {
            let visible = screen.visibleFrame();
            cocoa_work_area(
                primary_top,
                [visible.origin.x, visible.origin.y],
                [visible.size.width, visible.size.height],
            )
        })
        .collect()
}

#[cfg(all(target_os = "windows", not(test)))]
pub fn available_work_areas() -> Vec<ScreenRect> {
    win32_screens::available_work_areas()
}

#[cfg(any(not(any(target_os = "macos", target_os = "windows")), test))]
pub fn available_work_areas() -> Vec<ScreenRect> {
    Vec::new()
}

#[cfg(any(target_os = "windows", test))]
fn win32_px_to_logical(px: [i32; 2], dpi: u32) -> Option<eframe::egui::Pos2> {
    let scale = (if dpi == 0 { 96.0 } else { dpi as f32 }) / 96.0;
    if !scale.is_finite() || scale <= 0.0 {
        return None;
    }
    let pos = eframe::egui::pos2(px[0] as f32 / scale, px[1] as f32 / scale);
    pos.is_finite().then_some(pos)
}

#[cfg(any(target_os = "windows", test))]
fn win32_rect_to_screen_rect(
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    dpi: u32,
) -> Option<ScreenRect> {
    let scale = (if dpi == 0 { 96.0 } else { dpi as f32 }) / 96.0;
    if !scale.is_finite() || scale <= 0.0 || right <= left || bottom <= top {
        return None;
    }
    let area = ScreenRect {
        origin: [left as f32 / scale, top as f32 / scale],
        size: [(right - left) as f32 / scale, (bottom - top) as f32 / scale],
    };
    area.is_valid().then_some(area)
}

#[cfg(all(target_os = "windows", not(test)))]
mod win32_screens {
    use super::{NativeDockWindow, ScreenRect, win32_px_to_logical, win32_rect_to_screen_rect};

    const GWL_STYLE: i32 = -16;
    const GWL_EXSTYLE: i32 = -20;
    const WS_CHILD: i32 = 0x4000_0000;
    const WS_MAXIMIZEBOX: i32 = 0x0001_0000;
    const WS_EX_TRANSPARENT: i32 = 0x0000_0020;
    const WS_EX_LAYERED: i32 = 0x0008_0000;
    const DWMWA_CLOAKED: u32 = 14;
    const GW_HWNDNEXT: u32 = 2;
    const SM_SWAPBUTTON: i32 = 23;
    const VK_LBUTTON: i32 = 0x01;
    const VK_RBUTTON: i32 = 0x02;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct WinRect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: WinRect,
        rc_work: WinRect,
        dw_flags: u32,
    }

    unsafe extern "system" {
        fn GetCurrentProcessId() -> u32;
        fn GetCurrentThreadId() -> u32;
        fn GetCursorPos(lpPoint: *mut Point) -> i32;
        fn GetAsyncKeyState(vKey: i32) -> i16;
        fn GetSystemMetrics(nIndex: i32) -> i32;
        fn GetDpiForWindow(hwnd: isize) -> u32;
        fn GetDpiForSystem() -> u32;
        fn GetTopWindow(hWnd: isize) -> isize;
        fn GetWindow(hWnd: isize, uCmd: u32) -> isize;
        fn IsWindowVisible(hWnd: isize) -> i32;
        fn IsIconic(hWnd: isize) -> i32;
        fn GetWindowLongW(hWnd: isize, nIndex: i32) -> i32;
        fn GetWindowRect(hWnd: isize, lpRect: *mut WinRect) -> i32;
        fn GetClientRect(hWnd: isize, lpRect: *mut WinRect) -> i32;
        fn ClientToScreen(hWnd: isize, lpPoint: *mut Point) -> i32;
        fn GetWindowThreadProcessId(hWnd: isize, lpdwProcessId: *mut u32) -> u32;
        fn GetWindowTextLengthW(hWnd: isize) -> i32;
        fn GetWindowTextW(hWnd: isize, lpString: *mut u16, nMaxCount: i32) -> i32;
        fn EnumDisplayMonitors(
            hdc: isize,
            lprcClip: *const WinRect,
            lpfnEnum: unsafe extern "system" fn(isize, isize, *const WinRect, isize) -> i32,
            dwData: isize,
        ) -> i32;
        fn GetMonitorInfoW(hMonitor: isize, lpmi: *mut MonitorInfo) -> i32;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmGetWindowAttribute(
            hwnd: isize,
            dwAttribute: u32,
            pvAttribute: *mut u32,
            cbAttribute: u32,
        ) -> i32;
    }

    fn is_window_cloaked_or_clickthrough(hwnd: isize) -> bool {
        let ex_style = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) };
        if (ex_style & (WS_EX_LAYERED | WS_EX_TRANSPARENT)) == (WS_EX_LAYERED | WS_EX_TRANSPARENT) {
            return true;
        }
        let mut cloaked = 0u32;
        unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                &raw mut cloaked,
                std::mem::size_of::<u32>() as u32,
            ) == 0
                && cloaked != 0
        }
    }

    fn dpi_for_hwnd_or_system(hwnd: isize) -> u32 {
        let dpi = if hwnd != 0 {
            unsafe { GetDpiForWindow(hwnd) }
        } else {
            0
        };
        if dpi != 0 {
            return dpi;
        }
        let sys = unsafe { GetDpiForSystem() };
        if sys != 0 { sys } else { 96 }
    }

    fn read_window_title_nonempty(hwnd: isize) -> Option<String> {
        let len = unsafe { GetWindowTextLengthW(hwnd) };
        if len <= 0 {
            return None;
        }
        let cap = (len as usize).min(512) + 1;
        let mut buf = vec![0u16; cap];
        let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), cap as i32) };
        if copied <= 0 {
            return None;
        }
        let s = String::from_utf16_lossy(&buf[..copied as usize]);
        (!s.is_empty()).then_some(s)
    }

    fn client_logical_rect(hwnd: isize, dpi: u32) -> Option<eframe::egui::Rect> {
        let mut cr = WinRect::default();
        if unsafe { GetClientRect(hwnd, &mut cr) } == 0 {
            return None;
        }
        let mut origin = Point { x: 0, y: 0 };
        if unsafe { ClientToScreen(hwnd, &mut origin) } == 0 {
            return None;
        }
        let area = win32_rect_to_screen_rect(
            origin.x,
            origin.y,
            origin.x.saturating_add(cr.right - cr.left),
            origin.y.saturating_add(cr.bottom - cr.top),
            dpi,
        )?;
        Some(eframe::egui::Rect::from_min_size(
            eframe::egui::pos2(area.origin[0], area.origin[1]),
            eframe::egui::vec2(area.size[0], area.size[1]),
        ))
    }

    fn neoflash_window_dpi_at_px(pt: Point) -> u32 {
        let current_pid = unsafe { GetCurrentProcessId() };
        let current_tid = unsafe { GetCurrentThreadId() };
        let mut hwnd = unsafe { GetTopWindow(0) };
        for _ in 0..128 {
            if hwnd == 0 {
                break;
            }
            if unsafe { IsWindowVisible(hwnd) } != 0 && unsafe { IsIconic(hwnd) } == 0 {
                let mut pid = 0u32;
                let tid = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
                if pid == current_pid && tid == current_tid {
                    let mut wr = WinRect::default();
                    if unsafe { GetWindowRect(hwnd, &mut wr) } != 0
                        && pt.x >= wr.left
                        && pt.x < wr.right
                        && pt.y >= wr.top
                        && pt.y < wr.bottom
                    {
                        return dpi_for_hwnd_or_system(hwnd);
                    }
                }
            }
            hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
        }
        dpi_for_hwnd_or_system(crate::native_windows::root_window_number())
    }

    pub fn pointer_state() -> Option<(eframe::egui::Pos2, bool)> {
        let mut pt = Point::default();
        if unsafe { GetCursorPos(&mut pt) } == 0 {
            return None;
        }
        let dpi = neoflash_window_dpi_at_px(pt);
        let pos = win32_px_to_logical([pt.x, pt.y], dpi)?;
        let vk = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 {
            VK_RBUTTON
        } else {
            VK_LBUTTON
        };
        let down = (unsafe { GetAsyncKeyState(vk) } as u16 & 0x8000) != 0;
        Some((pos, down))
    }

    pub fn front_dock_window_at(
        position: eframe::egui::Pos2,
        excluded_title: Option<&str>,
        excluded_rects: &[eframe::egui::Rect],
        exclude_all_floating: bool,
    ) -> Option<Option<NativeDockWindow>> {
        let current_pid = unsafe { GetCurrentProcessId() };
        let current_tid = unsafe { GetCurrentThreadId() };
        let root_hwnd = crate::native_windows::root_window_number();
        let mut hwnd = unsafe { GetTopWindow(0) };
        for _ in 0..192 {
            if hwnd == 0 {
                return Some(None);
            }
            if unsafe { IsWindowVisible(hwnd) } == 0
                || unsafe { IsIconic(hwnd) } != 0
                || is_window_cloaked_or_clickthrough(hwnd)
            {
                hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
                continue;
            }
            let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) };
            if (style & WS_CHILD) != 0 {
                hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
                continue;
            }
            let mut wr = WinRect::default();
            if unsafe { GetWindowRect(hwnd, &mut wr) } == 0
                || (wr.right - wr.left) < 32
                || (wr.bottom - wr.top) < 32
            {
                hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
                continue;
            }
            let dpi = dpi_for_hwnd_or_system(hwnd);
            let Some(outer_area) =
                win32_rect_to_screen_rect(wr.left, wr.top, wr.right, wr.bottom, dpi)
            else {
                hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
                continue;
            };
            let outer_rect = eframe::egui::Rect::from_min_size(
                eframe::egui::pos2(outer_area.origin[0], outer_area.origin[1]),
                eframe::egui::vec2(outer_area.size[0], outer_area.size[1]),
            );
            if !outer_rect.contains(position) {
                hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
                continue;
            }

            let mut win_pid = 0u32;
            let win_tid = unsafe { GetWindowThreadProcessId(hwnd, &mut win_pid) };
            if win_pid != current_pid {
                return Some(None);
            }
            if win_tid != current_tid {
                hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
                continue;
            }

            let Some(rect) = client_logical_rect(hwnd, dpi) else {
                return Some(None);
            };
            if (root_hwnd != 0 && hwnd == root_hwnd) || (style & WS_MAXIMIZEBOX) != 0 {
                return Some(Some(NativeDockWindow::Main(rect)));
            }
            let title = crate::native_windows::floating_window_title_for_number(hwnd)
                .or_else(|| read_window_title_nonempty(hwnd));
            if exclude_all_floating
                || excluded_title.is_some_and(|ex| title.as_deref() == Some(ex))
                || excluded_rects.iter().any(|ex| {
                    rect.min.distance(ex.min) < 28. && (rect.width() - ex.width()).abs() < 28.
                })
            {
                hwnd = unsafe { GetWindow(hwnd, GW_HWNDNEXT) };
                continue;
            }
            return Some(Some(NativeDockWindow::Floating { rect, title }));
        }
        Some(None)
    }

    struct MonitorCollectCtx {
        dpi: u32,
        areas: Vec<ScreenRect>,
    }

    unsafe extern "system" fn collect_monitor_work_area(
        hmonitor: isize,
        _hdc: isize,
        _lprc: *const WinRect,
        dwdata: isize,
    ) -> i32 {
        let ctx = unsafe { &mut *(dwdata as *mut MonitorCollectCtx) };
        if ctx.areas.len() >= 64 {
            return 0;
        }
        let mut mi = MonitorInfo {
            cb_size: size_of::<MonitorInfo>() as u32,
            rc_monitor: WinRect::default(),
            rc_work: WinRect::default(),
            dw_flags: 0,
        };
        if unsafe { GetMonitorInfoW(hmonitor, &mut mi) } != 0
            && let Some(area) = win32_rect_to_screen_rect(
                mi.rc_work.left,
                mi.rc_work.top,
                mi.rc_work.right,
                mi.rc_work.bottom,
                ctx.dpi,
            )
        {
            ctx.areas.push(area);
        }
        1
    }

    pub fn available_work_areas() -> Vec<ScreenRect> {
        let mut ctx = MonitorCollectCtx {
            dpi: dpi_for_hwnd_or_system(crate::native_windows::root_window_number()),
            areas: Vec::with_capacity(4),
        };
        unsafe {
            EnumDisplayMonitors(
                0,
                std::ptr::null(),
                collect_monitor_work_area,
                (&raw mut ctx) as isize,
            );
        }
        ctx.areas
    }
}

#[cfg(any(target_os = "macos", test))]
fn cocoa_work_area(primary_top: f64, origin: [f64; 2], size: [f64; 2]) -> Option<ScreenRect> {
    let area = ScreenRect {
        origin: [origin[0] as f32, (primary_top - origin[1] - size[1]) as f32],
        size: [size[0] as f32, size[1] as f32],
    };
    area.is_valid().then_some(area)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cocoa_conversion_uses_primary_top_and_keeps_negative_monitor_coordinates() {
        assert_eq!(
            cocoa_work_area(900., [0., 50.], [1440., 826.]),
            Some(ScreenRect {
                origin: [0., 24.],
                size: [1440., 826.]
            })
        );
        assert_eq!(
            cocoa_work_area(900., [-1920., 0.], [1920., 1080.]),
            Some(ScreenRect {
                origin: [-1920., -180.],
                size: [1920., 1080.]
            })
        );
        assert_eq!(
            cocoa_work_area(900., [0., 900.], [1440., 900.]),
            Some(ScreenRect {
                origin: [0., -900.],
                size: [1440., 900.]
            })
        );
        assert!(cocoa_work_area(f64::NAN, [0., 0.], [1440., 900.]).is_none());
        assert!(cocoa_work_area(900., [f64::MAX, 0.], [1440., 900.]).is_none());
    }

    #[test]
    fn t505_win32_hidpi_conversion_scales_150_and_200_percent_and_preserves_negative_monitors() {
        // 150% DPI (`144` DPI on `2880x1800` Retina -> `1920x1200` logical points):
        assert_eq!(
            win32_px_to_logical([1440, 900], 144),
            Some(eframe::egui::pos2(960.0, 600.0))
        );
        assert_eq!(
            win32_rect_to_screen_rect(0, 0, 2880, 1740, 144),
            Some(ScreenRect {
                origin: [0.0, 0.0],
                size: [1920.0, 1160.0],
            })
        );
        // 200% DPI (`192` DPI) with negative secondary monitor coordinates:
        assert_eq!(
            win32_rect_to_screen_rect(-3840, 0, 0, 2160, 192),
            Some(ScreenRect {
                origin: [-1920.0, 0.0],
                size: [1920.0, 1080.0],
            })
        );
        // Invalid empty / inverted rects return `None`:
        assert!(win32_rect_to_screen_rect(100, 100, 100, 200, 144).is_none());
        assert!(win32_rect_to_screen_rect(0, 200, 100, 100, 144).is_none());
    }
}
