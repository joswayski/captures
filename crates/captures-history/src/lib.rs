//! Host-independent capture history persistence and basic PNG encoding.

pub mod editor_draft;

use std::{
    fs,
    path::{Path, PathBuf},
};

use captures_capture::CaptureMode;
use captures_recording::{RecordingKind, RecordingTarget};
use chrono::{DateTime, Duration, Utc};
use image::{
    RgbaImage,
    codecs::png::{CompressionType, FilterType},
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const HISTORY_RETENTION_DAYS: i64 = 30;
pub const HISTORY_IMAGE_FILE: &str = "capture.png";
pub const HISTORY_PREVIEW_FILE: &str = "preview.png";
pub const HISTORY_METADATA_FILE: &str = "metadata.json";
/// Mini preview card bitmap target at 2× HiDPI (`284 × 160` logical px).
pub const MINI_PREVIEW_WIDTH: u32 = 568;
pub const MINI_PREVIEW_HEIGHT: u32 = 320;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("capture history is unavailable")]
    HistoryUnavailable,
    #[error("{0}")]
    Invalid(String),
    #[error("image encoding failed: {0}")]
    Image(String),
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactKind {
    #[default]
    Screenshot,
    Video,
    Gif,
}

impl ArtifactKind {
    pub const fn is_recording(self) -> bool {
        !matches!(self, Self::Screenshot)
    }
    pub const fn recording_kind(self) -> Option<RecordingKind> {
        match self {
            Self::Screenshot => None,
            Self::Video => Some(RecordingKind::Video),
            Self::Gif => Some(RecordingKind::Gif),
        }
    }
}
impl From<RecordingKind> for ArtifactKind {
    fn from(value: RecordingKind) -> Self {
        match value {
            RecordingKind::Video => Self::Video,
            RecordingKind::Gif => Self::Gif,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct HistoryEntry {
    pub id: String,
    #[serde(default)]
    pub kind: ArtifactKind,
    pub preview_url: String,
    pub full_url: String,
    pub width: u32,
    pub height: u32,
    pub size_bytes: u64,
    pub created_at: String,
    #[serde(default)]
    pub mode: Option<CaptureMode>,
    #[serde(default)]
    pub saved_path: Option<String>,
    #[serde(default)]
    pub mime_type: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<u64>,
    #[serde(default)]
    pub target: Option<RecordingTarget>,
    #[serde(default)]
    pub has_system_audio: bool,
    #[serde(default)]
    pub has_microphone_audio: bool,
    #[serde(default)]
    pub dropped_frames: u64,
}

impl HistoryEntry {
    /// Prefer recovery media under `root`; retain the legacy saved-path and
    /// prospective default-name fallbacks used by existing hosts.
    pub fn recording_media_path(&self, root: &Path) -> Option<PathBuf> {
        if !self.kind.is_recording() || Uuid::parse_str(&self.id).is_err() {
            return None;
        }
        let directory = root.join(&self.id);
        find_recording_media_for_kind(&directory, self.kind)
            .or_else(|| self.saved_path.as_ref().map(PathBuf::from))
            .or_else(|| {
                Some(directory.join(if self.kind == ArtifactKind::Gif {
                    "media.gif"
                } else {
                    "media.mp4"
                }))
            })
    }
}

pub fn recording_media_file_name(kind: ArtifactKind, source: &Path) -> Option<String> {
    if !kind.is_recording() {
        return None;
    }
    let extension =
        source
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or(if kind == ArtifactKind::Gif {
                "gif"
            } else {
                "mp4"
            });
    Some(format!("media.{}", extension.to_ascii_lowercase()))
}

pub fn find_recording_media(directory: &Path) -> Option<PathBuf> {
    find_recording_media_candidates(directory, ["media.mp4", "media.gif", "media.webm"])
}

fn find_recording_media_for_kind(directory: &Path, kind: ArtifactKind) -> Option<PathBuf> {
    let candidates = if kind == ArtifactKind::Gif {
        ["media.gif", "media.mp4", "media.webm"]
    } else {
        ["media.mp4", "media.gif", "media.webm"]
    };
    find_recording_media_candidates(directory, candidates)
}

fn find_recording_media_candidates(directory: &Path, candidates: [&str; 3]) -> Option<PathBuf> {
    candidates
        .iter()
        .map(|n| directory.join(n))
        .find(|p| p.is_file())
        .or_else(|| {
            fs::read_dir(directory).ok()?.flatten().find_map(|entry| {
                let name = entry.file_name();
                if !name.to_str().is_some_and(|n| n.starts_with("media.")) {
                    return None;
                }
                let path = entry.path();
                path.is_file().then_some(path)
            })
        })
}

pub fn entry_directory(root: &Path, id: &str) -> Result<PathBuf, Error> {
    Uuid::parse_str(id).map_err(|_| Error::HistoryUnavailable)?;
    Ok(root.join(id))
}

pub fn save_capture(
    root: &Path,
    entry: &HistoryEntry,
    image: &[u8],
    preview: &[u8],
) -> Result<(), Error> {
    save_entry(root, entry, Some(image), preview, None).map(|_| ())
}

pub fn save_recording(
    root: &Path,
    entry: &HistoryEntry,
    preview: &[u8],
    source: &Path,
) -> Result<PathBuf, Error> {
    save_recording_inner(root, entry, preview, source, false)
}

/// Persists an owned recording file (such as an internal recovery bundle that
/// will be deleted right after saving), hard-linking into history on the same
/// filesystem to avoid duplicating multi-gigabyte video files and falling back
/// to a copy across devices.
pub fn save_recording_owned(
    root: &Path,
    entry: &HistoryEntry,
    preview: &[u8],
    source: &Path,
) -> Result<PathBuf, Error> {
    save_recording_inner(root, entry, preview, source, true)
}

fn save_recording_inner(
    root: &Path,
    entry: &HistoryEntry,
    preview: &[u8],
    source: &Path,
    allow_hard_link: bool,
) -> Result<PathBuf, Error> {
    if !entry.kind.is_recording() {
        return Err(Error::Invalid(
            "recording history metadata is incomplete".into(),
        ));
    }
    if !source.is_file() {
        return Err(Error::Invalid(
            "recording media is no longer available".into(),
        ));
    }
    let name = recording_media_file_name(entry.kind, source)
        .ok_or_else(|| Error::Invalid("recording history metadata is incomplete".into()))?;
    save_entry_inner(
        root,
        entry,
        None,
        preview,
        Some((source, &name)),
        allow_hard_link,
    )?
    .ok_or_else(|| Error::Invalid("recording history media was not written".into()))
}

pub fn save_recording_reference(
    root: &Path,
    entry: &HistoryEntry,
    preview: &[u8],
) -> Result<(), Error> {
    if !entry.kind.is_recording() {
        return Err(Error::Invalid(
            "recording history metadata is incomplete".into(),
        ));
    }
    if entry
        .saved_path
        .as_deref()
        .is_none_or(|p| !Path::new(p).is_file())
    {
        return Err(Error::Invalid(
            "recording media is no longer available".into(),
        ));
    }
    save_entry(root, entry, None, preview, None).map(|_| ())
}

pub fn save_entry(
    root: &Path,
    entry: &HistoryEntry,
    image: Option<&[u8]>,
    preview: &[u8],
    media: Option<(&Path, &str)>,
) -> Result<Option<PathBuf>, Error> {
    save_entry_inner(root, entry, image, preview, media, false)
}

fn save_entry_inner(
    root: &Path,
    entry: &HistoryEntry,
    image: Option<&[u8]>,
    preview: &[u8],
    media: Option<(&Path, &str)>,
    allow_hard_link: bool,
) -> Result<Option<PathBuf>, Error> {
    fs::create_dir_all(root)?;
    let destination = entry_directory(root, &entry.id)?;
    let temporary = root.join(format!(".{}.{}.tmp", entry.id, Uuid::new_v4()));
    let backup = root.join(format!(".{}.{}.bak", entry.id, Uuid::new_v4()));
    fs::create_dir(&temporary)?;
    let result = (|| {
        if let Some(bytes) = image {
            fs::write(temporary.join(HISTORY_IMAGE_FILE), bytes)?;
        }
        fs::write(temporary.join(HISTORY_PREVIEW_FILE), preview)?;
        let recovery = if let Some((source, name)) = media {
            let target = temporary.join(name);
            if source != target && (!allow_hard_link || fs::hard_link(source, &target).is_err()) {
                fs::copy(source, &target)?;
            }
            Some(target)
        } else if let Some(existing) = find_recording_media(&destination) {
            let target = temporary.join(
                existing
                    .file_name()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| "media.bin".into()),
            );
            if fs::hard_link(&existing, &target).is_err() {
                fs::copy(existing, &target)?;
            }
            Some(target)
        } else {
            None
        };
        {
            let metadata_path = temporary.join(HISTORY_METADATA_FILE);
            let mut file = fs::File::create(&metadata_path)?;
            std::io::Write::write_all(&mut file, &serde_json::to_vec_pretty(entry)?)?;
            file.sync_all()?;
        }
        if destination.exists() {
            fs::rename(&destination, &backup)?;
            if let Err(error) = fs::rename(&temporary, &destination) {
                return Err(match fs::rename(&backup, &destination) {
                    Ok(()) => error.into(),
                    Err(rollback) => Error::Invalid(format!(
                        "capture history could not be replaced ({error}), and the previous entry could not be restored ({rollback}); its backup remains at {}",
                        backup.display()
                    )),
                });
            }
            let _ = fs::remove_dir_all(&backup);
        } else {
            fs::rename(&temporary, &destination)?;
        }
        Ok(recovery.map(|p| destination.join(p.file_name().expect("media file name"))))
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(temporary);
    }
    result
}

pub fn update_metadata(root: &Path, entry: &HistoryEntry) -> Result<(), Error> {
    let directory = entry_directory(root, &entry.id)?;
    if !directory.is_dir() {
        return Err(Error::HistoryUnavailable);
    }
    let payload = serde_json::to_vec_pretty(entry)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(".metadata.")
        .suffix(".tmp")
        .tempfile_in(&directory)?;
    std::io::Write::write_all(temporary.as_file_mut(), &payload)?;
    temporary.as_file().sync_all()?;
    temporary
        .persist(directory.join(HISTORY_METADATA_FILE))
        .map_err(|error| Error::Io(error.error))?;
    Ok(())
}

pub fn load(root: &Path, now: DateTime<Utc>) -> Result<Vec<HistoryEntry>, Error> {
    Ok(load_with_media_status(root, now)?
        .into_iter()
        .map(|(entry, _)| entry)
        .collect())
}

/// Like [`load`], also returning whether each entry's recording media is
/// missing on disk without repeating the private-media `stat`/`read_dir` scan.
pub fn load_with_media_status(
    root: &Path,
    now: DateTime<Utc>,
) -> Result<Vec<(HistoryEntry, bool)>, Error> {
    let entries = match fs::read_dir(root) {
        Ok(v) => v,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };
    let cutoff = now - Duration::days(HISTORY_RETENTION_DAYS);
    let stale_temp_cutoff =
        std::time::SystemTime::now().checked_sub(std::time::Duration::from_secs(60 * 60));
    let mut candidates = Vec::new();
    for item in entries.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        let path = item.path();
        let is_dir = item
            .file_type()
            .map(|kind| kind.is_dir() || (kind.is_symlink() && path.is_dir()))
            .unwrap_or_else(|_| path.is_dir());
        if name.starts_with('.') {
            if is_dir
                && (name.ends_with(".tmp") || name.ends_with(".bak"))
                && let Some(stale_before) = stale_temp_cutoff
                && path
                    .metadata()
                    .and_then(|meta| meta.modified())
                    .is_ok_and(|modified| modified < stale_before)
            {
                let _ = fs::remove_dir_all(&path);
            }
            continue;
        }
        if !is_dir {
            continue;
        }
        candidates.push((path, name));
    }
    let mut history = Vec::with_capacity(candidates.len());
    let classify_one = |(path, name): (PathBuf, String)| {
        let check = classify_entry(&path, &name, cutoff);
        (path, check)
    };
    let checked: Vec<(PathBuf, EntryCheck)> = if candidates.len() >= 16 {
        let workers = std::thread::available_parallelism()
            .map_or(1, |n| n.get().min(4))
            .min(candidates.len() / 4)
            .max(1);
        if workers <= 1 {
            candidates.into_iter().map(classify_one).collect()
        } else {
            let chunk_size = candidates.len().div_ceil(workers).max(1);
            let mut results = Vec::with_capacity(candidates.len());
            std::thread::scope(|scope| {
                let mut handles = Vec::with_capacity(workers);
                for chunk in candidates.chunks(chunk_size) {
                    handles.push(scope.spawn(move || {
                        chunk
                            .iter()
                            .map(|(path, name)| (path.clone(), classify_entry(path, name, cutoff)))
                            .collect::<Vec<_>>()
                    }));
                }
                for handle in handles {
                    if let Ok(part) = handle.join() {
                        results.extend(part);
                    }
                }
            });
            results
        }
    } else {
        candidates.into_iter().map(classify_one).collect()
    };
    for (path, check) in checked {
        match check {
            EntryCheck::Valid(valid) => history.push(*valid),
            EntryCheck::Expired | EntryCheck::Invalid => {
                let _ = fs::remove_dir_all(path);
            }
            EntryCheck::TransientIo => {
                // Keep directories whose metadata could not be read due to a
                // transient OS/IO error (e.g. permission or file lock) instead
                // of permanently deleting the user's capture.
            }
        }
    }
    history.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(history
        .into_iter()
        .map(|(_, entry, media_missing)| (entry, media_missing))
        .collect())
}

/// Finds the newest valid, unexpired History entry whose `saved_path` resolves
/// to `canonical_source`, reading only `metadata.json` files without scanning
/// recording subdirectories or sorting every entry. Unlike `load`, this never
/// prunes expired/invalid entries.
pub fn find_by_saved_path(
    root: &Path,
    canonical_source: &Path,
    screenshot_only: bool,
    now: DateTime<Utc>,
) -> Result<Option<HistoryEntry>, Error> {
    if !root.exists() {
        return Ok(None);
    }
    let cutoff = now - Duration::days(HISTORY_RETENTION_DAYS);
    let source_name = canonical_source.file_name();
    let mut best: Option<(DateTime<Utc>, HistoryEntry)> = None;
    for entry in fs::read_dir(root)? {
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let is_dir = entry
            .file_type()
            .map(|kind| kind.is_dir())
            .unwrap_or_else(|_| path.is_dir());
        if !is_dir || Uuid::parse_str(&name).is_err() {
            continue;
        }
        let Ok(bytes) = fs::read(path.join(HISTORY_METADATA_FILE)) else {
            continue;
        };
        let Ok(candidate_entry) = serde_json::from_slice::<HistoryEntry>(&bytes) else {
            continue;
        };
        if candidate_entry.id != name {
            continue;
        }
        if screenshot_only && candidate_entry.kind != ArtifactKind::Screenshot {
            continue;
        }
        let Some(saved) = candidate_entry.saved_path.as_deref() else {
            continue;
        };
        let saved_path = Path::new(saved);
        let matches = saved_path == canonical_source
            || (saved_path.file_name() == source_name
                && saved_path
                    .canonicalize()
                    .is_ok_and(|p| p == canonical_source));
        if !matches {
            continue;
        }
        let Ok(created) = DateTime::parse_from_rfc3339(&candidate_entry.created_at) else {
            continue;
        };
        let created = created.with_timezone(&Utc);
        if created < cutoff {
            continue;
        }
        if best
            .as_ref()
            .is_some_and(|(best_time, _)| created <= *best_time)
        {
            continue;
        }
        if let EntryCheck::Valid(valid) = classify_entry(&path, &name, cutoff) {
            best = Some((valid.0, valid.1));
        }
    }
    Ok(best.map(|(_, entry)| entry))
}

/// One entry as `load` would list it, without reading the rest of History.
/// `None` when it is missing, expired or invalid; unlike `load`, this never
/// deletes anything (the next full load cleans up).
pub fn load_entry(
    root: &Path,
    id: &str,
    now: DateTime<Utc>,
) -> Result<Option<HistoryEntry>, Error> {
    let path = entry_directory(root, id)?;
    if !path.is_dir() {
        return Ok(None);
    }
    let cutoff = now - Duration::days(HISTORY_RETENTION_DAYS);
    Ok(match classify_entry(&path, id, cutoff) {
        EntryCheck::Valid(valid) => Some(valid.1),
        EntryCheck::Expired | EntryCheck::Invalid | EntryCheck::TransientIo => None,
    })
}

enum EntryCheck {
    Valid(Box<(DateTime<Utc>, HistoryEntry, bool)>),
    Expired,
    Invalid,
    TransientIo,
}

/// Classifies the entry stored in directory `path` (named `name`), separating
/// genuine expiry/corruption from transient I/O errors so `load` never deletes
/// captures that are merely unreadable at the moment.
fn classify_entry(path: &Path, name: &str, cutoff: DateTime<Utc>) -> EntryCheck {
    if Uuid::parse_str(name).is_err() {
        return EntryCheck::Invalid;
    }
    let bytes = match fs::read(path.join(HISTORY_METADATA_FILE)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return EntryCheck::Invalid,
        Err(_) => return EntryCheck::TransientIo,
    };
    let Ok(entry) = serde_json::from_slice::<HistoryEntry>(&bytes) else {
        return EntryCheck::Invalid;
    };
    let Ok(created) = DateTime::parse_from_rfc3339(&entry.created_at) else {
        return EntryCheck::Invalid;
    };
    let created = created.with_timezone(&Utc);
    if entry.id != name {
        return EntryCheck::Invalid;
    }
    if created < cutoff {
        return EntryCheck::Expired;
    }
    if !path.join(HISTORY_PREVIEW_FILE).is_file() {
        return EntryCheck::Invalid;
    }
    match entry.kind {
        ArtifactKind::Screenshot => {
            if entry.mode.is_some() && path.join(HISTORY_IMAGE_FILE).is_file() {
                EntryCheck::Valid(Box::new((created, entry, false)))
            } else {
                EntryCheck::Invalid
            }
        }
        _ => {
            if entry.mime_type.is_none() || entry.duration_ms.is_none() || entry.target.is_none() {
                return EntryCheck::Invalid;
            }
            let has_private_media = find_recording_media_for_kind(path, entry.kind).is_some();
            if !has_private_media && entry.saved_path.is_none() {
                return EntryCheck::Invalid;
            }
            let media_missing = !has_private_media
                && entry
                    .saved_path
                    .as_deref()
                    .is_none_or(|saved| !Path::new(saved).is_file());
            EntryCheck::Valid(Box::new((created, entry, media_missing)))
        }
    }
}

pub fn read_images(root: &Path, id: &str) -> Result<(Vec<u8>, Vec<u8>), Error> {
    let d = entry_directory(root, id)?;
    Ok((
        fs::read(d.join(HISTORY_IMAGE_FILE))?,
        fs::read(d.join(HISTORY_PREVIEW_FILE))?,
    ))
}
pub fn read_image(root: &Path, id: &str, preview: bool) -> Result<Vec<u8>, Error> {
    let d = entry_directory(root, id)?;
    Ok(fs::read(d.join(if preview {
        HISTORY_PREVIEW_FILE
    } else {
        HISTORY_IMAGE_FILE
    }))?)
}
pub fn delete(root: &Path, id: &str) -> Result<(), Error> {
    match fs::remove_dir_all(entry_directory(root, id)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

/// Delete every id, continuing past an entry that cannot be deleted (a
/// recording still open in a player, for example). Returns the ids that were
/// removed and the first failure, so a host drops exactly the entries that are
/// gone and still reports the error.
pub fn delete_each(
    root: &Path,
    ids: impl IntoIterator<Item = String>,
) -> (Vec<String>, Option<Error>) {
    let mut failure = None;
    let deleted = ids
        .into_iter()
        .filter(|id| match delete(root, id) {
            Ok(()) => true,
            Err(error) => {
                failure.get_or_insert(error);
                false
            }
        })
        .collect();
    (deleted, failure)
}

pub fn encode_png(image: &RgbaImage) -> Result<Vec<u8>, Error> {
    encode_png_with_quality(image, CompressionType::Fast, FilterType::Sub)
}
fn region_is_opaque(
    image: &RgbaImage,
    crop: Option<(f64, f64, f64, f64)>,
    dst_w: u32,
    dst_h: u32,
) -> bool {
    let Some((left, top, crop_w, crop_h)) = crop else {
        return is_opaque(image.as_raw());
    };
    let (sw, sh) = (image.width() as usize, image.height() as usize);
    // Include Catmull-Rom's convolution support radius (2 * scale) around the
    // crop so `use_alpha(false)` is only chosen when every sampled pixel is opaque.
    let scale_x = (crop_w / f64::from(dst_w.max(1))).max(1.0);
    let scale_y = (crop_h / f64::from(dst_h.max(1))).max(1.0);
    let margin_x = (2.0 * scale_x).ceil() as usize + 1;
    let margin_y = (2.0 * scale_y).ceil() as usize + 1;
    let x0 = (left.floor().max(0.0) as usize).saturating_sub(margin_x);
    let y0 = (top.floor().max(0.0) as usize).saturating_sub(margin_y);
    let x1 = (((left + crop_w).ceil().max(0.0) as usize).saturating_add(margin_x)).min(sw);
    let y1 = (((top + crop_h).ceil().max(0.0) as usize).saturating_add(margin_y)).min(sh);
    if x0 == 0 && x1 == sw {
        return is_opaque(&image.as_raw()[y0 * sw * 4..y1 * sw * 4]);
    }
    let stride = sw * 4;
    let raw = image.as_raw();
    for y in y0..y1 {
        if !is_opaque(&raw[y * stride + x0 * 4..y * stride + x1 * 4]) {
            return false;
        }
    }
    true
}

fn resize_region(
    image: &RgbaImage,
    crop: Option<(f64, f64, f64, f64)>,
    width: u32,
    height: u32,
) -> RgbaImage {
    resize_region_with_opacity(image, crop, width, height, None)
}

fn crop_rgba_rows(image: &RgbaImage, x: u32, y: u32, cw: u32, ch: u32) -> RgbaImage {
    let src_stride = image.width() as usize * 4;
    let dst_stride = cw as usize * 4;
    let src_x = x as usize * 4;
    let mut raw = vec![0_u8; dst_stride * ch as usize];
    let src = image.as_raw();
    for (row, dst_row) in raw.chunks_exact_mut(dst_stride).enumerate() {
        let offset = (y as usize + row) * src_stride + src_x;
        dst_row.copy_from_slice(&src[offset..offset + dst_stride]);
    }
    RgbaImage::from_raw(cw, ch, raw).expect("cropped RGBA row buffer matches target dimensions")
}

fn resize_region_with_opacity(
    image: &RgbaImage,
    crop: Option<(f64, f64, f64, f64)>,
    width: u32,
    height: u32,
    known_opaque: Option<bool>,
) -> RgbaImage {
    use fast_image_resize::{
        FilterType as ResizeFilter, PixelType, ResizeAlg, ResizeOptions, Resizer,
        images::{Image, ImageRef},
    };
    let width = width.max(1);
    let height = height.max(1);
    if image.width() == 0 || image.height() == 0 {
        return RgbaImage::new(width, height);
    }
    if crop.is_none() && (image.width(), image.height()) == (width, height) {
        return image.clone();
    }
    let opaque = known_opaque.unwrap_or_else(|| region_is_opaque(image, crop, width, height));
    let mut dst_buf = vec![0_u8; width as usize * height as usize * 4];
    let src_pixels = u64::from(image.width()) * u64::from(image.height());
    static CPUS: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
        std::thread::available_parallelism().map_or(1, |n| n.get().min(4))
    });
    let workers = if src_pixels >= 1_000_000 && height >= 64 {
        (*CPUS).min(height as usize / 32).max(1)
    } else {
        1
    };
    if workers > 1
        && let Ok(src) = ImageRef::new(
            image.width(),
            image.height(),
            image.as_raw(),
            PixelType::U8x4,
        )
    {
        let (crop_left, crop_top, crop_w, crop_h) = crop.unwrap_or((
            0.0,
            0.0,
            f64::from(image.width()),
            f64::from(image.height()),
        ));
        let dst_stride = width as usize * 4;
        let rows_per = (height as usize).div_ceil(workers);
        let ok = std::sync::atomic::AtomicBool::new(true);
        let ok_ref = &ok;
        let src_ref = &src;
        let run_band = |band_idx: usize, band_buf: &mut [u8]| {
            let band_y0 = band_idx * rows_per;
            let band_h = (band_buf.len() / dst_stride) as u32;
            let sub_top = crop_top + crop_h * (band_y0 as f64 / f64::from(height));
            let sub_bottom = if band_y0 + band_h as usize == height as usize {
                crop_top + crop_h
            } else {
                crop_top + crop_h * ((band_y0 + band_h as usize) as f64 / f64::from(height))
            };
            let sub_h = (sub_bottom - sub_top).max(0.0);
            let options = ResizeOptions::new()
                .resize_alg(ResizeAlg::Convolution(ResizeFilter::CatmullRom))
                .use_alpha(!opaque)
                .crop(crop_left, sub_top, crop_w, sub_h);
            let res = Image::from_slice_u8(width, band_h, band_buf, PixelType::U8x4)
                .ok()
                .and_then(|mut dst| Resizer::new().resize(src_ref, &mut dst, &options).ok());
            if res.is_none() {
                ok_ref.store(false, std::sync::atomic::Ordering::Relaxed);
            }
        };
        std::thread::scope(|scope| {
            let mut iter = dst_buf.chunks_mut(rows_per * dst_stride).enumerate();
            let first = iter.next();
            for (band_idx, band_buf) in iter {
                scope.spawn(move || run_band(band_idx, band_buf));
            }
            if let Some((band_idx, band_buf)) = first {
                run_band(band_idx, band_buf);
            }
        });
        if ok.load(std::sync::atomic::Ordering::Relaxed)
            && let Some(out) = RgbaImage::from_raw(width, height, dst_buf)
        {
            return out;
        }
        // Fallback buffer if a parallel band unexpectedly failed.
        dst_buf = vec![0_u8; width as usize * height as usize * 4];
    }
    if let (Ok(src), Ok(mut dst)) = (
        ImageRef::new(
            image.width(),
            image.height(),
            image.as_raw(),
            PixelType::U8x4,
        ),
        Image::from_slice_u8(width, height, &mut dst_buf, PixelType::U8x4),
    ) {
        let mut options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(ResizeFilter::CatmullRom))
            .use_alpha(!opaque);
        if let Some((left, top, crop_w, crop_h)) = crop {
            options = options.crop(left, top, crop_w, crop_h);
        }
        // A new resizer each time: one kept per thread held its scratch
        // buffers (a premultiplied copy of a translucent source, 33 MB at 4K)
        // on every thread that ever scaled one, such as each open editor's
        // thumbnail worker. Allocating them again costs about 3 ms on a 4K
        // translucent source and nothing measurable on an opaque one.
        if Resizer::new().resize(&src, &mut dst, &options).is_ok()
            && let Some(out) = RgbaImage::from_raw(width, height, dst_buf)
        {
            return out;
        }
    }
    if let Some((left, top, crop_w, crop_h)) = crop {
        let (sw, sh) = image.dimensions();
        let x = (left.floor().max(0.0) as u32).min(sw.saturating_sub(1));
        let y = (top.floor().max(0.0) as u32).min(sh.saturating_sub(1));
        let cw = (crop_w.round().max(1.0) as u32).min(sw - x);
        let ch = (crop_h.round().max(1.0) as u32).min(sh - y);
        let cropped = crop_rgba_rows(image, x, y, cw, ch);
        return image::imageops::thumbnail(&cropped, width, height);
    }
    image::imageops::thumbnail(image, width, height)
}

/// Whether every RGBA pixel in `rgba` is opaque, where premultiplied and
/// straight bytes are identical. Reads 32 bytes per step, about 2.5x faster
/// than checking each pixel's alpha.
#[must_use]
pub fn is_opaque(rgba: &[u8]) -> bool {
    const ALPHA_MASK: u64 = 0xff00_0000_ff00_0000;
    let (blocks, tail) = rgba.as_chunks::<32>();
    for block in blocks {
        let w0 = u64::from_le_bytes(block[0..8].try_into().unwrap());
        let w1 = u64::from_le_bytes(block[8..16].try_into().unwrap());
        let w2 = u64::from_le_bytes(block[16..24].try_into().unwrap());
        let w3 = u64::from_le_bytes(block[24..32].try_into().unwrap());
        if (w0 & w1 & w2 & w3 & ALPHA_MASK) != ALPHA_MASK {
            return false;
        }
    }
    tail.chunks_exact(4).all(|pixel| pixel[3] == 255)
}

/// SIMD Catmull-Rom thumbnail resize, preserving premultiplied alpha on
/// translucent images while keeping UI text sharper than box filtering.
#[must_use]
pub fn fast_thumbnail(image: &RgbaImage, width: u32, height: u32) -> RgbaImage {
    resize_region(image, None, width, height)
}

/// Alias for [`fast_thumbnail`] kept for callers expecting `captures_history::thumbnail`.
#[must_use]
pub fn thumbnail(image: &RgbaImage, dst_w: u32, dst_h: u32) -> RgbaImage {
    fast_thumbnail(image, dst_w, dst_h)
}

/// Centered `object-fit: cover` crop for a `target_w × target_h` surface,
/// downscaled only when the visible cover region exceeds the target box so
/// tall or wide captures keep full native sharpness without upscaling.
#[must_use]
pub fn cover_thumbnail(image: &RgbaImage, target_w: u32, target_h: u32) -> RgbaImage {
    let target_w = target_w.max(1);
    let target_h = target_h.max(1);
    let (sw, sh) = image.dimensions();
    if sw == 0 || sh == 0 {
        return RgbaImage::new(target_w, target_h);
    }
    let wratio = f64::from(target_w) / f64::from(sw);
    let hratio = f64::from(target_h) / f64::from(sh);
    let (left, top, exact_w, exact_h) = if wratio > hratio {
        let h = (f64::from(sw) * f64::from(target_h) / f64::from(target_w)).min(f64::from(sh));
        (0.0, (f64::from(sh) - h) / 2.0, f64::from(sw), h)
    } else {
        let w = (f64::from(sh) * f64::from(target_w) / f64::from(target_h)).min(f64::from(sw));
        ((f64::from(sw) - w) / 2.0, 0.0, w, f64::from(sh))
    };
    if exact_w <= f64::from(target_w) && exact_h <= f64::from(target_h) {
        let crop_w = (exact_w.ceil() as u32).clamp(1, sw);
        let crop_h = (exact_h.ceil() as u32).clamp(1, sh);
        let x = (sw - crop_w) / 2;
        let y = (sh - crop_h) / 2;
        if (x, y, crop_w, crop_h) == (0, 0, sw, sh) {
            return image.clone();
        }
        return crop_rgba_rows(image, x, y, crop_w, crop_h);
    }
    resize_region(
        image,
        Some((left, top, exact_w, exact_h)),
        target_w,
        target_h,
    )
}

/// Decode a mini preview card bitmap (`object-fit: cover` at
/// [`MINI_PREVIEW_WIDTH`] × [`MINI_PREVIEW_HEIGHT`]).
///
/// Uses `preview_path` directly when it already covers the 2× card box or no
/// higher-resolution original exists, avoiding a full-resolution decode. When
/// History's `contain`-fitted `preview.png` is smaller than the 2× card on
/// either axis and `image_path` has more pixels, decodes `image_path` instead
/// and cover-crops it down to at most 568 × 320.
pub fn load_mini_preview_image(
    preview_path: &Path,
    image_path: Option<&Path>,
) -> Result<RgbaImage, Error> {
    let preview_dims = image::image_dimensions(preview_path).ok();
    let preview_covers =
        preview_dims.is_some_and(|(w, h)| w >= MINI_PREVIEW_WIDTH && h >= MINI_PREVIEW_HEIGHT);
    let original = image_path.filter(|path| *path != preview_path);
    let prefer_original = !preview_covers
        && original.is_some_and(
            |path| match (preview_dims, image::image_dimensions(path).ok()) {
                (Some((pw, ph)), Some((ow, oh))) => ow > pw || oh > ph,
                (None, Some(_)) => true,
                _ => false,
            },
        );
    let primary = if prefer_original {
        original.unwrap_or(preview_path)
    } else {
        preview_path
    };
    let fallback = (primary != preview_path)
        .then_some(preview_path)
        .or_else(|| original.filter(|path| *path != primary));
    let opened = image::open(primary)
        .or_else(|error| match fallback {
            Some(path) => image::open(path),
            None => Err(error),
        })
        .map_err(|error| Error::Image(error.to_string()))?;
    match opened {
        image::DynamicImage::ImageRgb8(rgb) => Ok(cover_thumbnail_rgb(
            &rgb,
            MINI_PREVIEW_WIDTH,
            MINI_PREVIEW_HEIGHT,
        )),
        other => Ok(cover_thumbnail(
            &other.into_rgba8(),
            MINI_PREVIEW_WIDTH,
            MINI_PREVIEW_HEIGHT,
        )),
    }
}

/// Centered `object-fit: cover` crop directly from 24-bit RGB without
/// expanding the full source image to RGBA before downscaling.
fn cover_thumbnail_rgb(image: &image::RgbImage, target_w: u32, target_h: u32) -> RgbaImage {
    use fast_image_resize::{
        FilterType as ResizeFilter, PixelType, ResizeAlg, ResizeOptions, Resizer,
        images::{Image, ImageRef},
    };
    let target_w = target_w.max(1);
    let target_h = target_h.max(1);
    let (sw, sh) = image.dimensions();
    if sw == 0 || sh == 0 {
        return RgbaImage::new(target_w, target_h);
    }
    let wratio = f64::from(target_w) / f64::from(sw);
    let hratio = f64::from(target_h) / f64::from(sh);
    let (left, top, exact_w, exact_h) = if wratio > hratio {
        let h = (f64::from(sw) * f64::from(target_h) / f64::from(target_w)).min(f64::from(sh));
        (0.0, (f64::from(sh) - h) / 2.0, f64::from(sw), h)
    } else {
        let w = (f64::from(sh) * f64::from(target_w) / f64::from(target_h)).min(f64::from(sw));
        ((f64::from(sw) - w) / 2.0, 0.0, w, f64::from(sh))
    };
    let rgb_to_rgba = |width: u32, height: u32, rgb: &[u8]| {
        let mut rgba = vec![255_u8; width as usize * height as usize * 4];
        let (src_px, _) = rgb.as_chunks::<3>();
        let (dst_px, _) = rgba.as_chunks_mut::<4>();
        for (dst, src) in dst_px.iter_mut().zip(src_px) {
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
        }
        RgbaImage::from_raw(width, height, rgba).expect("exact thumbnail dimensions")
    };
    if exact_w <= f64::from(target_w) && exact_h <= f64::from(target_h) {
        let crop_w = (exact_w.ceil() as u32).clamp(1, sw);
        let crop_h = (exact_h.ceil() as u32).clamp(1, sh);
        let x = (sw - crop_w) / 2;
        let y = (sh - crop_h) / 2;
        if (x, y, crop_w, crop_h) == (0, 0, sw, sh) {
            return rgb_to_rgba(sw, sh, image.as_raw());
        }
        let cropped = image::imageops::crop_imm(image, x, y, crop_w, crop_h).to_image();
        return rgb_to_rgba(crop_w, crop_h, cropped.as_raw());
    }
    let mut dst_rgb = vec![0_u8; target_w as usize * target_h as usize * 3];
    if let (Ok(src), Ok(mut dst)) = (
        ImageRef::new(sw, sh, image.as_raw(), PixelType::U8x3),
        Image::from_slice_u8(target_w, target_h, &mut dst_rgb, PixelType::U8x3),
    ) {
        let options = ResizeOptions::new()
            .resize_alg(ResizeAlg::Convolution(ResizeFilter::CatmullRom))
            .use_alpha(false)
            .crop(left, top, exact_w, exact_h);
        if Resizer::new().resize(&src, &mut dst, &options).is_ok() {
            return rgb_to_rgba(target_w, target_h, &dst_rgb);
        }
    }
    cover_thumbnail(
        &image::DynamicImage::ImageRgb8(image.clone()).into_rgba8(),
        target_w,
        target_h,
    )
}

/// A live image, such as an open editor's canvas, cover-cropped to the mini
/// preview's 2× card size so tall and wide canvases stay sharp while editing.
#[must_use]
pub fn live_thumbnail(image: &RgbaImage) -> RgbaImage {
    cover_thumbnail(image, MINI_PREVIEW_WIDTH, MINI_PREVIEW_HEIGHT)
}
pub fn encode_thumbnail_png(image: &RgbaImage) -> Result<Vec<u8>, Error> {
    encode_thumbnail_png_with_opacity(image, None)
}

fn encode_thumbnail_png_with_opacity(
    image: &RgbaImage,
    known_opaque: Option<bool>,
) -> Result<Vec<u8>, Error> {
    if image.width() > MINI_PREVIEW_WIDTH || image.height() > MINI_PREVIEW_HEIGHT {
        let scale = (f64::from(MINI_PREVIEW_WIDTH) / f64::from(image.width()))
            .min(f64::from(MINI_PREVIEW_HEIGHT) / f64::from(image.height()));
        let output = resize_region_with_opacity(
            image,
            None,
            (f64::from(image.width()) * scale).round().max(1.0) as u32,
            (f64::from(image.height()) * scale).round().max(1.0) as u32,
            known_opaque,
        );
        return encode_png_with_quality_inner(
            &output,
            CompressionType::Fast,
            FilterType::Sub,
            known_opaque.filter(|&opaque| opaque),
        );
    }
    encode_png_with_quality_inner(image, CompressionType::Fast, FilterType::Sub, known_opaque)
}
/// The lossless PNG and its thumbnail, encoded at the same time and
/// byte-identical to [`encode_png`] and [`encode_thumbnail_png`]. A new capture
/// waits for both, and scaling the thumbnail takes longer than the PNG.
pub fn encode_png_and_thumbnail(image: &RgbaImage) -> Result<(Vec<u8>, Vec<u8>), Error> {
    // Check opacity once across the full capture instead of scanning 33 MB on both threads.
    let opaque = !image.as_raw().is_empty() && is_opaque(image.as_raw());
    std::thread::scope(|scope| {
        let thumbnail = scope.spawn(|| encode_thumbnail_png_with_opacity(image, Some(opaque)));
        let png = encode_png_with_quality_inner(
            image,
            CompressionType::Fast,
            FilterType::Sub,
            Some(opaque),
        );
        let thumbnail = thumbnail
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
        Ok((png?, thumbnail?))
    })
}
pub fn encode_png_with_quality(
    image: &RgbaImage,
    compression: CompressionType,
    filter: FilterType,
) -> Result<Vec<u8>, Error> {
    encode_png_with_quality_inner(image, compression, filter, None)
}

fn encode_png_with_quality_inner(
    image: &RgbaImage,
    compression: CompressionType,
    filter: FilterType,
    known_opaque: Option<bool>,
) -> Result<Vec<u8>, Error> {
    use std::io::Write as _;

    let raw = image.as_raw();
    let opaque = known_opaque.unwrap_or_else(|| !raw.is_empty() && is_opaque(raw));
    let estimated = (image.width() as usize)
        .saturating_mul(image.height() as usize)
        .clamp(4096, 2 * 1024 * 1024);
    let mut bytes = Vec::with_capacity(estimated);
    {
        let mut encoder = png::Encoder::new(&mut bytes, image.width(), image.height());
        encoder.set_color(if opaque {
            png::ColorType::Rgb
        } else {
            png::ColorType::Rgba
        });
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(match compression {
            CompressionType::Best => png::Compression::High,
            CompressionType::Default => png::Compression::Balanced,
            _ => png::Compression::Fast,
        });
        encoder.set_filter(match filter {
            FilterType::Adaptive => png::Filter::Adaptive,
            FilterType::Sub => png::Filter::Sub,
            FilterType::NoFilter => png::Filter::NoFilter,
            FilterType::Up => png::Filter::Up,
            FilterType::Avg => png::Filter::Avg,
            _ => png::Filter::Paeth,
        });
        mark_png_as_srgb(&mut encoder);
        let mut writer = encoder
            .write_header()
            .map_err(|e| Error::Image(e.to_string()))?;
        if opaque {
            // Stream 64 rows at a time into a small RGB strip (~737 KB at 4K)
            // instead of allocating a full 25 MB RGB copy, cutting bytes sent
            // through PNG filter, Adler32, deflate, CRC32, and disk by 25%.
            // Use a 256 KiB IDAT buffer (instead of the 4 KiB default) to avoid
            // thousands of tiny IDAT chunks on 4K captures while using png 0.18's
            // streaming fdeflate backend for Compression::Fast.
            let width = image.width() as usize;
            let chunk_rows = (image.height() as usize).clamp(1, 64);
            let mut strip = vec![0_u8; width * chunk_rows * 3];
            let mut stream = writer
                .stream_writer_with_size(256 * 1024)
                .map_err(|e| Error::Image(e.to_string()))?;
            for src_chunk in raw.chunks(width * chunk_rows * 4) {
                let pixel_count = src_chunk.len() / 4;
                let dst_slice = &mut strip[..pixel_count * 3];
                let (src_px, _) = src_chunk.as_chunks::<4>();
                let (dst_px, _) = dst_slice.as_chunks_mut::<3>();
                for (dst, src) in dst_px.iter_mut().zip(src_px) {
                    dst[0] = src[0];
                    dst[1] = src[1];
                    dst[2] = src[2];
                }
                stream
                    .write_all(dst_slice)
                    .map_err(|e| Error::Image(e.to_string()))?;
            }
            stream.finish().map_err(|e| Error::Image(e.to_string()))?;
        } else {
            writer
                .write_image_data(raw)
                .map_err(|e| Error::Image(e.to_string()))?;
        }
    }
    Ok(bytes)
}
pub fn mark_png_as_srgb(encoder: &mut png::Encoder<&mut Vec<u8>>) {
    encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    encoder.set_source_gamma(png::ScaledFloat::from_scaled(45_455));
    encoder.set_source_chromaticities(png::SourceChromaticities::new(
        (0.3127, 0.3290),
        (0.6400, 0.3300),
        (0.3000, 0.6000),
        (0.1500, 0.0600),
    ));
}

#[cfg(test)]
mod tests {
    use super::*;
    use captures_recording::RecordingTarget;
    use chrono::TimeZone;
    use tempfile::tempdir;

