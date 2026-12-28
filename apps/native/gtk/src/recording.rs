//! The recording editor (`?view=recording-editor`): one History video or GIF
//! opened through the shared `RecordingEditorSession` on a worker thread.
//! The preview shows the session's retained frame as one texture, replaced
//! only when the accepted revision changes or playback delivers a frame; the
//! timeline's filmstrip is one sprite texture decoded once. Trim handles,
//! the playhead and the shade outside the trim are small nodes over it.
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use captures_app::recording_editor::{
    RecordingEditorOpenRequest, RecordingEditorRequestV2, RecordingEditorSession,
    RecordingSaveRequest, RecordingTimelineThumbnails, ReplacedRecording, SavedRecording,
};
use captures_app::recording_editor_ui::{self as ui, SaveDefaults};
use captures_app::recording_timeline::{
    TIMELINE_BUTTON_ZOOM_FACTOR, TIMELINE_WHEEL_ZOOM_FACTOR, TimelineTrimDrag, TimelineTrimEdge,
    TimelineViewport, format_precise_time, frame_step_ms, timeline_ticks,
};
use captures_media::{
    CancelToken, CropDragHandle, CropRect, EditSpec, ExportEstimate, ExportSpec, MediaMetadata,
    MediaToolchain,
};
use captures_settings::{RecordingSettings, VideoFormat};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk};
use image::RgbaImage;

use crate::editor::compare::Compare;
use crate::switch::TokenSwitch;
use crate::tokens::{self, LiveTokens, Tokens};
use crate::wake::{Outbox, Wake};
use crate::widgets::{Icon, MaxWidth, SnapshotArea, WidthWatch, icon_button};

mod output;
use output::{Change, Estimate, Output, Source};

pub struct Options {
    pub history_root: PathBuf,
    pub artifact_id: String,
    pub output_directory: PathBuf,
    /// Recording preferences: the preferred format and GIF defaults.
    pub preferences: RecordingSettings,
}

/// The accepted session state the UI renders.
struct Presented {
    frame: Arc<RgbaImage>,
    revision: u64,
    position_ms: u64,
    edit: EditSpec,
    save_export: ExportSpec,
    duration_ms: u64,
    source_fps: Option<u16>,
    mime_type: String,
    dropped_frames: u64,
    source: MediaMetadata,
    has_system_audio: bool,
    has_microphone_audio: bool,
}

impl Presented {
    fn of(session: &RecordingEditorSession) -> Self {
        let snapshot = session.snapshot_v2();
        Self {
            frame: session.frame(),
            revision: snapshot.editor.revision,
            position_ms: snapshot.editor.position_ms,
            edit: snapshot.editor.edit.clone(),
            save_export: snapshot.save_export.clone(),
            duration_ms: snapshot.editor.source.duration_ms.unwrap_or(1).max(1),
            source_fps: snapshot.source_frames_per_second,
            mime_type: snapshot.editor.source.mime_type.clone(),
            dropped_frames: snapshot.editor.dropped_frames,
            source: snapshot.editor.source.clone(),
            has_system_audio: snapshot.editor.has_system_audio,
            has_microphone_audio: snapshot.editor.has_microphone_audio,
        }
    }

    fn trim_end(&self) -> u64 {
        self.edit.trim_end_ms.unwrap_or(self.duration_ms)
    }

    fn trim_end_opt(&self) -> Option<u64> {
        self.edit.trim_end_ms
    }

    fn source(&self) -> Source {
        Source {
            width: self.source.width,
            height: self.source.height,
            kind: self.source.kind,
            format: Source::format_of(&self.mime_type),
            has_system_audio: self.has_system_audio,
            has_microphone_audio: self.has_microphone_audio,
            size_bytes: self.source.size_bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyOwner {
    Field,
    Button,
}

enum Job {
    Apply(RecordingEditorRequestV2),
    Play(u64, u64, f64, CancelToken),
    Save(RecordingSaveRequest, CancelToken),
    Replace(PathBuf, CancelToken),
    Thumbnails,
    ThumbnailsRange(u64, u64, u64, CancelToken),
    /// The uncropped source frame under the crop box, for this revision.
    SourceFrame(u64),
    /// Shipping's background Est. size, for this request generation.
    Estimate(u64, CancelToken),
    /// The before/after comparison at the accepted position.
    Compare(u64, CancelToken),
}

type SavedOutcome = Result<(PathBuf, Option<Box<Presented>>, Option<String>), String>;

enum Outcome {
    Opened(Box<Presented>, Option<PathBuf>, SaveDefaults),
    Presented(Result<Box<Presented>, String>),
    Thumbnails(RecordingTimelineThumbnails),
    ZoomThumbnails(u64, RecordingTimelineThumbnails),
    PlaybackEnded(u64, Result<(), String>),
    Progress(String, u16),
    Saved(SavedOutcome),
    SourceFrame(u64, Arc<RgbaImage>),
    Estimate(u64, Result<ExportEstimate, String>),
    /// Generation, then the accepted revision and the before/after frames.
    Compare(u64, Result<(u64, Arc<RgbaImage>, Arc<RgbaImage>), String>),
}

struct RecycledPixels {
    pixels: Option<Arc<RgbaImage>>,
    recycler: captures_media::PlaybackBufferRecycler,
}

impl AsRef<[u8]> for RecycledPixels {
    fn as_ref(&self) -> &[u8] {
        self.pixels.as_ref().map_or(&[], |image| image.as_raw())
    }
}

impl Drop for RecycledPixels {
    fn drop(&mut self) {
        if let Some(pixels) = self.pixels.take()
            && let Ok(image) = Arc::try_unwrap(pixels)
        {
            self.recycler.recycle(image.into_raw());
        }
    }
}

/// The newest playback frame (generation, position, recycled pixels); the UI
/// takes it at 60 Hz and older frames return their backing buffer to the pool.
type LatestFrame = Arc<Mutex<Option<(u64, u64, RecycledPixels)>>>;

pub(crate) fn toolchain() -> MediaToolchain {
    let (ffmpeg, ffprobe) = media_tools();
    MediaToolchain::new(ffmpeg, ffprobe)
}

/// `CAPTURES_FFMPEG`/`CAPTURES_FFPROBE`, else the packaged sidecars beside
/// the executable (AppImage and `.deb`), else the checkout's Tauri sidecars,
/// else the system's `ffmpeg` and `ffprobe` on PATH.
pub fn media_tools() -> (PathBuf, PathBuf) {
    let target = format!("{}-unknown-linux-gnu", std::env::consts::ARCH);
    let sidecars = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bundle/binaries");
    let executable = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_owned));
    let tool = |name: &str, variable: &str| {
        std::env::var_os(variable)
            .map(PathBuf::from)
            .or_else(|| {
                let path = executable.as_ref()?.join(name);
                path.is_file().then_some(path)
            })
            .or_else(|| {
                let path = sidecars.join(format!("{name}-{target}"));
                path.is_file().then_some(path)
            })
            .unwrap_or_else(|| PathBuf::from(name))
    };
    (
        tool("ffmpeg", "CAPTURES_FFMPEG"),
        tool("ffprobe", "CAPTURES_FFPROBE"),
    )
}

/// Decoded video frames are opaque; GIF frames may be transparent.
fn opaque_frames(mime_type: &str) -> bool {
    !mime_type.contains("gif")
}

/// Opaque frames are declared premultiplied (the same bytes when alpha is
/// 255), so GSK uploads them as they are instead of converting a straight
/// alpha copy of every frame on the UI thread.
fn frame_format(opaque: bool) -> gdk::MemoryFormat {
    if opaque {
        gdk::MemoryFormat::R8g8b8a8Premultiplied
    } else {
        gdk::MemoryFormat::R8g8b8a8
    }
}

/// A texture over a playback frame without copying it: playback hands every
/// frame over in a fresh, never-mutated `Arc`, and copying 8 MB (1080p) per
/// frame on the main thread showed up at 60 FPS.
fn shared_texture_of(pixels: Arc<RgbaImage>, opaque: bool) -> gdk::Texture {
    struct Shared(Arc<RgbaImage>);
    impl AsRef<[u8]> for Shared {
        fn as_ref(&self) -> &[u8] {
            self.0.as_raw()
        }
    }
    let (width, height) = pixels.dimensions();
    gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        frame_format(opaque),
        &glib::Bytes::from_owned(Shared(pixels)),
        width as usize * 4,
    )
    .upcast()
}

fn recycled_texture_of(pixels: RecycledPixels, opaque: bool) -> gdk::Texture {
    let (width, height) = pixels
        .pixels
        .as_ref()
        .expect("recycled pixels present")
        .dimensions();
    gdk::MemoryTexture::new(
        width as i32,
        height as i32,
        frame_format(opaque),
        &glib::Bytes::from_owned(pixels),
        width as usize * 4,
    )
    .upcast()
}

fn worker(
    options: &Options,
    jobs: mpsc::Receiver<Job>,
    out: Outbox<Outcome>,
    latest: LatestFrame,
    looping: Arc<AtomicBool>,
) {
    let (root, id, directory) = (
        options.history_root.clone(),
        options.artifact_id.clone(),
        options.output_directory.clone(),
    );
    std::thread::Builder::new()
        .name("captures-recording-editor".into())
        .spawn(move || {
            let mut session = match RecordingEditorSession::open(
                RecordingEditorOpenRequest {
                    history_root: root,
                    artifact_id: id,
                },
                toolchain(),
            ) {
                Ok(session) => {
                    let _ = out.send(Outcome::Opened(
                        Box::new(Presented::of(&session)),
                        session.original_save_path().map(Path::to_owned),
                        session.save_defaults(&directory),
                    ));
                    session
                }
                Err(error) => {
                    let _ = out.send(Outcome::Presented(Err(error)));
                    return;
                }
            };
            let progress = |progress: captures_media::ExportProgress| {
                let _ = out.send(Outcome::Progress(
                    progress
                        .message
                        .clone()
                        .unwrap_or_else(|| ui::export_stage_label(progress.stage).to_owned()),
                    progress.completed_per_mille,
                ));
            };
            let mut pending_job: Option<Job> = None;
            loop {
                let mut job = match pending_job.take() {
                    Some(job) => job,
                    None => match jobs.recv() {
                        Ok(job) => job,
                        Err(_) => break,
                    },
                };
                if matches!(job, Job::Apply(RecordingEditorRequestV2::Seek { .. })) {
                    while let Ok(next) = jobs.try_recv() {
                        if matches!(next, Job::Apply(RecordingEditorRequestV2::Seek { .. })) {
                            job = next;
                        } else {
                            pending_job = Some(next);
                            break;
                        }
                    }
                } else if matches!(job, Job::SourceFrame(_)) {
                    while let Ok(next) = jobs.try_recv() {
                        if matches!(next, Job::SourceFrame(_)) {
                            job = next;
                        } else {
                            pending_job = Some(next);
                            break;
                        }
                    }
                } else if matches!(job, Job::ThumbnailsRange(..)) {
                    while let Ok(next) = jobs.try_recv() {
                        if matches!(next, Job::ThumbnailsRange(..)) {
                            job = next;
                        } else {
                            pending_job = Some(next);
                            break;
                        }
                    }
                }
                let outcome = match job {
                    Job::Apply(request) => Outcome::Presented(
                        session
                            .execute_v2(request)
                            .map(|()| Box::new(Presented::of(&session))),
                    ),
                    Job::Thumbnails => match session.timeline_thumbnails(&CancelToken::default()) {
                        Ok(thumbnails) => Outcome::Thumbnails(thumbnails),
                        Err(_) => continue,
                    },
                    Job::ThumbnailsRange(generation, start_ms, span_ms, cancel) => {
                        match session.timeline_thumbnails_range(start_ms, span_ms, &cancel) {
                            Ok(thumbnails) if !cancel.is_cancelled() => {
                                Outcome::ZoomThumbnails(generation, thumbnails)
                            }
                            _ => continue,
                        }
                    }
                    Job::SourceFrame(revision) => {
                        match session.source_frame(&CancelToken::default()) {
                            Ok(frame) => Outcome::SourceFrame(revision, frame),
                            Err(_) => continue,
                        }
                    }
                    Job::Compare(generation, cancel) => Outcome::Compare(
                        generation,
                        session.export_comparison(&cancel).map(|comparison| {
                            (
                                comparison.revision,
                                comparison.before_frame(),
                                comparison.after_frame(),
                            )
                        }),
                    ),
                    Job::Estimate(generation, cancel) => {
                        Outcome::Estimate(generation, session.estimate_save_export(&cancel))
                    }
                    Job::Play(generation, position, playback_rate, cancel) => {
                        let result = (|| {
                            let mut playback = session.looping_playback_at_rate(
                                position,
                                true,
                                looping.clone(),
                                playback_rate,
                                &cancel,
                            )?;
                            let recycler = playback.recycler();
                            while let Some(frame) = playback.next_frame()? {
                                if cancel.is_cancelled() {
                                    break;
                                }
                                let position_ms = frame.position_ms;
                                *latest.lock().expect("frame") = Some((
                                    generation,
                                    position_ms,
                                    RecycledPixels {
                                        pixels: Some(frame.into_pixels()),
                                        recycler: recycler.clone(),
                                    },
                                ));
                                out.wake();
                            }
                            Ok(())
                        })();
                        Outcome::PlaybackEnded(
                            generation,
                            if cancel.is_cancelled() {
                                Ok(())
                            } else {
                                result
                            },
                        )
                    }
                    Job::Save(request, cancel) => {
                        Outcome::Saved(session.save_new(request, &cancel, progress).map(|saved| {
                            match saved {
                                SavedRecording::Saved { path, .. } => (path, None, None),
                                SavedRecording::SavedWithoutHistory { path, warning } => {
                                    (path, None, Some(warning))
                                }
                            }
                        }))
                    }
                    Job::Replace(destination, cancel) => Outcome::Saved(
                        session
                            .replace_original_at(&destination, &cancel, progress)
                            .map(|ReplacedRecording::Replaced { path, .. }| {
                                (path, Some(Box::new(Presented::of(&session))), None)
                            })
                            .map_err(|error| error.message),
                    ),
                };
                if out.send(outcome).is_err() {
                    break;
                }
            }
        })
        .expect("recording editor worker");
}

pub struct RecordingEditor {
    pub window: gtk::ApplicationWindow,
    _state: Rc<State>,
}

struct State {
    tokens: LiveTokens,
    jobs: mpsc::Sender<Job>,
    latest: LatestFrame,
    looping: Arc<AtomicBool>,
    presented: RefCell<Option<Presented>>,
    frame: RefCell<Option<gdk::Texture>>,
    filmstrip: RefCell<Option<gdk::Texture>>,
    /// Zoomed filmstrip range (`start_ms`, `span_ms`, texture) decoded after pan/zoom settles.
    zoom_filmstrip: RefCell<Option<(u64, u64, gdk::Texture)>>,
    zoom_thumb_generation: Cell<u64>,
    zoom_thumb_cancel: RefCell<Option<CancelToken>>,
    zoom_thumb_timer: RefCell<Option<glib::SourceId>>,
    /// Visible window on the timeline (`1×` full clip by default).
    timeline_viewport: Cell<TimelineViewport>,
    /// Pointer horizontal position inside the timeline track for cursor-anchored wheel zoom.
    track_hover_x: Cell<Option<f64>>,
    /// Active drag on the zoomed overview pan scrollbar (`start_x`, `start_ms`).
    pan_drag: Cell<Option<(f64, f64)>>,
    /// Viewport captured at pinch-zoom gesture begin.
    pinch_viewport: Cell<Option<TimelineViewport>>,
    /// Preview-only playback speed (`0.05..=2.0`, default `1.0`).
    playback_rate: Cell<f64>,
    /// A pointer holds the speed slider; playback restarts on release.
    speed_dragging: Cell<bool>,
    /// The rate changed during that drag while playing.
    speed_restart_pending: Cell<bool>,
    /// Staged trim and playhead (source-relative ms) while the session is
    /// behind; applied after `LIVE_APPLY_DELAY_MS` of quiet.
    trim: Cell<(f64, f64)>,
    playhead: Cell<u64>,
    /// The newest seek not yet reflected by the worker.
    sought: Cell<Option<u64>>,
    /// The trim of the newest apply not yet reflected by the worker.
    applying: Cell<Option<(u64, Option<u64>)>>,
    drag: Cell<Option<(TimelineTrimEdge, TimelineTrimDrag)>>,
    pending_apply: RefCell<Option<glib::SourceId>>,
    playing: RefCell<Option<CancelToken>>,
    play_generation: Cell<u64>,
    /// Preview scale of the frame's pixels; `None` is Fit.
    zoom: Cell<Option<f64>>,
    /// How far zoomed media is scrolled from its top-left, in points.
    preview_scroll: Cell<(f32, f32)>,
    /// The pointer over the preview, the anchor for Ctrl+scroll zoom.
    preview_pointer: Cell<Option<(f64, f64)>>,
    /// The preview scale a pinch started from.
    preview_pinch: Cell<Option<f64>>,
    original: RefCell<Option<PathBuf>>,
    /// The default save name, before Save as new adds `-edited`.
    source_stem: RefCell<String>,
    directory: RefCell<PathBuf>,
    busy: Cell<bool>,
    /// An export is running; playback waits for it.
    saving: Cell<bool>,
    preferences: RecordingSettings,
    output: Rc<Output>,
    /// The uncropped source frame (and its revision) under the crop box.
    source_frame: RefCell<Option<(u64, gdk::Texture)>>,
    /// Where the preview last drew its frame, in widget points.
    image_bounds: Cell<(f32, f32, f32, f32)>,
    crop_drag: Cell<Option<(CropDragHandle, CropRect)>>,
    /// The crop handles' adjustments are being set from the crop box.
    crop_syncing: Cell<bool>,
    estimate: Cell<Estimate>,
    /// Supersedes the running estimate and names the next one.
    estimate_generation: Cell<u64>,
    estimate_cancel: RefCell<Option<CancelToken>>,
    estimate_timer: RefCell<Option<glib::SourceId>>,
    /// The running export's token, for Cancel.
    export_cancel: RefCell<Option<CancelToken>>,
    /// The last saved file and the settings it was saved with: Save stays
    /// off until something changes (`alreadySaved`).
    saved: RefCell<Option<(PathBuf, String)>>,
    /// Shipping's `CompressionPreview` (`is-embed is-cover`) over the preview.
    compare: Rc<Compare>,
    /// The comparison's Before frame, drawn under the After side.
    compare_before: RefCell<Option<gdk::Texture>>,
    /// The accepted revision the shown comparison was encoded for.
    compare_revision: Cell<Option<u64>>,
    compare_pending: Cell<bool>,
    compare_failed: Cell<bool>,
    compare_generation: Cell<u64>,
    compare_cancel: RefCell<Option<CancelToken>>,
    compare_timer: RefCell<Option<glib::SourceId>>,
    /// The quality mode last shown; a new mode brings a hidden comparison back.
    last_mode: Cell<Option<ui::QualityMode>>,
    /// Clears a success toast after shipping's 4 s.
    toast_timer: RefCell<Option<glib::SourceId>>,
    #[allow(deprecated)] // `GtkFileDialog` needs GTK 4.10.
    chooser: RefCell<Option<gtk::FileChooserNative>>,
    w: Widgets,
}

