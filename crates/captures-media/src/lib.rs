#![forbid(unsafe_code)]

mod export;
mod playback_audio;
mod playback_loop;
mod range;
mod toolchain;

pub use export::{
    AudioEdit, CropDragHandle, CropRect, CropResizeAxis, EditSpec, ExportEstimate, ExportFormat,
    ExportProgress, ExportSpec, ExportStage, GifExportAttempt, MediaKind, MediaMetadata,
    QualityPreset, SizeBudget, SizeBudgetError, calculate_size_budget, estimate_sample_windows,
    extrapolate_sampled_size, gif_export_attempts, sampled_export_spec,
};
pub use range::{ByteRange, ByteRangeError};
pub use toolchain::{
    CancelToken, EncodedFrameComparison, ExportOutcome, MAX_PLAYBACK_RATE, MIN_AUDIO_PLAYBACK_RATE,
    MIN_PLAYBACK_RATE, MediaPlayback, MediaPlaybackFrame, MediaToolError, MediaToolchain,
    PlaybackBufferRecycler, ProbeResult, RecordingAssemblyKind, RecordingAssemblyOutcome,
    RecordingAudioLayout, RecordingSegmentInput, TimelineRangeSpriteSpec, TimelineSpriteSpec,
    export_preserves_source_bytes, preview_frame_filter, validate_edit_spec, validate_export_spec,
    visual_edit_is_identity,
};
