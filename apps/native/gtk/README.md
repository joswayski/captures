# Captures GTK4 host (Linux)

The Linux replacement for the egui/wgpu workbench: GTK4 for windows, text,
input and AT-SPI, with Captures' own token-drawn styling and controls. See
[native-rewrite.md](../../../docs/native-rewrite.md#host-direction) for the
direction and the gates it must pass. Preferences (every card, Find, the
compact layout, the microphone list and installed-app updates),
Capture History, the screenshot and recording editors, Send Feedback and the
floating previews (History's Restore) exist so far. As on macOS and Windows,
Preferences' and the update notice's copy (titles, descriptions, notes, status
and errors) selects with a drag, double- or triple-click and copies with
Ctrl+C or the context menu, in the accent selection; it stays out of the Tab
order, and a plain click on a switch row's copy still toggles the switch.

```sh
node apps/native/prepare.mjs --output apps/native/gtk/resources
cargo +1.95.0 run --manifest-path apps/native/gtk/Cargo.toml -- \
  --settings-file /tmp/captures-gtk/settings.json
```

`--appearance light|dark`, `--size WxH` and `--screenshot out.png` render one
frame and exit, for parity comparisons. `--scene history --history-root DIR`
opens Capture History, and `--scene editor --artifact ID --history-root DIR`
opens the screenshot editor on one History entry, `--scene recording
--artifact ID` opens the recording editor on a video or GIF, and `--scene preview`
restores the two newest entries (`--count N` for more, or `--artifact ID`) as floating previews
(`--drag frosted|dock|well|dock-close|close|reorder` holds that stack in one frame of a
drag, described below),
`--scene feedback` opens Send Feedback (a fixture whose Send stays off unless
`--feedback-endpoint URL` is given; loopback HTTP is allowed for tests, and
`https://captur.es/api/feedback` sends real feedback), and
`--find QUERY` opens Preferences Find with a typed query, and
`--preference-target ID` (`auto-start-on-selection` or
`include-recording-controls-in-captures`) opens it on that highlighted row. Open With:
`--open-media PATH` (repeatable) or `-- FILE...` imports each file into
History through the shared `OpenMedia` request and opens its editor; without
`--scene` no Preferences window opens, and a file Captures cannot open reports
the shared reason in a "Captures" error dialog.

`--live` runs Captures as the resident app instead of one fixture window.
Before GTK starts, it takes the shared `captures_app::instance` election for
its History root (`--history-root`, else the installed native profile, else the
default): a second launch for the same profile hands its files (or a bare
relaunch) to the running one and exits without touching settings or opening
a window. The resident process keeps running when its last window closes and
quits on SIGINT/SIGTERM (or `--quit-after`), releasing the profile. At launch
it shows what shipping does: Preferences, nothing when opening files, and
nothing on a quiet `--captures-autostart` launch. A bare relaunch focuses an
open editor, then History, then Preferences, or opens Preferences.
The live app shows shipping's tray menu as a StatusNotifierItem
(`tray-icon` with `ksni`, as the wgpu host, so no GTK 3 in the process):
New Capture…, Screenshot Display, Screenshot Region, Screenshot Window,
Record Region, Record Window, Record Display, Capture History, Open Save
Location, Preferences, Send Feedback… and Quit work, and Check for Updates…
is enabled only in a release build with update metadata (it shows the update notice
or checks, as shipping). As shipping's `tray_update_item`, an available update
moves that row above New Capture as "Update Available — N changes", then
"Installing Update…", and the tray tooltip follows. Shortcuts and tray rows
pressed while a capture is open follow shipping's `capture_error::busy_route`:
they switch or recapture the open bar or selector, Display beside a running
take captures at once, and a countdown ignores them. Without a StatusNotifier host the app opens Preferences and
quits when its last window closes. Once setup is finished, the saved global
shortcuts are live through the shared `CaptureShortcuts`: X11 keys, or on
Wayland the GlobalShortcuts portal (no X11 fallback); New Capture, Screenshot
Display, the Region and Window screenshots and the Record shortcuts run. The tray accelerators and
the shortcuts follow the saved settings file. GTK Preferences does not yet
show the portal's returned bindings or its Configure/Retry controls.
`--capture display` opens New Capture on Full screen once the live app is ready
(the tray and shortcuts call the same path), with Enter or Take screenshot
confirming. X11 selects the display under the pointer; Wayland acquires a
Screenshot portal still with every Captures window unmapped, then persists
that still without another consent request. The preview stack leaves the screen
first unless Preferences includes it in captures. A saved capture joins History and the preview stack,
and auto-copy uses `arboard` (wlr-data-control on Wayland, which needs no
input serial), as shipping does. The configured countdown shows shipping's
remaining seconds, glass scrim and Escape hint on the selected X11 display,
with accessible labels and reduced-motion support. Escape cancels without saving
and restores hidden previews; the countdown leaves the screen before acquisition.
Wayland Window shows it before the portal picker. Already-approved portal stills
and explicit frozen-controls captures skip it. `--capture region` and `--capture window`
open shipping's selectors: on X11 an unmanaged overlay over the frozen display
under the pointer (the shared `RegionSession` / `WindowSession`), with the
glass guidance chip, "Click and drag" feedback on an empty click, Shift for a
square, the accent marquee and its logical-pixel size badge, the hovered
window's ring and title chip, and Escape to cancel. On Wayland Region selects
over the Screenshot portal's still on an Overlay layer surface (the
`layer-shell` feature) or a fullscreen window, and Window goes to the
portal's ScreenCast window picker. `--capture new` (the tray's New Capture…
and its shortcut) opens shipping's New Capture controls in Screenshot mode
over the same overlay: the glass bar with Close, Screenshot/Record (Record
disabled with shipping's "not available" title only on Wayland sessions whose
portal has no ScreenCast monitor source), Region/Window/Full screen,
the Aspect select (Free, 1 : 1, 4 : 3, 3 : 2, 16 : 9, 9 : 16) or the Display
select, Take screenshot and the "These controls will show in screenshots ·
Press Enter to confirm" note, all from the shared `capture_menu`. Region
draws, moves and corner-resizes a framed selection with handles and a
centred size badge; Window keeps the clicked window until confirmed (and is
disabled when X11 lists no windows); Full screen shows the display identity
card. Enter confirms from the surface, a segment or Take screenshot, but not
from Close or a select; Escape and Close cancel; auto-capture follows
Preferences, and its note links to that row (the bar closes and Preferences
scrolls to the row and highlights it for 2.4 s, as shipping's
`requestedPreferenceTarget`). While the controls are open, the saved Region, Window and
Display chords (and New Capture's, as Region) switch the target in place
through the shared selector routing. Repeating the current target freezes the
visible controls into a new selection: Display and New Capture reopen the bar;
Region and X11 Window open their direct selector. The explicit frozen capture
skips the countdown, as shipping does. On X11 the controls claim keyboard focus
even when opened over the launch notice. The Display select reopens the
controls on another display while retaining the target. On Wayland Region crops
the portal still, Full screen preserves its exact pixels and Display metadata,
and Window goes to the ScreenCast picker. Repeating a Wayland target remains
portal-mediated; the compositor decides which UI its new still contains.
On X11, Record mode offers Region, Window and Full screen targets with temporary
FPS, resolution, cursor, clicks, desktop-audio and microphone options. Normal
tray and shortcut entry points use the same recording flow. The development-only
`--live --capture record-display` entry point records the display under the pointer
using saved recording settings. The shared serialized worker runs the recording
countdown and opens fixed-glass controls for Stop and
save, Pause/Resume, Restart (with confirmation), a region screenshot beside
the take, microphone mute, Delete (with confirmation), and Hide. New Capture
or a bare relaunch restores hidden controls; Hide is disabled without a tray.
Controls show immediate, fixed-glass tooltips on hover or keyboard focus,
including disabled controls; accessible names retain unavailable reasons.
The last three tooltips align to the right. Transitions honor reduced motion.
Hide shows a click-through notice with the saved New Capture shortcut, then
expires without restoring the HUD. A Region take shows shipping's region guide
for its whole length, through countdown, pause, restart and Hide: a
click-through veil over the rest of the display with an accent ring just
outside the recorded rectangle, never inside it. It steps aside for a
screenshot beside the take and closes when the take fails or ends. It needs a
compositor; without one it is not shown, since a transparent window would
paint black over the recording.
Accepted takes save on Quit/SIGTERM; pre-start Escape cancels without publishing,
and failed finalization retains recovery media. Saved takes join History and
honor `open_editor_after_recording`. Use a disposable `--history-root` and
`--settings-file` for this development path. This is not a native release or
completed physical-device parity gate.

On Wayland, recording goes through the xdg-desktop-portal ScreenCast portal
and PipeWire (the shared `captures-recording-xcap` portal source), with the same
worker, countdown, HUD, History, previews and save-on-Quit as X11. New Capture
in Record mode, the tray's Record rows, their shortcuts (GlobalShortcuts portal)
and `--capture record-display|record-region|record-window` record:

- Full screen (`portal_display`) and Window (`portal_window`): the portal's own
  picker chooses the screen or window when the take starts, after the
  countdown; nothing is guessed from monitor geometry.
- Region (`portal_region`): the rectangle is drawn over New Capture's portal
  still, then applied in pixels to the granted stream's first frame and
  persisted for resume/restart/recovery. If the shared screen's size differs
  from the still (another monitor was chosen), the take is refused with an
  explanation instead of guessing where the region lies.

Every Captures window is unmapped for consent and stays unmapped for the take;
only the countdown and the HUD appear. No restore token or persistent grant is
kept, so every new or resumed segment asks the portal again, as shipping. If the
compositor ends the session (the stream disconnects), the take fails with Retry
and Delete and its partial media stays in recording recovery, also across Quit.
Linux cannot exclude the HUD from a display stream: it shows the shipping
"Use Hide controls" note (a window stream says it is limited to that window).
Show cursor and Show clicks are Unavailable, and saved cursor/click settings
are ignored for portal takes. With `layer-shell` on wlroots/KDE the HUD is a Top
layer surface anchored bottom centre (not draggable) and the hidden notice an
Overlay surface centred on it; elsewhere (GNOME) the compositor places both and
the HUD's status area still starts a compositor move. Without a ScreenCast monitor source, Record stays disabled in New
Capture and the Record rows, shortcuts and `--capture record-*` refuse with
"Screen recording on Wayland needs the desktop's ScreenCast portal" before any
window is hidden or portal request is made.

A quiet launch into the tray shows shipping's
launch notice for 5 s, and finishing setup shows it for 15 s. Linux tray
hosts never report the icon's position, so it is always the compact
caretless rectangle in the work area's tray corner (`--scene startup`
renders it): an unmanaged notification window on X11, an Overlay layer
surface with the `layer-shell` feature on wlroots/KDE Wayland, and a
compositor-placed window elsewhere. On Wayland it names the tray route
instead of the New Capture keys, as the portal decides the real trigger.
A fresh profile opens
first-run setup (`--scene setup` renders it as a fixture): shipping's
`Onboarding.tsx` with the shared `captures_app::onboarding` copy, state and
completion. Until it finishes, the tray shows setup and no global shortcut
is live. The elected live process keeps the shared local crash diagnostics
(`captures_app::crash`): a session that did not quit cleanly makes the next
visible launch open Send Feedback with a review card (Copy summary, Add to
message, Dismiss diagnostics). After an unclean exit the summary includes this
executable's crash report from that session, if any: Apport's (as shipping) or
else systemd-coredump's, through `coredumpctl`. Nothing is added or sent unasked, and Quit or
SIGTERM marks a clean exit. `python3 apps/native/instance_smoke.py --binary
apps/native/gtk/target/debug/captures-gtk --output DIR` runs the shared
forwarding check against it.

