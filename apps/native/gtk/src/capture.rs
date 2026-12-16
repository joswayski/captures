//! Display screenshots in the live app, through the shared capture flow:
//! `CaptureFlow` and `Request::CaptureDisplay` on X11 (the display under
//! the pointer, Escape cancels), and the desktop portal's Screenshot on
//! Wayland. As shipping, the preview stack leaves the screen first unless
//! it is included in captures, the configured countdown runs, and a
//! saved capture joins History, the preview stack and, when enabled, the
//! clipboard.

use std::rc::Rc;
use std::time::{Duration, Instant};

use captures_app::capture_flow::CaptureFlow;
use captures_capture::CaptureMode;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};

use crate::{Host, emit};

/// Shipping `CAPTURE_HUD_HIDE_SETTLE_MS`: a hidden surface's last frame
/// leaves the compositor before the screen is read.
pub(crate) const SETTLE: Duration = Duration::from_millis(40);

/// Owns the one capture in flight; dropping it ends the flow.
pub enum Flow {
    X11(CaptureFlow),
    Portal(captures_app::capture_flow::PortalCapture),
}

impl Flow {
    pub(crate) fn generation(&self) -> u64 {
        match self {
            Flow::X11(flow) => flow.generation(),
            Flow::Portal(flow) => flow.generation(),
        }
    }

    pub(crate) fn cancel(&self) {
        match self {
            Flow::X11(flow) => flow.cancel(),
            Flow::Portal(flow) => flow.cancel(),
        }
    }
}

/// Shown instead of recording where the desktop portal has no ScreenCast
/// monitor source (no xdg-desktop-portal, or a backend without ScreenCast).
pub const SCREENCAST_UNAVAILABLE: &str = "Screen recording on Wayland needs the desktop's \
    ScreenCast portal (xdg-desktop-portal with a ScreenCast backend), which this session \
    does not provide.";

/// The ScreenCast portal's `AvailableSourceTypes` (1 monitor, 2 window), or
/// `None` when the portal or its ScreenCast interface is missing. Blocks on
/// D-Bus: call it off the main thread.
pub(crate) fn screencast_sources() -> Option<u32> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).ok()?;
    let reply = bus
        .call_sync(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&("org.freedesktop.portal.ScreenCast", "AvailableSourceTypes").to_variant()),
            Some(glib::VariantTy::new("(v)").expect("valid type")),
            gio::DBusCallFlags::NONE,
            5000,
            gio::Cancellable::NONE,
        )
        .ok()?;
    reply.child_value(0).as_variant()?.get::<u32>()
}

/// Whether the ScreenCast portal can share a monitor, asked off the main
/// thread. Wayland recording checks it before hiding any window.
pub(crate) async fn screencast_available() -> bool {
    gio::spawn_blocking(|| screencast_sources().is_some_and(|types| types & 1 != 0))
        .await
        .unwrap_or(false)
}

/// A portal screenshot's ownership: a child of an accepted portal take
/// (the HUD's Screenshot), or the whole capture gate otherwise.
pub(crate) fn begin_portal(
    host: &Host,
) -> Result<captures_app::capture_flow::PortalCapture, String> {
    match host.recorder.borrow().as_ref() {
        Some(recorder) => recorder.flow.borrow().begin_recording_portal_screenshot(),
        None => captures_app::capture_flow::PortalCapture::begin(),
    }
}

pub fn wayland(host: &Host) -> bool {
    gdk::Display::default().is_some_and(|display| display.type_().name() == "GdkWaylandDisplay")
        || host
            .app
            .windows()
            .first()
            .is_some_and(|window| WidgetExt::display(window).type_().name() == "GdkWaylandDisplay")
}

impl Host {
    /// Shipping's `conceal_capture_chrome_for_snapshot`: the windows to hide
    /// (and show again afterwards) before a still is taken. The portal path
    /// unmaps every Captures window, as the wgpu host, so consent and the
    /// still never include them. Elsewhere the preview stack leaves unless
    /// it belongs in captures, and the launch and Recording ready notices
    /// close for good. A visible update notice stays, so it can be captured
    /// like any window (as on Windows). Linux cannot keep
    /// the recording controls out (shipping `canExcludeRecordingControls`),
    /// so they stay.
    pub(crate) fn conceal_for_snapshot(
        &self,
        settings: &captures_settings::AppSettings,
        portal: bool,
    ) -> Vec<gtk::Window> {
        if !portal {
            let launch = self.startup_notice.borrow_mut().take();
            let ready = self.recording_ready.borrow_mut().take();
            for notice in launch.into_iter().chain(ready) {
                notice.close();
            }
        }
        // Shipping hides the region guide while a screenshot is taken beside
        // the take, then shows it again.
        let guide = self
            .recorder
            .borrow()
            .as_ref()
            .and_then(|recorder| recorder.guide());
        self.app
            .windows()
            .into_iter()
            .filter(|window| window.is_visible())
            .filter(|window| {
                portal
                    || guide.as_ref() == Some(window)
                    || (!settings.include_mini_previews_in_captures
                        && self.previews.borrow().as_ref().is_some_and(|previews| {
                            previews.window.upcast_ref::<gtk::Window>() == window
                        }))
            })
            .collect()
    }
}

