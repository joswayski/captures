# Captures native desktop architecture

Since November 2026, Captures ships three platform-native desktop hosts backed by shared Rust crates. The legacy Tauri/React frontend was removed; installed Tauri apps continue to update onto the native hosts via `latest.json`, the existing Minisign updater key, and read-only profile import.

## Shipping hosts

| Platform | Host | Stack | Workspace / build |
| --- | --- | --- | --- |
| macOS 13+ (Apple silicon) | `apps/native/macos` | Swift / AppKit + C ABI (`crates/captures-settings-ffi`) | `bash apps/native/macos/build.sh` |
| Windows 11 (x64) | `apps/native/windows` | Rust Win32 + DirectComposition / Direct2D / DirectWrite / UI Automation | `apps/native/windows/Cargo.toml` (Rust 1.95) |
| Linux (x64) | `apps/native/gtk` | Rust GTK 4 + Cairo/GSK + X11 / Wayland | `apps/native/gtk/Cargo.toml` (Rust 1.95) |

The maintenance-only `apps/native/wgpu` (egui/wgpu) workbench never ships in public releases; it remains only for legacy probe binaries and nightly regression coverage until those probes are extracted.

## Shared core and design tokens

- **Shared Rust crates (`crates/`):** Capture, recording (`captures-recording-*`, `captures-video`, `captures-media`), image/editor rendering (`captures-image`, `captures-app`), history (`captures-history`), settings (`captures-settings`), single-instance IPC (`captures-session`), crash/feedback (`captures-feedback`), and the macOS C-ABI bridge (`captures-settings-ffi`).
- **Design tokens (`shared/design.css`, `shared/themes.css`):** Compiled at build time by `apps/native/prepare.mjs` into `tokens.json` (plus dust fixtures and font/icon assets for macOS). Native controls use the shared SVG paths in `captures_app::icons` on every OS.
- **Bundling (`apps/native/bundle`, `scripts/native-preview-build.mjs`):** Packages macOS `.dmg`, Windows NSIS `-setup.exe`, Linux `.deb`, and Linux `.AppImage` (via `linuxdeploy` + `native_preview_update_helper`), signed for the updater with Minisign and optional ML-DSA-65.

## Open parity, packaging, and security follow-ups

- **Windows Authenticode signing:** The Windows executable and NSIS installer currently ship unsigned (SmartScreen prompt on first install).
- **Build-provenance attestations:** `actions/attest` provenance generation is not yet configured for release artifacts.
- **Linux Wayland parity:**
  - `apps/native/gtk` supports `wlr-layer-shell` behind the optional `layer-shell` Cargo feature, which is not yet bundled in release builds.
  - Wayland GlobalShortcuts portal status/configuration UI is not yet wired into GTK Preferences.
  - Window targeting, cursor capture, click highlights, and HUD exclusion remain unavailable on Wayland.
- **Tauri CLI bundler removal:** `@tauri-apps/cli` is still used solely to build `.dmg`, NSIS, and `.deb` installers (the `.deb` bundler currently drags WebKitGTK / GTK 3 package dependencies into the native GTK 4 `.deb`).
- **Retire `apps/native/wgpu` & unify Cargo workspaces:** Extract the 6 probe binaries out of `apps/native/wgpu/src/bin/`, remove `apps/native/wgpu`, and consolidate `apps/native/{windows,gtk}` into the root Rust workspace on a single toolchain version.
- **Windows/Linux recording throughput:** X11 MIT-SHM capture, Wayland PipeWire DMA-BUF zero-readback encoding, and GPU-blended cursor/click overlays on Windows remain open performance improvements.