`python3 apps/native/history_fixture.py DIR --count 1000`
writes a disposable 1000-entry History (`--video` adds one real FFmpeg
recording and prints its id). `--exercise` and `--quit-after SECONDS`
emit the same `ready` and `scripted-action` JSON lines as the wgpu workbench
for `profile.py`-style measurement. Needs `libgtk-4-dev` (GTK 4.6 or newer).
The default `x11` feature places the preview stack on X11 (work-area corner,
keep-above, every workspace); `--no-default-features` builds without it. The
opt-in `layer-shell` feature makes the stack a wlr-layer-shell surface on
compositors that offer the protocol (wlroots compositors such as Sway, and
KDE): the same corner, gaps and carry as X11, above windows on every
workspace. Elsewhere, GNOME included, the compositor places the stack as
before. It links gtk4-layer-shell 1.x: `apps/native/gtk/build_layer_shell.sh`
builds the pinned 1.3.0 into a private prefix and prints its pkg-config
directory, so `PKG_CONFIG_PATH=$(apps/native/gtk/build_layer_shell.sh) cargo
+1.95.0 build --manifest-path apps/native/gtk/Cargo.toml --features
layer-shell`, then run with `LD_LIBRARY_PATH` set to that prefix's `lib`.
Updates run only in a build with `CAPTURES_NATIVE_PREVIEW_VERSION` and
`CAPTURES_NATIVE_PREVIEW_PUBLIC_KEY` set; development builds never make an
update request and keep "Updates unavailable". In such a build the resident
app checks the native release channel at launch and every five minutes
(`src/updates.rs`, the shared `CheckWorker::preview`), and Preferences'
Updates card shows shipping's states: Check Now, Checking now…, the available
version with its size and Update now, Installing… with progress, Up to date,
Couldn't check, Update failed with Try again, and the captur.es fallback.
Update now verifies the AppImage, then hands the open previews, editors and
Preferences to the shared update helper and quits; the helper replaces the
AppImage and relaunches it, which reopens those windows. A `.deb` install
updates manually: its card offers View release. A newly available version also
opens shipping's floating update notice once (after any capture or recording),
which refreshes in place and runs the same check, download, install and links.
Closing a recording editor shows shipping's "Recording ready" notice in the
top-right corner for 15 s (`--scene recording-ready --artifact ID` renders it):
Save file keeps a copy in the Captures folder, then it reads "Recording saved"
with Show in Folder. A still on X11 leaves out the launch and Recording ready
notices but keeps a visible update notice, so it can be captured; turning
mini previews off or changing their placement applies to an open stack at once.
The tray's Check for Updates shows the notice for an update in hand; otherwise
it checks and shows the notice, or says up to date or why the check failed. `--update-card NAME` (`idle`, `checking`,
`current`, `available`, `closing`, `manual`, `downloading`, `verifying`,
`restarting`, `failed`, `check-failed`) renders a fixture card in Preferences.
`--live --native-update-ready-file PATH --native-update-ready-token UUID` is
the helper's relaunch; a development build needs explicit absolute
`--history-root` and `--settings-file` with it. The update notice
(`--scene update --update NAME`, one of `captures_app::update_notice::FIXTURES`)
renders shipping's card from the shared presentation and walks the shared
stub (Update downloads, restarts and closes; nothing is downloaded or
installed). As the restart countdown ends the card crumbles into the mini
previews' Delete dust (`previews::pile::snapshot_chips` over the shared
`update_notice::restart_dust_particles`); X11 and wlr-layer-shell widen the
window by `DUST_LAYER_PAD` around a card that stays put, and with GTK
animations off it leaves without dust. `--scene update --update restarting
--dust-at MS` holds the dust that far in (`--screenshot` captures it). `--scene update --update-live NAME` (`available`, `closing`,
`manual`, `downloading`, `verifying`, `installing`, `failed`, `check-failed`)
renders the live notice for one worker state, and a development `--live` app
with `--update-script available|retry` runs a scripted update source (no
network or install; installing only counts "Restarting in 3…" down and
quits) for the smoke's
`update_notice_live` step.