    #[test]
    fn delete_each_continues_past_an_entry_it_cannot_delete() {
        let root = tempdir().unwrap();
        let first = Uuid::new_v4().to_string();
        let last = Uuid::new_v4().to_string();
        for id in [&first, &last] {
            fs::create_dir_all(root.path().join(id)).unwrap();
        }

        let (deleted, failure) = delete_each(
            root.path(),
            [first.clone(), "not-a-history-id".into(), last.clone()],
        );

        assert_eq!(deleted, [first.clone(), last.clone()]);
        assert!(matches!(failure, Some(Error::HistoryUnavailable)));
        assert!(!root.path().join(&first).exists());
        assert!(!root.path().join(&last).exists());
    }

    fn screenshot(id: &str, created_at: String) -> HistoryEntry {
        HistoryEntry {
            id: id.into(),
            kind: ArtifactKind::Screenshot,
            preview_url: "host-preview".into(),
            full_url: "host-full".into(),
            width: 1,
            height: 1,
            size_bytes: 4,
            created_at,
            mode: Some(CaptureMode::Region),
            saved_path: None,
            mime_type: None,
            duration_ms: None,
            target: None,
            has_system_audio: false,
            has_microphone_audio: false,
            dropped_frames: 0,
        }
    }
    fn recording(id: &str, created_at: String, saved_path: Option<String>) -> HistoryEntry {
        HistoryEntry {
            id: id.into(),
            kind: ArtifactKind::Video,
            preview_url: "host-poster".into(),
            full_url: "host-media".into(),
            width: 10,
            height: 10,
            size_bytes: 5,
            created_at,
            mode: None,
            saved_path,
            mime_type: Some("video/mp4".into()),
            duration_ms: Some(10),
            target: Some(RecordingTarget::Display {
                display_id: "1".into(),
            }),
            has_system_audio: false,
            has_microphone_audio: false,
            dropped_frames: 0,
        }
    }

