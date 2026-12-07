# Captures patch to arboard 3.7.0

This is the crates.io 3.7.0 source, manifests, examples, README and licenses.
Only the isolated native GTK workspace uses it. No dependency version changes.
All changes are in `src/platform/linux/` (`mod.rs`, `x11.rs`, `wayland.rs`).

On Linux a `set().wait()` copy keeps serving the selection until another client
replaces it, which for a tray application can be hours.

1. `set_image` drops its `ImageData` right after encoding the PNG. Upstream kept
   the RGBA pixels (33 MB for a 4K capture) alive for as long as the copy was
   served, beside the PNG it actually serves.
2. `SetExtLinux::png` serves PNG bytes that are already encoded as `image/png`,
   exactly as `image` serves its own encoding. Captures' screenshots are PNGs on
   disk, so a copy no longer decodes one and encodes it again.

Neither is proposed upstream yet. Remove this copy and the Cargo patch when a
released version has both, or Captures stops using arboard on Linux.