`node scripts/native-preview-build.mjs build x86_64-unknown-linux-gnu VERSION
--unsigned` packages this host (release, default `x11` feature, built in
`apps/native/gtk/target`) as the Linux AppImage and
`.deb`, with the target-suffixed FFmpeg/FFprobe sidecars and
`native_preview_update_helper`; see
[releases.md](../../../docs/releases.md#native-packaging-and-recovery).
Building needs `libgtk-4-dev` plus the shared capture stack's development
packages (`libpipewire-0.3-dev`, `libclang-dev`, `libdbus-1-dev`,
`libxkbcommon-dev`, X11/XCB/Wayland, ALSA, EGL/GBM). The packaged binary is
`captures` and answers `--preview-build-info` with renderer `gtk`. Such a build
starts `--live` without flags, uses the imported native profile, holds the
package-use lock and opens `%U` paths or `file:` URIs from its desktop entry.
It starts the startup recovery companion before importing the profile and
acknowledges readiness once settings, the display and the packaged
FFmpeg/FFprobe are ready. The `.deb` needs `libgtk-4-1`
(GTK 4.6 or newer) installed. The AppImage carries its GTK 4 libraries (and
no WebKitGTK or GTK 3), but linuxdeploy's GTK hook exports `GDK_BACKEND=x11`,
so it runs on X11 or XWayland only.

The host uses GTK's default renderer. On a machine whose GL is software-only
or broken, `GSK_RENDERER=cairo` is a manual override; the host never switches
renderers itself. Under software GL (Mesa llvmpipe, as in Xvfb and CI)
the default renderer draws a dark band beside large `--glass-shadow` boxes
such as the New Capture bar; Cairo and the same GL renderer on zink are
clean, so the shared token stays.

Hardware checks waiting for the owner's Linux PC: measure the GSK renderers
(GL/NGL and cairo) on real GPUs with the resource-gate journeys, Orca, and
the physical X11, GNOME Wayland and KDE Wayland runs.

A screenshot card's Copy (and auto-copy) shows shipping's "Copied to
clipboard" chip with Copy hidden for as long as the clipboard still holds that
capture: each copy's arboard thread serves the selection and learns when
another app replaces it (X11 SelectionClear, or the wlr-data-control source's
cancel on Wayland), so the chip clears and Copy returns without polling. A
failed copy leaves the shared "Clipboard unavailable" warning beside the size
until a copy works.

Send Feedback's message box has shipping's `resize: vertical` grip in its
bottom-right corner, as the Windows and macOS hosts: dragging it grows the box
(never below its seven-line minimum) and the page scrolls with it.

A capture dragged from History or a preview card into an open screenshot
editor keeps its source on the new layer (the shared
`import_sourced_images`), so its card reads "In editor" until that layer is
removed, and "Show in editor" brings that editor forward, as macOS and Windows.

Dragging a preview card's image into another app drags its file
(`text/uri-list`, as History). While the file is out, the card's slot shows
the style chosen in Preferences' "When you drag a preview out" row, read when
the drag begins: Dock gap (the default; the card lifts, holds a beat, then
fades and shrinks away while its slot eases shut), Frosted imprint (a blurred,
dimmed echo of the capture behind a hairline, without chrome, at 0.97 scale) or Quiet well (a recessed
veil tile with one "out" glyph). Curves, durations and rules come from the
shared `captures_app::preview_drag_style`; the pile applies its `CardPose` per
frame on the frame clock (only while something moves), with the frost as one
blurred texture baked per image and cross-faded in, never a per-frame blur.
An accepted drop elsewhere fades and shrinks the imprint, then closes the slot
smoothly: older cards move toward the stack's anchored edge (down on a bottom
corner, up toward a top corner's top edge) and the card leaves, and the
window shrinks, only once the slot has closed. Cancelling, a refusal or a drop
back on the stack returns the card. While the drag is back over the stack
the card eases back into view and the cards it would pass open the slot under
the pointer; dropped there it lands in that slot, like a reorder (a closed
dock gap reopens there). A mostly
vertical press on a card of an expanded stack of two or more reorders instead:
the card lifts and follows the pointer, the cards it passes glide aside, and on
release it glides into its slot and the stack's order changes. A pointer that
leaves the column during a reorder hands the same press to the file drag
(`gdk::Drag::begin`), and everything else glides home. Preferences shows each
style as a looping native animation of the shared `demo` (a still frame under
reduced motion), ticking only while mapped. Checked with offscreen
`--drag` renders and a live Xvfb run (xdotool reorder, hand-off, cancelled
drag and a drop into a GTK window); not checked on Wayland or real hardware.

History's secondary-click Save image publishes a screenshot through the
shared `SaveScreenshot` into the Captures folder in the screenshot format
setting, as macOS and Windows; the menu then offers Show in Folder.

History is one virtualized `GtkListView` of card rows. GtkListView keeps up
to 200 rows alive before GTK 4.12, so only rows near the viewport hold cards
(from a shared pool) and thumbnail textures, decoded off the UI thread at card
size from `preview.png`, never the full capture.

`smoke.py` checks every window it opens for unnamed controls and focusable generic nodes, and drives real widgets over AT-SPI (History filter, two-step
Delete with 1000 entries and Save image, Preferences (a switch's role, checked state and
save, selectable page copy outside the Tab order, Interface theme, accent chips, a custom accent, the preview corner, a
select and the shortcut recorder), and the editor opened from History: an xdotool drag draws a rectangle,
then Undo, Redo and Save, the Text tool types and commits a label, the Eraser's slider, check box and Wand click (one undo step), shape and text Properties (shadow, opacity drag as one undo step, fill, Bold, alignment), a drawing default fill reaching a new rectangle, Add images through the GTK chooser, a staged 1 : 1 Crop with Clear, Apply crop and Undo, the Canvas toolbar (width, Trim edges, transparent background), Export settings (Compress, 50%, JPEG saved and measured) Change… save location, layer rename plus drag reorder with the real pointer, the ⋯ layer settings card (opacity, Send to back, Duplicate, Flatten image), and the Compress before/after comparison (split, Hide, Show); Restore into previews: Copy (the chip stays until another app copies), Close and Delete, and History captures dropped into an open editor reading "In editor" until undone; Send Feedback as a fixture and against a loopback service (keyboard entry, one send, the cooldown); Open With (a PNG and an MP4 open their editors, a text file is refused); `--live` (a quiet launch stays windowless, a forwarded relaunch opens Preferences, closing it keeps the app running, a forwarded PNG opens its editor, SIGTERM releases the profile); live Screenshot Display (X11 reads the screen; on Wayland a Screenshot portal fixture answers while no Captures window is mapped; the capture reaches History, the preview stack and the clipboard; an unlocked ScreenSaver fixture satisfies the shared session check); the tray (a StatusNotifierWatcher fixture; shipping's 15 rows in order, all enabled, and real dbusmenu clicks for Capture History, Screenshot Display on X11 and Quit); first-run setup (a fresh profile opens setup with Linux's ready screen access; Start capturing saves completion and turns the shortcuts on); the launch notice (a quiet live launch shows it with the New Capture keys on X11 and the tray route on Wayland; Close dismisses it; finishing setup shows it for 15 s); the Updates card fixtures (each state's button, status, progress, error alert and captur.es link); the update notice fixture (Hide persists the notes setting and What's new restores it, pull requests are real buttons, Update now downloads, restarts and closes, an error's Close dismisses it); crash review (a SIGKILLed live session opens Send Feedback with the review on relaunch, Add to message appends the summary, Dismiss clears it, and clean quits leave nothing); Region and Window selectors (guidance, empty-click feedback, Escape, a drag saving exactly the selection, and on X11 the hovered window named and saved; on Wayland a crop of the portal still and the ScreenCast picker's refusal cancelling); New Capture (the bar's controls and states over AT-SPI, Close cancelling, a drawn region saved with Enter, Full screen and on X11 the clicked window saved, the Display and Window chords switching the open bar, Enter on a focused segment, Window disabled without a window list; on Wayland Full screen through the portal and Window refused by the ScreenCast fixture); global shortcuts (on X11 the saved Display chord captures, and after a settings change the new chord captures and the old one does not; on Wayland the portal owner starts); and
the recording editor: keyboard trim, play/pause and Save as new, then the Compress comparison, crop with the crop handle sliders, GIF format and a saved 320 × 180 GIF). Run it with `xvfb-run -a dbus-run-session -- /usr/bin/python3
apps/native/gtk/smoke.py --binary apps/native/gtk/target/debug/captures-gtk`.
`--only STEP` (repeatable) runs single steps (`editor` needs `preferences`, which writes the settings it reuses).
Where xdg-desktop-portal is installed (as in orbs), add `GDK_DEBUG=no-portals` so GTK's own file chooser opens in the app's accessibility tree.
`--wayland --injector PATH` runs the same smoke on a private headless Sway
instead (the `sway` from `apps/native/build_wayland_compositor_fixture.sh` on
`PATH`, and `apps/native/wayland_drag_probe` built for its virtual pointer and
keyboard; no X display). It needs `python3-gi`, `gir1.2-atspi-2.0`, `gir1.2-gdkpixbuf-2.0`, `xdotool`,
`at-spi2-core` and `ffmpeg`, plus ImageMagick's `import` for the X11 controls-pixel comparison.
The `recording_controls` step also uses `hsetroot` and `ffprobe`. Run it on a
private Xvfb display with `-noreset`: it records changing desktop colors,
decodes the saved MP4, checks that paused frames were excluded, and exercises
child cancellation, Hide/restore, confirmations, countdown cancellation and
save-on-Quit. It does not exercise a physical microphone or a Wayland portal.
The `wayland_recording` step (with `--wayland`) needs `--wlr-backend` from
`apps/native/build_wayland_portal_fixture.sh` and, optionally,
`--pipewire-daemon` from `apps/native/build_pipewire_fixture.sh`; `--shots DIR`
keeps its screen captures and decoded-pixel report. On the private Sway it runs
the real xdg-desktop-portal, the pinned wlr backend (chooser off), WirePlumber
and PipeWire on a coordinate-encoded desktop: Full screen with countdown,
Pause/Resume (a second portal request, no restore data), a background change, a
child Region screenshot and Hide/relaunch restore; Region drawn in New Capture;
and the backend killed mid-take. ffmpeg decodes each saved MP4 and checks its
pixels against the desktop (first and last Full screen frames, Region corners
and centre); the failed take keeps its segment after Quit. Without
`--wlr-backend` it is skipped; a fixture portal without ScreenCast checks the
refusal.
The recording editor uses `CAPTURES_FFMPEG` and
`CAPTURES_FFPROBE`, then `ffmpeg`/`ffprobe` beside its executable (a package),
then the desktop app's sidecars, then `ffmpeg` on `PATH`.