struct Widgets {
    title: gtk::Label,
    warning: gtk::Label,
    preview: SnapshotArea,
    viewport: gtk::Overlay,
    /// Focusable sliders over the drawn crop handles (macOS
    /// `RecordingCropHandle`): each moves its edge in source pixels.
    crop_handles: [(CropDragHandle, gtk::Scale); 8],
    play: gtk::Button,
    play_icon: Icon,
    speed: gtk::Scale,
    speed_row: gtk::Box,
    speed_value: gtk::Label,
    loop_button: gtk::Button,
    fit: gtk::Button,
    actual: gtk::Button,
    range: gtk::Label,
    playhead_label: gtk::Label,
    ruler: SnapshotArea,
    track: SnapshotArea,
    track_overlay: gtk::Overlay,
    handles: [gtk::Scale; 2],
    pan_bar: SnapshotArea,
    step_back: gtk::Button,
    step_forward: gtk::Button,
    zoom_out: gtk::Button,
    zoom_reset: gtk::Button,
    zoom_in: gtk::Button,
    folder: gtk::Label,
    change_folder: gtk::Button,
    filename: gtk::Entry,
    save_as_new: TokenSwitch,
    save: gtk::Button,
    cancel: gtk::Button,
    show_in_folder: gtk::Button,
    /// Copies the saved file itself, beside Show in Folder.
    copy_file: gtk::Button,
    progress: gtk::ProgressBar,
    status: gtk::Label,
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label.set_xalign(0.);
    label
}

fn segment(text: &str) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.add_css_class("recording-segment");
    button
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

/// `.timeline-trim-handle`: twice the 4 px track inset, 3 px past each edge.
const HANDLE_WIDTH: i32 = 8;
const HANDLE_OVERHANG: i32 = 3;
/// The focus target over each drawn 11 pt crop handle.
const CROP_HANDLE_SIZE: i32 = 12;
/// The playback speed slider's track width.
const SPEED_SLIDER_WIDTH: i32 = 120;

fn playback_speed_tooltip(rate: f64) -> String {
    let mut tooltip = String::from("Preview playback speed ([ / ]) · preview only");
    if rate + 1e-6 < captures_media::MIN_AUDIO_PLAYBACK_RATE {
        tooltip.push_str(" · ");
        tooltip.push_str(ui::PLAYBACK_SPEED_MUTED_NOTE);
    }
    tooltip
}

