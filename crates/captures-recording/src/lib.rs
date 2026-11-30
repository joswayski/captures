#![forbid(unsafe_code)]

mod draft;
mod model;
mod session;

pub use draft::{
    DraftSegmentError, DraftStore, RecordingDraftManifest, RecordingSegmentManifest, RecoveryError,
};
pub use model::{
    AudioDevice, AudioDeviceKind, AudioOptions, CaptureRect, GifOptions, MATCH_DISPLAY_FPS,
    MAX_VIDEO_FPS, MaxResolution, PortalRegionSelection, RecordingKind, RecordingOptions,
    RecordingSegmentInfo, RecordingSessionSnapshot, RecordingState, RecordingTarget,
    display_frames_per_second,
};
pub use session::{RecordingCoordinator, RecordingError, RecordingResult};
