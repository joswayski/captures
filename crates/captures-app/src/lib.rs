//! Shared native application operations. Hosts schedule these off the UI thread.
//! Images stay in owned buffers/files, never JSON/base64. No browser or host window APIs.

pub mod app_windows;
pub mod capture_error;
pub mod capture_flow;
pub mod capture_menu;
pub mod clipboard;
pub mod compression_compare;
pub mod controls;
pub mod crash;
pub mod editor;
pub mod editor_canvas;
pub mod editor_chrome;
pub mod editor_export;
pub mod editor_fonts;
pub mod editor_image_background;
pub mod editor_image_decode;
pub mod editor_layers;
pub mod editor_output;
pub mod editor_render;
pub mod editor_session;
pub mod editor_text;
pub mod editor_viewport;
pub mod feedback;
pub mod file_size;
pub mod history_view;
pub mod icons;
pub mod login_item;
pub mod motion;
pub mod onboarding;
pub mod permission_recovery;
pub mod preferences;
pub mod preview;
pub mod preview_channel;
pub mod preview_chrome;
pub mod preview_drag;
pub mod preview_drag_style;
pub mod preview_motion;
pub mod profile_import;
pub mod recording_editor;
pub mod recording_editor_ui;
pub mod recording_hud;
pub mod recording_timeline;
pub mod region;
pub mod selection;
pub mod shortcuts;
pub mod system_shortcuts;
pub mod tray_notice;
pub mod ui_fonts;
pub mod update_notice;
pub mod updater;
pub mod window;

pub use captures_session::instance;