pub fn build(app: &gtk::Application, tokens: Rc<Tokens>, options: Options) -> RecordingEditor {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title(captures_app::app_windows::RECORDING_EDITOR_TITLE)
        .default_width(1100)
        .default_height(820)
        .build();
    window.add_css_class("captures");
    window.set_size_request(760, 560);

    let (jobs, inbox) = mpsc::channel();
    let (results, outcomes) = mpsc::channel();
    let latest = LatestFrame::default();
    let looping = Arc::<AtomicBool>::default();
    let state_cell: Rc<RefCell<std::rc::Weak<State>>> = Rc::default();
    // Worker results and playback frames wake the UI thread; nothing polls
    // while the editor idles.
    let wake = {
        let state_cell = state_cell.clone();
        Wake::new(move || {
            let Some(state) = state_cell.borrow().upgrade() else {
                return;
            };
            while let Ok(outcome) = outcomes.try_recv() {
                state.receive(outcome);
            }
            state.present_playback_frame();
        })
    };
    worker(
        &options,
        inbox,
        Outbox::new(results, wake.clone()),
        latest.clone(),
        looping.clone(),
    );

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("recording-editor");
    let scroller = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    let body = gtk::Box::new(gtk::Orientation::Vertical, 0);
    body.add_css_class("recording-editor-body");
    let title = label(ui::TITLE_RECORDING, "recording-editor-title");
    title.set_accessible_role(gtk::AccessibleRole::Heading);
    body.append(&title);
    let warning = label("", "recording-editor-warning");
    warning.set_wrap(true);
    warning.set_visible(false);
    body.append(&warning);

    // `.recording-editor-preview`: toolbar over the sunken viewport.
    let card = gtk::Box::new(gtk::Orientation::Vertical, 0);
    card.add_css_class("recording-card");
    let toolbar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    toolbar.add_css_class("recording-preview-toolbar");
    let heading = label("Preview", "recording-preview-heading");
    heading.set_hexpand(true);
    toolbar.append(&heading);
    // A percent slider (the layer quick bar's restyled `.range-slider`) with
    // a fixed-width readout after it.
    let speed_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    speed_row.add_css_class("recording-speed");
    speed_row.set_valign(gtk::Align::Center);
    let speed = gtk::Scale::new(
        gtk::Orientation::Horizontal,
        Some(&gtk::Adjustment::new(
            f64::from(ui::PLAYBACK_SPEED_DEFAULT_PERCENT),
            f64::from(ui::PLAYBACK_SPEED_MIN_PERCENT),
            f64::from(ui::PLAYBACK_SPEED_MAX_PERCENT),
            f64::from(ui::PLAYBACK_SPEED_STEP_PERCENT),
            25.,
            0.,
        )),
    );
    speed.add_css_class("range-slider");
    speed.set_draw_value(false);
    speed.set_digits(0);
    speed.set_round_digits(0);
    speed.set_valign(gtk::Align::Center);
    speed.set_size_request(SPEED_SLIDER_WIDTH, -1);
    let speed_text = ui::format_playback_speed(1.);
    speed.update_property(&[
        gtk::accessible::Property::Label("Playback speed"),
        gtk::accessible::Property::ValueText(&speed_text),
    ]);
    speed.connect_value_changed({
        let state_cell = state_cell.clone();
        move |scale| {
            if let Some(state) = state_cell.borrow().upgrade() {
                state.set_playback_rate(ui::playback_speed_rate(scale.value()));
            }
        }
    });
    // A pointer drag changes the rate live but restarts playback once, on
    // release. Capture phase sees the release before the range's gestures.
    let speed_events = gtk::EventControllerLegacy::new();
    speed_events.set_propagation_phase(gtk::PropagationPhase::Capture);
    speed_events.connect_event({
        let state_cell = state_cell.clone();
        move |_, event| {
            if let Some(state) = state_cell.borrow().upgrade() {
                match event.event_type() {
                    gdk::EventType::ButtonPress | gdk::EventType::TouchBegin => {
                        state.speed_dragging.set(true);
                    }
                    gdk::EventType::ButtonRelease
                    | gdk::EventType::TouchEnd
                    | gdk::EventType::TouchCancel
                    | gdk::EventType::GrabBroken => state.finish_speed_drag(),
                    _ => {}
                }
            }
            glib::Propagation::Proceed
        }
    });
    speed.add_controller(speed_events);
    speed_row.append(&speed);
    let speed_value = label(&speed_text, "recording-speed-value");
    speed_value.set_xalign(1.);
    speed_value.set_width_chars(4);
    speed_row.append(&speed_value);
    speed_row.set_tooltip_text(Some(&playback_speed_tooltip(1.)));
    toolbar.append(&speed_row);
    let (loop_button, _, _) = icon_button("loop", "Loop preview", &["recording-loop"]);
    toolbar.append(&loop_button);
    let zoom = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    zoom.add_css_class("recording-segments");
    zoom.set_valign(gtk::Align::Center);
    // Shipping's segments share the width of the wider label.
    zoom.set_homogeneous(true);
    let fit = segment("Fit");
    let actual = segment("100%");
    zoom.append(&fit);
    zoom.append(&actual);
    toolbar.append(&zoom);
    card.append(&toolbar);
    let viewport = gtk::Overlay::new();
    viewport.add_css_class("recording-preview-viewport");
    let preview = SnapshotArea::new(|_, _, _| {});
    // `fit_preview` sizes it from the window (shipping's `52vh` Fit).
    preview.set_size_request(-1, 380);
    preview.set_hexpand(true);
    preview.set_accessible_role(gtk::AccessibleRole::Img);
    preview.update_property(&[gtk::accessible::Property::Label("Recording preview")]);
    let preview_watch = WidthWatch::new(&preview, {
        let state_cell = state_cell.clone();
        move |_| {
            let state_cell = state_cell.clone();
            // Size requests may not change during allocation.
            glib::idle_add_local_once(move || {
                if let Some(state) = state_cell.borrow().upgrade() {
                    state.fit_preview();
                }
            });
        }
    });
    viewport.set_child(Some(&preview_watch));
    let play = gtk::Button::new();
    play.add_css_class("recording-play");
    let play_icon = Icon::new("resume", 22).with_stroke(2.);
    play.set_child(Some(&play_icon));
    // Bottom-left of the visible media (`get-child-position`), clear of
    // what the user inspects; the viewport corner until a frame is drawn.
    play.set_halign(gtk::Align::Start);
    play.set_valign(gtk::Align::End);
    play.set_tooltip_text(Some("Play (Space)"));
    play.update_property(&[
        gtk::accessible::Property::Label("Play preview"),
        gtk::accessible::Property::KeyShortcuts("Space"),
    ]);
    let compare = {
        let state_cell = state_cell.clone();
        Compare::new(move || {
            if let Some(state) = state_cell.borrow().upgrade() {
                state.w.preview.queue_draw();
                state.w.viewport.queue_allocate();
            }
        })
    };
    for widget in [
        compare.before.upcast_ref::<gtk::Widget>(),
        compare.after.upcast_ref(),
        compare.range.upcast_ref(),
        compare.hide.upcast_ref(),
        compare.handle.upcast_ref(),
    ] {
        widget.set_visible(false);
        viewport.add_overlay(widget);
    }
    let crop_handles = {
        use CropDragHandle::*;
        [
            (NorthWest, "north-west"),
            (North, "north"),
            (NorthEast, "north-east"),
            (East, "east"),
            (SouthEast, "south-east"),
            (South, "south"),
            (SouthWest, "south-west"),
            (West, "west"),
        ]
        .map(|(kind, name)| {
            // As the trim handles: a restyled GtkRange for AT-SPI Value. The
            // preview draws the handle and keeps the pointer drag.
            let orientation = if crop_handle_vertical(kind) {
                gtk::Orientation::Vertical
            } else {
                gtk::Orientation::Horizontal
            };
            let handle = gtk::Scale::new(
                orientation,
                Some(&gtk::Adjustment::new(0., 0., 1., 1., 10., 0.)),
            );
            handle.add_css_class("recording-crop-handle");
            handle.set_draw_value(false);
            handle.set_size_request(CROP_HANDLE_SIZE, CROP_HANDLE_SIZE);
            handle.set_focusable(true);
            handle.set_can_target(false);
            handle.set_visible(false);
            handle.update_property(&[gtk::accessible::Property::Label(&format!(
                "Recording crop {name} handle"
            ))]);
            viewport.add_overlay(&handle);
            (kind, handle)
        })
    };
    // Over the comparison, as shipping's `z-index: 2`.
    viewport.add_overlay(&play);
    card.append(&viewport);
    body.append(&card);

    // `.timeline`: summary row over the filmstrip track.
    let timeline = gtk::Box::new(gtk::Orientation::Vertical, 0);
    timeline.add_css_class("recording-card");
    timeline.add_css_class("recording-timeline");
    let summary = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    summary.add_css_class("timeline-summary");
    let range = label("", "timeline-range");
    range.set_hexpand(true);
    summary.append(&range);
    let playhead_label = label("0:00.000", "timeline-playhead-time");
    playhead_label.set_xalign(1.);
    playhead_label.set_width_chars(9);
    playhead_label.update_property(&[gtk::accessible::Property::Label("Playhead position")]);
    summary.append(&playhead_label);
    timeline.append(&summary);
    let ruler = SnapshotArea::new(|_, _, _| {});
    ruler.add_css_class("timeline-ruler");
    ruler.set_size_request(-1, ui::TIMELINE_RULER_HEIGHT as i32);
    ruler.set_hexpand(true);
    ruler.set_cursor_from_name(Some("col-resize"));
    timeline.append(&ruler);
    let track_overlay = gtk::Overlay::new();
    let track = SnapshotArea::new(|_, _, _| {});
    track.add_css_class("timeline-track");
    track.set_size_request(-1, ui::TIMELINE_TRACK_HEIGHT as i32);
    track.set_hexpand(true);
    track.set_cursor_from_name(Some("col-resize"));
    track.set_margin_top(HANDLE_OVERHANG);
    track.set_margin_bottom(HANDLE_OVERHANG);
    track.update_property(&[gtk::accessible::Property::Label("Timeline")]);
    track_overlay.set_child(Some(&track));
    let handles = ["Trim start", "Trim end"].map(|name| {
        // A restyled GtkRange: real slider semantics (AT-SPI Value on every
        // GTK 4 release) drawn as `.timeline-trim-handle`'s accent bar.
        let handle = gtk::Scale::new(
            gtk::Orientation::Horizontal,
            Some(&gtk::Adjustment::new(0., 0., 1., 100., 1_000., 0.)),
        );
        handle.add_css_class("timeline-handle");
        handle.set_draw_value(false);
        handle.set_halign(gtk::Align::Start);
        handle.set_size_request(
            HANDLE_WIDTH,
            ui::TIMELINE_TRACK_HEIGHT as i32 + 2 * HANDLE_OVERHANG,
        );
        handle.set_focusable(true);
        handle.set_can_target(false);
        let (key, tooltip) = if name == "Trim start" {
            ("I", "Trim start · I sets it at the playhead")
        } else {
            ("O", "Trim end · O sets it at the playhead")
        };
        handle.set_tooltip_text(Some(tooltip));
        handle.update_property(&[
            gtk::accessible::Property::Label(name),
            gtk::accessible::Property::KeyShortcuts(key),
        ]);
        track_overlay.add_overlay(&handle);
        handle
    });
    timeline.append(&track_overlay);
    let pan_bar = SnapshotArea::new(|_, _, _| {});
    pan_bar.add_css_class("timeline-pan-bar");
    pan_bar.set_size_request(-1, ui::TIMELINE_PAN_BAR_HEIGHT as i32);
    pan_bar.set_hexpand(true);
    pan_bar.set_visible(false);
    pan_bar.set_tooltip_text(Some(
        "Drag to pan zoomed timeline · Double-click to reset zoom",
    ));
    timeline.append(&pan_bar);
    // Compact frame-stepping & zoom controls directly below the timeline track.
    let tools = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    tools.add_css_class("timeline-tools");
    let step_group = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    step_group.add_css_class("timeline-tool-group");
    let step_back = gtk::Button::new();
    step_back.add_css_class("timeline-tool-button");
    step_back.set_child(Some(&Icon::new("step-back", 14).with_stroke(1.8)));
    step_back.set_tooltip_text(Some("Previous frame (, or ←)"));
    step_back.update_property(&[
        gtk::accessible::Property::Label("Previous frame"),
        gtk::accessible::Property::KeyShortcuts(","),
    ]);
    let step_forward = gtk::Button::new();
    step_forward.add_css_class("timeline-tool-button");
    step_forward.set_child(Some(&Icon::new("step-forward", 14).with_stroke(1.8)));
    step_forward.set_tooltip_text(Some("Next frame (. or →)"));
    step_forward.update_property(&[
        gtk::accessible::Property::Label("Next frame"),
        gtk::accessible::Property::KeyShortcuts("."),
    ]);
    step_group.append(&step_back);
    step_group.append(&step_forward);
    tools.append(&step_group);
    let tools_spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    tools_spacer.set_hexpand(true);
    tools.append(&tools_spacer);
    let zoom_group = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    zoom_group.add_css_class("timeline-tool-group");
    let zoom_out = gtk::Button::new();
    zoom_out.add_css_class("timeline-tool-button");
    zoom_out.set_child(Some(&Icon::new("minus", 13).with_stroke(1.9)));
    zoom_out.set_tooltip_text(Some("Zoom out timeline (−)"));
    zoom_out.set_sensitive(false);
    zoom_out.update_property(&[
        gtk::accessible::Property::Label("Zoom out timeline"),
        gtk::accessible::Property::KeyShortcuts("-"),
    ]);
    let zoom_reset = gtk::Button::with_label("1×");
    zoom_reset.add_css_class("timeline-zoom-level");
    zoom_reset.set_tooltip_text(Some("Reset timeline zoom (0) · Ctrl+Scroll to zoom"));
    zoom_reset.set_sensitive(false);
    zoom_reset.update_property(&[
        gtk::accessible::Property::Label("Reset timeline zoom"),
        gtk::accessible::Property::KeyShortcuts("0"),
    ]);
    let zoom_in = gtk::Button::new();
    zoom_in.add_css_class("timeline-tool-button");
    zoom_in.set_child(Some(&Icon::new("plus", 13).with_stroke(1.9)));
    zoom_in.set_tooltip_text(Some("Zoom in timeline (+)"));
    zoom_in.update_property(&[
        gtk::accessible::Property::Label("Zoom in timeline"),
        gtk::accessible::Property::KeyShortcuts("+"),
    ]);
    zoom_group.append(&zoom_out);
    zoom_group.append(&zoom_reset);
    zoom_group.append(&zoom_in);
    tools.append(&zoom_group);
    timeline.append(&tools);
    body.append(&timeline);
    scroller.set_child(Some(&body));
    root.append(&scroller);

    // The save footer (`.recording-save-bar`).
    // `.recording-save-footer` centers its filename, switch and action columns.
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    bar.add_css_class("recording-save-bar");
    // `grid-template-columns: minmax(280px, 420px) max-content
    // minmax(340px, auto)`; `relayout` stacks it at 820 px and below.
    let columns = gtk::Grid::new();
    columns.set_column_spacing(16);
    columns.set_halign(gtk::Align::Center);
    columns.set_hexpand(true);
    bar.append(&columns);
    let file = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let file_heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    file_heading.append(&label("Filename", "editor-field-label"));
    let folder = label("", "editor-folder");
    folder.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
    // `.recording-destination`: flex 1, packed to the end.
    folder.set_hexpand(true);
    folder.set_xalign(1.);
    folder.set_max_width_chars(36);
    file_heading.append(&folder);
    // Shipping `aria-label="Change save location"` over "Change…"; the text
    // is presentational because GTK 4.14 names a button after its label.
    let change_folder = gtk::Button::new();
    let change_text = gtk::Label::new(Some("Change…"));
    change_text.set_accessible_role(gtk::AccessibleRole::Presentation);
    change_folder.set_child(Some(&change_text));
    change_folder.add_css_class("editor-folder-change");
    change_folder.update_property(&[gtk::accessible::Property::Label("Change save location")]);
    file_heading.append(&change_folder);
    file.append(&file_heading);
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    row.add_css_class("editor-filename");
    let filename = gtk::Entry::new();
    filename.add_css_class("editor-filename-entry");
    // The column (`minmax(280px, 420px)`) sizes the field, not its text.
    filename.set_width_chars(1);
    filename.set_max_width_chars(80);
    filename.set_hexpand(true);
    filename.update_property(&[gtk::accessible::Property::Label("Saved filename")]);
    let output = Output::new({
        let state_cell = state_cell.clone();
        move |change| {
            if let Some(state) = state_cell.borrow().upgrade() {
                state.output_changed(change);
            }
        }
    });
    body.append(&output.root);
    row.append(&filename);
    row.append(&output.format.root);
    file.append(&row);
    file.set_size_request(280, -1);
    let file_column = MaxWidth::new(&file, 420);
    columns.attach(&file_column, 0, 0, 1, 1);
    // `.recording-make-copy`: a 32 px row level with the filename field.
    let as_new = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    as_new.set_valign(gtk::Align::End);
    as_new.set_size_request(-1, 32);
    let save_as_new = TokenSwitch::new(tokens.clone(), false);
    save_as_new.set_valign(gtk::Align::Center);
    save_as_new.update_property(&[gtk::accessible::Property::Label("Save as new file")]);
    as_new.append(&save_as_new);
    let as_new_label = label("Save as new file", "editor-switch-label");
    as_new_label.set_valign(gtk::Align::Center);
    as_new.append(&as_new_label);
    columns.attach(&as_new, 1, 0, 1, 1);
    // `.recording-save-action-area`: the one-line toast over the actions.
    let area = gtk::Box::new(gtk::Orientation::Vertical, 3);
    area.set_size_request(340, -1);
    area.set_valign(gtk::Align::End);
    let status = label("", "recording-save-toast");
    status.set_xalign(1.);
    status.set_ellipsize(gtk::pango::EllipsizeMode::End);
    status.set_size_request(-1, 16);
    status.set_accessible_role(gtk::AccessibleRole::Status);
    area.append(&status);
    let actions = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    actions.set_halign(gtk::Align::End);
    actions.add_css_class("recording-save-actions");
    let cancel = gtk::Button::with_label("Cancel");
    cancel.add_css_class("ui-btn");
    cancel.add_css_class("recording-save-cancel");
    cancel.set_size_request(76, -1);
    actions.append(&cancel);
    let (show_in_folder, _, _) = icon_button(
        "folder",
        "Show in Folder",
        &["ui-btn", "recording-show-in-folder"],
    );
    show_in_folder.set_size_request(140, -1);
    actions.append(&show_in_folder);
    let (copy_file, _, _) = icon_button("copy", "Copy", &["ui-btn", "recording-copy-file"]);
    copy_file.set_tooltip_text(Some("Copy file to clipboard"));
    copy_file.set_size_request(88, -1);
    actions.append(&copy_file);
    let (save, _, _) = icon_button("save", "Save", &["ui-btn", "primary", "editor-save"]);
    save.set_tooltip_text(Some("Save (Ctrl+S)"));
    save.update_property(&[gtk::accessible::Property::KeyShortcuts("Control+S")]);
    save.set_size_request(100, -1);
    save.set_sensitive(false);
    actions.append(&save);
    area.append(&actions);
    columns.attach(&area, 2, 0, 1, 1);
    // `.recording-export-progress`: a 3 px strip along the footer's top.
    let footer = gtk::Overlay::new();
    footer.set_child(Some(&bar));
    let progress = gtk::ProgressBar::new();
    progress.add_css_class("recording-export-progress");
    progress.set_valign(gtk::Align::Start);
    progress.set_visible(false);
    progress.set_can_target(false);
    footer.add_overlay(&progress);
    root.append(&footer);
    let relayout = {
        let compact_now: Cell<Option<bool>> = Cell::default();
        let (columns, file_column, file, area) = (
            columns.clone(),
            file_column.clone(),
            file.clone(),
            area.clone(),
        );
        let output_root = output.clone();
        move |width: i32| {
            // `@media (max-width: 820px)`.
            let compact = width <= 820;
            if compact_now.replace(Some(compact)) == Some(compact) {
                return;
            }
            output_root.set_compact(compact);
            columns.remove(&area);
            if compact {
                // `minmax(0, 1fr) max-content`, the actions on their own row.
                columns.set_halign(gtk::Align::Fill);
                columns.set_column_spacing(20);
                columns.set_row_spacing(6);
                file.set_size_request(0, -1);
                file_column.set_max(MaxWidth::UNBOUNDED);
                file_column.set_hexpand(true);
                columns.attach(&area, 0, 1, 2, 1);
            } else {
                columns.set_halign(gtk::Align::Center);
                columns.set_column_spacing(16);
                columns.set_row_spacing(0);
                file.set_size_request(280, -1);
                file_column.set_max(420);
                file_column.set_hexpand(false);
                columns.attach(&area, 2, 0, 1, 1);
            }
        }
    };
    let relayout: Rc<dyn Fn(i32)> = Rc::new(relayout);
    let watch = WidthWatch::new(&root, {
        let relayout = relayout.clone();
        move |width| {
            let relayout = relayout.clone();
            glib::idle_add_local_once(move || relayout(width));
        }
    });
    window.set_child(Some(&watch));
    window.connect_realize(|w| crate::capture_bar::point_at_buttons(w.upcast_ref()));
    // Decide from the requested size before the first layout too, and refit
    // the preview whenever the window height (`vh`) changes.
    window.connect_realize({
        let relayout = relayout.clone();
        move |window| relayout(window.default_width())
    });
    window.connect_default_width_notify(move |window| relayout(window.default_width()));
    window.connect_default_height_notify({
        let state_cell = state_cell.clone();
        move |_| {
            if let Some(state) = state_cell.borrow().upgrade() {
                state.fit_preview();
            }
        }
    });

    let state = Rc::new(State {
        tokens: LiveTokens::new(tokens),
        jobs,
        latest,
        looping,
        presented: RefCell::default(),
        frame: RefCell::default(),
        filmstrip: RefCell::default(),
        zoom_filmstrip: RefCell::default(),
        zoom_thumb_generation: Cell::default(),
        zoom_thumb_cancel: RefCell::default(),
        zoom_thumb_timer: RefCell::default(),
        timeline_viewport: Cell::new(TimelineViewport::full(1.)),
        track_hover_x: Cell::default(),
        pan_drag: Cell::default(),
        pinch_viewport: Cell::default(),
        playback_rate: Cell::new(1.0),
        speed_dragging: Cell::default(),
        speed_restart_pending: Cell::default(),
        trim: Cell::new((0., 1.)),
        playhead: Cell::new(0),
        sought: Cell::default(),
        applying: Cell::default(),
        drag: Cell::new(None),
        pending_apply: RefCell::default(),
        playing: RefCell::default(),
        play_generation: Cell::default(),
        zoom: Cell::default(),
        preview_scroll: Cell::default(),
        preview_pointer: Cell::default(),
        preview_pinch: Cell::default(),
        original: RefCell::default(),
        source_stem: RefCell::default(),
        directory: RefCell::new(options.output_directory),
        busy: Cell::new(true),
        saving: Cell::default(),
        preferences: options.preferences,
        output,
        source_frame: RefCell::default(),
        image_bounds: Cell::default(),
        crop_drag: Cell::default(),
        crop_syncing: Cell::default(),
        estimate: Cell::default(),
        estimate_generation: Cell::default(),
        estimate_cancel: RefCell::default(),
        estimate_timer: RefCell::default(),
        chooser: RefCell::default(),
        compare,
        compare_before: RefCell::default(),
        compare_revision: Cell::default(),
        compare_pending: Cell::default(),
        compare_failed: Cell::default(),
        compare_generation: Cell::default(),
        compare_cancel: RefCell::default(),
        compare_timer: RefCell::default(),
        last_mode: Cell::default(),
        export_cancel: RefCell::default(),
        saved: RefCell::default(),
        toast_timer: RefCell::default(),
        w: Widgets {
            title,
            warning,
            preview,
            viewport,
            crop_handles,
            play,
            play_icon,
            speed,
            speed_row,
            speed_value,
            loop_button,
            fit,
            actual,
            range,
            playhead_label,
            ruler,
            track,
            track_overlay,
            handles,
            pan_bar,
            step_back,
            step_forward,
            zoom_out,
            zoom_reset,
            zoom_in,
            folder,
            change_folder,
            filename,
            save_as_new,
            save,
            cancel,
            show_in_folder,
            copy_file,
            progress,
            status,
        },
    });
    *state_cell.borrow_mut() = Rc::downgrade(&state);
    state.connect(&window);
    state.set_zoom(None);
    // Start on Play, not the filename entry, so nothing looks edited.
    GtkWindowExt::set_focus(&window, Some(&state.w.play));

    window.connect_destroy(move |_| wake.remove());

    // Pause looping playback and release transient compare/crop GPU textures
    // while minimized (matching Windows and macOS).
    let weak = Rc::downgrade(&state);
    window.connect_realize(move |window| {
        if let Some(surface) = window.surface()
            && let Ok(toplevel) = surface.downcast::<gdk::Toplevel>()
        {
            let weak = weak.clone();
            let was_minimized = Cell::new(false);
            toplevel.connect_state_notify(move |toplevel| {
                let minimized = toplevel.state().contains(gdk::ToplevelState::MINIMIZED);
                if minimized == was_minimized.replace(minimized) {
                    return;
                }
                let Some(state) = weak.upgrade() else { return };
                if minimized {
                    state.stop_playback();
                    state.compare.texture.borrow_mut().take();
                    state.compare_before.borrow_mut().take();
                    state.compare_revision.set(None);
                    state.source_frame.borrow_mut().take();
                } else {
                    if state.output.crop_shown().is_some()
                        && state.source_frame.borrow().is_none()
                        && let Some(revision) =
                            state.presented.borrow().as_ref().map(|p| p.revision)
                    {
                        let _ = state.jobs.send(Job::SourceFrame(revision));
                    }
                    if state.compare_visible() {
                        state.schedule_compare();
                    }
                    state.w.preview.queue_draw();
                }
            });
        }
    });
    let weak = Rc::downgrade(&state);
    window.connect_close_request(move |_| {
        if let Some(state) = weak.upgrade() {
            if let Some(cancel) = state.playing.borrow_mut().take() {
                cancel.cancel();
            }
            if let Some(cancel) = state.estimate_cancel.borrow_mut().take() {
                cancel.cancel();
            }
            if let Some(cancel) = state.compare_cancel.borrow_mut().take() {
                cancel.cancel();
            }
            if let Some(cancel) = state.export_cancel.borrow_mut().take() {
                cancel.cancel();
            }
            if let Some(cancel) = state.zoom_thumb_cancel.borrow_mut().take() {
                cancel.cancel();
            }
            if let Some(id) = state.zoom_thumb_timer.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = state.pending_apply.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = state.estimate_timer.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = state.compare_timer.borrow_mut().take() {
                id.remove();
            }
            if let Some(id) = state.toast_timer.borrow_mut().take() {
                id.remove();
            }
        }
        glib::Propagation::Proceed
    });
    RecordingEditor {
        window,
        _state: state,
    }
}

impl RecordingEditor {
    pub fn present(&self) {
        self.window.present();
    }

    /// Preferences changed the appearance or accent: draw with `tokens` from
    /// now on (the CSS provider restyles the rest).
    pub fn set_tokens(&self, tokens: Rc<Tokens>) {
        self._state.w.save_as_new.set_tokens(tokens.clone());
        self._state.tokens.set(tokens);
        tokens::redraw_tree(self.window.upcast_ref());
    }

    /// `--exercise`: move the trim start in or out by a second and re-apply.
    pub fn nudge_trim(&self, inward: bool) {
        let state = &self._state;
        let (start, end) = state.trim.get();
        let start = if inward {
            (start + 1_000.).min(end - 100.)
        } else {
            0.
        };
        state.trim.set((start.max(0.), end));
        state.trim_changed();
        state.schedule_apply();
    }
}

