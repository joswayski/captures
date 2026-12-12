# Captures patch to tray-icon 0.25.1

This is the crates.io 0.25.1 source, manifests, build script, README and
licenses. Only the isolated native Windows workspace uses it. No dependency
version or public API changes are included. The one change is in
`src/platform_impl/windows/mod.rs`.

1. The leave timer stops once the cursor leaves the icon. Upstream 0.25.1
   `take()`s the last cursor position on the first 15 ms tick, so when the
   cursor rests on the icon for a tick (every click, reading the tooltip, or an
   icon in the Windows 11 overflow flyout) every later tick finds no position
   and returns without killing the timer. It then wakes the Captures UI thread
   about 64 times a second for the rest of the session. A cursor or icon rect
   that cannot be read now also counts as left.

   This is tray-icon 0.27.0's fix (tauri-apps/tray-icon#393). Remove this copy
   and the Cargo patch when the Windows host moves to tray-icon 0.27 or later,
   whose icon and menu APIs changed.
