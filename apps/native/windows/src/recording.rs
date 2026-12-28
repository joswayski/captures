//! Retained recording preview, timeline, crop, comparison and save footer, backed by
//! the shared media session, with MP4/GIF output selection. This is
//! an opt-in workbench, not the shipping editor.
use std::cell::RefCell;
use std::path::PathBuf;

use captures_app::editor_viewport;
use captures_app::recording_editor::RecordingSaveRequest;
use captures_app::recording_editor_ui as ui;
use captures_media::{CancelToken, CropDragHandle};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectComposition::*;
use windows::Win32::Graphics::Gdi::ValidateRect;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::*;
use windows_numerics::Matrix3x2;

use crate::gfx::{self, Gfx, Style};
use crate::scene::Rect;
use crate::textfield::{self, Change, Key, TextField};
use crate::tokens::Tokens;
use crate::{Options, appearance};

mod compare;
mod crop;
mod menu;
mod output;
mod preview;
mod timeline;
mod tips;
mod worker;
use output::Output;
use preview::Preview;
use timeline::Timeline;
use tips::Tips;
use worker::{Job, Outcome, Presented, Worker};
pub(crate) use worker::{tool_paths, toolchain};

pub const SIZE: (f32, f32) = (1280., 840.);
const WM_OUTCOME: u32 = WM_APP + 31;
const WM_WAKE: u32 = WM_APP + 32;
const WM_FRAME: u32 = WM_APP + 33;
const WM_MOUSELEAVE: u32 = 0x02A3;
const OUTPUT_TIMER: usize = 42;
const COMPARE_TIMER: usize = 43;
/// After `release_surfaces`: frees what the compositor still held then.
const RELEASE_TIMER: usize = 46;
const ZOOM_STRIP_TIMER: usize = 47;

thread_local! {
    static WINDOWS: RefCell<Vec<Recording>> = const { RefCell::new(Vec::new()) };
}

pub fn windows() -> Vec<HWND> {
    WINDOWS.with(|w| w.borrow().iter().map(|w| w.hwnd).collect())
}

pub fn exists() -> bool {
    WINDOWS.with(|w| w.try_borrow().map_or(true, |w| !w.is_empty()))
}