impl Host {
    /// Display on X11 or through the Screenshot portal; on Wayland also
    /// Window, through a window-only ScreenCast grant (the portal's own
    /// picker replaces the window overlay there).
    pub(crate) fn capture_now(self: &Rc<Self>, mode: CaptureMode) {
        // Cancellation releases the shared generation before the exit
        // animation and hidden-window cleanup finish. Keep that owner intact.
        if self.capture.borrow().is_some() {
            return self.capture_failed("A capture is already in progress");
        }
        let settings = captures_settings::load(&self.settings_file).unwrap_or_default();
        let seconds = settings.screenshot_countdown_seconds;
        let portal = wayland(self);
        let flow = if portal {
            begin_portal(self).map(Flow::Portal)
        } else if let Some(recorder) = self.recorder.borrow().as_ref() {
            // Shipping's Screenshot Display beside a running take.
            recorder
                .flow
                .borrow()
                .begin_recording_screenshot(seconds)
                .map(Flow::X11)
        } else {
            CaptureFlow::begin(seconds).map(Flow::X11)
        };
        let flow = match flow {
            Ok(flow) => flow,
            Err(error) => return self.capture_failed(&error),
        };
        let generation = flow.generation();
        *self.capture.borrow_mut() = Some(flow);
        let hidden = self.conceal_for_snapshot(&settings, portal);
        for window in &hidden {
            window.set_visible(false);
        }
        let started = Instant::now();
        let host = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let Some(owner) = host.upgrade() else {
                return;
            };
            crate::countdown::wait(&owner, generation, seconds, None).await;
            // The countdown itself must leave the compositor too, even
            // when the profile had no other visible windows to hide.
            glib::timeout_future(SETTLE).await;
            let root = owner.history_root.clone();
            let include_cursor = settings.recording.show_cursor;
            let result = gio::spawn_blocking(move || {
                capture(root, generation, portal, mode, include_cursor)
            })
            .await
            .unwrap_or_else(|_| Err("couldn’t finish the capture".into()));
            for window in &hidden {
                window.set_visible(true);
            }
            let Some(host) = host.upgrade() else { return };
            host.capture.borrow_mut().take();
            match result {
                Ok(Some(artifact)) => {
                    host.captured(artifact, &settings, portal, started);
                }
                Ok(None) => emit("capture-cancelled", serde_json::json!({"portal": portal})),
                Err(error) => host.capture_failed(&error),
            }
        });
    }

    /// A saved capture: History reloads, the newest card joins the preview
    /// stack, and auto-copy puts it on the clipboard.
    pub(crate) fn captured(
        self: &Rc<Self>,
        artifact: captures_app::Artifact,
        settings: &captures_settings::AppSettings,
        portal: bool,
        started: Instant,
    ) {
        emit(
            "captured",
            serde_json::json!({"id": artifact.entry.id, "mode": artifact.entry.mode,
            "portal": portal, "ms": started.elapsed().as_secs_f64() * 1000.}),
        );
        if let Some(history) = self.history.borrow().as_ref() {
            history.reload();
        }
        let id = artifact.entry.id.clone();
        let previews = settings
            .show_mini_previews
            .then(|| self.show_captured_preview(artifact.entry));
        if settings.auto_copy_to_clipboard {
            let path = artifact.image_path;
            glib::spawn_future_local(async move {
                let result = copy_image(path).await;
                emit("auto-copy", serde_json::json!({"ok": result.is_ok()}));
                if let Some(previews) = previews {
                    previews.copied(&id, result);
                }
            });
        }
    }

    pub(crate) fn capture_failed(&self, error: &str) {
        emit("capture-failed", serde_json::json!({"error": error}));
        self.show_error(error);
    }
}

type Replaced = Box<dyn Fn(u64)>;

thread_local! {
    /// The preview stack's handler for a copy that no longer holds the clipboard.
    static CLIPBOARD_REPLACED: std::cell::RefCell<Option<Replaced>> = std::cell::RefCell::default();
}