    #[test]
    fn retention_prunes_entries_beyond_cutoff_without_deleting_permanent_files() {
        let root = tempdir().unwrap();
        let permanent = root.path().join("saved.mp4");
        fs::write(&permanent, b"keep").unwrap();
        let now = Utc.with_ymd_and_hms(2026, 7, 19, 12, 0, 0).unwrap();
        let id = Uuid::new_v4().to_string();
        let entry = recording(
            &id,
            (now - Duration::days(31)).to_rfc3339(),
            Some(permanent.to_string_lossy().into()),
        );
        save_entry(root.path(), &entry, None, b"poster", None).unwrap();
        let cutoff = screenshot(
            &Uuid::new_v4().to_string(),
            (now - Duration::days(30)).to_rfc3339(),
        );
        let newer = screenshot(
            &Uuid::new_v4().to_string(),
            (now - Duration::days(2)).to_rfc3339(),
        );
        let expired = screenshot(
            &Uuid::new_v4().to_string(),
            (now - Duration::days(30) - Duration::milliseconds(1)).to_rfc3339(),
        );
        for entry in [&cutoff, &newer, &expired] {
            save_capture(root.path(), entry, b"full", b"preview").unwrap();
        }
        let history = load(root.path(), now).unwrap();
        assert_eq!(
            history.iter().map(|e| &e.id).collect::<Vec<_>>(),
            [&newer.id, &cutoff.id]
        );
        assert!(!root.path().join(&expired.id).exists());
        assert!(!root.path().join(&entry.id).exists());
        assert_eq!(fs::read(permanent).unwrap(), b"keep");
    }