use captures_capture::{CaptureError, CaptureMode, DisplayDescriptor, XcapBackend};
use captures_history::{ArtifactKind, HistoryEntry};
use captures_media::{CancelToken, MediaKind, MediaToolchain};
use captures_recording::RecordingTarget;
use captures_settings::ScreenshotFormat;
use chrono::{Local, Utc};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
const PORTAL_SCREENSHOT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Capture(#[from] CaptureError),
    #[error(transparent)]
    History(#[from] captures_history::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("image encoding failed: {0}")]
    Image(String),
    #[error("media could not be opened: {0}")]
    Media(String),
    /// A path shipping's open_media does not accept, with shipping's copy.
    #[error("{0}")]
    Unsupported(String),
    #[error("Could not move export to Trash: {0}")]
    Trash(String),
    #[error("capture is no longer available")]
    Missing,
    #[error("Capture cancelled")]
    Cancelled,
    #[error("The selected display changed. Select the capture target again.")]
    DisplayChanged,
    #[error("Select a valid region inside the display.")]
    InvalidRegion,
    #[error("Window corner radius must be finite and nonnegative.")]
    InvalidWindowRadius,
    #[error("Saved to {path}, but history could not be updated: {reason}")]
    SavedWithoutMetadata { path: String, reason: String },
}

/// Development data stays beside the separate native settings identity.
pub fn default_history_root() -> PathBuf {
    captures_settings::default_native_settings_path().with_file_name("capture-history")
}

#[derive(Debug, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum Request {
    DefaultHistoryRoot,
    PreviewStartup,
    PreviewBuildInfo,
    Displays,
    RequestPermission,
    CaptureDisplay {
        root: PathBuf,
        display_id: String,
        generation: u64,
        include_cursor: bool,
    },
    History {
        root: PathBuf,
    },
    OpenImage {
        root: PathBuf,
        path: PathBuf,
        open_artifact_ids: Vec<String>,
    },
    OpenMedia {
        root: PathBuf,
        path: PathBuf,
        open_artifact_ids: Vec<String>,
        ffmpeg: Option<PathBuf>,
        ffprobe: Option<PathBuf>,
    },
    SaveScreenshot {
        root: PathBuf,
        id: String,
        directory: PathBuf,
        format: ScreenshotFormat,
    },
    SaveRecording {
        root: PathBuf,
        id: String,
        directory: PathBuf,
    },
    TrashPreview {
        root: PathBuf,
        id: String,
        saved_path: Option<PathBuf>,
    },
    PreparePreviewDrag {
        root: PathBuf,
        id: String,
    },
    ClearPreviousPreviewDrags {
        root: PathBuf,
    },
    Delete {
        root: PathBuf,
        id: String,
    },
    ClearHistory {
        root: PathBuf,
    },
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Artifact {
    pub entry: HistoryEntry,
    pub image_path: PathBuf,
    pub preview_path: PathBuf,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    HistoryRoot {
        path: PathBuf,
    },
    PreviewStartup {
        startup: Option<preview_channel::Startup>,
    },
    PreviewBuildInfo {
        version: Option<&'static str>,
    },
    Displays {
        displays: Vec<DisplayDescriptor>,
    },
    PermissionGranted,
    Captured {
        artifact: Artifact,
    },
    OpenedImage {
        artifact: Artifact,
        already_open: bool,
    },
    OpenedMedia {
        artifact: Artifact,
        already_open: bool,
    },
    History {
        artifacts: Vec<Artifact>,
    },
    Saved {
        artifact: Artifact,
        path: PathBuf,
    },
    PreviewTrashed {
        id: String,
    },
    PreviewDragPrepared {
        id: String,
        path: PathBuf,
    },
    PreviousPreviewDragsCleared,
    Deleted {
        id: String,
    },
}

/// Permission prompting happens only in RequestPermission, an explicit user action.
/// Hosts hide their capture UI before CaptureDisplay and always restore it on reply.
pub fn execute(request: Request) -> Result<Response, Error> {
    match request {
        Request::DefaultHistoryRoot => Ok(Response::HistoryRoot {
            path: default_history_root(),
        }),
        Request::PreviewStartup => Ok(Response::PreviewStartup {
            startup: preview_channel::startup().map_err(Error::Unsupported)?,
        }),
        Request::PreviewBuildInfo => Ok(Response::PreviewBuildInfo {
            version: preview_channel::version(),
        }),
        Request::Displays => {
            XcapBackend.ensure_permission(false)?;
            Ok(Response::Displays {
                displays: XcapBackend.displays()?,
            })
        }
        Request::RequestPermission => {
            XcapBackend.ensure_permission(true)?;
            Ok(Response::PermissionGranted)
        }
        Request::CaptureDisplay {
            root,
            display_id,
            generation,
            include_cursor,
        } => {
            if !capture_flow::is_current(generation) {
                return Err(Error::Cancelled);
            }
            XcapBackend.ensure_permission(false)?;
            if !captures_session::capture_session_available() {
                return Err(CaptureError::SessionUnavailable.into());
            }
            captures_session::dismiss_transient_shell_ui_before_capture();
            let cursor = include_cursor
                .then(captures_capture::pointer_cursor)
                .flatten();
            let mut frame = XcapBackend.capture_display(&display_id)?;
            // A session may lock during a backend/portal round trip. Discard it.
            if !captures_session::capture_session_available() {
                return Err(CaptureError::SessionUnavailable.into());
            }
            if let Some(cursor) = cursor {
                captures_capture::overlay_pointer_cursor(
                    &mut frame.image,
                    &frame.descriptor,
                    &cursor,
                    captures_capture::screenshot_pointer_scale(frame.descriptor.scale_factor),
                );
            }
            // Linearize Cancel versus Save before the irreversible history write.
            // Once committed, Escape cannot claim that the capture was cancelled.
            if !capture_flow::commit(generation) {
                return Err(Error::Cancelled);
            }
            Ok(Response::Captured {
                artifact: persist_screenshot(&root, &frame.image, CaptureMode::Display)?,
            })
        }
        Request::History { root } => Ok(Response::History {
            artifacts: list(&root)?,
        }),
        Request::OpenImage {
            root,
            path,
            open_artifact_ids,
        } => open_image(&root, &path, &open_artifact_ids),
        Request::OpenMedia {
            root,
            path,
            open_artifact_ids,
            ffmpeg,
            ffprobe,
        } => open_media(&root, &path, &open_artifact_ids, ffmpeg, ffprobe),
        Request::SaveScreenshot {
            root,
            id,
            directory,
            format,
        } => save_screenshot(&root, &id, &directory, format),
        Request::SaveRecording {
            root,
            id,
            directory,
        } => save_recording(&root, &id, &directory),
        Request::TrashPreview {
            root,
            id,
            saved_path,
        } => trash_preview(&root, &id, saved_path.as_deref(), move_export_to_trash),
        Request::PreparePreviewDrag { root, id } => Ok(Response::PreviewDragPrepared {
            path: preview_drag::prepare(&root, &id)?,
            id,
        }),
        Request::ClearPreviousPreviewDrags { root } => {
            preview_drag::clear_previous_exports(&root)?;
            Ok(Response::PreviousPreviewDragsCleared)
        }
        Request::Delete { root, id } => {
            captures_history::delete(&root, &id)?;
            Ok(Response::Deleted { id })
        }
        Request::ClearHistory { root } => {
            // Both hosts confirm clearing every capture kind, independent of the
            // selected filter. Never follow export paths or remove another root.
            // Hosts refresh even on error: deletion can be partial. Keep going
            // past an entry that cannot be deleted, then report the first error.
            let ids = captures_history::load(&root, Utc::now())?
                .into_iter()
                .map(|entry| entry.id);
            if let (_, Some(error)) = captures_history::delete_each(&root, ids) {
                return Err(error.into());
            }
            Ok(Response::History {
                artifacts: list(&root)?,
            })
        }
    }
}

fn artifact(root: &Path, entry: HistoryEntry) -> Result<Artifact, Error> {
    let directory = captures_history::entry_directory(root, &entry.id)?;
    let image_path = directory.join(if entry.kind.is_recording() {
        captures_history::HISTORY_PREVIEW_FILE
    } else {
        captures_history::HISTORY_IMAGE_FILE
    });
    Ok(Artifact {
        entry,
        image_path,
        preview_path: directory.join(captures_history::HISTORY_PREVIEW_FILE),
    })
}

pub fn list(root: &Path) -> Result<Vec<Artifact>, Error> {
    captures_history::load(root, Utc::now())?
        .into_iter()
        .filter(|entry| entry.kind == ArtifactKind::Screenshot)
        .map(|entry| artifact(root, entry))
        .collect()
}

/// The screenshot `list` would include for `id`, reading only its entry:
/// Preview Save and Trash run per click, and a full load reads every entry.
fn screenshot(root: &Path, id: &str) -> Result<Artifact, Error> {
    let entry = captures_history::load_entry(root, id, Utc::now())
        .ok()
        .flatten()
        .filter(|entry| entry.kind == ArtifactKind::Screenshot)
        .ok_or(Error::Missing)?;
    artifact(root, entry)
}

fn open_image(root: &Path, path: &Path, open_artifact_ids: &[String]) -> Result<Response, Error> {
    let source = path.canonicalize()?;
    if !source.is_file() {
        return Err(Error::Missing);
    }
    let previous = captures_history::find_by_saved_path(root, &source, true, Utc::now())?;
    open_image_with_previous(root, &source, previous, open_artifact_ids)
}

fn open_image_with_previous(
    root: &Path,
    source: &Path,
    previous: Option<HistoryEntry>,
    open_artifact_ids: &[String],
) -> Result<Response, Error> {
    let source_path = source
        .to_str()
        .ok_or_else(|| Error::Image("The image path is not valid UTF-8.".into()))?;
    if let Some(entry) = previous.as_ref()
        && open_artifact_ids.contains(&entry.id)
    {
        return Ok(Response::OpenedImage {
            artifact: artifact(root, entry.clone())?,
            already_open: true,
        });
    }
    let pixels = editor_image_decode::decode_opened_image(source).map_err(|error| {
        if error == editor_image_decode::UNSUPPORTED_OPEN_MESSAGE {
            Error::Unsupported(error)
        } else {
            Error::Image(error)
        }
    })?;
    let (png, preview) = captures_history::encode_png_and_thumbnail(&pixels)?;
    if let Some(entry) = previous.as_ref() {
        // Shipping reloads a closed source and drops its autosaved draft, but
        // only after the new pixels decode: a bad source keeps the draft.
        captures_history::editor_draft::discard(&root.with_file_name("editor-drafts"), &entry.id)?;
    }
    let mut entry = previous.unwrap_or_else(|| HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        kind: ArtifactKind::Screenshot,
        preview_url: String::new(),
        full_url: String::new(),
        width: pixels.width(),
        height: pixels.height(),
        size_bytes: png.len() as u64,
        created_at: Utc::now().to_rfc3339(),
        mode: Some(CaptureMode::Display),
        saved_path: None,
        mime_type: Some("image/png".into()),
        duration_ms: None,
        target: None,
        has_system_audio: false,
        has_microphone_audio: false,
        dropped_frames: 0,
    });
    entry.width = pixels.width();
    entry.height = pixels.height();
    entry.size_bytes = png.len() as u64;
    entry.saved_path = Some(source_path.into());
    entry.mime_type = Some("image/png".into());

    captures_history::save_capture(root, &entry, &png, &preview)?;
    Ok(Response::OpenedImage {
        artifact: artifact(root, entry)?,
        already_open: false,
    })
}

