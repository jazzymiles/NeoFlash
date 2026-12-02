use raw_window_handle::RawDisplayHandle;

/// Handles interfacing with the OS clipboard.
///
/// If the "clipboard" feature is off, or we cannot connect to the OS clipboard,
/// then a fallback clipboard that just works within the same app is used instead.
pub struct Clipboard {
    #[cfg(all(
        not(any(target_os = "android", target_os = "ios")),
        feature = "arboard",
    ))]
    arboard: Option<arboard::Clipboard>,

    #[cfg(all(
        any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd"
        ),
        feature = "smithay-clipboard"
    ))]
    smithay: Option<std::sync::Arc<std::sync::Mutex<smithay_clipboard::Clipboard>>>,

    /// Fallback manual clipboard.
    clipboard: String,
}

impl Clipboard {
    /// Construct a new instance
    pub fn new(raw_display_handle: Option<RawDisplayHandle>) -> Self {
        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        let smithay = init_smithay_clipboard(raw_display_handle)
            .map(|cb| std::sync::Arc::new(std::sync::Mutex::new(cb)));

        Self::from_smithay(
            #[cfg(all(
                any(
                    target_os = "linux",
                    target_os = "dragonfly",
                    target_os = "freebsd",
                    target_os = "netbsd",
                    target_os = "openbsd"
                ),
                feature = "smithay-clipboard"
            ))]
            smithay,
            matches!(raw_display_handle, Some(RawDisplayHandle::Wayland(_))),
        )
    }

    /// Construct a clipboard bound to `egui_ctx` so multi-viewport Wayland sessions share one
    /// `wl_data_device` clipboard instance and expose synchronous Wayland text reads to menu actions.
    pub fn new_with_context(
        egui_ctx: &egui::Context,
        raw_display_handle: Option<RawDisplayHandle>,
    ) -> Self {
        let is_wayland = matches!(raw_display_handle, Some(RawDisplayHandle::Wayland(_)));
        if is_wayland {
            egui_ctx.data_mut(|d| d.insert_temp(egui::Id::new("egui-winit-wayland-display"), true));
        }

        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        let smithay = {
            type SharedSmithay = std::sync::Arc<std::sync::Mutex<smithay_clipboard::Clipboard>>;
            type WaylandReader = std::sync::Arc<dyn Fn() -> Result<String, String> + Send + Sync>;
            let handle_id = egui::Id::new("egui-winit-smithay-clipboard");
            if let Some(existing) = egui_ctx.data(|d| d.get_temp::<SharedSmithay>(handle_id)) {
                Some(existing)
            } else if let Some(cb) = init_smithay_clipboard(raw_display_handle) {
                let shared = std::sync::Arc::new(std::sync::Mutex::new(cb));
                let reader_cb = std::sync::Arc::clone(&shared);
                let reader: WaylandReader = std::sync::Arc::new(move || {
                    let mut guard = reader_cb
                        .lock()
                        .map_err(|_| "Wayland clipboard lock poisoned".to_owned())?;
                    guard.load().map_err(|err| err.to_string())
                });
                egui_ctx.data_mut(|d| {
                    d.insert_temp(handle_id, std::sync::Arc::clone(&shared));
                    d.insert_temp(egui::Id::new("neoflash-wayland-clipboard-reader"), reader);
                });
                Some(shared)
            } else {
                None
            }
        };

        Self::from_smithay(
            #[cfg(all(
                any(
                    target_os = "linux",
                    target_os = "dragonfly",
                    target_os = "freebsd",
                    target_os = "netbsd",
                    target_os = "openbsd"
                ),
                feature = "smithay-clipboard"
            ))]
            smithay,
            is_wayland,
        )
    }

    fn from_smithay(
        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        smithay: Option<std::sync::Arc<std::sync::Mutex<smithay_clipboard::Clipboard>>>,
        is_wayland: bool,
    ) -> Self {
        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        let skip_arboard = smithay.is_some() || is_wayland;
        #[cfg(not(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        )))]
        let skip_arboard = is_wayland;

        Self {
            #[cfg(all(
                not(any(target_os = "android", target_os = "ios")),
                feature = "arboard",
            ))]
            arboard: if skip_arboard { None } else { init_arboard() },

            #[cfg(all(
                any(
                    target_os = "linux",
                    target_os = "dragonfly",
                    target_os = "freebsd",
                    target_os = "netbsd",
                    target_os = "openbsd"
                ),
                feature = "smithay-clipboard"
            ))]
            smithay,

            clipboard: Default::default(),
        }
    }

    pub fn get(&mut self) -> Option<String> {
        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        if let Some(clipboard) = &self.smithay {
            return match clipboard.lock() {
                Ok(mut guard) => match guard.load() {
                    Ok(text) => Some(text),
                    Err(err) => {
                        log::error!("smithay paste error: {err}");
                        None
                    }
                },
                Err(_) => None,
            };
        }

        #[cfg(all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "arboard",
        ))]
        if let Some(clipboard) = &mut self.arboard {
            return match clipboard.get_text() {
                Ok(text) => Some(text),
                Err(err) => {
                    log::error!("arboard paste error: {err}");
                    None
                }
            };
        }

        Some(self.clipboard.clone())
    }

    pub fn set_text(&mut self, text: String) {
        #[cfg(all(
            any(
                target_os = "linux",
                target_os = "dragonfly",
                target_os = "freebsd",
                target_os = "netbsd",
                target_os = "openbsd"
            ),
            feature = "smithay-clipboard"
        ))]
        if let Some(clipboard) = &self.smithay {
            if let Ok(mut guard) = clipboard.lock() {
                guard.store(text);
            }
            return;
        }

        #[cfg(all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "arboard",
        ))]
        if let Some(clipboard) = &mut self.arboard {
            if let Err(err) = clipboard.set_text(text) {
                log::error!("arboard copy/cut error: {err}");
            }
            return;
        }

        self.clipboard = text;
    }

    pub fn set_image(&mut self, image: &egui::ColorImage) {
        #[cfg(all(
            not(any(target_os = "android", target_os = "ios")),
            feature = "arboard",
        ))]
        if let Some(clipboard) = &mut self.arboard {
            if let Err(err) = clipboard.set_image(arboard::ImageData {
                width: image.width(),
                height: image.height(),
                bytes: std::borrow::Cow::Borrowed(bytemuck::cast_slice(&image.pixels)),
            }) {
                log::error!("arboard copy/cut error: {err}");
            }
            log::debug!("Copied image to clipboard");
            return;
        }

        log::error!(
            "Copying images is not supported. Enable the 'clipboard' feature of `egui-winit` to enable it."
        );
        _ = image;
    }
}