    #[test]
    fn load_entry_matches_load_for_one_entry_without_deleting() {
        let root = tempdir().unwrap();
        let now = Utc.with_ymd_and_hms(2026, 7, 19, 12, 0, 0).unwrap();
        let kept = screenshot(
            &Uuid::new_v4().to_string(),
            (now - Duration::days(2)).to_rfc3339(),
        );
        let expired = screenshot(
            &Uuid::new_v4().to_string(),
            (now - Duration::days(31)).to_rfc3339(),
        );
        let incomplete = screenshot(&Uuid::new_v4().to_string(), now.to_rfc3339());
        for entry in [&kept, &expired, &incomplete] {
            save_capture(root.path(), entry, b"full", b"preview").unwrap();
        }
        fs::remove_file(root.path().join(&incomplete.id).join(HISTORY_IMAGE_FILE)).unwrap();

        let found = load_entry(root.path(), &kept.id, now).unwrap().unwrap();
        assert_eq!(found.id, kept.id);
        assert!(load_entry(root.path(), &expired.id, now).unwrap().is_none());
        assert!(
            load_entry(root.path(), &incomplete.id, now)
                .unwrap()
                .is_none()
        );
        let absent = Uuid::new_v4().to_string();
        assert!(load_entry(root.path(), &absent, now).unwrap().is_none());
        assert!(load_entry(root.path(), "not-a-history-id", now).is_err());
        // Only a full load prunes.
        assert!(root.path().join(&expired.id).exists());
        assert!(root.path().join(&incomplete.id).exists());
        let listed = load(root.path(), now).unwrap();
        assert_eq!(listed.iter().map(|e| &e.id).collect::<Vec<_>>(), [&kept.id]);
    }