impl State {
    fn connect(self: &Rc<Self>, window: &gtk::ApplicationWindow) {
        let w = &self.w;
        let weak = Rc::downgrade(self);
        w.preview.set_draw(move |snapshot, width, height| {
            if let Some(state) = weak.upgrade() {
                state.draw_preview(snapshot, width, height);
            }
        });
        let weak = Rc::downgrade(self);
        w.track.set_draw(move |snapshot, width, height| {
            if let Some(state) = weak.upgrade() {
                state.draw_track(snapshot, width, height);
            }
        });
        let weak = Rc::downgrade(self);
        w.ruler.set_draw(move |snapshot, width, height| {
            if let Some(state) = weak.upgrade() {
                state.draw_ruler(snapshot, width, height);
            }
        });
        let weak = Rc::downgrade(self);
        w.pan_bar.set_draw(move |snapshot, width, height| {
            if let Some(state) = weak.upgrade() {
                state.draw_pan_bar(snapshot, width, height);
            }
        });
        let weak = Rc::downgrade(self);
        w.step_back.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.step_frames(-1);
            }
        });
        let weak = Rc::downgrade(self);
        w.step_forward.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.step_frames(1);
            }
        });
        let weak = Rc::downgrade(self);
        w.zoom_in.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.zoom_timeline_around_playhead(TIMELINE_BUTTON_ZOOM_FACTOR);
            }
        });
        let weak = Rc::downgrade(self);
        w.zoom_out.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.zoom_timeline_around_playhead(1. / TIMELINE_BUTTON_ZOOM_FACTOR);
            }
        });
        let weak = Rc::downgrade(self);
        w.zoom_reset.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.reset_timeline_zoom();
            }
        });
        let weak = Rc::downgrade(self);
        w.play.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.toggle_play();
            }
        });
        let weak = Rc::downgrade(self);
        w.loop_button.connect_clicked(move |button| {
            if let Some(state) = weak.upgrade() {
                let on = !state.looping.load(std::sync::atomic::Ordering::Relaxed);
                state
                    .looping
                    .store(on, std::sync::atomic::Ordering::Relaxed);
                set_class(button, "active", on);
                button.update_state(&[gtk::accessible::State::Pressed(if on {
                    gtk::AccessibleTristate::True
                } else {
                    gtk::AccessibleTristate::False
                })]);
            }
        });
        for (button, zoom) in [(&w.fit, None), (&w.actual, Some(1.))] {
            let weak = Rc::downgrade(self);
            button.connect_clicked(move |_| {
                if let Some(state) = weak.upgrade() {
                    state.set_zoom(zoom);
                }
            });
        }
        let weak = Rc::downgrade(self);
        w.save.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.save();
            }
        });
        let weak = Rc::downgrade(self);
        w.cancel.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade()
                && let Some(cancel) = state.export_cancel.borrow().as_ref()
            {
                cancel.cancel();
            }
        });
        let weak = Rc::downgrade(self);
        w.show_in_folder.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade()
                && let Some((path, _)) = state.saved.borrow().as_ref()
            {
                crate::history::reveal(path);
            }
        });
        let weak = Rc::downgrade(self);
        w.copy_file.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade()
                && let Some((path, _)) = state.saved.borrow().as_ref()
            {
                match crate::history::copy_file(path) {
                    Ok(()) => state.toast("Copied the file"),
                    Err(error) => state.notify(&format!("Couldn’t copy the file: {error}"), true),
                }
            }
        });
        let weak = Rc::downgrade(self);
        w.change_folder.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.choose_folder();
            }
        });
        let weak = Rc::downgrade(self);
        w.filename.connect_changed(move |_| {
            if let Some(state) = weak.upgrade() {
                state.update_footer();
            }
        });
        let weak = Rc::downgrade(self);
        // `setMakeCopy`: a copy beside the original gets the `-edited` name,
        // and turning it off restores the source name if it was untouched.
        w.save_as_new.connect_toggled(move |on| {
            let Some(state) = weak.upgrade() else { return };
            let source = state.source_stem.borrow().clone();
            let edited = ui::edited_file_stem(&source);
            let current = state.w.filename.text();
            if on && current == source {
                state.w.filename.set_text(&edited);
            } else if !on && current == edited {
                state.w.filename.set_text(&source);
            }
            state.update_footer();
        });

        // The comparison sits over the drawn image; its handle drags the split.
        let weak = Rc::downgrade(self);
        w.viewport.connect_get_child_position(move |_, child| {
            let state = weak.upgrade()?;
            if let Some((kind, _)) = state.w.crop_handles.iter().find(|(_, h)| h == child) {
                let (_, hx, hy) = state
                    .crop_points()?
                    .into_iter()
                    .find(|(handle, _, _)| handle == kind)?;
                let half = f64::from(CROP_HANDLE_SIZE) / 2.;
                return Some(gdk::Rectangle::new(
                    (hx - half).round() as i32,
                    (hy - half).round() as i32,
                    CROP_HANDLE_SIZE,
                    CROP_HANDLE_SIZE,
                ));
            }
            let (x, y, width, height) = state.image_bounds.get();
            if child == state.w.play.upcast_ref::<gtk::Widget>() {
                // Bottom-left of the visible media, out of the way of what
                // the user scrubs to inspect.
                let preview = &state.w.preview;
                let (pw, ph) = (preview.width() as f32, preview.height() as f32);
                let (left, right) = (x.max(0.), (x + width).min(pw));
                let (top, bottom) = (y.max(0.), (y + height).min(ph));
                if right <= left || bottom <= top {
                    return None;
                }
                let tokens = state.tokens.get();
                let inset = tokens.number("s-4");
                // Above the comparison's Before label and range strip.
                let lift = if state.compare.handle.is_visible() {
                    tokens.number("s-5") + 40.
                } else {
                    inset
                };
                let (_, natural) = child.preferred_size();
                let (w, h) = (natural.width(), natural.height());
                return Some(gdk::Rectangle::new(
                    (left + inset) as i32,
                    (bottom - lift) as i32 - h,
                    w,
                    h,
                ));
            }
            if !state.compare.owns(child) {
                return None;
            }
            state
                .compare
                .position(child, &graphene::Rect::new(x, y, width, height))
        });
        let split_drag = gtk::GestureDrag::new();
        split_drag.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        split_drag.connect_drag_begin(move |gesture, x, y| {
            let Some(state) = weak.upgrade() else { return };
            let handle = &state.compare.handle;
            let inside = handle.is_visible()
                && handle.is_sensitive()
                && handle
                    .compute_bounds(&state.w.viewport)
                    .is_some_and(|b| b.contains_point(&graphene::Point::new(x as f32, y as f32)));
            gesture.set_state(if inside {
                gtk::EventSequenceState::Claimed
            } else {
                gtk::EventSequenceState::Denied
            });
        });
        let weak = Rc::downgrade(self);
        split_drag.connect_drag_update(move |gesture, dx, _| {
            let Some(state) = weak.upgrade() else { return };
            let Some((x, _)) = gesture.start_point() else {
                return;
            };
            let (left, _, width, _) = state.image_bounds.get();
            state
                .compare
                .set_split(captures_app::compression_compare::split_at(
                    x + dx - f64::from(left),
                    f64::from(width),
                ));
            state.w.preview.queue_draw();
            state.w.viewport.queue_allocate();
        });
        w.viewport.add_controller(split_drag);
        let weak = Rc::downgrade(self);
        self.compare.hide.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.compare.dismissed.set(true);
                state.schedule_compare();
            }
        });
        let weak = Rc::downgrade(self);
        self.output.show_compare.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                state.compare.dismissed.set(false);
                state.schedule_compare();
            }
        });

        // Preview: drag the crop box or a handle in source pixels.
        let crop_drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(self);
        crop_drag.connect_drag_begin(move |gesture, x, y| {
            let Some(state) = weak.upgrade() else { return };
            match (state.crop_handle_at(x, y), state.output.crop_shown()) {
                (Some(handle), Some(crop)) => state.crop_drag.set(Some((handle, crop))),
                _ => {
                    gesture.set_state(gtk::EventSequenceState::Denied);
                }
            }
        });
        let weak = Rc::downgrade(self);
        crop_drag.connect_drag_update(move |_, dx, dy| {
            let Some(state) = weak.upgrade() else { return };
            let (Some((handle, from)), Some((_, texture))) =
                (state.crop_drag.get(), state.crop_view())
            else {
                return;
            };
            let scale = f64::from(state.image_bounds.get().2) / f64::from(texture.width().max(1));
            if state
                .output
                .drag_crop(from, handle, dx / scale.max(1e-6), dy / scale.max(1e-6))
            {
                state.sync_crop_handles();
                state.w.preview.queue_draw();
            }
        });
        let weak = Rc::downgrade(self);
        crop_drag.connect_drag_end(move |_, _, _| {
            if let Some(state) = weak.upgrade()
                && state.crop_drag.take().is_some()
            {
                state.output_changed(Change::Edit);
            }
        });
        w.preview.add_controller(crop_drag);
        let motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        let last_cursor: Cell<Option<&'static str>> = Cell::new(None);
        motion.connect_motion(move |_, x, y| {
            let Some(state) = weak.upgrade() else { return };
            state.preview_pointer.set(Some((x, y)));
            use CropDragHandle::*;
            let cursor = state.crop_handle_at(x, y).map(|handle| match handle {
                Move => "move",
                North | South => "ns-resize",
                East | West => "ew-resize",
                NorthEast | SouthWest => "nesw-resize",
                NorthWest | SouthEast => "nwse-resize",
            });
            if last_cursor.replace(cursor) != cursor {
                state.w.preview.set_cursor_from_name(cursor);
            }
        });
        w.preview.add_controller(motion);
        // Ctrl+scroll zooms the preview at the pointer; scrolling pans zoomed media
        // and scrolls the page once it reaches an edge.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
        let weak = Rc::downgrade(self);
        scroll.connect_scroll(move |controller, dx, dy| {
            let Some(state) = weak.upgrade() else {
                return glib::Propagation::Proceed;
            };
            if controller
                .current_event_state()
                .contains(gdk::ModifierType::CONTROL_MASK)
            {
                if let Some(factor) = captures_app::editor_viewport::wheel_zoom_factor(dy * 50.) {
                    state.zoom_preview(factor, state.preview_pointer.get());
                }
                return glib::Propagation::Stop;
            }
            if state.pan_preview(dx * 40., dy * 40.) {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        w.preview.add_controller(scroll);
        let pinch = gtk::GestureZoom::new();
        let weak = Rc::downgrade(self);
        pinch.connect_begin(move |_, _| {
            if let Some(state) = weak.upgrade() {
                let fit = state.preview_fit_scale();
                state.preview_pinch.set(state.zoom.get().or(fit));
            }
        });
        let weak = Rc::downgrade(self);
        pinch.connect_scale_changed(move |gesture, scale| {
            let Some(state) = weak.upgrade() else { return };
            let (Some(start), Some(fit)) = (state.preview_pinch.get(), state.preview_fit_scale())
            else {
                return;
            };
            let current = state.zoom.get().unwrap_or(fit);
            state.zoom_preview(start * scale / current, gesture.bounding_box_center());
        });
        let weak = Rc::downgrade(self);
        pinch.connect_end(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.preview_pinch.set(None);
            }
        });
        w.preview.add_controller(pinch);

        // Crop handles: arrows nudge both axes by a source pixel (10 with
        // Shift), as macOS; assistive technologies set the edge directly.
        for (kind, handle) in &w.crop_handles {
            let kind = *kind;
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, modifiers| {
                let Some(state) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let step = if modifiers.contains(gdk::ModifierType::SHIFT_MASK) {
                    10.
                } else {
                    1.
                };
                let (dx, dy) = match key {
                    gdk::Key::Left => (-step, 0.),
                    gdk::Key::Right => (step, 0.),
                    gdk::Key::Up => (0., -step),
                    gdk::Key::Down => (0., step),
                    _ => return glib::Propagation::Proceed,
                };
                state.nudge_crop(kind, dx, dy);
                glib::Propagation::Stop
            });
            handle.add_controller(keys);
            let weak = Rc::downgrade(self);
            handle.connect_value_changed(move |handle| {
                let Some(state) = weak.upgrade() else { return };
                let Some(crop) = state.output.crop_shown() else {
                    return;
                };
                if state.crop_syncing.get() {
                    return;
                }
                let delta = handle.value().round() - crop_edge(kind, crop);
                if crop_handle_vertical(kind) {
                    state.nudge_crop(kind, 0., delta);
                } else {
                    state.nudge_crop(kind, delta, 0.);
                }
            });
        }

        // Track: drag a handle to trim, or press elsewhere to seek.
        let drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(self);
        drag.connect_drag_begin(move |_, x, _| {
            if let Some(state) = weak.upgrade() {
                state.track_begin(x);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_update(move |gesture, dx, _| {
            if let (Some(state), Some((x, _))) = (weak.upgrade(), gesture.start_point()) {
                state.track_update(x + dx);
            }
        });
        let weak = Rc::downgrade(self);
        drag.connect_drag_end(move |_, _, _| {
            if let Some(state) = weak.upgrade()
                && state.drag.take().is_some()
            {
                state.schedule_apply();
            }
        });
        w.track.add_controller(drag);
        // Ruler: clicking or dragging scrubs the playhead at the visible scale.
        let ruler_drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(self);
        ruler_drag.connect_drag_begin(move |_, x, _| {
            if let Some(state) = weak.upgrade() {
                state.seek_to_x(x);
            }
        });
        let weak = Rc::downgrade(self);
        ruler_drag.connect_drag_update(move |gesture, dx, _| {
            if let (Some(state), Some((x, _))) = (weak.upgrade(), gesture.start_point()) {
                state.seek_to_x(x + dx);
            }
        });
        w.ruler.add_controller(ruler_drag);
        // Track cursor position so Ctrl+Scroll zooms right under the pointer.
        let track_motion = gtk::EventControllerMotion::new();
        let weak = Rc::downgrade(self);
        track_motion.connect_motion(move |_, x, _| {
            if let Some(state) = weak.upgrade() {
                state.track_hover_x.set(Some(x));
            }
        });
        let weak = Rc::downgrade(self);
        track_motion.connect_leave(move |_| {
            if let Some(state) = weak.upgrade() {
                state.track_hover_x.set(None);
            }
        });
        w.track_overlay.add_controller(track_motion);
        // Ctrl+Scroll zooms at the cursor; horizontal scroll or Shift+Scroll pans when zoomed.
        for widget in [
            w.track_overlay.upcast_ref::<gtk::Widget>(),
            w.ruler.upcast_ref(),
        ] {
            let scroll =
                gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::BOTH_AXES);
            let weak = Rc::downgrade(self);
            scroll.connect_scroll(move |controller, dx, dy| {
                let Some(state) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let mods = controller.current_event_state();
                if mods.contains(gdk::ModifierType::CONTROL_MASK) {
                    if dy.abs() > 1e-6 {
                        let factor = TIMELINE_WHEEL_ZOOM_FACTOR.powf(-dy);
                        let (left, width) = state.track_rect();
                        let anchor = state
                            .track_hover_x
                            .get()
                            .map_or(0.5, |x| ((x - left) / width).clamp(0., 1.));
                        let next = state.timeline_viewport.get().zoom_at(factor, anchor);
                        state.set_timeline_viewport(next, true);
                    }
                    return glib::Propagation::Stop;
                }
                let vp = state.timeline_viewport.get();
                if vp.is_zoomed() {
                    let pan_delta = if dx.abs() > 1e-6 {
                        dx
                    } else if mods.contains(gdk::ModifierType::SHIFT_MASK) && dy.abs() > 1e-6 {
                        dy
                    } else {
                        0.
                    };
                    if pan_delta.abs() > 1e-6 {
                        let next = vp.pan_by_ms(pan_delta * vp.span_ms * 0.12);
                        state.set_timeline_viewport(next, true);
                        return glib::Propagation::Stop;
                    }
                }
                glib::Propagation::Proceed
            });
            widget.add_controller(scroll);
        }
        // Trackpad pinch gesture zooms the timeline smoothly.
        let pinch = gtk::GestureZoom::new();
        let weak = Rc::downgrade(self);
        pinch.connect_begin(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state
                    .pinch_viewport
                    .set(Some(state.timeline_viewport.get()));
            }
        });
        let weak = Rc::downgrade(self);
        pinch.connect_scale_changed(move |gesture, scale| {
            let Some(state) = weak.upgrade() else { return };
            let Some(base) = state.pinch_viewport.get() else {
                return;
            };
            let (left, width) = state.track_rect();
            let anchor = gesture
                .bounding_box_center()
                .map(|(cx, _)| ((cx - left) / width).clamp(0., 1.))
                .unwrap_or(0.5);
            let next = base.zoom_at(scale, anchor);
            state.set_timeline_viewport(next, true);
        });
        let weak = Rc::downgrade(self);
        pinch.connect_end(move |_, _| {
            if let Some(state) = weak.upgrade() {
                state.pinch_viewport.set(None);
            }
        });
        w.track_overlay.add_controller(pinch);
        // Overview pan bar: drag thumb to pan, click track to jump, double-click to reset zoom.
        let pan_drag = gtk::GestureDrag::new();
        let weak = Rc::downgrade(self);
        pan_drag.connect_drag_begin(move |_, x, _| {
            if let Some(state) = weak.upgrade() {
                state.pan_begin(x);
            }
        });
        let weak = Rc::downgrade(self);
        pan_drag.connect_drag_update(move |_, dx, _| {
            if let Some(state) = weak.upgrade() {
                state.pan_update(dx);
            }
        });
        let weak = Rc::downgrade(self);
        pan_drag.connect_drag_end(move |_, _, _| {
            if let Some(state) = weak.upgrade() {
                state.pan_drag.set(None);
            }
        });
        w.pan_bar.add_controller(pan_drag);
        let pan_click = gtk::GestureClick::new();
        let weak = Rc::downgrade(self);
        pan_click.connect_pressed(move |_, n_press, _, _| {
            if n_press == 2
                && let Some(state) = weak.upgrade()
            {
                state.reset_timeline_zoom();
            }
        });
        w.pan_bar.add_controller(pan_click);
        let weak = Rc::downgrade(self);
        // Handles follow the trim at every allocation, so resizing keeps them
        // on the selection without a resize signal.
        w.track_overlay.connect_get_child_position(move |_, child| {
            let state = weak.upgrade()?;
            let index = state.w.handles.iter().position(|handle| handle == child)?;
            let (left, width) = state.track_rect();
            let value = [state.trim.get().0, state.trim.get().1][index];
            let ratio = state.timeline_viewport.get().ratio_of(value)?;
            let x = left + ratio * width;
            Some(gdk::Rectangle::new(
                x as i32 - HANDLE_WIDTH / 2,
                0,
                HANDLE_WIDTH,
                ui::TIMELINE_TRACK_HEIGHT as i32 + 2 * HANDLE_OVERHANG,
            ))
        });

        // Keyboard trim, as shipping `timelineKeyboardDelta`: arrows move the
        // focused handle by 1 ms (10 ms in a recording of a minute or more),
        // Page Up/Down by a second, and the playhead follows the handle.
        for (index, handle) in w.handles.iter().enumerate() {
            let keys = gtk::EventControllerKey::new();
            keys.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            keys.connect_key_pressed(move |_, key, _, _| {
                let Some(state) = weak.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let duration = state.duration() as f64;
                let step = if duration < 60_000. { 1. } else { 10. };
                let delta = match key {
                    gdk::Key::Left | gdk::Key::Down | gdk::Key::KP_Left | gdk::Key::KP_Down => {
                        -step
                    }
                    gdk::Key::Right | gdk::Key::Up | gdk::Key::KP_Right | gdk::Key::KP_Up => step,
                    gdk::Key::Page_Down | gdk::Key::KP_Page_Down => -1_000.,
                    gdk::Key::Page_Up | gdk::Key::KP_Page_Up => 1_000.,
                    _ => return glib::Propagation::Proceed,
                };
                let (start, end) = state.trim.get();
                let next = if index == 0 {
                    ((start + delta).clamp(0., end - 1.), end)
                } else {
                    (start, (end + delta).clamp(start + 1., duration))
                };
                state.trim.set(next);
                state.trim_changed();
                state.schedule_apply();
                state.seek_to_and_reveal(if index == 0 { next.0 } else { next.1 });
                glib::Propagation::Stop
            });
            handle.add_controller(keys);
            // Assistive technologies set the value directly.
            let weak = Rc::downgrade(self);
            handle.connect_value_changed(move |handle| {
                let Some(state) = weak.upgrade() else { return };
                let (start, end) = state.trim.get();
                let value = handle.value();
                let next = if index == 0 {
                    (value.clamp(0., end - 1.), end)
                } else {
                    (start, value.clamp(start + 1., state.duration() as f64))
                };
                if next != (start, end) {
                    state.trim.set(next);
                    state.trim_changed();
                    state.schedule_apply();
                }
            });
        }

        // Editor-wide keys (shipping `recordingEditorKeyCommand`). Captured
        // before the focused widget, so fields keep only Ctrl+S.
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        keys.connect_key_pressed(move |_, key, _, modifiers| match weak.upgrade() {
            Some(state) if state.key(key, modifiers) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        window.add_controller(keys);
    }

    /// What the focused widget does with keys itself: `Field` for text,
    /// sliders, lists and menus (they own letters, arrows, Home and End),
    /// `Button` for other controls (they own Space).
    fn focus_owner(&self) -> Option<KeyOwner> {
        let mut widget = self.w.preview.root().and_then(|root| root.focus());
        let mut owner = None;
        while let Some(current) = widget {
            if current.is::<gtk::Text>()
                || current.is::<gtk::TextView>()
                || current.is::<gtk::Entry>()
                || current.is::<gtk::SpinButton>()
                || current.is::<gtk::Range>()
                || current.is::<gtk::ListBox>()
                || current.is::<gtk::ListView>()
                || current.is::<gtk::Popover>()
                || current.accessible_role() == gtk::AccessibleRole::ComboBox
            {
                return Some(KeyOwner::Field);
            }
            if owner.is_none() && current.is_focusable() && !current.is::<gtk::Window>() {
                owner = Some(KeyOwner::Button);
            }
            widget = current.parent();
        }
        owner
    }

    /// Ctrl+S saves (also from a field), Space plays, Home/End seek to the
    /// trim edges, I/O trim at the playhead and ←/→ step the playhead 33 ms
    /// (1 s with Shift). Play and Save go through their buttons, so a key
    /// never does what its button currently refuses.
    fn key(self: &Rc<Self>, key: gdk::Key, modifiers: gdk::ModifierType) -> bool {
        let control = modifiers.contains(gdk::ModifierType::CONTROL_MASK);
        let shift = modifiers.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = modifiers.contains(gdk::ModifierType::ALT_MASK);
        let name = key.to_lower();
        let owner = self.focus_owner();
        if control {
            if name == gdk::Key::s && !alt && !shift {
                if self.w.save.is_sensitive() {
                    self.w.save.emit_clicked();
                }
                return true;
            }
            if !alt && owner != Some(KeyOwner::Field) && self.presented.borrow().is_some() {
                match name {
                    gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                        self.zoom_timeline_around_playhead(TIMELINE_BUTTON_ZOOM_FACTOR);
                        return true;
                    }
                    gdk::Key::minus | gdk::Key::KP_Subtract => {
                        self.zoom_timeline_around_playhead(1. / TIMELINE_BUTTON_ZOOM_FACTOR);
                        return true;
                    }
                    gdk::Key::_0 | gdk::Key::KP_0 => {
                        self.reset_timeline_zoom();
                        return true;
                    }
                    _ => {}
                }
            }
            return false;
        }
        if alt
            || owner == Some(KeyOwner::Field)
            || self.presented.borrow().is_none()
            || self.saving.get()
        {
            return false;
        }
        let keyboard_button = owner == Some(KeyOwner::Button)
            && self
                .w
                .preview
                .root()
                .and_downcast::<gtk::Window>()
                .is_some_and(|window| window.gets_focus_visible());
        let (start, end) = self.trim.get();
        let duration = self.duration() as f64;
        let playhead = self.playhead.get() as f64;
        match name {
            gdk::Key::space if !keyboard_button => {
                if self.w.play.is_visible() && self.w.play.is_sensitive() {
                    self.w.play.emit_clicked();
                }
            }
            gdk::Key::Home | gdk::Key::KP_Home => self.seek_to_and_reveal(start),
            gdk::Key::End | gdk::Key::KP_End => self.seek_to_and_reveal(end),
            gdk::Key::i | gdk::Key::o => {
                self.trim.set(if name == gdk::Key::i {
                    (playhead.clamp(0., end - 1.), end)
                } else {
                    (start, playhead.clamp(start + 1., duration))
                });
                self.trim_changed();
                self.schedule_apply();
            }
            gdk::Key::Left | gdk::Key::Right | gdk::Key::KP_Left | gdk::Key::KP_Right => {
                let step = if shift {
                    1_000.
                } else {
                    frame_step_ms(self.source_fps()) as f64
                };
                let left = matches!(name, gdk::Key::Left | gdk::Key::KP_Left);
                self.seek_to_and_reveal(playhead + if left { -step } else { step });
            }
            gdk::Key::comma => self.step_frames(-1),
            gdk::Key::period => self.step_frames(1),
            gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add => {
                self.zoom_timeline_around_playhead(TIMELINE_BUTTON_ZOOM_FACTOR);
            }
            gdk::Key::minus | gdk::Key::KP_Subtract => {
                self.zoom_timeline_around_playhead(1. / TIMELINE_BUTTON_ZOOM_FACTOR);
            }
            gdk::Key::_0 | gdk::Key::KP_0 => self.reset_timeline_zoom(),
            gdk::Key::bracketleft => {
                let next = ui::step_playback_speed(self.playback_rate.get(), -1);
                self.set_playback_rate(next);
            }
            gdk::Key::bracketright => {
                let next = ui::step_playback_speed(self.playback_rate.get(), 1);
                self.set_playback_rate(next);
            }
            _ => return false,
        }
        true
    }

    fn duration(&self) -> u64 {
        self.presented
            .borrow()
            .as_ref()
            .map_or(1, |presented| presented.duration_ms)
    }

    fn source_fps(&self) -> Option<u16> {
        self.presented
            .borrow()
            .as_ref()
            .and_then(|presented| presented.source_fps)
    }

    fn opaque_frames(&self) -> bool {
        self.presented
            .borrow()
            .as_ref()
            .is_some_and(|presented| opaque_frames(&presented.mime_type))
    }

    fn receive(self: &Rc<Self>, outcome: Outcome) {
        match outcome {
            Outcome::Opened(presented, original, defaults) => {
                let gif_source = presented.mime_type.contains("gif");
                self.w.title.set_label(ui::title(&presented.mime_type));
                if let Some(text) = ui::dropped_frames_warning(presented.dropped_frames) {
                    self.w.warning.set_label(&text);
                    self.w.warning.set_visible(true);
                }
                *self.original.borrow_mut() = original;
                *self.directory.borrow_mut() = PathBuf::from(&defaults.directory);
                *self.source_stem.borrow_mut() = defaults.stem.clone();
                self.w.filename.set_text(&defaults.stem);
                self.w.loop_button.set_visible(!gif_source);
                self.output.open(presented.source(), &self.preferences);
                let initial = self
                    .output
                    .specs(presented.edit.trim_start_ms, presented.edit.trim_end_ms);
                let accepted = (presented.edit.clone(), presented.save_export.clone());
                self.accept(*presented);
                let _ = self.jobs.send(Job::Thumbnails);
                // Shipping's initial format, quality and GIF defaults.
                if initial.is_some_and(|initial| initial != accepted) {
                    self.output_changed(Change::Format);
                }
            }
            Outcome::Presented(Ok(presented)) => self.accept(*presented),
            Outcome::Presented(Err(error)) => {
                self.busy.set(false);
                self.applying.set(None);
                self.notify(&error, true);
            }
            Outcome::SourceFrame(revision, frame) => {
                let opaque = self.opaque_frames();
                *self.source_frame.borrow_mut() =
                    Some((revision, shared_texture_of(frame, opaque)));
                self.sync_crop_handles();
                self.w.preview.queue_draw();
            }
            Outcome::Estimate(generation, result) => {
                if generation == self.estimate_generation.get() {
                    self.estimate_cancel.borrow_mut().take();
                    // Shipping never shows an estimate failure as an error.
                    self.estimate.set(match result {
                        Ok(estimate) => Estimate {
                            bytes: Some(estimate.size_bytes),
                            exact: estimate.exact,
                            pending: false,
                        },
                        Err(_) => Estimate::default(),
                    });
                    self.output.sync(self.estimate.get());
                    self.refresh_compare();
                }
            }
            Outcome::Compare(generation, result) => {
                if generation == self.compare_generation.get() {
                    self.compare_cancel.borrow_mut().take();
                    self.compare_pending.set(false);
                    self.compare_failed.set(false);
                    let current = self.presented.borrow().as_ref().map(|p| p.revision);
                    match result {
                        Ok((revision, before, after)) if Some(revision) == current => {
                            let before_opaque = self.opaque_frames();
                            let after_opaque = self.output.format() != VideoFormat::Gif;
                            *self.compare_before.borrow_mut() =
                                Some(shared_texture_of(before, before_opaque));
                            *self.compare.texture.borrow_mut() =
                                Some(shared_texture_of(after, after_opaque));
                            self.compare_revision.set(Some(revision));
                            self.compare_failed.set(false);
                        }
                        Ok(_) => {}
                        // Do not stay stuck on "Encoding comparison…" when
                        // comparison fails (for example, playhead outside trim).
                        Err(_) => {
                            self.compare.texture.borrow_mut().take();
                            self.compare_before.borrow_mut().take();
                            self.compare_revision.set(None);
                            self.compare_failed.set(true);
                        }
                    }
                    self.refresh_compare();
                }
            }
            Outcome::Thumbnails(thumbnails) => {
                *self.filmstrip.borrow_mut() = Some(shared_texture_of(
                    thumbnails.pixels_arc(),
                    self.opaque_frames(),
                ));
                self.w.track.queue_draw();
            }
            Outcome::ZoomThumbnails(generation, thumbnails) => {
                if generation == self.zoom_thumb_generation.get() {
                    self.zoom_thumb_cancel.borrow_mut().take();
                    *self.zoom_filmstrip.borrow_mut() = Some((
                        thumbnails.start_ms,
                        thumbnails.span_ms,
                        shared_texture_of(thumbnails.pixels_arc(), self.opaque_frames()),
                    ));
                    self.w.track.queue_draw();
                }
            }
            Outcome::PlaybackEnded(generation, result) => {
                if generation != self.play_generation.get() {
                    return;
                }
                self.playing.borrow_mut().take();
                *self.latest.lock().expect("frame") = None;
                self.set_playing_ui(false);
                if let Err(error) = result {
                    self.notify(&error, true);
                }
                // Retain the paused frame as the accepted position.
                let _ = self.jobs.send(Job::Apply(RecordingEditorRequestV2::Seek {
                    position_ms: self.playhead.get(),
                }));
            }
            Outcome::Progress(text, per_mille) => {
                self.notify(&text, false);
                self.w.progress.set_visible(true);
                self.w
                    .progress
                    .set_fraction(f64::from(per_mille.min(1_000)) / 1_000.);
            }
            Outcome::Saved(result) => {
                self.busy.set(false);
                self.saving.set(false);
                self.w.progress.set_visible(false);
                let cancelled = self
                    .export_cancel
                    .borrow_mut()
                    .take()
                    .is_some_and(|cancel| cancel.is_cancelled());
                match result {
                    Ok((path, presented, warning)) => {
                        let gif = self.output.format() == VideoFormat::Gif;
                        let size = std::fs::metadata(&path).map_or(0, |m| m.len());
                        if let Some(presented) = presented {
                            *self.original.borrow_mut() = Some(path.clone());
                            self.output.rebase(presented.source());
                            self.clear_zoom_thumbnails();
                            self.accept(*presented);
                            // The timeline shows the saved file now.
                            let _ = self.jobs.send(Job::Thumbnails);
                        }
                        *self.saved.borrow_mut() = Some((path, self.fingerprint()));
                        if let Some(warning) = warning {
                            self.notify(&warning, true);
                        } else {
                            self.toast(&ui::saved_message(gif, size));
                        }
                    }
                    Err(_) if cancelled => self.toast("Save cancelled."),
                    Err(error) => self.notify(&error, true),
                }
                self.update_footer();
            }
        }
    }

    /// The session accepted an edit or seek: refresh the retained frame only
    /// when the revision moved.
    fn accept(self: &Rc<Self>, presented: Presented) {
        let changed = self
            .presented
            .borrow()
            .as_ref()
            .is_none_or(|old| old.revision != presented.revision);
        if changed && self.playing.borrow().is_none() {
            *self.frame.borrow_mut() = Some(shared_texture_of(
                Arc::clone(&presented.frame),
                opaque_frames(&presented.mime_type),
            ));
            self.w.preview.queue_draw();
            self.fit_preview();
        }
        let revision = presented.revision;
        // Results queued before the newest trim apply still carry the old
        // trim; keep the staged one until that apply lands.
        let applying = self.applying.get();
        let landed = applying
            .is_none_or(|trim| trim == (presented.edit.trim_start_ms, presented.trim_end_opt()));
        if landed {
            self.applying.set(None);
        }
        if self.drag.get().is_none() && self.pending_apply.borrow().is_none() && landed {
            self.trim.set((
                presented.edit.trim_start_ms as f64,
                presented.trim_end() as f64,
            ));
        }
        // Key repeats send seeks faster than the worker answers; until the
        // newest one lands, an older position must not pull the playhead back.
        let sought = self.sought.get();
        if self.playing.borrow().is_none() && sought.is_none_or(|t| t == presented.position_ms) {
            self.sought.set(None);
            self.playhead.set(presented.position_ms);
        }
        let previous_duration = self.presented.borrow().as_ref().map(|old| old.duration_ms);
        let new_duration = presented.duration_ms;
        *self.presented.borrow_mut() = Some(presented);
        if previous_duration != Some(new_duration) {
            self.clear_zoom_thumbnails();
            self.set_timeline_viewport(TimelineViewport::full(new_duration as f64), false);
        }
        self.busy.set(false);
        self.trim_changed();
        self.update_footer();
        if changed {
            self.request_source_frame(revision);
            self.schedule_estimate();
            self.schedule_compare();
        }
        self.output.sync(self.estimate.get());
    }

    /// The crop box needs the uncropped frame at the accepted position.
    fn request_source_frame(&self, revision: u64) {
        if self.output.crop_shown().is_none() {
            self.source_frame.borrow_mut().take();
            return;
        }
        let current = self
            .source_frame
            .borrow()
            .as_ref()
            .is_some_and(|(shown, _)| *shown == revision);
        if self.playing.borrow().is_none() && !current {
            let _ = self.jobs.send(Job::SourceFrame(revision));
        }
    }

    /// A card control changed: show it, then apply it live.
    fn output_changed(self: &Rc<Self>, change: Change) {
        if change == Change::Format {
            // Shipping `updateOutputFormat`: another format saves a copy.
            let source = self.output.source().map(|source| source.format);
            if source != Some(self.output.format()) && !self.w.save_as_new.is_on() {
                self.w.save_as_new.activate_toggle();
            }
        }
        if change == Change::CropShown {
            if self.output.crop_shown().is_none() {
                self.source_frame.borrow_mut().take();
            } else if let Some(revision) = self.presented.borrow().as_ref().map(|p| p.revision) {
                self.request_source_frame(revision);
            }
        }
        self.output.sync(self.estimate.get());
        let mode = self.output.mode();
        if self.last_mode.replace(Some(mode)) != Some(mode) {
            // Shipping brings a hidden comparison back with a new mode.
            self.compare.dismissed.set(false);
        }
        if change == Change::CropShown
            && self.compare_visible()
            && self.compare.texture.borrow().is_none()
        {
            self.schedule_compare();
        } else {
            self.refresh_compare();
        }
        self.sync_crop_handles();
        self.w.preview.queue_draw();
        self.schedule_apply();
    }

    /// Move one crop handle by source pixels from the keyboard or AT-SPI.
    fn nudge_crop(self: &Rc<Self>, kind: CropDragHandle, dx: f64, dy: f64) {
        let Some(crop) = self.output.crop_shown() else {
            return;
        };
        if self.output.drag_crop(crop, kind, dx, dy) {
            self.output_changed(Change::Edit);
        } else {
            // A blocked edge: the slider returns to where the edge stayed.
            self.sync_crop_handles();
        }
    }

    /// Show the crop handles with the crop box and give each its edge, the
    /// edge's reach and the box as an AT-SPI value.
    fn sync_crop_handles(&self) {
        let crop = self.crop_view().map(|(crop, _)| crop);
        let extent = self
            .output
            .source()
            .map_or(0., |source| f64::from(source.width.max(source.height)));
        self.crop_syncing.set(true);
        for (kind, handle) in &self.w.crop_handles {
            handle.set_visible(crop.is_some());
            let Some(crop) = crop else { continue };
            let vertical = crop_handle_vertical(*kind);
            let edge = crop_edge(*kind, crop);
            let reach = |direction: f64| {
                let delta = direction * extent;
                let (dx, dy) = if vertical { (0., delta) } else { (delta, 0.) };
                self.output
                    .crop_after(crop, *kind, dx, dy)
                    .map_or(edge, |moved| crop_edge(*kind, moved))
            };
            handle
                .adjustment()
                .configure(edge, reach(-1.), reach(1.), 1., 10., 0.);
            handle.update_property(&[gtk::accessible::Property::ValueText(&format!(
                "{} edge {edge} source pixels; X {}, Y {}, width {}, height {}",
                if vertical { "Y" } else { "X" },
                crop.x,
                crop.y,
                crop.width,
                crop.height
            ))]);
        }
        self.crop_syncing.set(false);
        self.w.viewport.queue_allocate();
    }

    fn compare_visible(&self) -> bool {
        captures_app::compression_compare::recording_visible(
            self.output.compresses(),
            self.playing.borrow().is_some(),
            self.compare.dismissed.get(),
        ) && self.output.crop_shown().is_none()
    }

    /// Show or hide the comparison widgets and the Show before / after field.
    fn refresh_compare(&self) {
        let visible = self.compare_visible();
        if !visible {
            self.compare.texture.borrow_mut().take();
            self.compare_before.borrow_mut().take();
            self.compare_revision.set(None);
            self.compare_failed.set(false);
        }
        let current = self.presented.borrow().as_ref().map(|p| p.revision);
        let fresh = current.is_some() && self.compare_revision.get() == current;
        let before = self.output.source().map(|source| source.size_bytes);
        let after = self.estimate.get().bytes;
        self.compare.sync(
            visible && !self.compare_failed.get(),
            before,
            after,
            self.compare_pending.get() || !fresh,
            false,
        );
        self.output
            .set_show_compare(self.output.compresses() && self.compare.dismissed.get());
        self.w.viewport.queue_allocate();
        self.w.preview.queue_draw();
    }

    /// Encode a fresh comparison after shipping's 350 ms of quiet.
    fn schedule_compare(self: &Rc<Self>) {
        if let Some(id) = self.compare_timer.borrow_mut().take() {
            id.remove();
        }
        if let Some(cancel) = self.compare_cancel.borrow_mut().take() {
            cancel.cancel();
        }
        self.compare_generation
            .set(self.compare_generation.get() + 1);
        self.compare_pending.set(false);
        self.compare_failed.set(false);
        if !self.compare_visible() {
            self.refresh_compare();
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(
            Duration::from_millis(captures_app::compression_compare::REFRESH_DELAY_MS),
            move || {
                let Some(state) = weak.upgrade() else { return };
                state.compare_timer.borrow_mut().take();
                if !state.compare_visible() || state.saving.get() {
                    return;
                }
                let cancel = CancelToken::default();
                *state.compare_cancel.borrow_mut() = Some(cancel.clone());
                state.compare_pending.set(true);
                state.refresh_compare();
                let _ = state
                    .jobs
                    .send(Job::Compare(state.compare_generation.get(), cancel));
            },
        );
        *self.compare_timer.borrow_mut() = Some(id);
        self.refresh_compare();
    }

    /// Supersede any estimate; a new one starts after shipping's debounce.
    fn cancel_estimate(&self) {
        if let Some(id) = self.estimate_timer.borrow_mut().take() {
            id.remove();
        }
        if let Some(cancel) = self.estimate_cancel.borrow_mut().take() {
            cancel.cancel();
        }
        self.estimate_generation
            .set(self.estimate_generation.get() + 1);
        let mut estimate = self.estimate.get();
        estimate.pending = false;
        self.estimate.set(estimate);
    }

    fn schedule_estimate(self: &Rc<Self>) {
        self.cancel_estimate();
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(
            Duration::from_millis(ui::ESTIMATE_DEBOUNCE_MS),
            move || {
                let Some(state) = weak.upgrade() else { return };
                state.estimate_timer.borrow_mut().take();
                if !state.output.wants_estimate() || state.saving.get() {
                    return;
                }
                let cancel = CancelToken::default();
                *state.estimate_cancel.borrow_mut() = Some(cancel.clone());
                let mut estimate = state.estimate.get();
                estimate.pending = true;
                state.estimate.set(estimate);
                state.output.sync(estimate);
                let _ = state
                    .jobs
                    .send(Job::Estimate(state.estimate_generation.get(), cancel));
            },
        );
        *self.estimate_timer.borrow_mut() = Some(id);
    }

    fn present_playback_frame(self: &Rc<Self>) {
        if self.playing.borrow().is_none() {
            return;
        }
        let Some((generation, position, pixels)) = self.latest.lock().expect("frame").take() else {
            return;
        };
        if generation != self.play_generation.get() {
            return;
        }
        self.playhead.set(position);
        let formatted_time = format_precise_time(position);
        if self.w.playhead_label.label().as_str() != formatted_time {
            self.w.playhead_label.set_label(&formatted_time);
        }
        let vp = self.timeline_viewport.get();
        if vp.is_zoomed() {
            let followed = vp.follow_playhead(position as f64);
            if (followed.start_ms - vp.start_ms).abs() > 0.5 {
                self.set_timeline_viewport(followed, true);
            } else {
                self.w.pan_bar.queue_draw();
            }
        }
        *self.frame.borrow_mut() = Some(recycled_texture_of(pixels, self.opaque_frames()));
        self.w.preview.queue_draw();
        self.w.track.queue_draw();
    }

    fn stop_playback(self: &Rc<Self>) -> bool {
        // Release the borrow first: the playing UI reads `playing` again.
        let playing = self.playing.borrow_mut().take();
        if let Some(cancel) = playing {
            self.play_generation
                .set(self.play_generation.get().wrapping_add(1));
            cancel.cancel();
            *self.latest.lock().expect("frame") = None;
            self.set_playing_ui(false);
            return true;
        }
        false
    }

    fn start_playback_from(self: &Rc<Self>, from: u64) {
        if self.presented.borrow().is_none() || self.saving.get() {
            return;
        }
        self.sought.set(None);
        let generation = self.play_generation.get().wrapping_add(1);
        self.play_generation.set(generation);
        let cancel = CancelToken::default();
        *self.playing.borrow_mut() = Some(cancel.clone());
        self.set_playing_ui(true);
        let _ = self.jobs.send(Job::Play(
            generation,
            from,
            self.playback_rate.get(),
            cancel,
        ));
    }

    fn toggle_play(self: &Rc<Self>) {
        if self.stop_playback() {
            return;
        }
        // A pending trim apply is fine: the worker plays after it. Saving is not.
        if self.presented.borrow().is_none() || self.saving.get() {
            return;
        }
        let (start, end) = self.trim.get();
        let mut from = self.playhead.get();
        if (from as f64) < start || (from as f64) >= end - 1. {
            from = start as u64;
        }
        self.start_playback_from(from);
    }

    fn set_playback_rate(self: &Rc<Self>, rate: f64) {
        let rate = ui::playback_speed_rate(rate * 100.);
        let changed = (self.playback_rate.get() - rate).abs() > 1e-9;
        self.playback_rate.set(rate);
        let percent = f64::from(ui::playback_speed_percent(rate));
        if (self.w.speed.value() - percent).abs() > 1e-9 {
            // Snaps a dragged position; re-enters here unchanged.
            self.w.speed.set_value(percent);
        }
        let text = ui::format_playback_speed(rate);
        self.w.speed_value.set_label(&text);
        self.w
            .speed
            .update_property(&[gtk::accessible::Property::ValueText(&text)]);
        self.w
            .speed_row
            .set_tooltip_text(Some(&playback_speed_tooltip(rate)));
        if !changed || self.playing.borrow().is_none() {
            return;
        }
        if self.speed_dragging.get() {
            self.speed_restart_pending.set(true);
        } else {
            self.restart_playback();
        }
    }

    /// The pointer left the speed slider: apply a rate dragged while playing.
    fn finish_speed_drag(self: &Rc<Self>) {
        self.speed_dragging.set(false);
        if self.speed_restart_pending.replace(false) && self.playing.borrow().is_some() {
            self.restart_playback();
        }
    }

    fn restart_playback(self: &Rc<Self>) {
        let resume_at = self.playhead.get();
        self.stop_playback();
        self.start_playback_from(resume_at);
    }

    fn set_playing_ui(self: &Rc<Self>, playing: bool) {
        self.w
            .play_icon
            .set_name(if playing { "pause" } else { "resume" });
        set_class(&self.w.play, "playing", playing);
        let name = if playing {
            "Pause preview"
        } else {
            "Play preview"
        };
        self.w.play.set_tooltip_text(Some(if playing {
            "Pause (Space)"
        } else {
            "Play (Space)"
        }));
        // Playback hides the comparison, as shipping's `!previewPlaying`.
        if !playing
            && self.compare_visible()
            && self.compare.texture.borrow().is_none()
            && !self.compare_pending.get()
            && self.compare_timer.borrow().is_none()
        {
            self.schedule_compare();
        } else {
            self.refresh_compare();
        }
        self.sync_crop_handles();
        self.w
            .play
            .update_property(&[gtk::accessible::Property::Label(name)]);
    }

    /// The preview's width, the window's `vh` and the frame's size.
    fn preview_metrics(&self) -> Option<(f64, f64, f64, f64)> {
        let preview = &self.w.preview;
        let (tw, th) = self
            .frame
            .borrow()
            .as_ref()
            .map(|t| (f64::from(t.width()), f64::from(t.height())))?;
        let width = f64::from(preview.width());
        let window = preview.root().and_downcast::<gtk::Window>()?;
        let vh = f64::from(window.default_height().max(1)) / 100.;
        (width > 0. && tw > 0. && th > 0.).then_some((width, vh, tw, th))
    }

    /// The viewport height for media `media` points tall: 160 px to 58vh.
    fn preview_height(media: f64, vh: f64) -> f64 {
        (media + 24.).clamp(160., (58. * vh).max(160.)).round()
    }

    /// Shipping's Fit media is `min(100%, 52vh × aspect)` wide inside the
    /// 12 px viewport padding, and the viewport stays 160 px to 58vh tall;
    /// a zoom shows the frame at that scale of its own height.
    fn fit_preview(&self) {
        let Some((width, vh, tw, th)) = self.preview_metrics() else {
            return;
        };
        let media = match self.zoom.get() {
            Some(zoom) => th * zoom,
            None => ((width - 24.) * th / tw).min(52. * vh),
        };
        let height = Self::preview_height(media, vh) as i32;
        if self.w.preview.height_request() != height {
            self.w.preview.set_size_request(-1, height);
        }
    }

    /// Fit's scale at Fit's viewport height, whatever the current zoom.
    fn preview_fit_scale(&self) -> Option<f64> {
        let (width, vh, tw, th) = self.preview_metrics()?;
        let fit = (width - 24.) / tw;
        let height = Self::preview_height((fit * th).min(52. * vh), vh);
        Some(fit.min((height - 24.) / th))
    }

    fn set_zoom(&self, zoom: Option<f64>) {
        self.zoom.set(zoom);
        self.preview_scroll.set((0., 0.));
        self.fit_preview();
        set_class(&self.w.fit, "active", zoom.is_none());
        set_class(&self.w.actual, "active", zoom == Some(1.));
        self.w.preview.queue_draw();
    }

    /// Ctrl+scroll or pinch zoom that keeps the media point under `anchor`
    /// (the preview's center without one) in place.
    fn zoom_preview(&self, factor: f64, anchor: Option<(f64, f64)>) {
        let (Some(fit), Some(texture)) = (self.preview_fit_scale(), self.frame.borrow().clone())
        else {
            return;
        };
        let zoom = ui::preview_zoom(self.zoom.get(), fit, factor);
        let (x, y, w, h) = self.image_bounds.get();
        if zoom == self.zoom.get() || w <= 0. || h <= 0. {
            return;
        }
        let preview = &self.w.preview;
        let (ax, ay) = anchor.map_or(
            (preview.width() as f32 / 2., preview.height() as f32 / 2.),
            |(ax, ay)| (ax as f32, ay as f32),
        );
        let (fx, fy) = ((ax - x) / w, (ay - y) / h);
        self.set_zoom(zoom);
        // Where the media lands unscrolled once the viewport takes its new height.
        let base = self.image_rect(
            &texture,
            preview.width() as f32,
            preview.height_request() as f32,
        );
        self.preview_scroll.set((
            base.x() + fx * base.width() - ax,
            base.y() + fy * base.height() - ay,
        ));
    }

    /// Scroll zoomed media; false when it is already at that edge.
    fn pan_preview(&self, dx: f64, dy: f64) -> bool {
        let (Some(zoom), Some(texture)) = (self.zoom.get(), self.frame.borrow().clone()) else {
            return false;
        };
        let zoom = zoom as f32;
        let media = (
            texture.width() as f32 * zoom,
            texture.height() as f32 * zoom,
        );
        let view = (
            self.w.preview.width() as f32,
            self.w.preview.height() as f32,
        );
        let before = clamp_preview_scroll(self.preview_scroll.get(), media, view);
        let after = clamp_preview_scroll((before.0 + dx as f32, before.1 + dy as f32), media, view);
        self.preview_scroll.set(after);
        if after == before {
            return false;
        }
        self.w.preview.queue_draw();
        true
    }

    fn track_rect(&self) -> (f64, f64) {
        let inset = 4.;
        (
            inset,
            (f64::from(self.w.track.width()) - 2. * inset).max(1.),
        )
    }

    fn track_begin(self: &Rc<Self>, x: f64) {
        let duration = self.duration() as f64;
        let vp = self.timeline_viewport.get();
        let (left, width) = self.track_rect();
        let (start, end) = self.trim.get();
        let to_x = |time: f64| vp.ratio_of(time).map(|ratio| (ratio, left + ratio * width));
        let near = |time: f64| {
            to_x(time).is_some_and(|(ratio, hx)| {
                (-0.02..=1.02).contains(&ratio) && (x - hx).abs() <= f64::from(HANDLE_WIDTH)
            })
        };
        let dist = |time: f64| to_x(time).map_or(f64::INFINITY, |(_, hx)| (x - hx).abs());
        let edge = if near(start) && (!near(end) || dist(start) < dist(end)) {
            Some(TimelineTrimEdge::Start)
        } else if near(end) {
            Some(TimelineTrimEdge::End)
        } else {
            None
        };
        match edge.and_then(|edge| {
            TimelineTrimDrag::begin(edge, x, start, end, duration).map(|drag| (edge, drag))
        }) {
            Some((edge, drag)) => {
                self.drag.set(Some((edge, drag)));
                self.seek_to(match edge {
                    TimelineTrimEdge::Start => start,
                    TimelineTrimEdge::End => (end - 1.).max(0.),
                });
            }
            None => self.seek_to_x(x),
        }
    }

    fn track_update(self: &Rc<Self>, x: f64) {
        let Some((edge, drag)) = self.drag.get() else {
            self.seek_to_x(x);
            return;
        };
        let (left, width) = self.track_rect();
        let span = self.timeline_viewport.get().span_ms;
        let Some(update) = drag.update_in_span(x, left, width, span) else {
            return;
        };
        self.drag.set(Some((edge, update.drag)));
        let (start, end) = self.trim.get();
        let next = match edge {
            TimelineTrimEdge::Start => (update.time_ms, end),
            TimelineTrimEdge::End => (start, update.time_ms),
        };
        self.trim.set(next);
        self.trim_changed();
        if update.drag.dragging {
            self.seek_to(match edge {
                TimelineTrimEdge::Start => next.0,
                TimelineTrimEdge::End => (next.1 - 1.).max(0.),
            });
        }
    }

    fn seek_to_x(self: &Rc<Self>, x: f64) {
        let (left, width) = self.track_rect();
        let Some(time) = self.timeline_viewport.get().time_at_x(x, left, width) else {
            return;
        };
        self.seek_to(time);
    }

    fn step_frames(self: &Rc<Self>, delta_frames: i64) {
        let step = frame_step_ms(self.source_fps()) as f64;
        let target = self.playhead.get() as f64 + (delta_frames as f64) * step;
        self.seek_to_and_reveal(target);
    }

    fn seek_to_and_reveal(self: &Rc<Self>, time: f64) {
        self.seek_to(time);
        let vp = self.timeline_viewport.get();
        if vp.is_zoomed() {
            let next = vp.ensure_visible(self.playhead.get() as f64);
            if (next.start_ms - vp.start_ms).abs() > 0.5 {
                self.set_timeline_viewport(next, true);
            }
        }
    }

    /// Stop playback and move the playhead (clamped to the recording).
    fn seek_to(self: &Rc<Self>, time: f64) {
        let max_position = self.duration().saturating_sub(1);
        let time = time.clamp(0., max_position as f64).round() as u64;
        let stopped = self.stop_playback();
        if !stopped && self.sought.get().is_none() && self.playhead.get() == time {
            return;
        }
        self.playhead.set(time);
        self.w.playhead_label.set_label(&format_precise_time(time));
        self.sought.set(Some(time));
        self.w.track.queue_draw();
        self.w.pan_bar.queue_draw();
        let _ = self.jobs.send(Job::Apply(RecordingEditorRequestV2::Seek {
            position_ms: time,
        }));
    }

    fn zoom_timeline_around_playhead(self: &Rc<Self>, factor: f64) {
        let next = self
            .timeline_viewport
            .get()
            .zoom_around_time(factor, self.playhead.get() as f64);
        self.set_timeline_viewport(next, true);
    }

    fn reset_timeline_zoom(self: &Rc<Self>) {
        self.set_timeline_viewport(TimelineViewport::full(self.duration() as f64), true);
    }

    fn set_timeline_viewport(self: &Rc<Self>, next: TimelineViewport, schedule_strip: bool) {
        let clamped = next.clamped();
        let prev = self.timeline_viewport.get();
        self.timeline_viewport.set(clamped);
        let zoomed = clamped.is_zoomed();
        self.w.pan_bar.set_visible(zoomed);
        self.w.zoom_out.set_sensitive(clamped.can_zoom_out());
        self.w.zoom_in.set_sensitive(clamped.can_zoom_in());
        self.w.zoom_reset.set_label(&clamped.format_zoom());
        self.w.zoom_reset.set_sensitive(zoomed);
        set_class(&self.w.zoom_reset, "active", zoomed);
        if !zoomed {
            self.clear_zoom_thumbnails();
        } else if schedule_strip
            && ((clamped.start_ms - prev.start_ms).abs() > 0.5
                || (clamped.span_ms - prev.span_ms).abs() > 0.5)
        {
            self.schedule_zoom_thumbnails();
        }
        self.trim_changed();
    }

    fn clear_zoom_thumbnails(&self) {
        if let Some(id) = self.zoom_thumb_timer.borrow_mut().take() {
            id.remove();
        }
        if let Some(cancel) = self.zoom_thumb_cancel.borrow_mut().take() {
            cancel.cancel();
        }
        self.zoom_thumb_generation
            .set(self.zoom_thumb_generation.get().wrapping_add(1));
        *self.zoom_filmstrip.borrow_mut() = None;
    }

    fn schedule_zoom_thumbnails(self: &Rc<Self>) {
        if let Some(id) = self.zoom_thumb_timer.borrow_mut().take() {
            id.remove();
        }
        if let Some(cancel) = self.zoom_thumb_cancel.borrow_mut().take() {
            cancel.cancel();
        }
        let generation = self.zoom_thumb_generation.get().wrapping_add(1);
        self.zoom_thumb_generation.set(generation);
        let vp = self.timeline_viewport.get();
        if !vp.is_zoomed() {
            *self.zoom_filmstrip.borrow_mut() = None;
            return;
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(
            Duration::from_millis(ui::TIMELINE_ZOOM_STRIP_DEBOUNCE_MS),
            move || {
                let Some(state) = weak.upgrade() else { return };
                state.zoom_thumb_timer.borrow_mut().take();
                let vp = state.timeline_viewport.get();
                if !vp.is_zoomed() || state.saving.get() {
                    return;
                }
                let cancel = CancelToken::default();
                *state.zoom_thumb_cancel.borrow_mut() = Some(cancel.clone());
                let start_ms = vp.start_ms.round().max(0.) as u64;
                let span_ms = vp.span_ms.round().max(1.) as u64;
                let _ = state.jobs.send(Job::ThumbnailsRange(
                    state.zoom_thumb_generation.get(),
                    start_ms,
                    span_ms,
                    cancel,
                ));
            },
        );
        *self.zoom_thumb_timer.borrow_mut() = Some(id);
    }

    fn pan_thumb_geometry(&self) -> (f64, f64, f64, f64) {
        let (left, width) = self.track_rect();
        let vp = self.timeline_viewport.get();
        let duration = vp.duration_ms.max(1.);
        let raw_w = (vp.span_ms / duration) * width;
        let thumb_w = raw_w.clamp(24.0_f64.min(width), width);
        let scrollable_ms = (duration - vp.span_ms).max(1.);
        let scrollable_w = (width - thumb_w).max(0.);
        let thumb_x = left + (vp.start_ms / scrollable_ms) * scrollable_w;
        (left, width, thumb_x, thumb_w)
    }

    fn pan_begin(self: &Rc<Self>, x: f64) {
        let vp = self.timeline_viewport.get();
        if !vp.is_zoomed() {
            return;
        }
        let (left, width, thumb_x, thumb_w) = self.pan_thumb_geometry();
        if x >= thumb_x && x <= thumb_x + thumb_w {
            self.pan_drag.set(Some((x, vp.start_ms)));
        } else {
            let ratio = ((x - left) / width.max(1.)).clamp(0., 1.);
            let target_center = ratio * vp.duration_ms;
            let next = vp.pan_to_start(target_center - vp.span_ms * 0.5);
            self.set_timeline_viewport(next, true);
            self.pan_drag.set(Some((x, next.start_ms)));
        }
    }

    fn pan_update(self: &Rc<Self>, dx: f64) {
        let Some((_, start_ms0)) = self.pan_drag.get() else {
            return;
        };
        let vp = self.timeline_viewport.get();
        if !vp.is_zoomed() {
            return;
        }
        let (_, width, _, thumb_w) = self.pan_thumb_geometry();
        let scrollable_w = (width - thumb_w).max(1.);
        let scrollable_ms = (vp.duration_ms - vp.span_ms).max(0.);
        let next = vp.pan_to_start(start_ms0 + (dx / scrollable_w) * scrollable_ms);
        self.set_timeline_viewport(next, true);
    }

    /// Redraw the trim nodes and labels for the staged trim.
    fn trim_changed(&self) {
        let (start, end) = self.trim.get();
        let duration = self.duration();
        let vp = self.timeline_viewport.get();
        let precision_span = vp.span_ms.round().max(1.) as u64;
        let summary = ui::trim_summary(start as u64, end as u64, precision_span);
        self.w.range.set_label(&summary.range);
        self.w
            .playhead_label
            .set_label(&format_precise_time(self.playhead.get()));
        for (handle, value) in self.w.handles.iter().zip([start, end]) {
            let adjustment = handle.adjustment();
            adjustment.set_upper(duration as f64);
            adjustment.set_value(value);
            handle.update_property(&[gtk::accessible::Property::ValueText(
                &ui::format_editor_time(value as u64, precision_span),
            )]);
            let visible = vp
                .ratio_of(value)
                .is_some_and(|ratio| (-0.01..=1.01).contains(&ratio));
            handle.set_opacity(if visible { 1. } else { 0. });
        }
        self.place_handles();
        self.w.ruler.queue_draw();
        self.w.track.queue_draw();
        self.w.pan_bar.queue_draw();
    }

    fn place_handles(&self) {
        self.w.track_overlay.queue_allocate();
    }

    fn schedule_apply(self: &Rc<Self>) {
        if let Some(id) = self.pending_apply.borrow_mut().take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let id = glib::timeout_add_local_once(
            Duration::from_millis(ui::LIVE_APPLY_DELAY_MS),
            move || {
                let Some(state) = weak.upgrade() else { return };
                state.pending_apply.borrow_mut().take();
                let (start, end) = state.trim.get();
                let duration = state.duration();
                let end = (end.round() as u64).min(duration);
                // An invalid Maximum limit stays unapplied, and Save waits.
                let Some((edit, export)) = state
                    .output
                    .specs(start.round() as u64, (end < duration).then_some(end))
                else {
                    state.update_footer();
                    return;
                };
                state.cancel_estimate();
                state.busy.set(true);
                state.update_footer();
                state
                    .applying
                    .set(Some((edit.trim_start_ms, edit.trim_end_ms)));
                let _ = state
                    .jobs
                    .send(Job::Apply(RecordingEditorRequestV2::UpdatePreview {
                        edit,
                        export,
                    }));
            },
        );
        *self.pending_apply.borrow_mut() = Some(id);
    }

    /// Everything a save depends on (`recordingEditorFingerprint`).
    fn fingerprint(&self) -> String {
        let (start, end) = self.trim.get();
        format!(
            "{:?}|{}|{}",
            self.output
                .specs(start.round() as u64, Some(end.round() as u64)),
            self.destination().display(),
            self.saving_copy(),
        )
    }

    /// A success toast, cleared after shipping's 4 s.
    fn toast(self: &Rc<Self>, text: &str) {
        self.notify(text, false);
        set_class(&self.w.status, "success", true);
        if let Some(id) = self.toast_timer.borrow_mut().take() {
            id.remove();
        }
        let weak = Rc::downgrade(self);
        let shown = text.to_owned();
        let id = glib::timeout_add_local_once(Duration::from_secs(4), move || {
            let Some(state) = weak.upgrade() else { return };
            state.toast_timer.borrow_mut().take();
            if state.w.status.label() == shown {
                state.notify("", false);
            }
        });
        *self.toast_timer.borrow_mut() = Some(id);
    }

    /// Shipping's `chooseDestinationDirectory`: the folder Save writes to.
    fn choose_folder(self: &Rc<Self>) {
        if self.saving.get() {
            return;
        }
        let window = self.w.preview.root().and_downcast::<gtk::Window>();
        #[allow(deprecated)]
        let chooser = gtk::FileChooserNative::new(
            Some("Choose save location"),
            window.as_ref(),
            gtk::FileChooserAction::SelectFolder,
            Some("Select"),
            Some("Cancel"),
        );
        #[allow(deprecated)]
        let _ = chooser.set_current_folder(Some(&gio::File::for_path(&*self.directory.borrow())));
        let weak = Rc::downgrade(self);
        #[allow(deprecated)]
        chooser.connect_response(move |chooser, response| {
            let folder = chooser.file().and_then(|file| file.path());
            chooser.destroy();
            let Some(state) = weak.upgrade() else { return };
            state.chooser.borrow_mut().take();
            if response == gtk::ResponseType::Accept
                && let Some(folder) = folder
            {
                *state.directory.borrow_mut() = folder;
                state.notify("", false);
                state.update_footer();
            }
        });
        #[allow(deprecated)]
        chooser.show();
        *self.chooser.borrow_mut() = Some(chooser);
    }

    fn saving_copy(&self) -> bool {
        self.original.borrow().is_none() || self.w.save_as_new.is_on()
    }

    fn destination(&self) -> PathBuf {
        let stem = self.w.filename.text();
        self.directory
            .borrow()
            .join(format!("{}{}", stem.trim(), self.output.extension()))
    }

    fn update_footer(&self) {
        let w = &self.w;
        w.folder
            .set_label(&format!("Saving to {}", self.directory.borrow().display()));
        let stem = w.filename.text();
        let error = ui::filename_error(&stem);
        // Shipping's `formatRequiresCopy`: another format is always a copy.
        let no_original = self.original.borrow().is_none();
        let format_changed = self
            .output
            .source()
            .is_some_and(|source| source.format != self.output.format());
        let requires_copy = no_original || format_changed;
        if requires_copy && !w.save_as_new.is_on() {
            w.save_as_new.activate_toggle_quietly(true);
        }
        w.save_as_new
            .set_sensitive(!requires_copy && !self.saving.get());
        if let Some(row) = w.save_as_new.parent() {
            row.set_tooltip_text(Some(if format_changed {
                "Changing formats always creates a new file"
            } else if no_original {
                "No saved original file is available"
            } else {
                "Save as a new file and leave the original untouched"
            }));
        }
        w.change_folder.set_sensitive(!self.saving.get());
        // Shipping keeps Cancel and Show in Folder's space as hidden
        // placeholders so the actions never shift.
        let saving = self.saving.get();
        let saved = self.saved.borrow().as_ref().map(|(_, print)| print.clone());
        let already_saved = !saving && saved.as_deref() == Some(self.fingerprint().as_str());
        for (button, shown) in [
            (&w.cancel, saving),
            (&w.show_in_folder, saved.is_some() && !saving),
            (&w.copy_file, saved.is_some() && !saving),
        ] {
            button.set_child_visible(shown);
            button.set_sensitive(shown);
            button.set_can_target(shown);
            button.set_focusable(shown);
        }
        let valid = self.presented.borrow().as_ref().is_some_and(|p| {
            self.output
                .specs(p.edit.trim_start_ms, p.trim_end_opt())
                .is_some()
        });
        w.save.set_sensitive(
            error.is_none()
                && !already_saved
                && valid
                && !self.busy.get()
                && self.pending_apply.borrow().is_none(),
        );
        match error {
            Some(error) => self.notify(error, true),
            None if !valid && self.presented.borrow().is_some() => {
                self.notify(ui::MAXIMUM_SIZE_ERROR, true)
            }
            // Clear validation errors once the inputs are valid again.
            None if self.w.status.label() == ui::FILENAME_ERROR
                || self.w.status.label() == ui::MAXIMUM_SIZE_ERROR =>
            {
                self.notify("", false)
            }
            None => {}
        }
    }

    fn save(&self) {
        let Some(export) = self
            .presented
            .borrow()
            .as_ref()
            .map(|presented| presented.save_export.clone())
        else {
            return;
        };
        if let Some(cancel) = self.playing.borrow_mut().take() {
            cancel.cancel();
        }
        if self.output.format() == VideoFormat::WebM {
            self.notify(ui::WEBM_EXPORT_ERROR, true);
            return;
        }
        self.cancel_estimate();
        self.busy.set(true);
        self.saving.set(true);
        self.update_footer();
        self.notify(
            ui::export_stage_label(captures_media::ExportStage::Preparing),
            false,
        );
        let cancel = CancelToken::default();
        *self.export_cancel.borrow_mut() = Some(cancel.clone());
        self.w.progress.set_fraction(0.);
        self.w.progress.set_visible(true);
        let destination = self.destination();
        let _ = self.jobs.send(if self.saving_copy() {
            Job::Save(
                RecordingSaveRequest {
                    destination,
                    export,
                },
                cancel,
            )
        } else {
            Job::Replace(destination, cancel)
        });
    }

    fn notify(&self, text: &str, error: bool) {
        self.w.status.set_label(text);
        self.w
            .status
            .update_property(&[gtk::accessible::Property::Label(text)]);
        set_class(&self.w.status, "error", error);
        // Progress stays subtle; only a toast is a success.
        set_class(&self.w.status, "success", false);
    }

    /// The crop box over the uncropped source, when both are ready: shipping
    /// plays and previews the source under its crop layer.
    fn crop_view(&self) -> Option<(CropRect, gdk::Texture)> {
        let crop = self.output.crop_shown()?;
        if self.playing.borrow().is_some() {
            return None;
        }
        let texture = self.source_frame.borrow().as_ref()?.1.clone();
        Some((crop, texture))
    }

    /// Where the preview draws a texture: fitted inside its padding, or at
    /// the zoom's scale, centered when smaller than the viewport and scrolled
    /// within its padding when larger.
    fn image_rect(&self, texture: &gdk::Texture, width: f32, height: f32) -> graphene::Rect {
        let pad = 12.;
        let (tw, th) = (texture.width() as f32, texture.height() as f32);
        let Some(zoom) = self.zoom.get() else {
            let scale = ((width - 2. * pad) / tw)
                .min((height - 2. * pad) / th)
                .max(0.01);
            let (dw, dh) = (tw * scale, th * scale);
            return graphene::Rect::new((width - dw) / 2., (height - dh) / 2., dw, dh);
        };
        let (dw, dh) = (tw * zoom as f32, th * zoom as f32);
        let (sx, sy) = clamp_preview_scroll(self.preview_scroll.get(), (dw, dh), (width, height));
        graphene::Rect::new(
            ((width - dw) / 2.).max(pad) - sx,
            ((height - dh) / 2.).max(pad) - sy,
            dw,
            dh,
        )
    }

    /// The eight crop handle points, in preview points, for the current
    /// preview size (corners first, as the hit test prefers them).
    fn crop_points(&self) -> Option<[(CropDragHandle, f64, f64); 8]> {
        let (crop, texture) = self.crop_view()?;
        let preview = &self.w.preview;
        let image = self.image_rect(&texture, preview.width() as f32, preview.height() as f32);
        let scale = f64::from(image.width()) / f64::from(texture.width().max(1));
        let left = f64::from(image.x()) + f64::from(crop.x) * scale;
        let top = f64::from(image.y()) + f64::from(crop.y) * scale;
        let right = left + f64::from(crop.width) * scale;
        let bottom = top + f64::from(crop.height) * scale;
        let (cx, cy) = ((left + right) / 2., (top + bottom) / 2.);
        use CropDragHandle::*;
        Some([
            (NorthWest, left, top),
            (NorthEast, right, top),
            (SouthEast, right, bottom),
            (SouthWest, left, bottom),
            (North, cx, top),
            (East, right, cy),
            (South, cx, bottom),
            (West, left, cy),
        ])
    }

    /// The crop handle (or the box itself) under a preview point.
    fn crop_handle_at(&self, x: f64, y: f64) -> Option<CropDragHandle> {
        let points = self.crop_points()?;
        let near = points
            .iter()
            .find(|(_, hx, hy)| (x - hx).abs() <= 8. && (y - hy).abs() <= 8.)
            .map(|(handle, _, _)| *handle);
        let (_, left, top) = points[0];
        let (_, right, bottom) = points[2];
        near.or_else(|| {
            (x >= left && x <= right && y >= top && y <= bottom).then_some(CropDragHandle::Move)
        })
    }

    fn draw_preview(&self, snapshot: &gtk::Snapshot, width: f32, height: f32) {
        let t = self.tokens.get();
        let light = t.rgba("text").red() < 0.5;
        snapshot.append_color(
            &t.rgba(if light { "surface-sunken" } else { "n-1" }),
            &graphene::Rect::new(0., 0., width, height),
        );
        let crop_view = self.crop_view();
        let comparing = self.compare_visible();
        let compare_fresh = comparing
            && self
                .presented
                .borrow()
                .as_ref()
                .is_some_and(|p| self.compare_revision.get() == Some(p.revision));
        let before = compare_fresh
            .then(|| self.compare_before.borrow().clone())
            .flatten();
        let Some(texture) = crop_view
            .as_ref()
            .map(|(_, texture)| texture.clone())
            .or(before)
            .or_else(|| self.frame.borrow().clone())
        else {
            return;
        };
        let bounds = self.image_rect(&texture, width, height);
        let (dw, dh) = (bounds.width(), bounds.height());
        let scale = dw / texture.width() as f32;
        snapshot.push_clip(&graphene::Rect::new(0., 0., width, height));
        let rounded = gsk::RoundedRect::from_rect(bounds, t.number("r-md"));
        snapshot.push_rounded_clip(&rounded);
        snapshot.append_texture(&texture, &bounds);
        snapshot.pop();
        snapshot.append_border(&rounded, &[1.; 4], &[t.rgba("border"); 4]);
        let drawn = (bounds.x(), bounds.y(), dw, dh);
        if self.image_bounds.replace(drawn) != drawn {
            // Play follows the media's corner.
            self.w.viewport.queue_allocate();
        }
        if let Some((crop, _)) = crop_view {
            self.draw_crop(snapshot, &bounds, scale, crop);
        } else if comparing {
            self.draw_compare(snapshot, &bounds, compare_fresh);
        }
        snapshot.pop();
    }

    /// The After encode right of the divider, the divider, and the veil
    /// while a new comparison encodes (shipping `is-cover`).
    fn draw_compare(&self, snapshot: &gtk::Snapshot, bounds: &graphene::Rect, fresh: bool) {
        let t = self.tokens.get();
        if fresh && let Some(after) = self.compare.texture.borrow().as_ref() {
            let x = bounds.x() + bounds.width() * self.compare.split.get() as f32;
            snapshot.push_clip(&graphene::Rect::new(
                x,
                bounds.y(),
                bounds.x() + bounds.width() - x,
                bounds.height(),
            ));
            snapshot.append_texture(after, bounds);
            snapshot.pop();
            snapshot.append_color(
                &gdk::RGBA::new(0., 0., 0., 0.35),
                &graphene::Rect::new(x - 2., bounds.y(), 4., bounds.height()),
            );
            snapshot.append_color(
                &t.rgba("glass-text"),
                &graphene::Rect::new(x - 1., bounds.y(), 2., bounds.height()),
            );
        }
        if self.compare_pending.get() {
            snapshot.append_color(&t.rgba("glass-veil"), bounds);
        }
    }

    /// Shipping `.editor-crop-layer`: dims, the accent box, its size badge
    /// and eight handles, as retained nodes over the source texture.
    fn draw_crop(
        &self,
        snapshot: &gtk::Snapshot,
        image: &graphene::Rect,
        scale: f32,
        crop: CropRect,
    ) {
        let t = self.tokens.get();
        let accent = t.rgba("theme-accent");
        let ink = t.rgba("theme-accent-ink");
        let rect = graphene::Rect::new(
            image.x() + crop.x as f32 * scale,
            image.y() + crop.y as f32 * scale,
            crop.width as f32 * scale,
            crop.height as f32 * scale,
        );
        let dim = gdk::RGBA::new(3. / 255., 4. / 255., 6. / 255., 0.62);
        let (l, r) = (rect.x(), rect.x() + rect.width());
        let (top, bottom) = (rect.y(), rect.y() + rect.height());
        let (il, ir) = (image.x(), image.x() + image.width());
        let (it, ib) = (image.y(), image.y() + image.height());
        for dimmed in [
            graphene::Rect::new(il, it, ir - il, top - it),
            graphene::Rect::new(il, bottom, ir - il, ib - bottom),
            graphene::Rect::new(il, top, l - il, bottom - top),
            graphene::Rect::new(r, top, ir - r, bottom - top),
        ] {
            if dimmed.width() > 0. && dimmed.height() > 0. {
                snapshot.append_color(&dim, &dimmed);
            }
        }
        let outer = graphene::Rect::new(l - 1.5, top - 1.5, rect.width() + 3., rect.height() + 3.);
        snapshot.append_border(
            &gsk::RoundedRect::from_rect(outer, 0.),
            &[1.; 4],
            &[gdk::RGBA::new(0., 0., 0., 0.6); 4],
        );
        snapshot.append_border(
            &gsk::RoundedRect::from_rect(rect, 0.),
            &[1.5; 4],
            &[accent; 4],
        );
        // The size badge, centered at the box's top.
        let layout = self
            .w
            .preview
            .create_pango_layout(Some(&format!("{} × {}", crop.width, crop.height)));
        let mut font = gtk::pango::FontDescription::new();
        font.set_weight(gtk::pango::Weight::Semibold);
        font.set_absolute_size(f64::from(t.number("text-2xs")) * f64::from(gtk::pango::SCALE));
        layout.set_font_description(Some(&font));
        let (_, logical) = layout.pixel_extents();
        let (bw, bh) = (logical.width() as f32 + 16., logical.height() as f32 + 6.);
        let badge = graphene::Rect::new(l + (rect.width() - bw) / 2., top + 8., bw, bh);
        let rounded = gsk::RoundedRect::from_rect(badge, t.number("r-xs"));
        snapshot.push_rounded_clip(&rounded);
        snapshot.append_color(&accent, &badge);
        snapshot.pop();
        snapshot.save();
        snapshot.translate(&graphene::Point::new(badge.x() + 8., badge.y() + 3.));
        snapshot.append_layout(&layout, &ink);
        snapshot.restore();
        let (cx, cy) = ((l + r) / 2., (top + bottom) / 2.);
        for (hx, hy) in [
            (l, top),
            (cx, top),
            (r, top),
            (r, cy),
            (r, bottom),
            (cx, bottom),
            (l, bottom),
            (l, cy),
        ] {
            let handle =
                gsk::RoundedRect::from_rect(graphene::Rect::new(hx - 5.5, hy - 5.5, 11., 11.), 3.);
            snapshot.push_rounded_clip(&handle);
            snapshot.append_color(&accent, handle.bounds());
            snapshot.pop();
            snapshot.append_border(&handle, &[2.; 4], &[ink; 4]);
        }
    }

    fn draw_ruler(&self, snapshot: &gtk::Snapshot, width: f32, height: f32) {
        let t = self.tokens.get();
        let (left, track_width) = self.track_rect();
        let (left, track_width) = (left as f32, track_width as f32);
        let vp = self.timeline_viewport.get();
        let ticks = timeline_ticks(vp, f64::from(track_width));
        let muted = t.rgba("text-muted");
        let major_tick = gdk::RGBA::new(muted.red(), muted.green(), muted.blue(), 0.45);
        let minor_tick = gdk::RGBA::new(muted.red(), muted.green(), muted.blue(), 0.24);
        let mut font = gtk::pango::FontDescription::new();
        font.set_absolute_size(10. * f64::from(gtk::pango::SCALE));
        let attrs = gtk::pango::AttrList::new();
        attrs.insert(gtk::pango::AttrFontFeatures::new("tnum=1"));
        for tick in ticks {
            let tx = (left + tick.ratio as f32 * track_width).round();
            let tick_h = if tick.major { 5. } else { 3. };
            snapshot.append_color(
                if tick.major { &major_tick } else { &minor_tick },
                &graphene::Rect::new(tx - 0.5, height - tick_h, 1., tick_h),
            );
            if let Some(text) = tick.label {
                let layout = self.w.ruler.create_pango_layout(Some(&text));
                layout.set_font_description(Some(&font));
                layout.set_attributes(Some(&attrs));
                let (_, logical) = layout.pixel_extents();
                let lw = logical.width() as f32;
                let lh = logical.height() as f32;
                let lx = (tx - lw / 2.).clamp(left, (width - left - lw).max(left));
                let ly = ((height - 6. - lh) / 2.).max(0.);
                snapshot.save();
                snapshot.translate(&graphene::Point::new(lx, ly));
                snapshot.append_layout(&layout, &muted);
                snapshot.restore();
            }
        }
    }

    fn draw_pan_bar(&self, snapshot: &gtk::Snapshot, _width: f32, height: f32) {
        let t = self.tokens.get();
        let vp = self.timeline_viewport.get();
        if !vp.is_zoomed() {
            return;
        }
        let (left, width, thumb_x, thumb_w) = self.pan_thumb_geometry();
        let (left, width) = (left as f32, width as f32);
        let groove_h = 8.0_f32.min(height - 2.);
        let groove_y = (height - groove_h) / 2.;
        let groove = gsk::RoundedRect::from_rect(
            graphene::Rect::new(left, groove_y, width, groove_h),
            groove_h / 2.,
        );
        snapshot.push_rounded_clip(&groove);
        snapshot.append_color(&t.rgba("surface-sunken"), groove.bounds());
        // Show the active trim window inside the full clip overview.
        let duration = vp.duration_ms.max(1.) as f32;
        let (start, end) = self.trim.get();
        let trim_l = left + (start as f32 / duration) * width;
        let trim_r = left + (end as f32 / duration) * width;
        let accent = t.rgba("theme-accent");
        let trim_tint = gdk::RGBA::new(accent.red(), accent.green(), accent.blue(), 0.24);
        snapshot.append_color(
            &trim_tint,
            &graphene::Rect::new(trim_l, groove_y, (trim_r - trim_l).max(1.), groove_h),
        );
        // Playhead indicator inside the overview bar.
        let head_x = left + (self.playhead.get() as f32 / duration) * width;
        let ink = t.rgba("text");
        snapshot.append_color(
            &ink,
            &graphene::Rect::new(head_x - 0.75, groove_y, 1.5, groove_h),
        );
        snapshot.pop();
        snapshot.append_border(&groove, &[1.; 4], &[t.rgba("border"); 4]);
        // Draggable viewport thumb.
        let thumb_h = 10.0_f32.min(height);
        let thumb_y = (height - thumb_h) / 2.;
        let thumb = gsk::RoundedRect::from_rect(
            graphene::Rect::new(thumb_x as f32, thumb_y, thumb_w as f32, thumb_h),
            thumb_h / 2.,
        );
        let thumb_fill = gdk::RGBA::new(accent.red(), accent.green(), accent.blue(), 0.38);
        let thumb_border = gdk::RGBA::new(accent.red(), accent.green(), accent.blue(), 0.85);
        snapshot.push_rounded_clip(&thumb);
        snapshot.append_color(&thumb_fill, thumb.bounds());
        snapshot.pop();
        snapshot.append_border(&thumb, &[1.; 4], &[thumb_border; 4]);
    }

    fn draw_track(&self, snapshot: &gtk::Snapshot, width: f32, height: f32) {
        let t = self.tokens.get();
        let (left, track_width) = self.track_rect();
        let (left, track_width) = (left as f32, track_width as f32);
        let vp = self.timeline_viewport.get();
        // `.timeline-filmstrip`: inset by `--timeline-inset` on every side.
        let strip = graphene::Rect::new(left, left, track_width, height - 2. * left);
        let rounded = gsk::RoundedRect::from_rect(strip, t.number("r-xs"));
        snapshot.push_rounded_clip(&rounded);
        match self.filmstrip.borrow().clone() {
            Some(texture) => {
                // Stretch/offset the full-source strip to the active viewport so zooming
                // and panning feel immediate even before the zoomed tiles finish decoding.
                let full_w = track_width * (vp.duration_ms / vp.span_ms.max(1.)) as f32;
                let full_x = left - (vp.start_ms / vp.span_ms.max(1.)) as f32 * track_width;
                snapshot.append_texture(
                    &texture,
                    &graphene::Rect::new(full_x, strip.y(), full_w, strip.height()),
                );
            }
            None => snapshot.append_color(&t.rgba("n-6"), &strip),
        }
        if vp.is_zoomed()
            && let Some((z_start, z_span, texture)) = self.zoom_filmstrip.borrow().clone()
        {
            let span = vp.span_ms.max(1.);
            let zx = left + ((z_start as f64 - vp.start_ms) / span) as f32 * track_width;
            let zw = (z_span as f64 / span) as f32 * track_width;
            if zw > 1. {
                snapshot.append_texture(
                    &texture,
                    &graphene::Rect::new(zx, strip.y(), zw, strip.height()),
                );
            }
        }
        snapshot.pop();
        let x = |time: f64| {
            let ratio = vp.ratio_of(time).unwrap_or(0.) as f32;
            left + ratio * track_width
        };
        let (start, end) = self.trim.get();
        // `.timeline-excluded`: a canvas-tinted veil outside the trim.
        let canvas = t.rgba("surface-canvas");
        let dark = canvas.red() + canvas.green() + canvas.blue() < 1.5;
        let veil = if dark {
            gdk::RGBA::new(5. / 255., 6. / 255., 8. / 255., 0.66)
        } else {
            gdk::RGBA::new(245. / 255., 245. / 255., 247. / 255., 0.76)
        };
        let total_w = width.max(left * 2. + track_width);
        let left_veil_w = x(start).clamp(0., total_w);
        if left_veil_w > 0. {
            snapshot.append_color(&veil, &graphene::Rect::new(0., 0., left_veil_w, height));
        }
        let right = x(end).clamp(0., total_w);
        if total_w > right {
            snapshot.append_color(
                &veil,
                &graphene::Rect::new(right, 0., total_w - right, height),
            );
        }
        // `.timeline-playhead`: a 2 px text-colour line with a rounded tab.
        let head = x(self.playhead.get() as f64);
        if head >= left - 6. && head <= left + track_width + 6. {
            let ink = t.rgba("text");
            snapshot.append_color(&ink, &graphene::Rect::new(head - 1., 0., 2., height));
            let tab = gsk::RoundedRect::new(
                graphene::Rect::new(head - 5., 0., 10., 6.),
                graphene::Size::new(3., 3.),
                graphene::Size::new(3., 3.),
                graphene::Size::new(1., 1.),
                graphene::Size::new(1., 1.),
            );
            snapshot.push_rounded_clip(&tab);
            snapshot.append_color(&ink, tab.bounds());
            snapshot.pop();
        }
    }
}

/// Edge handles move one axis; corners announce their horizontal edge.
/// A zoomed preview's scroll offset, kept within the media and its 12 px padding.
fn clamp_preview_scroll(scroll: (f32, f32), media: (f32, f32), view: (f32, f32)) -> (f32, f32) {
    let clamp = |scroll: f32, media: f32, view: f32| scroll.clamp(0., (media + 24. - view).max(0.));
    (
        clamp(scroll.0, media.0, view.0),
        clamp(scroll.1, media.1, view.1),
    )
}

fn crop_handle_vertical(kind: CropDragHandle) -> bool {
    matches!(kind, CropDragHandle::North | CropDragHandle::South)
}

/// The source-pixel edge a crop handle's slider reports.
fn crop_edge(kind: CropDragHandle, crop: CropRect) -> f64 {
    use CropDragHandle::*;
    f64::from(match kind {
        North => crop.y,
        South => crop.y + crop.height,
        West | NorthWest | SouthWest => crop.x,
        _ => crop.x + crop.width,
    })
}