#[cfg(all(
    not(any(target_os = "android", target_os = "ios")),
    feature = "arboard",
))]
fn init_arboard() -> Option<arboard::Clipboard> {
    profiling::function_scope!();

    log::trace!("Initializing arboard clipboard…");
    match arboard::Clipboard::new() {
        Ok(clipboard) => Some(clipboard),
        Err(err) => {
            log::warn!("Failed to initialize arboard clipboard: {err}");
            None
        }
    }
}

#[cfg(all(
    any(
        target_os = "linux",
        target_os = "dragonfly",
        target_os = "freebsd",
        target_os = "netbsd",
        target_os = "openbsd"
    ),
    feature = "smithay-clipboard"
))]
fn init_smithay_clipboard(
    raw_display_handle: Option<RawDisplayHandle>,
) -> Option<smithay_clipboard::Clipboard> {
    #![allow(clippy::undocumented_unsafe_blocks)]

    profiling::function_scope!();

    if let Some(RawDisplayHandle::Wayland(display)) = raw_display_handle {
        log::trace!("Initializing smithay clipboard…");
        #[expect(unsafe_code)]
        Some(unsafe { smithay_clipboard::Clipboard::new(display.display.as_ptr()) })
    } else {
        #[cfg(feature = "wayland")]
        log::debug!("Cannot init smithay clipboard without a Wayland display handle");
        #[cfg(not(feature = "wayland"))]
        log::debug!(
            "Cannot init smithay clipboard: the 'wayland' feature of 'egui-winit' is not enabled"
        );
        None
    }
}