    #[test]
    fn invalid_directories_and_metadata_are_removed() {
        let root = tempdir().unwrap();
        let bad = root.path().join("not-a-uuid");
        fs::create_dir(&bad).unwrap();
        fs::write(bad.join(HISTORY_METADATA_FILE), b"{").unwrap();
        assert!(load(root.path(), Utc::now()).unwrap().is_empty());
        assert!(!bad.exists());
    }

    #[test]
    fn metadata_updates_and_replacement_preserve_recording_recovery() {
        let root = tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        let source = root.path().join("source.MP4");
        fs::write(&source, b"media").unwrap();
        let mut entry = recording(&id, Utc::now().to_rfc3339(), None);
        save_recording(root.path(), &entry, b"poster", &source).unwrap();
        assert_eq!(
            entry.recording_media_path(root.path()),
            Some(root.path().join(&id).join("media.mp4"))
        );
        entry.size_bytes = 99;
        update_metadata(root.path(), &entry).unwrap();
        save_entry(root.path(), &entry, None, b"new-poster", None).unwrap();
        assert_eq!(
            fs::read(root.path().join(&id).join("media.mp4")).unwrap(),
            b"media"
        );
        assert_eq!(load(root.path(), Utc::now()).unwrap()[0].size_bytes, 99);
    }