fn open_media(
    root: &Path,
    path: &Path,
    open_artifact_ids: &[String],
    ffmpeg: Option<PathBuf>,
    ffprobe: Option<PathBuf>,
) -> Result<Response, Error> {
    let source = path.canonicalize()?;
    if !source.is_file() {
        return Err(Error::Missing);
    }
    let previous = captures_history::find_by_saved_path(root, &source, false, Utc::now())?;
    if let Some(entry) = previous.as_ref()
        && open_artifact_ids.contains(&entry.id)
    {
        return Ok(Response::OpenedMedia {
            artifact: artifact(root, entry.clone())?,
            already_open: true,
        });
    }
    let mut header = [0; 12];
    let size = fs::File::open(&source)?.read(&mut header)?;
    let recording = header.starts_with(b"GIF87a")
        || header.starts_with(b"GIF89a")
        || header.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
        || (size >= 12 && &header[4..8] == b"ftyp");
    if !recording {
        let previous_screenshot = previous.filter(|entry| entry.kind == ArtifactKind::Screenshot);
        return match open_image_with_previous(
            root,
            &source,
            previous_screenshot,
            open_artifact_ids,
        )? {
            Response::OpenedImage {
                artifact,
                already_open,
            } => Ok(Response::OpenedMedia {
                artifact,
                already_open,
            }),
            _ => unreachable!("open_image returns OpenedImage"),
        };
    }
    if previous
        .as_ref()
        .is_some_and(|entry| entry.kind == ArtifactKind::Screenshot)
    {
        return Err(Error::Media("The source is already a screenshot in History; restore or discard its draft there before reopening.".into()));
    }
    let tools = MediaToolchain::new(
        ffmpeg.unwrap_or_else(|| "ffmpeg".into()),
        ffprobe.unwrap_or_else(|| "ffprobe".into()),
    );
    tools
        .verify_once()
        .map_err(|error| Error::Media(error.to_string()))?;
    let probe = tools
        .probe(&source)
        .map_err(|error| Error::Media(error.to_string()))?;
    recording_editor::validate_opened_source(&probe).map_err(Error::Media)?;
    let scratch = tempfile::tempdir()?;
    let poster = scratch.path().join("poster.png");
    let cancel = CancelToken::default();
    tools
        .create_poster(&source, &poster, &cancel)
        .map_err(|error| Error::Media(error.to_string()))?;
    let preview = fs::read(&poster)?;
    image::ImageReader::with_format(std::io::Cursor::new(&preview), image::ImageFormat::Png)
        .into_dimensions()
        .map_err(|error| Error::Media(error.to_string()))?;
    let source_path = source
        .to_str()
        .ok_or_else(|| Error::Media("The media path is not valid UTF-8.".into()))?;
    let mut entry = previous.unwrap_or_else(|| HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        kind: ArtifactKind::Video,
        preview_url: String::new(),
        full_url: String::new(),
        width: 0,
        height: 0,
        size_bytes: 0,
        created_at: Utc::now().to_rfc3339(),
        mode: None,
        saved_path: None,
        mime_type: None,
        duration_ms: None,
        target: None,
        has_system_audio: false,
        has_microphone_audio: false,
        dropped_frames: 0,
    });
    entry.kind = if probe.metadata.kind == MediaKind::Gif {
        ArtifactKind::Gif
    } else {
        ArtifactKind::Video
    };
    entry.width = probe.metadata.width;
    entry.height = probe.metadata.height;
    entry.size_bytes = probe.metadata.size_bytes;
    entry.saved_path = Some(source_path.into());
    entry.mime_type = Some(probe.metadata.mime_type);
    entry.duration_ms = probe.metadata.duration_ms;
    entry.target = Some(RecordingTarget::Display {
        display_id: "opened-file".into(),
    });
    entry.has_system_audio = probe.has_audio;
    entry.has_microphone_audio = false;
    captures_history::save_recording_reference(root, &entry, &preview)?;
    Ok(Response::OpenedMedia {
        artifact: artifact(root, entry)?,
        already_open: false,
    })
}

/// Commit a captured, color-normalized buffer once. Reused by backend tests.
pub fn persist_screenshot(
    root: &Path,
    image: &RgbaImage,
    mode: CaptureMode,
) -> Result<Artifact, Error> {
    let (png, preview) = captures_history::encode_png_and_thumbnail(image)?;
    let entry = HistoryEntry {
        id: uuid::Uuid::new_v4().to_string(),
        kind: ArtifactKind::Screenshot,
        preview_url: String::new(),
        full_url: String::new(),
        width: image.width(),
        height: image.height(),
        size_bytes: png.len() as u64,
        created_at: Utc::now().to_rfc3339(),
        mode: Some(mode),
        saved_path: None,
        mime_type: Some("image/png".into()),
        duration_ms: None,
        target: None,
        has_system_audio: false,
        has_microphone_audio: false,
        dropped_frames: 0,
    };
    captures_history::save_capture(root, &entry, &png, &preview)?;
    artifact(root, entry)
}

/// Acquire one Linux desktop-portal still and persist it through shared History.
/// The caller retains the matching [`capture_flow::PortalCapture`] until this
/// returns. `Ok(None)` is portal or local cancellation. Window capture uses a
/// window-only ScreenCast grant, stopped and closed before History publication.
/// Display capture retains the Screenshot portal's backend-controlled cursor.
#[cfg(target_os = "linux")]
pub fn capture_portal_screenshot(
    root: &Path,
    generation: u64,
    mode: CaptureMode,
    include_cursor: bool,
) -> Result<Option<Artifact>, Error> {
    if !capture_flow::is_current(generation) {
        return Ok(None);
    }
    if !captures_session::capture_session_available() {
        capture_flow::cancel(generation);
        return Err(CaptureError::SessionUnavailable.into());
    }

    let cancelled = || !capture_flow::is_current(generation);
    let image = match mode {
        CaptureMode::Display => {
            captures_capture::portal_screenshot(PORTAL_SCREENSHOT_TIMEOUT, cancelled)?
        }
        CaptureMode::Window => captures_recording_xcap::PortalVideoSource::window_screenshot(
            include_cursor,
            &cancelled,
        )
        .map_err(|error| CaptureError::Backend(error.to_string()))?,
        CaptureMode::Region => {
            return Err(
                CaptureError::Backend("Wayland region capture is unavailable.".into()).into(),
            );
        }
    };
    let Some(image) = image else {
        return Ok(None);
    };

    persist_capture_still(root, generation, &image, mode)
}