/// The History artifacts open in recording editors, for mini-preview "In
/// editor" presence and update restarts.
pub fn ids() -> Vec<String> {
    WINDOWS.with(|w| {
        w.try_borrow()
            .map(|w| {
                w.iter()
                    .filter(|w| !w.closing)
                    .map(|w| w.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    })
}

/// Whether [`ids`] would return any, without collecting them.
pub fn has_ids() -> bool {
    WINDOWS.with(|w| w.try_borrow().is_ok_and(|w| w.iter().any(|w| !w.closing)))
}

/// Each open recording editor's artifact and window, for an update restart.
pub fn handles() -> Vec<(String, HWND)> {
    WINDOWS.with(|w| {
        w.try_borrow()
            .map(|w| {
                w.iter()
                    .filter(|w| !w.closing)
                    .map(|w| (w.id.clone(), w.hwnd))
                    .collect()
            })
            .unwrap_or_default()
    })
}

pub fn with_recording<R>(hwnd: HWND, f: impl FnOnce(&mut Recording) -> R) -> Option<R> {
    WINDOWS.with(|w| {
        let mut windows = w.try_borrow_mut().ok()?;
        let window = windows.iter_mut().find(|w| w.hwnd == hwnd)?;
        let result = f(window);
        if (window.pick_folder || window.dirty.iter().any(|&dirty| dirty)) && !window.woken {
            window.woken = true;
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_WAKE, WPARAM(0), LPARAM(0));
            }
        }
        Some(result)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    Filename,
    Format,
    Change,
    Copy,
    Cancel,
    /// After a save, copies the saved file itself, in Cancel's place.
    CopyFile,
    Reveal,
    Save,
    Play,
    PlaybackSpeed,
    Loop,
    Fit,
    Actual,
    TrimStart,
    TrimEnd,
    StepBack,
    StepForward,
    TimelineZoomOut,
    TimelineZoomReset,
    TimelineZoomIn,
    Resolution,
    Width,
    Height,
    Fps,
    GifWidth,
    QualityMode,
    Quality,
    MaximumSize,
    MaximumUnit,
    System,
    SystemVolume,
    Microphone,
    MicrophoneVolume,
    Mono,
    Crop,
    CropLock,
    CropX,
    CropY,
    CropWidth,
    CropHeight,
    CropHandle(CropDragHandle),
    CompareSplit,
    CompareHide,
    CompareShow,
}

pub const TARGETS: [Target; 51] = [
    Target::PlaybackSpeed,
    Target::Loop,
    Target::Fit,
    Target::Actual,
    Target::Play,
    Target::CompareSplit,
    Target::CompareHide,
    Target::CropHandle(CropDragHandle::North),
    Target::CropHandle(CropDragHandle::NorthEast),
    Target::CropHandle(CropDragHandle::East),
    Target::CropHandle(CropDragHandle::SouthEast),
    Target::CropHandle(CropDragHandle::South),
    Target::CropHandle(CropDragHandle::SouthWest),
    Target::CropHandle(CropDragHandle::West),
    Target::CropHandle(CropDragHandle::NorthWest),
    Target::TrimStart,
    Target::TrimEnd,
    Target::StepBack,
    Target::StepForward,
    Target::TimelineZoomOut,
    Target::TimelineZoomReset,
    Target::TimelineZoomIn,
    Target::Fps,
    Target::GifWidth,
    Target::Crop,
    Target::CropX,
    Target::CropY,
    Target::CropWidth,
    Target::CropHeight,
    Target::CropLock,
    Target::Resolution,
    Target::Width,
    Target::Height,
    Target::QualityMode,
    Target::Quality,
    Target::CompareShow,
    Target::MaximumSize,
    Target::MaximumUnit,
    Target::System,
    Target::SystemVolume,
    Target::Microphone,
    Target::MicrophoneVolume,
    Target::Mono,
    Target::Change,
    Target::Filename,
    Target::Format,
    Target::Copy,
    Target::Cancel,
    Target::CopyFile,
    Target::Reveal,
    Target::Save,
];

impl Target {
    pub fn label(self) -> &'static str {
        match self {
            Self::Filename => "Saved filename",
            Self::Format => "Format",
            Self::Change => "Change save location",
            Self::Copy => "Save as new file",
            Self::Cancel => "Cancel",
            Self::CopyFile => "Copy",
            Self::Reveal => "Show in Folder",
            Self::Save => "Save",
            Self::Play => "Play preview",
            Self::PlaybackSpeed => "Playback speed",
            Self::Loop => "Loop preview",
            Self::Fit => "Fit",
            Self::Actual => "100%",
            Self::TrimStart => "Trim start",
            Self::TrimEnd => "Trim end",
            Self::StepBack => "Previous frame",
            Self::StepForward => "Next frame",
            Self::TimelineZoomOut => "Zoom out timeline",
            Self::TimelineZoomReset => "Reset timeline zoom",
            Self::TimelineZoomIn => "Zoom in timeline",
            Self::Resolution => "Output resolution",
            Self::Width => "Output width",
            Self::Height => "Output height",
            Self::Fps => "GIF frame rate",
            Self::GifWidth => "GIF maximum width",
            Self::QualityMode => "Save quality",
            Self::Quality => "Compression quality",
            Self::MaximumSize => "Maximum file size",
            Self::MaximumUnit => "File size unit",
            Self::System => "System audio",
            Self::SystemVolume => "System audio volume",
            Self::Microphone => "Microphone",
            Self::MicrophoneVolume => "Microphone volume",
            Self::Mono => "Convert to mono",
            Self::Crop => "Crop recording",
            Self::CropLock => "Lock aspect ratio",
            Self::CropX => "Crop X",
            Self::CropY => "Crop Y",
            Self::CropWidth => "Crop width",
            Self::CropHeight => "Crop height",
            Self::CropHandle(handle) => crop::handle_label(handle),
            Self::CompareSplit => captures_app::compression_compare::RANGE_LABEL,
            Self::CompareHide => captures_app::compression_compare::DISMISS_LABEL,
            Self::CompareShow => captures_app::compression_compare::SHOW,
        }
    }

    fn is_preview(self) -> bool {
        matches!(
            self,
            Self::Play | Self::PlaybackSpeed | Self::Loop | Self::Fit | Self::Actual
        )
    }

    fn is_timeline_tool(self) -> bool {
        matches!(
            self,
            Self::StepBack
                | Self::StepForward
                | Self::TimelineZoomOut
                | Self::TimelineZoomReset
                | Self::TimelineZoomIn
        )
    }

    fn scrolls(self) -> bool {
        self.is_preview()
            || self.is_timeline_tool()
            || matches!(self, Self::TrimStart | Self::TrimEnd | Self::CropHandle(_))
            || matches!(
                self,
                Self::CompareSplit | Self::CompareHide | Self::CompareShow
            )
            || (self.is_output() && self != Self::Format)
    }
}

#[derive(Clone, Copy)]
pub enum Event {
    Focus(Target),
    Value,
    Copy,
    Status,
    Structure,
    Toggle(Target),
    Name(Target),
    Range(Target),
    OutputValue(Target),
    Expanded(Target),
}

// Each control and the caret has its own retained surface. A progress tick
// never redraws the window, filename or header; a caret blink never wakes it.
const BACK: usize = 0;
const FOOTER: usize = 1;
const STATUS: usize = 2;
const PROGRESS: usize = 3;
const CARET: usize = 4;
const PREVIEW: usize = 5;
const TIMELINE: usize = 6;
const OUTPUT: usize = 7;
const CONTROL_START: usize = 8;
const MENU: usize = CONTROL_START + TARGETS.len();
/// Tooltips, above everything else (`tips.rs`).
const TOOLTIP: usize = MENU + 1;
const COUNT: usize = TOOLTIP + 1;

struct Layer {
    visual: IDCompositionVisual3,
    surface: Option<(IDCompositionSurface, (u32, u32))>,
}

pub struct Recording {
    pub hwnd: HWND,
    id: String,
    g: Gfx,
    t: Tokens,
    options: Options,
    _target: Option<IDCompositionTarget>,
    layers: Vec<Layer>,
    dirty: [bool; COUNT],
    pub woken: bool,
    pub scale: f32,
    pub width: f32,
    pub height: f32,
    page_scroll: f32,
    rects: [Rect; COUNT],
    worker: Worker,
    presented: Option<Presented>,
    preview: Preview,
    timeline: Timeline,
    output: Output,
    compare: compare::Compare,
    crop_drag: Option<crop::Drag>,
    menu: Option<menu::Menu>,
    pub filename: TextField,
    pub directory: PathBuf,
    source_directory: PathBuf,
    source_stem: String,
    pub make_copy: bool,
    pub focus: Option<Target>,
    focus_visible: bool,
    hover: Option<Target>,
    tips: Tips,
    pressed: Option<Target>,
    dragging: bool,
    tracking: bool,
    high_surrogate: Option<u16>,
    pub status: String,
    pub error: bool,
    loading: bool,
    pub saving: bool,
    /// The running save replaces the original, so the session rebases when
    /// it finishes and is busy until then.
    replacing: bool,
    /// Trim, crop, output or audio changed since Save was clicked.
    edited_during_save: bool,
    progress: u16,
    saved: Option<PathBuf>,
    saved_fingerprint: Option<(PathBuf, bool)>,
    pick_folder: bool,
    closing: bool,
    close_ready: bool,
    /// Minimized or hidden: the layer surfaces and the preview's bitmap
    /// are released until the window shows again.
    released: bool,
    events: Vec<Event>,
}

impl Recording {
    fn new(hwnd: HWND, options: &Options, id: &str, g: Gfx, t: Tokens) -> Result<Self> {
        // A corrupt profile must never silently redirect saves to the real
        // default Captures folder.
        let settings = captures_settings::load(&options.settings_file)
            .map_err(|error| Error::new(E_FAIL, format!("Couldn’t read settings: {error}")))?;
        let mut layers: Vec<Layer> = Vec::new();
        let target = if let Some(dcomp) = &g.dcomp {
            let target = unsafe { dcomp.CreateTargetForHwnd(hwnd, true)? };
            for index in 0..COUNT {
                let visual: IDCompositionVisual3 = unsafe { dcomp.CreateVisual()?.cast()? };
                unsafe {
                    if index == BACK {
                        target.SetRoot(&visual)?;
                    } else if index != CARET {
                        // With no reference, false inserts above all siblings:
                        // controls must paint over the opaque footer band.
                        layers[BACK].visual.AddVisual(
                            &visual,
                            false,
                            None::<&IDCompositionVisual>,
                        )?;
                    }
                }
                layers.push(Layer {
                    visual,
                    surface: None,
                });
            }
            // The caret sits above the opaque filename surface, not beneath it.
            unsafe {
                layers[BACK].visual.AddVisual(
                    &layers[CARET].visual,
                    false,
                    None::<&IDCompositionVisual>,
                )?;
            }
            Some(target)
        } else {
            None
        };
        let directory = PathBuf::from(&settings.output_directory);
        let worker = Worker::start(
            hwnd,
            options
                .history_root
                .clone()
                .unwrap_or_else(captures_app::default_history_root),
            id.into(),
            directory.clone(),
            settings.recording.clone(),
        )
        .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
        Ok(Self {
            hwnd,
            id: id.into(),
            g,
            t,
            options: options.clone(),
            _target: target,
            layers,
            dirty: [true; COUNT],
            woken: false,
            scale: unsafe { GetDpiForWindow(hwnd) } as f32 / 96.,
            width: SIZE.0,
            height: SIZE.1,
            page_scroll: 0.,
            rects: [Rect::default(); COUNT],
            worker,
            presented: None,
            preview: Preview::default(),
            timeline: Timeline::default(),
            output: Output::new(&settings.recording),
            compare: compare::Compare::default(),
            crop_drag: None,
            menu: None,
            filename: TextField::new(Style::Option, ""),
            directory,
            source_directory: PathBuf::new(),
            source_stem: String::new(),
            make_copy: false,
            focus: None,
            focus_visible: false,
            hover: None,
            tips: Tips::default(),
            pressed: None,
            dragging: false,
            tracking: false,
            high_surrogate: None,
            status: String::new(),
            error: false,
            loading: true,
            saving: false,
            replacing: false,
            edited_during_save: false,
            progress: 0,
            saved: None,
            saved_fingerprint: None,
            pick_folder: false,
            closing: false,
            close_ready: false,
            released: false,
            events: Vec::new(),
        })
    }

    pub fn title(&self) -> &'static str {
        self.presented
            .as_ref()
            .map_or(ui::TITLE_RECORDING, |p| ui::title(&p.mime_type))
    }

    pub fn warning(&self) -> Option<String> {
        self.presented
            .as_ref()
            .and_then(|p| ui::dropped_frames_warning(p.dropped_frames))
    }

    pub fn title_rect(&self) -> Rect {
        let width = (self.width - 2. * self.t.n("s-8")).min(1220.);
        Rect::new(
            (self.width - width) / 2.,
            self.t.n("s-8") - self.page_scroll,
            width,
            // Aperture header uses `--text-xl` h1 at `--leading-tight`.
            self.t.n("text-xl") * self.t.n("leading-tight"),
        )
    }

    pub fn warning_rect(&self) -> Rect {
        let title = self.title_rect();
        let height = self
            .warning()
            .and_then(|warning| {
                self.g
                    .text(
                        &self.t,
                        Style::RowDescription,
                        &warning,
                        title.w - 2. * self.t.n("s-5"),
                    )
                    .ok()
            })
            .map_or(0., |text| text.height + 2. * self.t.n("s-4"));
        Rect::new(
            title.x,
            title.y + title.h + self.t.n("s-6"),
            title.w,
            height,
        )
    }

    pub fn text(&self) -> String {
        String::from_utf16_lossy(self.filename.editor.units())
    }

    fn extension(&self) -> &'static str {
        match self.output.values.format {
            captures_settings::VideoFormat::Gif => "gif",
            captures_settings::VideoFormat::WebM => "webm",
            captures_settings::VideoFormat::Mp4 => "mp4",
        }
    }

    fn format_requires_copy(&self) -> bool {
        self.presented.as_ref().is_some_and(|p| {
            self.output.values.format
                != ui::initial_output_format(&p.mime_type, captures_settings::VideoFormat::Mp4)
        })
    }

    fn source_is_gif(&self) -> bool {
        self.presented
            .as_ref()
            .is_some_and(|p| p.mime_type == "image/gif")
    }

    fn destination(&self) -> PathBuf {
        self.directory
            .join(format!("{}.{}", self.text(), self.extension()))
    }

    pub fn shown(&self, target: Target) -> bool {
        if target.is_output() {
            return self.output_shown(target);
        }
        match target {
            Target::CompareSplit => self.compare_visible() && self.compare.encoded_bytes.is_some(),
            Target::CompareHide => self.compare_visible(),
            Target::CompareShow => self.compresses() && self.compare.dismissed,
            Target::CropHandle(_) => self.crop_shown(),
            Target::Cancel => self.saving,
            Target::Reveal | Target::CopyFile => self.saved.is_some() && !self.saving,
            Target::Play | Target::Loop => self
                .presented
                .as_ref()
                .is_some_and(|p| p.mime_type != "image/gif"),
            Target::PlaybackSpeed => self.presented.is_some(),
            _ => true,
        }
    }

    pub fn enabled(&self, target: Target) -> bool {
        // Play and Save wait for the pending frame decode (`seek_timeline`).
        !(self.timeline.pending && matches!(target, Target::Play | Target::Save))
            && self.enabled_once_decoded(target)
    }

    fn enabled_once_decoded(&self, target: Target) -> bool {
        if self.closing || !self.shown(target) {
            return false;
        }
        if target == Target::Cancel {
            return self.saving;
        }
        if self.loading || self.presented.is_none() || !self.usable_while_saving(target) {
            return false;
        }
        match target {
            Target::CompareSplit => !self.compare.pending && !self.timeline.pending,
            Target::CropX | Target::CropY | Target::CropWidth | Target::CropHeight => {
                self.output.values.crop_on
            }
            Target::SystemVolume => !self.output.values.audio.mute_system_audio,
            Target::MicrophoneVolume => !self.output.values.audio.mute_microphone,
            Target::Play => self.presented.as_ref().is_some_and(|p| p.duration_ms > 0),
            Target::PlaybackSpeed => self.presented.as_ref().is_some_and(|p| p.duration_ms > 0),
            Target::TrimStart | Target::TrimEnd | Target::StepBack | Target::StepForward => {
                self.presented.as_ref().is_some_and(|p| p.duration_ms > 0)
            }
            Target::TimelineZoomOut | Target::TimelineZoomReset => {
                self.timeline.viewport.is_zoomed()
            }
            Target::TimelineZoomIn => {
                self.presented.as_ref().is_some_and(|p| p.duration_ms > 0)
                    && self.timeline.viewport.can_zoom_in()
            }
            Target::Save => {
                self.saved_fingerprint.as_ref() != Some(&(self.destination(), self.make_copy))
                    && self.presented.as_ref().is_some_and(|p| {
                        let (edit, export) = self.output.values.specs(
                            p.width,
                            p.height,
                            p.edit.clone(),
                            p.export.clone(),
                        );
                        edit == p.edit && export == p.export
                    })
            }
            Target::Copy => {
                self.presented
                    .as_ref()
                    .is_some_and(|p| p.original.is_some())
                    && !self.format_requires_copy()
            }
            _ => true,
        }
    }

    /// Each scrub or trim-handle step decodes a frame, and Play and Save
    /// refuse while that decode is pending. Keep their look steady for the
    /// whole timeline drag instead of dimming them per step: `enabled` still
    /// refuses them, and the release redraws them (`end_timeline_drag`).
    fn steady_while_dragging(&self, target: Target) -> bool {
        matches!(target, Target::Play | Target::Save)
            && (self.timeline.scrubbing || self.timeline.drag.is_some())
            && self.enabled_once_decoded(target)
    }

    /// As in Tauri, a save disables only its own row: the filename, folder,
    /// format, copy switch and a second Save. A new-file save exports from
    /// its own session, so editing, playback and comparison carry on. Replace
    /// original holds the session and then rebases it onto the saved file,
    /// which already contains these edits and starts over from defaults, so
    /// an edit made meanwhile could not apply; only viewing stays available.
    fn usable_while_saving(&self, target: Target) -> bool {
        if !self.saving {
            return true;
        }
        match target {
            Target::Filename | Target::Change | Target::Format | Target::Copy | Target::Save => {
                false
            }
            Target::Fit | Target::Actual | Target::Loop | Target::PlaybackSpeed => true,
            _ => !self.replacing,
        }
    }

    pub fn target_rect(&self, target: Target) -> Rect {
        self.rects[slot(target)]
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Target> {
        // The format trigger occupies the trailing part of the filename field.
        if self.shown(Target::Format) && self.target_rect(Target::Format).contains(x, y) {
            return Some(Target::Format);
        }
        if let Some(handle) = self.crop_hit(x, y) {
            return (handle != CropDragHandle::Move).then_some(Target::CropHandle(handle));
        }
        if self.compare_visible() && self.page_visible_rect(self.preview_view()).contains(x, y) {
            for t in [Target::CompareHide, Target::CompareSplit] {
                if self.shown(t) && self.target_rect(t).contains(x, y) {
                    return Some(t);
                }
            }
            if self.shown(Target::Play) && self.target_rect(Target::Play).contains(x, y) {
                return Some(Target::Play);
            }
            if self.preview_media().contains(x, y) {
                return None;
            }
        }
        if self.shown(Target::Play)
            && y < self.rects[FOOTER].y
            && self.preview_view().contains(x, y)
            && self.preview_media().contains(x, y)
        {
            return Some(Target::Play);
        }
        TARGETS.into_iter().find(|&t| {
            t != Target::Play
                && self.shown(t)
                && (!t.scrolls() || y < self.rects[FOOTER].y)
                && self.target_rect(t).contains(x, y)
        })
    }

    fn page_scroll_max(&self) -> f32 {
        let timeline = self.rects[OUTPUT];
        (timeline.y + timeline.h + self.page_scroll + self.t.n("s-6") - self.rects[FOOTER].y)
            .max(0.)
    }

    fn scroll_page(&mut self, delta: f32) {
        let next = (self.page_scroll + delta).clamp(0., self.page_scroll_max());
        if next != self.page_scroll {
            self.page_scroll = next;
            let _ = self.layout();
        }
    }

    /// Viewport clipping shared by live composition, screenshots and UIA.
    pub fn visible_target_rect(&self, target: Target) -> Rect {
        let r = if matches!(
            target,
            Target::Play | Target::CropHandle(_) | Target::CompareHide | Target::CompareSplit
        ) {
            self.preview_control_clip(target)
        } else {
            self.target_rect(target)
        };
        if !target.scrolls() {
            return r;
        }
        self.page_visible_rect(r)
    }

    pub fn page_visible_rect(&self, r: Rect) -> Rect {
        let y = r.y.max(0.);
        Rect::new(
            r.x,
            y,
            r.w,
            ((r.y + r.h).min(self.rects[FOOTER].y) - y).max(0.),
        )
    }

    fn content_clip(&self, index: usize) -> Option<Rect> {
        if index != PREVIEW
            && index != TIMELINE
            && index != OUTPUT
            && !(index == CARET && self.focus.is_some_and(Target::is_number))
            && !((CONTROL_START..MENU).contains(&index) && TARGETS[index - CONTROL_START].scrolls())
        {
            return None;
        }
        let r = if index == slot(Target::Play)
            || ((CONTROL_START..MENU).contains(&index)
                && matches!(
                    TARGETS[index - CONTROL_START],
                    Target::CropHandle(_) | Target::CompareHide | Target::CompareSplit
                )) {
            self.preview_view()
        } else {
            Rect::new(0., 0., self.width, self.rects[FOOTER].y)
        };
        Some(self.page_visible_rect(r))
    }

    fn layout(&mut self) -> Result<()> {
        let (w, h) = (self.width, self.height);
        let n = |name| self.t.n(name);
        let compact = w <= 820.;
        let footer_h = if compact { 116. } else { 76. };
        let y = h - footer_h;
        self.rects[BACK] = Rect::new(0., 0., w, h);
        self.rects[FOOTER] = Rect::new(0., y, w, footer_h);
        self.rects[PROGRESS] = Rect::new(0., y, w, 3.);
        let pad = if compact { n("s-6") } else { n("s-7") };
        let gap = if compact { n("s-5") } else { n("s-6") };
        let copy_w = 32.
            + n("s-3")
            + self
                .g
                .text(&self.t, Style::Control, Target::Copy.label(), 500.)?
                .width;
        let filename_w = if compact {
            (w - 2. * pad - gap - copy_w).max(120.)
        } else {
            (w - 2. * pad - 2. * gap - copy_w - 340.).clamp(280., 420.)
        };
        let total = filename_w + gap + copy_w + if compact { 0. } else { gap + 340. };
        let x = if compact { pad } else { (w - total) / 2. };
        let field_y = y + n("s-4") + 16. + n("s-2");
        self.rects[slot(Target::Filename)] = Rect::new(x, field_y, filename_w, n("h-md"));
        self.rects[slot(Target::Format)] = Rect::new(x + filename_w - 76., field_y, 76., n("h-md"));
        self.rects[slot(Target::Change)] =
            Rect::new(x + filename_w - 58., y + n("s-4") - 2., 58., 20.);
        self.rects[slot(Target::Copy)] =
            Rect::new(x + filename_w + gap, field_y, copy_w, n("h-md"));
        let action_x = if compact {
            w - pad - 340.
        } else {
            x + filename_w + gap + copy_w + gap
        };
        let action_y = if compact {
            h - n("s-4") - n("h-md")
        } else {
            field_y
        };
        self.rects[slot(Target::Cancel)] = Rect::new(action_x, action_y, 76., n("h-md"));
        // Cancel shows only while saving, Copy only after a save.
        self.rects[slot(Target::CopyFile)] = self.rects[slot(Target::Cancel)];
        self.rects[slot(Target::Reveal)] =
            Rect::new(action_x + 76. + n("s-4"), action_y, 140., n("h-md"));
        self.rects[slot(Target::Save)] = Rect::new(action_x + 240., action_y, 100., n("h-md"));
        self.rects[STATUS] = Rect::new(action_x, action_y - 19., 340., 16.);
        self.filename
            .relayout(&self.g, &self.t, filename_w - 76. - n("s-4"))?;
        self.place_caret();
        self.layout_preview();
        let scroll = self.page_scroll.min(self.page_scroll_max());
        if scroll != self.page_scroll {
            self.page_scroll = scroll;
            self.layout_preview();
        }
        self.dirty.fill(true);
        // Anchors moved with the layout or the page scroll.
        self.place_tips();
        Ok(())
    }

    fn place_caret(&mut self) {
        if let Some(r) = self.output_caret() {
            self.rects[CARET] = r;
            self.dirty[CARET] = true;
            return;
        }
        let field = self.target_rect(Target::Filename);
        let (x, y, h) = self.filename.caret_box(self.t.n("s-4"), field.h);
        self.rects[CARET] = Rect::new(field.x + x, field.y + y, 1., h);
        self.dirty[CARET] = true;
    }

    pub fn set_focus(&mut self, target: Option<Target>, visible: bool) {
        self.output_focus(target, visible);
        if self.menu_target().is_some_and(|t| Some(t) != target) {
            self.close_output_menu();
        }
        if let Some(old) = self.focus {
            self.dirty[slot(old)] = true;
        }
        let changed = self.focus != target;
        self.focus = target;
        self.focus_visible = visible;
        if visible && target == Some(Target::Play) {
            self.reveal_play();
        }
        if visible && let Some(t) = target {
            self.reveal_media_control(t);
        }
        if visible
            && let Some(target) = target
            && target.scrolls()
        {
            let r = self.target_rect(target);
            let delta = if r.y < 4. {
                r.y - 4.
            } else {
                (r.y + r.h + 4. - self.rects[FOOTER].y).max(0.)
            };
            self.scroll_page(delta);
        }
        self.dirty[TIMELINE] = true;
        if let Some(target) = target {
            self.dirty[slot(target)] = true;
            if changed {
                self.events.push(Event::Focus(target));
            }
        }
        if changed && target == Some(Target::Filename) {
            self.filename.editor.select_all();
            self.filename.caret_moved();
        }
        textfield::ime_enable(self.hwnd, target == Some(Target::Filename) && !self.saving);
        self.place_caret();
    }

    pub fn set_value(&mut self, value: &str) {
        let change = self.filename.editor.set_text(value);
        self.edited(change);
    }

    fn edited(&mut self, change: Change) {
        if !change.any() {
            return;
        }
        let _ = self.filename.apply(&self.g, &self.t, change);
        self.dirty[slot(Target::Filename)] = true;
        self.place_caret();
        if change.text {
            self.notify("", false);
            self.dirty[slot(Target::Save)] = true;
            self.events.push(Event::Value);
        }
    }

    fn notify(&mut self, text: &str, error: bool) {
        self.status = text.into();
        self.error = error;
        self.dirty[STATUS] = true;
        self.events.push(Event::Status);
    }

    pub fn activate(&mut self, target: Target) {
        if !target.is_number() {
            self.commit_output_number();
        }
        if !self.enabled(target) {
            return;
        }
        if target.is_output() {
            self.activate_output(target);
            return;
        }
        match target {
            Target::CompareHide | Target::CompareShow => self.activate_compare(target),
            Target::TrimStart | Target::TrimEnd | Target::PlaybackSpeed => {}
            Target::StepBack => self.step_frames(-1),
            Target::StepForward => self.step_frames(1),
            Target::TimelineZoomOut => self.zoom_timeline_step(false),
            Target::TimelineZoomReset => self.reset_timeline_zoom(),
            Target::TimelineZoomIn => self.zoom_timeline_step(true),
            Target::Play => {
                if self.preview.playing {
                    self.stop_preview();
                    if self.compresses() {
                        self.seek_timeline(self.preview.position_ms);
                    }
                } else {
                    // Match Tauri's replay tolerance, including a full-end
                    // still parked at duration - 1 ms after a trim edit.
                    if self.preview.position_ms >= self.timeline.end.saturating_sub(10) {
                        self.preview.position_ms = self.timeline.start;
                        self.dirty[TIMELINE] = true;
                    }
                    self.start_preview();
                }
            }
            Target::Loop => {
                self.worker
                    .looping
                    .fetch_xor(true, std::sync::atomic::Ordering::Relaxed);
                self.dirty[slot(target)] = true;
                self.events.push(Event::Toggle(target));
            }
            Target::Fit | Target::Actual => {
                self.preview.zoom = (target == Target::Actual).then_some(1.);
                self.preview.scroll = (0., 0.);
                self.layout_preview();
                self.events.push(Event::Toggle(Target::Fit));
                self.events.push(Event::Toggle(Target::Actual));
            }
            Target::Filename => self.set_focus(Some(target), true),
            Target::Change => self.pick_folder = true,
            Target::Copy => {
                self.make_copy = !self.make_copy;
                let edited = ui::edited_file_stem(&self.source_stem);
                if self.make_copy
                    && self.text() == self.source_stem
                    && self.directory == self.source_directory
                {
                    self.set_value(&edited);
                } else if !self.make_copy && self.text() == edited {
                    self.set_value(&self.source_stem.clone());
                }
                self.saved = None;
                self.saved_fingerprint = None;
                self.notify("", false);
                self.refresh_footer();
                self.events.push(Event::Copy);
            }
            Target::Cancel => {
                if let Some(cancel) = &self.worker.cancel {
                    cancel.cancel();
                }
            }
            Target::CopyFile => {
                if let Some(path) = &self.saved {
                    match crate::drag::copy_to_clipboard(path) {
                        Ok(()) => self.notify("Copied the file", false),
                        Err(error) => self.notify(
                            &format!("Couldn’t copy the file: {}", error.message()),
                            true,
                        ),
                    }
                }
            }
            Target::Reveal => {
                self.stop_preview();
                if let Some(path) = &self.saved {
                    let _ = self.worker.jobs.send(Job::Reveal(path.clone()));
                }
            }
            Target::Save => {
                if let Some(error) = ui::filename_error(&self.text()) {
                    self.notify(error, true);
                    return;
                }
                // An invalid draft never saves the previously accepted limit.
                if self.output.values.mode == ui::QualityMode::Maximum
                    && self.maximum_limit().is_none()
                {
                    self.notify(ui::MAXIMUM_SIZE_ERROR, true);
                    return;
                }
                if self.extension() == "webm" {
                    self.notify(ui::WEBM_EXPORT_ERROR, true);
                    return;
                }
                let Some(presented) = &self.presented else {
                    return;
                };
                let cancel = CancelToken::default();
                let request = RecordingSaveRequest {
                    destination: self.destination(),
                    export: presented.export.clone(),
                };
                let job = Job::Save {
                    request,
                    edit: presented.edit.clone(),
                    copy: self.make_copy,
                    cancel: cancel.clone(),
                };
                if !self.make_copy {
                    // Replacement needs the session, and Windows cannot
                    // publish it while a decoder holds the source open.
                    self.cancel_compare();
                    self.stop_preview();
                    self.timeline.resume = false;
                    self.close_output_menu();
                }
                if self.worker.jobs.send(job).is_err() {
                    self.notify(
                        "The recording session closed. Reopen the editor to save.",
                        true,
                    );
                    return;
                }
                self.worker.cancel = Some(cancel);
                self.saving = true;
                self.replacing = !self.make_copy;
                self.edited_during_save = false;
                self.progress = 0;
                self.notify("Preparing…", false);
                self.refresh_footer();
            }
            _ => {}
        }
    }

    fn refresh_footer(&mut self) {
        // A conversion cannot replace a source of another format. Match
        // Tauri's new-file name/location suggestion when enabling the copy.
        if self.format_requires_copy() && !self.make_copy {
            self.make_copy = true;
            self.directory = self.source_directory.clone();
            self.set_value(&ui::edited_file_stem(&self.source_stem));
            self.events.push(Event::Copy);
        }
        self.dirty[FOOTER..].fill(true);
        self.events.push(Event::Structure);
    }

    fn outcomes(&mut self) {
        while let Ok(outcome) = self.worker.outcomes.try_recv() {
            self.apply_outcome(outcome);
        }
    }

    fn apply_outcome(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Opened(result) => {
                self.loading = false;
                match result {
                    Ok(p) => {
                        self.directory = PathBuf::from(&p.defaults.directory);
                        self.source_directory = self.directory.clone();
                        self.source_stem = p.defaults.stem.clone();
                        self.make_copy = p.original.is_none();
                        self.set_value(&p.defaults.stem);
                        self.set_preview_frame(p.frame.clone());
                        let gif = p.mime_type == "image/gif";
                        self.timeline.start = p.edit.trim_start_ms;
                        self.timeline.end = p.edit.trim_end_ms.unwrap_or(p.duration_ms).max(1);
                        self.timeline.viewport =
                            captures_app::recording_timeline::TimelineViewport::full(
                                p.duration_ms.max(1) as f64,
                            );
                        self.clear_zoom_strip();
                        self.preview.playback_rate = 1.0;
                        self.presented = Some(p);
                        self.reset_output();
                        self.refresh_footer();
                        self.layout_preview();
                        if !self.hwnd.is_invalid() {
                            self.load_timeline();
                        }
                        if gif && !self.hwnd.is_invalid() && !self.closing {
                            self.worker
                                .looping
                                .store(true, std::sync::atomic::Ordering::Relaxed);
                            if !self.compare_visible() {
                                self.start_preview();
                            }
                        }
                        self.schedule_compare();
                    }
                    Err(error) => self.notify(&error, true),
                }
                self.dirty.fill(true);
                self.events.push(Event::Structure);
            }
            Outcome::Preview(generation, p, error) => {
                if self.closing {
                    return;
                }
                if generation != self.timeline.generation {
                    // While scrubbing or dragging trim handles, paint completed
                    // intermediate frames onto the preview stage instead of
                    // leaving it frozen until the pointer stops moving. Keep
                    // accepted trim, playhead, and pending state for the newest
                    // generation so older results never pull the UI backward.
                    if error.is_none()
                        && !self.preview.playing
                        && self.timeline.pending
                        && generation > self.timeline.displayed_generation
                    {
                        self.timeline.displayed_generation = generation;
                        self.set_preview_frame(p.frame.clone());
                    }
                    return;
                }
                let crop_was_shown = self.crop_shown();
                self.timeline.pending = false;
                self.timeline.displayed_generation = generation;
                self.timeline.start = p.edit.trim_start_ms;
                self.timeline.end = p.edit.trim_end_ms.unwrap_or(p.duration_ms).max(1);
                self.preview.position_ms = p.position_ms;
                self.set_preview_frame(p.frame.clone());
                self.presented = Some(*p);
                if let Some(error) = error {
                    self.reset_output();
                    self.timeline.resume = false;
                    self.notify(&error, true);
                } else if self.saved.is_none() && !self.saving {
                    self.notify("", false);
                }
                if crop_was_shown != self.crop_shown() {
                    self.events.push(Event::Structure);
                }
                let _ = self.layout();
                self.refresh_footer();
                self.events.push(Event::Range(Target::TrimStart));
                self.events.push(Event::Range(Target::TrimEnd));
                self.resume_timeline();
                self.schedule_compare();
            }
            Outcome::Comparison(generation, result) => self.accept_compare(generation, result),
            Outcome::Thumbnails(result) => {
                self.worker.thumbnail_cancel.take();
                match result {
                    Ok(strip) => match strip.bitmap(&self.g.dc) {
                        Ok(bitmap) => self.timeline.strip = Some(bitmap),
                        Err(error) => {
                            self.notify(&format!("Timeline preview unavailable: {error}"), true)
                        }
                    },
                    Err(error) if !self.closing => {
                        self.notify(&format!("Timeline preview unavailable: {error}"), true)
                    }
                    Err(_) => {}
                }
                self.dirty[TIMELINE] = true;
            }
            Outcome::ZoomThumbnails {
                generation,
                start_ms,
                span_ms,
                result,
            } => {
                self.worker.zoom_thumbnail_cancel.take();
                if generation == self.timeline.zoom_strip_generation
                    && self.timeline.viewport.is_zoomed()
                    && !self.closing
                    && let Ok(strip) = result
                    && let Ok(bitmap) = strip.bitmap(&self.g.dc)
                {
                    self.timeline.zoom_strip = Some((start_ms, span_ms, bitmap));
                    self.dirty[TIMELINE] = true;
                }
            }
            Outcome::Progress(progress) => {
                self.progress = progress.completed_per_mille.min(1000);
                self.notify(&worker::progress_text(&progress), false);
                self.dirty[PROGRESS] = true;
            }
            Outcome::Saved(result) => {
                self.worker.cancel.take();
                self.saving = false;
                let replacing = std::mem::take(&mut self.replacing);
                match result {
                    Ok(saved) => {
                        // Edits made during a new-file save stay, and this
                        // file does not contain them: Save stays available.
                        if !self.edited_during_save {
                            self.saved_fingerprint = Some((saved.path.clone(), self.make_copy));
                        }
                        self.saved = Some(saved.path);
                        if let Some(p) = saved.replaced {
                            self.source_directory = PathBuf::from(&p.defaults.directory);
                            self.source_stem = p.defaults.stem.clone();
                            self.timeline.displayed_generation = self.timeline.generation;
                            self.set_preview_frame(p.frame.clone());
                            self.preview.position_ms = 0;
                            self.timeline.start = p.edit.trim_start_ms;
                            self.timeline.end = p.edit.trim_end_ms.unwrap_or(p.duration_ms).max(1);
                            self.timeline.viewport =
                                captures_app::recording_timeline::TimelineViewport::full(
                                    p.duration_ms.max(1) as f64,
                                );
                            self.clear_zoom_strip();
                            self.presented = Some(p);
                            self.reset_output();
                            self.load_timeline();
                            self.layout_preview();
                            self.dirty[BACK] = true;
                            // Replacement rebases the shared session to source-preserving
                            // defaults. Accept the displayed GIF defaults before another save.
                            if self.extension() == "gif" {
                                self.seek_timeline(0);
                            }
                        }
                        if let Some(warning) = saved.warning {
                            self.notify(
                                &format!(
                                    "Saved, but Capture History could not be updated: {warning}"
                                ),
                                true,
                            );
                        } else {
                            self.notify(
                                &ui::saved_message(self.extension() == "gif", saved.size),
                                false,
                            );
                        }
                    }
                    Err(error)
                        if error == captures_media::MediaToolError::Cancelled.to_string() =>
                    {
                        self.notify("Save cancelled.", false);
                    }
                    Err(error) => self.notify(&error, true),
                }
                self.refresh_footer();
                if self.focus == Some(Target::Cancel) && !self.closing {
                    let target = if self.enabled(Target::Save) {
                        Target::Save
                    } else {
                        Target::Reveal
                    };
                    self.set_focus(Some(target), self.focus_visible);
                }
                // A new-file save left playback and comparison running.
                if replacing {
                    if self.source_is_gif()
                        && !self.closing
                        && !self.hwnd.is_invalid()
                        && !self.compare_visible()
                    {
                        self.start_preview();
                    }
                    self.schedule_compare();
                }
            }
            Outcome::Revealed(result) => {
                if let Err(error) = result {
                    self.notify(&error, true);
                }
                if self.source_is_gif()
                    && !self.closing
                    && !self.hwnd.is_invalid()
                    && !self.compare_visible()
                {
                    self.start_preview();
                }
                self.schedule_compare();
            }
            Outcome::PlaybackEnded(generation, result) => {
                self.take_preview_frame();
                if generation == self.preview.generation {
                    // Seeking into the final frame's hold interval can leave
                    // an empty playback tail. Retry a loop from trim start,
                    // but do not keep retrying a trim that is itself empty.
                    let resume = self
                        .worker
                        .looping
                        .load(std::sync::atomic::Ordering::Relaxed)
                        && self.preview.position_ms > self.timeline.start;
                    self.worker.playback_cancel.take();
                    self.preview.playing = false;
                    self.preview.position_ms = self.timeline.start;
                    self.dirty[TIMELINE] = true;
                    self.dirty[slot(Target::Play)] = true;
                    self.events.push(Event::Name(Target::Play));
                    if let Err(error) = result {
                        self.notify(&error, true);
                    } else if !self.closing {
                        self.timeline.resume = resume;
                        self.seek_timeline(self.timeline.start);
                    }
                }
            }
            Outcome::Closed => {
                self.close_ready = true;
            }
        }
    }

    fn request_close(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.worker.close();
        self.refresh_footer();
    }

    fn draw_text(
        &self,
        dc: &ID2D1DeviceContext,
        style: Style,
        text: &str,
        r: Rect,
        color: &str,
        right: bool,
    ) -> Result<()> {
        let text = self.g.text(&self.t, style, text, r.w.max(1.))?;
        self.g.ellipsis(&text, r.w)?;
        gfx::text(
            dc,
            &text,
            if right {
                r.x + r.w - text.width.min(r.w)
            } else {
                r.x
            },
            r.y + (r.h - text.height) / 2.,
            self.t.color(color),
        )
    }

    fn draw(&self, dc: &ID2D1DeviceContext, index: usize) -> Result<()> {
        let r = self.rects[index];
        let local = gfx::rect(0., 0., r.w, r.h);
        let t = &self.t;
        let text = |style, text: &str, area, color, right| {
            self.draw_text(dc, style, text, area, color, right)
        };
        match index {
            BACK => {
                gfx::fill(dc, local, t.color("surface-canvas"))?;
                let footer = self.rects[FOOTER];
                gfx::shadow(
                    dc,
                    gfx::rect(0., footer.y, footer.w, footer.y + footer.h),
                    0.,
                    t.shadow("shadow-lg"),
                )?;
                let title = self.title_rect();
                text(Style::RecordingTitle, self.title(), title, "text", false)?;
                if let Some(warning) = self.warning() {
                    let r = self.warning_rect();
                    gfx::fill_round(
                        dc,
                        gfx::rect(r.x, r.y, r.x + r.w, r.y + r.h),
                        t.n("r-md"),
                        t.color("caution-surface"),
                    )?;
                    text(
                        Style::RowDescription,
                        &warning,
                        Rect::new(r.x + t.n("s-5"), r.y, r.w - 2. * t.n("s-5"), r.h),
                        "caution-text",
                        false,
                    )?;
                }
                if self.loading {
                    text(
                        Style::Body,
                        "Loading recording…",
                        Rect::new(title.x, 120., title.w, 24.),
                        "text-muted",
                        false,
                    )?;
                }
            }
            FOOTER => {
                gfx::fill(dc, local, t.color("surface-raised"))?;
                gfx::fill(dc, gfx::rect(0., 0., r.w, 1.), t.color("border-subtle"))?;
                let field = self.target_rect(Target::Filename);
                let change = self.target_rect(Target::Change);
                text(
                    Style::Status,
                    "Filename",
                    Rect::new(field.x, t.n("s-4"), 60., 16.),
                    "text-subtle",
                    false,
                )?;
                let folder = format!("Saving to {}", self.directory_label());
                text(
                    Style::MonoTiny,
                    &folder,
                    Rect::new(
                        field.x + 65.,
                        t.n("s-4"),
                        (change.x - field.x - 69.).max(1.),
                        16.,
                    ),
                    "text-subtle",
                    true,
                )?;
            }
            STATUS => text(
                Style::Status,
                &self.status,
                Rect::new(0., 0., r.w, r.h),
                if self.error {
                    "danger-text"
                } else if self.saved.is_some() && !self.saving {
                    "positive-text"
                } else {
                    "text-subtle"
                },
                true,
            )?,
            PROGRESS => {
                if self.saving {
                    gfx::fill(dc, local, t.color("surface-sunken"))?;
                    gfx::fill(
                        dc,
                        gfx::rect(0., 0., r.w * f32::from(self.progress) / 1000., 3.),
                        t.color("info-text"),
                    )?;
                }
            }
            CARET => gfx::fill(dc, local, t.color("text"))?,
            PREVIEW => self.draw_preview(dc)?,
            TIMELINE => self.draw_timeline(dc)?,
            OUTPUT => self.draw_output(dc)?,
            MENU => self.draw_output_menu(dc)?,
            TOOLTIP => self.draw_tips(dc)?,
            _ => {
                let target = TARGETS[index - CONTROL_START];
                if matches!(target, Target::CompareHide | Target::CompareSplit) {
                    return self.draw_compare_control(dc, target);
                }
                if matches!(target, Target::CropHandle(_)) {
                    return self.draw_crop_handle(dc, target);
                }
                if target.is_output() {
                    return self.draw_output_control(dc, target);
                }
                if matches!(target, Target::TrimStart | Target::TrimEnd) {
                    return self.draw_trim_handle(dc, target);
                }
                if target.is_timeline_tool() {
                    return self.draw_timeline_tool(dc, target);
                }
                if target.is_preview() {
                    return self.draw_preview_control(dc, target);
                }
                let active = self.hover == Some(target) && self.enabled(target);
                let focused = self.focus == Some(target) && self.focus_visible;
                if target == Target::Filename {
                    gfx::fill_round(dc, local, t.n("r-md"), t.color("surface-field"))?;
                    gfx::border(
                        dc,
                        local,
                        t.n("r-md"),
                        1.,
                        t.color(if self.focus == Some(target) {
                            "theme-accent"
                        } else {
                            "control-border"
                        }),
                    )?;
                    self.filename.draw(
                        dc,
                        t,
                        (t.n("s-4"), r.w - 76. - t.n("s-4"), r.h),
                        self.focus == Some(target),
                    )?;
                    gfx::fill(
                        dc,
                        gfx::rect(r.w - 76., 1., r.w - 75., r.h - 1.),
                        t.color("control-border"),
                    )?;
                } else if target == Target::Copy {
                    let y = (r.h - 19.) / 2.;
                    gfx::fill_round(
                        dc,
                        gfx::rect(0., y, 32., y + 19.),
                        9.5,
                        t.color(if self.make_copy {
                            "theme-accent"
                        } else {
                            "control-border"
                        }),
                    )?;
                    let x = if self.make_copy { 16. } else { 3. };
                    gfx::fill_round(
                        dc,
                        gfx::rect(x, y + 3., x + 13., y + 16.),
                        6.5,
                        t.color("surface-raised"),
                    )?;
                    text(
                        Style::Control,
                        target.label(),
                        Rect::new(32. + t.n("s-3"), 0., r.w - 32. - t.n("s-3"), r.h),
                        "text-muted",
                        false,
                    )?;
                } else {
                    let primary = target == Target::Save;
                    // Shipping `.recording-destination button` is a ghost
                    // button: no fill or border until hovered.
                    let ghost = target == Target::Change;
                    if !ghost || active {
                        gfx::fill_round(
                            dc,
                            local,
                            t.n("r-md"),
                            t.color(if primary {
                                if active { "solid-hover" } else { "solid" }
                            } else if active {
                                "surface-hover"
                            } else {
                                "surface-raised"
                            }),
                        )?;
                    }
                    if !primary && !ghost {
                        gfx::border(dc, local, t.n("r-md"), 1., t.color("control-border"))?;
                    }
                    let label = if target == Target::Change {
                        "Change…"
                    } else {
                        target.label()
                    };
                    let style = if target == Target::Change {
                        Style::Tiny
                    } else {
                        Style::Control
                    };
                    let measured = self.g.text(t, style, label, r.w)?;
                    let icon = match target {
                        Target::Save => Some("save"),
                        Target::Reveal => Some("folder"),
                        Target::CopyFile => Some("copy"),
                        _ => None,
                    };
                    let total = measured.width + if icon.is_some() { 21. } else { 0. };
                    let x = (r.w - total) / 2.;
                    let color = if primary {
                        "solid-ink"
                    } else if ghost && active {
                        "text"
                    } else {
                        "text-muted"
                    };
                    if let Some(icon) = icon {
                        gfx::icon(
                            dc,
                            &self.g.factory,
                            icon,
                            &[],
                            (x, (r.h - 15.) / 2., 15.),
                            1.8,
                            t.color(color),
                        )?;
                    }
                    gfx::text(
                        dc,
                        &measured,
                        x + if icon.is_some() { 21. } else { 0. },
                        (r.h - measured.height) / 2.,
                        t.color(color),
                    )?;
                }
                if focused {
                    gfx::ring(dc, local, t.n("r-md"), 2., 4., t.color("theme-accent"))?;
                }
            }
        }
        Ok(())
    }

    fn bleed(&self, index: usize) -> f32 {
        let shadow = if index == slot(Target::Play) || index == MENU {
            Some("shadow-lg")
        } else if index == PREVIEW || index == TIMELINE || index == OUTPUT {
            Some("shadow-sm")
        } else {
            None
        };
        if let Some(shadow) = shadow {
            gfx::shadow_bleed(self.t.shadow(shadow)).max(4.)
        } else if index >= CONTROL_START {
            4.
        } else {
            0.
        }
    }

    fn opacity(&self, index: usize) -> f32 {
        if index == TOOLTIP {
            return f32::from(self.tips_visible());
        }
        if index == MENU {
            return f32::from(self.menu.is_some());
        }
        if index == CARET {
            f32::from(
                self.output_caret_visible()
                    || (self.focus == Some(Target::Filename)
                        && self.enabled(Target::Filename)
                        && self.filename.editor.selection().0
                            == self.filename.editor.selection().1),
            )
        } else if index >= CONTROL_START {
            let target = TARGETS[index - CONTROL_START];
            if !self.shown(target)
                || (target == Target::Play
                    && self.preview.playing
                    && !self.preview.hovered
                    && !(self.focus == Some(target) && self.focus_visible))
            {
                0.
            } else if !self.enabled(target) && !self.steady_while_dragging(target) {
                0.5
            } else {
                1.
            }
        } else {
            1.
        }
    }

    /// The same control drawing and opacity as the retained surfaces, for
    /// the workbench's existing Direct2D screenshot path.
    pub fn paint(&self, dc: &ID2D1DeviceContext) -> Result<()> {
        for index in (0..COUNT).filter(|&i| i != CARET).chain([CARET]) {
            let opacity = self.opacity(index);
            if opacity == 0. {
                continue;
            }
            let r = self.rects[index];
            let bleed = self.bleed(index);
            let mut clip = Rect::new(r.x - bleed, r.y - bleed, r.w + 2. * bleed, r.h + 2. * bleed);
            if let Some(view) = self.content_clip(index) {
                // Match both the retained surface's bounds and its viewport
                // clip; otherwise offscreen renders hide surface-bleed bugs.
                let (x, y) = (clip.x.max(view.x), clip.y.max(view.y));
                clip = Rect::new(
                    x,
                    y,
                    ((clip.x + clip.w).min(view.x + view.w) - x).max(0.),
                    ((clip.y + clip.h).min(view.y + view.h) - y).max(0.),
                );
            }
            unsafe {
                dc.SetTransform(&Matrix3x2::identity());
                dc.PushLayer(
                    &D2D1_LAYER_PARAMETERS1 {
                        contentBounds: gfx::rect(clip.x, clip.y, clip.x + clip.w, clip.y + clip.h),
                        opacity,
                        maskTransform: Matrix3x2::identity(),
                        ..Default::default()
                    },
                    None::<&ID2D1Layer>,
                );
                dc.PushAxisAlignedClip(
                    &gfx::rect(clip.x, clip.y, clip.x + clip.w, clip.y + clip.h),
                    D2D1_ANTIALIAS_MODE_ALIASED,
                );
                dc.SetTransform(&Matrix3x2 {
                    M31: r.x,
                    M32: r.y,
                    ..Matrix3x2::identity()
                });
                let result = self.draw(dc, index);
                dc.SetTransform(&Matrix3x2::identity());
                dc.PopAxisAlignedClip();
                dc.PopLayer();
                result?;
            }
        }
        Ok(())
    }

    fn frame(&mut self) -> Result<()> {
        for index in 0..COUNT {
            if !std::mem::take(&mut self.dirty[index]) {
                continue;
            }
            if self.opacity(index) == 0. {
                unsafe {
                    self.layers[index].visual.SetOpacity2(0.)?;
                }
                continue;
            }
            let r = self.rects[index];
            let s = self.scale;
            let bleed = (self.bleed(index) * s).ceil();
            let inner = ((r.w * s).round().max(1.), (r.h * s).round().max(1.));
            let size = ((inner.0 + 2. * bleed) as u32, (inner.1 + 2. * bleed) as u32);
            if self.layers[index]
                .surface
                .as_ref()
                .is_none_or(|(_, old)| *old != size)
            {
                let surface = self.g.surface(size.0, size.1)?;
                unsafe {
                    self.layers[index].visual.SetContent(&surface)?;
                }
                self.layers[index].surface = Some((surface, size));
            }
            let surface = &self.layers[index]
                .surface
                .as_ref()
                .expect("created surface")
                .0;
            gfx::draw_surface(
                surface,
                size,
                (inner.0 / r.w.max(1.), inner.1 / r.h.max(1.)),
                bleed,
                |dc| self.draw(dc, index),
            )?;
            let visual = &self.layers[index].visual;
            unsafe {
                visual.SetOffsetX2((r.x * s).round() - bleed)?;
                visual.SetOffsetY2((r.y * s).round() - bleed)?;
                if let Some(clip) = self.content_clip(index) {
                    visual.SetClip2(&gfx::rect(
                        (clip.x - r.x) * s + bleed,
                        (clip.y - r.y) * s + bleed,
                        (clip.x + clip.w - r.x) * s + bleed,
                        (clip.y + clip.h - r.y) * s + bleed,
                    ))?;
                } else {
                    visual.SetClip2(&gfx::rect(0., 0., size.0 as f32, size.1 as f32))?;
                }
                let opacity = self.opacity(index);
                visual.SetOpacity2(opacity)?;
                if index == CARET && opacity > 0. {
                    let blink = GetCaretBlinkTime();
                    if blink != 0 && blink != u32::MAX {
                        let animation = self
                            .g
                            .dcomp
                            .as_ref()
                            .expect("composition")
                            .CreateAnimation()?;
                        let on = f64::from(blink) / 1000.;
                        animation.AddCubic(0., 1., 0., 0., 0.)?;
                        animation.AddCubic(on, 0., 0., 0., 0.)?;
                        animation.AddRepeat(2. * on, 2. * on)?;
                        visual.SetOpacity(&animation)?;
                    }
                    textfield::ime_position(
                        self.hwnd,
                        ((r.x * s) as i32, (r.y * s) as i32, (r.h * s) as i32),
                    );
                }
            }
        }
        unsafe { self.g.dcomp.as_ref().expect("composition").Commit() }
    }

    /// Minimized or hidden: let go of every layer surface and the preview's
    /// bitmap, and the memory the device kept for them. The decoded frame
    /// stays, so `restore_surfaces` redraws everything as it was.
    pub(crate) fn release_surfaces(&mut self) {
        if self.released || self.g.dcomp.is_none() {
            return;
        }
        self.released = true;
        // Stop any tooltip fade timer so a minimized or covered editor does
        // not wake the host loop at 60 Hz while `service` returns early.
        self.sync_fade_timer(false);
        // Stop active video/GIF decoding while minimized or covered so FFmpeg
        // does not burn CPU decoding frames nobody can see.
        if self.preview.playing {
            self.stop_preview();
        }
        crate::thumbnail::set_iconic(self.hwnd, true);
        for layer in &mut self.layers {
            if layer.surface.take().is_some() {
                let _ = unsafe { layer.visual.SetContent(None) };
            }
        }
        self.preview.release_bitmap();
        self.compare.release_bitmaps();
        self.timeline.release_brushes();
        self.dirty = [true; COUNT];
        self.g.release_unused();
        unsafe {
            SetTimer(
                Some(self.hwnd),
                RELEASE_TIMER,
                crate::editor::RELEASE_SETTLE_MS,
                None,
            )
        };
    }

    /// Shown again: redraw now, before the compositor shows the window. A
    /// window shown while minimized waits for its restore.
    pub(crate) fn restore_surfaces(&mut self) {
        if self.released && !unsafe { IsIconic(self.hwnd) }.as_bool() {
            self.released = false;
            crate::thumbnail::set_iconic(self.hwnd, false);
            if self.compare_visible()
                && !self.compare.has_bitmaps()
                && !self.compare.pending
                && self.compare.due.is_none()
            {
                self.schedule_compare();
            }
            if let Err(error) = self.frame() {
                eprintln!("recording frame: {error}");
            }
            if let Some(dcomp) = &self.g.dcomp {
                let _ = unsafe { dcomp.WaitForCommitCompletion() };
            }
        }
    }

    pub fn service(&mut self) -> (bool, Vec<Event>) {
        // Nothing draws while released; `restore_surfaces` redraws it all.
        if self.released {
            return (false, std::mem::take(&mut self.events));
        }
        // A fade runs, or Play's label flipped under its tooltip.
        let fading = self.tips_animating();
        if fading || (self.dirty[slot(Target::Play)] && self.tips_visible()) {
            self.dirty[TOOLTIP] = true;
        }
        self.sync_fade_timer(fading);
        if self.dirty.iter().any(|&d| d)
            && let Err(error) = self.frame()
        {
            eprintln!("recording frame: {error}");
        }
        (
            self.dirty.iter().any(|&d| d),
            std::mem::take(&mut self.events),
        )
    }

    /// Editor-wide keys: Ctrl+S saves from anywhere; Ctrl+ +/-/0 zoom the
    /// timeline outside text fields; with no control focused and no menu open,
    /// Space plays/pauses, Home/End seek to trim edges, I/O set trim edges,
    /// ←/→ and ,/. step one frame (Shift+←/→: 1 s), +/-/0 zoom the timeline,
    /// and [/] step playback speed.
    fn editor_key(
        &mut self,
        key: VIRTUAL_KEY,
        (ctrl, alt, shift): (bool, bool, bool),
        repeat: bool,
    ) -> bool {
        if ctrl {
            if alt {
                return false;
            }
            if key == VK_S && !shift {
                if !repeat {
                    self.activate(Target::Save);
                }
                return true;
            }
            let editing_text =
                self.focus == Some(Target::Filename) || self.focus.is_some_and(Target::is_number);
            if !editing_text && self.enabled(Target::TrimStart) {
                match key {
                    VK_OEM_PLUS | VK_ADD => {
                        self.zoom_timeline_step(true);
                        return true;
                    }
                    VK_OEM_MINUS | VK_SUBTRACT => {
                        self.zoom_timeline_step(false);
                        return true;
                    }
                    VK_0 | VK_NUMPAD0 if !shift => {
                        self.reset_timeline_zoom();
                        return true;
                    }
                    _ => {}
                }
            }
            return false;
        }
        let text_focus = self.focus.is_some_and(|t| {
            matches!(
                t,
                Target::Filename
                    | Target::Width
                    | Target::Height
                    | Target::GifWidth
                    | Target::MaximumSize
                    | Target::CropX
                    | Target::CropY
                    | Target::CropWidth
                    | Target::CropHeight
            )
        });
        let arrow_focus = matches!(key, VK_HOME | VK_END | VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN)
            && self.focus.is_some_and(|t| {
                matches!(
                    t,
                    Target::TrimStart
                        | Target::TrimEnd
                        | Target::CropHandle(_)
                        | Target::CompareSplit
                        | Target::PlaybackSpeed
                        | Target::SystemVolume
                        | Target::MicrophoneVolume
                )
            });
        if alt
            || self.menu.is_some()
            || text_focus
            || arrow_focus
            || (self.focus.is_some() && self.focus_visible)
        {
            return false;
        }
        let playhead = self.preview.position_ms;
        let seekable = self.enabled(Target::TrimStart);
        let frame_step = captures_app::recording_timeline::frame_step_ms(
            self.presented.as_ref().and_then(|p| p.source_fps),
        );
        match key {
            VK_SPACE => {
                if !repeat {
                    self.activate(Target::Play);
                }
            }
            VK_OEM_COMMA if seekable => self.step_frames(-1),
            VK_OEM_PERIOD if seekable => self.step_frames(1),
            VK_HOME | VK_END | VK_LEFT | VK_RIGHT if seekable => {
                let to = match key {
                    VK_HOME => self.timeline.start,
                    // The export end is exclusive, as for the trim handle.
                    VK_END => self.timeline.end.saturating_sub(1),
                    _ => {
                        let step = if shift { 1_000 } else { frame_step };
                        if key == VK_LEFT {
                            playhead.saturating_sub(step)
                        } else {
                            playhead + step
                        }
                    }
                };
                if matches!(key, VK_LEFT | VK_RIGHT) {
                    if self.preview.playing {
                        self.stop_preview();
                    }
                    self.timeline.resume = false;
                }
                self.seek_timeline_and_reveal(to);
            }
            VK_OEM_PLUS | VK_ADD if seekable => self.zoom_timeline_step(true),
            VK_OEM_MINUS | VK_SUBTRACT if seekable => self.zoom_timeline_step(false),
            VK_0 | VK_NUMPAD0 if seekable && !shift => self.reset_timeline_zoom(),
            VK_OEM_4 if self.enabled(Target::PlaybackSpeed) => self.step_playback_speed_by(-1),
            VK_OEM_6 if self.enabled(Target::PlaybackSpeed) => self.step_playback_speed_by(1),
            VK_I => self.set_trim(Target::TrimStart, playhead as f64),
            VK_O => self.set_trim(Target::TrimEnd, playhead as f64),
            VK_HOME | VK_END | VK_LEFT | VK_RIGHT | VK_OEM_COMMA | VK_OEM_PERIOD | VK_OEM_PLUS
            | VK_ADD | VK_OEM_MINUS | VK_SUBTRACT | VK_0 | VK_NUMPAD0 | VK_OEM_4 | VK_OEM_6 => {}
            _ => return false,
        }
        true
    }

    fn key(&mut self, key: VIRTUAL_KEY) {
        let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) < 0 };
        let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
        if self.compare_key(key) {
            return;
        }
        if self.crop_key(key, shift) {
            return;
        }
        if self.output_key(key, ctrl, shift) {
            return;
        }
        if key == VK_ESCAPE
            && (self.timeline.drag.is_some()
                || self.timeline.scrubbing
                || self.timeline.pan_drag.is_some())
        {
            self.end_timeline_drag();
            unsafe {
                let _ = ReleaseCapture();
            }
            return;
        }
        if let Some(target) = self.focus
            && let Some((value, _, _)) = self.trim_range(target)
        {
            let duration = self.presented.as_ref().map_or(1, |p| p.duration_ms);
            let step = if duration < 60_000 { 1. } else { 10. };
            let delta = match key {
                VK_LEFT | VK_DOWN => Some(-step),
                VK_RIGHT | VK_UP => Some(step),
                VK_PRIOR => Some(1000.),
                VK_NEXT => Some(-1000.),
                _ => None,
            };
            if let Some(delta) = delta {
                self.set_trim(target, value as f64 + delta);
                return;
            }
        }
        if key == VK_TAB {
            let order: Vec<_> = TARGETS.into_iter().filter(|&t| self.enabled(t)).collect();
            if order.is_empty() {
                return;
            }
            let i = self.focus.and_then(|t| order.iter().position(|&x| x == t));
            let next = i.map_or(if shift { order.len() - 1 } else { 0 }, |i| {
                if shift {
                    (i + order.len() - 1) % order.len()
                } else {
                    (i + 1) % order.len()
                }
            });
            self.set_focus(Some(order[next]), true);
            return;
        }
        if self.focus != Some(Target::Filename) || !self.enabled(Target::Filename) {
            if (key == VK_RETURN || key == VK_SPACE)
                && let Some(target) = self.focus
            {
                self.activate(target);
            }
            return;
        }
        let edit = match key {
            VK_LEFT => Some(Key::Left),
            VK_RIGHT => Some(Key::Right),
            VK_HOME => Some(Key::Home),
            VK_END => Some(Key::End),
            VK_BACK => Some(Key::Backspace),
            VK_DELETE => Some(Key::Delete),
            VK_A if ctrl => Some(Key::SelectAll),
            VK_Z if ctrl => Some(if shift { Key::Redo } else { Key::Undo }),
            VK_Y if ctrl => Some(Key::Redo),
            _ => None,
        };
        if let Some(key) = edit {
            let change = self.filename.editor.key(key, shift, ctrl);
            self.edited(change);
        } else if ctrl && key == VK_C {
            textfield::copy(self.hwnd, &self.filename.editor.selected_text());
        } else if ctrl && key == VK_X {
            if let Some(text) = self.filename.editor.cut() {
                textfield::copy(self.hwnd, &text);
                self.edited(Change {
                    text: true,
                    caret: true,
                });
            }
        } else if ctrl
            && key == VK_V
            && let Some(text) = textfield::paste(self.hwnd)
        {
            let change = self.filename.editor.insert(&text);
            self.edited(change);
        }
    }

    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match msg {
            // No menu bar: suppress lone Alt/F10, not Alt+Space or other chords.
            WM_SYSCOMMAND if wp.0 & 0xfff0 == SC_KEYMENU as usize && lp.0 == 0 => {
                return Some(LRESULT(0));
            }
            WM_OUTCOME => self.outcomes(),
            WM_FRAME => self.take_preview_frame(),
            WM_TIMER if wp.0 == OUTPUT_TIMER => self.apply_output_due(),
            WM_TIMER if wp.0 == COMPARE_TIMER => self.compare_due(),
            WM_TIMER if wp.0 == ZOOM_STRIP_TIMER => self.zoom_strip_due(),
            WM_TIMER if wp.0 == RELEASE_TIMER => {
                unsafe {
                    let _ = KillTimer(Some(self.hwnd), RELEASE_TIMER);
                }
                if self.released {
                    self.g.release_unused();
                }
            }
            WM_TIMER if wp.0 == tips::TIP_TIMER => self.tip_due(),
            // Its message alone wakes the loop, which services the fade.
            WM_TIMER if wp.0 == tips::FADE_TIMER => {}
            WM_WAKE => {}
            WM_SIZE if wp.0 == SIZE_MINIMIZED as usize => self.release_surfaces(),
            WM_SIZE => {
                self.width = (lp.0 as u32 & 0xffff) as f32 / self.scale;
                self.height = ((lp.0 as u32 >> 16) & 0xffff) as f32 / self.scale;
                let _ = self.layout();
                self.restore_surfaces();
            }
            // Hidden (closing, or by another app): as minimized.
            WM_SHOWWINDOW if wp.0 == 0 => self.release_surfaces(),
            WM_SHOWWINDOW => self.restore_surfaces(),
            // Released for being covered: redraw before coming to the front
            // or showing, and when the occlusion watch sees it uncovered.
            WM_WINDOWPOSCHANGING => {
                let pos = unsafe { &*(lp.0 as *const WINDOWPOS) };
                let flags = pos.flags.0;
                if flags & SWP_HIDEWINDOW.0 == 0
                    && (flags & SWP_NOZORDER.0 == 0 || flags & SWP_SHOWWINDOW.0 != 0)
                    && crate::occlusion::take(self.hwnd)
                {
                    self.restore_surfaces();
                }
                return None;
            }
            crate::occlusion::WM_UNCOVERED => {
                if unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
                    self.restore_surfaces();
                }
            }
            // Released: the taskbar's thumbnail and Peek, painted offscreen.
            crate::thumbnail::WM_DWMSENDICONICTHUMBNAIL
            | crate::thumbnail::WM_DWMSENDICONICLIVEPREVIEWBITMAP => {
                let sent = crate::thumbnail::send(
                    self.hwnd,
                    msg,
                    lp,
                    &self.g,
                    (self.width, self.height),
                    1.,
                    self.t.color("surface-canvas"),
                    |dc| self.paint(dc),
                );
                if let Err(error) = sent {
                    eprintln!("recording thumbnail: {error}");
                }
                // Painting decoded the preview's bitmap again; let it go and
                // trim the transient D3D11/DXGI thumbnail surfaces.
                if self.released {
                    self.preview.release_bitmap();
                    self.g.release_unused();
                }
                return Some(LRESULT(0));
            }
            WM_SETTINGCHANGE | WM_THEMECHANGED => {
                let settings =
                    captures_settings::load(&self.options.settings_file).unwrap_or_default();
                let t = appearance::tokens(self.options.appearance.as_deref(), &settings);
                if msg == WM_THEMECHANGED || !t.same_look(&self.t) {
                    self.t = t;
                    appearance::title_bar(self.hwnd, &self.t);
                    let _ = self.layout();
                }
            }
            WM_GETMINMAXINFO => unsafe {
                let (x, y) = crate::host::window_size(self.hwnd, 640., 480.);
                (*(lp.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x, y };
            },
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_LBUTTONUP => {
                let (x, y) = (
                    (lp.0 as u16 as i16) as f32 / self.scale,
                    ((lp.0 >> 16) as u16 as i16) as f32 / self.scale,
                );
                if msg == WM_MOUSEMOVE {
                    // No tooltip while a drag owns the pointer.
                    let dragging = self.timeline.drag.is_some()
                        || self.timeline.scrubbing
                        || self.timeline.pan_drag.is_some()
                        || self.crop_drag.is_some()
                        || self.compare.dragging
                        || self.output.slider.is_some();
                    self.hover_tip(if dragging { None } else { self.tip_at(x, y) });
                } else if msg != WM_LBUTTONUP {
                    self.dismiss_tip();
                }
                if self.output_pointer(msg, x, y)
                    || self.crop_pointer(msg, x, y)
                    || self.compare_pointer(msg, x, y)
                    || self.timeline_pointer(msg, x, y)
                {
                    return Some(LRESULT(0));
                }
                let hit = self.hit(x, y);
                let over_media = y < self.rects[FOOTER].y
                    && self.preview_view().contains(x, y)
                    && self.preview_media().contains(x, y);
                if over_media != self.preview.hovered {
                    self.preview.hovered = over_media;
                    self.dirty[slot(Target::Play)] = true;
                }
                if self.hover != hit {
                    let is_trim =
                        |t: Option<Target>| matches!(t, Some(Target::TrimStart | Target::TrimEnd));
                    if is_trim(self.hover) || is_trim(hit) {
                        self.dirty[TIMELINE] = true;
                    }
                    if let Some(t) = self.hover {
                        self.dirty[slot(t)] = true;
                    }
                    if let Some(t) = hit {
                        self.dirty[slot(t)] = true;
                    }
                    self.hover = hit;
                }
                if msg == WM_MOUSEMOVE {
                    if !self.tracking {
                        unsafe {
                            let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT {
                                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                                dwFlags: TME_LEAVE,
                                hwndTrack: self.hwnd,
                                ..Default::default()
                            });
                        }
                        self.tracking = true;
                    }
                    if self.dragging {
                        let at = self
                            .filename
                            .hit(x - self.target_rect(Target::Filename).x - self.t.n("s-4"));
                        let c = self.filename.editor.move_to(at, true);
                        self.edited(c);
                    }
                } else if msg == WM_LBUTTONDOWN || msg == WM_LBUTTONDBLCLK {
                    unsafe {
                        let _ = SetFocus(Some(self.hwnd));
                        SetCapture(self.hwnd);
                    }
                    self.pressed = hit.filter(|&t| self.enabled(t));
                    let was = self.focus;
                    self.set_focus(self.pressed, false);
                    if self.pressed == Some(Target::Filename) {
                        let at = self
                            .filename
                            .hit(x - self.target_rect(Target::Filename).x - self.t.n("s-4"));
                        if msg == WM_LBUTTONDBLCLK {
                            let (a, b) = self.filename.editor.word_at(at);
                            let c = self.filename.editor.select(a, b);
                            self.edited(c);
                        } else if was == Some(Target::Filename) {
                            let c = self.filename.editor.move_to(at, false);
                            self.edited(c);
                            self.dragging = true;
                        }
                    }
                } else {
                    let pressed = self.pressed.take();
                    self.dragging = false;
                    unsafe {
                        let _ = ReleaseCapture();
                    }
                    if pressed == hit
                        && let Some(t) = pressed
                        && t != Target::Filename
                    {
                        self.activate(t);
                    }
                }
            }
            WM_CAPTURECHANGED => {
                self.compare.dragging = false;
                if self.output.slider.take() == Some(Target::PlaybackSpeed) {
                    self.dirty[slot(Target::PlaybackSpeed)] = true;
                    self.apply_playback_rate();
                }
                self.end_crop_drag();
                self.end_timeline_drag();
                self.dragging = false;
                self.pressed = None;
            }
            WM_MOUSELEAVE => {
                self.hover_tip(None);
                self.tracking = false;
                self.dirty[TIMELINE] = true;
                self.preview.hovered = false;
                self.dirty[slot(Target::Play)] = true;
                if let Some(t) = self.hover.take() {
                    self.dirty[slot(t)] = true;
                }
            }
            WM_SETCURSOR if (lp.0 & 0xffff) as u32 == HTCLIENT => unsafe {
                let mut point = POINT::default();
                let _ = GetCursorPos(&mut point);
                let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut point);
                let (x, y) = (point.x as f32 / self.scale, point.y as f32 / self.scale);
                let over_timeline = y < self.rects[FOOTER].y
                    && (self.timeline_track().contains(x, y)
                        || self.timeline_ruler().contains(x, y)
                        || (self.timeline_pan_bar().h > 0.
                            && self.timeline_pan_bar().contains(x, y)));
                let cursor = if let Some(handle) = self.crop_hit(x, y) {
                    match handle {
                        CropDragHandle::North | CropDragHandle::South => IDC_SIZENS,
                        CropDragHandle::East | CropDragHandle::West => IDC_SIZEWE,
                        CropDragHandle::NorthEast | CropDragHandle::SouthWest => IDC_SIZENESW,
                        CropDragHandle::NorthWest | CropDragHandle::SouthEast => IDC_SIZENWSE,
                        CropDragHandle::Move => IDC_SIZEALL,
                    }
                } else if self.compare.dragging
                    || self.enabled(Target::CompareSplit)
                        && self.hit(x, y) == Some(Target::CompareSplit)
                    || self.timeline.drag.is_some()
                    || self.timeline.scrubbing
                    || self.timeline.pan_drag.is_some()
                    || self.enabled(Target::TrimStart)
                        && (over_timeline
                            || matches!(self.hit(x, y), Some(Target::TrimStart | Target::TrimEnd)))
                {
                    IDC_SIZEWE
                } else {
                    IDC_ARROW
                };
                SetCursor(LoadCursorW(None, cursor).ok());
                return Some(LRESULT(1));
            },
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let mut point = POINT {
                    x: lp.0 as u16 as i16 as i32,
                    y: (lp.0 >> 16) as u16 as i16 as i32,
                };
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut point);
                }
                let notches = (wp.0 >> 16) as u16 as i16 as f32 / 120.;
                let delta = notches * appearance::wheel_lines() * 100. / 3.;
                if self.output_menu_wheel(delta) {
                    return Some(LRESULT(0));
                }
                let px = point.x as f32 / self.scale;
                let py = point.y as f32 / self.scale;
                let in_page = py < self.rects[FOOTER].y;
                let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
                let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
                if in_page && self.timeline_wheel(msg, px, py, notches, ctrl, shift) {
                    return Some(LRESULT(0));
                }
                if in_page && ctrl && msg == WM_MOUSEWHEEL && self.preview_view().contains(px, py) {
                    if let Some(factor) = editor_viewport::wheel_zoom_factor(f64::from(-delta)) {
                        self.zoom_preview(factor, px, py);
                    }
                    return Some(LRESULT(0));
                }
                let old_scroll = self.preview.scroll;
                if in_page && self.preview_view().contains(px, py) {
                    if msg == WM_MOUSEHWHEEL {
                        self.preview.scroll.0 += delta;
                    } else if shift {
                        self.preview.scroll.0 -= delta;
                    } else {
                        self.preview.scroll.1 -= delta;
                    }
                    self.clamp_preview_scroll();
                    self.place_play();
                    self.dirty[PREVIEW] = true;
                }
                if in_page && msg == WM_MOUSEWHEEL && old_scroll == self.preview.scroll && !shift {
                    self.scroll_page(-delta);
                }
            }
            WM_KEYDOWN => {
                self.dismiss_tip();
                let key = VIRTUAL_KEY(wp.0 as u16);
                let down = |key: VIRTUAL_KEY| unsafe { GetKeyState(i32::from(key.0)) < 0 };
                let modifiers = (down(VK_CONTROL), down(VK_MENU), down(VK_SHIFT));
                // Bit 30: the key was already down (auto-repeat).
                let repeat = lp.0 & (1 << 30) != 0;
                if !self.editor_key(key, modifiers, repeat) {
                    self.key(key);
                }
            }
            WM_CHAR if self.output_char(wp.0 as u16) => {}
            WM_CHAR if self.focus == Some(Target::Filename) && self.enabled(Target::Filename) => {
                let unit = wp.0 as u16;
                if (0xd800..=0xdbff).contains(&unit) {
                    self.high_surrogate = Some(unit);
                } else if unit >= 32 {
                    let mut units = Vec::new();
                    if let Some(high) = self.high_surrogate.take() {
                        units.push(high);
                    }
                    units.push(unit);
                    let c = self
                        .filename
                        .editor
                        .insert(&String::from_utf16_lossy(&units));
                    self.edited(c);
                }
            }
            WM_IME_COMPOSITION if self.focus == Some(Target::Filename) => {
                let c =
                    textfield::ime_composition(self.hwnd, lp.0 as u32, &mut self.filename.editor);
                self.edited(c);
            }
            WM_IME_ENDCOMPOSITION => {
                let c = self.filename.editor.set_composition(&[], 0);
                self.edited(c);
            }
            WM_KILLFOCUS => {
                self.set_focus(None, false);
            }
            _ => return None,
        }
        Some(LRESULT(0))
    }
}