    #[test]
    fn screenshot_round_trip_requires_complete_files() {
        let root = tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        let entry = screenshot(&id, Utc::now().to_rfc3339());
        save_capture(root.path(), &entry, b"full", b"preview").unwrap();
        assert_eq!(
            read_images(root.path(), &id).unwrap(),
            (b"full".to_vec(), b"preview".to_vec())
        );
        assert_eq!(load(root.path(), Utc::now()).unwrap().len(), 1);
        fs::remove_file(root.path().join(&id).join(HISTORY_IMAGE_FILE)).unwrap();
        assert!(load(root.path(), Utc::now()).unwrap().is_empty());
        assert!(matches!(
            read_images(root.path(), "../escape"),
            Err(Error::HistoryUnavailable)
        ));
    }

    #[test]
    fn failed_replacement_keeps_old_entry_and_removes_partial_write() {
        let root = tempdir().unwrap();
        let id = Uuid::new_v4().to_string();
        let mut entry = screenshot(&id, Utc::now().to_rfc3339());
        save_capture(root.path(), &entry, b"old full", b"old preview").unwrap();
        entry.width = 73;
        assert!(
            save_entry(
                root.path(),
                &entry,
                Some(b"new full"),
                b"new preview",
                Some((&root.path().join("missing.mp4"), "media.mp4"))
            )
            .is_err()
        );
        assert_eq!(
            read_images(root.path(), &id).unwrap(),
            (b"old full".to_vec(), b"old preview".to_vec())
        );
        assert_eq!(load(root.path(), Utc::now()).unwrap()[0].width, 1);
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    #[test]
    fn thumbnail_preserves_aspect_and_small_rgba_pixels() {
        let small = RgbaImage::from_fn(3, 2, |x, y| {
            image::Rgba([x as u8 * 50, y as u8 * 80, 27, 120])
        });
        let decoded = image::load_from_memory(&encode_thumbnail_png(&small).unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(decoded, small);
        let portrait = RgbaImage::new(600, 1200);
        let decoded = image::load_from_memory(&encode_thumbnail_png(&portrait).unwrap()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (160, 320));
    }

    #[test]
    fn png_and_thumbnail_pair_matches_the_separate_encoders_in_order() {
        // Larger than a thumbnail, so the two outputs differ.
        let image = RgbaImage::from_fn(900, 500, |x, y| {
            image::Rgba([(x % 256) as u8, (y % 256) as u8, ((x + y) % 256) as u8, 255])
        });
        let (png, thumbnail) = encode_png_and_thumbnail(&image).unwrap();
        assert_eq!(png, encode_png(&image).unwrap());
        assert_eq!(thumbnail, encode_thumbnail_png(&image).unwrap());
        assert_ne!(png, thumbnail);
    }

    #[test]
    fn cover_thumbnail_crops_tall_and_wide_images_without_upscaling() {
        // Tall narrow capture (349 × 1520): center band is 349 × 197 native pixels.
        let tall = RgbaImage::from_fn(349, 1520, |_x, y| {
            if (661..858).contains(&y) {
                image::Rgba([20, 200, 90, 255])
            } else {
                image::Rgba([220, 30, 30, 255])
            }
        });
        let covered = cover_thumbnail(&tall, MINI_PREVIEW_WIDTH, MINI_PREVIEW_HEIGHT);
        assert_eq!(covered.dimensions(), (349, 197));
        assert_eq!(*covered.get_pixel(174, 98), image::Rgba([20, 200, 90, 255]));
        assert_eq!(*covered.get_pixel(0, 0), image::Rgba([20, 200, 90, 255]));

        // Large portrait (1200 × 2400): cover-crops center and downscales to 568 × 320.
        let big_portrait = RgbaImage::from_fn(1200, 2400, |_x, y| {
            if (860..1540).contains(&y) {
                image::Rgba([40, 120, 240, 255])
            } else {
                image::Rgba([240, 200, 20, 255])
            }
        });
        let covered = cover_thumbnail(&big_portrait, MINI_PREVIEW_WIDTH, MINI_PREVIEW_HEIGHT);
        assert_eq!(
            covered.dimensions(),
            (MINI_PREVIEW_WIDTH, MINI_PREVIEW_HEIGHT)
        );
        assert_eq!(
            *covered.get_pixel(284, 160),
            image::Rgba([40, 120, 240, 255])
        );

        // Wide strip (2560 × 400): center 710 × 400 band downscales to 568 × 320.
        let wide = RgbaImage::from_fn(2560, 400, |x, _y| {
            if (925..1635).contains(&x) {
                image::Rgba([10, 180, 180, 255])
            } else {
                image::Rgba([200, 40, 140, 255])
            }
        });
        let covered = cover_thumbnail(&wide, MINI_PREVIEW_WIDTH, MINI_PREVIEW_HEIGHT);
        assert_eq!(
            covered.dimensions(),
            (MINI_PREVIEW_WIDTH, MINI_PREVIEW_HEIGHT)
        );
        assert_eq!(
            *covered.get_pixel(284, 160),
            image::Rgba([10, 180, 180, 255])
        );

        // Small capture (200 × 100): crops to 178 × 100 without upscaling.
        let small = RgbaImage::from_pixel(200, 100, image::Rgba([90, 90, 90, 255]));
        let covered = cover_thumbnail(&small, MINI_PREVIEW_WIDTH, MINI_PREVIEW_HEIGHT);
        assert_eq!(covered.dimensions(), (178, 100));

        // Live editor thumbnail uses the same cover sizing.
        assert_eq!(live_thumbnail(&tall).dimensions(), (349, 197));
    }

    #[test]
    fn load_mini_preview_image_prefers_original_only_when_preview_underfills_card() {
        let dir = tempfile::TempDir::new().unwrap();
        let preview_path = dir.path().join(HISTORY_PREVIEW_FILE);
        let capture_path = dir.path().join(HISTORY_IMAGE_FILE);

        // Tall capture: preview.png is 73 × 320, so loader reads capture.png (349 × 1520).
        let tall = RgbaImage::from_pixel(349, 1520, image::Rgba([30, 140, 220, 255]));
        let (full_png, preview_png) = encode_png_and_thumbnail(&tall).unwrap();
        fs::write(&capture_path, &full_png).unwrap();
        fs::write(&preview_path, &preview_png).unwrap();
        let loaded = load_mini_preview_image(&preview_path, Some(&capture_path)).unwrap();
        assert_eq!(loaded.dimensions(), (349, 197));

        // Missing capture.png falls back cleanly to preview.png.
        fs::remove_file(&capture_path).unwrap();
        let fallback = load_mini_preview_image(&preview_path, Some(&capture_path)).unwrap();
        assert_eq!(fallback.dimensions(), (73, 42));

        // 16:9 preview.png already covers 568 × 320: loader uses preview.png directly
        // without decoding capture.png (verified via distinct marker colors).
        let preview_16_9 = RgbaImage::from_pixel(568, 320, image::Rgba([11, 22, 33, 255]));
        let original_16_9 = RgbaImage::from_pixel(1920, 1080, image::Rgba([200, 100, 50, 255]));
        fs::write(&preview_path, encode_png(&preview_16_9).unwrap()).unwrap();
        fs::write(&capture_path, encode_png(&original_16_9).unwrap()).unwrap();
        let fast_path = load_mini_preview_image(&preview_path, Some(&capture_path)).unwrap();
        assert_eq!(fast_path.dimensions(), (568, 320));
        assert_eq!(
            *fast_path.get_pixel(284, 160),
            image::Rgba([11, 22, 33, 255])
        );

        // Missing preview.png falls back to capture.png.
        fs::remove_file(&preview_path).unwrap();
        let from_capture = load_mini_preview_image(&preview_path, Some(&capture_path)).unwrap();
        assert_eq!(from_capture.dimensions(), (568, 320));
        assert_eq!(
            *from_capture.get_pixel(284, 160),
            image::Rgba([200, 100, 50, 255])
        );
    }

    #[test]
    fn load_preserves_unreadable_entries_and_recent_temp_dirs() {
        let root = tempfile::TempDir::new().unwrap();
        // A directory whose metadata.json is actually a directory triggers a
        // non-NotFound I/O error (IsADirectory / PermissionDenied) and must not
        // be permanently deleted by load().
        let unreadable = root.path().join(Uuid::new_v4().to_string());
        fs::create_dir_all(unreadable.join(HISTORY_METADATA_FILE)).unwrap();

        // A freshly created .tmp dir from an in-flight save must be left alone.
        let active_tmp = root.path().join(".in-flight.tmp");
        fs::create_dir_all(&active_tmp).unwrap();

        let entries = load(root.path(), Utc::now()).unwrap();
        assert!(entries.is_empty());
        assert!(
            unreadable.is_dir(),
            "load must not delete an entry on a transient metadata I/O error"
        );
        assert!(
            active_tmp.is_dir(),
            "load must not delete a recently created .tmp directory"
        );
    }
}