/// Report each copy that stops holding the clipboard (another app copied,
/// the clipboard was cleared, or a newer copy replaced it) by its id.
pub(crate) fn watch_clipboard(replaced: impl Fn(u64) + 'static) {
    CLIPBOARD_REPLACED.with(|handler| *handler.borrow_mut() = Some(Box::new(replaced)));
}

/// Copy a capture's image, as auto-copy and a preview's Copy do. Copies go
/// through arboard, as shipping and the wgpu host: on Wayland its
/// wlr-data-control path needs no input serial, which a capture started from
/// a shortcut or the tray never gives GDK. Each copy's thread serves the
/// selection and waits until something replaces it, then reports that
/// through `watch_clipboard`: arboard learns it from X11's SelectionClear or
/// the data-control source's cancel, with no focus needed (GDK's own
/// clipboard hears a Wayland change only while a Captures window has focus,
/// which the preview stack never takes). `Ok(Some(id))` while this copy
/// holds the clipboard, `Ok(None)` when it was replaced at once.
pub(crate) async fn copy_image(path: std::path::PathBuf) -> Result<Option<u64>, String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc;
    enum Step {
        Holding,
        Done(Result<(), String>),
    }
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let copy = NEXT.fetch_add(1, Ordering::Relaxed);
    let (send, steps) = mpsc::channel();
    std::thread::Builder::new()
        .name("captures-clipboard".into())
        .spawn(move || {
            let result = (|| {
                use arboard::SetExtLinux as _;
                // A PNG (every capture) is served as it is: decoding it and
                // encoding it again kept a full RGBA copy alive (33 MB at 4K)
                // for as long as Captures held the clipboard.
                let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                let png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
                let image = if png {
                    None
                } else {
                    Some(
                        image::load_from_memory(&bytes)
                            .map_err(|e| e.to_string())?
                            .into_rgba8(),
                    )
                };
                let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
                let _ = send.send(Step::Holding);
                let set = clipboard.set().wait();
                match image {
                    None => set.png(bytes),
                    Some(image) => {
                        drop(bytes);
                        set.image(arboard::ImageData {
                            width: image.width() as usize,
                            height: image.height() as usize,
                            bytes: std::borrow::Cow::Owned(image.into_raw()),
                        })
                    }
                }
                .map_err(|e| format!("Could not copy image: {e}"))
            })();
            let _ = send.send(Step::Done(result));
            glib::MainContext::default().invoke(move || {
                CLIPBOARD_REPLACED.with(|handler| {
                    if let Some(replaced) = handler.borrow().as_ref() {
                        replaced(copy);
                    }
                });
            });
        })
        .map_err(|e| e.to_string())?;
    gio::spawn_blocking(move || {
        match steps.recv() {
            Ok(Step::Holding) => {}
            Ok(Step::Done(result)) => return result.map(|()| None),
            Err(_) => return Err("couldn’t copy the image".into()),
        }
        // Serving errors arrive at once; a copy still waiting holds it.
        match steps.recv_timeout(std::time::Duration::from_millis(250)) {
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(Some(copy)),
            Ok(Step::Done(Ok(()))) | Ok(Step::Holding) => Ok(None),
            Ok(Step::Done(Err(error))) => Err(error),
            Err(mpsc::RecvTimeoutError::Disconnected) => Err("couldn’t copy the image".into()),
        }
    })
    .await
    .unwrap_or_else(|_| Err("couldn’t copy the image".into()))
}

fn capture(
    root: std::path::PathBuf,
    generation: u64,
    portal: bool,
    mode: CaptureMode,
    include_cursor: bool,
) -> Result<Option<captures_app::Artifact>, String> {
    if portal {
        return captures_app::capture_portal_screenshot(&root, generation, mode, include_cursor)
            .map_err(|error| error.to_string());
    }
    let display_id = pointer_display()?;
    match captures_app::execute(captures_app::Request::CaptureDisplay {
        root,
        display_id,
        generation,
        include_cursor,
    }) {
        Ok(captures_app::Response::Captured { artifact }) => Ok(Some(artifact)),
        Ok(_) => unreachable!("CaptureDisplay returns Captured"),
        Err(captures_app::Error::Cancelled) => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

/// Shipping starts on the display under the pointer, looked up fresh, else
/// the primary display.
pub(crate) fn pointer_display() -> Result<String, String> {
    let backend = captures_capture::XcapBackend;
    captures_capture::pointer_position()
        .and_then(|point| backend.display_id_at_point(point))
        .or_else(|| {
            let displays = backend.displays().ok()?;
            displays
                .iter()
                .find(|display| display.is_primary)
                .or(displays.first())
                .map(|display| display.id.clone())
        })
        .ok_or_else(|| "No display is available for capture.".into())
}