fn slot(target: Target) -> usize {
    CONTROL_START + TARGETS.iter().position(|&t| t == target).expect("target")
}

pub fn register(instance: HINSTANCE) -> Result<()> {
    unsafe {
        RegisterClassW(&WNDCLASSW {
            style: CS_DBLCLKS,
            lpfnWndProc: Some(wndproc),
            hInstance: instance,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("CapturesRecordingEditor"),
            ..Default::default()
        });
    }
    Ok(())
}

pub fn open(options: &Options, id: &str) -> Result<()> {
    let existing = WINDOWS.with(|w| {
        w.borrow()
            .iter()
            .find(|w| !w.closing && w.id == id)
            .map(|w| w.hwnd)
    });
    if let Some(hwnd) = existing {
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        return Ok(());
    }
    let settings = captures_settings::load(&options.settings_file)
        .map_err(|error| Error::new(E_FAIL, format!("Couldn’t read settings: {error}")))?;
    let tokens = appearance::tokens(options.appearance.as_deref(), &settings);
    let g = Gfx::shared(&tokens)?;
    unsafe {
        let instance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP,
            w!("CapturesRecordingEditor"),
            &HSTRING::from(captures_app::app_windows::RECORDING_EDITOR_TITLE),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            SIZE.0 as i32,
            SIZE.1 as i32,
            None,
            None,
            Some(instance.into()),
            None,
        )?;
        let mut editor = match Recording::new(hwnd, options, id, g, tokens) {
            Ok(editor) => editor,
            Err(error) => {
                let _ = DestroyWindow(hwnd);
                return Err(error);
            }
        };
        let (w, h) = options
            .size
            .filter(|_| options.scene == crate::Scene::Recording)
            .map_or(SIZE, |(w, h)| (w as f32, h as f32));
        editor.width = w;
        editor.height = h;
        if let Err(error) = editor.layout() {
            drop(editor);
            let _ = DestroyWindow(hwnd);
            return Err(error);
        }
        appearance::title_bar(hwnd, &editor.t);
        textfield::ime_enable(hwnd, false);
        WINDOWS.with(|windows| windows.borrow_mut().push(editor));
        let (w, h) = crate::host::window_size(hwnd, w, h);
        crate::host::center(hwnd, w, h);
        crate::live::show_opened(hwnd);
    }
    crate::previews::sync_presence();
    Ok(())
}