/// Persist a confirmed Linux still without capturing again. The caller retains
/// its CaptureFlow or PortalCapture; stale or duplicate completions save nothing.
#[cfg(target_os = "linux")]
pub fn persist_capture_still(
    root: &Path,
    generation: u64,
    image: &RgbaImage,
    mode: CaptureMode,
) -> Result<Option<Artifact>, Error> {
    // A lock can race either the portal round trip or selection confirmation.
    if !captures_session::capture_session_available() {
        capture_flow::cancel(generation);
        return Err(CaptureError::SessionUnavailable.into());
    }
    persist_portal_screenshot(root, generation, image, mode, capture_flow::commit)
}

/// Acquire the frozen desktop still that a Wayland region selection draws
/// over, like shipping's portal-backed Region overlay. Nothing is persisted:
/// [`persist_portal_region`] crops and publishes the confirmed selection.
/// `Ok(None)` is portal or local cancellation.
#[cfg(target_os = "linux")]
pub fn acquire_portal_region_still(generation: u64) -> Result<Option<RgbaImage>, Error> {
    if !capture_flow::is_current(generation) {
        return Ok(None);
    }
    if !captures_session::capture_session_available() {
        capture_flow::cancel(generation);
        return Err(CaptureError::SessionUnavailable.into());
    }
    let cancelled = || !capture_flow::is_current(generation);
    Ok(captures_capture::portal_screenshot(
        PORTAL_SCREENSHOT_TIMEOUT,
        cancelled,
    )?)
}

/// Crop a confirmed Wayland selection from its portal still and persist it as
/// a Region capture. `rect` is in the selector's logical units; `scale` maps
/// them to still pixels. An empty crop fails without touching History.
#[cfg(target_os = "linux")]
pub fn persist_portal_region(
    root: &Path,
    generation: u64,
    still: &RgbaImage,
    rect: selection::Rect,
    scale: f64,
) -> Result<Option<Artifact>, Error> {
    // A lock can race the selection. Fail closed before making History durable.
    if !captures_session::capture_session_available() {
        capture_flow::cancel(generation);
        return Err(CaptureError::SessionUnavailable.into());
    }
    persist_portal_region_with(root, generation, still, rect, scale, capture_flow::commit)
}

#[cfg(target_os = "linux")]
fn persist_portal_region_with(
    root: &Path,
    generation: u64,
    still: &RgbaImage,
    rect: selection::Rect,
    scale: f64,
    commit: impl FnOnce(u64) -> bool,
) -> Result<Option<Artifact>, Error> {
    let crop = rect.to_physical(scale, still.width(), still.height());
    if !scale.is_finite() || scale <= 0. || crop.width == 0 || crop.height == 0 {
        return Err(CaptureError::Backend("The selected region is empty.".into()).into());
    }
    let image =
        image::imageops::crop_imm(still, crop.x, crop.y, crop.width, crop.height).to_image();
    persist_portal_screenshot(root, generation, &image, CaptureMode::Region, commit)
}

#[cfg(target_os = "linux")]
fn persist_portal_screenshot(
    root: &Path,
    generation: u64,
    image: &RgbaImage,
    mode: CaptureMode,
    commit: impl FnOnce(u64) -> bool,
) -> Result<Option<Artifact>, Error> {
    if !commit(generation) {
        return Ok(None);
    }
    persist_screenshot(root, image, mode).map(Some)
}

/// Match preview Trash for screenshots and recordings: move the explicit
/// export, then let the host dismiss the preview. Never delete private History
/// or rewrite its metadata. The expected path binds the action to the export
/// the user actually saw.
fn trash_preview(
    root: &Path,
    id: &str,
    expected_path: Option<&Path>,
    move_to_trash: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<Response, Error> {
    let entry = captures_history::load_entry(root, id, Utc::now())
        .ok()
        .flatten()
        .ok_or(Error::Missing)?;
    let path = entry.saved_path.as_deref().map(Path::new);
    if path != expected_path {
        return Err(Error::Trash(
            "the saved export changed; refresh and try again".into(),
        ));
    }
    if let Some(path) = path {
        // The OS API also accepts directories and symlinks. A preview may only
        // trash its exported regular file, never a substituted directory/link.
        if !fs::symlink_metadata(path)?.file_type().is_file()
            || fs::canonicalize(path)?.starts_with(fs::canonicalize(root)?)
        {
            return Err(Error::Trash(
                "the export is not a regular file outside private History".into(),
            ));
        }
        move_to_trash(path).map_err(Error::Trash)?;
    }
    Ok(Response::PreviewTrashed { id: id.into() })
}

fn move_export_to_trash(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        // trash initializes STA COM. A capture worker may already have a
        // different apartment; do not let that kill the shared worker.
        let path = path.to_owned();
        std::thread::spawn(move || trash::delete(path).map_err(|error| error.to_string()))
            .join()
            .map_err(|_| "the Windows Trash worker stopped".to_owned())?
    }
    #[cfg(target_os = "macos")]
    {
        // The default asks Finder through osascript, which needs an Apple
        // Events permission Captures does not request; when macOS refuses it,
        // the deleted preview comes back as "Trash failed". NSFileManager
        // needs no permission.
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        let mut context = trash::TrashContext::default();
        context.set_delete_method(DeleteMethod::NsFileManager);
        context.delete(path).map_err(|error| error.to_string())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    trash::delete(path).map_err(|error| error.to_string())
}

/// Resolve the PNG path to copy or export for a screenshot: the active editor
/// draft's flattened `render.png` when present, otherwise the retained History
/// `capture.png`. Matches `preview_drag::prepare`.
#[must_use]
pub fn screenshot_media_path(root: &Path, id: &str, fallback: &Path) -> PathBuf {
    captures_history::editor_draft::render_path(&root.with_file_name("editor-drafts"), id)
        .unwrap_or_else(|| fallback.to_path_buf())
}

fn save_screenshot(
    root: &Path,
    id: &str,
    directory: &Path,
    format: ScreenshotFormat,
) -> Result<Response, Error> {
    let item = screenshot(root, id)?;
    let edited =
        captures_history::editor_draft::render_path(&root.with_file_name("editor-drafts"), id);
    // Like shipping Save, a second click reuses the exported file unless an
    // active editor draft has newer unsaved edits. If the exported file was
    // removed outside Captures, the retained image recreates it.
    if edited.is_none()
        && let Some(path) = item
            .entry
            .saved_path
            .as_ref()
            .map(PathBuf::from)
            .filter(|p| p.is_file())
    {
        return Ok(Response::Saved {
            artifact: item,
            path,
        });
    }
    let source_path = edited.as_deref().unwrap_or(&item.image_path);
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    if format == ScreenshotFormat::Png {
        copy_file_fast(&mut fs::File::open(source_path)?, temporary.as_file_mut())?;
    } else {
        let decoded = image::open(source_path).map_err(|e| Error::Image(e.to_string()))?;
        let bytes = match format {
            ScreenshotFormat::Jpeg => match decoded {
                // Opaque history PNGs are stored as 24-bit RGB; encode straight
                // to JPEG without expanding to RGBA and re-flattening (~57 MB saved at 4K).
                image::DynamicImage::ImageRgb8(rgb) => captures_image::encode_jpeg(&rgb, 100),
                other => captures_image::encode_jpeg_rgba(&other.into_rgba8(), 100),
            },
            ScreenshotFormat::Webp => captures_image::encode_webp(&decoded.into_rgba8(), None),
            ScreenshotFormat::Png => unreachable!("PNG is copied without re-encoding"),
        }
        .map_err(Error::Image)?;
        temporary.write_all(&bytes)?;
    }
    publish_export(root, item, temporary, directory, format.extension())
}

fn save_recording(root: &Path, id: &str, directory: &Path) -> Result<Response, Error> {
    let entry = captures_history::load_entry(root, id, Utc::now())
        .ok()
        .flatten()
        .filter(|entry| entry.kind.is_recording())
        .ok_or(Error::Missing)?;
    let item = artifact(root, entry)?;
    if let Some(path) = item
        .entry
        .saved_path
        .as_ref()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Ok(Response::Saved {
            artifact: item,
            path,
        });
    }
    let source = item
        .entry
        .recording_media_path(root)
        .filter(|path| path.is_file())
        .ok_or(Error::Missing)?;
    let extension = source
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or(if item.entry.kind == ArtifactKind::Gif {
            "gif"
        } else {
            "mp4"
        });
    fs::create_dir_all(directory)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    copy_file_fast(&mut fs::File::open(&source)?, temporary.as_file_mut())?;
    publish_export(root, item, temporary, directory, extension)
}

