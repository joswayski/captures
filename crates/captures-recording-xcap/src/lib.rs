#[cfg(any(target_os = "windows", target_os = "linux"))]
mod audio;
#[cfg(any(target_os = "windows", target_os = "linux", test))]
mod overlay;
#[cfg(any(target_os = "windows", target_os = "linux"))]
mod pointer;
#[cfg(target_os = "linux")]
pub(crate) fn init_pipewire() {
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(pipewire::init);
}

#[cfg(target_os = "linux")]
mod portal;
#[cfg(target_os = "linux")]
mod system_audio_linux;
#[cfg(target_os = "linux")]
pub use portal::{PortalVideoError, PortalVideoSource};
#[cfg(any(target_os = "windows", target_os = "linux", test))]
mod transform;

#[cfg(any(target_os = "windows", target_os = "linux"))]
mod segment;
#[cfg(target_os = "windows")]
mod windows_hw;
#[cfg(target_os = "windows")]
mod windows_wgc;
#[cfg(target_os = "linux")]
mod x11_recorder;

#[cfg(any(target_os = "windows", target_os = "linux"))]
pub use audio::microphone_devices;
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub use pointer::pointer_features_available;
#[cfg(any(target_os = "windows", target_os = "linux"))]
pub use segment::{
    PortalRegionSelector, XcapRecordingError, XcapRecordingResult, XcapRecordingSegment,
    recorded_frame_rate,
};