pub fn render_offscreen(
    options: &Options,
    g: Gfx,
    tokens: Tokens,
    size: (f32, f32),
) -> Result<Recording> {
    let id = options
        .artifact
        .as_deref()
        .ok_or_else(|| Error::new(E_FAIL, "--scene recording needs --artifact ID"))?;
    let mut window = Recording::new(HWND::default(), options, id, g, tokens)?;
    window.scale = 1.;
    (window.width, window.height) = size;
    // Opening probes the actual fixture through the same session worker.
    // Offscreen rendering has no message loop and never exports or saves.
    let opened = window
        .worker
        .outcomes
        .recv()
        .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
    window.apply_outcome(opened);
    if window.presented.is_some() {
        window.load_timeline();
        let thumbnails = window
            .worker
            .outcomes
            .recv()
            .map_err(|error| Error::new(E_FAIL, error.to_string()))?;
        window.apply_outcome(thumbnails);
    }
    window.layout()?;
    // `--select tip-play` and the like: that tooltip at rest.
    if let Some(name) = options
        .select
        .as_deref()
        .and_then(|s| s.strip_prefix("tip-"))
    {
        window.settle_tip(name);
    }
    Ok(window)
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        // Commit composition before actions move focus or save. Completion
        // sends WM_IME_COMPOSITION synchronously, so release the window first.
        if (matches!(
            msg,
            WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_CLOSE | WM_KILLFOCUS
        ) || msg == WM_KEYDOWN && wp.0 == VK_TAB.0 as usize)
            && with_recording(hwnd, |w| w.filename.editor.composing()) == Some(true)
        {
            textfield::ime_complete(hwnd);
        }
        match msg {
            WM_GETOBJECT if lp.0 as i32 == UiaRootObjectId => {
                return UiaReturnRawElementProvider(
                    hwnd,
                    wp,
                    lp,
                    &crate::recording_uia::node(hwnd, crate::recording_uia::Id::Root),
                );
            }
            WM_CLOSE => {
                with_recording(hwnd, |w| w.request_close());
                crate::previews::sync_presence();
                return LRESULT(0);
            }
            WM_DESTROY => {
                crate::occlusion::take(hwnd);
                let _ = UiaReturnRawElementProvider(hwnd, WPARAM(0), LPARAM(0), None);
                let closed = WINDOWS.with(|windows| {
                    let mut windows = windows.try_borrow_mut().ok()?;
                    let i = windows.iter().position(|w| w.hwnd == hwnd)?;
                    let w = windows.remove(i);
                    Some((w.options.clone(), w.id.clone()))
                });
                crate::previews::sync_presence();
                // Shipping's resident app shows "Recording ready" as an
                // editor closes (`show_recording_saved_notice`).
                if let Some((options, id)) = closed
                    && crate::live::resident()
                {
                    crate::recording_ready::show(&options, &id);
                }
                if !exists()
                    && !crate::host::exists()
                    && !crate::history::exists()
                    && !crate::editor::exists()
                    && !crate::setup::exists()
                    && !crate::feedback::exists()
                    && !crate::live::resident()
                {
                    PostQuitMessage(0);
                }
                return LRESULT(0);
            }
            WM_PAINT => {
                let _ = ValidateRect(Some(hwnd), None);
                return LRESULT(0);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_IME_SETCONTEXT => {
                return DefWindowProcW(
                    hwnd,
                    msg,
                    wp,
                    LPARAM(
                        lp.0 & !(windows::Win32::UI::Input::Ime::ISC_SHOWUICOMPOSITIONWINDOW
                            as isize),
                    ),
                );
            }
            WM_DPICHANGED => {
                with_recording(hwnd, |w| {
                    w.scale = (wp.0 & 0xffff) as f32 / 96.;
                    let _ = w.layout();
                });
                let r = &*(lp.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.top,
                    r.right - r.left,
                    r.bottom - r.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                return LRESULT(0);
            }
            _ => {}
        }
        let handled = with_recording(hwnd, |w| w.handle(msg, wp, lp)).flatten();
        if with_recording(hwnd, |w| std::mem::take(&mut w.close_ready)) == Some(true) {
            let _ = DestroyWindow(hwnd);
            return LRESULT(0);
        }
        // UIA activation also sets this flag and posts WM_WAKE. Take it before
        // entering the dialog's nested loop, with the window borrow released.
        let folder = with_recording(hwnd, |w| {
            std::mem::take(&mut w.pick_folder).then(|| w.directory.to_string_lossy().into_owned())
        })
        .flatten();
        if let Some(folder) = folder {
            let result = crate::dialog::pick_folder(hwnd, "Choose save location", &folder);
            with_recording(hwnd, |w| match result {
                Ok(Some(path)) => {
                    w.directory = path.into();
                    w.notify("", false);
                    w.refresh_footer();
                }
                Err(error) => w.notify(&error.to_string(), true),
                _ => {}
            });
        }
        handled.unwrap_or_else(|| DefWindowProcW(hwnd, msg, wp, lp))
    }
}