/// Copies a file using `File -> File` (`copy_file_range` on Linux) or a
/// 256 KiB transfer buffer on other OSes instead of `std::io::copy`'s 8 KiB
/// fallback loop through `NamedTempFile`.
fn copy_file_fast(source: &mut fs::File, dest: &mut fs::File) -> std::io::Result<u64> {
    #[cfg(target_os = "linux")]
    {
        std::io::copy(source, dest)
    }
    #[cfg(not(target_os = "linux"))]
    {
        let mut buffer = vec![0_u8; 256 * 1024];
        let mut total = 0_u64;
        loop {
            let count = match source.read(&mut buffer) {
                Ok(0) => return Ok(total),
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            dest.write_all(&buffer[..count])?;
            total += count as u64;
        }
    }
}

/// Atomically publish prepared bytes without overwriting another file, then
/// record the export separately from the retained private History artifact.
fn publish_export(
    root: &Path,
    mut item: Artifact,
    temporary: tempfile::NamedTempFile,
    directory: &Path,
    extension: &str,
) -> Result<Response, Error> {
    temporary.as_file().sync_all()?;
    let stem = format!("Captures_{}", Local::now().format("%Y-%m-%d_%H-%M-%S_%3f"));
    let path = (0_u32..)
        .find_map(|suffix| {
            let name = if suffix == 0 {
                format!("{stem}.{extension}")
            } else {
                format!("{stem}-{suffix}.{extension}")
            };
            let path = directory.join(name);
            (!path.exists()).then_some(path)
        })
        .expect("available export filename");
    // No-clobber also protects against another save racing the filename check.
    temporary
        .persist_noclobber(&path)
        .map_err(|error| error.error)?;
    item.entry.saved_path = Some(path.to_string_lossy().into_owned());
    captures_history::update_metadata(root, &item.entry).map_err(|error| {
        Error::SavedWithoutMetadata {
            path: path.to_string_lossy().into_owned(),
            reason: error.to_string(),
        }
    })?;
    Ok(Response::Saved {
        artifact: item,
        path,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screenshot_media_and_save_prefer_active_editor_draft() {
        let profile = tempfile::tempdir().unwrap();
        let history = profile.path().join("history");
        let drafts = profile.path().join("editor-drafts");
        let output = tempfile::tempdir().unwrap();
        let captured = persist_screenshot(
            &history,
            &RgbaImage::from_pixel(4, 4, image::Rgba([20, 40, 60, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let id = &captured.entry.id;
        assert_eq!(
            screenshot_media_path(&history, id, &captured.image_path),
            captured.image_path
        );

        let draft_dir = drafts.join(id);
        fs::create_dir_all(&draft_dir).unwrap();
        fs::write(draft_dir.join("manifest.json"), b"{}").unwrap();
        let edited_image = RgbaImage::from_pixel(4, 4, image::Rgba([220, 30, 40, 255]));
        let edited_png = captures_history::encode_png(&edited_image).unwrap();
        captures_history::editor_draft::save_render(&drafts, id, &edited_png).unwrap();

        let resolved = screenshot_media_path(&history, id, &captured.image_path);
        assert_eq!(resolved, draft_dir.join("render.png"));

        let Response::Saved { path, .. } =
            save_screenshot(&history, id, output.path(), ScreenshotFormat::Png).unwrap()
        else {
            panic!("saved");
        };
        assert_eq!(fs::read(&path).unwrap(), edited_png);
    }

    #[test]
    fn preview_trash_moves_only_the_expected_export_and_preserves_history() {
        let root = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let captured = persist_screenshot(
            root.path(),
            &RgbaImage::from_pixel(7, 3, image::Rgba([19, 81, 173, 255])),
            CaptureMode::Region,
        )
        .unwrap();
        let id = &captured.entry.id;
        let original = fs::read(&captured.image_path).unwrap();
        let preview = fs::read(&captured.preview_path).unwrap();
        let request: Request = serde_json::from_value(serde_json::json!({
            "operation": "trash_preview", "root": root.path(), "id": id, "saved_path": null,
        }))
        .unwrap();
        assert_eq!(
            serde_json::to_value(execute(request).unwrap()).unwrap(),
            serde_json::json!({"kind": "preview_trashed", "id": id})
        );
        assert_eq!(fs::read(&captured.image_path).unwrap(), original);

        let Response::Saved { path, .. } = save_screenshot(
            root.path(),
            id,
            &output.path().join("Café exports"),
            ScreenshotFormat::Png,
        )
        .unwrap() else {
            panic!("saved")
        };
        let metadata_path = captures_history::entry_directory(root.path(), id)
            .unwrap()
            .join(captures_history::HISTORY_METADATA_FILE);
        let metadata = fs::read(&metadata_path).unwrap();
        for expected in [None, Some(output.path())] {
            assert!(matches!(
                trash_preview(root.path(), id, expected, |_| panic!("stale export moved")),
                Err(Error::Trash(_))
            ));
        }
        let error = trash_preview(root.path(), id, Some(&path), |actual| {
            assert_eq!(actual, path);
            Err("fixture denied".into())
        })
        .unwrap_err();
        assert!(matches!(error, Error::Trash(message) if message == "fixture denied"));
        assert_eq!(fs::read(&path).unwrap(), original);
        assert_eq!(fs::read(&metadata_path).unwrap(), metadata);

        let recycled = output.path().join("recycled.png");
        let response = trash_preview(root.path(), id, Some(&path), |actual| {
            assert_eq!(actual, path);
            fs::rename(actual, &recycled).map_err(|error| error.to_string())
        })
        .unwrap();
        assert!(matches!(response, Response::PreviewTrashed { id: actual } if actual == *id));
        assert!(!path.exists());
        assert_eq!(fs::read(&recycled).unwrap(), original);
        assert_eq!(fs::read(&captured.image_path).unwrap(), original);
        assert_eq!(fs::read(&captured.preview_path).unwrap(), preview);
        assert_eq!(fs::read(&metadata_path).unwrap(), metadata);
        assert!(
            trash_preview(root.path(), id, Some(&path), |_| panic!(
                "missing file moved"
            ))
            .is_err()
        );
        assert!(matches!(
            trash_preview(root.path(), "unknown", None, |_| panic!(
                "unknown capture moved"
            )),
            Err(Error::Missing)
        ));
    }

    #[test]
    fn preview_trash_refuses_private_files_directories_and_symlinks() {
        let root = tempfile::tempdir().unwrap();
        let output = tempfile::tempdir().unwrap();
        let captured =
            persist_screenshot(root.path(), &RgbaImage::new(3, 7), CaptureMode::Window).unwrap();
        let rejected = vec![captured.image_path.clone(), output.path().to_owned()];
        #[cfg(unix)]
        let rejected = {
            let mut rejected = rejected;
            let link = output.path().join("export-link.png");
            std::os::unix::fs::symlink(&captured.image_path, &link).unwrap();
            rejected.push(link);
            rejected
        };
        for path in rejected {
            let mut entry = captured.entry.clone();
            entry.saved_path = Some(path.to_string_lossy().into_owned());
            captures_history::update_metadata(root.path(), &entry).unwrap();
            assert!(matches!(
                trash_preview(root.path(), &entry.id, Some(&path), |_| panic!(
                    "unsafe path moved"
                )),
                Err(Error::Trash(_))
            ));
            assert!(path.exists());
            assert!(captured.image_path.exists());
            assert!(captured.preview_path.exists());
        }
    }

    #[test]
    fn stale_capture_is_rejected_before_permission_or_disk_access() {
        let root = tempfile::tempdir().unwrap();
        assert!(matches!(
            execute(Request::CaptureDisplay {
                root: root.path().join("must-not-be-created"),
                display_id: "not-a-real-display".into(),
                generation: 0,
                include_cursor: true,
            }),
            Err(Error::Cancelled)
        ));
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn recording_save_copies_original_media_and_preserves_private_history() {
        for (kind, extension, mime) in [
            (ArtifactKind::Video, "mp4", "video/mp4"),
            (ArtifactKind::Video, "webm", "video/webm"),
            (ArtifactKind::Gif, "gif", "image/gif"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let output = tempfile::tempdir().unwrap();
            let screenshot =
                persist_screenshot(root.path(), &RgbaImage::new(7, 3), CaptureMode::Window)
                    .unwrap();
            let poster = fs::read(&screenshot.preview_path).unwrap();
            let mut entry = screenshot.entry.clone();
            entry.id = uuid::Uuid::new_v4().to_string();
            entry.kind = kind;
            entry.mime_type = Some(mime.into());
            entry.duration_ms = Some(1234);
            entry.target = Some(
                serde_json::from_value(
                    serde_json::json!({"type":"display", "display_id":"fixture"}),
                )
                .unwrap(),
            );
            let source = root.path().join(format!("source.{extension}"));
            let media = b"original media bytes, not the PNG poster\x00\x18\xff";
            fs::write(&source, media).unwrap();
            let private =
                captures_history::save_recording(root.path(), &entry, &poster, &source).unwrap();

            // Wrong-kind requests and blocked destinations must not publish or
            // mark a recording saved. They must leave the private media intact.
            let unused = output.path().join("unused");
            assert!(save_recording(root.path(), &screenshot.entry.id, &unused).is_err());
            assert!(!unused.exists());
            let blocked = output.path().join("blocked");
            fs::write(&blocked, b"keep").unwrap();
            assert!(save_recording(root.path(), &entry.id, &blocked).is_err());
            assert!(
                captures_history::load(root.path(), Utc::now())
                    .unwrap()
                    .iter()
                    .find(|item| item.id == entry.id)
                    .unwrap()
                    .saved_path
                    .is_none()
            );

            let request = serde_json::from_value(serde_json::json!({
                "operation":"save_recording", "root":root.path(), "id":entry.id, "directory":output.path(),
            })).unwrap();
            let Response::Saved { artifact, path } = execute(request).unwrap() else {
                panic!("saved response")
            };
            assert_eq!(path.extension().unwrap(), extension);
            assert_eq!(fs::read(&path).unwrap(), media);
            assert_eq!(fs::read(&private).unwrap(), media);
            assert_eq!(
                artifact.image_path, artifact.preview_path,
                "recordings must keep rendering their poster"
            );
            assert_eq!(fs::read(&artifact.image_path).unwrap(), poster);
            assert_eq!(artifact.entry.duration_ms, Some(1234));
            assert_eq!(artifact.entry.saved_path.as_deref(), path.to_str());
            let Response::Saved { path: reused, .. } =
                save_recording(root.path(), &entry.id, &unused).unwrap()
            else {
                panic!("saved response")
            };
            assert_eq!(reused, path);
            assert!(
                !unused.exists(),
                "repeat Save does not create another export directory"
            );

            // Delete on the saved recording's preview moves only its export,
            // as for a screenshot; a later Save recreates it.
            let recycled = output.path().join("recycled");
            let response = trash_preview(root.path(), &entry.id, Some(&path), |actual| {
                assert_eq!(actual, path);
                fs::rename(actual, &recycled).map_err(|error| error.to_string())
            })
            .unwrap();
            assert!(matches!(response, Response::PreviewTrashed { id } if id == entry.id));
            assert_eq!(fs::read(&recycled).unwrap(), media);
            assert_eq!(fs::read(&private).unwrap(), media);
            let Response::Saved {
                path: recreated, ..
            } = save_recording(root.path(), &entry.id, output.path()).unwrap()
            else {
                panic!("saved response")
            };
            assert_eq!(fs::read(&recreated).unwrap(), media);
            assert_eq!(fs::read(blocked).unwrap(), b"keep");
            execute(Request::ClearHistory {
                root: root.path().into(),
            })
            .unwrap();
            assert!(!private.exists());
            assert_eq!(
                fs::read(recreated).unwrap(),
                media,
                "export survives deleting history"
            );
        }
    }

    #[test]
    fn save_uses_requested_format_keeps_lossless_history_and_reuses_existing_export() {
        for (format, signature, extension) in [
            (ScreenshotFormat::Png, image::ImageFormat::Png, "png"),
            (ScreenshotFormat::Jpeg, image::ImageFormat::Jpeg, "jpg"),
            (ScreenshotFormat::Webp, image::ImageFormat::WebP, "webp"),
        ] {
            let root = tempfile::tempdir().unwrap();
            let output = tempfile::tempdir().unwrap();
            let pixels = RgbaImage::from_fn(48, 24, |x, _| {
                if x < 24 {
                    image::Rgba([255, 0, 0, 128])
                } else {
                    image::Rgba([0, 255, 0, 255])
                }
            });
            let artifact = persist_screenshot(root.path(), &pixels, CaptureMode::Display).unwrap();
            let Response::Saved { path, .. } =
                save_screenshot(root.path(), &artifact.entry.id, output.path(), format).unwrap()
            else {
                panic!("saved response")
            };
            assert_eq!(path.extension().unwrap(), extension);
            assert_eq!(
                image::guess_format(&fs::read(&path).unwrap()).unwrap(),
                signature
            );
            let decoded = image::open(&path).unwrap().into_rgba8();
            if format == ScreenshotFormat::Jpeg {
                // Independently computed alpha-over-white, away from the color boundary.
                for (x, expected) in [(8, [255, 127, 127, 255]), (40, [0, 255, 0, 255])] {
                    for (actual, expected) in decoded.get_pixel(x, 12).0.into_iter().zip(expected) {
                        assert!(actual.abs_diff(expected) <= 2, "{actual} != {expected}");
                    }
                }
            } else {
                assert_eq!(decoded, pixels);
            }
            assert_eq!(
                image::open(&artifact.image_path).unwrap().into_rgba8(),
                pixels
            );
            let other_directory = output.path().join("should-not-be-created");
            let Response::Saved { path: second, .. } = save_screenshot(
                root.path(),
                &artifact.entry.id,
                &other_directory,
                ScreenshotFormat::Png,
            )
            .unwrap() else {
                panic!("second save")
            };
            assert_eq!(path, second);
            assert!(!other_directory.exists());
            fs::remove_file(&path).unwrap();
            let Response::Saved {
                path: recreated, ..
            } = save_screenshot(root.path(), &artifact.entry.id, output.path(), format).unwrap()
            else {
                panic!("recreated save")
            };
            assert!(recreated.is_file());
        }
    }

    #[test]
    fn capture_save_reopen_delete_keeps_export_and_pixels() {
        let data = tempfile::tempdir().unwrap();
        let exports = tempfile::tempdir().unwrap();
        let image = RgbaImage::from_fn(7, 3, |x, y| {
            image::Rgba([x as u8 * 23, y as u8 * 91, 42, 255])
        });
        let item = persist_screenshot(data.path(), &image, CaptureMode::Display).unwrap();
        assert_eq!(list(data.path()).unwrap()[0].entry.width, 7);
        let Response::Saved { path, .. } = save_screenshot(
            data.path(),
            &item.entry.id,
            exports.path(),
            ScreenshotFormat::Png,
        )
        .unwrap() else {
            panic!("save result")
        };
        assert_eq!(image::open(&path).unwrap().to_rgba8(), image);
        assert_eq!(
            list(data.path()).unwrap()[0].entry.saved_path.as_deref(),
            path.to_str()
        );
        execute(Request::Delete {
            root: data.path().into(),
            id: item.entry.id,
        })
        .unwrap();
        assert!(list(data.path()).unwrap().is_empty());
        assert!(path.is_file());
    }

    #[test]
    fn failed_export_preserves_unsaved_history_for_retry() {
        let data = tempfile::tempdir().unwrap();
        let item =
            persist_screenshot(data.path(), &RgbaImage::new(3, 5), CaptureMode::Display).unwrap();
        let obstruction = data.path().join("not-a-directory");
        fs::write(&obstruction, b"keep").unwrap();
        assert!(
            save_screenshot(
                data.path(),
                &item.entry.id,
                &obstruction,
                ScreenshotFormat::Png
            )
            .is_err()
        );
        assert!(list(data.path()).unwrap()[0].entry.saved_path.is_none());
        assert!(item.image_path.is_file());
        assert_eq!(fs::read(obstruction).unwrap(), b"keep");
    }

    #[test]
    fn clear_history_removes_all_kinds_but_keeps_exports_recovery_and_other_roots() {
        let data = tempfile::tempdir().unwrap();
        let exports = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let pixels = RgbaImage::from_fn(7, 3, |x, y| {
            image::Rgba([x as u8 * 23, y as u8 * 91, 42, 255])
        });
        let first = persist_screenshot(data.path(), &pixels, CaptureMode::Window).unwrap();
        let second = persist_screenshot(data.path(), &pixels, CaptureMode::Region).unwrap();
        let untouched = persist_screenshot(other.path(), &pixels, CaptureMode::Display).unwrap();
        let Response::Saved { path, .. } = save_screenshot(
            data.path(),
            &first.entry.id,
            exports.path(),
            ScreenshotFormat::Png,
        )
        .unwrap() else {
            panic!("saved response")
        };
        // Both referenced exports and history-owned recording copies are visible.
        // Clearing history removes only the copies inside this history root.
        let media = exports.path().join("keep.mp4");
        fs::write(&media, b"recording fixture").unwrap();
        let mut recording = first.entry.clone();
        recording.id = uuid::Uuid::new_v4().to_string();
        recording.kind = ArtifactKind::Video;
        recording.saved_path = Some(media.to_string_lossy().into());
        recording.mime_type = Some("video/mp4".into());
        recording.duration_ms = Some(1000);
        recording.target = Some(
            serde_json::from_value(serde_json::json!({
                "type": "display", "display_id": "fixture",
            }))
            .unwrap(),
        );
        captures_history::save_recording_reference(data.path(), &recording, b"preview").unwrap();
        let gif_source = exports.path().join("keep.gif");
        fs::write(&gif_source, b"GIF fixture").unwrap();
        let mut gif = recording.clone();
        gif.id = uuid::Uuid::new_v4().to_string();
        gif.kind = ArtifactKind::Gif;
        gif.mime_type = Some("image/gif".into());
        gif.saved_path = Some(gif_source.to_string_lossy().into());
        let gif_copy =
            captures_history::save_recording(data.path(), &gif, b"poster", &gif_source).unwrap();
        assert_eq!(
            captures_history::load(data.path(), Utc::now())
                .unwrap()
                .len(),
            4
        );
        // A non-history file in the root is not permission to recursively remove it.
        fs::write(data.path().join("keep.txt"), b"keep").unwrap();
        let recovery = data.path().join(".recovery");
        fs::create_dir(&recovery).unwrap();
        fs::write(recovery.join("segment.mp4"), b"unfinished take").unwrap();
        let request = serde_json::from_value(serde_json::json!({
            "operation": "clear_history", "root": data.path(),
        }))
        .unwrap();
        let Response::History { artifacts } = execute(request).unwrap() else {
            panic!("refreshed history response")
        };
        assert!(artifacts.is_empty());
        assert!(!first.image_path.parent().unwrap().exists());
        assert!(!second.image_path.parent().unwrap().exists());
        assert_eq!(image::open(&path).unwrap().into_rgba8(), pixels);
        assert!(untouched.image_path.is_file());
        let remaining = captures_history::load(data.path(), Utc::now()).unwrap();
        assert!(remaining.is_empty());
        assert!(!data.path().join(&recording.id).exists());
        assert!(!gif_copy.exists());
        assert_eq!(fs::read(media).unwrap(), b"recording fixture");
        assert_eq!(fs::read(gif_source).unwrap(), b"GIF fixture");
        assert_eq!(
            fs::read(recovery.join("segment.mp4")).unwrap(),
            b"unfinished take"
        );
        assert_eq!(fs::read(data.path().join("keep.txt")).unwrap(), b"keep");
        assert!(
            execute(Request::ClearHistory {
                root: data.path().into()
            })
            .is_ok()
        );
    }

    #[test]
    fn clear_history_accepts_missing_roots_but_does_not_report_io_failure_as_success() {
        let data = tempfile::tempdir().unwrap();
        let missing = data.path().join("missing");
        assert!(
            execute(Request::ClearHistory {
                root: missing.clone()
            })
            .is_ok()
        );
        assert!(!missing.exists());
        fs::write(&missing, b"not a history directory").unwrap();
        assert!(
            execute(Request::ClearHistory {
                root: missing.clone()
            })
            .is_err()
        );
        assert_eq!(fs::read(missing).unwrap(), b"not a history directory");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_region_crops_scaled_selection_from_the_still() {
        // Each pixel encodes its own coordinates, so a shifted, transposed or
        // unscaled crop cannot match.
        let still = RgbaImage::from_fn(8, 6, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        let rect = selection::Rect {
            x: 1.,
            y: 0.5,
            width: 1.5,
            height: 2.,
        };
        let root = tempfile::tempdir().unwrap();
        assert!(
            persist_portal_region_with(root.path(), 3, &still, rect, 2., |generation| generation
                == 4)
            .unwrap()
            .is_none(),
            "a stale selection must not persist"
        );
        assert_eq!(root.path().read_dir().unwrap().count(), 0);
        let artifact = persist_portal_region_with(root.path(), 4, &still, rect, 2., |_| true)
            .unwrap()
            .unwrap();
        assert_eq!(artifact.entry.mode, Some(CaptureMode::Region));
        let saved = image::open(&artifact.image_path).unwrap().to_rgba8();
        assert_eq!(saved.dimensions(), (3, 4));
        assert_eq!(saved.get_pixel(0, 0).0, [2, 1, 7, 255]);
        assert_eq!(saved.get_pixel(2, 3).0, [4, 4, 7, 255]);

        let empty = selection::Rect {
            x: 7.9,
            y: 1.,
            width: 4.,
            height: 1.,
        };
        assert!(persist_portal_region_with(root.path(), 4, &still, empty, 2., |_| true).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn portal_persistence_commits_before_exactly_one_unnamed_artifact() {
        use std::sync::atomic::{AtomicBool, Ordering};

        let pixels = vec![
            1, 2, 3, 255, 250, 17, 99, 255, 0, 127, 255, 255, 19, 211, 7, 255, 88, 44, 222, 255, 5,
            6, 7, 255,
        ];
        let image = RgbaImage::from_raw(3, 2, pixels.clone()).unwrap();
        for mode in [CaptureMode::Display, CaptureMode::Window] {
            let root = tempfile::tempdir().unwrap();
            let pending = AtomicBool::new(true);
            let commit = |generation| generation == 44 && pending.swap(false, Ordering::AcqRel);

            assert!(
                persist_portal_screenshot(root.path(), 45, &image, mode, commit)
                    .unwrap()
                    .is_none()
            );
            assert_eq!(root.path().read_dir().unwrap().count(), 0);
            let artifact = persist_portal_screenshot(root.path(), 44, &image, mode, commit)
                .unwrap()
                .unwrap();
            assert_eq!(artifact.entry.mode, Some(mode));
            assert_eq!(artifact.entry.target, None);
            let saved = image::open(&artifact.image_path).unwrap().to_rgba8();
            assert_eq!(saved.dimensions(), (3, 2));
            assert_eq!(saved.as_raw(), &pixels);
            assert_eq!(
                captures_history::load(root.path(), Utc::now())
                    .unwrap()
                    .len(),
                1
            );

            assert!(
                persist_portal_screenshot(root.path(), 44, &image, mode, commit)
                    .unwrap()
                    .is_none(),
                "a duplicate or stale completion must not persist"
            );
            assert_eq!(
                captures_history::load(root.path(), Utc::now())
                    .unwrap()
                    .len(),
                1
            );
        }
    }
}
