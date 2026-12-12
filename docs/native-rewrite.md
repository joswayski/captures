# Browser-free desktop migration

Status: **native is the public app by owner decision: parity gaps are fixed forward on every platform; the gates below remain open follow-up work**.
This rewrite covers macOS, Windows, and Linux, feature by feature rather than one
complete OS at a time. The replacement hosts use AppKit on macOS, Win32 with
DirectComposition/Direct2D on Windows, and GTK4 on Linux. The older egui/wgpu
workbench remains a performance comparator and receives CI-maintenance fixes only.
Public downloads and installed updates now select validated native releases
(see docs/releases.md). No WebView, JavaScript
runtime, localhost server or Tauri runtime belongs in the replacement; the Tauri
CLI only bundles its installers. Tauri/React remains the behavior and visual
baseline.

## Current cutover blockers (November 2026)

Jose approved making native the public app once over-the-air updates worked,
without waiting for every gate in this table. Before the switch, staging updates
passed on his Mac and Windows PC: native to native (1501 → 1502) and Tauri to
native (Tauri 1505 → native 1506), with read-only profile import, startup
acknowledgement and no recovery alerts. Linux was not tested on physical
hardware. The remaining rows are now post-cutover parity work.

The implementation notes below are a chronological record, not a current checklist:
an early slice's "not yet ported" can be superseded by a later slice. Implemented
features, automated checks and physical acceptance are separate milestones.

| Platform | Implemented development app | Acceptance still needed before cutover |
| --- | --- | --- |
| macOS / AppKit | Capture, Preferences, History, previews, screenshot and recording editors | Recording-editor baseline audit recorded (95/95 tests, 96 renders; the End field clipping (2000 shown as 200) is fixed: both trim fields now fit the recording's longest value, verified on the Mac with 633/634 Swift tests passing (1 window-server skip) and inspected 960×760 and 760×540 light/dark renders of a 2 s fixture showing the full 2000; longer durations not rendered) and the trim-end comparison preview fixed (stays inside the exclusive trim end, verified on the Mac before and after); physical keyboard/VoiceOver review, live shipping comparison, full feature, hardware performance and accessibility gates remain open |
| Windows / Win32 | Preferences, History, screenshot and recording editors, including recording crop/comparison, maximum-file-size exports and MP4/GIF format switching | A resident `--live` mode with single-instance forwarding and the shipping tray menu exists; New Capture and Screenshot Display open the Screenshot capture bar for Region and Full screen (physically checked on Windows 11 at 150%, including the tray-flyout and repeat-request fixes); a drawn region moves by its frame, resizes by its corner handles under a W × H label, squares with Shift and follows the Aspect select like Tauri (shared `selection` geometry; unit-tested and rendered offscreen on Windows 11, not physically dragged), Full screen's Display select reopens the bar on another display like Tauri's `switchDisplay` (unit-tested and rendered offscreen; not physically switched on two monitors), and the bar draws the capture guidance chip, Record's options-row slide-in, the ready ping and list pop-in on the shared motion specs (rendered offscreen and unit-tested; live motion not watched) and Window (physically checked on Windows 11 at 150%, including the picked-highlight and off-screen-origin fixes; an unobstructed window partly off the display saves only its on-screen part from the snapshot), with the screenshot countdown scrim (physically checked on Windows 11 at 150%: timing, fresh pixels, Esc and global Esc, reduced motion); Screenshot Region/Window rows and shortcuts now open shipping's bar-less selectors (Region commits on release with the empty-click nudge, Window on click; unit-tested and rendered offscreen, not physically clicked), and the global capture shortcuts with Print Screen and Win+Shift+S takeover open the bar on their target (physically checked on Windows 11 at 150% with injected input: every registered chord, tray rows, recorder release and Quit, about 380 ms key-to-bar in release; Win+Shift+S and Print Screen takeover still need a real key press; with the bar up, chords and tray rows now switch it in place or recapture it through the shared `busy_route`, unit-tested but not pressed physically); the bar takes Tab/Shift+Tab focus with shipping's focus rings, Enter/Space activation and UI Automation (shipping's roles and names through `panel_uia`; unit- and render-checked, not exercised live); the note's Preferences links close the bar and open Preferences scrolled to the row with shipping's 2.4 s `preference-target-highlight` (unit- and render-checked; a live link click not exercised); the bar's blank glass drags it like shipping (unit-tested); saved screenshots join an expanded floating preview stack with the card actions and Clear all (physically checked on Windows 11 at 150%: placement in both corners, the Tauri look, every card action, focus never taken, hidden during New Capture, Restore; the cursor now follows the pointer's current position; Narrator in mouse mode reads every card's buttons, size line and Clear all; Minimize collapses into shipping's pile with the shared poses and an Expand button (rendered against shipping offscreen; fly and staggered fan motion on the shared tweens; no keystone, rear blur or carry; physically checked on Windows 11 at 150%: fly about 520 ms with no blank frames, Expand by click and UIA; that pass found the hover fan never started its frame timer and empty areas swallowed clicks, both fixed after it with shipping's pointer-polled click-through, not yet physically rechecked; Narrator's Insert+Enter on the never-focused pile does not expand it; the 8ce4447b recheck found the hovered pile lacked shipping's accent glow, now drawn from `theme-accent` with the fan (rendered offscreen, not physically rechecked)); cards now arrive, Close streaks out, Delete dissolves into dust and Clear all staggers out with survivors settling, on the shared `preview_motion` timings like GTK (cards rise out of shipping's 3 px arrive blur and a closed card's image streaks under its stepped horizontal blur, rendered on Windows 11; not physically watched); a new card holds shipping's capture highlight, hover eases the card's look (the hovered pile glows without sparkle dots, which were removed), Clear all and Minimize enter, dissolve on collapse and leave with shipping's toolbar motions, Minimize grows into its "Show less" pill while hovered or focused, and a card an open screenshot editor shows wears the "In editor" pill and accent ring (checked live through UI Automation), all at rest under reduced motion (unit- and render-checked on Windows 11); an expanded card's image drags its file into other apps through the shared `drag.rs`, an accepted outside drop dismisses the card and a drop back on the stack shakes it (unit- and render-checked on Windows 11, not physically dragged); Close, Delete, Edit and Clear all show shipping's preview tooltips on the host's shared tooltip fade (unit- and render-checked); clicks still never take focus, but assistive tech can focus a preview button over UIA, Tab walks the buttons, Enter/Space press one and Escape collapses the stack as on GTK, with shipping's focus rings (unit- and render-checked; UIA reports the buttons focusable; SetFocus and keys not exercised live)); Record mode with the Record rows and shortcuts starts a take through the shared recording worker, using the bar's options row (FPS, Max resolution, Show cursor, Show clicks, Desktop audio and Microphone for that take only; physically checked on Windows 11 at 150%: lists by mouse and keyboard, microphone enumeration, reset per take; Esc with an open list closes the whole bar because the shared global Escape owns the key, as in Tauri) with the "RECORDING STARTS IN" countdown and floating controls (Stop, Pause/Resume, Restart and Delete with confirmation, Mute and level, Hide; excluded from captures by default; physically checked on Windows 11 at 150%: all three targets, countdown/Esc, Pause/Restart/Delete, mute, focus/drag, included controls, save-on-Quit; the hidden-controls chord and include hint were fixed after it; frame rates well below the setting (4–30 fps) come from the shared single-threaded openh264 encoder that Tauri also uses (measured in the orb: about 76 ms per 3840×2160 frame, about 18 ms at 1080p; colour conversion about 4.5 ms; openh264 threads/slices gave about 16% on 2 cores and doubled the bitrate), so it is a shared limit rather than a native regression, and Max resolution 1080p is the current workaround; hardware encoding is the likely fix; the HUD's Screenshot opens the bar on Region with Record locked and included controls kept out of the snapshot (the physical pass found it refused with "A capture is already in progress"; it now runs as a child of the take's flow like the GTK host, not yet physically rechecked); hover tooltips use the shared copy and placement (physically checked; the disabled Microphone's tooltip was missing because that button dragged the card, fixed after the pass, not yet rechecked; they now fade over `--dur-1` through the host's shared tooltip, unit-tested, not physically rechecked); UI Automation exposes and invokes the controls with shipping names, announcing name flips and errors (Narrator in mouse mode speaks every control in shipping order; name flips are raised but not spoken because the controls never take focus); Hide shows the "Recording controls hidden" notice with the New Capture keys, click-through and excluded from captures for 6.2 s (physically checked: centred on the controls, click-through, closes after 6.27 s or on New Capture; it now plays shipping's 6 s fade lifecycle on its composition visual, unit-tested, not physically rechecked); no Tab focus by owner decision (a click never takes keyboard focus from the recorded app, unlike Tauri's Windows webview; UIA still invokes every button); History now lists interrupted recordings with Recover and two-step Discard through the shared recovery, physically checked by mouse, keyboard and Narrator; following Tauri a18afc62 the armed Discard is now signal red, disarms after 4 s and reads "Discarding…" while busy, a Recover/Discard error shows under its own row and is announced, and row dates use the History card format (rendered offscreen); the 8ce4447b recheck (Windows 11, 150%, Narrator, UIA inspection) found only Recover and Discard in the UIA tree, so the section's heading and help, each row's title, date line, warning and error are now exposed (heading level 2, text, the error as an assertive alert announced under its row), and Recover/Discard carry the row's title and date as help text (Tauri's buttons have no aria-label, so their names stay "Recover"/"Discard"; Wine test, not physically rechecked); the same pass saw discarding row 2 clear row 1's error, which matches Tauri a18afc62 (one error state, cleared when any row acts), so it is unchanged; a take whose app was force-killed leaves only an unfinished segment that the shared recovery skips, as Tauri does); first-run setup opens shipping's setup window on launch, relaunch and New Capture until it is finished (Ready row and Start capturing through the shared onboarding session; physically checked with keyboard and Narrator; the ready button now pulses shipping's `onboarding-cta-pulse` halo, render-checked offscreen), and finishing it or a quiet launch shows the tray-anchored launch notice (15 s / 5 s, Close and tray left-click dismiss; physically checked; it now arrives with shipping's `startup-arrive` on its composition visual, not physically rechecked; Narrator stayed silent: the 8ce4447b recheck again saw no UIA event on a quiet launch because the announcement was raised as the window opened, while it was still hidden waiting for the tray icon's rect; it is now raised from the shown window (WindowOpened, a structure change and an `ImportantAll` notification, 400 ms after showing so the setup window or tray menu handing focus back does not flush it), which is also the likely cause of the unspoken after-setup notification; neither is physically rechecked); Send Feedback opens shipping's form and sends from the resident app through the shared client (physically checked on Windows 11 including the error alert and Narrator; emoji now draw in colour; the sent state still needs a real send); setup, the launch notice and Send Feedback expose UI Automation with shipping's roles and names (checked with Narrator on Windows 11); the floating update notice opens from live update checks (see the Win32 update notice slice; the 8ce4447b recheck found its caret lost after Hide, no caret from tray Check for Updates, no UIA event on opening and no live `--scene update`, all fixed and not physically rechecked); the rest of the floating previews still need migration from the older host. Format switching still needs physical interaction acceptance; scoped physical editor checks do not establish whole-app parity, performance or accessibility |
| Linux / GTK4 on X11 | Screenshot and recording targets/options, countdown, recording controls, previews, Preferences, History and editors | Virtual-X11 input, accessibility-tree and decoded-media checks are not physical GPU, audio-device, Orca or mixed-DPI acceptance |
| Linux / GTK4 on Wayland | Portal-mediated screenshots, ScreenCast portal recording (Full screen, Window, Region) with the X11 HUD/worker/History flow, and development UI | Headless-Sway portal/PipeWire checks with decoded media are not physical GNOME/KDE, real PipeWire device, Orca or mixed-DPI acceptance; the hidden notice now names the GlobalShortcuts portal's New Capture trigger (or only the tray before one is bound), unit-tested but not checked on a real portal |

Each host must pass feature and Tauri screenshot parity, real-hardware performance
at least as good as the egui host, and accessibility acceptance. Packaging/update
recovery must also be verified for the host being shipped. The owner approved the
November 2026 switch before these gates closed; they remain the parity bar for
follow-up work.

Native migration tooling includes installed profile copy, pinned signature
verification and a stopped-process helper, separately from the opt-in development
updater. macOS/AppImage replacement keeps the previous package until renderer/settings/media startup
acknowledgement; a failed acknowledgement retains recovery files and does not
automatically roll back a possibly running application. Windows uses NSIS; Debian
uses manual package installation. The development helper on all hosts and native
macOS/AppImage updates now carry open editors and ordered screenshot previews
through the existing one-shot readiness marker. Windows NSIS now forwards the same
session via `/ARGS` and waits for the application's matching readiness token before
marking installation complete. Its pinned NSIS transport fixture exercises real
argument parsing and asynchronous launch without modifying an installed app;
physical elevated-upgrade acceptance remains open. This does not restore windows across a Tauri/native cutover or manual
reinstall. See [release recovery](releases.md#native-packaging-and-recovery).

### Unsigned installers package the Win32 and GTK hosts

`scripts/native-preview-build.mjs` now builds the Win32 host for
`x86_64-pc-windows-msvc` (NSIS) and the GTK4 host for `x86_64-unknown-linux-gnu`
(AppImage and `.deb`) instead of the egui/wgpu workbench; macOS still packages
AppKit. Nothing is published: CI builds these unsigned installers only on
dispatch and nightly. Each host answers `--preview-build-info` (`win32`, `gtk`)
with the compiled release version, which the builder checks before bundling it
as `captures`/`captures.exe`, the names the installed app's updater requires.
A release build starts as the resident app on the imported native profile and
holds the package-use lock. Both hosts now have the floating update notice
window (see the Win32 update notice and GTK live update notice slices).
Win32 and GTK now have the startup recovery
companion, readiness handoff and update check/download/install, and Win32 Open
With; see the Win32 and GTK updates slices below. GTK finds the packaged FFmpeg/FFprobe
beside its executable. The AppImage runs GTK with `GDK_BACKEND=x11` (the Tauri
CLI's GTK hook), so Wayland sessions get XWayland. Status: the Linux AppImage and
`.deb` built in an orb; the AppImage launched under Xvfb with an isolated HOME
into first-run setup and created the native profile. Windows MSVC packaging,
Wayland, macOS (unchanged) and every physical install are unverified. This closes
no parity gate.

### Tauri bug sweep parity (a18afc62, 29b686b2)

Preview capture highlight: shipping's `.thumbnail-capture-highlight` (an accent
ring and 18 px glow held for 1 s, then faded over 3.5 s on an S-curve) now plays
on GTK preview cards once their image shows, as a GTK CSS animation with the
curve baked into its stops (checked on Xvfb X11 at 1.2, 2.4, 4 and 7 s). AppKit
already plays it (`preview_capture_highlight`); Win32 does not yet.

On November 12 a review pass fixed these Tauri behaviours. Native parity means
matching them, so each was checked against the shared crates and every host:

| Tauri behaviour | Shared / host status |
| --- | --- |
| Armed Discard is signal red, disarms after 4 s, reads "Discarding…" while busy; a Recover/Discard error shows under its own row; draft dates use the History card format | Win32 matches (28cb2e57; rendered offscreen, not physically rechecked). Shared `history_view::recovery_row` uses the card date format. GTK History now has shipping's Interrupted recordings section above the cards with the same rows, two-step Discard and per-row errors (Recover and Discard checked end to end on Xvfb X11 with fixture bundles; not checked on Wayland or with Orca). AppKit lists them in its own recovery panel, not rechecked against this row. |
| Sizes round across unit boundaries (999,600 bytes is "1.0 MB") | Fixed in all four shared formatters (previews/History, screenshot export estimate, recording editor and compare badges, update notice), so every host gets it. |
| Replacing the open recording starts the editor over (trim, crop, resolution, volumes, mutes, mono, Save disabled) | The shared session already reset its edit; its test now covers crop and audio. GTK's own UI model kept crop, resolution and audio armed and is fixed (checked with AT-SPI on X11). Win32 and AppKit use the shared session; their UI-model reset is not separately rechecked. |
| "Original — W × H" shows the recording's own or cropped size | Matches on GTK, Win32 and AppKit. Possible gap: Win32 shows the raw odd crop size where GTK shows the even `Original` size; not compared with Tauri. |
| Crop moves keep X and Y on whole pixels | Matches: every host uses the shared `after_drag`. |
| A finished video's draft is removed only after History stored it; on failure it is kept, marked Failed and recoverable | Matches in the shared recording session and worker. Native's error lacks Tauri's "could not be added to History" prefix. |
| Clear History continues past an undeletable entry and returns the first error | Fixed with shared `captures_history::delete_each`, used by the shared request (Win32, AppKit, wgpu) and GTK. |
| Saving an encoded capture syncs before rename and removes the temp file on failure | Matches in the shared export publication. |
| Saving a screenshot from its preview records `saved_path` in History | Win32 matches. GTK's Save file used a file chooser and copy, and now saves through the shared save to the configured folder like Tauri (AT-SPI checked). AppKit not rechecked. |
| A rejected Preferences save rolls the UI back to the stored settings | Win32 now reloads the stored settings and resets its switches after a refused save (Wine tests and clippy; not physically checked); shortcut changes already kept the old value. GTK now keeps the stored settings after a refused save and its switches and selects follow them back (checked on Xvfb X11 with a read-only settings folder); like shipping, its folder field no longer saves an empty path and shows the stored folder on leaving. AppKit now matches too: a refused save keeps the stored settings, rebuilds the cards from them and keeps the error in the header; the native Retry button is gone, as Tauri has none (638 Swift tests pass on the MacBook, including the save-error header test, which now also checks a refused shortcut rolls back). |
| The screenshot overlay acts only on the primary mouse button | Win32 handles only left-button messages, so right and middle presses do nothing. GTK's selector gestures are bound to `BUTTON_PRIMARY`, and AppKit's selection views handle `mouseDown`, which is left-button only, so both match. |
| A saved microphone that is not connected shows as "Selected microphone" | Matches on every host through the shared `capture_menu::microphone_selected_label`. |
| Unranged media reads capped at 2 MiB for video | Not applicable: native reads media through ffmpeg, not a webview asset protocol. |
| The Preferences sidebar keeps a clicked section highlighted until the user scrolls, presses a key or clicks the page, and its reading line moves from the top of the view to the bottom with scroll progress so the last sections are reached | GTK matches through shared `preferences::reading_line` (checked on Xvfb X11: About highlights at the end, a clicked Updates stays highlighted there). Win32 and AppKit still use the top probe with an at-end fallback; not changed here. |
| Capture-bar shortcuts respect the disabled Record and Window buttons; window targets can be chosen from the keyboard | GTK: screenshot shortcuts already skipped a disabled Window; Record shortcuts now also skip a disabled Record or Window (d2bf8ade). New Capture on X11 has a click-through "Select <window>" button per window (Tab highlights it like hover, Enter/Space selects it, auto-start honoured), checked on Xvfb X11 with two windows; like Tauri the targets precede the bar in Tab order. GTK lists windows synchronously, so the loading tooltip does not apply. AppKit added keyboard targets in 757f4fab. Win32 not rechecked. |
| Screenshot editor Undo coalescing and no zero-size shapes | Shared `EditorSession` amends one Undo step for repeated `Request::Live` edits with the same key; GTK sends slider and field drags live, keyed by field and layer, so a drag is one Undo step. GTK creates no shape or line unless the pointer moved at least 3 screen px. Audited in code, matching; no change. Win32 and AppKit not rechecked here. |
| Screenshot editor arrow keys: nudge the selected layer 1 px (10 with Shift), but not while a dropdown uses the arrow; zoom-scaled drop shadows | GTK had no arrow-key nudge at all; it now nudges the selected unlocked layer through shared `LayerEdit::Translate` as one Undo step per run, and leaves arrows to a focused dropdown, popover, slider, number field or list (checked on Xvfb X11: five Shift+Right move a rectangle 50 px, Down in the zoom dropdown does not move it, one Undo reverts all five). Shadows: GTK shows the shared renderer's document-resolution frame scaled to the zoom, so the shadow already scales with the canvas. Win32 and AppKit not rechecked here. |
| Screenshot editor drafts kept for edits made during a save; a slow "Save file" result is not applied to a newer saved-recording notice | Every native editor saves on its single editor worker, so edits made during a save queue behind it and keep their draft; native also keeps the editable draft after a save by design (91f84c49). GTK now has shipping's "Recording ready" notice when a recording editor closes (Save file through `SaveRecording`, then Show in Folder; one notice at a time, so a later one replaces it), alongside the take's preview card, and each card applies only its own Save file result (weak card handle). Win32 shows the same notice from the resident app (`recording_ready.rs`: Save file through `SaveRecording`, Show in Folder, the shared `recording-saved-lifecycle`, excluded from captures, closed by a new capture); a save result that arrives after the notice was replaced or closed is dropped with its channel. |
| Screenshot editor Undo coalescing, zoom-scaled shadows, no zero-size shapes, dropdown arrow keys, drafts kept during save; overlay acts only on the primary button; capture-bar shortcuts respect disabled states and window targets take the keyboard; Preferences rollback on rejected save, sidebar highlight, "Update failed / Try again", "Selected microphone", folder commits on blur/Enter; late saved-notice results ignored | Not yet audited on native hosts; open parity items. |

### GTK polish pass (November 19)

A side-by-side pass of the GTK host against the Tauri harness, plus idle cost:

- The screenshot and recording editors polled their worker channel every 16 ms
  for as long as the window was open. Worker results and playback frames now
  wake the UI thread when they arrive (`src/wake.rs`). Measured in an orb
  (debug build, Xvfb, 10 s with an idle window): 621 main-thread wake-ups and
  50–60 ms of CPU before, 0–1 wake-ups and 0 ms after; renders are byte-identical.
- History's Delete is shipping's raised chip over the thumbnail (88% raised
  surface, subtle border, small shadow, full-strength icon; signal red on hover)
  instead of a borderless, faint icon.
- Screenshot editor: the canvas W/H fields centre their value and show
  shipping's stepper column, the zoom preset uses the body font with its
  chevron at the far edge, and rail tools are centred 38 px squares.

- Recording editor: Fit and 100% share the wider label's width; the Crop & size
  card uses shipping's 16 px check rows in the text colour with its 16 px gap
  above Lock aspect ratio (a more specific rule had been winning with 8 px),
  6 px and 4 px field gaps, and no steppers on disabled number fields; the
  Quality mode and Quality selects stop at shipping's 430 px.

- Resident app on X11: the vendored `global-hotkey` event thread polled the X
  connection every 50 ms for as long as shortcuts were registered, in the Tauri
  app as well as the GTK and wgpu hosts. It now blocks until a key event or a
  register/unregister command arrives. Orb measurement of a quiet GTK tray
  launch over 20 s (debug build, Xvfb): 403 wake-ups and 30 ms of CPU before,
  2 wake-ups and 0 ms after. Key events are no longer held for up to 50 ms.

Status: X11 only, under Xvfb with software GL: renders compared with the Tauri
harness in both appearances, and the History, Preferences, editor and recording
AT-SPI smoke steps pass; for the hotkey thread, the private-X11 Escape test and
the live, capture, tray and shortcuts smoke steps pass. Wayland (which uses the
GlobalShortcuts portal, not this thread), real GPUs and Orca are not rechecked.
Windows and macOS are unchanged by this pass.

## Host direction

Captures goes fully native on every platform (owner decision, November 2026,
after real-GPU benchmarks: a Win32/DirectComposition/Direct2D build used about
10× less CPU per frame than egui on Windows, about half the memory and a faster
first frame; AppKit beat egui on memory and key-to-screen latency on macOS).

- **macOS:** AppKit, as today.
- **Windows:** Rust `windows` crate with Win32, DirectComposition, Direct2D,
  DirectWrite and UI Automation. Starts from the Caper benchmark reference
  (`joswayski/caper`, branch `bench/win32-native-reference`).
- **Linux:** GTK4 (`gtk4-rs`) in `apps/native/gtk`, with Captures controls drawn
  through GtkSnapshot from the shared tokens, and AT-SPI from GTK.

Both new hosts reuse the shared Rust capture, media, session and settings
crates and the generated tokens, and are built on retained widgets or layers
that redraw only what changed, with composition-only motion. The egui/wgpu
workbench gets only the fixes needed to keep CI green. It keeps running until
each platform's replacement passes: feature parity, screenshot parity with
Tauri, performance at least as good as the egui host on real hardware, and
accessibility. Work starts where egui was heaviest (Preferences hover, editor
zoom and resize). None of this promotes native to production without the
owner's approval.

The first GTK4 slice is Preferences: the shipping sidebar (brand mark and
section list that follows scrolling), header with Capture History, and the
General and Capture cards with token-drawn switches (32×19 pill, 13 pt knob
easing over `--dur-3`, hover border, focus ring, AT-SPI switch role and
checked state). Whole rows toggle, settings save through `captures-settings`,
and the login item is queried off the UI thread with the shared
`login_item`. Compared side by side with the Tauri harness at 880×660 under
Xvfb; CI renders it headlessly in both appearances. Not yet ported:
Appearance, Shortcuts, Recording, GIF export, Updates and About cards, Find,
compact layout, and every other window. Linux real-hardware performance and
Orca checks wait for the owner's Linux PC. Windows, macOS: unchanged.

The first Windows slice (`apps/native/windows`) is the same Preferences surface
on Win32 with DirectComposition, Direct2D and DirectWrite (system Segoe UI
Variable): the sidebar with scroll-follow, the header with Capture History,
and the General and Capture cards with token-drawn switches. Every node has
its own composition surface; hover and active states cross-fade on the
compositor, the knob slides 13 px as a compositor animation over `--dur-3`,
and scrolling moves the card column's visual, so hover repaints at most one
32×19 switch track. UI Automation exposes the window, the section buttons
(Invoke), the cards as groups and the switches (Toggle pattern, name and help
text). Whole rows toggle, settings save through `captures-settings`, and the
login item runs off the UI thread with the shared `login_item`. Capture
History… does not open anything yet. Card shadows approximate the blur, and
the scrollbar has no drag. `--screenshot` renders offscreen in both
appearances in CI on windows-2025, where the renders matched with real Segoe
UI. The interactive window, DPI changes, composition animations,
real-hardware performance and Narrator are not yet verified. macOS, Linux:
unchanged.

The second Windows slice adds the Appearance card and the Capture card's
folder row in shipping order. Interface theme is the shipping segmented
control (System/Light/Dark) whose indicator slides over `--dur-4`; choosing a
mode or one of the ten accent chips (swatches from the generated
`themes.css` tokens, Custom derived like `shared/themes.ts`, a check on the
selected chip) saves through `captures-settings` and re-themes every surface
live. Save captures to shows the folder read-only beside Choose…, which opens
the system folder picker (`IFileOpenDialog`, `FOS_PICKFOLDERS`) and saves the
result. Hover on segments, chips and Choose… cross-fades layers on the
compositor without a redraw. UI Automation exposes the segments and chips as
radio buttons (SelectionItem) in groups with the Selection pattern, the
folder as a read-only Edit (Value) and Choose… as a button (Invoke). The
folder field is read-only rather than an editable text field, and the
indicator snaps to the new segment's width as it slides. Not yet ported: the
custom colour editor, Shortcuts, Recording, GIF export, Updates and About
cards, and the compact layout. Windows: cross-compiled only
(`x86_64-pc-windows-gnu`) and rendered offscreen under Wine with substitute
fonts, which ignores Direct2D layers. The picker, live re-theming,
animations, DPI and Narrator need a real Windows run. macOS, Linux:
unchanged.

The third Windows slice adds the Shortcuts and Recording cards after Capture,
plus fixes from the first real-hardware run: an external resize now
presents synchronously, and messages sent from other threads wake the loop.
(The second run found that this wake message reposted itself during the
drain, spinning a core and starving input and frames; only the loop now
clears the pending-wake flag.)
Node surfaces also snap both edges to device pixels, which removes the 150%
seam under the header. The Interface theme and accent groups are each one
Tab stop with arrow keys, and sidebar sections report the one in view.
Shortcuts has the platform intro, the Windows screenshot-key row with Open
(Windows keyboard settings), and seven recorders. A recorder shows key caps,
records a chord from its scan code through the shared `record_shortcut`
policy, and shows Invalid messages and `captures-settings` validation errors
(empty or duplicate shortcuts) below the field. It saves Complete chords and
cancels on Esc or blur. Recording has the format, frame rate, maximum
resolution, countdown and microphone selects, then the five toggles in
`RECORDING_TOGGLES` order. Microphones come from
`captures-recording-platform` (cpal/WASAPI) on a worker thread, with the
shared loading and missing-device rows. The selects are token-drawn
`CustomSelect`s whose listbox is a composition overlay placed by the shared
`controls::select::layout`. It pops in on the compositor, and the active row
is the only redraw on hover or arrows. Keys come from `controls::select::key`,
plus one-second type-ahead, wheel scrolling and outside-click close. UI
Automation exposes ComboBox (ExpandCollapse, Selection, Value) with ListItem
options (SelectionItem; the active option is the focused element), recorders
as toggle buttons with a read-only Value and a notification for new errors,
and Open as Invoke. Not in shipping: Delete or Backspace on a focused recorder
restores its default. Global hotkey registration and the GIF export, Updates
and About cards were not ported yet in this slice (later slices added all of
them). Windows: cross-compiled only
(`x86_64-pc-windows-gnu`) and rendered offscreen under Wine with substitute
fonts. Resize, the seam fix, key recording, the listbox, microphones and
Narrator need a real Windows run. macOS, Linux: unchanged.

The fourth Windows slice finishes the Preferences cards in shipping order.
GIF export is a three-column grid of the shared frame rate, maximum width and
palette selects, which save through `captures-settings`. Updates shows the
same development state as the AppKit and wgpu hosts: the build version and
"Native development" channel, a disabled Check Now at the shared action width
with "Updates unavailable" below it, then the "Show what's new on update
notices" switch. It has no update worker, release channel or download;
shipping's update states (available, installing, errors) are not drawn.
About is shipping's Send feedback row. Its Open was a no-op until the
Feedback window was ported; it now opens Feedback, like the tray. Tauri's About has no version, links or licences,
so neither does this one. UI Automation exposes the version and status as
text, Check Now as a disabled button and both Open buttons as Invoke, named
with their row titles. Not yet ported: Preferences Find (it needs a
token-drawn editable text field), the custom colour editor and the compact
layout. Windows: cross-compiled only (`x86_64-pc-windows-gnu`) and rendered
offscreen under Wine with substitute fonts. Narrator and real-hardware
rendering need a Windows run. macOS, Linux: unchanged.

The fifth Windows slice adds a reusable token-drawn single-line text field
(`apps/native/windows/src/textfield.rs`) and builds shipping's Preferences
Find on it. The field keeps UTF-16 text with a caret, an anchor and an
inline IME composition. It supports click, drag, double-click word and
triple-click selection; Home/End, arrows and Ctrl+arrows, with Shift to
extend; Backspace/Delete by character or word; Ctrl+A/C/X/V, Ctrl+Insert,
Shift+Insert, Shift+Delete and Ctrl+Z/Y undo. IMM32 composition is drawn
inline with an underline, and the candidate window is placed at the caret.
The IME is associated only while a field has focus. The caret is its own
composition visual: it moves by offset, and it blinks at the system rate as a
repeating compositor animation, with no timer or redraw. Typing redraws only
the input's text surface. UI Automation exposes the input as an Edit with
Value (writable) and Text/Text2 patterns (character and word ranges, caret,
selection and bounds), inside a search landmark with the live match count
and Invoke buttons. Find follows `usePreferencesFind`: Ctrl+F opens the bar
as a second header row and selects the query. It matches card headers,
rows, shortcut rows and grid cells by their text content with the shared
`find_matches`, and shows the shared count label ("1 of 2", "No results").
Matches get the selected fill, and the current match gets the accent ring
and glow, each on its own retained surface behind the card content. The
current match smooth-scrolls to the centre. Enter, F3, Ctrl+G and their
Shift forms step and wrap. Escape or Close hides the bar but keeps the
query. `--find <query>` renders the bar with a typed query. Not ported: the
custom colour editor and compact layout. Windows: cross-compiled only
(`x86_64-pc-windows-gnu`); Linux runs the editing model's unit tests. Under
Wine (substitute fonts) the layout matches the Tauri harness at 880×660.
Wine's DirectWrite has no hit-testing and its Direct2D does not apply
layers, so the caret position, the selection and the disabled-button fade
need a real Windows run. So do typing, IME (Japanese, Chinese, Korean),
clipboard, Narrator and performance. macOS, Linux: unchanged.

Two parity fixes from the third real-hardware pass follow. Alt+Down and
Alt+Up now open a focused select, as in shipping and in Windows combo boxes.
They arrive as system keys, and Alt+F4 and the system menu still go to
DefWindowProc. The header now shows shipping's save status to the right of
Capture History: "Couldn’t save changes: …" with ! until the next save
(November 2026: successful saves no longer show "Changes saved", on every
host). It is a token-drawn pill on its own
surface and pops in; History moves by offset. Every failed `captures-settings`
save is routed through it, including duplicate or empty shortcuts. Saves are
synchronous, so shipping's brief "Saving changes…" state is skipped. UI
Automation exposes the status as polite live text and raises a notification
when it changes. The recorder's own error line now follows shipping: it
shows only invalid recordings and clears on Esc, blur, completion and the
next recording. Windows: cross-compiled only. Under Wine the pill positions
match the Tauri harness at 880×660 (the ✓ needs real Segoe UI). Alt+Down,
the status timing and Narrator need a real Windows run. macOS, Linux:
unchanged.

The sixth Windows slice ports the Custom accent's color editor. Selecting
Custom shows shipping's `.custom-theme-editor` under the accent grid, with
no rule above it. It has the heading, Reset colors, and two fields (Accent,
Recording signal), each with a color well and a hex input. The wells open
Captures' own color picker (`color_picker.rs`, see the custom color picker
section), without its opacity track. The hex inputs reuse the token-drawn text
field (uppercase, `maxLength` 7) and commit like `commitHexValue`: on blur,
Enter or window deactivation, a valid value is normalized with the shared
`captures_settings::theme::normalize_hex_color` and saved. Anything else,
or Escape, restores the saved value; Escape does not close Find. Every
change re-themes live. The custom palette now comes from the shared
`captures_settings::theme::custom_colors`, as in the wgpu host, instead of a
local copy. UI Automation follows shipping: a "Custom theme colors" group
holding the heading and field copy as text, Reset colors (Invoke), "Accent
color picker" buttons with a read-only Value, and "Accent hex value" Edits
with Value and Text. The editor is one Find target. Deviation: the
rainbow wash is drawn without its 32 px blur, mixed into the canvas.
Windows: cross-compiled only; Wine renders at 880×760 match the Tauri
harness. The color picker, typing, Narrator and live re-theme need a real
Windows run. macOS, Linux: unchanged.

The seventh Windows slice adds shipping's narrow Preferences layout
(`@media (max-width: 720px)`). At 720 DIPs or less the sidebar is hidden:
it leaves hit-testing, the Tab order and the UI Automation tree, as with
`display: none`. The header and cards span the window. Inline rows (Interface
theme and the selects) put the control below the copy, `--s-4` apart and
full width, with the segments in equal thirds. The accent chips and the
Recording and GIF select grids drop to two columns and wrap, `--s-5` between
rows; the custom color fields were already two columns. The layout switches
live: each layout reads the width, and WM_SIZE lays out and presents
synchronously. Measured against the Tauri harness at 600×660; the cards are
10 px narrower because the host reserves a classic scrollbar, which the
headless harness overlays. Windows: cross-compiled only; Wine renders at
600×660 and 880×660 in light and dark. Live resizing across the breakpoint
and Narrator need a real Windows run. macOS, Linux: unchanged.

The eighth Windows slice adds Capture History as a second Win32 window
(`apps/native/windows/src/history.rs`, 1020×720, min 640×440). Preferences'
Capture History opens it, Back to Preferences returns, and
`--scene history` opens it directly (with `--screenshot` for offscreen
renders). It follows shipping `CaptureHistory`/`HistoryCard` with the copy,
card model, dates and grid geometry from `captures_app::history_view`. It
has the header (Back, title, 60ch lede, two-step Delete all with Cancel and a
4 s timeout), filter pills with counts (empty filters disabled), the page
error, the loading, empty and filtered-empty states, and the auto-fill card
grid (one column at 720 px or less). Cards show a thumbnail, the two-step
trash (a missing recording goes in one click), date, details, dropped-frame
warning, two actions and an inline error that grows its row. Entries load
off the UI thread. `preview.png` is decoded through WIC at display size on
one worker thread, with a 36-thumbnail cache. The grid is virtualised: card
slots exist only for rows in the viewport, and a card that scrolls out
releases every surface. Hover layers, focus rings and the 2 px card lift are
compositor animations, and nothing redraws at idle. Recordings' Save file
(`SaveRecording` into the Captures folder) and Show in Folder
(`SHOpenFolderAndSelectItems`) work. Tab, Enter/Space, arrow keys between
cards (`Grid::step`), Page Up/Down, Home/End and the wheel all work. UI
Automation mirrors the DOM: the filter group with Toggle buttons
(`aria-pressed`), the "Recent captures" region of article groups, Invoke
buttons whose names follow the two-step states, an h1, alerts and
IsOffscreen for virtualised cards. Missing: Edit, Restore and the thumbnail
open action are disabled until this host has editors and floating previews;
there is no secondary-click menu (Copy image, Save image), no file drag
out, no interrupted-recording recovery section, and no live reload on
`capture-history-changed` (reopening reloads). Native Windows checks also
render History in light and dark from a 24-entry fixture. Windows: cross-compiled only; Wine renders
at 1020×720 (fixture and empty, light and dark) match the Tauri harness
layout. Wine draws disabled buttons at full opacity because it lacks layer
opacity. Rendering, thumbnail decode at 150%, hover, scrolling, Explorer
reveal, performance and Narrator need a real Windows run. macOS, Linux:
unchanged.

The ninth Windows slice is the first screenshot editor slice
(`apps/native/windows/src/editor.rs`, `editor_uia.rs`), one Win32 window per
artifact. History's Edit now opens it for screenshots (recordings' Edit,
Restore and the thumbnail open action stay disabled), and
`--scene editor --artifact ID` opens it directly or renders it offscreen. It
follows the GTK4 and AppKit editors and the shared `captures_app::editor_*`
modules: `editor_chrome` copy and geometry, `editor_viewport` zoom math,
`EditorSession` on one worker thread (rendering, undo and redo, drafts,
export and clipboard encoding never run on the UI thread), `editor_export`
plans with the `timestamp_stem` name, and drafts beside the history root, so
a `--profile` run stays inside its directory. It has the shipping header
(the Canvas group, Undo/Redo, the zoom group with Fit, the slider and
Ctrl+wheel, and Add images), the restored-draft banner, the tool rail with
Select, Crop, the Shapes flyout (rectangle, ellipse, line, triangle and the
rest of `SHAPE_TOOLS`), Arrow and Freehand, the checkerboard canvas with
middle-drag and wheel panning, and the Layers/Properties sidebar with its
resizable separator (drag, Left/Right by 10 or 40 px with Shift, Home/End,
Enter or double-click to reset). Layer rows select, hide and lock. The
export bar has Copy image (PNG plus `CF_DIB`), Save as new file (hidden when
the format can only save a copy, as shipping does) and Save with its notice
and hint. Save never falls back to the default folder when the settings file
exists but can't be read: it reports that error. The image is one surface at
document resolution, uploaded only where an edit changed pixels, and zoom
and pan are a compositor transform on its visual. The overlay redraws only
the union of its old and new boxes, chrome hover and focus are compositor
fades, and nothing redraws at idle. UI Automation follows the DOM: the
"Canvas" and "Canvas zoom controls" groups, the "Canvas zoom" slider and the
separator with RangeValue and value text, the "Screenshot tools" navigation
of Toggle buttons, Shapes with ExpandCollapse and its menu of SelectionItem
radio items, the canvas, Layers and Tool properties regions, layer rows with
Toggle buttons, and a live notice. Missing, drawn and exposed as disabled:
the Text and Eraser tools, canvas width and height editing, Trim edges,
Background color, the zoom preset select, Add images and add layer, the
layer menu, rename and reorder, Export settings, filename editing, Change…
and the format select. There are no per-tool property sections, no layer
thumbnails, no recording editor and no image drop. Native Windows checks
also render the editor from a one-artifact fixture in light and dark.
Windows: cross-compiled only; Wine renders at 1280×840 in light and dark
match the Tauri harness layout. Wine needs a substitute mono font, and it
draws disabled controls at full opacity. Drawing, zoom and pan smoothness,
DPI, clipboard, saving, performance and Narrator need a real Windows run.
macOS, Linux: unchanged.

The tenth Windows slice is the second screenshot editor slice
(`apps/native/windows/src/editor/props.rs`). Tool properties now has
shipping's sections from `ScreenshotEditor.tsx`: new-tool defaults for the
shapes, Arrow and Freehand (the Shape picker for grouped shapes, Stroke,
Color or Stroke color, Size, Opacity, Filled shape and Fill color, Drop
shadow with Shadow color, Opacity and Blur) and the same controls for a
selected shape or freehand path, in shipping's order for each. Defaults are
window-local, seeded once from the session's `initial_annotation_style`
like GTK and AppKit; edits to a selection are layer edits, and slider drags
are `Request::Live` edits (one undo step, the latest waiting behind the one
in flight). Swatches, the active ring and the custom tile follow
`editor_chrome::colors` (`grid`, `swatch_active`, `custom_seed`); the custom
tile opens Captures' color picker. Each control is its own retained node,
so hover and focus are compositor fades and a value change redraws only
its control; the section body scrolls under the sticky heading by moving
its visual. UI Automation: check boxes with Toggle, sliders with RangeValue
and value text, the "Shape" group of pressed buttons, and color-field groups
named by their legend with swatch buttons. `--tool KEY` starts the editor
with a rail tool or shape, for renders. The Text tool
(`editor/text.rs`) follows the GTK4 protocol: a click places a new
rounded-box label in the drawing color at the session's initial size (or
opens the label under it; double-click with Select does too), typing is
coalesced into one in-flight `UpdateTextInput`, Enter adds a line, and
Escape, Tab, another tool or a click elsewhere commits with `FinishTextInput`.
The host draws the open label in the overlay at `inline_editor_layout`
geometry with its bundled face (an in-memory DirectWrite font set from
`editor_fonts::bundled`), with selection, IME composition and a caret
visual that blinks on the compositor; the text model is the Preferences
field's in multiline mode. Text layers, images and closed shapes show
selection grips; dragging one previews `LayerEdit::Resize` on the worker
(one request in flight, `preview_drawing_with_geometry`) and commits once
on release, with Shift on a corner keeping proportions, so the shared
`ResizeDrag` gives labels the README's side, top/bottom and corner rules.
The open label is an Edit with the Value pattern named "Edit text on
canvas". The Eraser (`editor/eraser.rs`) has shipping's section (intro, the
"Eraser mode" group of Wand, Erase and Restore, Tolerance with its marks and
Contiguous only for Wand, Size and Softness for the brushes, and the hint),
with window-local settings at shipping's defaults. Wand sends
`RemoveImageBackground`; a brush stroke previews `PaintImageBackground` on
the worker and commits once on release; the `brush_cursor` ring (dashed for
Restore) follows the pointer in the overlay and hides the system cursor,
which shows not-allowed off an image. Trim edges is a working button
(`TrimCanvas`, enabled by the session's `can_trim`), and the restored-draft
banner's text ellipsizes before Dismiss. Missing in this slice: the brush
preview tile, Trim's hover preview, the canvas W/H fields and Background
color (all since ported, below), the zoom preset select, layer thumbnails, rename and reorder, the eraser paragraphs as UI Automation text (since ported, below), shadow X/Y offsets, the line and arrow Curve
control, and the text (style picker, size, format), image and crop
sections; outlined labels draw without their outline while open.
Windows: cross-compiled only; Wine renders of Rectangle, Arrow, Freehand
and Ellipse (dark) match the Tauri harness rows within a pixel. Wine has no
geometric layer masks, so the custom tile's wedges are unclipped there.
macOS, Linux: unchanged.

Hardware pass 8 fixes on the second editor slice: the inline label's caret
keeps blinking after a relayout (only its compositor animation sets its
opacity), the restored-draft banner is opaque over the header surface,
draft autosave waits while a label is open instead of failing, and brush and
grip previews go at most every 33 ms with the worker idle at least as long
as the last preview took. A full brush preview re-renders the document in
the shared session (about 45 ms at 3840×2160, measured on Linux), so
an incremental shared preview remains the real fix. In `captures-app`, a
side grip no longer snaps its perpendicular edges, which had rescaled a
label's type while setting its wrap width; a test covers it. Windows:
cross-compiled only. macOS, Linux: the shared side-grip fix applies to
their editors too; not run there.

Hardware pass 9 fix: closing a Win32 editor with a label open no longer
drops the label. Close hides the window and queues, behind every accepted
edit, the newest coalesced live edit, the label's text and its commit (as
shipping and the AppKit host commit on close), then the draft flush; the
window goes when the flush reports back or after shipping's 400 ms close
budget. The worker finishes its queue after the window is gone; quitting,
`WM_ENDSESSION` and reopening the same capture wait for it for at most 5 s.
Windows: cross-compiled only. macOS, Linux: unchanged. The GTK4 host's
close handler also autosaves without finishing an open label first, so it
may have the same gap; not checked on hardware or changed here.

Incremental background-brush preview (shared `EditorSession`, used by the
Win32, GTK4 and AppKit editors through the same requests): a growing stroke
keeps its edited image between previews and stamps only the new segments
(`editor_image_background::paint_stroke_from`). Where nothing but the
brushed image paints near the new segments (each other layer's stroke,
arrow heads, outline and drop shadow, with margin), only their area is
rendered again, as its own canvas moved by whole pixels, and pasted into
the previous frame; otherwise the whole frame renders as before. A test
checks every few prefixes of an erase and a restore stroke against fresh
full renders: identical for whole-pixel and fractional offsets at natural
size, and within one premultiplied level for a scaled image, whose bilinear
weights f32 rounds differently from a moved origin. At 3840×2160 (release,
Linux, Erase size 28, 60 growing previews) a preview went from a 74.6 ms
median to 16.1 ms (the stroke 4.53 s to 1.06 s); crossing a rectangle,
where previews near it render everything, from 50.6 ms to 23.9 ms (3.04 s to
1.70 s). Commits are unchanged. Windows: cross-compiled only. Linux: shared
tests run. macOS: not run; the AppKit host's requests are unchanged.

Win32 editor snap guides: moving a layer now previews through the shared
`LayerEdit::DragMove` on the worker, one request in flight and throttled like
grips, and commits the same snapped move (it was an unsnapped `Translate`).
Moves and grip resizes draw the preview's alignment guides like
`.screenshot-align-snap-guide`: a 2 px accent line across the canvas with an
approximated 10 px accent glow. A click below shipping's 3 px threshold
neither previews nor moves. Windows: cross-compiled only; guides appear only
mid-drag, so no offscreen render shows them. macOS, Linux: unchanged.

Win32 editor preview pixels: the worker now sends only the changed
rectangle, converted to premultiplied BGRA, and the UI patches it into a
buffer it owns. Before, the worker converted into a shared `Arc` buffer
that the UI still held, so every preview copied the whole image, and a
second preview arriving before a frame widened the pending upload to the
whole image. Now pending uploads merge into one rectangle. At 3840×2160
(release, Linux, Erase size 28, 60 growing previews, three runs), the
host's part of a preview went from 9.1–9.6 ms (5.5–5.9 ms full-image diff,
3.5–3.7 ms copy-on-write) to 5.5–5.9 ms, which is now all diff. That is
330–350 ms instead of 530–580 ms per stroke, next to the shared preview's
about 16 ms. The diff stays until the shared preview reports its damage
rectangle (a `crates/*` change, not made here). The shared preview also
clones the full frame (about 3.2 ms) before pasting the region. Windows:
cross-compiled only; the on-screen upload is not run here. macOS, Linux:
unchanged.

Hardware pass 12 fix: the Win32 Properties heading names the selected layer
only under Select, a grouped shape tool or Arrow (shipping's
`toolShowsTransformChrome`). Other tools show their own label, so Eraser
with a rectangle still selected reads "Eraser", as in Tauri. Windows:
cross-compiled only. macOS, Linux: unchanged.

Win32 editor Text sections: a selected label shows shipping's Text style
picker (a menu of the seven presets, each with its preview), the Text
textarea, the Font select and the Size number input, Bold, Italic and the
three alignments, Text color, Text background with its Background color,
and the drop-shadow rows. The Text tool shows New text style and New text
size, which are window-local like shipping's defaults and used for new
labels. Edits go to the shared session as `EditText`; typing and Size are
live, so each field is one undo step. A preset keeps an existing plate
color. The new number input (26 px stepper column, Enter or blur commits,
arrows nudge) and the textarea both use the shared text-field model, with
the clipboard, IMM32 and a caret that blinks on the compositor. The popups
are retained surfaces with a compositor-moved highlight row, placed by
shipping's `positionMenu` and the shared select layout. While an input or
the select has focus, editor shortcuts stay off, as in shipping. UIA:
the style trigger is a Button with ExpandCollapse, its menu has
SelectionItem menu items, Font is a ComboBox over a list, the inputs are
writable Edit/Value controls with Increase and Decrease buttons, and the
format buttons are toggles. An open outlined label draws as a glyph-outline
stroke. `--select LAYER` renders with a layer selected. Deviations: the
style menu also takes arrow keys (shipping's is pointer-only), and the Font
select uses Captures' listbox instead of the system dropdown. Gaps: Shift
rotation snap (the host has no rotate handle yet) and the textarea's
resize grip. Windows: cross-compiled only; Wine renders of a selected label
and of the Text tool look right in light and dark (substitute fonts); the
popups, typing, IME and UIA need a real Windows run. macOS, Linux:
unchanged.

Shared brush-preview damage: `DrawingPreview` gains an additive `damage`
field. A growing background-brush stroke reports the canvas rectangle it
changed and a `Weak` to the frame it changed it from; every other preview
reports `None`. The region paste reuses the previous frame in place when
nothing else holds it, instead of cloning the whole frame, and still
returns a new allocation, so the `Weak` never matches the changed frame. A
test checks that no pixel outside the rectangle differs from the frame
before; the incremental-equals-full test still passes. At 3840×2160
(Linux release, Erase size 28, 60 previews) the shared preview's median
fell from 22.6–22.8 ms to 11.3–11.9 ms. GTK4, AppKit and the
FFI ignore the new field. Windows, Linux: shared tests run on Linux.
macOS: not run; its FFI response is unchanged.

The Win32 editor uses that damage: while a brush stroke's previews each
report damage relative to the frame on screen, the worker converts and
sends only that rectangle and keeps a `Weak` to the frame, so it no longer
diffs the whole image or pins the frame against the shared in-place paste.
The first frame without damage is diffed against the last undamaged one,
widened by everything the stroke showed. At 3840×2160 (Linux release
benchmark of the worker path, Erase size 28, 60 previews) the host's
per-preview cost fell from 5.6–6.0 ms to 0.02 ms, and a preview from
27.1–27.5 ms to 12.7–13.6 ms in total; the upload grows from about 5,100 to
7,200 pixels per preview, since the damage is a bound rather than a diff.
Windows: cross-compiled only. macOS, Linux: unchanged.

Properties after undo and redo (hardware pass 13): a reply that changes
the selected layer now redraws the panel even when the shared control
values are equal, so a label's Bold, Italic, alignment, Style, Font and
Size repaint, including their hover layer. A focused Size or Text field
follows the document like shipping's `draft.source`: a value it did not
set itself replaces its text, unless a queued edit already supersedes the
reply. Windows: cross-compiled only. macOS, Linux: unchanged.

Properties scrolling (hardware pass 13): the Properties body gets
shipping's thin scrollbar (`base.css`: a 10 px gutter, a 4 px
`--border-strong` pill that turns `--text-faint` on hover). It is its own
surface, moved on the compositor; the thumb drags and the track pages.
Tool properties exposes the UIA Scroll pattern and raises its scroll
percent when it moves, and every control in it exposes ScrollItem, so a
UIA client can bring an offscreen control into view before clicking at
its rectangle (clicks at an offscreen control's reported rectangle land
outside the window). The wheel path scrolls in a synthetic Wine test; why
it did nothing on hardware is not reproduced here. Windows:
cross-compiled only. macOS, Linux: unchanged.

The open label's text (hardware pass 13) no longer sits on the CSS
baseline: the committed render centres each row's ink in its 1.25-em line
box, so the inline editor measures the first row's glyph outlines and
places that ink the same way, and the label no longer jumps on commit
(for Nunito Bold at 48 px the ink moves up about 6.7 px). Later rows keep
uniform line spacing, so a multi-line label whose rows have different ink
heights can still shift by a pixel or two. As in shipping, the Properties
Text field shows the open label's text and follows typing. Windows:
cross-compiled only. macOS, Linux: unchanged.

4K brush strokes on the UI thread (hardware pass 13): the image is now a
tiled `IDCompositionVirtualSurface`. A brush preview changes about 7,200
pixels of a 3840×2160 frame, but a partial `BeginDraw` on a plain surface
can carry the rest of its previous buffer (about 33 MB) into the new one;
tiles keep each update to the tiles it touches. That cost scaled with the
image, as pass 13 measured, and fell when a stroke crossed a rectangle
and previews slowed to full renders. The overlay also stops redrawing
from the selection outline to the brush ring on every pointer move: when
only the ring moves, it redraws just the ring's old and new boxes. This
can't be timed without Windows (Wine has no DirectComposition), so the
per-preview gain is reasoned from sizes and needs a hardware run.
Windows: cross-compiled only. macOS, Linux: unchanged.

Label undo steps (hardware pass 13): shipping commits every Size change
(stepper, arrow key or valid typed value) and every keystroke of the Text
field as its own undo step, so this host no longer folds them per focus
session. Changes made while the worker is still busy are still sent as one
(only the latest waits), so very fast typing can merge a few steps. The
steppers stay "Increase" and "Decrease", as shipping's Size field has no
`ariaLabel`, and the colour swatches stay plain buttons (Invoke), as
shipping's carry no `aria-pressed`. Windows: cross-compiled only. macOS,
Linux: unchanged.

An open outlined label strokes its glyphs with round joins, like shipping's
canvas (`lineJoin = "round"`) and the shared committed render, so the W
apexes no longer spike while it is open. Shipping's own textarea uses
WebKit's text stroke, which mitres; this host matches the committed look
instead. Windows: cross-compiled only. macOS, Linux: unchanged.

Image and crop sections: a selected image shows shipping's Width, Height,
X and Y number fields (`Layer width` and so on, steppers named `Increase
Layer width`), sent as `LayerEdit::Geometry` one undo step per change, with
the proportional note; a locked image shows them disabled without
steppers and the unlock note. The Crop tool stages its rectangle through
the shared `CropDrag` (aspect presets and Shift lock) instead of cropping on
release: Properties shows the Aspect ratio select (the Preferences select
listbox), the read-only Crop width and Crop height, Clear and Apply crop,
and the Shift hint, or the drag hint with nothing staged; Apply crop crops,
selects nothing and returns to Select, and Escape, Undo, Redo or another
tool drop the staged crop. The overlay dims outside it with
`rgba(5,6,8,.64)`, outlines it white and tags it `W × H`, screen-sized at any
zoom. `--crop X,Y,W,H` renders a staged crop. Not yet: Apply crop's
`cta-pulse` halo; under Wine the 8/5 dashed outline draws solid, which needs
a hardware check. Windows: cross-compiled only, Wine renders in light and
dark. macOS, Linux: unchanged.

Stale row after undo (hardware pass 14): after two Erase strokes and two
undos a 1 px line stayed along the bottom and left edges of stroke 1's
padded damage, through zoom changes, while Save was correct. A new host test
drives a real session through previews, commits and undos, with the
worker's `publish` and the UI's `patch`, and the UI's copy matches the
session after every step, so the pixel path is exact. What remained was
the tiled `IDCompositionVirtualSurface` from the 4K brush work: a 1-device-
pixel seam along the edges of earlier partial updates fits it, not a wrong
texel. The image is a plain surface again, as in pass 13; the shared damage
rectangle and ring-only overlay redraw stay. The 4K stroke cost needs
measuring again. Windows: cross-compiled only; the test runs under Wine.
macOS, Linux: unchanged.

Canvas W and H: the header's Canvas group now has shipping's compact
`NumberInput`s (`Canvas width`, `Canvas height`, 74 px, text-xs mono,
centred, 22 px steppers named `Increase Canvas width` and so on). They are
borderless until hovered or focused, like `.screenshot-canvas-dim`. Typing
only holds a draft (`onTextChange`); Enter, blur or a stepper commits it
once, rounded and clamped to 1–16,384, as `Request::ResizeCanvas`, one undo
step. A draft survives selection changes, and its own caret lives in the
header. Deviation: an empty field reverts on blur, where shipping's
`Number("")` resizes the canvas to 1 px. Windows: cross-compiled only, Wine
renders in light and dark. macOS, Linux: unchanged.

Background color: the header's trigger (chip with the colour or the
transparent checks, `Background color: #… / transparent`, ExpandCollapse)
opens shipping's `CanvasBackgroundPicker` card, 248 px, below the trigger or
above it when there is more room, clamped into the window. It holds Solid
background and the compact `Canvas background` swatch field with the custom
tile (Captures' color picker, as elsewhere). Changes commit through
`Request::SetBackground`, one undo step; turning Solid back on restores
`lastSolid` (initially `#f7f7f5`). The card closes on a press outside it and
its trigger, and on Escape, which returns focus to the trigger when it was
inside. UIA: the card is a pane named `Canvas background` after the page,
like shipping's portal. Windows: cross-compiled only, Wine renders in light
and dark with the card open. macOS, Linux: unchanged.

Zoom presets: the zoom group's readout is now shipping's `Canvas zoom
preset` select (`title="Zoom presets"`), drawn in the Preferences select
listbox. Its options are Fit, the current manual zoom when it isn't a
preset, then 50%, 100% and 200%. Fit fits; any other option zooms about
the viewport centre, as `setManualZoom` does. It takes the shared select
keys and sits in the Tab order after Zoom in. Like shipping's `outline:
none` select, it shows no hover fill or focus ring. UIA: ComboBox with
ExpandCollapse and Value. Windows: cross-compiled only, Wine renders in
light and dark with the list open. macOS, Linux: unchanged.

Shadow offsets: Drop shadow now ends with shipping's X offset and Y offset
number pair (`Shadow X offset`, `Shadow Y offset`, steppers `Increase Shadow
X offset` and so on) for new-tool defaults, a selected shape or path, and a
label. As in `DropShadowFields`, typing only holds a draft; Enter, blur or a
stepper commits it once, rounded and clamped to ±500
(`DROP_SHADOW_OFFSET_MAX`), and turns the shadow on, one undo step.
Windows: cross-compiled only, Wine renders in light and dark. macOS, Linux:
unchanged.

Curve: a selected line or arrow with at most one curve control shows
shipping's Curve slider (−100…100 %, marks Left, Straight and Right), sent
live as `CurveEdit::Bend` so a drag is one undo step. With more controls it
shows `Straighten line` or `Straighten arrow` (`CurveEdit::Straighten`)
instead, then the shared `CURVE_HELP` paragraph. Both read the session's
`curve_handles`. Windows: cross-compiled only, Wine renders in light and
dark for both states (via a temporary fixture hook, since removed). macOS,
Linux: unchanged.

Shift rotation snap: with a selection under Select or a shape tool
(shipping's `transformSelected`), Properties opens with its own section:
the `Shift rotation snap` number field (1–180, default 15, rounded, steppers
`Increase Shift rotation snap`) and the paragraph "Hold Shift while dragging
the rotate handle to snap in N° increments.", then a rule and the
selection's section. The value is window-local, as in shipping. Gap: this
host has no rotate handle yet, so nothing reads the value until rotation is
ported. Windows: cross-compiled only, Wine renders in light and dark
against the harness. macOS, Linux: unchanged.

Layer thumbnails: the worker calls the shared `refresh_layer_thumbnails`
before each publish (only changed layers re-render, at most 64 px) and
converts a thumbnail to premultiplied BGRA only when the session hands it a
new image; unchanged layers reuse the previous conversion. A row draws it
cover-fit in its 44 × 32 well (`.screenshot-layer-preview img`), clipped to
the rounded corners and faded with a hidden layer; a layer without one keeps
the kind icon. Windows: cross-compiled only, Wine renders in light and dark
(fixture shapes added by a temporary, removed hook). macOS, Linux:
unchanged.

Crop overlay (hardware pass 15): a staged crop dims the whole canvas, so
the overlay's content bounds stay the same while the rectangle changes, and
the ring-only redraw from pass 13 then drew nothing after the press. Only
the brush ring's pointer moves now take that path; every other overlay
change redraws its old and new content. A host test covers the region rule.
Windows: cross-compiled only, the test runs under Wine. macOS, Linux:
unchanged.

Field drafts (hardware pass 15): a pointer press on another control already
moved focus and committed a Canvas W or H draft, but UIA Invoke on a tool or
layer row did not move focus, so the draft stayed. Invoke now blurs the
focused field first, as Chromium's accessible click focuses a button; the
field's own steppers keep it focused. Unchanged, because Tauri behaves the
same: Esc in a field does nothing (`NumberInput` has no Escape and the editor
skips keys while a field edits), and the Layer W/H/X/Y fields commit each
valid keystroke (`onChange`), so "50" is two undo steps and a partial "3" in
Width resizes. Windows: cross-compiled only. macOS, Linux: unchanged.

Editor selects on Alt+Down (hardware pass 15): the editor window had no
system-key handling, so Alt+Down and Alt+Up reached DefWindowProc. On a
focused Font, Aspect or zoom preset select they now open it, or close an
open one keeping its choice, like the Preferences selects (#1242, #1243).
The Text style picker is a button and keeps Enter and Space. Other Alt
chords stay with DefWindowProc. Windows: cross-compiled only. macOS, Linux:
unchanged.

The pass-18 Windows Chromium reference refines those three HTML selects:
arrows change the trigger's provisional value while leaving the document
untouched. Closing with Escape, Alt+Up/Down or an outside click commits that
keyboard choice once. Hover changes only the highlighted row; Enter, Tab
or clicking accepts it, and Tab closes without leaving the trigger. Arrow
navigation clamps rather than wraps. The Win32 host keeps these two states
separate so hovering after keyboard navigation cannot overwrite its choice
on Escape, and a series of font arrows creates only one document edit.
The Preferences CustomSelect and Text style menu keep their existing behavior.
Windows: regression drives pointer/key messages through the offscreen editor;
real Windows pass 20 at 150% verified provisional UIA values, unchanged canvas
pixels/drafts while open, all keyboard/hover close paths, clamping and retained
Tab focus. Font navigation commits one undo step; zoom adds none. macOS, X11
and Wayland unchanged/unverified.

Pass 18 also traced the apparent Layers-wheel failure to a lone Alt entering
Windows' default menu loop, not to wheel routing. Preferences, History and both
editors have no menu bar, so they consume only `SC_KEYMENU` with no character.
Alt+Space and other system commands still reach Windows. This keeps a lone
Alt/F10 from suspending ordinary wheel input or repaint. Pass 20 verified flags
stay 0x0 after real Alt/F10 input (previously 0xC), wheel and hover still work,
Alt+Space opens every system menu, Alt+F4 closes all four windows, and layer
Alt+Up/Down reorder and select chords retain their behavior. The recording
shell has no scrollable content yet; filename typing and hover were verified.
The release build completed in 15 s without warnings; real-pointer clips and
UIA/draft/pixel logs cover these checks.

Properties scroll (hardware pass 15): shipping's `.screenshot-properties` is
one scroller that stays mounted, so a tool or selection change keeps its
`scrollTop` (clamped when the content gets shorter). The host reset it to
the top on both; it now keeps it and lets the next layout clamp it. Left as
is because Tauri does the same: Tab from Canvas height reaches Trim (DOM
order Canvas W, H, Trim, Background), and the Background card (portalled to
the end of `body`) stays open when Tab leaves it and, on an outside press,
closes with focus on the root (the canvas isn't focusable). Windows:
cross-compiled only. macOS, Linux: unchanged.

Layer rename and reorder: double-clicking an image layer's row opens
shipping's inline rename (`.screenshot-layer-copy input`, 25 px, accent
border on `--editor-field`, name selected) on the shared single-line text
field with IMM32, clipboard and a compositor-blinking caret over the list.
Enter or blur commits a trimmed, changed, nonempty name
(`LayerEdit::Rename`); Escape cancels; the row is `tabIndex=-1` meanwhile and
UIA exposes the input as an Edit named "Rename layer" with Value. Dragging an
unlocked row past the system drag threshold fades it to 0.42 on the
compositor and moves a 2 px accent drop line with its 8 px glow 4 px above or
below the row under the pointer, by pointer half; release reorders with
`LayerEdit::Reorder` and selects the moved layer with Select, like
`dropLayer`. Escape cancels a drag. Deviations: the dragged row is not scaled
to 0.985; Tauri has no keyboard reorder, so Alt+Up and Alt+Down on a focused
row move its layer one place (locked layers and their neighbours stay put,
as in the shared reorder) and focus follows it; the layer menu (Bring to
front, Send to back) was then a stub; see the layer card paragraph below. Windows: cross-compiled only, Wine
renders of the open rename (light, dark) and the drop line through a
temporary, removed hook; Wine's DirectWrite stubs `HitTestTextRange`, so the
selected name draws without its highlight there (as in Preferences Find).
macOS, Linux: unchanged.

Editor shortcuts and image import (November 2026 gap pass): Ctrl+V,
Ctrl+D, Enter and the arrow keys now do what shipping's `onKeyDown` and
`onPaste` do. Arrows nudge the selected unlocked layer 1 px (10 with Shift)
through `LayerEdit::Translate`, one undo step per run; nudges made while
the worker is busy add up instead of replacing each other. Ctrl+D
duplicates the selected layer above itself and selects the copy under
Select. Enter applies a staged crop unless a control other than the rail
has focus. Ctrl+C with a layer selected claims the clipboard with a private
marker and copies the layer in the session (`CopyLayer`); Ctrl+V pastes that
layer while the clipboard still holds the marker, otherwise it imports the
clipboard's image files, PNG or `CF_DIBV5`. Ctrl+Shift+C copies the image.
Add images and Add image layer open a multi-select image picker. Files
dropped on the window (OLE `IDropTarget`) show the shared `image_drop_guide`
while they are dragged: shipping's edge bar, outward bloom and toast, or the
stack light for "Place on top". They import at the drop point. Every import
decodes on the worker as one undoable `import_images` and selects the last
layer. Deviations: the guide is drawn at rest (no edge pulse, bloom breathing
or particles), and with nothing selected Ctrl+C still copies the image as
before. Windows: offscreen renders of both guides in light and dark; tests
drive the keys and a real worker import; a live window's UIA tree shows both
buttons enabled with Invoke. Real drags, key presses and the picker were not
exercised on the desktop. macOS, Linux: unchanged.

The Windows screenshot editor's save row now works like shipping's. The
Export settings disclosure opens `.screenshot-export-settings` above the
save row (the footer grows and the canvas shrinks), with Output size
(Original, 75%, 50%, Custom with width × height and the aspect lock),
Save quality, the Compress preset, Maximum file size with its KB/MB/GB unit,
and Est. size with its change versus the original. The filename is an
editable input that selects all on focus. Editing it, or picking a folder
with Change…, turns Save as new file on, as `ExportTarget` does for every
host. The suffix is the PNG/JPEG/WebP format select. The selects are
shipping's `CustomSelect` listboxes, descriptions included. `editor_export`
owns the labels, rules, plan and estimate. The host keeps only the UI
values GTK's `export_bar.rs` keeps (custom size, lock, limit text and
unit). The estimate encodes on a thread the worker starts, one at a time
with the newest options next, so edits keep flowing. UIA: the disclosure has
ExpandCollapse, the selects are combo boxes with Value and ExpandCollapse,
and the filename and number fields take Value. Deviations: the panel opens
without shipping's 3 px rise; the before/after comparison is described below. Windows: `--select export|export-custom|export-compress|export-maximum|export-menu`
renders it offscreen in light and dark. A test drives the size, lock, unit,
format and filename through the editor. A live window, driven only through
UIA, expanded the panel, chose Maximum file size from the Save quality list
and renamed the file. Physical pointer and keyboard use is unverified.

Each Windows layer row's ⋯ now opens shipping's layer settings card
(`.screenshot-layer-menu-panel`): 280 px wide, left of the trigger with a
10 px gap, held 8 px inside the window and at most 560 px tall, with the
Appearance section (Blend mode select and Opacity slider, one undo step per
drag), Transform tiles for image layers (rotate left/right, flip
horizontal/vertical), Arrange (front, back), Combine (merge down, merge
visible, flatten) in a scrolling body, and the Duplicate and Delete footer.
Enablement follows the session snapshot (`merge_down_ids`,
`can_merge_visible`, `can_flatten`) and the layer's lock, as GTK's
`layer_menu.rs` does; labels, names and tips come from
`editor_layers::menu`. Opening it selects the layer under Select; an action,
Escape, an outside press or the layer going away closes it, and focus inside
it returns to its ⋯. UIA: ⋯ is a button with ExpandCollapse, and the card is
a pane named `Layer settings for <layer>` portalled at the end of the root
with the combo box, slider and buttons. Windows: `--select layer-menu`
renders it offscreen in light and dark; a test checks the enabled actions,
the live opacity edit and Duplicate; a live window driven only through UIA
expanded and collapsed it, listed its controls with their enabled states and
opened the Blend list. Physical pointer use is unverified.

The Windows screenshot editor now draws shipping's `CompressionPreview`.
It covers the canvas while Compress or Maximum file size is chosen and
Export settings are open. The live edit is on the left of a draggable
divider and the file Save would write is on the right, with the
Before/After badges (savings in `positive-text`), Hide, the round handle,
the invisible full-width range (it yields to drawing tools), the radial
veil with the Processing pill while an encode runs, and the After hint
while a drawing tool is over the After side. A drawing gesture or inline
text fades it out. Hide keeps it away until the quality mode changes, and
meanwhile Export settings shows Comparison · Show before / after. One
encode on the estimate thread feeds both Est. size and the After side, as
in GTK. `compression_compare` owns the copy, badges and bounds. UIA: a
`Compression comparison` group follows the canvas, with the handle, a
RangeValue slider and Hide. Deviations: no `backdrop-filter` (the glass is
solid), and no `--glass-shadow` on the handle, pill or hint. Windows:
`--select export-compress` and `export-compare-hidden` render it in light
and dark, a test drives quality, Hide, Show, drawing and the range keys, and
a live window driven only through UIA chose Compress, set the split, hid it
and showed it again. Physical dragging is unverified.

The Windows screenshot editor now has shipping's rotate handle, which the
transform section's Shift snap note already described. With Select or a
shape tool, the selected unlocked, visible layer shows a grip 28 px outside
its top edge. When that does not fit the canvas, the grip moves to the next
spot `rotation_handle` picks. It is drawn like `drawShapeRotationHandle`:
a stem, a 22 % accent disc with an accent rim, and the rotate glyph. It is
hit-tested before the resize grips. Dragging turns the layer about its
centre through the shared `preview_rotation`, snapping by the window's
Shift rotation snap while Shift is held. The worker previews the turn and
`LayerEdit::Rotate` commits it as one undo step. Deviations: the hand cursor
stands in for `grab`, and the \"Drag to rotate\" hover tip is not shown.
Windows: `--select rotate` places an in-memory image layer and renders the
handle offscreen, and a test drags it a quarter turn through the window
procedure. A real pointer drag is unverified.
Apply crop pulse: shipping's `screenshot-cta-pulse` (2.4 s ease-in-out,
infinite, a 0 → 5 px accent `box-shadow` at 22 % and back) is a ring visual
under Apply crop, drawn once at its 50 % frame, whose opacity a repeating
DirectComposition animation (smoothstep halves) raises and lowers. Nothing
in the process ticks or redraws for it; only the compositor animates, as
it does for the CSS animation. November 2026: the ring now grows as well as
fading. It is drawn as a 22 % accent plate 5 px larger than the opaque button,
under it, and a repeating DirectComposition scale transform shrinks the plate
to the button's size and back on the same smoothstep halves, so the visible
ring goes 0 → 5 px → 0 with its alpha. Its corners follow the button's
`r-md`, which the first version drew as `r-sm`. With reduced motion no ring
shows, matching shipping's global 0.01 ms single run, which ends on the
transparent 0 % keyframe. Windows: offscreen render of the peak frame in
light and dark (temporary, removed hook). The live animation has not been
watched. macOS, Linux: unchanged.

Windows Trim edges hover preview: while the enabled button is hovered or
focused, the overlay draws shipping's `.screenshot-canvas-trim-hint` from
the session's `trim_preview`: the discarded margins in `--trim-rgb` at
14 % with the 24 px inset glow, the 1.5 px dashed rectangle that stays with
its 1 px ring and 22 px glow, and on each cut edge the 4 px red pill with its
three glows and the 96 px outward bloom (the drop guide's `hint_bloom` now
takes a color and stops). The breathing and particle animations are omitted,
as in GTK. Windows: `--select trim` renders it in light and dark over an
in-memory layer with the background hidden; a test checks that hover and
focus show it, leaving hides it, the cut edges match the margins and Trim
still submits `TrimCanvas`. A real pointer hover is unverified.

Windows Expand canvas: with Select or a shape tool, a selected, visible
layer hanging past the canvas (the session's `canvas_expand`) shows
shipping's `.screenshot-canvas-expand-action` (accent, `r-sm`,
`shadow-md`, semibold `text-xs` in `theme-accent-ink`, 8 % brighter on
hover or keyboard focus) centred `EXPAND_ACTION_INSET` screen pixels outside
the largest overflow gap, and the overlay tints each off-canvas gap in the
accent, as GTK and AppKit do (shipping repaints the layer's off-canvas pixels
at 42 %; no native host does). Hovering the action arms the dashed ghost of
the grown canvas (1.5 px at 42 %, 2 px at 82 % on the crossed sides) with the
5 px accent pill and 96 px bloom on each crossed edge. Clicking it applies
`LayerEdit::ExpandCanvas` as one undo step. Like the other native hosts it
follows the selected layer, not a merely hovered one; breathing and particles
are omitted. UIA: an `Expand canvas` button inside the canvas. Windows:
`--select expand` and `expand-armed` render it in light and dark; a test
checks its place below the canvas, hover arming, the click's edit and that
a layer inside the canvas shows none; a live window driven through UIA (and
the file dialog by window messages) added an image layer, set Layer X to
-100, found the button under the canvas and invoked it: the canvas grew from
1440 to 1540 and the button went away. A real pointer hover is unverified.

Windows Eraser brush preview and property help in UI Automation: Erase and
Restore now show shipping's `BrushPreview` above Size, an 88 px card with
the 8 px canvas checkerboard and the `border-subtle` rim, and the dab from
the shared `draw_preview::brush` in `--solid`, opaque to the softness stop
and clear at its rim, fitted from the `0 0 160 72` view box; Size and
Softness redraw it. Tool properties in UI Automation now lists every help
paragraph (the eraser intro and hint, the image proportional note, the crop
hint, the curve help and the rotation snap note) as Text in DOM order
between the controls, and the brush preview as an Image named
`Brush preview` (shipping's `role="img"`). Windows: `--tool b --select
erase` renders the card in light and dark; a test checks the rows, the
order and that the preview takes no focus; a live window under UIA listed
the Wand, Erase and Restore sections with their paragraphs and the image.

Windows screenshot-editor tooltips: every editor control with a shipping
`title` now shows it on hover (`editor/tips.rs`) through the host's shared
glass tooltip (`src/tooltip.rs`), below its control or above it on the save
row: Undo, Redo, Fit, the zoom buttons and slider, Trim edges, Background
color, Add layer, the layer row's drag handle (`Drag to reorder`/`Layer is
locked`), image names (`Double-click to rename`), eye and lock, ⋯ and its
card's actions, the Shapes flyout, the Properties fields (Apply crop
(Enter), the image W/H/X/Y and their locked copy, canvas size, Lock output
aspect ratio, Maximum file size), the size estimate, the save folder, Copy
image, Save as new file and Save. Like a `title` it waits the system hover
delay, switches at once between controls while one shows and hides on a
press or a key until the pointer leaves; it fades over `--dur-1` on the
compositor (instant under reduced motion). The rail shows shipping's own
glass label (`.screenshot-tool-rail span`) 10 px right of a tool at once on
hover or keyboard focus, hidden while the Shapes flyout is open. Change… and
Export settings have no `title` in shipping, so they show none. Windows:
`--select tip-undo`, `tip-rail`, `tip-grip`, `tip-save` and `export-tip`
render in light and dark; a test checks the delay, switching, press
dismissal, the rail label on hover and focus. A real pointer hover is
unverified (no synthesized input on the shared desktop).

Hardware pass 16 verified crop dragging/dashes/apply/undo, field commits,
Properties scroll, rename selection and reorder, compositor pulse idle,
and final-window shutdown. Follow-up fixes keep the dragged row's 0.42
opacity through hover and layout refreshes, fit annotation thumbnails with
3 px padding instead of cropping them like image thumbnails, and paint crop
dimming as one even-odd shape so fractional edges between four translucent
rectangles cannot leave seams. Image thumbnails retain cover fitting.
The drop indicator below a locked background is unchanged: Tauri also places
its hint by pointer half while its reorder clamps to the unlocked run.
Windows: cross-target clippy passed; rendered/hardware follow-up pending.
macOS, X11 and Wayland: unchanged; these fixes touch only the Win32 host.

Win32 layer-preview wells now use Tauri's 10 DIP checkerboard period and
theme tokens, including transparent image areas and faded hidden layers.
Cells clip a rounded fill without overlapping alpha, leaving the row layout
and thumbnail pixels unchanged. Light/dark Direct2D renders under Wine were
inspected; changed pixels stay inside the three fixture wells. Pass 21 on
Windows 11 at 150% accepted light/dark default, hidden annotation, selected
40%-opacity rectangle, transparent image and hidden background states against
the parent build. Cells alternate 7/8 physical pixels (5 DIP), hidden fills
have no overlap seams, corners match row backgrounds, and image cover and row
geometry are unchanged. Both release builds had zero warnings; disposable
profiles/processes were removed without touching the installed app, clipboard,
Run key or firewall. macOS, X11 and Wayland are unchanged.
Tauri's 1.35 CSS-pixel annotation stroke floor and preview opacity still need
the separate shared-thumbnail slice; this host-only change does not add them.

Win32 screenshot export footers now follow Tauri's 1040-DIP breakpoint:
status spans a second, left-aligned row at compact widths, while export and
filename columns flex around Copy, Save and the optional save-as-new toggle.
Wrapped status can grow the footer, and errors replace the ordinary hint as
they already do in UIA. A regression reproduced the original minimum-width
overlap; 20 Windows tests passed under Wine, including 860/1040/1041/1280-DIP
idle/success/error states with and without the toggle. Light/dark Direct2D
renders at those widths were inspected. Windows cross-build/clippy, workspace
tests/fmt/clippy and npm check passed. Real-PC pass 23 accepted release
f03c0c92 at 150% in both themes: 1290/1560/1561/1920 physical-pixel widths,
saved/fresh sources, idle/copy/save/error status, live resize and complete
keyboard focus rings. Success notices and hints now share distinct measured
bounds between drawing and UIA; errors expose only their notice. The recording
footer's control bounds and appearance match the baseline. The misleading
invalid-directory error predates this fix. macOS, X11 and Wayland are unchanged.

The shared annotation-thumbnail slice uses Tauri's 46×34 logical canvas at
2x resolution, its 3 px containment inset and its 1.35 px minimum shape/path
stroke. It computes bounds before widening the preview stroke, retains authored
opacity, and never changes the document or export. Win32, AppKit and GTK fill
the well with this already-padded canvas; image layers retain source opacity
and cover fitting. Primitive geometry scales after path construction and text
layout, avoiding full-document raster allocations for large annotations.
Nine fixtures compared with the real Tauri annotation component in Chromium:
thin line/arrow/path, 25% path, hidden 50% rectangle, thick ellipse, a 100,000 px
rectangle, text and a rotated arrow. At 2x, line alpha coverage is 2.749 physical
pixels versus Tauri's 2.753; low-opacity alpha maxima match at 64 and 128.
Text raster edges differ by up to one physical pixel in these fixtures.
Workspace Rust gates, npm check, wgpu compatibility and Windows-GNU build/clippy
pass. Pass 22 accepted the real Win32 release build (zero warnings) at 150% in
light/dark, normal/minimum windows: all nine annotation cases, image cover,
single hidden-row fade, visibility/opacity refresh, one-step Undo and unchanged
idle drafts/source. Thin-line screen coverage was 1.95/1.98 physical pixels
against a nominal 2.03 at 150%. GTK 4.8 X11 and private headless-Sway smoke
passed; corrected source-over reference sheets confirm all nine thumbnails
and visibility/opacity refresh in both themes. AppKit on the owner's MacBook
accepted real light/dark windows and scrolled image rows: all 12 session
bitmaps are byte-identical to the fixtures, line coverage is 2.749 pixels at
2x and low-opacity maxima are 64/128. Existing well geometry is retained;
Tauri also scales the 46x34 backing canvas to its CSS-sized well rather than
aspect-fitting it. The AppKit full suite ran 634 tests with one skip and one
MiniPreview save-state assertion failure; that test passed alone and the
MiniPreview suite passed 57 tests with one skip on the same source. This is
intermittent, with cause unproven, not a green full-suite claim.
GTK thumbnail captures cover X11 at 2x only, not Wayland, fractional scaling or
real hardware. X11/Wayland physical performance and accessibility remain open.

Win32 recording editor slice 1 adds `--scene recording --artifact ID` and
enables History's recording Edit action. The shared `RecordingEditorSession`
lives on a worker with explicit FFmpeg/FFprobe overrides, Windows Tauri
sidecars and PATH fallback. The retained header and footer provide filename,
save folder, Save as new file, replacement, progress/cancellation, saved status
and Explorer reveal. Replacement preserves the shared session's identity and
compensation checks; close waits for cancellation/cleanup instead of ending
the process during an export. Corrupt settings fail rather than redirecting
saves to a default folder. UIA exposes Value, Toggle and Invoke for the footer.
Slice 1 contains only the shell; preview/playback is added in slice 2 below;
timeline, output cards, format preferences, crop/comparison and Text-pattern
acceptance remain open. This slice saves MP4/GIF sources in their original
format and rejects WebM export. No release or workflow changes.
Windows: cross-target fmt/clippy/build and 12 host tests passed, plus npm check.
Offscreen Direct2D renders with real MP4/GIF media were inspected under Wine:
normal/minimum sizes, light/dark, dropped-frame warning and open-error state.
Wine uses substitute fonts, not Windows typography acceptance. Temporary worker
tests (removed) verified copy format/bytes, cancelled-copy without publication,
replacement/recovery-byte equality and close for MP4/GIF, with the separate
Windows staging-flush access fix. Real-PC pass 18 at 150% verified live
light/dark normal/minimum rendering, UIA/input, MP4/GIF copy/replacement hashes,
cancel without stage leftovers, and close during encoding (110 ms to exit).
Its follow-up verified separated Save focus rings without clipping or moving
controls; a disappearing Cancel returns focus to Save or, after successful
completion, Show in Folder. macOS, X11 and Wayland: existing recording
hosts unchanged; no shared-crate API changes in this slice. Native remains
opt-in and is not a public-channel replacement.

Win32 recording slice 2 adds retained decoded preview frames, video play/pause
with source audio and Loop preview, GIF autoplay without video-only controls,
and Fit/100% sizing. Wheel/Shift+wheel scroll the actual-size preview; keyboard
focus reveals its clipped play button. The worker keeps only the newest frame
and wakes the UI when that mailbox becomes nonempty; generation IDs discard
frames and completions from cancelled playback. Save/reveal/close cancel the
stream before using the session. No idle redraw timer is added.
Windows: temporary actual-worker tests under Wine passed changing MP4 frames,
pause stability, rapid pause/resume, loop wrap, GIF autoplay, actual-size
clamping/focus reveal and cancellation/close (42–64 ms). Those tests were
removed. Light/dark normal/minimum Direct2D renders were inspected with
synthetic media. Physical compositor/audio, UIA/keyboard, pointer transitions
and performance acceptance remain open. Preview scrollbars, the complete
scrollable page and later timeline/output/crop controls are still pending.
macOS, X11 and Wayland: unchanged, not reverified; no shared API, release or
workflow changes. This is not a native parity or public-channel gate.

Pass 19's provisional Windows hardware run verified source-audio peaks,
play/pause/resume, Loop, GIF autoplay and actual-size wheel/Shift-wheel scrolling.
It found a square-cut play shadow and a stage fill covering the panel's bottom
corners. Retained surfaces now reserve the token shadow's painted extent, and
the preview content is masked to the rounded panel before its border is drawn.
Offscreen painting now also clips the play surface to its allocated bounds.
Local clippy/build and 17 host tests pass. Wine renders were inspected but
cannot validate the new mask: this Wine build stubs Direct2D PushLayer/PopLayer.
The real D2D/DComp gate then passed light/dark normal/minimum rounded corners,
shadow allocation and focus, including 100% media against both bottom corners.
Precise teardown checks measured 51–106 ms host exit without orphan decoders;
the original multi-second measurements included harness query cost. Dark shadow
banding remains a minor visual gap.

Pass 19 also found 100% playback shrinking underneath the scroll position:
the decoder caps frames at 1280×720, but the host used that texture size for
display geometry. Layout, media bounds and scroll limits now use the accepted
full-size still; decoded frames only replace the texture. A rendered-pixel
regression reproduces the empty stage before the fix and preserves the expected
bottom-right source pixels after a smaller playback frame and relayout.
Temporary real-FFmpeg renders also preserve the 1920×1080 bounds before/after
playback at maximum scroll in light/dark. Native pass 20 accepted the fix on
Windows 11 at 150%: 1080p light/dark and 4K light hold the same right edge
through play/pause/resume, maximum scroll, shrink and restore. A 2560×1440 GIF
passes Fit/100%, scroll limits and resize in both themes. Clean release build:
14.7 s. The real-pointer geometry clip and corner sheets were inspected.
Saving a looping 30 s GIF stops preview and starts the encoder; Cancel returns
to enabled Save in 137 ms, removes the stage file, preserves the source hash
and restarts autoplay (light only). This was cancellation after saving from
autoplay, not proof that GIF autoplay naturally stopped; it keeps looping.
The 14-state hover/focus sequence matches the Windows Chromium harness.
Native retains a separated keyboard-focus ring; Tauri's global outline reset
and overlay rule show visibility but no distinct ring, a remaining visual
difference. Dark shadow banding remains minor. No native promotion is implied.

Win32 recording slice 3 adds the source-relative thumbnail timeline, trim handles,
selected-duration summary, dimmed exclusions and playhead. Pointer scrubbing and
offset-preserving trim drags use the shared geometry; keyboard arrows step 1 ms
below a minute and 10 ms thereafter, and Page keys step one second. UIA exposes
bounded RangeValue sliders. The page scrolls above the fixed footer and keyboard
focus reveals preview controls or trim handles; clipped controls cannot intercept
footer clicks. No numeric trim fields are added to shipping's graphical timeline.
The worker coalesces pending preview requests and reports its accepted edit even
on failure, so stale successful decodes cannot leave the controls and export out
of sync. Save/Play wait for the latest decode, GIFs resume after seeks, and EOF
restores both the playhead and image to the trim start. Close cancels thumbnail
generation and discards pending seeks before draining the worker.
Local Windows-GNU build/fmt/clippy and 23 Wine host tests pass, including source
seeking outside the trim, interval/keyboard bounds, stale outcomes and minimum-size
focus. Temporary real-media probes (removed) exported MP4 750–2750 ms as 1.979333 s
and GIF 200–800 ms as 0.6 s, verified changing decoded pixels, EOF image reset,
GIF resume and close. Light/dark default, trimmed and minimum-size Direct2D renders
were inspected. Workspace Rust gates and npm check pass.
Native pass 24 accepted the slice on Windows 11 at 150%, in light/dark and normal/
minimum sizes: real-pointer drag/scrub/cancellation, UIA ranges, keyboard bounds,
focus reveal, wheel chaining, compositor clipping, MP4/GIF export and clean close
during seeks, playback and save. Full-duration trim endpoints remain exact while
preview seeks clamp to duration minus one millisecond. An empty playback tail
restarts looping previews from trim start without retrying an empty full trim;
the 4 s GIF keeps animating through endpoint edits and later scrub/trim changes.
Manual Play uses Tauri's 10 ms end tolerance: hardware end−10 restarts on the first
press, end−11 preserves the tail, pause resumes in place and EOF replay works.
MP4 1500–6000 ms exported as 4.529333 s and 2000–4000 ms as 2.013333 s;
GIF 600–1200 ms exported as exactly 0.6 s. Close left no partial files or FFmpeg
children; disposable profiles preserved installed Captures/Caper and user data.
The pointer/Play and GIF-loop clips and normal/minimum sheets were inspected.
Handle inset drift, timestamp-chip placement and the 3-DIP drag threshold match
Tauri source; this comparison was not a live Tauri render. Output/crop/comparison
and recording-editor parity remain open.
AppKit, X11 and Wayland hosts are unchanged and not reverified by this slice;
they already have timeline editing. No shared API, release or workflow change,
and no native promotion.

Win32 recording slice 4 adds output-resolution presets/custom dimensions,
GIF FPS/maximum width and quality-based palette limits, and source-aware audio
volumes, mute and mono. It uses `recording_editor_ui` choices and shared numeric,
range and select semantics. Presets constrain height without upscaling; custom
dimensions round to even pixels before applying GIF's width cap. Menus retain
trigger focus, scroll and expose UIA selection; numbers expose Value, volumes
RangeValue and checkboxes Toggle. Edits debounce 250 ms, pause playback and
coalesce with timeline requests. The worker returns accepted output settings
even on failure so controls and saves cannot diverge. Replacement resets the
output controls and accepts GIF defaults before another save.
Local real-worker Wine exports verified portrait 1200×1600 to 810×1080/540×720,
custom 641×359 to 640×358, 8/30 FPS GIFs with 64/256-color limits, width caps,
mono/stereo and removing audio when both tracks are muted. Independent 440/880 Hz
analysis measured a 4.3474 ratio for 37%/161% volumes (expected 4.3514); mic-only
suppressed the system tone. Missing-source preview failure restored accepted
controls and succeeded after restoring the disposable source. Normal/minimum
light/dark Direct2D renders, custom fields, menus and muted audio were inspected.
Physical Windows pass25 accepted f0333327: presets/no-upscale/custom even rounding,
GIF FPS/width/palette exports, source-aware audio/mute/mono (independent 440/880 Hz
peaks match 50%/150% and 200% gains), UIA, real-pointer controls, menus, focus reveal
and minimum-size light/dark layout. Playback pauses during pending edits and resumes;
paused edits stay paused. Save failure/retry and GIF replacement/copy pass. A 2-pixel
H.264 export reports the shared encoder failure with no partial file; valid dimensions
retry successfully. Replacement correctly makes the replaced GIF the new source.
The full pass25 clip and minimum-size sheet were inspected.

Pass25 also exposed a Tauri difference: an extremely thin custom output shrank the
preview and moved every following card. The follow-up keeps stage geometry and
paused/playback pictures source-relative, retaining accepted trim/audio but ignoring
visual export settings until save. Source stills are cached at the accepted time;
close cancels decoding and replacement clears the cache. The regression fails before
the geometry fix. A removed real-worker probe retained the same source image after
1282×2 output, played source-aspect MP4/GIF frames and still exported both at 334×188.
Light/dark normal/minimum renders were inspected. This follow-up needs a focused
PC geometry/playback/audio retest; Wine has no playback device and cannot create
the DirectComposition window. AppKit, X11 and Wayland hosts are unchanged and not
reverified; the immutable source-playback API is covered by shared Linux tests.
Crop, comparison, format switching and remaining save-quality controls stay open.
No native promotion or release/workflow changes.

Win32 recording slice 5 adds graphical and numeric source-relative crop, using
shared `CropRect` drag and aspect-lock geometry. Eight handles expose UIA edge
ranges and arrow-key steps of one source pixel (Shift: ten); interior dragging
keeps its grab offset. Escape/capture loss ends a drag without reverting it.
X/Y/width/height drafts follow the output fields' commit/clamp rules, and original
output size follows the crop. Fit/100% and keyboard focus reveal keep handles
within the media viewport and above the fixed footer. Enabling crop displays the
full source with dimming, handles and size chip. A cached source frame avoids
redecoding it for every crop edit. Source playback retains accepted trim/audio
without crop/resize/export effects or mutation of the accepted session, while
saved output retains the crop. GIF autoplay uses that same source path.
Local Windows-GNU build/clippy and 25 Wine host tests passed. A removed real-worker
probe accepted crop 73,109,321,239, exported 320×238 MP4/GIF, and played successive
source frames with crop active. Audio was muted for this orb probe because Wine
has no playback device; physical audio remains a PC gate. Light/dark, normal/minimum,
numeric/aspect-lock focus and Fit/100% Direct2D captures were inspected alongside
the live Tauri harness. Wine cannot create this DirectComposition window, so a
real-pointer clip, UIA and compositor acceptance remain queued on the PC after
the output-controls gate. AppKit, X11 and Wayland hosts are unchanged and not
physically reverified; the new shared source-playback API is covered by its Linux
session test. Comparison and remaining save-quality/format controls stay open.
Jose authorized merging this development slice before the physical gate;
acceptance remains pending. No native promotion or release/workflow changes.

The following Win32 development slice adds encoded before/after comparison and
estimated sizes from the accepted recording session, MP4 Preserve/Compress
presets, a keyboard/UIA split range and Hide/Show. Work is debounced and cancelled;
only matching generations, accepted revisions and source positions display.
Crop stays above the comparison and owns its interior/handle pointer events,
matching Tauri. GIF comparison is static; Hide resumes source autoplay.
Verified locally: npm check, workspace fmt/tests/clippy, Windows-GNU build/clippy
and 26 Wine host tests. Removed real-worker probes covered MP4/GIF comparisons,
outside-trim errors without disabling Save, asymmetric crop and repeated GIF
Hide/Show cycles. Light/dark, normal/minimum, processing/error and focus renders
were inspected. Physical pointer, UIA and compositor acceptance remain queued;
narrow portrait badges and tiny crop labels need comparative hardware inspection.
AppKit, X11 and Wayland are unchanged and not physically reverified. Jose
authorized this opt-in development merge with the hardware gate pending. Format
switching and hard size budgets remain open; no native promotion or release changes.

The following Win32 slice connects Maximum file size for MP4/GIF to the shared
hard-budget exporter: decimal KB/MB/GB, a 10 MB default, a 100 KB minimum and
unit-specific steps. Unit conversion preserves exact whole bytes instead of
Tauri's eight-significant-digit display rounding. Blur retains invalid drafts;
Save reports them instead of exporting the previous cap. The size row fills the
card, independently of the quality select's 430-point width limit. Replacement
resets output to source defaults and clears the cap. An impossible MP4 budget can
fail during preview acceptance and visibly restore the accepted settings; GIF
budgets can fail after the encoder retries. Neither path publishes a failed copy.
Native remains opt-in. Physical DirectComposition, pointer and UIA acceptance
for Maximum controls remains open. AppKit, X11 and Wayland budget controls are
unchanged and not physically reverified; GTK uses its own numeric widget, while
AppKit's controls ABI and the wgpu host share the decimal-rounding correction.

The second GTK4 slice is Capture History: shipping header (Back to
Preferences, title, 60ch lede, two-step Delete all), filter pills with
counts, and the card grid (thumbnail, two-step Delete, date, details,
dropped-frame warning, Edit plus Restore or Save file, secondary-click menu,
file drag out, inline card errors). It is one virtualized `GtkListView`; only
rows near the viewport hold cards and thumbnails, decoded at card size from
`preview.png` off the UI thread. With a 1000-entry fixture under Xvfb (Cairo
renderer, release build) the process RSS is about 99 MB with 6 live cards,
against 249 MB when every retained list row built its cards; Preferences
alone is about 89 MB. These are orb numbers, not the real-hardware gate, and
not yet compared with egui measured the same way. Save image and Save file
publish into the Captures folder through the shared saves. CI renders History in both appearances and runs
`apps/native/gtk/smoke.py` over AT-SPI (filter, two-step delete from disk,
Preferences switch role, checked state and save). Verified on X11 (Xvfb)
only; Wayland, Orca and real hardware remain open. Windows, macOS:
unchanged.

The third GTK4 slice is the screenshot editor, opened by History's Edit (one
window per artifact) or `--scene editor --artifact ID`. It has the shipping
header (draft banner, canvas size, undo/redo, Fit and zoom), the tool rail
with the Shapes flyout, the canvas, the Layers list (select, show/hide,
locked background) and the export save row (filename, folder, Copy image,
notice and hint, Save as new file ruled off from Save by shipping's 1 px
divider and hidden when the format or a missing source forces a new file,
Save). Select/move, crop, the five closed
shapes, line, arrow and freehand work through the shared `EditorSession` on a
worker thread, with the shared `editor_export` plan and `timestamp_stem` name.
The canvas is retained: the composited image is uploaded as one texture only
when the session's pixels change, while zoom, pan and in-progress strokes
redraw only small Cairo nodes over it. The Text tool (T, or double-click a
label with Select) opens shipping's inline field: a real `GtkTextView` over
the canvas owns typing, IME, selection and AT-SPI and draws the label in the
bundled faces (registered with fontconfig) at the session's inline layout,
because the session leaves an edited label out of its preview. Typing is
coalesced into one in-flight `UpdateTextInput`; Escape, leaving the field or
switching tools commits, as in shipping. New labels use shipping's Rounded
Box treatment in the drawing color at the capture-relative size. The field
does not yet draw outlined labels' stroke or rotate with a rotated label.
The rail's B key is shipping's Eraser (`remove-bg`); the plan's "Blur"
slice is this tool, since shipping has no blur tool. The sidebar now lays
Layers over Properties as shipping's `minmax(188px, 40%) 1fr` grid, and the
Properties panel opens with the tool name and shows the Eraser section:
Wand/Erase/Restore mode buttons, `RangeSlider`s (Tolerance, Size, Softness)
as restyled `GtkScale`s with marks, a value readout and AT-SPI value text,
and Contiguous only as a token-drawn toggle that AT-SPI reads as a check box
with a checked state (GtkCheckButton takes a custom child only from GTK 4.8).
The Crop tool stages its rectangle through the shared `CropDrag` (Aspect
ratio presets and the Shift lock) instead of cropping on release, as
shipping's `cropSelection`: Properties shows the Aspect ratio select, the
read-only Crop width and Crop height, Clear and Apply crop (with its
`screenshot-cta-pulse` halo as a GTK CSS animation), and the Shift hint, or
the drag hint with nothing staged. Apply crop commits `Request::Crop`,
selects nothing and returns to Select; Escape, Undo, Redo or another tool
drop the staged crop. The overlay dims outside it with `rgba(5,6,8,.64)` in
whole-pixel strips, draws the white 8/5 dashed outline and the `W × H` tag
at screen size as small nodes over the retained image. `smoke.py` stages a
1 : 1 crop with a real drag, checks it is square and uncommitted, clears it,
then applies one, checks the canvas width and Select, and undoes it.
A Wand click submits `RemoveImageBackground`; an Erase/Restore stroke
previews through `preview_drawing` on the worker, one request in flight and
the latest stroke queued, then commits one `PaintImageBackground`. The brush
ring (shipping's `.screenshot-brush-cursor` sizes, dashed with an accent fill
for Restore) is a small Cairo node at the pointer, so moving it never
re-uploads the image. The canvas draws the document background under the
image, with shipping's checkerboard when it is transparent, as after an
erase. Selecting a layer shows shipping's sections for it under any tool:
shapes and freehand paths get Stroke (closed shapes), stroke color and width,
Opacity, Drop shadow (color, opacity, blur, X/Y offsets), Filled shape and
fill color, and Curve or Straighten for lines and arrows; text gets the Text
style picker (preset samples), the text content, Font and Size, Bold, Italic
and alignment, Text color, Text background and Drop shadow; images get
Width/Height (aspect kept) and X/Y, disabled when locked. Controls are real
widgets: `ColorField` swatches are pressed buttons with the custom tile
opening Captures' color picker, `NumberInput` is a GtkSpinButton with token
steppers, selects are combo-box triggers over radio-item popovers. Each
change goes to the worker as `Layer` or `EditText`; sliders, typing and
number fields use `Live` so a drag is one undo step, and while the worker is
busy a newer value for the same field replaces the queued one. With nothing
selected, drawing tools show shipping's defaults (Shapes picker, Stroke,
color, Size, Opacity, Filled shape and fill, Drop shadow) and Text shows New
text style, New text size and Drop shadow; new shapes, paths and labels use
them. Like shipping, they stay local to the window and out of history.
Escape now also clears the Layers highlight. The header's Add images opens
GTK's file chooser (several images at once; `GtkFileDialog` needs GTK
4.10), and files dropped on the canvas import at the drop point. The worker
decodes them with `editor_image_decode::decode_imports` and imports the batch
with `import_images` as one undo step, placed and canvas-expanded as shipping
does; the last new layer is selected. History's Save image/file chooser now
stays alive until it answers (GtkNativeDialog does not keep itself alive, so
it never appeared). The header's Canvas toolbar replaces the old size label:
W and H number fields resize the canvas (typing and steppers commit
`ResizeCanvas`), Trim edges trims to the visible layers and is disabled
unless the session reports `can_trim`, and Background color opens a card
with Solid background (off means transparent; on restores the last solid
color) and a compact swatch grid, as shipping's toolbar does. The smoke
picks files by pasting the path into the chooser's Location field: typing
key by key raced GTK 4.14's inline autocompletion in CI. The save row now
has shipping's Export settings disclosure (format · size · estimate summary)
over its panel: Output size (Original, 75%, 50%, Custom with width × height
and the aspect lock), Save quality with described options, the Compress
preset, Maximum file size with its KB/MB/GB unit, and Est. size with its
change versus the original. Every label, rule and description comes from
`editor_export::present`; the estimate is encoded exactly as Save would, on
a blocking thread after a 250 ms debounce, and a superseded result is
dropped. The filename suffix is the format select (PNG, JPEG, WebP; JPEG
warns about transparency), and Change… picks the save folder through GTK's
chooser. Selects in the lower half of the window open upward like
shipping's listbox. GTK 4.14 names a button after its label child, so
Change…'s text is presentational to keep shipping's "Change save location"
name. The smoke saves a Compress, 50% JPEG and checks its width, then saves
into a folder picked with Change…. Preserve's estimate still re-encodes an unchanged document
instead of showing the original file size as shipping does (the shared
model's behavior, as in the egui workbench). Layer rows now carry shipping's
grip (dimmed on locked layers). Dragging a row onto another places it above
or below by the target's half, with the dragged row faded and an accent drop
line, and commits one `LayerEdit::Reorder` (the session keeps locked layers
and their neighbours fixed). Double-clicking an image layer's name opens an
inline "Rename layer" entry: Enter or leaving commits a trimmed nonempty
name as `LayerEdit::Rename`, Escape cancels. The smoke renames an imported
image and drags it below the next layer with the real pointer, then undoes.
Rows now end with shipping's quick actions: show/hide, a lock toggle
(accent while locked) and ⋯, which opens the layer settings card: Blend mode
and Opacity (a live slider folded into one undo step), Transform tiles for
image layers, Arrange (Bring to front, Send to back), Combine (Merge down,
Merge visible, Flatten image, enabled from the session's `merge_down_ids`,
`can_merge_visible` and `can_flatten`) and the Duplicate/Delete footer. The
card hangs off the Layers panel rather than the row, because every edit
rebuilds the rows, and resyncs after each published document. The smoke
sets opacity, sends a layer to back, duplicates it and flattens through the
card. Layer rows now show live thumbnails: the worker calls
`refresh_layer_thumbnails` after each edit (only changed layers re-render,
at most 64 px), the row draws the cached image cover-fit in a 44 × 32 well
like `.screenshot-layer-preview img`, and the host uploads a texture only
when the session hands it a new image; rows without one keep the kind icon. The
Compress before/after comparison now covers the canvas while Compress or
Maximum file size is chosen and Export settings are open (shipping
`is-cover`): the canvas draws the decoded encode right of the divider into
its retained nodes, plus the divider and a glass veil while an encode runs;
the Before/After badges (with the savings figure), Hide, the round handle and
the full-width split range are real widgets for AT-SPI. One background
encode feeds both the After side and Est. size. A canvas gesture or inline
text hides it, a drawing tool leaves only the handle draggable, Hide brings
up Comparison · Show before / after in Export settings, and a new quality
mode shows it again. Like Change…, the handle and Hide keep their visible
text presentational so GTK 4.14 reports shipping's names.
Release build
under Xvfb with Cairo on a 640×360 fixture: about 110 MB RSS and near-zero
idle CPU; the egui workbench's own editor scene measures about 173 MB the
same way, on its built-in document rather than the same image. CI renders
the editor in both appearances, and `smoke.py` opens it from History, draws
a rectangle with a real xdotool drag, undoes and redoes it over AT-SPI,
checks that Save writes a PNG containing it, then types two lines into the
Text tool's field and checks Escape commits the layer, then reads the
Eraser's tolerance slider and toggles Contiguous only over AT-SPI and checks
a Wand click is exactly one undo step. It also turns on a rectangle's drop
shadow, drags its opacity, picks a fill swatch and checks one Undo reverts
the whole drag, and toggles a label's Bold and alignment; before drawing it
picks a default fill swatch and checks the new rectangle uses it, and Add
images imports a PNG through the real chooser as one undo step. The header's
zoom group now follows shipping: Fit, −, a logarithmic zoom slider, + and a
preset select (Fit, the current value, 50%, 100%, 200%) that stays in sync
when Fit's scale changes with the window. The Layers heading has shipping's
Add image layer button, row quick actions are grouped so names keep their
width, and the Shapes rail button carries the flyout's corner cue. X11 (Xvfb) only; Wayland, Orca
and real hardware remain open. Windows, macOS: unchanged.

The fourth GTK4 slice is the floating previews: History's Restore (or
`--scene preview`) adds a card to one undecorated stack window with the
shipping card (cover thumbnail from `preview.png`, size chip), hover and
keyboard-focus controls over a blurred, dimmed image (Close, Delete, Edit,
Copy with its clipboard chip, Save file or Show in Folder), file drag out,
the stale-pointer hover lock, and the Clear all and Minimize controls. Delete
removes the History entry and reloads History. Only the hovered card
redraws. Not ported then: the collapsed 3D pile pose, arrive/exit motion,
overflow scrolling, and stack placement:
GTK4 cannot position windows, so the compositor places the stack; a
Wayland layer-shell or X11 hint path is still needed. Release build under
Xvfb with Cairo, two cards: about 94 MB RSS against about 155 MB for the egui
workbench's preview scene measured the same way. CI renders it in both
appearances and `smoke.py` restores two cards from History, copies, closes
one and deletes the other from disk. A card whose screenshot or recording
editor is open carries shipping's `thumbnail-editor-active` accent ring until
that editor closes. The hover image's blur and dimming are baked into a
texture once per card instead of a per-frame blur node: GTK's Cairo renderer
blurred only the damaged clip, which left visible seams around the hover
controls. X11 (Xvfb) only. Windows, macOS: unchanged.

The GTK preview stack now lays out and moves through one `Pile` widget that
places each card with a transform, so motion never re-renders a card's
contents. Minimize flies the cards into shipping's collapsed 3D pile
(`collapsed_card_pose`: peek, spin, tilt, scale and depth shade, using the
pose's flattened affine summary rather than its keystone projection) over
`PreviewStackFly`, and the expanded list flies back the same way. Hovering
the pile fans it with `StackFan`'s per-depth stagger; rear cards get the
shared media blur, baked once the pile settles. New cards rise in with
`PreviewCardArrive`. While minimized the stack toolbar hides and, as
shipping's `.thumbnail-collapsed-hit-target`, one "Expand N previews"
button covers the pile with the accent ring on hover or focus; rear cards
leave the accessibility tree. Timing resolves the shared `motion` specs
against GTK's tokens, and with GTK animations off (GNOME's Reduce
animation) every change lands at once with no frame ticks. `smoke.py`
minimizes to the pile and expands it over AT-SPI. Exit motion, the carry
with its drag sway and overflow scrolling were ported later (below).
X11 (Xvfb) only. Windows, macOS: unchanged.

On X11 the GTK stack now takes shipping's placement. The window is 340 px
wide with 284 px cards inside 28 px side padding, as `mini-preview.css`
(the first GTK pile drew 340 px cards in a 396 px window). It skips the
taskbar and pager before the first map. Once the window manager sets ICCCM
`WM_STATE` it asks for keep-above and every workspace (`_NET_WM_STATE_ABOVE`
plus both `_NET_WM_STATE_STICKY` and `_NET_WM_DESKTOP` = all, since Openbox
only honors the latter), as Tauri's thumbnail window. The X window then
moves to `thumbnail_geometry`'s corner of the monitor under the pointer
(GDK's per-monitor work area, physical pixels at the GDK scale), and each
resize keeps the anchored edge put. As shipping's retained frame, the pile
keeps the taller height through a fly, so the window resizes and moves once
per Minimize or expand instead of every frame. Checked in 1920×1080 Xvfb
with and without Openbox: bottom-left lands at x=0 with its bottom edge at
1020 (1080 less the 48 px auto-hide reserve and 12 px gap); top-right at
1580,12; both anchored edges hold across collapse and expand, and Openbox
reports ABOVE and all desktops. Not done: a non-focusable window (Tauri sets
`focusable(false)`; GTK4 has no accept-focus API, and keyboard access to the
stack relies on focus), restoring a dragged stack origin, and Wayland, where
GTK4 cannot position toplevels (see the layer-shell placement below; GNOME
has no layer-shell). The X11 path is the default `x11` Cargo feature, so a
Wayland-only GTK build can drop it. Multi-monitor and real hardware not
verified. Windows, macOS: unchanged.

GTK preview cards now leave with shipping's exits, driven by the shared
`preview_motion::StackExits` the AppKit and wgpu hosts use. Close keeps the
card's slot while it streaks toward its anchored edge (`PreviewDismiss`,
118 px out, and `PreviewDismissStreak`: horizontal stretch over the stepped
3.5, 8 and 14 px motion blurs, baked once per step into a texture, from the
locked hover look). Delete dissolves the card into `dust_particles` from the
trash control: the chips are pieces of a snapshot of the card as it looked,
controls included, and replace it at once. Each stays a sharp, square piece
until the ash front reaches it, so only the reached part breaks away; it then
rounds its corners (`DustVisual::round`), turns into its blurred chip
(`DustVisual::ash`) and rises, turns and fades while the dust clip opens
120 px past the card, with brief gooey necks (`dust_bridge_at`) stretching
between neighbours that have just separated. Only the elevation and outline
fade on their own. Survivors slide into the hole with `settle_tween`
after each exit's settle delay. Clear all streaks every card out with the
36 ms bottom-first stagger and no settle, and the window hides once the last
exit ends. An exiting card takes no input and leaves the accessibility tree
at once; with GTK animations off it leaves immediately. A card's file drag
hides its image under a still copy of it (`thumbnail-file-dragging`). Its
end follows the shared `preview_drag_outcome`: a drop back on the stack
shakes the card (`thumbnail-drop-reject`), an accepted copy elsewhere removes
it, and anything else keeps it. The pile's clock is now the monotonic clock:
an idle frame clock's last frame time is stale, and it started each exit
already partly played. Checked by recording Close, Delete, Clear all and a
drop back on the stack under Xvfb (GTK 4.8). Wayland and real hardware not
verified. Windows, macOS: unchanged.

The collapsed GTK pile can now be carried. Past shipping's 8 px threshold a
press on the pile's hit target becomes a carry instead of Expand. On X11 the
window follows the desktop pointer with the press point held under it:
`move_collapsed_stack` clamps it to the work area and re-anchors it to the
nearest corner with shipping's ±0.2 hysteresis, and the pile takes
`collapsed_stack_gravity` for the dragged position. While carried, the fan
stays open until it has gathered (`StackFan::settle_ms`). Then the rear cards
lean with the shared `DragSway` spring (`collapsed_card_sway_pose`), stepped
once per frame so the lean settles when the pointer pauses, and the drop
eases it back over the fan's per-depth stagger. The dragged origin and corner
last until the stack empties, as shipping's session-only origin; expanding
afterwards opens from the new corner. On Wayland, where a client cannot
place its window, the press goes to the compositor's own move
(`gdk::Toplevel::begin_move`) without re-anchoring or sway. Checked under a
1920×1080 Xvfb (GTK 4.8): a carry from the bottom-left corner up and right
moved the window from 0,756 to 702,288 with the rear card leaning, it stayed
collapsed on drop, and a later click expanded it from the top anchor.
Wayland, a real window manager's drag and real hardware not verified.
Windows, macOS: unchanged.

An expanded GTK stack taller than its monitor's room now scrolls, as
shipping's `overflow-y: auto` stack. The window stops at
`thumbnail_geometry`'s available height (the X11 work area less the gaps;
elsewhere the monitor less the same gaps). The cards scroll inside it under
the fixed toolbar, and a new card brings the newest edge back into view. The
wheel scrolls by GTK's own step (viewport height to the 2/3 power). The
`.thumbnail-overflow-cue` glass tabs at the top and bottom edges appear from
the shared `stack_overflow`, carry `overflow_cue_label`'s "Show older
captures" / "Show newer captures", and ease one card slot over 380 ms
(`animateThumbnailStackScroll`'s ease-out cubic; at once with animations
off). Hidden cues leave the accessibility tree and the focus chain.
Keyboard focus on a card scrolls it clear of the toolbar. The cues appear
without shipping's small pop-in. `smoke.py` restores five cards on the
1280×1024 Xvfb screen (976 px of stack in 936 px of room), checks that the
stack starts at the newest card, and steps the older cue until the newer cue
takes its place. Checked by screenshot on a 1280×400 screen: the newest card
shows with the upper cue, the cue scrolls to the oldest card, and the wheel
scrolls back. X11 (Xvfb) only; Wayland and real hardware not verified.
Windows, macOS: unchanged.

The fifth GTK4 slice is the recording editor, opened by History's Edit on a
video or GIF (one window per artifact) or `--scene recording --artifact ID`.
It runs the shared `RecordingEditorSession` and FFmpeg toolchain on a worker
thread: the shipping title and dropped-frame warning, the preview card (Loop
preview for video, Fit/100%, the accent play button with Space to toggle),
the trim timeline (filmstrip sprite decoded once and stretched across the
track like shipping's tiles, canvas-tinted veil outside the trim, playhead,
two accent handles), and the save footer (filename, folder, Save as new file
with shipping's `-edited` name, Save or replace the original). Playback
frames replace one texture; trim drags only redraw the track nodes and apply
after the shared live-apply delay. The handles are restyled `GtkScale`s, so
AT-SPI reports their value range on every GTK 4 release, and arrows move
them 100 ms (1 s with Shift). The output option cards follow (shipping
`.recording-editor-grid`): GIF settings (frame rate, maximum width, seeded
from Preferences), Crop & size (Crop recording, X/Y/Width/Height spin
buttons, Lock aspect ratio through the shared `CropRect` rules, Output
resolution with Custom width × height), Save quality (Preserve for MP4 only,
Compress presets, Maximum file size with its unit, Est. size with the
shared debounced background estimate and delta), Audio (per-source mute and
0–200% volume, Convert to mono) and the GIF audio note, plus the filename's
format select (another format forces Save as new file, as
`updateOutputFormat`). Edits are applied live as `UpdatePreview` with
shipping's `buildExportRequestSpecs`; an invalid Maximum limit stays
unapplied and disables Save. With Crop recording on, the preview shows the
uncropped source frame under the dim, accent box, size badge and eight
handles, drawn as retained nodes; dragging moves or resizes it in source
pixels. Over each drawn handle sits a focusable restyled `GtkScale` (macOS
`RecordingCropHandle`): AT-SPI reads a slider named `Recording crop <edge>
handle` whose value is its edge in source pixels (corners report X), with
the edge's reach as its range and the box as value text; setting it or
pressing the arrows (both axes, 10 px with Shift) moves the box through the
shared `CropRect::after_drag` and the aspect lock, and only its focus ring
draws. Change… picks the folder Save writes to (Save as new and
replace both use it, as shipping). Compress or Maximum file size (MP4 or
GIF) shows shipping's `CompressionPreview` over the paused preview: the
session's `export_comparison` encodes the accepted frame after 350 ms of
quiet, the After side is drawn right of the divider with a veil while it
encodes, and the badges, Hide, handle and split range are the screenshot
editor's real widgets; Play moves below the handle as shipping. Playback or
the crop box hides it, Hide surfaces Comparison · Show before / after in Save
quality, and a new quality mode brings it back. The footer follows shipping's action area: a 3 px progress strip
while saving, Cancel (stops the encode; "Save cancelled."), Show in Folder
for the last saved file, a one-line toast that clears after 4 s, and Save
staying off until the settings differ from the last save. Release build under Xvfb with Cairo on
a 4 s 640×360 fixture: about 100 MB RSS and about 10 ms of CPU per 5 s idle;
the egui workbench has no recording-editor scene to measure against. CI
installs FFmpeg, renders it in both appearances, and `smoke.py` opens it from
History, trims 1 s with the keyboard over AT-SPI, plays and pauses, and
checks that Save as new writes a 3 s `-edited` MP4 and leaves the source
unchanged; a second step moves the Compress comparison split, hides and
shows it, then crops to 320 × 180 with the aspect lock, moves the east crop
handle slider to 288 and back over AT-SPI, switches
to GIF (GIF settings, Compress, Save as new forced on) and checks the saved
GIF's size in a folder chosen through Change…, then the saved toast, Show in
Folder and Save staying off. X11 (Xvfb) only; Wayland, Orca and real hardware remain open.
Windows, macOS: unchanged.

The sixth GTK4 slice finishes the Preferences cards in shipping order, built
from the shared `captures_app::preferences` copy and option lists. Every
control writes one setting by its persisted path and saves through
`captures-settings`, with a save error pill beside Capture History (the
Changes saved pill was dropped in November 2026). Appearance has the Interface theme segments
(pressed state) and the accent chips as one AT-SPI radio group with
`theme_accessibility_label` names and Cairo-drawn swatches (accent with the
signal wedge, Custom's rainbow); Custom opens the custom colour editor (RGB
picker through GTK's colour chooser, hex field, Reset colors), and the
shared `custom_colors` palette feeds the tokens. A new appearance or accent
reloads the stylesheet for every window and retints the page's switches and
swatches; other windows' token-drawn widgets pick it up when next built.
Capture adds Save captures to (monospace path field and Choose… through the
GTK folder chooser), Show mini previews, the four-corner Mini preview
position picker (radio buttons; off with previews off), the dependent mini
preview and recording-control rows (the latter disabled with shipping's
Linux copy), Screenshot format and Screenshot countdown. Shortcuts has the
GNOME utility row (Open runs the shared `open_keyboard_settings`) and the
seven recorders: click, press a combination, and the GDK key is translated
to its unshifted DOM `code` for the shared `record_shortcut`, with key caps,
the prompt, Esc and focus loss cancelling, and the invalid-key message.
Recording (format, frames per second, maximum resolution, countdown,
Default microphone and the five toggles), GIF export (three selects),
Updates (Version, Native development, the disabled Check Now with Updates
unavailable, Show what's new) and About follow. Descriptions keep shipping's
52ch measure (44ch in the custom editor) using a measured `1ch`, because
GTK's `max-width-chars` measures in the default font. Compared with the
Tauri harness card by card, light and dark, at 1080×900 under Xvfb.
`smoke.py` saves Dark, Cobalt (checked), a typed Custom accent, the Top
right corner, a 24 FPS GIF select and a recorded Ctrl+Shift+4 Region
shortcut. Not yet ported then: the microphone list, Send feedback, the
update worker and live System appearance changes (all ported later,
below). X11 (Xvfb) on GTK 4.8 and 4.14 only;
Wayland, Orca and real hardware remain open. Windows, macOS: unchanged.

GTK Preferences Find follows `usePreferencesFind`. Ctrl+F opens the header's
second row: a real `GtkEntry` inside a Search landmark, the live count
(Status), and Previous, Next and Close. It matches the same targets as
shipping's selector (card headers, setting, check, utility and shortcut
rows, and the custom colour editor) by their visible label text with the
shared `find_matches`, and shows the shared count label. Matches get the
selected fill grown by `s-3`; the current match adds the 2 px accent ring
and glow, and scrolls to the page centre (eased over about 260 ms, or
instantly when GTK animations are off). Enter, F3, Ctrl+G and their Shift
forms step and wrap; Escape or Close hides the bar and its highlights but
keeps the query. A shortcut recorder that is listening keeps its keys, as
shipping skips Find while recording. `--find QUERY` opens it for parity
screenshots. `smoke.py` opens Find from the keyboard, checks "1 of 2", steps
with Ctrl+G and Shift+F3 and closes it with Escape. Compared with the Tauri
harness at 880×660 (light). X11 (Xvfb) on GTK 4.8 and 4.14 only; Wayland,
Orca and real hardware remain open. Windows, macOS: unchanged.

GTK compact windows (≤720 px, shared `app_windows::compact`) follow
shipping's `@media (max-width: 720px)` rules. Preferences hides the section
nav, stacks inline rows with stretched controls (the mini preview corner
picker stays at the end), shares the Interface theme track equally, and puts
the accent chips and the three GIF selects in two columns; switch, shortcut
and utility rows never stack. History stacks its header with Delete all
under the description. The layout follows the live window width and is also
decided from the requested width before the first layout, because the wide
layout's minimum (nav plus page, 687 px) would otherwise hold a narrow
window open wider. Select grids now use shipping's `s-5` gaps and `s-3`
label spacing in both layouts. Compared with the Tauri harness at 640 px,
whole page; a live resize across 720 px was checked under openbox, and
`smoke.py` opens a 640 px Preferences window and checks the nav is gone
(Xvfb has no window manager to resize a live window). X11 only; Wayland,
Orca and real hardware remain open. Windows, macOS: unchanged.

GTK Send Feedback ports `Feedback.tsx`: Preferences' About Open (or
`--scene feedback`) opens one titled, resizable 640×700 window (minimum
460×460) with the eyebrow, title and 56ch intro. Next come the Included
automatically card, with the version and system label loaded on a worker as
`captures_feedback::native::context`, and the form card. Bug, Idea and Other
are radio buttons with the accent selection, in two columns at shipping's
≤720 px width and three above it. The message is a `GtkTextView` with the
category's placeholder, clamped to 8,000 characters. Contact is an entry
with the optional pill, limited to 200. Send fills the row with the sent
(status) or error (alert) note. Copy, limits and `can_submit` come from
`captures_app::feedback`, and sending uses `captures-feedback`'s client on
a worker, so its 60 s cooldown and validation are shared. Nothing sends by
default: without `--feedback-endpoint URL` the form is a fixture whose Send
stays off, with the shared fixture note, as AppKit's non-live workbench.
Shipping's computed sizes were matched rather than its stylesheet: the
message box is seven `--leading-snug` lines (shipping's 148 px minimum loses
to the shared input rule), and GTK's content-box `min-height` is converted
from shipping's border boxes. Deviation (intentional, so the native ports
match each other; the owner can override it): Send keeps the rounded,
dimmed-when-disabled primary button AppKit draws. Shipping's
`.feedback-submit` misses the shared `.ui-btn` shape rule, so Tauri draws
it square and never dims it; that is a missing rule, not a design choice.
`smoke.py` opens the fixture from About (Send off). Against a loopback
service, it walks the form by keyboard (nothing starts focused; Tab reaches
the message and contact), sends one draft (checks category `idea`, contact,
`source` and `os` in the received JSON, the sent note and the cleared
message), and sees the cooldown alert refuse a second. Compared with the
Tauri harness at 640×700 and 640×1000 in light and dark. Not ported: the
textarea's vertical resize grip and crash-diagnostic attachments. The
smoke also caught an accessibility bug in Preferences' utility rows. On GTK
4.14, About's Open had an empty name, and without its presentation child
both Open buttons read just "Open", because GTK names a label-mode button
after its text. The rows now use a label child, so both versions expose
"Open: Send feedback" and "Open: GNOME screenshot shortcuts". X11 (Xvfb) on
GTK 4.8 and 4.14 only; Wayland, Orca and real hardware remain open.
Windows, macOS: unchanged.

The GTK Updates card runs the shared update worker on the native release
channel only. (Superseded by "GTK updates and startup recovery" below:
the card now installs and no longer shows the Package verification row.) An installed release build (`CAPTURES_NATIVE_PREVIEW_VERSION`
and its public key, as `scripts/native-preview-build.mjs` sets) starts
`CheckWorker::preview` and checks automatically. The card then follows the
worker's `Presentation`: the version and channel line,
Check Now, the status (danger text on failure) and, for an AppImage, a
Package verification row with Download and verify, live progress, Cancel
download and Retry download. The worker keeps the existing full and delta
acquisition and download format unchanged. It wakes the GTK main loop
through `MainContext::invoke`, and closing Preferences joins it off the UI
thread. Development builds make no request and keep "Updates unavailable"
with Check Now off. There is no development endpoint, stable or production
channel. "Restart and install" shows disabled, with a note that installing is
not available in this native build and a captur.es download pointer: the
public Linux package is still the wgpu build
(`ReleaseInfo` labels it `Renderer::Wgpu`), and swapping its host would
promote a native client, which waits for the four gates and the owner. That
staged-and-installable state needs a published native Linux package, so it
was not reached here. Checked against the live channel with a test release
build (2026.1.1, shipping key, isolated HOME): the automatic check showed
2026.11.605 as available. With `APPIMAGE` set, Download and verify
fetched 102,668,792 bytes with progress; Cancel returned to available and
left the staging directory empty. A full download ended in "Native update
signature verification failed." That refusal is correct: the channel's
Linux asset is the Tauri AppImage, whose signed file name is not the native
`Captures-<version>-linux-x86_64.AppImage`. That run also showed
"Downloading N of N" for minutes while the debug build verified 103 MB:
the shared release update path never reported Verifying. It now does, for every
host: `preview::Pending::download_verifying` signals once every byte has
arrived, before the signature and hash checks, and `CheckWorker` passes its
Verifying event through. The existing release download test asserts it
arrives exactly once, after the last progress, for valid and refused
packages. `smoke.py` checks that a development
build's Check Now stays off. X11 (Xvfb) only; Wayland and real hardware
remain open. Windows, macOS: unchanged.

The GTK Default microphone select lists Off, then the shared engine's
`captures_recording_platform::microphone_devices()`, the same call shipping's
`list_recording_audio_devices` and the wgpu workbench make. It enumerates on
a `gio::spawn_blocking` thread when Preferences opens, as shipping's
Preferences does, and keeps a saved device that is no longer present. On
Linux that engine is cpal's ALSA host, which PipeWire desktops serve through
pipewire-alsa; device ids stay `default` and `microphone:<name>`, so a choice
made here records in every host. There is no separate PipeWire enumeration,
which would invent ids the recorder cannot open. `smoke.py` gives the app a
null ALSA default device, opens the select, chooses "Default — default" and
checks it saves `default`. X11 (Xvfb) on GTK 4.8 and 4.14 only; a real
PipeWire session, USB microphones and hot-plugging remain unverified.
Windows, macOS: unchanged.

The GTK System appearance now follows the desktop while the app runs.
`system_look` reads the XDG Settings portal's `org.freedesktop.appearance`
`color-scheme` once before the first window is styled (a one-second limit,
so a dark desktop does not open light and flip) and listens for its
`SettingChanged`. When the portal states no preference, or there is no
portal, GTK's prefer-dark setting or a `-dark` theme name decides. Those are
the signals WebKitGTK reads for the shipping app's `prefers-color-scheme`,
and both GTK settings are watched too. A change restyles every window's
stylesheet and the open Preferences page's token-drawn switches and
swatches, as picking Light or Dark does. A Light, Dark or `--appearance`
look ignores it. Checked under Xvfb with xdg-desktop-portal-gtk on GTK 4.8:
with Preferences open on System, `gsettings set
org.gnome.desktop.interface color-scheme prefer-dark` turned the window
dark (background 239,239,242 to 11,11,14) and `prefer-light` turned it back.
CI has no portal, so the smoke does not cover it. KDE Plasma, Wayland and
real desktops not verified. Windows, macOS: unchanged.

GTK accessibility pass: every GTK window's AT-SPI tree was walked on GTK 4.8
under Xvfb, by Preferences, History with 1000 entries, the screenshot
editor, the recording editor, the previews and Send Feedback (405, 164, 116,
113, 36 and 54 nodes). None had a control or image without a name or text,
a focusable editable field without a name, or a focusable generic node
(panel, filler, label, section). The one gap found was the recording
editor's drawn crop handles, which now are slider widgets. `smoke.py` keeps
the check as `assert_accessible` on each of those windows, the staged
screenshot crop and the recording crop, so CI fails on an unnamed control
on GTK 4.14 too. The check is structural only: names, roles and focus
order, not what Orca speaks. Orca, Wayland, KDE Plasma and real hardware
remain unverified, so the accessibility gate is not closed. Windows, macOS:
unchanged.

GTK on Wayland: `smoke.py --wayland` runs the whole AT-SPI smoke on the
private headless Sway 1.9 fixture (`build_wayland_compositor_fixture.sh`)
with no X display. Input crosses the compositor through the
`wayland_drag_probe` virtual pointer and keyboard, windows are found and
closed through Sway IPC, and the clipboard is `wl-copy`. GDK's Wayland
backend reads the double-click time from GSettings, so the run uses a
private keyfile backend that allows the injector's slower clicks. Every
step that passes on X11 passes there too.

With the opt-in `layer-shell` feature, the preview stack becomes a
wlr-layer-shell surface on the Top layer, but only when the compositor
offers the protocol and the display is Wayland. It is anchored to
shipping's corner with `thumbnail_geometry`'s gaps as margins, and its
keyboard mode is on-demand. A carried pile moves through its margins: the
pointer's output position is the surface origin plus the pointer in the
window. Elsewhere, GNOME included, nothing changes.

Checked on the 1280 × 1024 headless Sway output with gtk4-layer-shell
1.3.0, pinned and built by `apps/native/gtk/build_layer_shell.sh`:
- The stack is no longer a Sway toplevel.
- Bottom-left cards span x 28–312 with their bottom edge at 952 (1024 less
  the 48 px auto-hide reserve, the 12 px gap and the 12 px padding), as on
  X11.
- Top-right cards end at x 1252 and start at y 24.
- Collapse keeps the anchored edge, and a carry from bottom-left to the top
  right re-anchors there and expands downward.

CI builds the library and runs clippy with the feature. KDE, GNOME and real
hardware not verified. Windows, macOS: unchanged.

GTK Open With: `--open-media PATH` and `-- FILE...` import each file
through the shared `OpenMedia` request on a worker thread, then open the
matching editor. A file already in History reuses its entry, and an open
editor is focused. Without `--scene`, no Preferences window opens. A
failure shows shipping's "Captures" error dialog with the shared reason.
`smoke.py` covers a PNG, an MP4 and a refused text file on X11 and Wayland.

Not done: forwarding files to an already running instance (the GTK host is
still `NON_UNIQUE`), the desktop file and MIME registration, the tray,
global shortcuts, onboarding, crash diagnostics, and the update and launch
notices. All of these need a GTK live-app mode (profile election and the
capture flow) first. Windows, macOS: unchanged.

GTK resource gate (Xvfb 1280 × 800 in an Ubuntu 24.04 container on two
vCPUs, GTK 4.14; release builds; the shipping Tauri 2026.11.07.3 `.deb`).
Each value is the median of three runs of the same journey: Preferences
idle, pointer hover and wheel scroll for 20 s each, then Capture History with
1000 entries opened and scrolled. CPU sums the whole process tree as a
percentage of one core; memory is the tree's PSS.

| | GTK (GL renderer, llvmpipe) | GTK (`GSK_RENDERER=cairo`) | wgpu | Tauri |
| --- | --- | --- | --- | --- |
| Launch to first painted frame | 1337 ms | 273 ms | 424 ms | 2950 ms |
| Idle CPU | 0.0% | 0.0% | 0.0% | 0.5% |
| Hover CPU | 8.3% | 5.5% | 118.8% | 70.0% |
| Scroll CPU | 6.7% | 3.5% | 118.8% | 52.5% |
| Preferences PSS / RSS | 245 / 271 MB | 109 / 137 MB | 210 / 233 MB | 617 / 1188 MB |
| History open | 94 ms | 94 ms | 112 ms | 429 ms |
| History scroll CPU | 40.1% | 17.8% | 156.9% | 137.5% |
| History PSS / RSS | 325 / 352 MB | 126 / 155 MB | 229 / 252 MB | 1044 / 1777 MB |
| Processes | 1 | 1 | 1 | 7 |

These numbers are Xvfb-only. Xvfb has no GPU, so GTK's default GL renderer
ran in software (llvmpipe), as wgpu's Vulkan did, and the cairo column says
nothing about real GPUs. The host keeps GTK's default renderer; there is no
automatic switch. `GSK_RENDERER=cairo` remains a documented manual override
for machines whose GL is software-only or broken. Measuring the GSK renderers
on real GPUs is on the Linux PC hardware list, with Wayland and longer churn.
Windows, macOS: unchanged.

GTK live-app mode, step 1: `--live` makes the GTK host the resident app.
Before GTK starts it takes the shared `captures_app::instance` election for
the profile's History root (the same code as wgpu and AppKit); a second
launch forwards its files or a bare relaunch and exits without UI or
settings writes. The resident process holds the application with no window,
survives its last window closing, and quits on SIGINT/SIGTERM or
`--quit-after`, dropping the election after GTK shuts down. Launch and bare
relaunch follow the shared `interactive_launch` and `reactivation`, and
forwarded files join the Open With import queue in arrival order. Not yet:
first-run setup (Preferences stands in), tray and launch notice, global
shortcuts, the capture flow, crash diagnostics and update notices. Verified:
the shared `instance_smoke.py` (both argument forms) on X11 under Xvfb, and
the GTK smoke's new `live` step on X11 and on headless Sway 1.9. X11 and
Wayland on real desktops not verified. Windows, macOS: unchanged.

GTK live-app mode, step 2 (first capture slice): Screenshot Display through
the shared capture flow. X11 uses `CaptureFlow` (Escape armed) and
`Request::CaptureDisplay` for the display under the pointer; Wayland uses
`PortalCapture` and `capture_portal_screenshot` with every Captures window
unmapped first, as the wgpu host. The preview stack hides first unless it is
included in captures, as shipping's HUD concealment, and settles for
shipping's 40 ms. The saved capture reloads History, joins the preview stack
and, with auto-copy, goes to the clipboard through `arboard`
(wlr-data-control on Wayland; GDK cannot set a Wayland selection without an
input serial). Entry point for now: `--capture display` on the launch that
becomes the primary; the tray and shortcuts follow. Not yet: the countdown
overlay (the delay is honored), region and window selectors, recording and
its HUD. Verified: the GTK smoke's `capture` step on X11 under Xvfb (real
X11 read) and on headless Sway 1.9 against a Screenshot portal fixture; the
preview stack after a live capture inspected under Xvfb with picom. The real
xdg-desktop-portal backends, GNOME and KDE not verified. Windows, macOS:
unchanged.

GTK live-app mode, step 3: tray and global shortcuts. The tray is shipping's
`build_tray_menu` as a StatusNotifierItem through `tray-icon` with `ksni`
(the wgpu host's choice; no GTK 3 joins the GTK 4 process), with shipping's
`tray_accelerator` labels. Rows for captures the GTK host cannot run yet
(New Capture, Region, Window and the three recordings) keep shipping's order
but are disabled; Check for Updates… follows release update metadata and
opens Preferences. Without a StatusNotifier watcher and host the app opens
Preferences and quits with its last window, as the wgpu host. Global
shortcuts use the shared `CaptureShortcuts` once setup is finished: the
global-hotkey X11 manager (the one `CaptureFlow` uses for Escape) or the
Wayland GlobalShortcuts portal, never both. A file monitor on the settings
file refreshes the tray accelerators and the bindings after Preferences
saves. Not yet: the portal bindings/Configure/Retry UI in GTK Preferences,
the launch notice, and the actions behind the disabled rows. Verified: the
GTK smoke's `tray` step (real dbusmenu GetLayout and clicks against a
StatusNotifierWatcher fixture) on X11 and headless Sway 1.9, and its
`shortcuts` step (real X11 key presses, rebinding after a settings change)
on X11; on Sway only that the portal owner starts, since the fixture has no
GlobalShortcuts portal. Real panels (GNOME AppIndicator, KDE, waybar) and
real GlobalShortcuts portals not verified. Windows, macOS: unchanged.

GTK live-app mode, step 4: first-run setup. A fresh profile's live launch
opens shipping's setup window (`Onboarding.tsx`, `.onboarding*`) built from
the shared `captures_app::onboarding` copy, `State::presentation` and
`Session` (check and complete on a worker; malformed settings fail closed
as shipping). Linux shows screen capture as Ready with no microphone row.
The `max-height: 600px` layout follows the window height, so the default
560 px window hides the lede as shipping. The primary button keeps
shipping's unstyled browser box (square, 2 px transparent border, 148 × 40
border-box) and its calm pulse. Until setup finishes, tray rows other than
Quit show setup and no global shortcut is registered; completion turns the
shortcuts on through the settings monitor. `captures-app::icons` gains the
shipping `ScreenAccessIcon` and the 16-unit `CheckmarkIcon`. Compared with
the Tauri harness (`?view=onboarding&mock=1&platform=linux&granted=1`) at
620 × 560 and 620 × 720 in light and dark: positions within 1–2 px; the
harness mock says Granted where Linux says Ready. Verified: the GTK smoke's
`setup` step on X11 and headless Sway 1.9. Windows, macOS: unchanged (they
do not use the new icon names).

GTK live-app mode, step 5: crash diagnostics. The elected live primary starts
the shared `captures_app::crash::Session` on its History profile (a failure
leaves capture available) and marks a clean exit on Quit or SIGTERM before
releasing the election. After an unclean session, a visible launch with setup
finished opens Send Feedback with the native hosts' review card (the wgpu
`crash_review_pending` behaviour; shipping Tauri has no equivalent card):
title, explanation, a mouse-selectable summary capped at 128 px, Copy summary,
Add to message (refused while sending or past 8,000 characters) and Dismiss
diagnostics. The summary label stays out of the Tab order; the buttons carry
its text for keyboard users. Verified: the smoke's `crash_review` step
(SIGKILL, relaunch, Add to message, Dismiss, then two clean quits with no
review) on X11 and headless Sway 1.9, plus light and dark renders. OS
exception reports and physical shutdown remain open. Windows, macOS:
unchanged.

GTK live-app mode, step 6: launch and update notices (`notices.rs`). A quiet
launch into the tray shows shipping's launch notice for 5 s and finishing
setup shows it for 15 s (`tray_notice` timings). Linux StatusNotifier hosts
never report the icon's position (`should_retry_tray_rect` is false), so the
notice is always the compact caretless glass rectangle at
`fallback_tray_notice`'s tray corner: an override-redirect
`_NET_WM_WINDOW_TYPE_NOTIFICATION` window on X11, an Overlay layer surface
with the `layer-shell` feature, and compositor placement otherwise. On
Wayland it names the tray route rather than keys, as the wgpu host. The
update notice renders `update_notice::present` as shipping's solid
`--surface-raised` card: shipping's four grid rows (compact cards share spare
height, the notes take it otherwise), notes with pull requests as real
buttons inline after the text, progress, restart, error with its download
fallback, the close warning and footer. `--scene update --update NAME`
drives it from the shared fixtures and stub; Hide/What's new persist
`show_update_changelog`. Live update checks now open it too; see the GTK live
update notice slice. Compared with the Tauri harness
(`?view=update&mock=1`, `?view=startup&mock=1&platform=linux`) at 2x in
light and dark over the same page colour: card sizes match every state; the
launch notice card is 1 px taller (text 1–2 px lower). The close warning
follows shipping's `openCapturesUpdateWarning` through the shared
`update_notice::open_captures_warning(installable)`: "Open captures reopen
after the update. Screenshot drafts are kept." for an update the app
installs, "Open captures will close. Unsaved edits are kept as drafts." for
a manual download, in every host that renders the shared presenter (GTK,
wgpu, AppKit, and later Win32). Verified: the smoke's
`notices` step and the launch notice in its `live` and `setup` steps on X11
and headless Sway 1.9.
Windows, macOS: unchanged.

GTK live-app mode, step 7: Screenshot Region and Window (`selector.rs`), from
the tray, the saved shortcuts and `--capture region|window`. X11 runs the
shared `CaptureFlow` with `RegionSession` / `WindowSession::prepare` for the
display under the pointer, frozen when Preferences says so, on an
override-redirect window covering that display. Wayland asks the Screenshot
portal for a still and selects over it on an Overlay layer surface (with the
`layer-shell` feature) or a fullscreen window, with every Captures window
unmapped; Window uses the portal's ScreenCast window picker, as the wgpu host.
The overlay draws the frozen texture once and re-records only the shade,
marquee, badge and window ring per pointer move. The guidance chip is a real
Status widget with shipping's copy, empty-click "Click and drag" feedback
(1.8 s, nudge) and pointer ducking; the size badge shows logical pixels, as
shipping's CSS pixels, while the file keeps physical pixels. The X11
WM_CLASS class is now "Captures", so the shared `captures_window_is_internal`
keeps the GTK host's own notices out of Window targets, as it does for
shipping. Compared with the Tauri harness (`?view=capture&mock=1`) at 2x:
the chip, feedback border, marquee, badge and window ring and title chip
match; the harness captures predate shipping's `capture-visible` reveal, so
they show no region shade where GTK shows `--capture-shade`, as shipping
does once revealed. Verified: the smoke's `selectors` step (guidance, empty
click feedback, Escape with nothing saved, a drag saving exactly 120×60, the
hovered fixture window named over AT-SPI and saved at 260×160) on X11 with GTK
4.8 and 4.14; on headless Sway 1.9 a 300×150 crop of the portal still with
and without `layer-shell`, and the ScreenCast refusal cancelling Window. Real
window managers, multi-monitor and HiDPI Wayland remain unverified.
Windows, macOS: unchanged.

GTK live-app mode, step 8: New Capture in Screenshot mode (`capture_bar.rs`
and `selector.rs`). The tray, saved New Capture shortcut and `--capture new`
open shipping's glass controls over Region; Screenshot Display opens the same
bar on Full screen. Real GTK controls expose Close, Screenshot/Record (Record
unavailable), Region/Window/Full screen, Aspect or Display, and Take screenshot
over AT-SPI. Region supports creating, moving and corner-resizing with aspect
locking; Window retains the clicked target; Full screen shows display identity.
Enter confirms from the surface, segments or primary action, not Close or a
select; Escape/Close cancel. X11 explicitly focuses the unmanaged bar window.
Target shortcuts switch in place; repeating the current target freezes the
visible controls before replacing the selector and skips countdown recapture.
Display switching retains the target. Wayland Region crops its portal still;
Full screen persists that same still through the shared session/commit gate,
preserving pixels and Display metadata without another Screenshot grant.
Window remains the compositor's ScreenCast picker. Wayland repeat capture is
portal-mediated, not a guarantee that a compositor includes the controls.
Verified: full GTK 4.8 X11 and headless Sway smoke (fullscreen and layer-shell),
GTK 4.14 targeted capture/selector/menu/tray/shortcut smoke, both GTK test
configurations and all four X11/layer-shell clippy combinations, the repository
check, and shared-workspace Rust tests/clippy/fmt. Checks cover exact portal-still
pixels with no second consent request, lock-after-consent refusal, the repeated
target preserving controls pixels, Enter from the focused segment, and countdown
cancellation restoring previews before another capture succeeds. A disposable
forced cancellation at the countdown handoff failed with close-first ordering
and passed after moving close after the successful handoff. Four 2560×1600
Tauri/GTK render comparisons and a pointer-interaction recording were inspected.
The shared `--glass-shadow` and default GSK renderer remain unchanged: a minimal
software-GL reproduction bands on llvmpipe but is clean on zink/lavapipe and
Cairo; this is not a real-GPU result. Recording/HUD is the next separate slice.
Real GNOME/KDE, GPU, Orca, multi-monitor and HiDPI Wayland acceptance remains open.
Windows and macOS hosts are unchanged; native remains opt-in, with no public
promotion, packaging or updater changes.

GTK screenshot countdown (`countdown.rs`): delayed X11 confirmations show the
remaining seconds on the selected display, with shipping's glass scrim, typography,
entrance/cancellation motions and Escape hint. Real GTK labels expose the number
and cancellation instruction over AT-SPI; disabling GTK animations skips motion.
The existing capture owner retains its generation, cancellation and commit gate.
After the monotonic deadline, the countdown unmaps before compositor settlement
and pixel acquisition. Escape saves nothing and restores hidden previews.
Wayland Window displays the countdown before requesting its portal picker;
already-approved portal stills and explicit frozen-controls captures skip it.
The recording countdown uses the same surface with recording-specific copy.
This does not promote native or change the macOS/Windows implementations.

GTK live recording controls (`recording_controls.rs`) are connected to the shared
worker through New Capture's Record mode, the recording tray actions and shortcuts.
On X11 the existing selector transfers its capture guard, selected display and
Region/Window/Full screen target to the controller. FPS, maximum resolution,
cursor/click coupling, desktop audio and microphone choices apply to this take;
Preferences are unchanged. Microphones enumerate off the UI thread. Changing
capture type retains the selection/options, and switching displays retains the
recording options. Enter on an option toggles it rather than starting a take.
The development entry point `--live --capture record-display` still records the
display under the pointer using saved settings. Both paths have a
cancellable countdown, Pause/Resume, Restart/Delete confirmations, microphone
mute, Stop into History, optional editor opening, and save-on-Quit. The accepted
take retains its parent generation while the existing Region selector borrows a
child for a screenshot. Hide requires a tray; New Capture and a bare relaunch
restore the controls. Session loss finalizes accepted media rather than discarding
it, and failed publication retains the recovery bundle. Tool discovery, capture,
encoding and finalization stay on workers. The GTK loop drains events and samples
the timer/meter, using `recording_hud` for control states, labels and error policy.
The hidden-controls notice uses the shipping glass card, capture icon and individual
saved-shortcut keycaps. On X11 it stays centered on the old HUD without taking
keyboard focus or intercepting clicks. Its six-second arrival/hold/fade ends before
the window closes at 6.2 seconds; disabling GTK animations leaves it still and
visible until then. Restoring the HUD dismisses the notice immediately.
Recording-control tooltip visual parity is still unfinished. Wayland recording
was connected in the GTK Wayland recording slice below. AppKit,
Win32 and the wgpu workbench are unchanged; physical-device and accessibility
acceptance remain separate gates, and Tauri remains the public app.

### GTK Wayland recording through the ScreenCast portal

The GTK host now records on Wayland, following shipping's portal path and
reusing the shared `captures-recording-xcap` ScreenCast/PipeWire source the
wgpu workbench uses. Everything above capture is the X11 flow: New Capture's
Record mode with its per-take options, the tray's Record rows, their
GlobalShortcuts-portal shortcuts, `--capture record-display|record-region|
record-window`, the shared serialized worker, the "RECORDING STARTS IN" countdown, the
HUD (Stop, Pause/Resume, Restart and Delete with confirmation, Mute, Hide, and
its Region screenshot as a child portal capture of the take), History, previews
and save-on-Quit.

- Targets: Full screen is `portal_display` and Window `portal_window`; the
  portal's picker chooses the screen or window when each segment starts, after
  the countdown, with no invented monitor geometry. Region is `portal_region`:
  the rectangle is drawn in New Capture over the portal still, converted to
  still pixels, and handed to the granted stream's first frame through the
  worker's `SelectRegion` callback, then persisted for resume, restart and
  recovery. When the shared screen's size differs from the still (another
  output was picked), the take is refused with an explanation rather than a
  guessed crop. The wgpu workbench instead re-selects over the first frame.
- Consent: no restore token or persistent grant; every new or resumed segment
  asks the portal again, as shipping's portal recorder. Every Captures window
  is unmapped for consent and the take; only the countdown and the HUD map.
- Revocation: when the compositor or backend ends the stream, the shared
  session fails the take; the HUD shows Failed with Retry and Delete, and the
  partial segment stays in recording recovery, including after Quit.
- Options: Show cursor and Show clicks are Unavailable on Wayland (shared
  capability), and saved cursor/click/keystroke settings are dropped for
  portal takes. The HUD shows shipping's "Use Hide controls to keep them out"
  note; a window take says it is limited to the portal-selected window.
- Placement: with the `layer-shell` feature on wlroots/KDE, the HUD is a Top
  layer surface anchored bottom centre, 24 px up, and is not draggable; the
  hidden notice is a click-through Overlay surface centred on it. Elsewhere
  (GNOME) the compositor places both windows, and the status area still
  starts a compositor move. A bare relaunch or New Capture restores hidden
  controls.
- Refusal: when the portal has no ScreenCast monitor source, New Capture keeps
  Record disabled, and the Record rows, shortcuts and `--capture record-*`
  show "Screen recording on Wayland needs the desktop's ScreenCast portal…"
  before any window is hidden or any portal request is made. The tray's Record
  rows are now enabled on both X11 and Wayland.

Differences from Tauri (read from source, not run on Wayland here): shipping's
AppImage runs GTK through XWayland, picks Display/Region in its own selector and
passes a monitor target to `start_native_segment`. On Wayland, xcap's recorder
then makes its own monitor-only ScreenCast request: source type 1, no cursor
mode and no restore token, so it also asks every time. It crops the region from
that stream using XWayland geometry. Shipping's README lists no window
targeting, cursor capture or click highlights on Wayland. GTK adds portal Window
recording (the picker's window) and maps Region onto the stream in stream
pixels instead of XWayland coordinates. Like shipping, it records no cursor or
clicks. Because the GlobalShortcuts portal decides the real New Capture
trigger, the hidden notice names the portal's trigger description, or only the
tray until the portal has bound one; the launch notice omits the keys on
Wayland.

Verified (orb, headless Sway 1.9, real xdg-desktop-portal 1.16, the pinned
SHM-capable xdg-desktop-portal-wlr 0.7.1 with the chooser off, WirePlumber and
the pinned PipeWire 1.0.5 fixture): the new `smoke.py --wayland --only
wayland_recording` step passed with the default build and with `layer-shell`.
On a coordinate-encoded 1280×1024 desktop, ffmpeg decoded the Full screen MP4
independently: first-frame pixels at five points matched the gradient within
6 levels, and the last frame matched the red background set mid-take. Pause and
Resume made a second portal request with no persist or restore data. The HUD's
child Region screenshot saved 200×100 of the live desktop. Hide and a bare
relaunch restored the controls. The Region recording, 300×200 at (100, 120),
persisted its selection, encoded at 300×200, and had its corners and centre
match the desktop. Killing the backend mid-take left a Failed HUD and a
retained, decodable segment of about 1.5 s after Quit. A fixture portal without
ScreenCast refused both Record Display and Record Region with no portal
request. The existing Wayland `capture`, `selectors`, `new_capture` and `tray`
steps still pass. X11 is unchanged except that the tray's Record rows no longer
depend on an X11 check, and its recording steps were rerun on Xvfb. macOS and
Windows are unchanged. Physical GNOME/KDE portals (interactive consent and
pickers), real PipeWire devices and microphones, multi-monitor/HiDPI, Orca and
cutover acceptance remain open.

## Progress dashboard

We are delivering stage 4 workflow slices and stage 5 editor slices.
**Implemented is not accepted:** native CI and private-X11/software-rendered tests
do not replace physical macOS/Windows/Linux, accessibility or mixed-DPI checks.
The detailed checklist below remains the release gate; unchecked does not mean
unimplemented. Later slice notes supersede earlier notes about missing behavior.

Native Preferences typography and row layout now follow the shipping
stylesheet more closely. On wgpu, the window title, card headings and brand use
the resolved semibold UI face. Descriptions use `--leading-snug` and a 52ch cap
measured from the face's "0" advance instead of a fixed estimate. Whole-row
switches (`.check-row.switch-row`) never stack in compact windows, and their
hints fill the copy column without the 52ch cap. The Choose… slot is sized to
its label. AppKit applies the same switch-row and measured-52ch rules; its
headings were already semibold. A wgpu regression checks uncapped inline switch
hints and compact-only select stacking at 880 and 560 px. Private-X11 Find passed in both
appearances at normal and minimum sizes. Windows/X11/Wayland share the wgpu
code, and AppKit is covered by the hosted macOS workflow only. Physical-host and
screen-reader acceptance remain open.

Compact Preferences windows (≤720 px) now follow shipping's control rules on
both hosts. Stacked selects and the Interface theme segmented control stretch
across the card, with segments sharing the track equally. The mini preview
corner picker stacks but stays right-aligned. Shortcut rows never stack. A wgpu
regression checks select width and recorder position at 880 and 560 px. The
AppKit compact-window test checks the same three rules on the hosted macOS
workflow. Physical-host acceptance remains open.

History now uses shipping's measured card and header metrics on both hosts. The
card body is 104 px, not 120, so a card is 274 px tall. Every card no longer
reserves space for a dropped-frame warning. A warning grows only its own row and
moves only its own card's actions. The Trash button is quiet
(`--text-subtle` on a transparent ground, danger surface on hover). The title
and primary labels are semibold, the lede is capped at 60ch with
`--leading-snug`, and the header sits `--s-9` from the top. 1020×720 renders of
Tauri and wgpu, idle and hovered, were compared side by side. AppKit is
covered by the hosted macOS workflow only. Physical-host acceptance remains open.

Wayland now supports Region screenshots, following shipping's portal-backed
Region overlay. **Screenshot Region** unmaps Captures' windows, runs any
configured countdown, then takes one Screenshot-portal still. The still fills a
fullscreen, compositor-placed selector that uses the shared region `Selector`,
and the confirmed selection is cropped from that still in shared Rust
(`acquire_portal_region_still` and `persist_portal_region`) and saved as a
Region capture. The portal reports no output geometry, so a multi-output still
is letterboxed into the selector's output; the crop always maps back onto the
still. Escape or closing the selector cancels without saving. Unlike X11, the
countdown runs before the still rather than after the selection, because the
selection is drawn over that still. A unit test crops asymmetric pixels at 2×
and rejects stale and empty selections. The private-Sway smoke
(`wayland_native_capture_smoke.py --region-only`) drags over a
coordinate-encoded desktop in both appearances, checks the exact 300×200 crop
and corner pixels, and checks that cancelling saves nothing. Region recording
followed in the next Wayland slice. Physical GNOME/KDE acceptance remains open.

Hidden windows now remap on wlroots before 0.16 (Sway 1.7, as shipped by
Debian 12 and Ubuntu 22.04). After a NULL-buffer unmap, that wlroots never
answers the remap's bufferless initial commit with a configure, so History stayed
unmapped after every portal capture, whether started from the tray or from
History, and reopening it could not help. The vendored winit remap now also
requests the toplevel's last mapped maximized state (`set_maximized` or
`unset_maximized`), which obliges a configure on every compositor. This matches
Tauri, whose GTK windows remap there. The Region smoke's cancel case now checks
that History is restored. Verified on headless Sway 1.7 and the pinned Sway 1.9
fixture: the full `wayland_native_capture_smoke.py` (real, cancel, failure, lock,
quit and Region cases, both appearances), `wayland_lifecycle_smoke.py` and
`wayland_visibility_smoke.py`. Physical GNOME, KDE and Sway hosts are not
verified. macOS, Windows and X11 are unaffected (Wayland-only code).

Wayland now records a Region, as shipping does. **Record Region** (tray or
shortcut) uses a new `portal_region` target and asks for one display ScreenCast
grant. The segment hands the stream's first frame to a host callback, which
shows it in the same fullscreen "Captures Region Selection" viewport and shared
`Selector` as Region screenshots. A worker keeps draining frames while the user
selects, and those frames are not counted as dropped. The configured recording
countdown runs after the selection, not before consent. Captures waits until
the compositor has unmapped the selector and countdown, then crops every frame
with `FrameTransform`, in that stream's own pixels, so it is exact and
multi-monitor safe. The selection, with the frame size it was chosen on, is
persisted in the take's options. Resume, microphone reopen, restart and
recovery reuse it, scaled with `FrameRect::from_logical` if a later stream's
size differs, without selecting again. Escape or closing the selector or
countdown cancels like a declined portal consent: the take is discarded and
nothing is saved. Click highlights and keystrokes stay unsupported on portal
recording. Unit tests check an asymmetric crop and even rounding, a resume
onto 2× and asymmetric stream sizes, the drain, serde round-trips, rejection of
out-of-frame selections, and the host's selection → countdown → settle →
reply order and cancel. `wayland_recording_host_smoke.py` now starts Region
from the real tray over a coordinate-encoded desktop in both appearances. It
checks that consent precedes the selector and the countdown follows it. It
drags 300×200 at (100, 120), records about 1.5 s, and checks the MP4 is 300×200
H.264 and that the corner, centre and gradient-span pixels of two decoded
frames match within 6 levels. It also checks that closing the selector saves
no media, draft or segment. Verified on the pinned Sway 1.9 compositor,
xdg-desktop-portal-wlr and PipeWire fixtures. Physical GNOME/KDE/Sway portals
and multi-monitor streams are not verified. macOS, Windows and X11 behavior is
unchanged: the target is Linux-portal-only. The macOS and Tauri matches reject
it like the other portal targets.

The AppKit screenshot editor's export bar and Layers heading now follow
shipping more closely. Copy image and Save carry the shipping `copy` and `save`
icons (Copy image is 112 pt; the export disclosure's minimum is 144 pt, so the
"Save as new file" switch keeps its room at 760 pt). "Change…" is a borderless
text action, as in shipping. The layer count is shipping's 19 pt
`--surface-sunken` pill with the count centered in it; before, the label drew
its digit at the top of the pill's frame. Compared with Tauri's
`?view=screenshot-editor&mock=1` render at 1000×642 and the hosted macOS
workbench's `native-pixels`. macOS: hosted XCTest renders only. Windows, X11
and Wayland: unchanged (wgpu already had the icons). The remaining footnote,
caption and filename differences were fixed in the next slice.

The AppKit export bar now uses shipping's `.screenshot-save-row` layout,
measured from Tauri's DOM at 1280, 1000 and 860 px. The footer is 77 pt above
1040 pt and 119 pt at or below it. It uses the CSS grid's tracks (disclosure
178–210, filename 240–390, Copy, a 1fr status column, actions; 170–200 and
230–1fr with the status moved to a full-width row at 1040 and below) and
their 12 or 8 pt gaps. All controls share one bottom edge.

- **Disclosure:** 44 pt.
- **Filename:** a muted 11 pt "Filename" caption, with "Saving to", the
  ellipsized mono path (at most 170 pt) and a borderless 10 pt "Change…"
  right-aligned above the field.
- **Field:** one 36 pt box holds the borderless stem and the inline format
  select, behind a divider; the accent border and ring show while editing.
- **Status:** a reserved 11 pt notice line (success or failure) above the
  always-visible hint. A failure replaces the hint but keeps its room.
  Shipping drops one line there, but on AppKit an error would then move the
  canvas under the pointer during a drop. The status is
  right-aligned in its column, or left-aligned in its own row.
- **Copy image, Show in Folder and Save:** 36 pt with 12 pt type and 14 pt
  icons.
- **Save as new file:** a token-drawn 28×16 switch with its 11 pt label and
  the divider before Save, replacing the stock `NSSwitch`.

Primary buttons are now semibold, as in shipping. The canvas and inspector
shrink by the taller footer. AppKit still allows a 760×540 editor window,
below Tauri's 860×600 minimum; that is the next slice. Compared side by side
with the Tauri harness (`?view=screenshot-editor&mock=1`). macOS: XCTest
renders on a macos-26 sidecar (Xcode 26.3) and the hosted macOS workbench.
Windows, X11 and Wayland: unchanged, since this is AppKit-only.

AppKit Preferences now groups the ten accent chips in one radio group named
"Accent color", the visible label (shipping and Win32 also changed their
accessible name from "Color theme" in #1237). macOS: the full CapturesNative
suite (634 tests) passes on a macos-26 sidecar (Xcode 26.3). Windows, X11,
Wayland: unchanged (AppKit-only).

The AppKit editor zoom slider now draws shipping's `.screenshot-editor-zoom-slider`:
a 12 pt `--surface-raised` thumb with a `--border-strong` ring on an unfilled
3 pt `--n-6` track. Fixing it exposed a token-alpha bug across 42 AppKit drawing
sites: disabled-state fading used `withAlphaComponent(alpha)`, which replaced a
translucent token's own alpha, so enabled `--border-strong`, `--border`,
`--border-subtle` and `--control-border` strokes drew near-opaque. They now
scale the token alpha (`NSColor.faded`) like CSS `opacity`. macOS: the full
CapturesNative suite (634 tests) passes on a macos-26 sidecar (Xcode 26.3, with
ffmpeg); header compared with the Tauri harness at 860 pt. Windows, X11,
Wayland: unchanged (AppKit-only).

The AppKit canvas W/H fields are now shipping's compact `NumberInput`: 74×28
with a 22 pt Increase/Decrease column, centred mono digits, no fill or border
until hovered (`--border-strong`) or edited (accent border, field fill). Each
step commits one canvas resize, as shipping's `onTextChange` + `onCommit` do,
and the 1–16384 bounds disable the matching stepper. macOS: 196 ScreenshotEditorTests pass on a macos-26 sidecar (Xcode
26.3); header compared with the Tauri harness at 860 pt. Windows, X11, Wayland:
unchanged (AppKit-only).

The AppKit editor header now lays out like shipping's flex row instead of
fixed-width controls. Past its natural width both sides shrink in proportion:
the zoom group through its buttons and slider (24.5 pt buttons at 860 pt), the
Canvas toolbar through its Background picker, which then clips. The Canvas
label no longer drops. Zoom cells include their 1 pt dividers (zoom group
236/260 pt, not 240/264), Trim edges and Background color draw shipping's
inherited 13 pt regular text, and Background color has its 11 pt chevron.
Header frames match shipping in macOS WebKit (Playwright, SF fonts) within
0.6 pt at 860, 900, 1040 and 1400 pt. macOS: 195 ScreenshotEditorTests pass on a macos-26
sidecar (Xcode 26.3). Windows, X11, Wayland: unchanged (AppKit-only).

The AppKit screenshot editor's minimum window is now Tauri's 860×600
(`min_inner_size(860, 600)`), not 760×540. Its inspector divider maximum now
uses shipping's `min(480, width − 56 − 360)`; AppKit had subtracted another
28 pt, so the 860 pt maximum is now 444 like Tauri, not 416. At the minimum,
Trim edges keeps its label, as in Tauri. Compared side by side with the Tauri
harness at 860×600. macOS: full ScreenshotEditorTests pass on a macos-26
sidecar (Xcode 26.3). Windows, X11, Wayland: unchanged (AppKit-only).

The screenshot editor viewport now matches shipping on both hosts. Fit keeps
shipping's 28 px around the image (`(clientWidth - 56) / width`). The canvas
draws `.screenshot-canvas-surface`'s 1 px `--border` ring and `--shadow-lg`. An
unresized inspector follows the window's default width (280 at or below 1040,
else 320), and Enter or a double-click on the divider unsets it again, like
shipping's null `preferredSidebarWidth`. Before, the first width stuck. The
wgpu inspector-separator test fails without the reset change. The X11
zoom, canvas-interaction and inspector-resize smokes pass; edge probes now
expect the ring rather than bare surface. AppKit is covered by the hosted macOS
workflow only. Physical-host acceptance remains open.

The screenshot editor's canvas well uses shipping's `--editor-canvas` on both
hosts: `--surface-sunken`, or the deeper `--n-5` in light mode. Before, it was
`--surface-canvas` in both appearances. On AppKit, the canvas now fills its
column like `.screenshot-canvas-viewport` instead of a rounded, bordered card.
On wgpu, the inspector is `--surface-raised` with a 1 px `--border-subtle`
left edge and shipping's 4 px accent bar while the divider is hovered, focused
or dragged. egui's own separator used to stroke that edge almost black. The
filename field is `--surface-field`, and Copy image and Save show their 14 px
shipping icons. 1280×800 light and dark renders match the Tauri harness in
well, inspector, divider and field pixels. AppKit is covered by the hosted
macOS workflow only.

Numeric fields follow shipping's `NumberInput` draft contract (#1210). While
typing, empty and out-of-range drafts stay visible and only finite in-range
values publish, so clearing a text size and typing 12 no longer applies 8
first. Blur or Enter clamps a finite draft, and an empty or invalid draft
restores the last value. A blank field steps from the last value, not the
minimum. On wgpu this lives in the shared `NumberInput`. On AppKit,
`TokenNumberField` steps a blank draft from its last committed text and offers
`committedDraft()`, which both text-size fields apply when editing ends.
AppKit layer width and height still restore the accepted size rather than
clamping. AppKit is covered by the hosted macOS workflow only.

The screenshot editor's color field was audited against the shipping
`ColorField`. No change was needed. Tab reaches the eight swatches in order,
then the custom tile, then the hex field once the custom picker is open.
Space and Enter choose a swatch.
Arrows remain owned by the focused widget, following the existing wgpu rule.

Shared wgpu numeric fields apply Up/Down events in arrival order, including
clamping at either limit. The first arrow after Tab retains numeric-field focus
instead of also navigating to a neighboring control; a two-field regression
checks both directions without an intervening focus-lock frame.
Tab and Enter leave subsequent arrows unconsumed
instead of stepping the previous field. Escape retains egui's whole-pass focus
cancellation. The existing numeric control regression checks both bounds,
adjustment → departure → adjustment, and unchanged Escape cancellation;
AppKit already steps from its current field editor one event at a time and is
unchanged. Windows/X11/Wayland share this implementation; physical Windows,
Wayland and screen-reader acceptance remain open.

The wgpu screenshot zoom preset menu now uses the shared select's ordered
keyboard handling and accessible listbox instead of a generic popup. Its compact
monospace trigger retains the zoom group's geometry; Fit, custom zoom, 50%, 100%
and 200% remain view-only actions. Selecting Fit again still resets pan, while
ordinary select consumers retain change-only notifications. The editor regression
covers Tab then ArrowDown, cancellation, custom-row removal, assistive selection,
Fit reselection and unchanged document/worker state. AppKit keeps its native
NSPopUpButton. Windows/X11/Wayland share this implementation; physical Windows,
Wayland and screen-reader acceptance remain separate from automated Linux checks.
This slice does not authorize public native downloads.

The shared wgpu custom select now processes keyboard events in arrival order,
including repeated arrows in one frame. Tab-to-select followed immediately by
an arrow retains trigger focus instead of allowing egui's directional navigation
to take it. End/Home/Enter selects the first enabled option; Escape before Enter
cancels and reopens rather than selecting the cancelled highlight. A selection
followed by Space may reopen, and a following Tab leaves without focus being
stolen back. Existing field, inline and glass select styles and accessibility
semantics remain unchanged. The real-X11 output-size fixture saves independently
checked 75% and 50% images through rapid keyboard sequences and retains pointer
coverage for Custom. AppKit is unchanged; physical Windows, Wayland and
screen-reader checks remain open. This does not migrate the separate custom
zoom-presets menu or close any native release acceptance gate.

The AppKit screenshot zoom slider now keeps its native NSSlider drawing and
0–1 logarithmic track while exposing 5–800% numeric accessibility values and
bounds. Assistive SetValue accepts finite percentages, clamps to those bounds,
and uses the existing view-only zoom action. Increment/decrement and arrow keys
move 1% of the logarithmic track; Page Up/Down move 10%, Home/End reach the limits,
and Tab keeps normal native traversal. Disabled sliders reject every adjustment
path. This matches the already-implemented Windows/X11/Wayland wgpu contract;
those hosts are unchanged in this slice. The existing AppKit zoom regression
also covers keyboard events through NSWindow, accessibility actions, disabled
and nonfinite inputs, retained focus, unchanged documents and comparison output.
Hosted AppKit execution and physical VoiceOver acceptance are separate gates;
this implementation does not authorize native public downloads.

Shared wgpu range sliders (annotation/brush settings and recording volumes) now
retain focus on the first arrow immediately after Tab, matching native range
input behavior. Rapid adjustment → Tab → adjustment sequences apply only the
keys before departure; they neither cancel Tab nor change the previous slider
afterwards. Discrete undo steps and ordered accessibility actions are retained.
The egui frame regression reproduces the original focus loss and covers
both sides of the Tab boundary; recording audio fixtures re-enter each volume
slider through Tab before exporting independently measured stereo tone gains
(25% system audio and 175% microphone, dark and light private-X11 runs).
AppKit keeps its native sliders. Windows/X11/Wayland share this implementation;
physical Windows, Wayland and assistive-technology acceptance remain open.

Both native Shapes flyouts follow Tauri's keyboard model: opening focuses the
current shape, arrows wrap through the three-column grid, Home/End reach its
first/last item, and Enter/Space choose without editing the document. Choice,
Escape and Tab (including Shift+Tab) restore the Shapes trigger; an arrow from
that trigger opens the flyout again. Outside clicks keep their normal focus
behavior. wgpu uses the token focus ring; AppKit uses its native button focus.
The rail regressions exercise focus, wrapping, choice, dismissal and unchanged
documents. The private-X11 history-shortcut fixture also draws and undoes a
keyboard-selected Triangle, validating its saved shape rather than only an open
menu. Physical macOS/Windows/X11/Wayland and screen-reader acceptance remain open.

The wgpu screenshot-editor zoom slider now owns arrow keys (1% of its logarithmic
track), Page Up/Down (10%) and Home/End (5–800%) while focused. Tab still leaves
the control; the first arrow after Tab cannot move focus. Accessibility reports
the displayed zoom percentage, bounds and Fit description, with ordered
increment/decrement/finite SetValue actions. Pointer and keyboard input share the
existing view-only zoom path, without document edits, worker jobs or Undo entries.
The regression exercises the rendered editor's Tab order and accessibility tree;
the private-X11 zoom fixture checks real keys against independent canvas-edge
pixels and unchanged capture/draft data. AppKit retains its existing NSSlider;
this slice changes only the Windows/X11/Wayland wgpu host. Physical Windows,
Wayland and screen-reader acceptance remain open. Media upload quota prevents
visual inspection of this slice's captured screenshots/recording in the orb.

Native update restart snapshots include Preferences visibility, screenshot draft
owners and adopted saved-copy sources, recording editors, and ordered preview IDs.
Both hosts snapshot before teardown and preserve the editor veto. Restart refuses
captures missing from History; startup skips missing entries without stopping the
remaining restores. AppKit resolves adopted sources after queued exports drain and
reopens closed editors if installation is cancelled. wgpu waits for startup History
and display enumeration before restoring. Wayland keeps its no-floating-preview
policy and reopens normal editors. Window placement, undo stacks and unsaved
recording edits are not persisted. The private helper transports remain bounded,
one-shot and target/session-bound; old Preferences-only records still work.
Shared Rust/FFI and native host regressions cover these contracts. Hosted macOS,
Windows, private X11/Wayland runtime checks and physical acceptance are distinct;
this implementation does not close the update/distribution acceptance gate.

Native History replaces “On this device” with the shipping ghost **Back to
Preferences** button and shared left-chevron path. It stays available in loading
and empty History, opens or focuses/unminimizes the separate Preferences window,
and leaves History open. AppKit reuses `showPreferences(revealing: nil)`; wgpu
reuses its Preferences viewport without changing the selected settings section.
The AppKit History tests cover copy, minimum-width containment and keyboard order;
the X11 History smoke covers real navigation at normal/minimum sizes in light/dark,
same-window restoration, and unchanged History/source bytes. macOS and Windows
execution, Wayland navigation and physical window-manager acceptance remain
unverified in the Linux orb. This slice does not promote a native download.

Windows native frozen selectors now use the shipping cursor-preview policy for
region/window/display selection and screenshots during recording. The preview
includes the originally sampled system cursor only when screenshot cursor
inclusion is enabled; the session retains clean capture pixels so final cropping
cannot blend twice or retain a cursor whose hotspot lies outside the crop.
Counted-down captures still acquire fresh pixels and cursor. The same shared
function produces shipping overlay snapshots; its existing PNG/pixel regression
remains unchanged. AppKit keeps its borrowed cursor-free preview through the
unchanged C ABI, and X11/Wayland preview behavior is unchanged.

| Platform | Frozen cursor preview implementation / verification |
| --- | --- |
| AppKit/macOS | Existing cursor-free preview retained; no physical verification in this Linux orb |
| Windows | Native preview connected; cursor inclusion/freeze/countdown regressions added to native CI; physical cursor/DPI acceptance open |
| X11 | Existing cursor-free preview retained; region/window pixel regressions pass in the Linux orb; physical acceptance open |
| Wayland | Portal acquisition unchanged; no direct frozen-selector cursor acquisition or invented X11 fallback |

Every frozen selector now draws the sampled cursor, not only Windows: a frozen
macOS or X11 screen showed none, so whether a screenshot included the cursor
looked random. The session draws it once into a preview copy that AppKit borrows
through the existing pixels C ABI; final crops still composite onto the clean
frame. The same change folds the screenshot cursor switch into
`recording.show_cursor`, shown in Preferences as "Show cursor in screenshots and
recordings"; loading an older profile keeps the cursor off if either former
switch was off. The capture menu's Show cursor still overrides one recording.

| Platform | Frozen cursor preview, all hosts |
| --- | --- |
| AppKit/macOS | Preview connected through the pixels C ABI; Swift tests and physical check not run in the Linux orb |
| Windows | Unchanged preview path; not built in the Linux orb |
| X11 | Preview connected; shared region/window pixel regressions pass in the Linux orb; physical acceptance open |
| Wayland | Unchanged: no frozen-selector cursor sample |

The private Wayland video/recording fixtures now have an isolated PipeWire 1.0.5
daemon option. Its node/link completion guard excludes parameter-enumeration
results from pending sync work without dropping parameters or typed errors.
The deterministic component probe reproduces premature node-state completion,
unfilled MemFd-mask delivery and premature input-link completion on stock 1.0.5;
five patched scenarios and ten no-parameter controls pass in the Linux orb.
It uses real PipeWire nodes/links/work queues with controlled SPA endpoints, not
the client-node wire protocol. Only the test daemon uses private libraries;
Captures, WirePlumber and the portal backend retain installed libraries.
No shipping renderer, installed daemon or buffer-rejection policy changes.
macOS, Windows and X11 production paths are unchanged; physical GNOME/KDE,
stock-distro and cross-platform acceptance remain open.

Native Wayland shortcuts now use the public GlobalShortcuts portal with
desktop-authoritative membership and trigger descriptions. Preferences exposes
Pending/Bound/Unavailable, read-only rows, v2 Configure and explicit Retry.
Denied/lost sessions do not fall back to X11 or restart consent automatically.
Partial changes invalidate queued/held routing before ListShortcuts reconciliation.
The 26-case private-bus suite includes directed spoof signals, failed/cancelled
List requests and held host dispatch. The 14-case private-Sway host suite covers
dark/light normal/minimum UI, Configure/Retry, screenshot pixels, window-only failed
recording cleanup and pending/event-heavy Quit. The same-role remap patch now rejects stale configures
before SCTK ACK and stops rendering during drain; its immediate-hide/cancelled-remap
pixel regression passes on headless Sway 1.7 and 1.9 (see the wlroots 0.15 remap
note); the pinned headless test fixture is not a desktop install.
The hidden live root now declares children on its first UI pass even when settings
load immediately; otherwise a quiet launch could consume the notice's one-shot
paint request without creating it. Private-Sway lifecycle and real dark/light
recording regressions pass. Isolated capture/recording smokes preserve the selected
compositor PATH after dropping privileges instead of silently using old system Sway.
Region screenshots remain unsupported even when granted; Window screenshots now
use the window-only ScreenCast source described below, requiring backend support.
Capture completion now requests a child-declaration UI pass, so Preferences returns
even when the Wayland History root remains hidden. The shortcut-host fixture waits
for a portal screenshot's intentional History presentation before launching its next
take, then explicitly exercises recording cleanup with History hidden and shown.
Compositor focus is checked before pointer/scroll input; stale layout geometry alone
does not establish that Preferences is the input target. Window-tree and full-desktop
failure captures retain evidence for restoration failures. macOS is unchanged;
Windows/X11 share the completion request but physical acceptance remains open.

Portal commands now acquire selector-input ownership only when the native host
accepts them, not when the D-Bus worker receives a release. The portal's timestamps
have an undefined base and are not merged with native pointer/key chronology.
Direct shortcut receipt stamping is retained, including the ordered X11 transport.
The no-window public-API diagnostic holds host dispatch while the real private-bus
worker receives Display → Record Window → Display. The base advanced the observed
revision to 3 while the host remained at 0; the correction keeps both at 0, then
advances them once per accepted command in order. Suppression, capture replacement,
cancellation, membership reconciliation, session closure and explicit Retry cannot
replay discarded commands or advance ownership for rejected commands. This tests
command ownership under a real capture gate, not a Wayland region selector: that
feature, native/portal hardware chronology and physical compositor acceptance remain
open. macOS remains unchanged; Windows ownership is refined below.

Windows now assigns selector ownership when the host accepts a shortcut command,
not when `global-hotkey`'s background release poller fires. Registration conflicts,
release-triggered activation, suspension and Win+Shift+S takeover remain unchanged.
This is command order, not physical shortcut-versus-pointer chronology; it does
not remove polling or guarantee one action per rapid physical tap.

A real hosted-Windows transport experiment rejected a raw-input replacement:
registered hotkeys suppress their raw make events. `RIDEV_NOHOTKEYS` restores the
foreground stream, but still loses makes while a different process owns focus.
The German-layout control also confirms VK_Y and physical KeyZ differ. The
standalone `apps/native/windows_input_probe.py --allow-input-injection --output
result.json` diagnostic retains strict failing prerequisites; `--no-hotkeys` tests
the rejected alternative. Run only on a disposable interactive Windows desktop.
The dedicated Windows workflow tests command ownership by default; its explicit
raw-input experiment remains expected to fail, not a green acceptance gate.
[Recorded Windows counterexamples](https://github.com/joswayski/captures/actions/runs/38094936980)
are synthetic SendInput evidence, not physical-keyboard or native-host acceptance.

| Platform | Desktop-shortcuts slice implementation / verification |
| --- | --- |
| AppKit/macOS | Existing direct manager and local recorder retained; shared Linux adapter gated; no physical verification in this Linux orb |
| Windows | Existing registrations/release transport retained; selector ownership moves to host command dispatch; raw-input replacement disproved on hosted Windows; physical chronology/acceptance remains open |
| X11 | Existing direct registrations retained; disposable real-key/tray shortcut-editing regression passes; physical acceptance open |
| Wayland | Portal protocol and native private-Sway input/routing/presentation exercised; physical GNOME/KDE key delivery, consent, accessibility and mixed-DPI acceptance open |

Both recording-editor hosts now initialize new windows from persisted export
format, GIF FPS and maximum width. The shared shipping policy retains GIF sources,
uses explicit GIF/WebM preferences for video, and preserves a WebM source when the
preference is MP4. WebM keeps its unavailable-export state; explicit conversion to
MP4/GIF remains available. Refocus and subsequent worker results do not reapply
defaults over edits. Custom valid defaults such as 27 FPS and 704 px have visible
menu labels. GIF palettes still follow editor quality; capture still makes a video
master. Dark/light private-X11 smokes independently probe 81 frames at 704×396,
then 36 frames at 480×270 after user changes, decoded colors and unchanged source
bytes. Normal/minimum renders were inspected. The mixed GIF/MP4/WebM/still import
regression explicitly chooses MP4 for its conversion checks.
Loaded defaults are now the clean opening baseline, before and after asynchronous
preview acceptance. Preview application still gates export; later user edits still
require Save or discard. Refocus does not reset that baseline, and a successful Save
rebases it. Private-X11 recovery closes the unedited GIF editor normally in both
appearances; the export-defaults smoke closes/reopens without Save or discard, then
checks the discard guard after an actual user change. AppKit has matching XCTest
regressions. macOS CI exposed one remaining custom-cadence error: accepting 27 FPS
filtered it through the preset-only list and restaged 15 FPS, making clean defaults
dirty. AppKit now retains every valid 8–30 FPS cadence and its menu label across
preview and seek results. Tests cover clean custom 9/27/29 FPS opens, repeated
worker publication, no duplicate menu entries and closing without discard.
[macOS CI](https://github.com/joswayski/captures/actions/runs/37381655729) passed
570 XCTest cases (6 existing skips, 0 failures), including the correction.
Normal/minimum light/dark renders were inspected: Save remains enabled for the
accepted export defaults. The fake-worker preview remains a processing placeholder;
the menu assertions, not those renders, verify custom FPS. No physical verification
is claimed.

| Platform | Recording export-defaults slice implementation / verification |
| --- | --- |
| AppKit/macOS | Implemented through the shared C ABI; macOS CI passes the custom-FPS and clean-baseline regressions; normal/minimum light/dark renders inspected, no physical verification in this orb |
| Windows | Implemented through the shared wgpu editor; Windows CI builds/shared tests and native-window smoke pass; real custom-default exports and physical acceptance unverified |
| X11 | Verified on disposable software-rendered X11 in both appearances, including real exports and mixed-file regression; physical acceptance open |
| Wayland | Implemented through the same wgpu editor; shared tests pass, compositor/physical export-defaults acceptance unverified |

The Linux screenshot portal acquisition slice now runs without X11 enumeration,
subscribes before requesting, verifies response handle/owner, closes cancelled or
timed-out requests, and never falls back to direct capture after cancellation.
Portal-owned files are read without modification/deletion. A no-window diagnostic
passes private D-Bus adversarial-response cases and the real frontend → wlr →
headless Sway path with all 52,700 independently expected pixels matching.
The wgpu host now connects it to **Take screenshot…** in History. It unmaps all
current Captures viewports, waits for compositor-processing acknowledgements,
then requests the portal on a worker. Success restores the windows and inserts
one normal History artifact; cancellation, failure, session loss and normal Quit
release the process capture gate without adding media. Hidden repaint work never
presents a buffer over the capture. Private winit/eframe patches are confined to
the native candidate; no shipping dependency changes.
Dark/light headless-Sway host tests cover real acquisition, repeated captures,
three-window exclusion, cancellation/failure, simulated lock and pending-request
Quit. Portal consent, extent and cursor inclusion remain backend-controlled.
The failure-dialog fixture waits for the restored workspace's mapped windows and
enabled screenshot action before arranging/focusing the dialog and clicking OK.
Mapping the dialog alone is insufficient: a later History remap can cover it, and
Wayland ignores the native always-on-top hint. This private scene verifies dismissal
and same-process recovery, not physical compositor stacking or focus acceptance.
History Edit opens portal captures directly in the screenshot editor; floating
preview Restore is disabled with a limitation tooltip. Both appearances exercise
the real History Edit action. No monitor identity/origin is invented; no mini
preview is placed. The compositor may reposition windows after remapping.
Native region/window selection, countdown,
global shortcuts, preview placement and recording remain open.

| Platform | This slice's implementation / verification |
| --- | --- |
| AppKit/macOS | Existing path unchanged; portal API/probe explicitly Linux-gated; no physical-host verification |
| Windows | Existing path unchanged; probe reports unsupported; no physical-host verification |
| X11 | Existing acquisition path retained; private-X11 capture regression exercises the patched renderer; diagnostic rejects DISPLAY rather than falling back |
| Wayland | Portal screenshots connected to History and exercised on disposable headless Sway; physical GNOME/KDE acceptance and broader capture/recording parity remain open |

The Linux video-source slice acquires one portal-selected display through
CreateSession → SelectSources → Start → OpenPipeWireRemote. It pins the portal's
unique owner, rejects peer/wrong-handle signals, refuses denial/cancellation and
never connects to an unrestricted PipeWire server or falls back to xcap. Consent
and calls are bounded; session/request resources close on failure or cancellation.
The source exposes one bounded CPU-frame channel with validated raw RGB layouts,
dropped-frame accounting, format-change rejection and deterministic worker cleanup.
It does not invent display geometry from compositor-space stream properties.

Thirteen private protocol cases and a real ScreenCast/PipeWire diagnostic passed
with DISPLAY unset: 24 changing frames across two sessions, both independently
specified asymmetric phases, exact final pixels, active-stream cancellation and
reopen. Terminating a backend with a running granted stream ends the source
promptly without output or frame timeout; this is transport-loss coverage, not
physical permission-revocation acceptance. The SHM-only Sway fixture uses pinned wlr 0.7.1 with a **fixture-only format
guard backport**; its selection/consent/grant paths remain unchanged and it is
never installed. Stock 0.7.x rejects SHM-only Start, 0.8.x regresses SHM-only init,
and the intermediate constraints rewrite renegotiates on every frame. These tests
do not establish stock-backend or physical consent acceptance.
The source probe writes PNG diagnostics. The subsequent session slice encodes
real MP4/GIF through the shared native runtime, using an explicit `portal_display`
target with no monitor descriptor. Consent/first-frame cancellation reaches the
worker; pause/resume obtains a fresh grant. Source loss stops encoding, fails the
take and preserves decodable media for recovery. An explicit local stop removes
the PipeWire callbacks before disconnecting, without reporting false stream loss.
The session diagnostic creates only new isolated data. It passes the same 13
adversarial protocol cases plus real MP4/GIF publication, asymmetric pause/resume,
restart replacement, discard/cancel and interrupted/lost-stream recovery. FFmpeg
decodes both independently specified phases at four asymmetric locations; lossy
encodings use a stated 15-channel tolerance, not byte equality. Native controls,
audio/cursor acceptance, capture-window exclusion and region/window selection
remain open; the resident Wayland recording gate is unchanged.

| Platform | Video-source slice implementation / verification |
| --- | --- |
| AppKit/macOS | Existing recorder retained; portal target/probes explicitly unsupported; shared session accepts existing descriptors; physical host unverified |
| Windows | Existing xcap recorder retained; portal target/probes explicitly unsupported; shared session accepts existing descriptors; physical host unverified |
| X11 | Existing acquisition and pointer path retained; shared encoder/lifecycle refactored; diagnostics reject DISPLAY and cannot fall back to X11 |
| Wayland | Portal/PipeWire source and real MP4/GIF sessions exercised on private Sway with the disclosed fixture patch; resident UI, audio/cursor and physical GNOME/KDE acceptance remain open |

The orientation follow-up requests SPA video-transform metadata and normalizes
every raw buffer before publishing pixels and dimensions. Missing metadata keeps
identity for already-normalized producers; unknown transforms fail rather than
guessing. Plain rotations are undone, while reflected rotations are self-inverse.
An actual 180° Sway output reproduced inverted pixels before the fix; an initial
wrong 90° direction also failed the independent fixture. All eight transforms now
pass, plus normal → 180° → normal within one active same-size stream: 168 frames,
640,000 exact final-image pixels. The 69 protocol cases (including 15
window-screenshot cases), seven MP4/GIF sessions and stream-loss recovery remain
green. The private wlr SHM-only backport limitation above still applies. The
unchanged X11 New Capture controls smoke also passes seven scenarios and 15 exact
pixel/metadata captures with the upgraded dependency. Its additional
`--target-shortcuts` variant leaves a settled region disabled on both the published
#1048 baseline and this build; that input-ownership follow-up remains open.

Safe metadata access requires PipeWire/SPA Rust bindings 0.10.1 and Linux
development headers 0.3.62+. Their shared native library links resolve xcap to
0.9.8 in root/native lockfiles; the upstream patch changes Linux connection reuse
and dependencies, not macOS/Windows implementations or the public API. No
recording target, portal consent, shutdown or fallback policy changes here.

| Platform | Orientation slice implementation / verification |
| --- | --- |
| AppKit/macOS | Portal implementation remains Linux-gated; xcap patch implementation unchanged; runtime and physical acceptance unverified |
| Windows | Direct recorder unchanged; resolved xcap dependency updated; runtime and physical acceptance unverified |
| X11 | Acquisition/targeting unchanged; shared locked tests/Clippy and seven real private-X11 controls cases (15 exact captures) pass; pre-existing target-shortcut release failure tracked separately; physical acceptance unverified |
| Wayland | All eight transforms and same-size changes checked through real private-Sway/PipeWire frames; physical rotation, GNOME/KDE, mixed-DPI and GPU acceptance remain open |

The recording-controls follow-up connects **Record display…** in Wayland History
to MP4 recording using preferences, a geometry-free native countdown and the normal
HUD. The recording worker verifies FFmpeg/ffprobe before preparing the take;
the process gate/session watcher no longer requires X11 Escape registration.
History, Preferences and countdown surfaces are acknowledged unmapped before
portal consent. Pause/resume, confirmed restart/delete and Stop share the existing
session. Consent cancellation is typed through acquisition: an empty initial take
is discarded, while cancelling resume retains paused media. Fatal video-source
loss is distinct from audio warnings, stops the controls/timer and restores History
recovery after the worker releases its owner. Linux still includes HUD pixels;
Hide requires a working tray restoration path, and the notice says when it is absent.
Region/window selection and click/keystroke overlays remain unsupported on Wayland.
The Screenshot control and display screenshot route now acquire a separate
desktop-portal still while running or paused, with the configured screenshot countdown.
Its child generation retains the accepted recording parent without X11 grabs.
All Captures viewports, including children with unknown visibility, must acknowledge
unmapping before submission. Hidden-root UI passes replace the HUD callback before
capture and restore it afterward without exposing the workspace or overriding
manual Hide. Child cancellation/failure retains the take and paused clock;
source/session loss retires uncommitted children, and Quit closes pending requests
before finalizing the accepted take. Portal extent/consent/cursor policy is unchanged.
The dark/light private-Sway host checks active and paused exact still pixels,
unchanged paused time, cancellation/failure without History artifacts and pending-child
Quit with exactly one playable video. A transparent private cursor theme removes
cursor timing from the pixel expectation, not from physical acceptance.
macOS/Windows retain their direct child paths and remain unverified in this Linux orb.
The countdown follow-up uses the shared monotonic clock and fixed-glass presentation
in a compact compositor-placed window, without inventing monitor geometry. Focused
Escape/close and normal Quit cancel before consent; cancellation retains the parent
take, paused clock and restore policy. At expiry, the host keeps the countdown
viewport alive with a hidden callback until winit acknowledges the NULL-buffer
unmap. Omitting it earlier drops queued hide commands and can capture its last frame.
It is removed after portal completion, never restored with the workspace. The
two-second unmap timeout starts after the delay. Zero countdown retains its path.
Private-Sway idle and recording fixtures check nonzero delay, cancellation/retry,
exact still pixels and pending/countdown Quit in dark/light. The compact countdown
can appear in an ongoing display take, as Wayland does not exclude these windows.
AppKit/macOS, Windows and X11 countdown paths are unchanged; physical GNOME/KDE,
accessibility, Escape delivery and mixed-DPI acceptance remain open. No parity gate closes.
The shared shortcut dispatcher now retains distinct busy actions in arrival order,
coalescing duplicates to at most seven entries. An ignored recording chord cannot
swallow a later New Capture restore/error route. Idle and selector routes keep their
single-action coalescing; suppression, registration and scope changes clear the queue.
Each consumed action wakes the host again when more remain, since OS wakes may coalesce.
The X11 full display-child smoke passes in dark/light, including the previously lost
New Capture busy-take dialog, region/window pixels, selector recapture, countdown
Escape, clipboard, unchanged take and decoded video. Its injected region drags now
explicitly focus the selector and wait for the painted border before release, as the
capture harness does; short-gesture latency and physical input acceptance remain open.
The 24-case private-bus and 14-case Wayland shortcut-host regressions also pass.
Shared/native gates pass; physical parity gates remain open.

The real-window dark/light Sway smoke uses compositor rectangles and pointer input,
checks countdown and workspace exclusion, exact paused elapsed time, independently
probed/decoded MP4 output, closing countdown, protocol consent cancellation,
backend termination and retained playable recovery bytes after clean normal exit.
Its consent remains non-interactive fixture policy using the disclosed SHM backport;
physical GNOME/KDE permission UX, cursor/audio and mixed-DPI acceptance stay open.

| Platform | Recording-controls follow-up implementation / verification |
| --- | --- |
| AppKit/macOS | Existing recorder and HUD unchanged; portal path Linux-gated; physical execution unverified in this orb |
| Windows | Existing direct recorder retained; optional placement/session plumbing shared; physical execution unverified in this orb |
| X11 | Direct target/monitor positioning and global Escape retained; local workspace/native tests cover existing lifecycle; hardware acceptance remains open |
| Wayland | History/countdown/HUD/MP4 connected and exercised on disposable dark/light Sway, including cancellation and transport-loss recovery; physical parity remains open |

The window-recording follow-up adds **Record window…** to Wayland History and
routes Window recording shortcuts through the same countdown/session/HUD. It
requests only ScreenCast window sources (bit 2), requires portal v3+ and an
explicit matching `source_type`, and never crops or substitutes a display grant.
`portal_window` stores no guessed window ID or geometry. Pause/resume and restart
ask afresh; the chooser can select a different window for each segment.
Denied/cancelled, wrong/missing source, legacy and unsupported-backend requests
retain the existing cleanup/recovery semantics without fallback or publication.
The HUD distinguishes selected-window capture from display capture's included
controls. Region capture remains unavailable on Wayland; window screenshots are
connected in the follow-up below.

| Platform | Window-recording follow-up implementation / verification |
| --- | --- |
| AppKit/macOS | Existing native-window recorder unchanged; portal targets explicitly rejected; physical execution unverified in this orb |
| Windows | Existing native-window recorder unchanged; portal targets explicitly rejected; physical execution unverified in this orb |
| X11 | Existing direct-window recorder retained; shared model/session tests cover the new target without changing direct acquisition; physical acceptance open |
| Wayland | Portal-window route implemented; scripted grants cover protocol admission/cleanup, while dark/light Sway checks the actual wlr unsupported-window error and normal/minimum UI without display fallback; stock private GNOME source/MP4 output verified below, resident native GNOME/KDE capture and physical acceptance open |

The window-screenshot follow-up reuses that authoritative window-only grant and
CPU-frame lifecycle. The host carries the requested mode and cursor setting
through its existing unmap/countdown gate. One frame has a five-second deadline
after bounded consent; the worker stops/joins and releases the remote/session
before the current generation and desktop session may commit it to window-mode
History. Cancelled/stale work, loss, unsupported windows/cursor modes and ambiguous
grants publish no image. No monitor crop, unrestricted PipeWire remote or geometry
is introduced. Screenshots beside a recording retain its parent ownership.

| Platform | Window-screenshot follow-up implementation / verification |
| --- | --- |
| AppKit/macOS | Existing direct-window screenshots unchanged; new acquisition is Linux-gated; no macOS runtime verification in this orb |
| Windows | Existing direct-window screenshots unchanged; new acquisition is Linux-gated; no Windows runtime verification in this orb |
| X11 | Existing direct-window screenshots retained; shared History/generation tests cover both display/window modes; physical acceptance remains open |
| Wayland | Window-only one-frame route implemented; 15 protocol cases cover admission, cancellation, cursor requirements and cleanup. Dark/light Sway verifies the real display-only wlr unsupported-window error, no publication, workspace restoration and subsequent display capture. Stock private GNOME one-frame source pixels verified below; resident native screenshot/History and physical acceptance open |

The per-buffer crop follow-up requests SPA `VideoCrop` alongside transform
metadata. It reads valid rectangles in raw buffer pixels, rejects negative,
overflowing or out-of-frame bounds, crops before orientation, and publishes the
resulting dimensions. Missing or zero-extent metadata retains the full frame;
full-extent metadata avoids another pixel copy. Portal grant selection, session
policy and the no-display-fallback rule are unchanged. No window geometry is
guessed and no black-pixel scan is used.

Authentic stock GNOME 43 metadata reports a 320×200 window rectangle inside its
1280×900 BGRx canvas, versus the full extent for a display. The unchanged public
GNOME harness on matched baseline/candidate builds reproduces padded window
video PNG, one-frame screenshot, fresh repeat and MP4, then verifies 320×200
output for all four with the correction. Each saved PNG matches 64,000 known
pixels; source video and decoded MP4 contain both changing phases. The explicit
display control still includes the desktop/decoy at 1280×900. Cancellation and
window loss publish nothing and release sessions/nodes. Sway display controls
retain all eight transforms, 168 frames, 640,000 exact pixels, seven MP4/GIF
sessions and stream-loss recovery.

Both full GNOME runs still exit 1: pending `Request.Close` crashes the stock
GNOME portal 43.1 with SIGSEGV. Post-crash acquisition also differed between the
matched runs; neither publishes or falls back, and causal attribution/recovery
reliability is unestablished. No native host/session override was used: the
private environment lacks real login1/ScreenShield, so resident native
screenshot/History acceptance remains open. The recording probe's History is
not native screenshot History. Resize, physical rotation/mixed-DPI, GPU/DMA-BUF,
screen-reader and physical GNOME/KDE acceptance remain open.

| Platform | Per-buffer crop implementation / verification |
| --- | --- |
| AppKit/macOS | Existing direct capture/recorder unchanged; portal decoder Linux-gated; runtime/physical acceptance unverified |
| Windows | Existing direct capture/recorder unchanged; portal decoder Linux-gated; runtime/physical acceptance unverified |
| X11 | Direct acquisition unchanged; root/native Linux tests and Clippy pass; no new graphical X11 execution for this slice |
| Wayland | Real stock software/headless GNOME window-source pixel/dimension contracts and private-Sway display/recording controls pass; full GNOME backend matrix and resident native/physical acceptance remain open |

The resident-lifecycle follow-up keeps Wayland History unmapped on quiet startup
when a tray exists. Preferences, Feedback and media bootstrap independently;
empty/GIO relaunch reaches Preferences without flashing History. Missing/lost tray
hosts expose History and restore normal close-to-quit. Development login
registration is explicit and OS-authoritative on Wayland as on X11. The private
renderer consumes hidden-root UI requests without presenting a buffer; ordinary
worker wakes remain logic-only. Root and child rendering share pending texture
deltas so an unmapped root's allocation precedes immediate-child partial updates.

| Platform | Resident follow-up implementation / verification |
| --- | --- |
| AppKit/macOS | AppKit unchanged; wgpu shares texture/bootstrap changes; macOS runtime/physical acceptance unverified here |
| Windows | Shared child-bootstrap and texture-queue changes; runtime/physical acceptance unverified here |
| X11 | Shared bootstrap path exercised by private capture, History, resident and login regressions |
| Wayland | Disposable headless Sway with real SNI tray verifies quiet/interactive/media launch, child-only UI, relaunch, explicit private login registration, tray loss/absence and normal Quit; physical compositor, sign-in, focus/notice placement and resources remain open |

Both screenshot-editor hosts now expose only shipping's Tiny, Smaller, Balanced,
High and Highest compression presets (55/70/85/92/98), with no numeric quality
field. Save stays enabled during Copy; repeated clicks request one Save after
Copy succeeds or fails, using the current validated export inputs. Copy stays
blocked during Save, and only an active Save shows “Saving…”. wgpu regressions
cover input validation, coalescing, stale completions, exact saved pixels and
normal-quit draining. AppKit's deferred-worker XCTest regressions passed in macOS
CI. The private-X11 preset suite checks both appearances, open menus,
minimum size, comparison controls, Tiny palettes and exact Highest pixels.
Physical macOS/Windows, Wayland, accessibility and mixed-DPI acceptance stay open.

Both screenshot-editor hosts size expanded export settings to their visible rows
instead of reserving a fixed blank area. Copy/Save stay pinned; custom dimensions,
Maximum file size and a hidden comparison wrap without clipping and update the
canvas height. At 1x, a single-row wgpu bar shrinks from 208 to 152 px; AppKit's
single-row bar shrinks from 208 to 158 pt. Host regressions cover compact/wrapped
layouts, both appearances and minimum size. Private-X11 checks exercise the
wrapped comparison action, units menus, custom exports and exact saved pixels.
macOS CI executed 541 AppKit tests with five expected skips and zero failures,
including the corrected layout expectations. Physical macOS/Windows, Wayland,
accessibility and mixed-DPI acceptance remain open.

wgpu screenshot-editor close now bounds the visible wait to shipping's 400 ms.
The root retains hidden editors until accepted Copy/Save, buffered inspector/text
edits and the final best-effort draft write finish; pruning joins only a finished
worker. Same-artifact reopen requests coalesce and wait for retirement, avoiding
a new session racing a late draft write. A failed inline finish restores its
window and typed buffer for retry. Normal Quit still drains hidden editor queues;
it takes over an unfinished Close and restores its session on draft failure,
without repeating an already completed Save. Quit has no 400 ms timeout: a blocked
worker retains session memory and can delay same-artifact reopen or Quit. Regression
tests cover the exact deadline, repeated close, blocked Copy, queued Save, delayed
History notification, exact saved pixels and final draft retention.
Windows and Wayland use this same wgpu path; physical-host acceptance is open.
AppKit now also hides a busy screenshot window after 400 ms while its controller
retains accepted Copy/Save and inspector/text callbacks. Its final best-effort
autosave, session free and subsequent open are ordered on the existing worker
queue. Normal Quit uses `.terminateLater`, drains main-thread callbacks first,
then runs the existing failure-aware worker barrier off-main. Quit requests enter
through the main run loop, not a GCD queue callout that would starve callbacks in
AppKit's nested termination loop. A failed final draft
restores the hidden editor; retry does not repeat completed output. Permission
restart/style rebuild keep their synchronous contract and refuse pending UI work.
XCTest covers deferred success/failure, reopen ordering, typed-buffer recovery
and exact real-worker saved pixels/draft retention. macOS CI executed 540 tests
with five expected skips and zero failures; normal Quit/restart and both native
media-opening smokes passed. Light/dark reopen and failed-text recovery renders
were inspected. Recovered editors restore mini-preview “In editor” presence.
These lifecycle slices do not establish physical-platform parity or choose the renderer.

The shared native screenshot renderer now consumes its freshly allocated canvas
instead of cloning it before painting, avoiding one 31.6 MiB allocation/copy at
3840×2160. Borrowed/shared sources remain immutable; blend, shadow and crop pixels
are unchanged. Linux-orb release component trials (three runs, each one discarded
warmup plus five alternating-order three-render trials) measured median costs:

| 4K canvas fixture | Borrowed → owned, ms/render | Reduction |
| --- | --- | --- |
| Empty | 33.2 → 12.1 | 21.0 ms / 63.5% |
| Three vector layers | 25.3 → 12.6 | 12.7 ms / 50.1% |
| Full-size mixed-alpha bitmap | 283.0 → 273.2 | 9.8 ms / 3.4% |

These medians pool the 15 trial means per path. Bitmap trial ranges overlap;
bitmap painting still dominates. Costs include fresh canvas allocation/fill and
painting, not decoding, UI, encoding or presentation. They are not whole-app,
physical-footprint or hardware-platform acceptance results. Reproduce with the
focused benchmark in `apps/native/README.md`; physical macOS/Windows and Wayland
execution and the broader performance gates remain open.

The subsequent bitmap slice initializes the empty annotation plane from an exact
full-canvas first image, avoiding its second 31.6 MiB pixmap allocation and raster
draw at 4K. It applies only to normal blending, zero rotation/translation, 1:1
dimensions, full layer opacity and no first-image shadow. Other cases retain the
raster path; source alpha, later layers, shadows and cropping remain byte-exact.
Three alternating old/new release-binary rounds with the same benchmark measured
the owned path (15 trial means per version):

| 4K canvas fixture | Before → seeded plane, ms/render | Difference |
| --- | --- | --- |
| Empty | 12.2 → 13.7 | 1.5 ms slower / 12.3% |
| Three vector layers | 16.1 → 15.1 | 1.0 ms faster / 6.5% |
| Full-size mixed-alpha bitmap | 277.3 → 219.7 | 57.6 ms faster / 20.8% |

Empty/vector ranges overlap; the empty median regression is disclosed, not
treated as a verified mechanism. Bitmap ranges were 269.6–302.3 ms before and
212.2–232.2 ms after. These are still Linux-orb component costs, not whole-app,
physical-footprint, energy or hardware-platform acceptance results.

The shared compositor now caches tiny-skia's exact byte-channel demultiplication
in a process-wide 64 KiB table instead of repeating its f64 divisions per pixel.
The table is built with the dependency's own method; the subsequent
`image::Pixel::blend` operation remains unchanged. Exhaustive tests cover every
valid premultiplied channel/alpha pair and every foreground/background alpha
pair, with asymmetric colors and byte-exact legacy-render comparisons. Existing
blend, shadow, text and crop regressions retain their pixel expectations.
Separate paired release trials (three alternating old/new binary rounds, 15
trial means per version) measured the owned 4K path:

| 4K canvas fixture | Before → cached demultiply, ms/render | Difference |
| --- | --- | --- |
| Empty | 14.0 → 14.8 | 0.8 ms slower / 5.7% |
| Three vector layers | 16.2 → 15.9 | 0.4 ms faster / 2.3% |
| Full-size mixed-alpha bitmap | 253.9 → 165.1 | 88.8 ms faster / 35.0% |

Empty/vector ranges overlap; the empty median slowdown is disclosed without a
demonstrated cause. Bitmap ranges were 245.3–289.3 ms before and 160.8–189.3 ms
after. Three fresh processes measured one-time table initialization at
0.112–0.133 ms; it occurs on the first layered render, not a layer-free canvas.
These remain Linux-orb component timings, excluding decoding, UI, encoding and
presentation. They are not whole-app or physical-platform acceptance results;
macOS/Windows, Wayland and the broader performance gates remain open.

Shared editor Lock and Rename commands now retain their already validated
canvas frame instead of repainting it; image renaming also retains its row
thumbnail. Command validation, history, live-edit folding, drafts and encoded
output stay on their existing paths. Only these two commands skip rendering;
visual edits and Undo/Redo still render normally. A regression first failed on
the old repainting implementation, then checked frame/thumbnail allocation
identity, actual names/lock state, undo/redo, errors, saved-draft restoration,
encoded pixels and repainting after visibility changes.
Three paired release-binary rounds on the Linux orb (15 three-command trial
means per version, after one warmup per run) measured a 4K mixed-alpha capture
on the default solid background, including thumbnail refresh and snapshot JSON:

| Shared native command | Before → frame reuse, ms/command | Difference |
| --- | --- | --- |
| Lock | 183.648 → 0.016 | 183.632 ms faster / 99.991% |
| Rename | 417.267 → 0.025 | 417.242 ms faster / 99.994% |
| Opacity (repaint control) | 212.623 → 209.766 | 2.857 ms faster / 1.3% |

Lock ranges were 172.0–218.3 versus 0.012–0.028 ms; Rename ranges were
403.0–452.7 versus 0.021–0.033 ms. Opacity ranges overlap (200.2–226.2 versus
193.2–263.2 ms), so no opacity improvement is established. These are shared
command-component timings, excluding setup, request parsing/queueing, draft
I/O, encoding, host pixel transfer and presentation. Both native hosts use this
worker; physical macOS/Windows, Wayland, accessibility and mixed-DPI acceptance
and the broader whole-app performance gates remain open.

The normal compositor now caches composition over the first source pixel for
renders larger than 65,536 pixels. Native canvas fills and thumbnail backgrounds
usually repeat that pixel. The 256 KiB table is local to one render, is released
afterward and evaluates the existing demultiply and `image::Pixel::blend`
operations in their original order. Other source pixels keep the normal path;
transparent foreground pixels preserve hidden RGB, opaque foreground pixels
replace the source, and non-normal blend modes do not use this table. Smaller
renders allocate no backdrop table. Exhaustive valid channel/alpha regressions
use the dependency methods independently; overlay comparisons cover both sides
of the size threshold, mixed backgrounds and all foreground alpha bytes.
The initial 4K phase profile measured about 25 ms in bitmap premultiplication
and 142 ms in normal composition, identifying composition as the next target.
Three alternating old/new release-binary rounds on the same Linux orb, each with
one discarded warmup and five three-render trial means, measured:

| 4K canvas fixture | Before → backdrop cache, ms/render | Difference |
| --- | --- | --- |
| Empty | 18.603 → 18.002 | 0.602 ms faster / 3.2% |
| Three vector layers | 19.620 → 17.068 | 2.552 ms faster / 13.0% |
| Full-size mixed-alpha bitmap | 175.251 → 56.882 | 118.369 ms faster / 67.5% |

These medians pool 15 trial means per version. Empty/vector ranges overlap, so
no improvement is established for them; empty renders do not use the new table.
Bitmap ranges do not overlap: 173.902–190.111 versus 52.443–72.272 ms.
An additional alternating-order phase control with almost no matching source
pixels measured 145.622 → 147.491 ms, a 1.869 ms / 1.3% slowdown, with overlapping
ranges (143.933–147.174 versus 145.066–152.029 ms). Table construction alone
measured 0.528 ms. This control excludes image preparation; full-render trials
include canvas allocation/fill, table construction and painting. Neither includes
decoding, UI, encoding, presentation, process footprint or energy. Both native
hosts use this shared compositor; physical macOS/Windows, Wayland and whole-app
performance acceptance remain open. This does not change the renderer choice or
the shipping Tauri application.

For a document containing only one fully opaque, full-canvas identity image,
the compositor now copies its exact pixels into the owned output without
allocating or painting a second raster plane. It avoids a 31.6 MiB allocation
at 3840×2160 and skips backdrop-table setup. The existing identity guards still
exclude scaling, translation, rotation, reduced opacity, shadows and non-normal
blends; any additional layer or non-opaque image pixel keeps the raster path.
Cropping and validation keep their existing order. Regressions check exact
legacy pixels, shared source/asset immutability, later layers and a final image
pixel with alpha 254 or 0, so checking only the first pixel would fail.
The copy is bounded to declared dimensions; a regression first caught the
whole-buffer copy panicking on valid oversized `ImageBuffer` storage, then
verified the declared pixels and unchanged trailing source bytes.
Three alternating old/new release-binary rounds on the Linux orb, pooling 15
three-render trial means per version, measured the owned 4K path:

| 4K canvas fixture | Before → opaque image copy, ms/render | Difference |
| --- | --- | --- |
| Empty | 18.795 → 20.661 | 1.866 ms slower / 9.9% |
| Three vector layers | 16.686 → 18.340 | 1.654 ms slower / 9.9% |
| Mixed-alpha bitmap | 54.245 → 54.412 | 0.167 ms slower / 0.3% |
| Fully opaque bitmap | 28.325 → 16.207 | 12.118 ms faster / 42.8% |

The opaque ranges do not overlap (26.905–33.811 versus 15.479–17.568 ms).
All controls' ranges overlap; their median slowdowns are disclosed, without a
demonstrated cause. A separate worst-case phase with alpha 254 only at the final
pixel measured 5.695 ms for the additional eligibility scan (5.593–5.915 ms);
that scan is followed by the unchanged raster path. This is the cost paid by a
nearly opaque image that is ineligible. Full-render trials include allocation,
fill and the scan, but exclude decoding, UI, encoding, presentation, physical
footprint and energy. Shared implementation covers AppKit/macOS and
wgpu/Windows/X11/gated Wayland; physical-platform and whole-app acceptance remain
open. Neither renderer choice nor the shipping Tauri application changes.

Both Preferences hosts keep save status on one line, with shipping's 360px error
cap (42vw for other statuses) further constrained to clear the title/subtitle,
History and the existing native Retry action. AppKit rebalances on resize;
wgpu retains the full message in its label metadata and AppKit in accessibility.
Host tests cover both themes and minimum/sidebar-breakpoint widths. Physical
Windows/macOS, Wayland, screen-reader and mixed-DPI acceptance remain open.

wgpu invalidates the Preferences focus sample on every native focus event. A
transfer to History can no longer briefly re-suspend global shortcuts before
the next Preferences pass. The X11 lifecycle test follows named, settled recorder
rectangles, sends each chord once, and checks all seven persistence paths plus
edited Region and New Capture launches after restart and blur. Windows shares
the fix; physical Windows/Wayland input remains unverified. AppKit is unchanged;
no physical-platform, accessibility or mixed-DPI gate closes from these checks.

Both screenshot-editor hosts keep selected move/resize/rotation and curve grips
live under the Rectangle/Ellipse/Triangle/Diamond/Star/Line/Arrow tools. Only the
active tool's own selected shape body starts a move; empty canvas still draws,
and a handle gesture cannot also create a shape. Text and Pen keep their style
Properties without this transform chrome. Geometry and shape-body hit testing
come from shared Rust. Private-X11 light/dark tests exercise active-tool edits,
undo, pixels and draft reopening; AppKit has XCTest coverage. Physical macOS,
Windows and Wayland acceptance remain open; these additions do not choose the
renderer or replace the shipping Tauri app.

Both hosts pin the Properties title outside the fields' scroll viewport, following
shipping's sticky heading without covering controls. AppKit retains its existing
title dimensions and field layout; wgpu keeps the shipping 48px title. Real-input
X11 checks compare fixed title pixels against moving fields for image, shape,
Text and Crop at the minimum size, in both appearances. AppKit XCTest checks the
same separation, resizing and reachable fields. Physical-platform gates stay open.

Curve and Straighten Properties now remain available for locked or hidden lines
and arrows on both hosts, matching shipping. Shared Rust permits these two
property edits without permitting locked canvas-dot dragging, insertion or
removal. Core tests cover exact geometry, undo and draft retention; host tests
check usable fields without canvas dots, and the X11 canvas suite exercises the
locked-line commands. Physical macOS/Windows/Wayland acceptance remains open.
Both hosts now keep Curve Properties enabled and focused during worker edits.
Slider drags preview the edited pixels while held, sharing one undo key per pointer
gesture and coalescing only adjacent pending values from that gesture. A second
drag owns another key. Discrete keyboard steps and Straighten actions retain
separate ordered keys, including keys received together in one wgpu frame and
changes that return to the original value. Clamped no-ops and unchanged releases
do not enqueue an edit. Staged values survive older receipts, including an idle
worker during tracking; failures discard queued edits and restore the last accepted
value. Canvas-dot gestures still preview handles and commit on release.
wgpu light/dark Line/Arrow and locked/unlocked tests and AppKit scripted-cell
tracking with deferred-worker XCTest cover pointer grouping and consecutive input.
The AppKit fixture invokes the real slider's gesture wrapper without relying on
synthetic window-server drag delivery; physical pointer tracking remains unverified.
Native viewport unit tests own a real process capture gate and countdown through a
dev-dependency-only `test-support` fixture, without registering Escape or watching
the desktop session. Production registration/session failure handling is unchanged.
Private-X11 light/dark normal/minimum tests independently check held-drag draft geometry and
rendered pixels, whole-gesture undo/redo, two separate drags, Home plus three Right
keys without refocusing, and exact undo of each key. Platform accessibility/IME
acceptance stays open.

| Platform | Live Curve slider implementation / verification |
| --- | --- |
| AppKit/macOS | Continuous native slider and per-tracking undo key; XCTest coverage added; physical verification unavailable in this Linux orb |
| Windows | Shared wgpu path and egui input tests; native Windows CI/physical acceptance remain separate |
| X11 | Real pointer, keyboard, draft, pixel and undo checks at normal/minimum sizes in both appearances; physical acceptance open |
| Wayland | Shared wgpu path and egui input tests; compositor/physical slider acceptance unverified |

Both hosts release inline text's keyboard focus when Escape finishes, so the
first document Undo is not owned by a hidden text editor. Click-away preserves
the newly focused control; a failed finish retains the buffer and restores text
focus for retry. Host tests cover this handoff and failure recovery. X11 Undo
checks wait for the exact pre-edit layer, including its geometry, rather than
accepting an unchanged layer count. Physical-platform and IME gates stay open.

| Area | Implemented in this tree | Work still open |
| --- | --- | --- |
| Shared core | Settings/migrations, history/artifact lifecycle, capture coordination, recording engines/runtime, screenshot draft storage and document geometry/undo | Remaining editor actions and host bindings; installed-data migration/rollback |
| Capture and History | Region/window/display screenshots, countdown/cancel, seven configurable launch shortcuts, copy/save, shipping History header/card grid/empty and error states, counted media filters, History Restore to a floating preview with per-card errors, the capture menu's Capturing/Starting/Switching states and inline start/switch errors, two-step delete and delete all, missing-recording cards, original-recording export/reveal | Full input/coordinate/permission acceptance; large histories and editor reopen/restore |
| Recording workflow | Pause/resume/restart/mute/stop/discard, Hide/Show, passive region guide, screenshots during recording, ready/saved notices and HUD microphone meter; both hosts provide frame scrubbing, retained full-source thumbnail timelines, graphical/numeric trim, graphical/numeric crop, display-only Fit/100%, preset/custom output size, track volume/mute/mono, selectable GIF cadence, quality-mapped palettes and maximum width, Play/Pause with accepted-mix sound on by default (like the shipping `<video>`) and an AppKit speaker mute, opt-in Loop preview pill, and MP4/GIF save-new-copy | Device-change parity and physical recording/audio acceptance |
| Supporting UI | First-run setup, appearance/preferences, resident tray/menu bar, live-profile single-instance forwarding/relaunch, opt-in development Open With packages and login items, retained preview stacks with collapsed drag and sway and a staggered hover fan, 3D pile tilt, Gaussian depth/hover/streak blurs and box shadows, editor presence, hover blur, stale-pointer suppression, glass tooltips, and shipping exit, flight and micro-motion, explicit optional feedback, permission recovery on a denied capture, OS reduced-motion change notifications (wgpu on Windows/Linux) | Remaining Preferences parity, remaining preview effects (backdrop blur), physical setup/login, permission revocation and installed Open With acceptance, crash reporting |
| Editors | Shared draft storage, geometry/undo, image/annotation rendering, hit-testing and encoding; both hosts connect layers, canvas selection/move/rotation/resize, move/resize snapping, curve and endpoint grips, Fit/100%/zoom steps/wheel and magnify zoom/pan/Recenter, canvas fill/transparency/trim, import, image transforms, annotation styles, Rectangle/Ellipse/Triangle/Diamond/Star/Line/Arrow/Pen/Wand/Erase/Restore with live brush pixels, Text with bundled fonts (all four families offered on every draft, pinned on first use; missing glyphs fall back to other bundled faces, then installed fonts) and shared new-text drop shadow, the shipping Erase/Restore brush ring, Trim edges hover preview, Wand loupe, the shipping header/rail and export bar (copy, overwrite Save, save-new-copy) | Remaining text parity (shipping's OS font stacks versus bundled faces, IME), Tauri inspector design parity; remaining recording-editor parity |
| Release readiness | Native build/test/fixture jobs on macOS, Windows and Linux; real-media private-X11 exercises; unsigned development package staging | Physical acceptance, accessibility/IME, Wayland live capture, release packaging/signing/updater, performance/energy and rollback gates |

Development package staging now supplies macOS Editor/Alternate document types,
Windows HKCU alternate ProgID/Application registration and Linux `%F` desktop
metadata for PNG/JPEG/WebP/GIF/MP4/WebM. It never registers automatically or changes
shipping identity/default handlers. Windows/Linux commands use `--live -- FILE...`
so paths cannot become options. The AppKit bundle defaults to live and collects
cold Apple events before instance election, including forced-secondary launches;
it resolves resources inside the package rather than a SwiftPM build path.
Python tests compare shipping formats, selective removal and actual GIO argument
expansion; native CI exercises AppKit LaunchServices and staged Windows command
delivery. Private X11 exercises the same positional forwarding path. Windows
Explorer, physical Finder/Linux file-manager acceptance, accessibility, Wayland
live capture, signing/notarization, redistributable dependency bundling and update
installation remain open. No parity gate closes from this development package.

The wgpu host now renders UI text in the token font stack instead of egui's bundled
faces: Segoe UI Variable Text / Segoe UI on Windows, and on Linux the first
fontconfig match for Inter, Roboto, Helvetica Neue, Arial, then `sans-serif` (as
WebKitGTK resolves it). A named `semibold` family backs `--weight-semibold`; egui's
faces remain glyph fallbacks. Under these wider faces the screenshot editor's header
Canvas toolbar compacts before its zoom controls at the 760px minimum.

Both native History windows now match shipping `CaptureHistory` (header, counted
filters, `.history-error`, interrupted recordings, grid). The native capture row is
gone: captures start from the tray, shortcuts and the New Capture menu (which owns
display switching), Preferences opens from the tray and app reactivation, and the
filter counts replace the "N of M captures" line. History reloads after every change
it makes, as shipping does on `capture-history-changed`, so Refresh is gone too;
AppKit relists displays on screen-parameter changes, and both hosts list them again
for a capture when the list is empty or lacks the display under the pointer (see
the Screenshot Display slice below). Permission recovery moved to the denied capture,
where shipping shows its dialog: AppKit keeps Restart & Retry and opens the
permission cards only when that prompt is unavailable; wgpu opens its recovery
dialog. X11 smokes drive captures through the shortcuts and open recovery with
`--live --permission-dialog ready`. The AppKit side is XCTest-only.

Both hosts now follow the shipping window model. **Capture History** (1020 × 720,
minimum 640 × 440), **Captures Preferences** (880 × 660, minimum 560 × 440) and the
first-run setup window (**Captures**, 620 × 560, minimum 480 × 440) are separate,
resizable top-level windows that can be open side by side; the old single fixed
workbench window and the wgpu "Capture History | Preferences" tab strip are gone.
Opening a window that is already open shows, restores and focuses it; closing one
leaves the others. Tray/menu-bar items, capture-menu setting links, Preferences'
**Capture History** button and empty relaunches route to the matching window;
reopen follows shipping's priority (setup, then an open editor, then History, then
Preferences, else open Preferences). A visible launch follows shipping's
`interactive_launch_action` (`captures_app::app_windows::interactive_launch`): setup
while it is unfinished, the launch notice on a quiet (login) launch, no window
besides the editors when opening files, and otherwise Preferences alone; wgpu's
`--open-history` opens History instead for the automated exercises, and a failed
file open shows History with the error. Setup completion hides the setup window, as shipping does;
wgpu keeps History open instead when no tray host exists, so Captures stays
reachable, and without a tray closing the last open window quits. Captures hide
Preferences along with History. Titles, sizes and breakpoints live in
`captures_app::app_windows` (AppKit mirrors them in `AppWindows.swift`). The editor
windows use the shipping titles **Captures Screenshot Editor** and **Captures
Editor**; the wgpu editors add a " — Working…" suffix while a job runs, and the
AppKit screenshot editor a " — Unsaved" suffix, because the automated exercises
wait on them. Layouts reflow down to each minimum: at shipping's 720px breakpoint
History stacks Delete all under its heading and uses one card column, Preferences
hides its section nav, stacks inline rows and uses two-column grids, and the
560px-tall setup window drops its lede (`max-height: 600px`). wgpu keeps setup and
History in the one root window (setup is retitled and resized into History when it
completes; the two never coexist) and opens Preferences as a child window. Private
X11 exercises cover the wgpu windows, the Preferences-only visible launch and reopen
focusing an open editor; the AppKit windows, launch, reflow and focus are verified
only by XCTest.

Preferences now offer the shipping Default microphone select (Off plus enumerated
inputs; wgpu enumerates when the menu first opens, AppKit off the main thread),
the AppKit GIF export card (frames per second, maximum width, palette colors)
and AppKit scroll-spy highlighting of the section in view. The wgpu shortcut
recorder shows `<kbd>`-style key chips and the "Press shortcut…" prompt.

Both Preferences hosts now follow the shipping layout and controls, with copy,
option labels, themes, mini-preview corners, shortcut rows and find matching from
`captures-app::preferences` (AppKit through `captures_preferences_v1`): the
sidebar brand mark with hover/active entries, the header rule and save-status
pill, shadowed cards with row rules, whole-row 32×19 switches, the
System/Light/Dark segmented control, accent chips (accent swatch with a signal
wedge and a check), the custom colors editor, the mini preview corner picker,
field-styled selects with shipping labels (PNG, Off, 1 second, 1080p…), the
Recording and GIF select grids, `<kbd>` recorder chips on both hosts, and find
washes with a ringed current match. Rows that cannot work in a native build say
why: Check Now stays disabled (signed updates are not connected), the system
screenshot-shortcut row shows the shipping takeover copy (live hosts unbind the
overlapping system keys) and opens keyboard settings in live mode, and fixtures
show the login item as
unavailable. Rendering was checked on X11 only; AppKit is covered by XCTest, and
Windows, Wayland and screen-reader acceptance remain open.

The wgpu custom-color fields now display uppercase hex values and expose the
shipping names for each color well and hex input without replacing their native
accessibility roles. Escape discards the draft even after egui releases focus;
Enter and blur still commit valid colors, invalid input restores the saved value,
and stored settings remain lowercase. A UI/accessibility-tree regression covers
these contracts. A real private-X11 check reproduces the old Escape save;
light/dark checks verify cancellation, shorthand expansion, invalid input, reset
and the normal/minimum presentation. AppKit's existing uppercase controls and labels are
unchanged; Windows and Wayland use the shared wgpu path but this follow-up has no
runtime or physical screen-reader acceptance on those hosts.

The wgpu Preferences Find keyboard follow-up consumes each accepted key with its
own modifiers. Enter/Shift+Enter retain search-field focus for repeated navigation
and continued typing; Enter on a focused Find button remains that button's action.
F3/Shift+F3 and Ctrl+G/Ctrl+Shift+G wrap in the shipping direction. Ctrl/Alt+F3,
Ctrl+Alt+G and extra modifiers on Ctrl+F do not become Find commands. Private-X11
real-key checks cover four distinct matches, no results, clear/reopen, unchanged
settings and normal Quit in both appearances at 880×660 and 560×440. The fixture
waits for the current row's bounds to enter the scroll viewport before capturing
the result; an earlier capture during smooth scrolling clipped the minimum-size
match. AppKit's existing Cmd+G menu and find-field Return routing are unchanged;
macOS, Windows, Wayland, physical keyboard and screen-reader execution remain
unverified for this follow-up. No end-to-end acceptance gate closes.

The Find continuity follow-up retains the query and selected match across close
and reopen in both native hosts. Cmd/Ctrl+F selects the whole query even when Find
is already open; reopening reveals the current row again. This state is local to
Preferences, not persisted in settings. AppKit restyling also retains the current
search and match. The wgpu host leaves Escape to a focused custom-color field,
including the frame in which egui releases focus, so cancelling the draft neither
saves it nor closes Find. The next Escape can close Find normally.

Two extended egui regressions fail on the unchanged code (a cancelled draft saves
`#aabbcc`, and reopening loses the search) and pass after the change. Real private
X11 light/dark input checks cover both color fields, Enter/blur and invalid-input
controls, retained matches and replacement typing at normal/minimum sizes. Private
Sway 1.9 checks with DISPLAY unset also cover reopened queries, selected matches,
replacement typing and unchanged source/settings/History bytes in both appearances
and sizes. The fixture waits for the complete query, not a matching count shared
by an intermediate prefix, before sending navigation keys. The existing X11 CI
fixture also checks retained query/index and replacement typing rather than the
old clear-on-close behavior. AppKit's field-editor/key-view regression passed in
a hosted suite of 618 tests, seven skipped and zero failures. The overall macOS
job exhausted its 30-minute limit during post-test cleanup, leaving development
packaging unverified; the job now allows 45 minutes without removing checks.
Windows native workbench checks passed. Full hosted workflow completion and
physical input, IME and screen-reader gates remain open; no public download,
updater pin or release channel changes.

The coordinated Preferences/Feedback follow-up tracks shipping PR #926. General
is first and contains **Start Captures on login**, with the shipping background
sign-in description and a separate native development-profile identity. Existing
macOS/Windows/X11 registration remains opt-in and OS-authoritative; Wayland hidden
startup is connected by the resident follow-up above. Native Updates keeps the
actual crate version and **Native development** on the left, a fixed 160-point
disabled action and **Updates
unavailable** beneath it on the right, including compact windows. It does not
simulate checks, results or last-checked times. Feedback shows Included
automatically immediately below its header, before Category/Message/Contact.
Capture shortcuts work with Preferences focused unless a recorder is active;
synchronous start/end callbacks release/restore grabs for all seven rows, including
New Capture. Host tests cover recorder transitions and update/feedback geometry;
private-X11 smokes cover held-key completion and focused capture/recording launch,
explicit login entries and hidden relaunch, and offline Feedback in light/dark.
macOS relies on CI controller/layout tests; physical macOS/Windows input/sign-in,
live Wayland hosts, mixed DPI and accessibility remain open. No parity gate closes.

Accessibility and keyboard parity for setup, overlays and the main windows:
wgpu now names the direct overlays like AppKit (AccessKit groups "Capture region
selector" and "Capture window selector"; the window group's value is the hovered
target, with a polite live "Target: …" description, and a capturable region reads
"Selected region W × H logical pixels"). Its setup and recovery cards follow the
shipping `Onboarding.tsx` aria attributes: the header is named by its title, the
cards are a polite live region, each card is an article named by its heading, and
errors are alerts. Statuses read "Granted", because shipping hides the check mark;
AppKit matches that and exposes each card as a named group. AppKit windows no longer
rely on the geometric default key-view loop. Setup, Preferences, History, the
recording editor and the screenshot editor (whole window, with the export footer in
shipping order) install explicit loops that follow the shipping DOM order, and each
sets a first responder: the first usable setup control, the first Preferences
section, the History grid, recording Play, and the active screenshot canvas.
Preview cards reveal their controls on keyboard focus like shipping `:focus-within`.
The AppKit panel stays nonactivating: it takes keyboard focus (Ctrl-F6, Cmd-`) only
while Captures is already active, and clicks never make it key. On Windows the wgpu
preview reaches its controls with Tab once its window is active. On X11 the preview
is an override-redirect window that never receives keyboard focus, so its controls
are pointer-only there. Feedback (being rebuilt) is not covered. XCTest checks the
loop orders and wgpu tests inspect the AccessKit tree. VoiceOver, Narrator, Orca and
physical Full Keyboard Access checks remain open.

Shared UI primitives now follow shipping `base.css` and `primitives.css` on both
hosts, from one helper per host (`Primitives.swift`, wgpu `primitives.rs`). Keyboard
focus draws the `--focus-ring-tight` token ring: AppKit `CaptureButton` (Feedback,
setup, History and notices) uses it in place of a solid accent stroke, and wgpu
paints it around whichever stock egui control (button, text edit, checkbox…) holds
focus at the end of each pass unless a custom control drew its own indicator.
AppKit clips drawing to a view, so its ring sits just inside the control. Scroll
bars are a 4 pt pill thumb inside a 10 pt bar in `--border-strong` (`--text-faint`
on hover) over a transparent track. wgpu sets this globally as overlay bars so no
layout reflows; AppKit uses a token `NSScroller` that keeps the system scroller style,
so overlay scrollers still fade when idle, and the recovery list no longer forces
legacy scrollers. Preview stacks hide their scroll bar like `.thumbnail-stack`.
Selects share one primitive per host. wgpu draws the `CustomSelect` field trigger
(media palette in the capture menu, borderless for the recording filename format)
and a token listbox with option descriptions, placed and driven by shared
`captures_app::controls::select` (ArrowUp/Down, Home/End, Enter/Space, Escape), in
Preferences, the capture menu, the region aspect picker and the recording editor. An
open wgpu listbox counts as an egui popup, and raw-pointer gestures (editor canvas and
viewport, recording timeline and crop) ignore presses on any foreground layer above
them, so a row or popover over a canvas takes the click and keys instead of the canvas.
AppKit's token `ClosurePopUpButton` trigger replaces the
capture menu's glass popups and the recording editor's stock popups and opens the same
token listbox (`TokenSelectListView`, glass in the capture menu) in a child window
instead of a native menu, so its rows take their own clicks: each option's description
sits under its label in `--text-xs` faint text, the selected option carries a check,
and the shared select model drives its keys (including Home/End) and placement through
`captures_controls_v1`. The screenshot editor's selects use the same primitives: Crop's Aspect ratio,
the selected text's Font, the export bar's Output size (with shipping's option
descriptions) and format suffix on both hosts, plus AppKit's Save quality, Compress
and file-size unit, which already did. The text style pickers draw shipping's
`TextStylePicker` trigger (preview chip, label, chevron) over chip rows; AppKit's
`ClosurePopUpButton` draws the selected item's chip. The header zoom preset keeps a
token trigger over a plain menu on both hosts, matching shipping's native `<select>`.
Recording editor number fields (crop, output size, trim; wgpu also Position) follow
`NumberInput`: wgpu `primitives::NumberInput` and AppKit `TokenNumberField` draw the
token field with Increase/Decrease steppers ("Increase {label}", hidden while
disabled, outside the Tab order) and step on ArrowUp/ArrowDown through shared
`captures_app::controls::number` (AppKit via `captures_controls_v1`). Sliders follow
`RangeSlider`: wgpu `primitives::RangeSlider` (value readout, 4 pt accent track,
14 pt thumb, optional ticks, labels and description; arrow, Page, Home and End keys)
replaces egui sliders for the encoded split and track volumes; AppKit `TokenSlider`
draws the same track and thumb on its NSSliders and keeps the editable volume
percent fields. The maximum file size field stays a plain text field on both hosts.
Physical focus-visibility and scroller checks on macOS and Windows remain open.

Custom selects now expose their popup state and options through each host's
accessibility API. wgpu publishes expanded/collapsed comboboxes, their controlled
listbox and active descendant, and selected/disabled listbox options with their
descriptions instead of toggle buttons. Assistive option focus updates the same
active index as keys; Click chooses through the existing path. Pointer opening and
accepted choices focus the trigger, and canvas keys wait until the canvas regains
focus. AppKit retains one AX row per option, exposing selection, enabled state,
description, screen frame and active focus; Press calls the existing chooser.
The popup links its custom list and announces active/value/layout changes.
Disabling it closes the list; retained closed/replaced rows cannot act.

| Platform | Custom-select accessibility implementation / verification |
| --- | --- |
| AppKit/macOS | AX rows and popup relationships implemented; XCTest covers all three styles, stable identity, active versus selected state, disabled/stale actions and focus retention; macOS execution and VoiceOver acceptance pending |
| Windows | Same wgpu AccessKit implementation; all-style tree/action and editor regressions pass in the Linux orb; Narrator and physical input unverified |
| X11 | All-style AccessKit tree/action and editor regressions pass; real input/render regression recorded in the slice PR; physical Orca acceptance open |
| Wayland | Same wgpu AccessKit implementation; tree/action tests do not establish AT-SPI/compositor acceptance |

No screen-reader or platform parity gate closes from these synthetic action tests.

The wgpu capture menu confirms Return after its toolbar and selects have handled
the frame's input. A target release batched with Return therefore captures the
new target, not the old one; Return choosing a display option does not also start
capture. An explicit Window click clears a retained desktop selection without
discarding real window selections. Escape still closes an open select and cancels
the capture on the same press. Directed unit tests and seven private-X11
capture-controls cases verify exact region/window pixels and metadata, countdown,
live/frozen backgrounds, occlusion, automatic selection and cancellation.
The smoke waits for the target pill's painted state before sending surface input;
XSync alone does not establish that the new surface is ready.

| Platform | Capture-menu confirmation follow-up |
| --- | --- |
| AppKit/macOS | Existing event-based confirmation unchanged; no macOS runtime verification in this follow-up |
| Windows | Shared wgpu input-ordering fix and unit coverage; physical runtime verification open |
| X11 | All seven disposable capture-controls cases pass, with independent artifact-size and pixel checks |
| Wayland | Shared wgpu toolbar path; compositor/runtime verification of this change open |

Direct region and window overlays (shortcut, tray and screenshot-during-recording)
now follow the shipping `CaptureOverlay`: no toolbar, a completed region drag
commits on release, a window/desktop click commits that window or the display,
and a click without a region shows "Click and drag to select a region" for 1.8
seconds. "Automatically start on selection" applies only to the New Capture
controls, which keep aspect presets and Enter confirmation.

Both hosts now draw these overlays like shipping `CaptureOverlay`/`CaptureDim`,
using new `capture-shade`, `capture-shade-window` and selection hairline tokens.
Region mode dims with the lighter shipping shade. Its square marquee has no corner
handles: a 1.5 px accent line between a dark outer and a light inner hairline, with
the accent size badge at its left edge. The window overlay has no toolbar and stays
clear until the pointer is over something. A hovered window gets the window shade,
with a hole that follows its rounded corners, plus a 14% accent fill, an outer ring
and its glass title chip. Over the desktop the screen stays clear, with an inset
outline and an "Entire display" chip at the top left. AppKit takes the outline's
corner radius from the screen's outline, like shipping. wgpu has no display radius
on Windows or Linux, and shipping uses 0 there too. New Capture uses the same shades
and frame hairlines, and keeps its handles and centered badge. The direct overlays
now share New Capture's guidance chip (see the overlay guidance slice below). The
region overlay's shade, and New Capture's region and window shades, fade in over
`--dur-4` `ease-in-out` once the overlay is revealed (`captures_app::motion`
`capture_shade_fade`) while the frozen snapshot is opaque from the first frame;
the direct window overlay and New Capture's Full screen shade appear at once, as
in shipping. AppKit draws the dim in its own view and fades its layer
(presentation-only); wgpu scales the shade's alpha. New Capture's desktop-hover
dim still differs from shipping.
Rendering was checked on X11. AppKit is covered by XCTest only.

Shortcut, tray and New Capture flows now start on the display under the pointer,
like the shipping `capture_display_at_point`: wgpu resolves it through the shared
`XcapBackend::display_id_at_point` and AppKit through `NSEvent.mouseLocation`. When the pointer position is unavailable
(Wayland) the current display is kept. Multi-monitor and mixed-DPI physical
acceptance remains open.

Screenshot Display, capture failures and display recovery now match shipping on
both hosts. The display shortcut and tray "Screenshot Display" open the capture
menu in Screenshot mode on Full screen, with its display picker, instead of
capturing at once (`open_capture_controls_with_target`). Opening on Full screen
never auto-starts; only choosing it or another display does. While a recording
runs or is paused they take a display screenshot beside it instead (see the
screenshots during recording slices below). A failed tray, shortcut or menu capture shows shipping's
`report_capture_error` dialog, titled "Captures" with one OK button (copy in
`captures_app::capture_error`, exposed to AppKit through the settings ABI). AppKit
uses a sheet over History; wgpu draws the dialog in its own window, so it shows
while History is hidden (shipping's stock dialog needs `zenity` on Linux). wgpu
recording flows that end before a take use the shipping "Captures Recording"
title. The History error card now only shows History load and delete failures;
capture, shortcut and startup display-list failures no longer land there. Each
capture resolves its display fresh, like shipping's per-capture monitor lookup:
when the list is empty or lacks the display under the pointer, the host lists
again before starting, so a failed first list recovers without a relaunch. X11
smokes open the menu from the display shortcut and the tray, confirm the
preselected Full screen target, and check the failure dialog, the untouched
History card and recovery in both appearances. macOS is covered by XCTest only;
Windows, Wayland and multi-monitor acceptance remain open.

Development login items are now explicit, OS-authoritative Preferences controls:
per-profile macOS LaunchAgents, Windows HKCU Run values and Linux XDG autostart
files. They use the current executable and exact development settings/History
paths, never Tauri registration or an automatic settings side effect. Conflicts
and symlinks are preserved; disable before moving/removing a binary. Hidden live
startup retains the resident host and relaunch path instead of the idle fixture
UI. Missing X11 tray hosts expose the recovery UI; Wayland hidden startup remains
gated. Shared tests exercise conflict preservation and argv roundtrips through
GIO, plistlib and Windows process parsing; host tests cover authoritative async
state, retry and fixture isolation. Physical macOS/Windows/X11 sign-in,
accessibility and installed-update lifecycle remain unverified. No parity gate
closes from this development registration slice.

Launch-at-login defaults to On in shared settings for new installs or a missing
field; existing `false` values remain Off. Installed AppKit/wgpu release startup
registers the first profile only, preserving an imported Off value. Subsequent
native launches keep the OS-authoritative Off choice; development imports and
fixtures remain opt-in and do not replace Tauri's login entry. The installed
entry uses `--captures-autostart` and the existing quiet-launch/recovery path.
macOS, Windows, X11 and Wayland share this startup policy and their existing
platform registration adapters. Physical sign-in acceptance remains open on all
four; this change does not close a native parity or promotion gate.

Fresh live profiles now gate capture, shortcuts and queued external media on native
setup. Checking never prompts; explicit macOS requests record the executable
identity before asking, offer Settings after denial, and keep microphone optional.
Completion rechecks screen access and preserves trusted settings fields against
older Preferences saves. AppKit re-checks access every 1.5 seconds while setup
waits for a grant and restarts automatically when the user returns from 2.5 seconds
or more in System Settings with screen access still unreported, like shipping
`Onboarding.tsx`; Restart Captures stays available. The restart flushes work, stops delivery,
drains queued media and releases the instance owner before spawning the same
development profile. Windows/X11 have no upfront screen prompt; hidden first-run
launches expose setup, while completed profiles retain resident startup behavior.
Wayland capture remains gated. Rendered AppKit fixtures and private-X11 interaction
checks are diagnostics; physical TCC/signature changes, OS microphone prompts,
Windows presentation, accessibility and capture-time permission revocation/retry
remain open. This slice does not close the onboarding acceptance gate.

Completed native profiles now have a permission-recovery dialog, opened by a
denied capture (see the History parity note above). It shares prompt-free checks and explicit macOS screen/mic
requests with setup, but never calls completion or exposes first-run restart.
Done remains available after denial/check errors, retaining the workspace and
editors; queued external media waits until dismissal. Capture and shortcut actions
are blocked while it is open. Foreground return and Refresh recheck access without
prompting. Windows/X11 report no upfront screen grant and unknown microphone status;
Wayland capture remains gated. Physical revocation/retry, OS prompts and accessibility
acceptance remain open. No permission or onboarding acceptance gate closes here.

Both hosts now render setup like the shipping `Onboarding.tsx` window: app mark,
"Welcome to Captures" eyebrow, the per-platform title ("Required permissions" on
macOS, "You’re ready to capture" elsewhere), the shipping privacy lede, and
permission cards with icon, description and either an action or a status
("Granted ✓", "Ready ✓", "Restart required", "Still off"). The macOS-only
microphone card carries "Optional" and offers Open Settings only after it was
asked once this launch. The primary action is Start capturing, or Restart Captures
when macOS needs a relaunch; its halo pulses like shipping's CTA
(`captures_app::motion::OnboardingCtaPulse`, 2.6 s) and rests under reduced
motion. First-run setup has no Refresh button, like shipping;
permission recovery keeps Refresh status in both hosts.
`captures_app::onboarding` derives the copy and per-state decisions once
(`State::presentation`, `copy()`), exposed to AppKit through the settings JSON ABI
(`onboarding` responses carry `presentation`; `onboarding_copy` and
`onboarding_presentation` are I/O-free). Permission recovery reuses the same cards
in both hosts; the wgpu dialog is a token-styled card instead of a stock egui window.
Private-X11 onboarding smoke covers the new layout in light/dark; AppKit XCTests
render setup/recovery states. Physical macOS TCC, Windows presentation, screen
reader and Wayland acceptance remain open; no onboarding gate closes here.

Both hosts now render the live workspace's History like the shipping
`CaptureHistory` window instead of a list and preview pane: the "On this device"
header and lede, counted filter pills, the Interrupted recordings card, and a
virtualized auto-fill grid of thumbnail cards with date, "W × H · size"
(plus duration and dropped-frame warnings), Edit and Restore for screenshots, Edit and
Save file → Show in Folder for recordings, a trash control that arms **Delete forever**, and a **File missing**
state for recordings whose media is gone. Header **Delete all** arms
**Delete all forever** with Cancel; both confirmations revert after four seconds
or on Escape. Loading, empty and error states use the shipping copy.
`captures_app::history_view` owns copy, card details/actions, the missing-media
rule and grid metrics; AppKit reads them through the `history_copy`,
`history_cards` and `history_grid` settings operations. Native differences: no
card is selected on load, but explicit selection, arrow keys and Return are
supported; secondary click lists card commands (including Copy image, Save image
and Show in Folder for screenshots). Private-X11
history, recovery, capture and preview smokes exercise the wgpu grid; AppKit XCTests
cover cards, filters, two-step deletion and rendered light/dark grids but have not
run here. Physical macOS/Windows, Wayland and screen-reader acceptance remain open;
this does not close the Viewer/history gate.

History **Restore** now matches shipping `restore_history_artifact`: screenshot cards
only, "Restoring…" then "✓ Restored" for 2.5 seconds, with the "Bring this screenshot
back as a floating preview" tooltip. Both hosts reopen the screenshot through their
mini-preview stack as the front card, without a capture generation, auto-copy or
History change. A card already in the stack is neither duplicated nor moved but still
confirms Restored; an empty stack opens on the workspace's selected display (AppKit
falls back to the workspace window's screen), while a non-empty pile keeps its
display and position. A card dismissed before it decodes ends the restore quietly. History **Edit** on a screenshot now restores
its preview through the same path before opening the editor, as shipping's
`restore_history_artifact` call does, without Restore's busy state or feedback; a
failed restore opens no editor. A failed Restore or Edit restore (no display for an
empty stack, unreadable settings, an undecodable image) shows shipping's
`.history-card-error` under that card's actions, not in the status line; the card's
next action clears it. Like shipping's CSS grid, the error grows its row and the
row's other cards stretch while keeping their actions in place
(`history_view::RowExtras`, `card_error_extra`); both hosts measure the wrapped text.
Other card actions still report through the status line. The private-X11 history
smoke restores a card, checks that a second Restore opens no extra window and that
Delete all removes the preview; wgpu unit tests and AppKit XCTests (not run here)
cover success, already-showing, dismissal, the card error and its row growth.
Physical macOS/Windows and Wayland acceptance remain open.

Preview stack motion now plays on both hosts from shared data
(`captures-app::motion` keyframes and transitions, `captures-app::preview_motion`
for the exit state machine, survivor settle, Clear all stagger, toolbar presence,
and seeded dust particles): the Close streak, the dust Delete (with
the scale-and-fade fallback), survivors sliding into the held slot, the list ↔ pile
flight, the stack toolbar in/out/exit/clear keyframes, the 240 ms Show less morph,
the capture highlight, main-action icon pop and clipboard chip arrival (the hovered
pile's sparkle dots were removed; its glow stays), plus the "Not in History"/"Clipboard unavailable" card warnings (native
captures reach only the latter, after a failed copy). Reduce Motion skips all of
them. wgpu draws the hover blur and the Close streak with real separable Gaussians
(see the preview effects slice below). Dust chips follow shipping's canvas path on
both hosts: each chip is cut sharp from the card media, padded with 8 pt of
transparency and blurred on its own (`blur(2px) brightness(.5)`), so flying chips
keep soft edges. On AppKit, Win32 and GTK a chip is drawn as a sharp piece of the
whole card (controls included) until it breaks off, so the card breaks apart only
where the ash front is, never as a grid of blurred tiles. AppKit filters one Core Image atlas; wgpu blurs one atlas at a
pixel per point when the exit first paints. A saved card's Delete now runs in
shipping's order: the card dissolves at once, the Trash request goes out after the
dust has played and the stack settled (at once under Reduce Motion), and a failed
Trash puts the card back in its slot with the error so it can be retried; a card
presented again under the same ID meanwhile is left alone. wgpu holds the
dissolved card's empty slot (and the preview window) until the reply, as shipping
keeps the card until `trash_artifact` resolves; AppKit rebuilds the stack when the
dust ends and re-adds the card if the Trash fails. wgpu unit tests and
AppKit XCTests (not run here) cover the state machine, exits, flight, morph,
warnings and the Trash order. The private-X11 preview
`--stack` smoke now waits for settled pixels after exits and flights (and before
its frozen-capture comparison) and tolerates a few changed pixels in its hovered
fan checks. Physical macOS/Windows and Wayland acceptance remain open.

Both native hosts now connect pointer dragging on the collapsed preview front
card, separately from click-to-expand. Desktop-coordinate tracking compensates
for the native window moving under the pointer. Shared geometry clamps the pile
to its capture display; the clamped session edge survives expansion, cancellation
and new captures. Empty/disabled piles and changes to the preferred corner clear
the custom position. Private-X11 interaction checks cover a minimized root,
external-app focus, arrivals and reset; AppKit tests cover native pointer events
and Retina/negative-origin geometry. Cross-display dragging, automatic anchor
changes, native file drag, hover-fan/effects, physical Windows/macOS input and
accessibility acceptance remain open; Wayland capture remains gated. This does
not close the preview or layout/effects parity gates.

The former History and recording/HUD/feedback stacks are integrated through
[#583](https://github.com/joswayski/captures/pull/583),
[#585](https://github.com/joswayski/captures/pull/585),
[#586](https://github.com/joswayski/captures/pull/586) and
[#593](https://github.com/joswayski/captures/pull/593).
[#592](https://github.com/joswayski/captures/pull/592) combines in-recording screenshots
with those flows; its tests retain both screenshot-child and saved-notice coverage.
Superseded parent PRs may be closed rather than separately merged because the
repository uses squash merges. Their functionality must not be counted as missing.

The screenshot-editor stacks from
[#633](https://github.com/joswayski/captures/pull/633) (AppKit) and
[#634](https://github.com/joswayski/captures/pull/634) (wgpu and shared prerequisites)
are combined in this tree. Both hosts connect layers, import, lossless transforms,
output previews, save-new-copy and rectangle/ellipse drawing. AppKit now also
connects annotation styles ([#637](https://github.com/joswayski/captures/pull/637))
and Line/Arrow/Pen ([#638](https://github.com/joswayski/captures/pull/638)), matching
the existing wgpu command boundary. Both hosts connect crop gestures and clipboard
output. AppKit's Crop tool retains shared Rust `CropDrag` geometry through an
independent UI-thread C owner; no worker session, JSON or file access occurs during
pointer feedback. Free/preset ratios and Shift latching use the same shared rules
as wgpu. The preview and the read-only Width/Height track one selection; Apply crop
sends one crop transaction (a rejected crop stays staged), Clear or Escape drops the
selection with the tool still ready, and leaving the tool or closing cancels it.
Focus loss and viewport changes cancel only an active pointer gesture, without
committing the selection. Dragging does not dirty drafts or invalidate encoded output.
Physical AppKit pointer/mixed-DPI acceptance remains open.
The AppKit drawing slice passed 136 Swift tests in macOS CI;
its light/dark transient, committed, dot and minimum-size error fixtures were inspected.
These are development implementations, not completed platform acceptance gates.

Both hosts now expose pre-placement annotation stroke/fill colors, stroke and fill
toggles for closed shapes, 2–40 px width and 0–100% opacity. Shared Rust supplies
initial style values; subsequent choices are editor-local, survive tool switches
and worker responses, and do not alter documents, output or drafts until drawing.
Closed shapes, Line/Arrow and Pen submit those values through the existing single
undo transaction. Open strokes ignore the retained closed-shape stroke/fill toggles.
AppKit's allocation-owned geometry ABI accepts explicit arrow width while retaining
the original v1 default contract; its opacity composite does not affect brush guides.
Both hosts now render uncommitted closed shapes, Line/Arrow and Pen through the
shared renderer on their serialized worker. Until its first result arrives, a host
vector guide remains approximate; afterward fill/stroke overlap, caps and shadow
pixels use the same renderer as commit. One render is in flight with one replaceable
pending request, avoiding a pointer-event backlog. Cancellation, commit and editor
closure invalidate late frames. Previewing leaves the document, undo/redo, published
pixels, assets, encoded output and drafts unchanged; release creates one layer.
The C bridge returns independently owned pixels without a JSON pixel payload.
Erase/Restore remain outline-only until release. Large documents can lag behind
the pointer while rendering; physical input latency and resource acceptance remain open.
Both hosts also expose pre-placement drop-shadow enable,
color, opacity, blur and X/Y offsets for closed shapes, Line/Arrow and Pen.
Untouched shadow defaults follow stroke width through Rust's resolver; editing a
shadow field retains a custom style through tool switches, disabled/enabled toggles
and worker responses. These settings do not edit the document until drawing.
AppKit's pure C default resolver does not touch a session, filesystem or renderer.
Physical platform input, accessibility and Wayland live acceptance remain open.

Both hosts now connect canvas click-selection and transactional drag-move in Layers.
Shared `Element::selection_bounds`, `selection_outline` and `Document::hit_test` match
the shipping rotated local-box picking rules, including stroke/shadow padding,
curved lines/arrows, empty/dot paths, hidden/locked layers and zero-opacity content.
Shipping-TypeScript fixtures exercise both sides of boundaries and exact fractional
edges. Unsupported text layout returns an explicit error; no approximate font
metrics or silent selection through unsupported content. A press inside the fitted
edited image picks once at eight view points of tolerance. A click selects or clears
without changing the document or encoded output. A drag of at least three view points
shows a translated shared outline and live pixels, then submits one `LayerEdit::DragMove`
on release. Failed moves preserve prior selection.
Escape, focus loss, close, leaving Layers, a pending command or preview resizing cancels
transient input. AppKit picks from cached immutable document JSON, never a borrowed
worker session; wgpu handles raw events once, in order, across egui layout passes.
Both hosts also expose a rotation grip for the selected visible/unlocked layer.
Shared Rust chooses a grip that fits the bitmap, preferring outside top/bottom then
inside top/bottom, and owns the rotated outline and angle normalization. Shift snaps
to the configured stops, including modifier changes without pointer motion.
Both hosts expose **Layers → Shift rotation snap**, rounded/clamped to 1–180 degrees
with a 15-degree initial value. This is per-editor UI state: changing it does not
edit a layer, clear encoded output, create history or write a draft. AppKit parses
the field using the editor locale. Shared geometry retains Tauri's signed half-tie
rounding and finite-range/default rules; the original C v1 call keeps 15-degree
stops and v2 adds the configurable increment. The grip wins over overlapping layer
bodies. A changed angle submits one `LayerEdit::Rotate` on release, with normal
render-before-publish, undo and draft ownership; clicks and cancellation do not edit
the document. Partial overflow remains clipped; fully outside rotated bounds expand
the canvas. AppKit's C boundary is allocation-free, without per-event JSON or worker
session access. TypeScript-oracle fixtures check angles, grip placement, gestures and
document edits. Both hosts show live pixels beneath the outline while held.
Custom-increment tests distinguish 37-degree stops from the former hard-coded 15,
including stationary Shift changes, release, cancellation and draft restore.
X11 software-rendered checks and AppKit host fixtures are diagnostics, not physical
macOS/Windows/Wayland input or accessibility acceptance; those gates remain open.
Both hosts also connect eight resize grips and border hit regions. Shared Rust
retains original element geometry and snap lines for a gesture; AppKit holds an
independent immutable C owner, without per-event JSON or worker-session access.
Shift locks corner aspect ratio while edge grips stay single-axis. Unrotated
resizes snap to canvas and other visible-layer edges (including locked layers);
rotated resizes skip axis snapping and preserve the opposite world anchor.
Images retain D4 orientation; arrows scale controls and stroke, while paths retain
their stroke width. Preview pixels, outlines and guides do not publish edits or drafts.
A release after three view points submits one worker transaction; cancellation,
clicks and failures preserve the document, and fully outside content expands the
canvas. Text layers use the text resize rules described with the text slices below.
Canvas movement also retains immutable original geometry and snaps painted world
bounds to canvas and visible-layer edges, including locked and zero-opacity layers
but excluding hidden layers. Shared Rust matches Tauri's strict ten-view-point
threshold, line/edge tie rules and up to four coincident-edge guides. Hosts keep
clicks and movement below three view points unsnapped. A `drag_move` release
commits once; numeric `translate` remains exact. Preview retains the original canvas;
fully outside moves expand it only on commit. TypeScript oracle fixtures cover rotated
geometry, threshold boundaries, ties, hidden/locked siblings and overflow.
Move, rotate, resize and curve-dot previews share the existing drawing worker's
one-in-flight/latest-pending queue and epoch cancellation. Shared Rust clones the
document/assets and suppresses canvas growth while rendering; published pixels,
undo/redo, output and saved draft bytes remain owned by the committed session.
Inactive drawing cleanup cannot cancel a layer-owned frame. wgpu only requests
changed geometry on the first layout pass, including stationary modifier changes.
Linux X11 has dark/light private-desktop held-pixel, cancellation, undo/draft and
minimum-window coverage. Windows shares the wgpu implementation but physical
Windows input remains unverified. AppKit connects the same queue with fake-worker
ownership and real-worker pixel fixtures; its current-source tests require macOS CI.
Wayland uses the wgpu UI, but real-compositor gesture/latency, accessibility and
mixed-DPI acceptance remain open. These fixtures do not close a platform parity gate.
Both hosts now connect ephemeral viewport state through shared Rust geometry:
Fit, 100%, 1.25× zoom steps, Recenter, anchored Cmd/Ctrl-wheel/native magnification
and Cmd/Ctrl-primary or middle-button pan. Manual zoom uses Tauri's 5–800% bounds
and tenth-percent rounding. Pixels and edit overlays share the transformed rect
and viewport clip. Viewport changes cancel active edit gestures without document,
draft, undo or encoded-output changes. Fit resets pan; Recenter preserves zoom.
Both hosts accept Cmd/Ctrl +/− (1.25× steps) and 0 (100%, not Fit), also with a
text/numeric field focused. They cancel pending canvas gestures and use the viewport
center as zoom anchor. wgpu consumes ordered/repeated key events before egui global
UI zoom and acts once across layout passes; AppKit routes key equivalents and field
editor events in the editor window. Sheets/confirmation popups retain keyboard
ownership. This does not register new OS-global shortcuts. Automated host tests
cover bounds, event ordering, field focus, cancellation and no document/output writes;
physical keyboard layouts and accessibility acceptance remain open.
Both hosts route editor-local Cmd/Ctrl Z and Shift Z through existing Undo/Redo
commands. wgpu uses egui's text-edit focus state, leaving typing undo untouched
while allowing document history from focused action buttons; open popups and
confirmation/closing states retain keyboard ownership. Events are consumed once
across layout passes, and repeats never queue behind accepted work. AppKit checks
the native first responder before routing either modifier, replacing unconditional
button key equivalents. Disabled history actions do nothing. These bindings retain
normal output invalidation and render-before-publish behavior; they do not save
drafts or register OS-global shortcuts. Physical input/IME/accessibility remain open.
Both hosts also route Cmd/Ctrl D to duplicate the selected layer and Delete/Backspace
to delete it unless locked. Hidden/locked selections can be duplicated through the
existing shared command. Duplication selects the fresh ID after acceptance; failed
keyboard duplication retains the original selection. Text fields and dialogs keep
keyboard ownership, accepted shortcuts cancel transient gestures, and repeats do
not queue behind the worker. Arrow keys now nudge an unlocked selection by one
image pixel, or ten with Shift, through shared `LayerEdit::Translate`. Hidden
layers remain editable; keyboard movement neither snaps nor expands the canvas.
Each accepted nudge retains normal undo and output invalidation. AppKit protects
field/selector/slider responders; wgpu reserves arrows for any focused widget.
Both hosts copy and paste layers. Physical keyboard/IME/accessibility
acceptance on macOS, Windows, X11 and Wayland remains open.

Canvas Escape now clears the selected layer and staged crop on both native
hosts without changing the active tool, document, output or undo history.
Following Delete, Duplicate or arrow keys cannot target a fallback layer.
wgpu processes Escape in document-key order, once across layout passes; it
remembers the last rendered text-field identity because egui releases focus
before the Escape pass. Text fields, inline composition, Shapes, context menus
and layer settings retain their Escape handling. AppKit no longer clears a
crop behind a focused numeric field. Pending edits retain their existing
selection gate; Escape cancels transient gestures, not accepted worker jobs.
The extended wgpu regression and real X11 input both reproduced retained
selection and the subsequent unintended edit before the fix. After the fix,
the native suite passes (517 tests, one ignored), and real X11 and Sway 1.9
keyboard input passes in dark/light at normal/minimum window sizes. X11 also
checks that field and menu Escape retain selection; both Linux paths preserve
draft bytes after canvas Escape followed by Delete, Duplicate and nudge.
AppKit ownership/deselection XCTest coverage is added but not executable in the
Linux orb; Windows uses the same wgpu path but has not run this slice locally.
Physical acceptance remains open on macOS, Windows, X11 and Wayland; no native
release or parity gate is authorized by this slice.

Both hosts connect Tauri's tool keys to their existing tools: V Select, C Crop,
T Text, R Rectangle, O Ellipse, L Line, D Diamond, S Star, A Arrow, P Pen and
B background removal. B recalls Wand/Erase/Restore, initially Wand. These
case-insensitive canvas keys accept Shift but not Cmd/Ctrl/Alt. Focused native
controls retain typing and letter navigation; pending work and dialogs block
switching. A different tool cancels transient drawing, layer transforms, crop and
pan; repeating the current tool preserves its candidate. C starts crop mode but
never applies it, and tool selection does not change the document, undo or output.
wgpu consumes each event once across layout passes. Host tests cover the map,
background-mode recall, repeated tools, cancellation and focus/accepted-work
gates; the X11 shortcut suite also creates Star/Rectangle with keys, moves the
same layer with V and cancels a crop without publishing it. Physical keyboard,
IME, accessibility and Windows/Wayland presentation acceptance remain open.
The next layout slice adds a persistent left tool rail on both hosts in Tauri's
order: Select, Crop, Text, grouped Shapes, Arrow, Pen and background removal.
Its neutral icon buttons use the accent for the current tool and expose labels,
tooltips and native button actions. Shapes uses an AppKit/egui menu (not Tauri's
three-column flyout) for Rectangle, Ellipse, Line, Triangle, Diamond and Star;
it remembers the last grouped tool. Rail actions reuse the shortcut activation
path, including transient cancellation, and remain disabled during accepted work.
The existing inspector controls remain available. The canvas gives up rail width
but retains shared Fit/zoom/pan and pointer mapping; minimum windows remain
760×540. Header, inspector and footer still differ from Tauri, so this is not
visual parity. Automated host fixtures and private X11 cover selection/menu,
minimum layout and busy gates; physical focus, accessibility and Windows/Wayland
presentation acceptance remain open.
The editor chrome slice then gives both hosts the shipping header and rail, from
`captures_app::editor_chrome` (AppKit through `captures_editor_chrome_v1`) and the
shared `EditorIcon` set. The workbench title, lede and two-row toolbar are gone: one
52-point header holds the Canvas toolbar (W × H fields that commit one resize on
Enter or leaving a field, Trim edges and a Background color trigger opening the
canvas background card) and, on the right, Undo/Redo, the Fit/−/log slider/+/preset
zoom group and Add images. As in shipping, Undo/Redo hide at 1040 points and below
(Cmd/Ctrl Z still work) and the slider and preset narrow from 92/76 to 72/72; the
Canvas toolbar drops its label, then shows Trim and Background icon-only, before
clipping. Drafts autosave as in shipping (`editor_session::DraftAutosave`, 700 ms
after each change, in the background on each host's session worker) and flush on
close without a prompt; `Request::AutosaveDraft` removes the draft when undo returns
to the unedited capture, and draft saves only write new images. There is no header
draft menu. A draft found at open shows the shipping "Restored unsaved edits
from last time." banner; its Discard resets without confirmation and Dismiss hides
it. Recenter becomes the fixed-glass pill shown only while pan leaves the canvas
mostly off screen. The Geometry/Layers/Draw tabs are gone: the rail's tool chooses
the inspector. The rail uses the shipping labels (Eraser (B)), 38-point buttons with
2-point gaps, hover and accent states and immediate glass hover tips; wgpu shows the
Shapes corner cue and shipping's three-column icon flyout (44-point buttons).
Inspector sections open with the tool name (Crop, Freehand, Eraser…) or shipping's
Layers heading with a count and Add image layer; layer rows show the shipping names
and kinds with eye and lock quick actions (lock also selects its row). wgpu editor
errors use the export status line, as in shipping.
The inspector/Layers slice then removes the native Draw tool grid and AppKit's Tool
menu, so the rail alone picks the tool (Eraser shows shipping's Wand/Erase/Restore
mode group). Both hosts always show Layers above Properties in shipping's
`minmax(188px, 40%)` split. Rows are 54 points with a grip, a live thumbnail rendered
by shared Rust (`editor_layers::ThumbnailCache`, sent to AppKit as PNG data URLs in
`layer_thumbnails`), the name over the kind, and eye/lock/⋯ quick actions. Dragging
a row submits one `LayerEdit::Reorder`; double-clicking an image row renames it in
place. The ⋯ popover holds Blend mode (`LayerEdit::BlendMode`, already honoured by the
shared compositor for display, saves and exports), a live Opacity slider, image
Transform tiles, Bring to front/Send to back (`LayerEdit::Arrange`), Merge down,
Merge visible, Flatten image, Duplicate and Delete. Image Width/Height/X/Y
(`LayerEdit::Geometry`, aspect-preserving like shipping) and selected text apply
live; `Request::Live` folds each field's burst into one undo step, and edits made
while a job runs queue on the host. Annotation stroke color and width, opacity,
fill and shadow also apply live (Apply style and Reset fields are gone): a burst in
one field folds into one undo step and each toggle is its own.
The inspector sections slice then lays Properties out like shipping's
`.screenshot-properties`. Under the heading each section has `--s-5` padding, a
`--s-5` item gap and a rule below; labels sit `--s-3` above their control in
`--text-sm` muted text, numbers pair in two `--s-4`-apart columns, hints are
`--text-sm` subtle paragraphs and checkboxes are 15 pt `.screenshot-check-row`
boxes. Sections follow shipping order: a selected layer opens with Shift rotation
snap (and its increment hint), then image Width/Height/X/Y, or text (Text style
picker showing the layer's current treatment, Text, Font beside Size, B/I/alignment,
Text color, Text background, Background color, Drop shadow), or annotation (Stroke,
Stroke color, Stroke width, Opacity, Drop shadow, Filled shape, Fill color, Curve).
Drop shadow is shipping's `DropShadowFields`: the check row, then Shadow color
swatches, Opacity and Blur sliders and the X/Y offset pair indented to the label.
Drawing tools show the grouped-shape picker (Shapes), the tool preview, Stroke,
Color/Stroke color, Size and Opacity sliders, Filled shape, Fill color and Drop
shadow; Text shows New text style, New text size and Drop shadow; the Eraser keeps
its intro, mode group, sliders and hints; Crop shows the Aspect ratio select and,
once a selection is dragged, its read-only Width/Height, Clear and the pulsing
Apply crop, or shipping's drag hint. Native-only rows and copy are gone: the Outline
and Rounded plate controls (the Outlined and Rounded Box styles set them, and "Text
background" adds shipping's `#111318` plate, clearing both) and the per-tool helper
paragraphs. wgpu draws every row from `editor/inspector.rs` with the shared
`NumberInput`, `RangeSlider`, `Select` and `ColorField` primitives (a typed decimal
such as 37.5 now commits as typed when focus leaves).
The shared wgpu `RangeSlider` exposes minimum, maximum and step, and handles
AccessKit Increment/Decrement/SetValue in arrival order alongside keyboard input.
Finite values clamp to the bounds; disabled controls cannot adjust, and each
discrete change retains its existing undo semantics. Custom `ColorField` gradients
remain pointer controls rather than inert keyboard slider stops. Tab from the
custom tile reaches a named Hex color input; only complete `#rrggbb` input publishes
an opaque lowercase color. Partial input survives without changing the accepted
color, and reopening seeds from that color. AppKit retains `NSSlider`/`NSColorWell`.
Control tests cover both appearances, assistive requests, partial input and disabled
state; private-X11 drawing smokes check real keyboard entry, independent line pixels,
Undo and normal/minimum renders. No physical accessibility gate closes.

| Platform | Inspector color/range input implementation / verification |
| --- | --- |
| AppKit/macOS | Existing native sliders/system color panel unchanged; physical VoiceOver and keyboard verification unavailable in this Linux orb |
| Windows | Shared wgpu controls and AccessKit regression tests pass in the Linux orb; native Windows runtime/Narrator verification unperformed for this slice |
| X11 | Shared tests and real dark/light keyboard, pixel, Undo and normal/minimum render smokes pass on disposable software-rendered X11; physical Orca acceptance open |
| Wayland | Shared wgpu controls and regression tests pass; compositor/AT-SPI and physical verification unperformed for this slice |

While the rail's Crop is
active, wgpu stays ready for a new selection after Apply crop, Clear or Escape, as
shipping does, and a selection starts only once a press becomes a drag. AppKit follows
the same order, spacing, labels and control types: the selected layer (Shift rotation
snap first, with its hint and rule), selected text, annotation style and the drawing
and text defaults use `EditorMarkedSlider` `RangeSlider`s with value readouts (Stroke
width and Size 2–40 px, Opacity 0–100%, shadow Opacity 0–100% and Blur 0–100 px),
check rows and one shared `EditorDropShadowFields` (Shadow color swatches, the two
sliders and the X/Y offset `TokenNumberField` pair, ±500 whole pixels committed on
Enter, leaving the field or a stepper, like shipping's `commitOffset`); unchanged
settings keep their authored precision. Shift rotation snap (1–180), New text size and
the selected text's Size (8–512) are `TokenNumberField` NumberInputs whose steppers and
ArrowUp/ArrowDown keys step like the layer Width/Height/X/Y fields. Drawing tools open with the grouped-shape
picker (`EditorShapePicker`, three 40-point columns) and the rail's Shapes button
opens the three-column flyout. Its Crop shows the Aspect ratio select, then the
dragged selection's read-only Width/Height with Clear and Apply crop, or the drag
hint; the selection comes only from a canvas drag. Both hosts use shipping's 320 px
sidebar column (AppKit panels start `--s-5` inside it; wgpu's panel is 320 points).
X11 smokes cover both appearances; AppKit is covered by XCTest only.
Both hosts expose a zoom preset menu with Fit, 50%, 100% and 200%. Its selected
value tracks custom percentages from steps, wheel and magnification; obsolete
custom rows are removed. Selecting a preset uses the existing shared viewport
math, cancels transient editing and does not enqueue document or output work.
Fit now uses Tauri's 2–100% scale range: small screenshots stay at actual size,
larger images use the limiting viewport axis, and manual zoom can still enlarge them.
AppKit retains centered placement and wgpu retains top-left placement inside their
existing viewport insets. Both hosts now connect a continuous logarithmic zoom
slider using shared Rust's shipping 5–800% mapping and tenth-percent rounding.
Fit supplies actual displayed scale, not the zero sentinel. Slider changes anchor
the viewport center and cancel transient editing without document/output work;
presets, wheel and shortcuts update the thumb. AppKit exposes the displayed percent
as its accessibility value description. This does not reproduce Tauri's full layout.
Physical trackpad/mouse behavior still requires platform acceptance.
Both hosts connect canvas fill/transparency through the shipping
`CanvasBackgroundPicker` card: a Solid background toggle and the compact
`ColorField` row (eight swatches from `captures_app::editor_chrome::colors` plus a
custom tile; wgpu opens an inline picker, AppKit Captures' color picker). Each toggle,
swatch or custom change submits one `set_background` worker transaction at once, as
shipping commits each change; an unchanged color adds no undo step. Changes made
while the worker is busy coalesce to the latest one. Turning Solid back on restores
the last solid color (initially `#f7f7f5`). The shared renderer composites beneath
existing layers. Color changes participate in undo/redo and draft reopen; copy/export
use the newly rendered pixels. These are canvas fills, not image-background removal
or text backgrounds. Stroke, fill and shadow colors in Layers → Annotation style use
the same swatch row and apply at once, as do selected text's Text color and
Background color and the drawing defaults' Stroke color (Color
for open tools) and Fill color; selected text shows shipping's five-column B, I and
alignment icon buttons (`editor_chrome::text_format`). Text style menus show the shipping
preview chips, preset labels use shipping title case (Mono Box, Rounded Box) and
the font menu lists Sans serif, Serif, Monospace and Rounded rather than pinned
asset names. AppKit Geometry scrolls to keep
the existing crop/canvas controls and new background controls reachable.
The shared image-background prerequisite now maps document clicks through image
rotation/orientation and supports contiguous/global magic-wand removal. It picks
the frontmost visible image even when locked; transparent pixels do not let the
wand reach an underlying image. Edited pixels become a fresh owned asset, retain
the first pre-edit source for future restore, and clear the solid canvas fill in
one undoable render-before-publish transaction. Invalid/no-match requests leave
history and assets unchanged; retained originals survive draft reopen. The existing
100-million decoded-pixel asset budget also counts retained edits/undo sources.
Both native Draw panels now bind Wand clicks through the existing viewport mapping
and serialized worker. Tolerance defaults to 36 on shipping's `RangeSlider`
(0–120 with 0/36/80/120 marks; values are the engine's 0–255 channel distance,
unscaled, as in Tauri); contiguous removal defaults on. Pan and off-image clicks do not submit edits.
AppKit's Draw panel scrolls at minimum size. X11 coverage exercises exact alpha,
disconnected-color global removal, locked images, no-match recovery, undo/redo,
draft reopen and copied PNG pixels; AppKit has bridge and rendered-state tests.
Windows/Wayland presentation and physical AppKit input remain unverified.
Physical acceptance remains open; these bindings do not complete the editor gate
or reproduce the shipping Tauri toolbar layout.
The shared brush prerequisite now accepts a completed erase/restore stroke with
document-space samples, brush diameter and softness. It locks the first visible
image, ignores later off-image samples, uses orientation-aware natural-pixel brush
scaling, and matches Tauri's pixel-center stamps, feathering, interpolation and RGBA
rounding. Changed strokes publish one undoable owned asset, retain the first original,
and clear canvas fill; no-op strokes preserve fill, pixels and redo. Restore reads
that retained original, including after draft reopen. Shared Rust/TypeScript vectors
check exact pixels. Both native Draw panels now connect Erase/Restore with shipping's
Size (28 px, 4–120) and Softness (18%, Hard/50%/Soft marks) sliders and hint copy. They sample press/movement/release into one
worker command, including stationary release stamps that affect soft-edge alpha.
Both hosts render live brush pixels on the serialized worker from the complete
gesture and published assets, with one in-flight render and one replaceable pending
request. Preview never publishes assets, history or drafts; late replies cannot
revive a cancelled gesture. The size ring remains visible; release applies one
stroke. Escape, focus loss, close, viewport or tool/section changes
cancel without editing. Pan and clipped/off-image initial presses never paint.
X11 tests cover cancellation, actual feathered alpha, erase/restore, undo/redo, drafts
and clipboard; AppKit has input/bridge tests and minimum light/dark/error fixtures.
Windows/Wayland presentation and physical AppKit input remain unverified; sampling
cadence remains parity work (the brush ring is described below).
Both hosts now draw shipping's `.screenshot-brush-cursor` from
`editor_chrome::brush_cursor`: over a visible image (and for a whole stroke once one
starts) the system cursor hides behind a ring sized `max(1, size × display scale)`,
a 1.5 pt white border with a dark halo outside and a faint dark line inside over a
4% white fill; Restore dashes the border over an 8% accent fill. Elsewhere on the
canvas the cursor is `not-allowed`; pan-ready (Cmd/Ctrl) or panning hides the ring,
and the ring is not clipped to the image. AppKit tests image cover with snapshot
selection outlines, as shipping's `hitTestImageElement`. wgpu has unit coverage and
the private-X11 brush smoke checks the ring's border and halo pixels; AppKit is covered
by XCTest only (macOS CI is its first compile). The dash pattern approximates CSS
`dashed`; physical cursor behaviour on macOS, Windows and Wayland is unverified.
Both hosts connect Geometry → Trim edges through a shared `trim_canvas` command.
It fits visible layer geometry, including locked/zero-opacity and off-canvas layers,
rounds bounds outward, and translates every layer including hidden siblings. Empty,
hidden-only and already-tight documents are no-ops that preserve redo and pixels.
It includes rotated image/shape/path bounds and annotation shadows, not an alpha scan.
Changed trims are one render-before-publish undo step; draft and output use the new
dimensions. Shipping TypeScript vectors cover fractional/rotated/shadowed geometry;
host tests cover controls, undo/redo, output invalidation, drafts and clipboard.
Trim hover-margin feedback and the shipping header toolbar arrived later (see the
editor chrome and final editor-parity slices).
Windows/Wayland presentation and physical macOS input remain unverified.
Both hosts connect the shipping Compress presets: Tiny (55), Smaller (70), Balanced
(85), High (92) and Highest (98). Presets derive the PNG palette (there is no
separate PNG colors control, as in shipping) and reuse shared encoding: Tiny–High try 32/64/128/256 colors (retaining lossless pixels
when that is smaller), Highest keeps exact pixels with lossless packing.
JPEG/WebP retain their lossy quality mapping. Custom
numeric quality remains available and labeled Custom when active. Preset changes
refresh the automatic comparison without editing documents, drafts or undo.
Both hosts connect Original/75%/50%/Custom output dimensions and custom aspect lock.
Shared Rust resolves percentage dimensions by rounding width first, then preserving
the document ratio. Requested resized output is limited to 16,384 pixels per axis
and 100M pixels. Worker-owned export pixels use premultiplied-alpha, sRGB Lanczos3;
this prevents invisible RGB bleeding into edges but does not promise pixel identity
with the browser's unspecified high-quality canvas filter. Original/equal-size output
borrows exact pixels. Save-new uses the same once-resized frame for export, History
dimensions, History PNG and thumbnail. Document/draft/undo and full-resolution copy
remain unchanged; option changes invalidate encoded previews. Windows/Wayland
presentation, physical macOS input and output acceptance remain open.
Both hosts' export bars now overwrite the opened screenshot's existing saved path
by default when the output format matches (see the export-bar paragraph below). The session pins that path; shared
Rust rechecks current History identity/path/type and file availability before encoding.
Sibling-temp publication replaces only that destination. Once-resized export, private
History PNG, thumbnail and dimensions update the same artifact ID/date, rather than
adding a copy. A post-publication History failure reports the saved path and warning.
Hosts dismiss that artifact's stale mini preview and reload History with fresh decode
generations after file publication, including partial success. Accepted writes drain
on quit. Document, pixels, draft,
undo/redo and encoded preview are retained. Undo does not revert the saved file;
discard reloads the current History image. As in Tauri, a new file saved with a
History entry becomes the editor's next overwrite target; drafts are not
flattened/deleted.
Validation at write start is not a cross-process compare-and-swap or a two-store
transaction: an external change during encoding is not locked out. The file and
History publication are separate, and a History failure cannot roll back a saved file.
Physical macOS/Windows/Wayland and full output acceptance remain open.
The shared text prerequisite uses `cosmic-text` advanced shaping and CPU Swash
rasterization for a single line from caller-supplied fonts, with fixed locale.
It returns logical advance, baseline, painted bounds and
straight-alpha pixels, including ligatures, combining marks, bidi ordering and
negative bearings. Glyph images are scoped to one operation, with line/size/pixel
limits and explicit missing-family errors. A glyph the requested face lacks falls
back, like a browser, to the other supplied faces in a caller-given family order
(no platform family lists, so covered text shapes identically everywhere); only a
line with a glyph no supplied face covers is reshaped with optional platform faces
(`PlatformFonts::System` scans the installed fonts once per process and never lets
them shadow a supplied family name), and a glyph nothing covers draws the requested
font's missing-glyph box. Original generated fonts give independent metrics for
tests rather than depending on installed fonts.
Color-outline and embedded-bitmap glyphs use different alpha representations;
the primitive normalizes outlines before compositing and retains bitmap RGB.
Swash's color-outline flattening has integer alpha-rounding loss. Font bytes must
come from a trusted source; output budgets are not a font-parser sandbox.
The single-line primitive also offers centered contour strokes with round joins,
preserving shaped advances, baseline, explicit faces and fractional glyph placement.
This uses scalable glyph paths, not bitmap dilation; colored and bitmap glyphs return
explicit outline errors. Filled and outlined masks cannot leak between operations
or stroke widths, and the existing raster bounds/pixel budgets still apply.
Both hosts now apply Outline live with the other text properties. Document rendering uses
Tauri's max(1.5, font size × 0.08) stroke width, including plates, shadows and rotation.
Outline-only edits preserve authored width/position, invalidate output transactionally,
and participate in undo/redo and saved reopen. Unsupported glyphs reject property
edits even on hidden text; accepted pixels and staged host input survive failures.
This does not establish physical input or platform acceptance.
Shared paragraph helpers now use explicit, fallible measurements for shipping word
wrapping, scalar-based hard breaks, ECMAScript whitespace, alignment, auto-width
anchor preservation and composing widths, plus square/rounded plate geometry.
The paint minimum and wrap minimum remain distinct for narrow/fractional boxes.
TypeScript-generated vectors and original-font tests exercise threshold boundaries,
non-additive shaping, Unicode, metadata preservation and measurement failures.
Measurement avoids glyph bitmaps and permits advances beyond the raster extent
so long tokens can wrap; rasterization retains its extent/pixel budgets. Paragraph
inputs are limited to 4096 UTF-8 bytes and type sizes greater than zero through 512.
These helpers describe measured line boxes, not tight glyph bounds;
font-specific control-character support remains the supplied measurer's contract.
An opt-in document renderer now accepts caller-owned fonts and explicit mappings
from document family keys to supplied font names. It composites filled/outlined paragraphs
and square/rounded plates in layer order, including alignment, italic bearings,
per-paint opacity, blend modes and canvas clipping. It centers raster ink vertically;
pixel-aligned ink boxes can differ subpixel-wise from Canvas outline metrics.
ASCII tabs, carriage returns and form feeds become spaces for both measurement and
painting, following Canvas text preparation; remaining interior line-control
characters are rejected by the single-line shaper, not silently omitted.
Text bitmaps have a shared 16,777,216-pixel budget across the visible document,
in addition to individual line budgets. Missing font families, invalid styles and
budget failures return errors without changing the document or assets. The lower-level bitmap compositor
now supports a shadow/source pass using transformed pixel alpha, layer opacity,
canvas-space offsets, blur and blend mode. Shadow work is clipped to output plus
blur support; existing vector shadow/crisp passes are unchanged. Font-backed text
uses the shipping paragraph paint order: all glyph shadow/source passes precede
all crisp glyph passes. With a plate, only the plate receives a shadow. Both hosts
apply a Drop shadow toggle and custom color, opacity, blur and X/Y offsets live.
Both hosts use Rust-resolved defaults and submit only changed enabled
fields; saved precision and unknown style metadata survive toggling. Shadow-only
edits do not refit text. Failed transactions retain typed input, and values that
cannot apply yet (a partial color) are not sent. Legacy low-level `Shape::Text`
shadows remain unsupported.
Text and plate paints now share the
shipping selection pivot for rotation, including when estimated wrapping differs
from actual glyph layout. That legacy paint pivot remains unchanged when opening
saved labels. Tauri and both native hosts now use font-measured line boxes for
selection/hit testing, move/resize snapping, rotation handles, Trim and expansion;
plate and default/custom shadow padding are included. Rotation preserves the
measured world-space center; resizing remeasures the candidate and preserves its
opposite handle across wrapping changes. Native sessions publish transient bounds,
outlines and guides with their matching worker pixels, using the session's pinned
font bytes; none of this geometry enters saved drafts. Fontless compatibility APIs
retain the UTF-16 estimate. Fixed-width side drags reflow without changing type
size; top/bottom drags change type size independently, and corners combine both.
Shipping-generated
vectors exercise Unicode wrapping, fractional widths, side/corner classification,
8–512 resize clamps and metadata preservation. Session tests cover accepted pixels,
undo/redo and reopening after text transforms, including different pinned fonts
with identical layer IDs. Linux X11 and browser interaction checks exercise measured
wrapping and anchors; physical macOS/Windows/Wayland acceptance remains open.
Shared `create_text`/`edit_text`
commands now create plain, left-aligned auto-width labels with fresh IDs and edit
content, font family/size, bold/italic, alignment, color and square/rounded plates.
Content/type edits refit from owned-font measurements while preserving alignment
anchors; paint/alignment-only edits do not refit. Blank text keeps the shipping
eight-em composing field; fixed-width and legacy fields remain intact. Property
edits match shipping's hidden/locked-layer behavior and validate those layers too.
Missing families, control characters and invalid requests preserve frames, redo and saved drafts;
successful changes use the existing render-before-publish transaction. Font-face
matching retains the existing shaper's closest supplied face behavior; it does not
acquire missing faces. Both hosts now connect click-to-place Text, fresh-ID selection,
and staged multiline content, size, bold/italic, alignment, color and plate controls.
Apply uses one worker transaction; Cancel restores accepted values. Failed Apply and
unrelated responses preserve staged input; pending text must be applied/cancelled
before closing. Property-only changes do not resend unchanged typography.
This is sidebar typing, not shipping inline canvas composition or IME acceptance.
Editor sessions now accept explicit trusted fonts and own the shaper on their
serialized worker. Commit/crop/import/undo/redo and output use the same font-backed
frame; failed text renders preserve accepted pixels and history. Drafts store family
mappings plus immutable font sidecars, not raw bytes in JSON, within the existing
80 MiB image-plus-font save budget (including bounded full license notices in the
manifest). New native sessions use twelve unmodified Liberation Sans/Serif/Mono
2.1.5 static faces plus four unmodified Nunito 3.601 rounded faces (4,987,528
font bytes total, shared across workers), with complete OFL 1.1 notices in
native resources, `--font-license` output and text-bearing saved drafts. Image-only
drafts do not persist the worker's unused font set. No OS fonts are copied
and no network fallback occurs.
Shipping (`EDITOR_TEXT_FONT_STACKS` in `lib/screenshotEditor.ts`) draws the four
family keys with OS font stacks (system UI, Georgia/Times, SF Mono/Consolas,
ui-rounded/SF Pro Rounded) and stores only the key in its draft JSON; it bundles,
imports and persists no font files and offers no OS font picker, so neither do the
native hosts. Its browser falls back to other installed fonts for glyphs a face
lacks. The native equivalent keeps rendering deterministic for covered text:
a glyph the chosen face lacks uses the session's other pinned faces in Sans,
Serif, Mono, Rounded order, then the installed system fonts (read in place, never
pinned into a draft), then the missing-glyph box; it no longer rejects the text.
Nunito's regular cmap is narrower than Liberation Sans's (938 versus 2,327
code points): é, Ω and Ж render in Nunito, and Greek λ renders from Liberation
Sans. Editor preview, thumbnails, copy, export and reopened drafts share one
shaper, so they stay identical; a line that needs installed fonts depends on the
fonts present, as shipping does, and the hosts' inline composing field uses its
toolkit's own fallback until the text is committed.
Both hosts apply family changes live with the other text fields. Like shipping,
which offers all four families on every document, the family picker and style
presets read the session's pinned map plus the host's bundled families a reopened
draft lacks, so an older Sans-only draft offers Serif, Mono and Rounded (and the
Rounded Box new-text default). Choosing one, by Font, Style or placement, pins
that family's four faces and license notice into the session; the next draft save
keeps them. Offering alone pins nothing, pinned families and bytes never change,
and a draft that already embeds a bundled family name under another key keeps its
own. A failed edit may leave a family pinned for the session, which only adds its
unused faces to later saves.
Both selected-text inspectors offer a Style menu whose choice applies at once.
Rust supplies the shipping seven-style catalog filtered by the session's offered
font families: the bundle offers all seven styles, including Rounded and Rounded Box,
also for older Sans-only drafts, which pin Rounded when it is chosen. A draft opened
without the host bundle offers only its pinned families' styles; Rounded/Rounded Box
require an actual `rounded` face and are not substituted with Sans. Presets change only
family, plate/outline flags and (when no plate existed) the default plate color.
They preserve content, size, alignment, traits, text color, custom plate colors,
shadows and unknown metadata; the usual worker edit/refit rules still apply.
Shipping-TypeScript fixtures check the catalog; live failure handling and
font filtering are covered separately in host/session tests. This is not the
shipping style-picker layout or a new-text-default picker.
Reopening prefers the saved font set over host
defaults (which only add unpinned families); missing/corrupt fonts return errors
without silently substituting or deleting the draft. Font cleanup follows successful manifest publication; the
existing image save order is still per-file atomic, not a whole-draft transaction.
Discard removes the draft and restores the capture while retaining the worker's
font capability. Original generated-font tests cover exact restored/exported pixels,
changed defaults, failure recovery and storage limits. Light/dark private-X11 tests
restore a seeded font-backed draft, select/move/resize/quarter-turn it with undo,
save/reopen it and verify clipboard ink/plate pixels (eight checks per appearance);
transformed and minimum-size captures were inspected. These synthetic-font
fixtures do not provide Text input controls or establish macOS, Windows, Wayland
or physical Text-tool presentation/input acceptance.
The basic Text tool is implemented in AppKit and wgpu; host verification is recorded
per slice, not inferred from shared tests. Font import and OS font selection are not
shipping features; physical input/IME/accessibility remain open.
Both hosts now offer new-text style and size (8–512) before placement.
Like shipping, the Text section also shows the drawing defaults' Drop shadow:
one shared toggle and custom style, whose untouched fields scale from the new text
size (`editor_text::new_text_shadow_style`, `text_default_shadow` on the AppKit
chrome ABI). `TextCreate` carries `dropShadow`/`dropShadowStyle`, clamped by the
shared resolver, so each placement copies them as `createPlacedTextElement` does.
As in shipping (`createPlacedTextElement` takes `defaultStyle.color`), there is no
separate new-text colour: the Text section has no Color row, and each placement
uses the drawing defaults' one shared Color (Color for Arrow/Pen/Line, Stroke color
for closed shapes), starting at annotation red `#ff3b5c`.
Choices are per-editor UI state, not document/draft/undo or settings; accepted
responses and failed creation retain them and a new editor starts from the
defaults again, like shipping's `useState`. Both hosts' new editors start at Rounded Box when the
snapshot offers it, otherwise Standard, then Plain. Shared Rust
supplies Tauri's initial size: 5.5% of the original capture's shorter side,
rounded and clamped to 24–72. It uses History dimensions,
not the resized/cropped canvas of a restored draft; later user choices remain
unchanged across editing responses. Plain retains the explicit saved-family path for custom-font
drafts. Presets come only from pinned or pinnable fonts; Rounded is not substituted. Shared
Rust validates the chosen preset and creates boxed text centered at the click using
the eight-em composing width, retaining the anchor when content later refits.
Placement is one render-before-publish transaction with fresh selection and normal
output invalidation; invalid/unavailable styles preserve pixels, redo and drafts.
The initial style now matches shipping Rounded Box where the saved font set permits
it, but typography and inline composition do not reproduce the Tauri layout.
In both hosts, an explicit selected-text named Style choice also sets that offered
preset for future new text in the same editor, even if Apply fails or the selected
edit is cancelled. It does not copy selected size/color/traits or manual family,
and a later new-text Style choice wins. Selection, snapshots, undo and reopening
do not carry this choice.
AppKit now starts an on-canvas native multiline responder when Text places a new
layer or hits an existing visible, unlocked text layer; double-clicking such a
layer from Select starts the same transaction. Like Tauri's
`.screenshot-inline-text-frame`, an `NSTextView` sits on the canvas in the layer's
bundled face (registered from `captures_editor_chrome_v1` `text_face`), size, colour,
opacity, outline stroke, plate, padding and alignment, and `frameCenterRotation`
turns it with the layer; `inline_text_layout` supplies the shared frame. The
session preview omits that layer while it is typed. The responder retains local typing,
selection, clipboard and marked-text ownership while shared preview rendering is in
flight, coalescing replacements to the newest buffer. Return inserts a newline;
Escape or clicking away commits one undo step, as shipping has no Done/Cancel.
Blank new input is discarded and blank existing input removes the layer; after a
failed Begin, Escape retries and a cleared box is dismissed. Save, copy, import and unrelated document actions remain blocked until
the transaction resolves. Begin/update/finish failures keep retryable input, and
close/quit drain accepted work, preserving the latest commit buffer before draft
handling. TextKit line layout approximates CSS line boxes; blend modes and a
draft's own non-bundled font (which falls back to the system face while typing)
remain parity work. Only seeded test drafts carry non-bundled fonts, since neither
shipping nor the native hosts import fonts. Existing inspector styling remains staged outside active composition. Automated macOS
fixtures cover light/dark normal, 760×540 and failure states, but physical macOS
IME, VoiceOver, keyboard layout and mixed-scale acceptance remain unverified.
No host text parity gate is closed.

Both native hosts now accept a tool-rail or Shapes-flyout choice during inline
typing, including while Begin or a preview is rendering. The choice waits for
the latest buffer's existing update/finish transaction before activating the tool;
preview callbacks cannot reselect text afterward. Blank composition still discards,
and text finishing remains one undo step, separate from the next tool's drawing.
Failure retains the editable text and clears the pending tool choice; Escape retry
does not revive that failed choice. Save/copy/import and close/quit gates are unchanged.
The private-X11 Text-input smoke checks one-click Text → Arrow with exact multiline
text at normal size, blank input at minimum size, real Arrow creation and separate
undo steps. The rebuilt base fails at the same Arrow-creation assertion. Existing
outlined/rotated selection, clipboard, blank deletion, draft and quit cases remain
in that smoke. Host regressions exercise a rail click during pending Begin/update,
the latest local text and failed Finish recovery; AppKit also checks blank failed Begin.

| Platform | Inline text tool-switch implementation / verification |
| --- | --- |
| AppKit/macOS | Implemented through the existing text transaction; XCTest regression added, compilation/runtime and physical input unverified in this Linux orb |
| Windows | Implemented through the shared wgpu editor; host regression passes, Windows input/physical acceptance unverified |
| X11 | Rebuilt host exercised on disposable software-rendered X11 in dark/light, normal/minimum; physical input and screen-reader acceptance open |
| Wayland | Implemented through the shared wgpu editor; host regression passes, this slice's compositor and physical input acceptance unverified |

No editor, text/input or cross-platform acceptance gate closes.

The Windows/Linux candidate now connects a multiline on-canvas composing field
to the shared transient text transaction. New placement and existing Text-tool hits
retain a local typing buffer while one worker update fits/renders at a time.
Escape, outside clicks and close finish one undoable edit (shipping has no
Done/Cancel). The box is painted in the layer's transform: bundled face, size,
colour, opacity, plate, padding, alignment and rotation, with the accent outline
`--s-3` outside it, while the session preview omits that layer. Typing refits the
frame before presenting the new glyphs, without waiting for another input event.
Rotated labels rotate their glyphs, plate, selection row highlights and caret;
primary pointer selection maps back into the galley's coordinates. Outlined input paints hollow grayscale strokes
of the actual shaped atlas glyphs, retaining ligatures, fallback, advances and
caret layout. Selection retains its background without restoring glyph fill.
The selection regression checks asymmetric multiline rows at zero, quarter-turn
and positive/negative oblique angles, different canvas scales, and ordinary/outlined
ink. It independently checks the row geometry, exact Copy buffer, clearing the
range and absence of document jobs. Dark/light private-X11 Text-input and font-draft
smokes exercise rotated selection at normal/minimum sizes, Copy, unchanged drafts,
and selected/cleared background pixels. AppKit already rotates its whole text editor
and is unchanged; Windows and Wayland share the wgpu implementation but this slice
has no physical-host verification. No text/input acceptance gate is closed.
The subsequent pointer slice uses egui's public cursor controller for primary
click, Shift-click, double/triple-click and drag selection. An accepted drag keeps
its anchor outside the rotated frame; empty bounding-box corners finish composition
instead of moving the caret. TextEdit retains keyboard/IME/clipboard handling.
Its automatic focus-surrender policy is disabled only during that field's `show`
and immediately restored: the separate pointer response must not collapse a
Shift-click anchor or drop typing delivered with a release. No global input events
are rewritten and no egui fork is added. The regression checks independently
placed multiline mono cursors at zero/quarter-turn/oblique angles and different
canvas scales, forced layout passes, exact Copy ranges, release-frame typing,
unchanged document jobs and restoration of a non-default focus policy. Dark/light
private-X11 font-draft smokes check turned word/drag selection at normal/minimum
sizes and an unchanged draft; the Text-input smoke checks outlined word selection.
AppKit's existing transformed editor is unchanged. Windows and Wayland share the
implementation but physical-host acceptance remains open. Rotated middle-button
placement, native IME candidate placement and physical IME/accessibility still
require follow-up; this does not close the input parity gate.
The IME placement follow-up rotates both field and caret metadata into axis-aligned
bounds about the same frame-centre pivot as the glyphs. It refreshes the caret after
single-pass pointer changes, preserving TextEdit's cursor padding/empty-row fallback,
purpose and composition interruption. Only the current viewport's owning interactive
field can adapt its output; initial focus requests and finishing fields cannot
transform another field's IME metadata. Each layout pass starts with fresh TextEdit
output, so a discarded pass does not rotate the bounds twice.
The pinned egui-winit integration consumes the field rectangle, not the caret
rectangle; OS/compositor policy still places the actual candidate window. Regression
tests use independent closed-form centres/extents for positive/negative quarter turns
and asymmetric oblique angles/scales, a child viewport, single-pass pointer changes,
preedit/commit and multiline refits. Exact composed text, no document jobs, unrelated
password-field output and focused-but-finishing output are checked. AppKit retains
its transformed NSTextView path. Windows, X11 and Wayland share the metadata fix;
physical candidate-window, IME and accessibility acceptance remains open.
The nonprimary placement follow-up maps middle/secondary presses through the same
inverse rotation as primary input. It matches TextEdit's press-time caret/Shift
extension, with only accepted primary gestures arming continued drag selection.
Independent mono cursor offsets and exact Copy ranges cover both buttons at zero,
quarter-turn and oblique angles/scales, ordinary/outlined text and discarded passes.
Dark/light private-X11 font-draft smokes use real middle/secondary presses at
normal/minimum sizes, checking independent selected/unselected row pixels, different
clipboard baselines and byte-identical drafts. Renders were inspected.
No document jobs are produced. AppKit keeps native NSTextView handling; Windows,
X11 and Wayland share the adapter. Linux primary-selection paste remains absent
from the pinned egui-winit integration; placement does not silently paste the
ordinary clipboard. Physical input/IME/accessibility gates remain open.
The PRIMARY follow-up connects Linux on-canvas middle-click paste separately from
egui-winit's ordinary clipboard. A private same-executable helper reads only the
actual window backend's PRIMARY, with Wayland's X11 fallback disabled. One supervisor
owns at most one child and one replaceable latest request. Its absolute two-second
deadline includes queue/drain time; UTF-8 output is capped at 64 KiB without truncation.
arboard's internal read/initialization is not cancellable, so the helper sets a
512 MiB address-space ceiling, disables core dumps and limits CPU time to two
seconds before display access. The memory tuning is verified on these private
fixtures, not every desktop; it is not an exact RSS bound or pre-exec loader sandbox.
Parent death kills the child; cancellation/failure reaps it before another starts.
Delivery belongs to the initiating inline field after caret placement. Input,
selection, composition, widget/native focus, Finish, close and Quit invalidate it;
blur/refocus between redraws cannot revive a result. Failed Quit permits a new
gesture but never an old reply. Only that TextEdit sees one temporary Paste event,
not another field/viewport or a repeated layout pass. Empty boxed-label padding
retains ownership through the middle-button release. Normal Ctrl/Cmd-V and image
clipboard paths are unchanged. Missing PRIMARY/data-control never substitutes
CLIPBOARD or falls back to another display backend.
Private X11/headless-Sway helper checks compare distinct PRIMARY/CLIPBOARD values,
repeat reads, exact UTF-8/byte boundaries, overflow, wrong-parent/backend rejection,
stalled-helper resource limits and parent-death cleanup. Shared UI tests cover
asymmetric caret insertion, rotation, discarded passes, ready-result/input races,
focus/composition/Finish/close/Quit cancellation and padded empty input. Private-X11
dark/light normal/minimum editor smokes verify multiline PRIMARY, one normal
transaction and Undo; renders are inspected. No physical input gate is closed.

| Platform | PRIMARY slice implementation / verification |
| --- | --- |
| AppKit/macOS | Native NSTextView behavior retained; Linux helper/UI path explicitly gated; no physical verification in this orb |
| Windows | Existing clipboard/button behavior retained; Linux PRIMARY path explicitly gated; physical acceptance open |
| X11 | Private real-pointer normal/minimum editor and independent selection-owner checks; physical acceptance open |
| Wayland | Shared inline adapter implemented; private Sway data-control transport exercised; compositor UI, GNOME/KDE and physical acceptance open |

Masks reuse unchanged raster pixels, invalidate changed width/DPI or recycled
atlas coordinates, and retain only the current visible glyph set on layout changes.
The raster stencil is a live-input approximation, not contour-equivalent export;
strokes wider than 24 physical pixels use an eight-line disk approximation, which
softens antialiased edges, and large type still has a noticeable first-render cost.
Saved pixels keep the shared contour renderer.
Empty new text creates nothing; empty existing text removes that layer, and a
cleared box after a failed Begin is dismissed. Quit drains the latest buffer before
draft saving, and failed updates retain it for retry. Output actions cannot publish
unfinished pixels.
Private X11/software-GL exercises are implementation evidence, not Windows,
Wayland, physical input, IME or accessibility acceptance. AppKit composition is a
separate host slice. This does not close screenshot-editor or visual parity.
Next implementation boundary: text and remaining output. The shipping Tauri editor remains the design
reference; this slice does not reproduce its layout or live pixel dragging.

### Recording editor: first wgpu host, not playback parity

History's **Edit recording** resolves the selected artifact through the shared
`RecordingEditorSession`, probes retained media and opens a separate window with a
decoded frame, source-relative scrubbing, numeric trim/crop, custom output size and
a fixed save bar. The wgpu trim row also has graphical start/end grips. Shared
`recording_timeline` geometry preserves the pointer-down offset, waits for three
logical pixels of movement and keeps at least one millisecond selected. Far-out
pointer glitches retain the last accepted sample; valid motion recovers from the
original origin. Release, Escape, lost pointer/focus and layout changes end the
gesture without rolling back staged values. Handles accept focused arrow keys
(1 ms under 60 seconds, otherwise 10 ms) and Page Up/Down (1 second), including
modified keys with the same step as shipping and AppKit. Numeric fields retain
their cursor/selection keys instead of adjusting a previously focused handle. Paused handles
now preview their edge on press, during thresholded dragging and after keyboard
nudges. One active decode and only the latest waiting full edit/export/position
replace a pointer-event backlog. The additive V2 `update_preview_at` accepts that
edit, Save policy, frame and source playhead atomically; V1 remains unchanged.
Older replies can publish accepted pixels but cannot rewind newer range/playhead
intent or end the held gesture. Other edits, track/numeric seek and Save wait for
trim decoding; automatic estimates and compression comparison wait for release.
Failure retains staged values and the accepted still/playhead, drops waiting trim
and ends the gesture. Automatic retry stays suppressed until fresh input.
The UI end remains source duration while decoding uses duration minus one
millisecond. Source previews hold the final decoded frame through MP4/GIF/VFR's
trailing presentation interval, including the uncropped Adjust crop view. Earlier
seeks plus streaming final-frame padding preserve the requested time without a
reverse buffer; cancellation/error leaves the prior destination intact. Encoded
comparison's literal seek/fallback reporting is unchanged. Sparse inputs can need
multiple seeks and a longer lookback; this is not constant-cost EOF decoding.
Recording-editor acceptance stays open.
The private-X11 `--timeline` check samples held green/blue/green pixels before
release, end preview, missing-source gesture teardown/fresh retry, keyboard and
minimum-size input, MP4/GIF duration/colors, unchanged source/History and clean Quit.
The keyboard regression includes modified start/end Arrow and Page input, repeated
Shift presses across decoding and numeric-field focus guards. The existing
`--playing-trim` check also verifies an exact Shift+PageUp change and resumed decoded
pixels without another Play press. Host tests cover the
59,999/60,000 ms step boundary, modifier combinations, distinct adjacent grips,
unfocused input and one-pass consumption without weakening the 1 ms minimum span.

| Platform | Trim keyboard parity implementation / verification |
| --- | --- |
| AppKit/macOS | Existing modifier-independent handle routing retained; source inspected, compilation/runtime and physical input unverified in this Linux orb |
| Windows | Fixed in the shared wgpu editor; host tests pass, Windows input/physical acceptance unverified |
| X11 | Rebuilt host passes paused/playing modified keys, focus guards, failure/retry and MP4/GIF duration/pixels on disposable software-rendered X11 in dark/light; physical input and screen-reader acceptance open |
| Wayland | Fixed in the shared wgpu editor; host tests pass, compositor input and physical acceptance unverified |

No recording-editor, accessibility or cross-platform acceptance gate closes.
The source-crop fixture identifies unfiltered source-seek commands rather than
the old output basename, preserving cancellation coverage with atomic PNG output.
Shared tests cover final-frame pixels for MP4 and a sparse GIF with a 2.5-second
last-frame interval, crop/resize and uncropped EOF, cancellation and immutable media.
Deferred host tests cover older replies, latest intent and estimate/quit ordering.

The playing-trim follow-up reuses that atomic request after the old playback
decoder acknowledges teardown. Only the latest full edit/position can resume;
held pointer gestures and keyboard focus survive. The end grip pauses with Loop
off and wraps to the selected start with Loop on, matching shipping's clock policy.
Sound/Loop selections survive. Pause stays usable while teardown/decode is pending;
focus loss/minimize, Close/Quit and failures retire resume intent but keep staged
edits and the existing unsaved-edit guard. Deferred tests cover ordering, older
replies, pending Pause, failures and held/keyboard resume. Dark/light private-X11
`--playing-trim` tests check held motion, both end policies, MP4 duration/colors,
minimum-size controls, immutable source/History and clean Quit. No parity gate closes.

| Platform | Live trim implementation / verification |
| --- | --- |
| AppKit/macOS | Paused trim verified by [macOS CI](https://github.com/joswayski/captures/actions/runs/37543407724): 587 XCTest cases, one skip, zero failures. Playing-trim/deferred-worker tests added; their execution and physical acceptance remain separate; no local Swift compiler |
| Windows | Implemented through shared wgpu; local shared host tests, no physical Windows execution in this orb |
| X11 | Real private-X11/software-GL paused/playing trim fixtures and ordinary scrub regression in both appearances; physical input/accessibility and mixed-DPI acceptance open |
| Wayland | Implemented through shared wgpu; local shared tests, trim compositor/physical acceptance unverified |

The wgpu track now
displays the shared 12-frame full-source thumbnail strip, center-cropped vertically
to the compact row. Excluded ranges are dimmed and grips retain the same hit regions.
Generation runs once on the serialized worker after open, with independent cancel
and retry; failure leaves editing available. Edits/seek retain the source strip and
never regenerate it or change the accepted preview. Close/quit waits for generation.
Both native hosts now seek throughout a held, paused timeline-track drag rather
than waiting for release. One decode runs at a time; only the latest waiting target
survives, including while a superseded estimate stops. An older result cannot
rewind the requested playhead. Trim/edit/export remain gated until decoding settles;
automatic comparison waits for release. Failure drops queued targets, ends the
gesture and retains the last accepted frame. Scrubbing changes neither dirty state,
source bytes nor History. Paused trim handles use the separate atomic path above;
recording-editor parity remains open.
The `--scrub` private-X11 check asserts red/green/blue decoded pixels before mouseup,
missing-source failure, gesture teardown, fresh-press retry, minimum-size input,
unchanged source/History and clean exit in dark/light, and records the held drag.
Normal/minimum/error renders and the interaction recording were inspected.

The playing-track follow-up preserves Play intent across a timeline seek on both
hosts. The old decoder must acknowledge teardown before seeking; targets coalesce
through both teardown and frame decode, and only the latest accepted result resumes
playback, including while the pointer remains held. Sound and Loop selections stay
unchanged. Release ends the gesture without decoding or restarting again. Explicit
Pause, focus loss/minimize, Close, Quit and playback/seek failure retire resume intent;
late playback frames cannot overwrite a requested target. Failed seeks restore the
accepted still and require a fresh gesture. Trim, numeric seek and other editing/
export controls were gated in this slice; the live-trim follow-ups above now connect
trim handles while paused/playing. Numeric seek and other edit/export controls still
wait for playback to stop.
Deferred-worker tests cover decoder ordering, coalescing, release and terminal paths.
The dark/light `--scrub` fixture also checks a backwards playing seek from green to
red, automatic progression back to green while still held, another held seek to blue
and explicit Pause, with unchanged source/History and clean exit. Its active sequence
is recorded separately from the earlier paused failure/retry sequence.

| Platform | Paused/playing track-seek implementation / verification |
| --- | --- |
| AppKit/macOS | Coalesced C ABI requests and playing-seek XCTest added; prior paused/crop/save/motion regressions passed 582 XCTest cases (one skip) in [macOS CI](https://github.com/joswayski/captures/actions/runs/37490399955); this follow-up's execution and physical acceptance remain separate |
| Windows | Implemented through the same wgpu editor; shared tests pass on Linux, Windows input/render verification remains open |
| X11 | Dark/light private-X11 real input and FFmpeg pixels pass; physical input/accessibility acceptance open |
| Wayland | Implemented through the same wgpu editor; this slice has no compositor input/render verification, physical acceptance open |

The wgpu host also offers Play/Pause through a persistent shared FFmpeg
decoder capped at 30 fps and 1280 × 720. Motion frames retain the accepted spatial
edits but stay separate from session state, dirty identity, estimates and History.
The recording preview's overlay button uses the shared `pause`/`resume` SVG
paths in both native hosts, at 24 px with a 2-unit stroke, matching Tauri.
wgpu no longer draws separate rectangles and a filled triangle; AppKit overrides
the ordinary button's smaller icon size/stroke only for playback. Other controls,
playback state, focus and accessible labels are unchanged. These are opt-in native
controls, not a change to the approved public download or a completed parity gate.
The icon slice's private-X11 dark/light playback checks exercise normal/minimum
windows, pause/resume/EOF, loop, failure/retry, close and immutable accepted export.
Windows and Wayland share this renderer but have no local presentation verification
for the icon slice; AppKit source changes await macOS execution. Physical acceptance
remains open on all four hosts.
Repeated private-X11 debug runs also exposed an intermittent timeout waiting for
Pause after a failed-decoder retry, reproduced both with and without the icon
change. The cause remains open; passing individual playback runs does not close
that recovery acceptance gap.
A single latest-frame slot bounds pending UI work; no timer remains after stop.
Pause retains the last presented source position, EOF replays from accepted trim
start, and failures restore the accepted still. Focus loss/minimize requests Pause;
close cancels and waits for teardown before the normal unsaved-edit confirmation.
Numeric seek/edit/save/estimate remain gated while decoding; the timeline track and
trim handles can supersede playback through the serialized worker. Loop preview defaults off;
it can change while playing without changing accepted edits, estimates or History.
Looping is gapless like shipping's `<video loop>`: one shared playback stream
(`looping_playback`, FFI `playback_open_v3`) serves every lap. While a lap plays it
pre-rolls the next lap's decoders at the accepted trim start, then continues on one
presentation timeline, so the wrap costs one frame interval (about 33 ms at 30 fps,
measured by the shared FFmpeg unit test) instead of a decoder reopen. Video and audio
agree on one continue/stop decision per lap: the flag is read at the lap's video EOF,
or up to about 80 ms (plus device latency) earlier when audio must commit the next
lap to avoid an underrun. Turning Loop off finishes the current lap; a lap that
presented no frame never restarts; Pause, close and failure never restart. Each new
editor defaults to one pass. AppKit's Loop control uses the same stream (see below).
Both hosts implement Sound, which defaults off per editor and can change only when
the worker is idle, not during playback or Pause teardown. Opt-in Sound uses the
shared accepted-mix audio API; silent v1 remains unchanged. One metadata event per
operation reports whether audio is actually enabled. GIF/no-track/muted/zero-gain mixes use silent playback
without a device. Audible MP4 uses the default output device; device failures remain
visible and require an explicit Sound-off retry to play silently. Looped Sound keeps
one output device, ring buffer and audio clock across laps; the next lap's PCM follows
with 4 ms fade-out/fade-in edges at the loop point, so neither an underrun gap nor a
waveform step clicks, and lap lengths (and A/V sync) are unchanged. The private-X11
`--sound` smoke measures consecutive lap onsets on the virtual sink (lap plus gap) and
`--playback` measures the recorded 500 ms trim-end run before a real wrap (locally 0 ms
audio gap; 467–600 ms trim end at the 15 fps capture's resolution). Sound survives edits/Seek/Pause/errors but
does not change edits, estimates, dirty identity, exports or History. Private-X11
checks capture real CPAL output through an isolated PulseAudio sink, not physical
speakers. AppKit host tests exercise the same v2 metadata and lifecycle contract;
physical A/V-sync/device acceptance remains open.
Raw-input tests exercise multi-pass delivery, keyboard focus,
thresholds, cancellation and busy gates; private-X11 tests cover staged values,
thumbnail loading/cancel/failure/retry and temporal pixels, exported duration/colors
and immutable source. Windows presentation and physical macOS/Windows/X11/Wayland
input/accessibility remain unverified; no parity gate closes.
Crop uses source-pixel coordinates. Numeric crop dimensions start
aspect-locked, follow the current crop ratio and fit the remaining source bounds;
unlocking permits independent dimensions, and relocking uses the adjusted ratio.
The wgpu host's explicit **Adjust crop** mode lazily loads a full-source still at
the accepted source position, independently of the accepted cropped/output preview
and paused motion frame. Eight handles and interior move use shared source-pixel
geometry and the current aspect lock; arrows nudge one pixel, Shift ten. Release,
Escape, focus loss and layout changes end the gesture without reverting staged
values. Loading is cancellable/retryable; the still is cached until accepted seek
changes position. Crop gestures apply live when they end while Adjust crop stays on
the cached source frame; **Done cropping** shows the accepted (edited) preview, and
playback is gated during adjustment. This host path
is shared by Windows/X11/Wayland; automated real-media interaction is exercised on
X11, not physical Windows/Wayland acceptance. The AppKit host path is described below.
The bounded crop-accessibility slice names wgpu's painted recording preview viewport
and decoded image and exposes all eight crop handles as numeric sliders on both
hosts. Values describe the source-pixel edge plus the full staged crop. Corners use
their horizontal edge; north/south use their vertical edge, while keyboard arrows
retain both axes. Bounds come from the shared aspect-constrained drag geometry,
including opposite-axis clipping, rather than advertising unreachable source edges.
Increment/decrement nudge one source pixel through that same geometry. Saturated,
clipped, hidden, busy and pending-text controls do not mutate stale crop input.
AppKit actions explicitly intersect the handle frame with the visible crop-canvas
bounds: since macOS 14, a non-clipping view's `visibleRect` may extend outside its
bounds and cannot by itself establish that the handle is reachable.
wgpu also handles standard numeric SetValue requests: AT-SPI Value and Windows
UIA RangeValue use these rather than AccessKit's increment/decrement actions.
Finite requests round and saturate through the same drag geometry, respecting
the current aspect lock; invalid values and unavailable controls are inert.
Source-pixel edge/full-crop text is explicitly published as the node description,
not only a string value that the Unix numeric provider does not expose.
The existing numeric fields remain available; no artificial slider stops are added.
Accepted pixels/edits remain unchanged until
the existing live apply accepts the staged crop, which remains unsaved until Save.

The private eframe wgpu patch initializes AccessKit for secondary windows as well
as History, including immediate, deferred and recreated windows. Creation is hidden
until the adapter is initialized, then follows the original requested visibility;
intentionally hidden windows are not shown. Previously a real
private AT-SPI session registered History but exposed no editor nodes, so tree-only
tests could not establish runtime accessibility. The adapter uses the existing
window-specific action/tree routing and adds no separate accessibility backend.

The public Wayland follow-up drives the real private-Sway host with X11 unset.
All eight handles expose names, source-pixel descriptions, values and ranges;
64 standard Value writes across dark/light and normal/minimum layouts produce the
independently expected staged crops without changing source or History bytes.
The unchanged pre-fix host fails the same procedure because editor nodes are absent.
Window-relative bounds match the painted handles, but screen-relative bounds do
not: AccessKit's current Unix adapter uses a zero window origin when Wayland cannot
provide one. For a client at (80, 83), Crop right reports screen coordinates
(549, 234) rather than (629, 317). Standard Wayland provides no compositor-independent
global window position; do not substitute Sway test IPC coordinates in production.
This leaves global bounds, physical screen-reader and broader compositor acceptance
open despite working numeric Value transport.

| Platform | Recording crop accessibility implementation / verification |
| --- | --- |
| AppKit/macOS | NSAccessibility numeric values/bounds and increment/decrement implemented; observable editor-control XCTest regression added; compilation/runtime and VoiceOver unavailable in the Linux orb |
| Windows | Shared wgpu/AccessKit secondary-window adapter and numeric SetValue implementation; Linux-hosted regressions only, Windows runtime/Narrator acceptance unverified |
| X11 | Real private AT-SPI MP4/GIF/large-source normal/minimum/scrolled matrix passes 36 cases and 218 Value writes with exact staged geometry and unchanged source/History; existing dark/light graphical crop checks pass; physical Orca acceptance unverified |
| Wayland | Six private-Sway lifecycle cases and 64 public AT-SPI Value writes pass; window-relative handle bounds verified, global screen bounds unsupported by the current adapter; physical Orca, GNOME/KDE and mixed-DPI acceptance open |

This slice closes no platform or recording-editor parity gate and changes no
update/install orchestration, installed profile, release channel or renderer cutover.
Typed dimensions commit on Enter/focus loss so partial input does not change the
ratio. The lock is an input preference, not an export edit. Custom output width/height
remain independent (no output aspect lock). Original, 1080p maximum and 720p maximum presets
reuse shared `MaxResolution::constrain`: cap height without upscaling, preserve
the current crop's aspect ratio and round to even pixels. Presets stay selected
after edits and seeks so later crop changes recompute the dimensions; Custom overrides
the preset and disabling Custom restores it. These values apply live together with
format/quality and preview the accepted export configuration.
Shared GIF encoding honors both explicit dimensions, including square-pixel aspect and proportional
size-budget retries, instead of silently ignoring output height. Re-encoded MP4 on
Windows/Linux fits within 3840 × 2160 (portrait: 2160 × 3840); format-aware preview
now reflects that cap without applying it to Preserve copy/remux or GIF paths.
The accepted format/quality and frame dimensions appear beside the preview.
Both native recording previews have display-only **Fit / 100%**. Fit retains their
existing scaling; 100% maps each decoded pixel to one logical screen point and
scrolls overflowing pixels inside the preview. Smaller images stay centered.
This applies to accepted, motion and crop-source frames without media I/O, edits,
estimate invalidation or History changes. Edits and seeks retain the mode; another item
defaults to Fit. Crop gestures use the scrolled image rectangle and end on scroll,
scale or layout changes. Motion remains capped at 1280 × 720 regardless of display
scale. Physical AppKit input/accessibility and Windows/Wayland/mixed-DPI acceptance
are still open.
Available system/microphone tracks have 0–200% volume, an include (unmute) checkbox
per track and a Convert to mono control. Availability comes from the accepted session's trusted audio
identity, not caller-provided track flags. Audio stages with geometry/format and
uses the same live-edit/save/dirty guards; failed updates preserve staged controls
and accepted output state. Accepted audio also feeds opt-in Sound preview. GIF replaces
the audio rows with the shipping note while keeping settings for a later MP4 export.
No-track recordings show no Audio card. Private X11 smoke uses
distinct stereo tones in a retained playback mix plus separate system/mic tracks,
then measures decoded export frequencies/amplitudes, mono channel count, mute,
GIF silence, restored MP4 settings and History audio identity.
Both native hosts offer 8/10/12/15/20/24/30 GIF FPS (default 15), applied live
through the accepted export boundary. It participates in save,
playback, estimate and dirty guards, survives an MP4 roundtrip without modifying
MP4 cadence, and resets for a new item. A failed live edit retains both the accepted
frame and the staged correction, and is not retried until edited again. Private X11 light/dark coverage exports 24 and
72 frames over the same three-second source at 8 and 24 FPS, checks duration,
dimensions, colors, source/History immutability, failure/retry and minimum layout.
AppKit real-media coverage exercises the same asymmetric trim at both cadences;
physical macOS/Windows/Wayland acceptance remains open.
Both native hosts offer shipping-compatible GIF maximum widths of
320/480/640/800/1200 pixels (default 800). The cap applies after crop and
preset/custom output sizing, never upscales, and always recomputes from the
independently retained MP4 base instead of compounding an accepted GIF reduction.
Live-edit/save/seek/failure/dirty/new-item behavior stays on the existing boundary.
Private X11 light/dark coverage saves 800/1200/320 px GIFs from a 1600×900 source,
restores 1600×900 MP4, and checks source/History immutability. AppKit CI exercises
the same sizing lifecycle and real GIF dimensions. Physical acceptance remains open.
Both native hosts map their GIF quality choice to the shipping palette
limits: Tiny 64, Smaller 96, Balanced 128 and High/Highest/Preserve 256 colors. No separate
palette control is added. Maximum uses the remembered quality for the palette while
forcing Preserve export quality; MP4 omits the GIF field without losing the choice.
Private X11 exports a high-color source at Tiny and High and checks decoded colors,
live-edit/save gating and source/History immutability. AppKit CI distinguishes 64- and
256-color saved GIFs while retaining the high-color edit-preview pixels, including
a failed live edit and accepted preview/save identity. Physical macOS/Windows/Wayland
verification remains open.
Format/quality edits apply live alongside geometric edits and gate save and seek
until their preview decodes; failed updates retain all accepted state and preserve
staged values for correction.
Save uses the accepted configuration, and format/quality-only changes require
save or explicit discard. Both native hosts' **Maximum file size** controls accept a decimal
KB/MB/GB cap of at least 100000 bytes through the shared v2 `save_export` contract.
Maximum mode uses Preserve quality, shows the typed cap (or shipping's "—" while it
is invalid) instead of sampling an estimate, and keeps the previous quality
preference for leaving maximum mode.
Changing units preserves whole bytes; invalid/partial input never applies and gates playback,
seek and save. Budget-only changes participate in accepted/dirty identity.
Still and motion previews use the budget-free `preview_export`; a visible warning
explains that fitting retries may lower resolution, cadence or audio quality.
Failed/cancelled/unattainable saves leave source, accepted state and History intact.
Private X11 covers capped MP4, a real GIF retry with different saved dimensions,
unattainable export and light/dark normal/minimum controls. AppKit CI covers the
same accepted-save lifecycle, real capped outputs and native rendered states;
physical macOS/Windows/Wayland acceptance remains open and no parity gate closes.
**Live edits.** As in shipping, there is no **Apply edits** button: trim, crop,
resize, format, quality, GIF and audio edits take effect as they are made. Shipping
renders edits on a live `<video>`; natively the edited preview decodes on the
serialized worker once staged values settle for the shared
`recording_editor_ui::LIVE_APPLY_DELAY_MS` (250 ms): after a drag or held pointer is
released, and after typed values commit on Return or focus loss. The existing guards
remain: edits wait for decoding, encoding and playback, invalid values never apply,
and a failed edit keeps the accepted frame and the staged correction without
retrying until the user edits again. Pending edits gate seek, playback and Save
until the preview decodes. Accepted-versus-saved dirty state, History and the
close/quit discard guard are unchanged.
**Est. size** is automatic, as in shipping: the shared Tauri estimator runs on the
accepted edit/export configuration `recording_editor_ui::ESTIMATE_DEBOUNCE_MS`
(600 ms, shipping's debounce) after the accepted settings settle, once per identity,
on the serialized worker. There is no **Estimate size** button and no Cancel for it:
newer edits, Save, Play, Seek, source crop, thumbnails and close supersede and cancel
a running estimate, which then runs again for the new settings. Copied bytes and
fully encoded short ranges report exact byte counts; longer sampled ranges and
audio-only Preserve changes are marked approximate. Shipping's labels come from
`captures_app::recording_editor_ui::estimate`: "Estimating…" before the first
value, the previous value (muted, without a percentage) while a newer estimate is
pending, "—" for failures (no error message), WebM and an invalid Maximum, and
"≤ <cap>" for a valid typed Maximum. Estimation creates no History entry and never
marks unsaved edits as saved. No estimate promises a byte budget. Both native hosts
display nonzero percentage change versus immutable source bytes beside an estimate,
preserving exact/approximate meaning. They follow shipping rounding (including
negative half ties), hide unknown/zero baselines and rounded-zero deltas, and
suppress the percentage while pending, failed, WebM or Maximum. Seek (including
failure) retains the result; new items reset it. wgpu unit tests and AppKit CI cover
the debounce, supersession, pending, failure and cap states; the private X11 smoke
checks automatic sampled/exact labels at normal and minimum sizes without publishing
an estimate to History. Physical macOS/Windows/Wayland acceptance remains open.
Close/quit waits for accepted work, as with export.
The shared recording comparison ABI retains independent before/after frames from
a read-only encoding sample at the accepted source-relative position. As in
shipping, both native editors show the comparison automatically while Compress or
Maximum is accepted and playback is paused on the accepted still: 350 ms after the
accepted identity settles they encode a sample on their serialized workers and
draw `captures_app::compression_compare`'s split (Before/After size badges with
"% smaller", a draggable handle and **Hide**; **Show before / after** in Save quality
brings it back). Cancellation and failures stay in the comparison frame and are not
retried until Hide/Show or a new accepted identity. A paused transient playback
frame never selects the comparison frame. Generation, cancellation,
accepted revision, position and preview export guard delivery. Staging, playback,
crop, seek, new item and close discard comparison without changing accepted edits,
dirty state or History. Both hosts' splits take pointer dragging and the shipping
range keys, and Preserve recentres them. Maximum displays the budget-free first
attempt and warns that final capped-save pixels can differ. Requested/fallback seek positions are not decoded
PTS; output cadence can select neighboring frames. Physical macOS, Windows and
Wayland input, accessibility and mixed-DPI acceptance remain open.
Both hosts now render the shipping editor's page: an **Edit recording** (or **Edit
GIF**) header with the dropped-frames caution when the source lost frames, a Preview card whose toolbar holds Sound, **Loop preview** and a
Fit | 100% segment above a sunken viewport with an accent overlay Play/Pause circle,
then a timeline card (range summary, "… selected", filmstrip with dimmed exclusions,
accent grips and a playhead; clicking the track seeks; Start/End fields, **Reset trim**
and the position control), **GIF settings** (Frame rate, Maximum width), **Crop & size**
(X/Y/Width/Height, Lock aspect ratio, Adjust crop, **Output resolution** with
"Original — W × H", 1080p/720p maximum and Custom), **Save quality** (Quality mode:
Preserve quality, Compress or Maximum file size; the Tiny/Smaller/Balanced/High/Highest
preset; Est. size with a green/red delta pill) and **Audio** (System audio/Microphone
checkboxes that include a track, 0–200% volume, Convert to mono; GIF output shows only
"GIFs do not include recorded audio."). The fixed save footer has Filename, "Saving to
<folder>" with **Change…** (a folder picker), the filename field with its attached
.mp4/.gif/.webm format, the status line, a thin progress bar, a Cancel named for the
running operation, **Show in Folder** after a successful save, a **Save as new file**
switch and **Save**. Shipping copy and formatting come from
`captures_app::recording_editor_ui` (AppKit: `captures_recording_editor_ui_v1`): titles,
`formatEditorTime`, trim summary, `formatFileSize`, the Est. size states and delta,
the dropped-frames warning (from the snapshot's additive `dropped_frames`),
stage labels, saved messages, filename validation and every menu's labels and
descriptions. As in shipping, Preserve quality is offered only for MP4: choosing GIF
moves Preserve to Compress at the remembered preset (Highest by default), while an
accepted Preserve GIF keeps showing its mode. WebM hides Preserve and the Audio card
as shipping does.
**Save** follows shipping's semantics. The footer starts on the original's folder
and filename (shipping `recordingUserFacingDefaults`: the permanent save, never
private recovery media; a History-only recording is named
`Captures_YYYY-MM-DD_HH-MM-SS_mmm` from its capture time). With **Save as new file**
off, Save overwrites the original and its History item at once, without a
confirmation. Turning the switch on names the copy `<original>-edited` (shipping
`recordingEditedFileStem`) while the name and folder are still the original's, and
turning it off restores the original name. Choosing another format turns it on and
names an `-edited` file beside the original. Natively the switch is also locked on,
with the `-edited` name, when the source has no replaceable original (a reference or
a History-only recording): shipping would overwrite that file or promote recovery
media, which the shared native replacement does not do. After a successful save,
Save stays disabled until an edit, the name, folder, format or switch changes, as
shipping's `alreadySaved` does; the saved toast (`Video saved — <size>.`) and
**Show in Folder** follow both copies and replacements.
**WebM** is offered as in shipping. Shipping's bundled FFmpeg has no libvpx, so its
WebM export fails; natively the accepted preview keeps the MP4 settings, Est. size
shows shipping's "—", the comparison is hidden, and Save shows shipping's error
("media processing failed: WebM export is not available in the bundled media
tools", `recording_editor_ui::WEBM_EXPORT_ERROR`) without encoding.
Deliberate native differences remain: the edited preview decodes after a short
settle delay rather than on a live `<video>`, and wgpu keeps a Position (ms) field
with Seek. AppKit, like shipping, seeks only from the timeline track.
Physical audio playback acceptance remains open.
One worker serializes media operations; failed seek/edit preserves the accepted
frame, and values that have not applied yet gate scrubbing/export. Failed edits keep
the staged values available for correction. MP4/GIF Save new copy uses
shared encoding, reports progress and accepts independent cancellation. It never
replaces an existing file or the original History artifact. Post-publication
History failure reports the successfully saved path rather than inviting re-export.
Both native editors honor the edited filename and chosen folder for **Save** with
**Save as new file** off, without a confirmation, as shipping does. Same-format
MP4/GIF saves retain the History ID and creation time. Saving to the accepted
permanent path replaces it; a different destination must be absent and leaves the
previous permanent file intact. Success adopts the new original path and its
filename/folder baseline for subsequent Save and `-edited` suggestions.
Saved-path/format UI hints are not eligibility proofs:
shared Rust verifies matching regular permanent and private recovery files and
source identity. Serialized work reports progress and accepts cancellation during
preparation; committed success can follow a late cancellation. Success rebases the
accepted position/edit/export, clears source-dependent frames, comparison,
estimate and thumbnails, regenerates thumbnails, and reloads the existing History
item. Ordinary failure preserves accepted state for retry; a `requires_reopen`
failure disables media until close/reopen. Physical acceptance remains open.
Close blocks accepted work; unsaved edits require explicit discard, and normal quit
is refused until they are saved or closed. Like shipping, the recording editor keeps no
edit drafts; shipping's `RecordingDraftManifest` is capture recovery, which both hosts have.
Both native workbenches list interrupted native capture bundles in a bounded History
section separate from artifact rows. Recover/Discard use the shared per-root lease,
expected identity, serialized worker, and an inline **Discard permanently?**
confirmation on the row (the second press discards; Escape disarms), replacing the
earlier modal.
Unavailable or corrupt entries are read-only; cancellable preparation leaves the
bundle intact and late cancellation cannot hide committed success. Recovery refreshes
History and opens the recovered recording only if selection is still current. Terminal
recording sessions retire before listing or preparing another take, releasing the
lease without discarding retained media. Quit waits for recovery/discard to finish.
This is limited to isolated native development roots: no installed-data migration
or Tauri recovery change. Linux X11/software-GL input verifies real media,
confirmation/cancel and History publication failure/retry. Windows shares that host
code; physical Windows and Wayland runtime/input/accessibility remain unverified.
AppKit CI covers lifecycle and rendered fixtures; physical acceptance remains open.
No parity gate is closed.
The shared Replace original operation requires a regular permanent MP4/GIF outside
History with byte-identical private recovery. It stages edited media, publishes the
permanent path atomically (no-clobber for a different destination), then updates
History. A History failure restores an in-place save from intact recovery or removes
only an unchanged owned relocated publication; unsafe compensation requires reopening.
The read-only original-save-path accessor supplies the accepted session's path
for host eligibility hints; it does not claim replacement eligibility or alter v1/v2
snapshots, and publication revalidates the opened metadata and file identity.
The old recovery bytes remain available during publication, but the two directories
are not crash/power-loss atomic: a process kill can leave new permanent media with
old or hidden History. History-only and reference-only recordings are unsupported.
Shipping's recording editor has no edit drafts or undo, so neither is a parity gap.

Windows replacement staging now opens the completed private media file with
write access before `sync_all`: Windows `FlushFileBuffers` rejects a read-only
handle with Access denied. No truncation, publication or compensation policy
changes. Windows-GNU/Wine worker validation reproduced the failure, then passed
MP4/GIF copy, cancelled-copy, replacement, recovery-byte equality and close
with the access fix. This is not real-PC acceptance. Linux workspace media tests
also pass; macOS and physical Windows/X11/Wayland verification remain open.

Save-location slice status: shared Rust and the additive
`captures_recording_editor_replace_original_v2` ABI connect AppKit and the shared
Windows/X11/Wayland host. Private X11 dark/light input checks cover a real rfd folder
request with a disposable portal response, Unicode rename, collision refusal,
original-file preservation, same-ID rebase, repeat Save and normal/minimum renders.
Shared regressions cover a destination created during encoding, cancellation,
History failure/owned-output cleanup and uppercase extensions. AppKit has host and
real-bridge XCTest coverage, but this slice has not run on macOS, Windows or Wayland;
physical dialogs/input/accessibility remain unverified. No parity gate closes.

Platform status: shared Rust/C ABI is connected to both hosts. The first AppKit
slice opens recordings from History in a separate native window with retained
decoded frames, source-relative seek, numeric trim, MP4/GIF/WebM format and quality,
automatic size estimation, progress/cancel, collision-safe Save new copy and dirty close/quit
guards. AppKit's graphical trim handles use the shared allocation-free geometry and
only stage the existing numeric values; pointer movement never seeks or decodes, the
edit applies live once the drag ends, and estimate/save gating is unchanged. AppKit now also stages independent volume
and mute for trusted system/microphone tracks plus mono output in that same atomic
live-edit flow. GIF disables audio controls while retaining MP4 values, and the decoded
frame preview remains explicitly silent. AppKit also stages source-relative numeric
crop and Original/1080p/720p or independent custom output dimensions through the
same atomic live-edit flow. Aspect-locked crop dimensions and resolution presets use the
shared allocation-free geometry; the lock remains UI-only, and Original omits explicit
output dimensions. AppKit's trim row also shows the shared fixed 12-frame full-source
thumbnail strip. Generation runs once after open on the serialized worker, is retained
separately from accepted edited frames, and has independent loading, cancel, failure
and retry states; failure leaves the rest of editing available, while accepted work
keeps the existing close/quit gate. Seeking and applying edits do not regenerate the
strip or turn thumbnail clicks into a new seek gesture. AppKit also provides
Play/Pause of the accepted trim and spatial edits, with accepted-mix Sound on by
default like the shipping unmuted `<video>`; a speaker icon mutes or unmutes preview
playback (restarting the stream at the same frame while playing) and the ↻ Loop preview
pill turns looping on or off. A transient Loop control can
repeat nonempty trims without changing accepted edits, exports or dirty identity. It
passes a shared Rust Loop flag to the gapless `playback_open_v3` stream, so laps keep
their decoders pre-rolled and one audio device; no Swift toolchain verified this slice.
Persistent bounded FFmpeg playback delivers retained latest frames and a source-relative playhead without
mutating the accepted frame/position, dirty state, History or source. Pause, focus loss,
minimize, close, item switching and quit retain cancellation through decoder teardown;
errors restore the accepted still preview. AppKit's **Adjust crop** mode lazily decodes
and caches one immutable full-source frame at the accepted source position. Eight
resize handles and interior movement call the shared source-pixel crop geometry and
stage the existing numeric fields without per-pointer decoding or publication. The
overlay maps top-down source coordinates through letterboxing in AppKit's flipped view;
crop gestures apply live when they end while the source frame stays shown, and Done
shows the accepted (edited) preview. Source loading has the existing serialized cancel, close,
item-generation and retry guards. Sound-selected GIF/no-track/inaudible mixes stay
silent without opening a device; default-device failures remain visible for retry.
Its display-only Fit/100% control uses the currently decoded accepted, motion or
crop-source frame without a new decode. At 100%, one decoded pixel occupies one
logical point inside a bounded two-axis native scroll view; smaller frames remain
centered. Edits, Seek, Pause and frame delivery retain the item-local mode, while a
new History item defaults to Fit. Scrolling, scale changes and layout changes end an
active crop gesture, and crop mapping uses the exact scrolled image rectangle.
Windows/X11 implement the same edit controls through wgpu; private X11/software-GL
exercises provide implementation evidence only. Windows and Wayland presentation,
physical macOS input, accessibility, playback audio, physical audio output, draft
restoration and physical original-replacement verification remain open. No
recording-editor or cross-platform parity gate closes.

Unsigned native development packages can now include the existing target-suffixed
FFmpeg/FFprobe sidecars with their corresponding source archive, signature,
configuration and FFmpeg/OpenH264 licenses. `package.py --media-target` validates
the target and complete inputs before staging; it neither builds/downloads tools
nor installs or registers the app. wgpu recording, recovery and editing now use
AppKit's override → bundle → checkout → PATH lookup order. Missing tools retain
the existing worker verification/error path. This connects development packaging,
not signed distribution, updater integration, installed migration or physical
macOS/Windows/Wayland playback/audio acceptance.

### Update notice surface: stub status source, no updater

Both native hosts now render the shipping update notice: a solid
`--surface-raised` card in a transparent, always-on-top window with a CSS-style
triangle caret toward the tray/menu-bar icon. Shared Rust owns everything both
hosts show. `captures_app::update_notice` ports the Tauri status model, the release
note parser, stacked notes with PR links, size formatting, per-state copy, card
heights and Escape blocking. `captures_app::tray_notice` ports the tray placement,
including caret edge/offset and fallbacks. AppKit reaches both through
`captures_update_notice_request_v1`. The covered states are Update available
(stacked or single notes, Hide / What’s new, Update now or View release,
open-captures warning), Downloading with progress, the restart countdown
("Updated" / "Reopening in N seconds…"), Update failed with Try again and the
download-page link, Checking and Up to date. Escape and Later/Close dismiss unless
the notice is busy. Hide / What’s new writes `show_update_changelog`.

**There is no native updater.** The notice is reachable only from workbench
fixtures (`--scene update --update-state …`), driven by a deterministic stub that
simulates install progress and the restart countdown. The stub never downloads,
verifies, installs or relaunches. Pull request, release and download links are
reported as fixture events, not opened. The tray/menu bar has no Check for
Updates item, and Preferences keeps its disabled placeholder. Signed updates,
installers and rollback remain distribution work. Private X11 checks
(`apps/native/x11_update_notice_smoke.py`) cover rendering, resizing and fixture
input. AppKit has XCTest coverage and compiles in macOS CI only. macOS, Windows
and Wayland presentation, placement at a real tray icon, focus and accessibility
are unverified. The Notices/updates gate stays open.

### Incremental native acquisition: per-file patches connected, release tooling unwired

**Owner requirement (November 2026): every native update downloads only a
diff, never the whole app again.** This is a gate for the signed native
installer and updater, not an optimisation. Status against it:

- Done: the base is the installed build by default. The shared updater derives
  the running package root from its executable path (`captures-native`,
  `CapturesNative.exe`, or the `.app` inside the package), and the
  stopped-development helper uses the package it replaces. Hosts need no flag;
  `--native-update-base-archive` stays only as a diagnostic override.
- Done: patches diff each uncompressed file against the installed app, as
  Caper's live updater does (joswayski/caper `apps/native/updater/src/delta.rs`,
  `docs/media.md` "Desktop patch updates"). Each file is copied, rebuilt with
  bsdiff or carried whole, and every installed file read and every staged
  entry is verified against signed hashes. Whole-archive BSDIFF40 is gone.
- Done in the client and offline generator: patches not strictly smaller than
  half the full archive are ignored by clients and reported as not listable.
- Done as tooling, not wired into a workflow: release tooling generates patches
  from the six newest retained builds of each target, kept in a draft
  `native-update-bases` release, and a patch failure never fails a release
  (ported from Caper's `scripts/native_update_patches.py` and
  `scripts/native-update-retain.sh`). `scripts/native-update-patches.mjs
  generate` runs `native_update_patch` from each retained base
  (`<version>--<target>.<tar.gz|zip>`) to the target's new full archive, checks
  each descriptor against the manifest artifact and the patch file, warns about
  and drops failing or not-worthwhile patches, lists the rest newest first as
  `delta`, keeps the manifest within 128 KiB by dropping the oldest offers
  across targets (failing only if it is still over with none), and removes
  unlisted patch files. It never signs; the existing signer signs the bytes it
  writes. `scripts/native-update-retain.sh download` fetches the bases (a
  missing release is a warning); `retain`, after the signed manifest is live,
  uploads each artifact (checked against its size and SHA-256), prunes each
  target to its newest six builds and, with `RELEASE_TAG`, deletes patches the
  manifest no longer lists. `--dry-run` runs only read-only `gh` calls.
  `scripts/native-update-patches.test.mjs` covers selection, dropping, the
  budget, the descriptor shape and a dry run; with
  `CAPTURES_NATIVE_PATCH_E2E=1` it builds the generator, patches synthetic
  `package.py` archives and, given `CAPTURES_NATIVE_DELTA_PROBE` and
  `CAPTURES_NATIVE_DELTA_SIGNING_TEST`, stages the newest patch through
  `native_delta_smoke.py`. Nothing runs it in `release.yml` while native
  publication is withdrawn ([releases](releases.md#native-packaging-and-recovery));
  wiring it in waits for that cutover, which also needs Win32 and GTK packages
  built and published per target.
- Done in the format: the signed manifest keeps each full archive and lists
  patches per platform; clients fall back to the full archive only when no
  patch applies. The manifest stays under 128 KiB (the API and `preview.rs`
  reject 256 KiB): offers add about 250 bytes each, clients read at most 16 per
  artifact, and the oldest changelog entries are dropped as
  `scripts/preview-changelog.mjs` does since 7663c8e.
- Open: Win32 and GTK get the same updater. Today only the wgpu and AppKit
  hosts expose acquisition; both get per-file patches through the shared code.

The Tauri app's updater cannot apply patches, and the installed native
release channel (`updater/preview.rs`, which reads the Tauri-compatible
`latest.json`) does not read them yet, so this applies to the native development
channel today. No native build is published yet, so release patches start with
the first native publication that runs the tooling above.

`captures_app::updater::patch` implements the format. Schema-2 artifacts may carry
`"delta": {"format": "capturespatch1", "patches": [{base_version, url, size,
sha256}]}`, signed with the rest of the manifest. Clients that predate per-file
patches cannot parse that descriptor (their legacy reader denies unknown fields)
and keep using the full artifact; legacy `bsdiff40` descriptors are now likewise
ignored, and schema 1 stays full-only. A patch file is `CAPTURESPATCH1\n`, a
little-endian u32 header length, a JSON header (target, base and new version,
package folder, and every directory and file with size, SHA-256 and execute bit)
and data. File sources are `copy` (an installed path with the same bytes),
`bsdiff` (bzip2 BSDIFF40 from the installed file at a path, pinned by its size and
SHA-256) or `whole` (bzip2). Native packages hold no links, so neither patches nor
installed bases may use them.

The client verifies the patch's signed size/SHA-256, checks the header against the
signed target/version and the running version, validates every path, entry count,
size and data range with staging's own extraction rules, and bounds BSDIFF40
header/control records before decoding. It rebuilds into the private stage through
a bounded, cancellable, hashing writer, hashing every installed file it reads, then
rereads the stage and requires exactly the listed entries and bytes, with full
staging's private modes, before the usual package validation. Replacement rebuilds a
fresh copy from the retained patch and the still-installed package rather than
trusting exposed paths; replacement/health/rollback are otherwise unchanged. Any
failure except cancellation falls back to the full artifact in the same attempt.
Signature failure never fetches anything; cancellation never falls back. Download
byte totals report the patch size and reset to the full size on fallback.

Tests rebuild an asymmetric tree (changed, unchanged, moved, new and removed files,
a gained execute bit, an empty folder) and compare it with the target, including
Unix modes; refuse changed, missing and linked installed files; reject bad magic,
header lengths and limits, truncated data, out-of-range and overflowing offsets,
wrong schema/target/versions, unknown fields, link entries, unsafe or
case-colliding paths and unsafe base paths; select only offers from the running
version that are smaller than half the full artifact; and bound BSDIFF40 controls
and output. Signed loopback tests stage real-packager archives for all four targets
from an installed package without requesting the full artifact, byte- and
mode-identical to full staging; fall back with a byte-total reset for a tampered
patch, a changed installed file and a truncated signed patch; use only the full
artifact for no-saving, other-version, legacy-schema, legacy-`bsdiff40`, absent and
missing installed packages; honour the base-archive override; never fall back after
cancellation; never bypass full authentication; and replace the installed package
from a patched stage with rollback still restoring it. These portable layouts do
not verify hosts. The offline `native_update_patch` generator writes a patch only
after rebuilding the target exactly as a client does and prints an unsigned
descriptor; it never overwrites, signs, publishes or installs.

`native_delta_smoke.py` verifies explicitly supplied built archives using fresh
in-memory test keys and loopback only: valid patch from the unpacked installed
package, base-archive override, tampered patch, wrong installed file, no-saving
patch dropped, no installed package, legacy metadata, signature tampering and
tampered full fallback. Source archives, installed files and pre-existing scratch
data stay unchanged; all probe-owned storage is removed. Optional private-X11 input
exercises the real worker's patch/full progress, temporary verification and Ctrl+Q
cleanup, not simulated install/restart.

| Platform | Implementation / current verification |
| --- | --- |
| AppKit/macOS | Shared per-file acquisition reached through the existing FFI; installed base derived from the bundle executable; portable ARM64/x64 ZIP rebuild/staging tested on Linux; Swift tests, built archives and macOS runtime unverified |
| Windows/wgpu | Shared per-file acquisition; portable Windows ZIP rebuild/staging tested on Linux; Windows runtime and built archives unverified |
| X11/wgpu | Portable Linux tar rebuild/staging and host replacement/recovery from a patched stage tested; the per-file smoke has not yet been rerun against built archives or private X11 |
| Wayland/wgpu | Same Linux artifact/shared acquisition; no live Wayland incremental runtime verification; physical acceptance open |

The earlier archive-level BSDIFF40 path, measured in October 2026 on unoptimized
Linux development archives, saved only 18.76% (72,698,750-byte full archive,
59,059,418-byte patch; 109.16 s / 545,624 KiB to generate), because compressed
archives diff poorly. Per-file patch sizes and costs for built archives on every
platform remain to be measured.

Production distribution, signing, the retained-base release tooling, installed-data
migration, automatic installed Settings restoration, physical/accessibility/
mixed-DPI/renderer acceptance and Tauri cutover remain separate open gates. No
production channel, GUI installer, installed-profile writes or shipping Tauri
updater changes.

### Signed native update acquisition: backend and opt-in diagnostic only

Shared `captures_app::updater` now authenticates byte-exact Minisign v1 manifests,
selects the matching native development identity/renderer/platform, rejects equal
or older semantic versions and verifies streamed artifact size/SHA-256 in private
temporary files. Signature, metadata and download limits, HTTPS/redirect policy,
progress, cancellation and failed-download cleanup are covered by real signatures
and loopback tests. `native_update_probe` can check or verify a supplied development
endpoint without a window, installation or relaunch. No production key/endpoint
is configured and no release/service is activated. The existing update-notice
source remains a fixture; Preferences and tray checks require the explicit
development configuration described below.
[Protocol and diagnostic usage](../apps/native/README.md#native-update-acquisition-diagnostic)
describe the limits, including I/O-boundary cancellation and its request timeout.

| Platform | Acquisition slice implementation / verification |
| --- | --- |
| AppKit/macOS | Shared Rust backend accepts ARM64/x64 AppKit identity; dedicated Rust fixture tests added to macOS CI; native UI/installer integration and physical verification open |
| Windows | Same Rust backend and host-target diagnostic; fixture tests added to Windows CI; installer/relaunch and physical verification open |
| X11 | Rust signature, target/version, byte-exact download, cancellation and cleanup tests run in Linux orb; no GUI/capture changes |
| Wayland | Same backend has no X11/window dependency; no compositor-specific behavior added or accepted |

This is acquisition, not a complete updater. Temporary archive staging is described
below; native installation/relaunch, signed channel publication, freshness/rollback
policy, installed-data migration and end-to-end cross-platform acceptance remain open.

### Signed native development checks in Preferences and the tray

Both hosts now connect an opt-in, read-only metadata worker to Preferences and
the tray/menu-bar Check for Updates action. An explicit endpoint, pinned public
key file and current semantic version are required together, with plain `--live`
and absolute development settings/History paths. Default, fixture and health
launches remain disconnected. Construction/idle have no HTTP requests; only
explicit Check fetches metadata/signature. Shared identity, renderer, target,
signature and version policy is unchanged.

Checking, Available, Up to date and retryable errors use one shared presentation.
The worker retains state across Preferences closure, refuses overlapping work
and cancels/joins on termination without publishing a late response. AppKit polls
only while busy and refreshes just the Updates card, preserving other controls.
wgpu publishes on root wakes, including when Preferences is closed. No native UI
downloads, installs, launches a replacement or activates a channel.

| Platform | Check-only UI implementation / verification |
| --- | --- |
| AppKit/macOS | Opaque Rust worker, busy-only model, Preferences/tray wiring and lifecycle implemented; C ABI and XCTest regressions included; host execution/physical acceptance pending |
| Windows | Same shared worker, explicit CLI and wgpu Preferences/tray wiring implemented; portable options/host regressions included; Windows execution/physical acceptance pending |
| X11 | Shared Rust/C ABI and wgpu regressions pass; real software-rendered dark/normal and light/minimum input verifies idle, held checking, signed available/up-to-date, signature failure/retry and pending-HTTP clean quit, with settings byte-exact and no artifact requests; inspected renders |
| Wayland | Same shared worker and wgpu UI; existing no-remap capture guard preserved; live compositor/physical acceptance unverified for this slice |

[Invocation and limits](../apps/native/README.md#native-preferences-update-checks)
remain development-only. This does not close signed installation, distribution,
physical parity or the Notices/updates acceptance gate. Tauri still ships.

### Native notices from signed development checks

Both hosts now drive their update notice from the real metadata worker, sharing
signed release-note parsing/layout and explicit development-only copy. No idle
notice or automatic check is created. Check again/Try again route to that worker;
no live action can enter the fixture download/restart simulation or offer a
shipping download fallback. Explicit release-note PR links open the browser;
fixture links remain inert.

A per-check generation, not the result/status, controls reveal: dismissing during
Checking keeps completion hidden, while the next explicit Check reopens it.
Hide/What's new follows and persists the existing changelog preference. Capture,
setup and permission UI suspend presentation without discarding pending state.
AppKit uses the real status-item frame and restyles the card with appearance;
wgpu uses no-tray fallback placement, never a fabricated tray rectangle, and
includes live notices in the Windows tray-click dismissal policy.

| Platform | Signed notice implementation / verification |
| --- | --- |
| AppKit/macOS | Rust/C ABI source, AppKit model/controller/tray anchor and lifecycle implemented; XCTest dismissal/source-isolation/link-routing regression added; this slice's host execution/physical acceptance pending. The preceding check slice passes macOS CI (574 XCTest cases, six existing skips, no failures) and development packaging |
| Windows | Same shared source, wgpu notice/action routing and tray dismissal implemented; portable regressions pass; this slice's Windows execution/physical acceptance pending |
| X11 | Shared/host regressions and real signed loopback live input pass in dark/normal, dark/minimum with notes collapsed, and light/minimum: held checking, dismissal through completion, explicit recheck reveal, available/up-to-date, signature failure and notice-button retry, accepted pending-check Quit, unchanged settings and no artifact HTTP; renders inspected |
| Wayland | Real signed loopback worker and notice pass on private Sway 1.9/software GL in dark/light: idle/no HTTP, held checking, dismissal through completion, explicit recheck reveal, signed available, signature failure and notice-button retry; normal/minimum error renders inspected. Physical compositor/notice acceptance remains open |

No channel, installation, distribution or cutover is enabled by this slice.
Workbench fixture scenes remain a separate simulated source.

### Native development download/verification UI

An additional explicit `--native-update-staging-directory` selects an existing
absolute scratch directory and enables Download and verify in both hosts'
Preferences and live notices. Without it the same launches remain metadata-only.
The retained authenticated capability, signed byte/hash checks and package
validation run on one worker. Progress, verification, cancellation, retry and
success are real states; none route to simulated installation/restart.

Cancellation remains busy until pending I/O and temporary cleanup finish. Duplicate
checks/downloads are refused during work; cancellation neither increments reveal
generation nor revives a dismissed notice. An explicit download does reveal.
Retry downloads fresh bytes against the retained signed manifest. Recheck obtains
new metadata and drops any owned stage; normal quit joins work and drops it too.
Paths/capabilities are not serialized to hosts. No app/profile path is replaced and
no downloaded executable runs. Forced termination or filesystem cleanup failure
can leave owned scratch, never an installed update.

| Platform | Temporary acquisition implementation / verification |
| --- | --- |
| AppKit/macOS | Shared Rust/C ABI, CLI guard, Preferences/notice routing and busy-only polling implemented; XCTest cancellation/source-isolation/configuration regressions and development packaging pass in [macOS CI](https://github.com/joswayski/captures/actions/runs/37407078921); physical acceptance open |
| Windows | Same worker, CLI and wgpu integration implemented; tests, native-window smoke and development packaging pass in [Windows/Linux CI](https://github.com/joswayski/captures/actions/runs/37407078573); physical acquisition acceptance open |
| X11 | Signed real-packager fixtures verify altered artifact rejection/retry, incomplete package rejection, partial progress/cancel/quit, stage ownership and cleanup; real dark/normal and light/minimum UI smokes exercise download/notice cancellation, hash failure/notice retry, validation, hidden completion, recheck/quit cleanup and unchanged operator files/settings; renders inspected |
| Wayland | Real current host/package and pinned target-suffixed FFmpeg/FFprobe pass `wayland_update_smoke.py` on private Sway 1.9/software GL: dark/light exact 33%/67% received-byte progress, dismissed verified completion, held-I/O cancellation/cleanup, signed-manifest hash failure and explicit authenticated download retry, recheck cleanup, unchanged operator sources and retained development data; normal/minimum error renders inspected. Physical acquisition acceptance remains open |

This connects acquisition/staging to development UI, not an installed updater.
External helper/process handoff, signed distribution, channel policy, installed-data
migration and end-to-end acceptance remain separate. Tauri still ships.

[Wayland updater reproduction](../apps/native/wgpu/README.md#native-wayland-development-updater-smoke)
uses fresh test signing keys, loopback-only packages and offline-imported disposable
enrolled development profiles. A non-owned scratch sentinel survives every cleanup;
the recovery worker's empty persistent lock is seeded before retained-data hashing.
This does not exercise delta acquisition, production signing/channel, installed
profiles, tray anchoring/focus, physical GNOME/KDE or accessibility acceptance.

### Native update shutdown drain

wgpu's accepted Quit now cancels update work, drains accepted capture/editor work
and retires viewports while the event loop remains active. Nonblocking cleanup
polling joins only a finished update worker. Profile election and the current crash
marker stay owned until cleanup completes; only then are settings flushed, the
marker marked clean and election released. Repeated Quit cannot skip that boundary,
and closing workers cannot accept new requests or publish late results. Editor
save/draft failures still refuse Quit before update cancellation starts.

| Platform | Update shutdown implementation / verification |
| --- | --- |
| AppKit/macOS | Existing off-main drain and `.terminateLater` retained; shared shutdown guards apply; this slice's macOS execution awaits main CI, physical acceptance open |
| Windows | Shared nonblocking wgpu drain implemented; deterministic host/worker regressions cover held HTTP, repeated Quit and cleanup acknowledgement; runtime/physical acceptance open |
| X11 | Deterministic worker/host regressions pass; eight real-window dark/light cases cover idle, held metadata, held partial download and verified-stage Quit; all windows hide, the event loop advances, election/marker stay owned until drain, scratch is removed and existing settings/sentinel remain byte-exact; progress renders inspected |
| Wayland | Four real-window dark/light cases on private Sway cover accepted tray Quit during held metadata (one byte) and partial download (65,536 bytes): windows hide while the process, election and crash marker remain owned; release drains I/O, exits 0, removes owned scratch/marker and unlocks election without late HTTP or changes to retained development data/operator sources. Physical shutdown acceptance remains open |

### Native update package staging: temporary validation, no installation

`VerifiedUpdate::stage` consumes signed/verified bytes, rehashes a private copy,
then extracts `package.py` ZIP32 or tar.gz archives into owned temporary storage.
It rejects traversal, links/special entries, portable-path collisions and
unsupported metadata, bounds entries/implicit directories and expanded bytes,
and validates the development package's target, executable hash/permissions,
media sidecars, corresponding source/licenses and macOS bundle identity/resources.
Drop, failure and cancellation remove owned scratch without changing an existing
app/profile. Exposed staged paths are mutable; replacement re-extracts the
retained verified archive instead of trusting them. Forced termination may leave
scratch, not an installed update.

`native_update_probe --stage-directory EXISTING_DIRECTORY` exercises acquisition
and temporary validation without a GUI, execution, registration or relaunch. The
existing notice, disabled update controls and absence of a production endpoint/key
are unchanged. [Format, limits and diagnostic usage](../apps/native/README.md#native-update-acquisition-diagnostic)
include the deliberately narrow ASCII resource-path and archive-format contract.

| Platform | Staging slice implementation / verification |
| --- | --- |
| AppKit/macOS | Shared Rust validates ARM64/x64 development layouts and bundle identity; real Python-packager fixtures with inert bodies run in Linux and are included in existing macOS updater tests; OS signatures, installer and physical acceptance open |
| Windows | Shared Rust validates development ZIP layout and sidecars; cross-target packager fixtures run in Linux and are included in existing Windows updater tests; installer/relaunch and physical acceptance open |
| X11 | Linux tar/PAX package fixtures, adversarial archives, rehash/limits/cancellation and cleanup run in the orb; no capture/GUI changes |
| Wayland | Identical window-independent staging backend; no compositor behavior changed or accepted |

This closes neither signed OS distribution nor the Notices/updates gate. Installed
replacement/relaunch, rollback, channel publication and installed-data migration
remain separate work.

### Development-package replacement and opt-in health handoff

`StagedUpdate::replace` now validates an explicitly selected stopped development
package, rehashes/re-extracts signed bytes beside it and retains the entire previous
package until explicit health confirmation. Unconfirmed activation and interrupted
rollback restore the previous tree. A receipt binds the destination/host target and
both complete tree hashes; transaction IDs reject old handles. OS file locks
serialize operations. Cleanup atomically moves the transaction into disposable
storage before deleting it, retaining the decision across partial deletion.
Changed files, links/junctions and invalid receipts are preserved for manual recovery.

The API requires a trusted parent, profiles outside the package and an updater
process outside it, with all app processes stopped. No GUI invokes replacement.
The explicit `native_update_helper` can acquire/stage signed bytes, replace a stopped
development package and launch it with a new empty disposable profile. AppKit and
wgpu acknowledge only as primary after workspace initialization/render submission,
successful settings load and verification of the exact packaged media tools; no
PATH/environment/checkout fallback can satisfy readiness. The helper retains the
operation lock until confirmation and keeps the new GUI running on success.
There is no installed-data import, registration or enabled update channel.
Preparation before receipt publication may leave harmless
scratch requiring manual cleanup. Process-interruption recovery does not establish
cross-platform power-loss durability. [API limits](../apps/native/README.md#development-package-replacement-and-interruption-recovery)
also document the persistent empty lock file and helper usage.

**Startup failure retains the unconfirmed transaction/old package.** Root
exit or termination, even orderly/successful, cannot prove descendant quiescence;
there is no automatic post-launch rollback. Late readiness cannot reverse failure.
Root liveness/cancellation are rechecked after rehashing before confirmation commits.
Post-commit cleanup failure can leave an incomplete old backup; recovery finishes
the committed cleanup instead of restoring it.
Stop all app processes and exclude other launches before explicit recovery. Helper
restart refuses an existing transaction rather than automatically rolling it back.
`native_update_helper --recover-stopped-development-package ABSOLUTE_PATH
--all-app-processes-stopped` exposes recovery without a release endpoint or profile.
The stopped-process flag is an operator assertion, not quiescence detection. The
command never kills/launches apps and uses the same receipt/hash/lock checks;
unknown or changed trees are preserved, and missing destinations can be restored
after an interrupted rename. Confirmed cleanup is not misreported as rollback.
Process-tree containment, installed-profile handoff and permission identity remain
separate release work.

| Platform | Replacement slice implementation / verification |
| --- | --- |
| AppKit/macOS | Shared transaction/helper and primary/settings/render/packaged-tools readiness implemented; runnable signed-host fixtures and Swift ordering/termination tests included in existing CI, not executed on macOS in this orb; signing/permission identity and physical acceptance open |
| Windows | Same helper/transaction and wgpu readiness; runnable signed-host fixtures and locked-directory rename-failure regression included in existing CI; not executed on Windows in this orb; installed relaunch/physical acceptance open |
| X11 | Runnable signed Linux packages verify partial/wrong/oversized/replaced/late health, live children after clean root exit/timeout, backup retention and handoff locks; real wgpu signed loopback handoff succeeds, broken packaged tools retain backup, settings failure/secondary launch cannot acknowledge; private X11/software rendering only |
| Wayland | Identical helper/readiness code and window-independent transaction; live Wayland handoff not exercised or accepted |

This slice does not close distribution or Notices/updates acceptance. Installed-app
handoff/recovery, OS installers/signing, channel publication and installed-data
backup/migration remain open. Tauri still ships; no release or cutover is activated.

### Development restart Preferences intent, not installed restoration

The native helper can carry explicit `--restore-preferences true|false` in a
bounded private JSON sidecar next to its attempt-specific health file. AppKit and
wgpu consume it once, after primary election and before window startup. With a
completed isolated profile, true restores Preferences beside the unchanged ready
notice; false/legacy empty intent stays tray-only. Absent intent preserves ordinary
launch routing. Setup, pending permission capture and media-open priority remain.
Forwarded secondaries do not consume the marker or acknowledge health.

Intent consumption is not readiness. The helper still requires exact live health,
packaged tools and the existing confirmation checks; an old peer that ignores the
marker cannot confirm replacement and retains the backup for manual recovery.
Malformed, oversized, occupied-health and linked-file inputs retain the marker.
Shared transport/FFI tests verify true/false/legacy/one-shot behavior and backup
recovery. The focused `x11_onboarding_smoke.py --update-restart-only` uses injected
private markers and real windows, checking both appearances, notice expiry with
Preferences retained, no repeated restore, setup priority and secondary exclusion.

**Automatic installed restoration remains open.** The helper accepts operator
intent or the opt-in development GUI shutdown snapshot described below. Its fresh
empty/imported profiles need setup, which wins over restoration. Explicit reuse
of enrolled development profiles can retain completed setup. Development shutdown
now snapshots actual Preferences visibility, not focus or update-click origin,
matching shipping PR #1025; it enables neither GUI installation nor installed-profile
writes by itself. The separately opted-in development supervisor below connects
an installation request; installed updating still needs its shutdown boundary.

| Platform | Restart-intent implementation / verification |
| --- | --- |
| AppKit/macOS | Shared marker/FFI and primary launch routing implemented; Swift one-shot and launch-priority tests added, not executed in this Linux orb |
| Windows | Shared marker and wgpu routing implemented; shared transport tests run on Linux, Windows execution/rendering unverified |
| X11 | Real optimized native host passed all six focused private-X11 cases with injected markers and disposable profiles; dark/light Preferences plus notice inspected; not a signed install |
| Wayland | Shared marker and wgpu routing implemented; live Wayland restart handoff/rendering unverified |

### Cooperative development-package busy guard

Both packaged hosts now acquire shared package-root ownership before profile,
worker and renderer initialization, retaining it through event-loop exit. Multiple
profiles share the guard. Explicit replacement and recovery require exclusive
ownership before mutating any package or cleanup tree; a persistent sibling lock
survives missing-root rename boundaries. Unpackaged builds do not participate.
This guard is separate from the operation lock held through startup health, so
the acknowledged replacement can start without waiting on its own helper.

Normal host teardown explicitly unlocks its lease before closing the descriptor,
as the operation guard already does. A concurrent Unix fork can briefly inherit
that open-file description before exec; it must not leave a stopped host looking
busy. Independently acquired leases still prevent replacement until their own
hosts finish. The regression retains an inherited descriptor while checking both
the second host's exclusion and immediate exclusive ownership after it exits.

This is not automated admission: old binaries and orphaned media children are not
represented, and executable loading precedes host code. The helper still requires
the operator to stop every process and exclude new launches. Metadata is only
layout detection, not proof of process participation. GUI installation remains
disabled by this guard. The bounded development supervisor below requires actual
child wait and post-drain intent under an operator's launch-exclusion assertion;
root-PID exit or an apparently free lock cannot enable it. Installed admission and
crash-safe process-tree containment remain open.

| Platform | Package-use implementation / verification |
| --- | --- |
| AppKit/macOS | Shared guard and host-lifetime opaque C owner implemented for bundled/unbundled paths; portable core/FFI tests included in native CI; not compiled or physically exercised on macOS in this orb |
| Windows | Shared guard and wgpu host lifetime implemented; portable multi-owner, replacement/recovery and subprocess-exit tests included in native CI; execution/physical acceptance pending |
| X11 | Core layout/lease, multi-owner, rename-gap and subprocess-exit regressions implemented; packaged-host runtime verification recorded in the slice PR; private software-rendered host only |
| Wayland | Same guard before renderer/profile initialization; no compositor-specific behavior introduced; live-host acceptance open |

### Explicit offline profile import: source preserved, no installed cutover

The shared `profile_import` backend and `native_profile_import` CLI copy explicit
shipping settings/local-data paths into a new development profile. No host invokes
them or discovers an installed path. A private source snapshot retains all selected
bytes/empty directories; schema migration runs only on a second working copy.
Settings, retained History, screenshot drafts/assets/fonts and recording recovery
map to the native layout. The copied editor draft opens with independently expected
asymmetric cropped pixels. Native export paths and saved-file associations are
isolated; login/onboarding/permission/restart state resets for the new identity.
No external exports or account/credential stores are imported.

The operator must stop all app processes/writers and exclude new launches; the CLI
assertion never detects or stops them. Bounded streaming hashes recheck sources
before the final directory rename. Locks exclude concurrent imports. Existing
destinations, source changes, links/special files, cancellation, newer/invalid
schemas, missing media, reference-only recordings and unfinished publication
intents leave no partial published profile or overwrite. Original shipping data
remains the rollback path. The retained snapshot uses roughly another source-size
copy; forced termination may leave owned sibling scratch, not a partial profile.
This does not establish power-loss durability, reference-media reconciliation,
installed updater/profile handoff or OS permission identity.

| Platform | Offline profile import implementation / verification |
| --- | --- |
| AppKit/macOS | Shared backend/explicit CLI and native layout implemented; portable import/CLI cases added to native macOS CI; execution and physical acceptance pending |
| Windows | Same backend/CLI/layout; portable import/CLI cases added to native Windows CI; execution and physical acceptance pending |
| X11 | Disposable offline imports verify exact source/snapshot preservation, real shared-editor draft pixels, settings migration, cancellation/conflicts/locks and unsafe-source rejection; host/physical acceptance open |
| Wayland | Same window-independent backend/native layout; compositor-specific handoff and physical acceptance unverified |

[Invocation, limits and rollback](../apps/native/README.md#explicit-offline-development-profile-import)
remain explicitly development-only. The signed startup helper can now prepare a
new imported profile as described below; no automatic installed-data migration or
native channel exists.

### Imported development-profile startup handoff

`PendingInstallation::launch_importing` and the explicit development helper now
connect the offline importer to signed-package startup. The original empty-profile
mode is unchanged. Import mode requires explicit shipping settings/data, a
nonexistent destination and the operator's stopped-process assertion. Sources and
the new profile cannot overlap package/transaction/cleanup trees. The package lock
remains held during import and the existing exact-token/live-root health protocol;
copy completion, partial readiness and late acknowledgements cannot confirm it.

Sources and their retained snapshot stay byte-exact. The working copy has isolated
exports, migrated settings and fresh setup for the native identity. Import failure
never launches a host or publishes partial data. A published copy survives startup
failure and explicit package recovery: recovery restores package bytes, not profile
data. No installed path is discovered or reused, and a repeated import requires
another new profile. The unchanged shipping app/profile remains the rollback path.

Runnable signed-host regressions cover partial health with the lock/backup retained,
successful confirmation, invalid-health recovery preserving the imported copy,
unsafe sources/destinations and cancellation. CLI cases enforce exclusive complete
profile modes and reject unsafe paths before acquisition.

| Platform | Imported development handoff implementation / verification |
| --- | --- |
| AppKit/macOS | Shared importer/helper and existing AppKit startup protocol implemented; runnable handoff/import/CLI regressions included in native CI; execution and physical permission/signing acceptance pending |
| Windows | Same shared helper and wgpu startup protocol; runnable regressions included in native CI; execution and physical installed acceptance pending |
| X11 | Runnable signed-host regressions pass; real local-build wgpu signed loopback handoff verifies fresh setup, source/snapshot hashes and retained History/recovery; broken packaged tools retain backup and exact explicit recovery preserves the copied profile; software X11 only |
| Wayland | Same window-independent importer/helper and existing wgpu health protocol; live compositor handoff and physical acceptance unverified |

The real-host fixture repackages the orb-built executable with packaged media tools;
the CI Linux executable requires a newer glibc than this orb. It is not a test of
that unmodified CI archive. Installed replacement, process-tree containment,
OS permission identity, signing/channel activation and physical parity remain open.
Tauri still ships; no release, deployment or cutover occurred.

### Existing development-profile restart and retained pre-update data

The helper's exclusive `--existing-development-profile` mode reuses an explicit
enrolled development root only with `--all-app-processes-stopped`. New empty/imported
profiles carry a bounded, canonical-root-bound development marker; unmarked, copied,
moved and installed roots are not silently enrolled. This is cooperative safety,
not authentication against the profile owner. Existing valid settings are required.

Before activation, shared Rust creates a private retained sibling snapshot of exact
settings, History (including nested local diagnostics), editor drafts, recording
recovery and the marker. It uses the existing bounded streaming-copy engine. It
does not load/write settings migrations, reset setup/permission/export settings,
copy external exports or query OS credentials. Original and snapshot bytes/layout
are rechecked before activation and launch; the snapshot cannot be a root symlink.
Startup uses the same exact-token/live-root/packaged-tools protocol and a unique
log, preserving old logs. Confirmation, failure and explicit package recovery retain
the snapshot. **Package rollback does not undo profile migrations**; data restoration
is a separate manual offline operation. No process-detection or power-loss claim.

Shared regressions cover real editor-draft pixels, retained recovery media and
unknown/legacy settings, mutation, marker/path/link rejection, partial health with
the lock held, failure/recovery and cancellation. `native_profile_restart_smoke.py`
provides signed loopback real-host checks of completed-profile settings/History,
opaque draft/recovery byte retention, dark/light restoration and closed intent.
Preferences visibility can be operator-supplied or captured by the opt-in development
GUI shutdown path below.

| Platform | Existing development-profile implementation / verification |
| --- | --- |
| AppKit/macOS | Shared preparation/helper and existing AppKit health protocol implemented; regression execution and real-host restart not verified on macOS in this orb |
| Windows | Same shared preparation/helper and wgpu health protocol; regression execution and real-host restart not verified on Windows in this orb |
| X11 | Shared runnable signed-host regressions pass; real local-build host with packaged tools passes signed dark/light restoration and closed-intent checks, preserving snapshots/logs and exiting visible hosts through real Ctrl+Q with status zero; private X11/software GL only |
| Wayland | Same window-independent preparation/helper and wgpu health protocol; live compositor restart not verified |

This does not establish installed migration, a GUI installer, process-tree containment,
OS permission/signing identity, distribution or native cutover. Tauri still ships.

### Development GUI shutdown intent for the external helper

Both hosts accept an explicit `--native-update-shutdown-intent-file` alongside
signed checking/staging, with the exact settings/History paths of an already
enrolled development profile. Validation reads bounded metadata only and rejects
existing outputs or outputs inside that profile; it never enrolls installed data.
The parent must remain trusted and the selected output must remain outside packages
and exports. No startup file or network request is created.

After the editor accepts normal Quit and before window/capture teardown, the host
snapshots the staged full-target digest/version/size/renderer/target and actual
Preferences visibility. Focus and update-click origin do not determine restoration.
AppKit reads `NSWindow.isVisible`; wgpu uses weak native-window references and
`winit::Window::is_visible`. Unknown visibility, non-staged states, editor veto and
forced termination publish nothing. After accepted work/settings and update scratch
drain, the host publishes a bounded private atomic no-clobber record before election
release. Publication failure logs an error without blocking ordinary Quit or guessing.

The stopped-package helper accepts `--shutdown-intent-file` only with its existing
enrolled-profile mode and explicit all-writers-stopped assertion, instead of
`--restore-preferences`. It authenticates fresh metadata and binds the record to the
exact full target and enrolled root before consumption, acquisition, snapshot or
replacement. Mismatches remain inspectable and have no package/data side effects.
A valid record is consumed once for that attempt; later failure requires a fresh
GUI record or explicit operator intent. The helper reacquires/verifies package bytes
through the existing full/delta path, retains the pre-update data snapshot, and keeps
the old package until real startup health. GUI scratch is not transferred, and the
record proves neither authentication nor process-tree quiescence.

Shared regressions cover staged-only true/false publication, canonical-path aliases,
no-clobber/private output, exact profile/target matching and one-shot consumption.
`native_profile_restart_smoke.py --gui` exercises real signed GUI verification,
visible-but-unfocused and closed Preferences, normal source Quit/scratch cleanup,
hash-mismatch rejection before package requests or snapshots, exact retained data,
live replacement health and normal visible-host exit. Inputs are explicit local
builds with packaged pinned media tools, not untouched CI archives or installed apps.

| Platform | GUI shutdown-intent implementation / verification |
| --- | --- |
| AppKit/macOS | Actual visibility snapshot and late publication implemented through the shared C ABI; staged-only snapshot/options XCTest added, not executed in this Linux orb |
| Windows | Shared wgpu/native-window snapshot and helper matching implemented; shared tests pass on Linux, Windows execution unverified |
| X11 | All three private software-X11 signed GUI → helper → real-host cases pass: visible dark/light and closed Preferences, exact data/log preservation, mismatch rejection and one-shot consumption |
| Wayland | Shared wgpu path implemented; unknown native visibility refuses intent; compositor restart/handoff unverified |

No GUI installer, installed-profile writes, production channel, signing/permission
identity, process-tree containment or renderer cutover is enabled. No acceptance gate
closes; the external helper still requires an operator to stop/exclude every writer.

### Supervised development GUI installation, not installed updating

The external helper's `--supervise-gui` launches an explicitly selected package and
already enrolled isolated profile with private per-launch scratch and a UUID. It
still requires all app processes stopped initially and excludes other launches and
writers throughout; it neither detects older hosts nor contains crash-orphaned trees.
Only the staged **Restart and install** action requests replacement. Ordinary Quit
publishes no installation nonce and starts no further HTTP or package operation.

Both hosts preserve editor vetoes, snapshot actual Preferences visibility and the
exact full target, strongly drain owned work/processes, then publish the nonce before
releasing election. Linux PRIMARY selection now retains/joins its supervisor outside
the state mutex; installation also joins an idle selector's recording/tool worker.
AppKit drains thumbnail and feedback queues. Permission relaunch never requests an
installation. The actual external parent requires successful `Child::wait` and the
exact one-shot nonce before authenticating fresh metadata and matching the target.

GUI scratch is discarded. The helper reacquires full/delta bytes, verifies/stages
privately and uses the existing retained data snapshot, old-package backup and exact
startup-health protocol. This deliberately downloads again rather than transferring
unauthenticated scratch ownership. Failed exits and target/session mismatches do not
replace. Installed-profile discovery/writes, production keys/channel, OS signing and
permission identity remain out of scope; no acceptance gate closes.

| Platform | Supervised development-install implementation / verification |
| --- | --- |
| AppKit/macOS | Shared helper/FFI, staged action, actual visibility, editor veto and queue drain implemented; Swift model regressions extended; compilation/runtime not available in this Linux orb |
| Windows | Shared helper/wgpu routing, strong shutdown and health implemented; shared tests run on Linux; Windows runtime/signing/installed acceptance unverified |
| X11 | Real packaged-host `native_profile_restart_smoke.py --supervised` covers signed dark/light visible and closed-Preferences installation, exact retained data/logs and verified ordinary Quit; private X11/software GL only |
| Wayland | `wayland_update_smoke.py --helper` passes four copied-package/profile cases on private Sway 1.9/software GL: dark/light visible and closed-Preferences restart, byte-exact target replacement and retained data snapshot/logs, startup-health confirmation, replacement tray Quit with exit 0, owned-session cleanup; verified ordinary Quit does not replace, snapshot or make further HTTP. Restart renders inspected. Physical/installed acceptance remains open |

All **19 end-to-end acceptance gates remain open**. The large remaining workstreams
are screenshot editing, recording editing, Tauri visual/interaction parity, OS/workflow
integration, physical cross-platform acceptance, and renderer/distribution/cutover.
This is not a near-release checklist or a percentage-complete claim: implemented
features still need acceptance, and the native editor inspector still differs from shipping.
Shared commands and encoding remain prerequisites, not native editor/output acceptance.
Native Wayland portal screenshots and display recording are connected in the
development host; region/window targeting and physical compositor acceptance
remain open. No stub or X11 result closes that platform gate. Merging development
slices does not authorize a native release, renderer cutover or removal of Tauri.

## Inventory and acceptance checklist

Inventory baseline: the desktop command registry in
`apps/desktop/src-tauri/src/lib.rs`, routes in `apps/desktop/ui/src/App.tsx`,
`ScreenshotEditor.tsx`, `Onboarding.tsx`, `Feedback.tsx`, the design harness in
`DEVELOPMENT.md`, and the root README. Checkboxes mean **accepted end to end on all
supported platforms**, not that a mock screen exists. All remain open.

| Gate | Existing behavior and required non-default cases | Source / regression oracle |
| --- | --- | --- |
| [ ] Lifecycle | Background tray/menu bar, relaunch opens Preferences, launch at login, single instance, normal shutdown vs crash recovery, session lock/inactive disables capture | `src-tauri/src/lib.rs`, `state.rs`, `crates/captures-session` |
| [ ] Onboarding | Screen/microphone permissions, deny/retry/restart, optional desktop audio, persisted completion; no permission prompts on fixture launch | `ui/src/Onboarding.tsx`, onboarding commands in `src-tauri/src/lib.rs` |
| [ ] Capture overlay | Region/window/display, empty initial selection, resize/move, aspect constraints, Shift square, Enter/Esc, auto-start, frozen/live preview, repeated shortcut captures Captures UI | `CaptureOverlay.test.tsx`, `App.tsx`, `crates/captures-capture` |
| [ ] Coordinates/color | Mixed DPI, negative display origins, display unplug, window disappears, rounded windows, cursor inclusion, macOS profile → sRGB | capture geometry/model tests; capture commands in `src-tauri/src/lib.rs` |
| [ ] Countdown | Screenshot and recording countdown, cancel while another app has focus, stale session cancellation, target revalidation | screenshot/recording countdown routes; `crates/captures-session` |
| [ ] Recording selector | Screenshot/record switch, targets, audio device choice/unplug, desktop audio and mic, cursor/click highlights, capabilities explained | `RecordingSelector.test.tsx`, `src-tauri/src/recording.rs` |
| [ ] Recording HUD | Running/paused/muted, pause/resume/restart/stop/discard, hidden controls notice, saved notice, region indicator, screenshot during recording | `RecordingHud.test.tsx`, recording routes |
| [ ] Screenshot editor | Text/font/layout/background/shadows, images, shapes/arrows/freehand, rotate/snap, crop/erase/expand, layers/order/lock, duplicate, undo/redo, pan/zoom, proportional resize, off-canvas clipping | `ScreenshotEditor.test.tsx`, `lib/screenshotEditor*.ts`, `imageBackground.ts` |
| [ ] Screenshot output | PNG/JPEG/WebP, maximum/compress and quality presets, size estimate/comparison, alpha flattening, copy/save/overwrite, draft restore/discard | `src-tauri/src/screenshot_editor.rs`, `crates/captures-image` |
| [ ] Recording editor | Playback/seek, timeline thumbnails, trim/crop/resize, audio/quality controls, size estimate/comparison, MP4/GIF export, explicit unsupported WebM export state, cancel/error/retry, recover drafts | `RecordingEditor.test.tsx`, `lib/recordingEditor.ts`, `crates/captures-media` |
| [ ] Mini previews | Copy/save/reveal/trash/dismiss/open, native drag to other apps, internal self-drop shake, clear all preserves history/files, transparent hit regions | `Thumbnail.test.tsx`, `lib/thumbnail*.ts`, `styles/mini-preview.css` |
| [ ] Preview layout/effects | All four corners, pile/fan/expand, move pile, overflow, incoming capture, dust/settle, reduced motion, cancellation mid-effect, monitor/scale changes | same sources; reference PR #529 |
| [ ] Viewer/history | Empty/loading/error, 30-day retention, screenshot/video/GIF filters, restore/delete/clear, drafts, missing files, large virtualized collections | `CaptureHistory.test.tsx`, `src-tauri/src/storage.rs`, `models.rs` |
| [ ] Preferences | System/light/dark, all accent/signal themes and custom colors, settings search, shortcuts/collisions/migration, capture/recording defaults, output directory, updates | `Preferences.test.tsx`, `src-tauri/src/models.rs` |
| [ ] OS integration | Open With all six file types, multiple files, clipboard formats, native drag, reveal/trash/save dialogs, global shortcuts, Escape across focus, OS shortcut takeover | `src-tauri/src` platform adapters; README shortcuts |
| [ ] Notices/updates | Launch caret top/bottom, fixed glass vs solid update surface, full/compact notes, checking/downloading/restarting/error, signed install, drafts survive restart | startup/update routes, `src-tauri/src/updates.rs` |
| [ ] Feedback/privacy | Optional feedback, unavailable/offline/submit error, no captures attached, redacted crash diagnostics, no account needed, no new telemetry | `Feedback.tsx`, `crates/captures-feedback` |
| [ ] Accessibility/input | Keyboard-only every action, focus visible, screen-reader names/roles/value changes, text input/IME, pointer/pinch, reduced motion/contrast, 1×/2×/fractional scale | platform accessibility inspection plus interaction tests |
| [ ] Distribution | macOS signing/notarization/permissions identity, Windows installer/signing, Linux deb/AppImage/desktop entry, updater rollback and storage migration | `docs/releases.md`, existing packaging scripts |

Paths abbreviated above are under `apps/desktop` unless prefixed with `crates`.
Existing platform limitations are not new regressions: Wayland lacks window
targeting/cursor/click highlights and pointer polling; Linux cannot exclude the
recording HUD from captures. Test X11 and Wayland separately. Unsupported actions
must be explicit, not silently successful.

## Mini-preview sharing integration — acceptance open

**Live entry points removed for Tauri parity.** Neither mini previews nor History
offers Share on either native host. Shipping Tauri has no such action, and the
account service is unavailable. The experimental worker, popup and isolated tests
remain; the earlier integration notes below describe that retained work, not a
live feature. This correction does not promote native builds or close any parity gate.

The proposed desktop cloud flow is capture → mini-preview Share icon → native
upload/share-settings popup. Track this as a separate cross-platform slice even
if the accounts/API PR or rewrite merges first; neither merge completes this
feature. API/web implementation: [#613](https://github.com/joswayski/captures/pull/613).
Do not ship a decorative Share action or substitute a website handoff for the
native flow. Local capture remains signed-out and never uploads automatically.

Both hosts previously connected mini-preview Share and a selected-History action to
native controls; those entry points are now absent. The shared `captures-account::native::Worker` owns the session,
OTP challenge and a private temporary exact-byte snapshot independently of the
popup/preview. Open/sign-in/refresh never upload; Upload is explicit. Completion
and configuration retry reuse the same account/profile/artifact association.
Closure retains settings and accepted work; Quit cancels cooperatively and joins
the worker. HTTP waits are bounded, but an OS vault prompt may require dismissal.
Temporary snapshots are removed on normal selection replacement/shutdown; a crash
may leave a private temporary file for OS cleanup. Restart retry still needs the
original local file unless the remote asset is already complete.

The popup exposes email/code, retry-save without reverification, sign-out,
anyone-with-link access, editable/removable password and RFC3339 expiry,
progress/cancel/retry, shared date/Copy/Open, Stop sharing and confirmed cloud
Trash/Restore. No usable link appears during a mutation or after a failure.
Busy selection is pinned; stale mini-preview generations are rejected. Save new
copy uses its distinct History ID. Actions/status/links remain in a fixed footer
while settings scroll. Wayland opens this window from History without inventing
preview coordinates and unmaps it alongside other windows during portal capture.

AppKit submits/polls commands through an opaque C ABI; only safe presentation
state crosses back to Swift, not bearer/challenge/snapshot paths. Its retained
controller hides during capture and survives preview/window closure. Quit and
permission-recovery relaunch join the worker before releasing profile ownership.
The isolated `--scene sharing` fixture disables every action and cannot run live.
Seven Swift regression tests cover original-media selection, busy pinning, patch
semantics, retry-save, lifecycle and light/dark normal/minimum-size renders;
all seven passed in [macOS CI](https://github.com/joswayski/captures/actions/runs/37275047835).
Light/dark minimum-size renders for all seven fixture states were inspected.
That run failed a stale mini-preview hover expectation outside SharingTests;
the native dismissal-retarget slice corrects it. The subsequent
[macOS run](https://github.com/joswayski/captures/actions/runs/37280734119)
passed the full suite: 559 tests, eight skips and zero failures, plus development
package staging. Its two new preview-retarget motion scenarios were among the
skips because the runner enabled Reduce Motion. This does not establish
presentation-motion, physical-vault or installed-app acceptance.

This is connected development behavior, not acceptance of the checklist below.
Tests use disposable loopback HTTP/fake vaults and software-rendered UI;
real SES/R2/vaults and physical
macOS/Windows/GNOME/KDE remain unverified. API activation/deployment is separate.

- [ ] Launch from the selected mini-preview artifact with the Lucide Share icon
  and an accessible name. Preserve its identity: an editor's Save new copy is a
  different local artifact, not an implicit replacement for the original upload.
- [ ] Signed-out users enter email and OTP in native controls; retain the selected
  artifact/settings through sign-in. Shared Rust owns account/session state and
  uses explicit bearer transport; OS credential vaults persist tokens, never
  plaintext preferences. Canceling sign-in leaves the local capture untouched.
  The `captures-account` worker covers explicit request/verify,
  account lookup, bearer persistence/retry, invalidation and logout with platform
  vault adapters. Both hosts' controls and retention are connected; AppKit
  sharing tests/renders passed CI, but physical-vault acceptance remains open; this does
  not check the gate.
- [ ] The popup previews the selected file and offers link access, optional
  password and expiry before explicit Upload and share. No upload merely from
  opening the popup. Existing API semantics are anyone-with-link plus optional
  password, not an authenticated recipient ACL. Fully public discovery/indexing
  is a separate unresolved product option, not an implemented visibility mode.
- [ ] Shared Rust uploads original bytes directly through the API's presigned
  multipart R2 contract, with progress, cancellation, expiry-aware part retry and
  failure recovery. Never show a usable share link before upload completion and
  successful share configuration; configuration failure must not re-upload bytes.
  The shared coordinator streams bounded file parts, persists ETags,
  and durably persists account-scoped create keys. Lost create responses and failed
  post-create association writes replay the same key after restart; conflicts and
  tombstones never silently create replacements. Legacy keyless checkpoints still
  require explicit reconciliation. Real object-store and
  physical-platform acceptance remain open.
- [ ] Reopening manages the existing remote asset/share rather than duplicating
  the upload. Persist the local-artifact/remote-asset association. Show shared date,
  Copy/Open link, editable/removable password and expiry, and adjacent Share/Stop
  sharing actions. Stopping denies subsequent access; enabling again rotates the
  link. Cloud Trash retains bytes and restore does not revive old links.
  Account/profile-scoped local associations and server share patch semantics are
  implemented in shared Rust and both hosts; AppKit sharing tests/renders passed
  CI, while physical verification remains open.
- [ ] Integrate both AppKit and wgpu through thin host launch/presentation seams;
  coordinate MiniPreview/Workbench and mini_preview/live changes with the rewrite
  integration owner. Do not fork the auth/upload rules into platform hosts.
  Resolve the stable artifact and reject stale preview actions; an accepted upload
  outlives preview dismissal under the sharing coordinator's own lifecycle.
- [ ] Verify signed-out, expired-session, offline, missing-file, upload failure,
  cancel/retry, password edit, stop/re-enable and reopening states. Record macOS,
  Windows, X11 and Wayland implementation/verification separately; no stub or
  software-only host test closes the parity gate.

| Platform | Sharing coordinator implementation / verification |
| --- | --- |
| macOS | Shared worker/coordinator, Keychain adapter and AppKit controls connected; seven sharing tests passed in CI and light/dark minimum-size renders inspected; physical vault/object-store acceptance open |
| Windows | Shared worker and wgpu controls connected with Credential Manager adapter; host compilation/runtime and physical vault/object-store acceptance unverified here |
| X11 | wgpu controls connected; disposable shared-worker HTTP/recovery and native UI tests, software renders; physical Secret Service/object-store acceptance open |
| Wayland | wgpu History entry point and compositor-controlled child window; shared worker tested, physical Secret Service/compositor/object-store acceptance open |

## Architecture and ownership

- **Rust owns domain state:** capture/recording sessions, settings migrations,
  history/artifact lifecycle, editor documents/undo, media jobs/cancellation and
  capability checks. Reuse the existing capture, image, recording, media, session,
  video and feedback crates. Do not rewrite their engines in Swift.
- **Native hosts own OS/UI:** windows, input, accessibility, text/IME, clipboard,
  drag/drop, dialogs, shortcut registration, tray and render resources. macOS starts
  with Swift/AppKit and Core Animation; use Core Image on Metal for image effects.
- Extract `models.rs` / `storage.rs` and orchestration out of `AppHandle`-coupled
  modules incrementally. Keep Tauri as an adapter to the same Rust core until
  cutover. Port pure TypeScript editor behavior with saved fixtures from its tests;
  do not embed a JS engine to reuse it.
- Proposed first binding is a narrow versioned C ABI around an in-process Rust
  static library. Specify opaque handle ownership, buffer release, error codes,
  cancellation and main-thread delivery before implementing it. No per-frame JSON
  or full-frame base64. UI receives immutable snapshots/events; media stays in
  owned native buffers/files. Benchmark copies before selecting a GPU-sharing ABI.
- `shared/design.css` and `shared/themes.css` remain the token source during
  migration. The workbench compiles resolved token resources at build time; it
  does not parse CSS or run a browser at runtime. Share assets and golden fixtures.
  Platform components may differ internally but must meet the same appearance,
  input and accessibility contracts.
- Default workbench scenes use synthetic capture fixtures; `--live` explicitly
  enables the current native capture slice. Both use separate development data,
  never installed settings/history. Fixture launches do not request capture
  access. Live captures register temporary global Escape for cancellation and
  persisted New Capture and region/window/display screenshot/recording launch
  shortcuts, unbinding overlapping OS screenshot keys like shipping (unit-tested
  only; not yet checked on a physical macOS, Windows, GNOME or KDE session).
  Update installation is not connected yet.
  Production data migration requires backup, version checks and rollback tests.

## Reviewable stages and exit gates

The unit of delivery is a **cross-platform feature slice**, not a finished macOS
app followed by ports. Implement domain behavior once in Rust; implement its
presentation and OS adapters on each platform. Shared behavior does not require
identical component implementations or a common UI framework.

1. **Inventory + AppKit reference (merged in [#531](https://github.com/joswayski/captures/pull/531)).**
   Shared tokens and fixture preferences/history/HUD/preview screens exist. The
   workbench runs on the maintainer's Mac and native CI passes; full visual and
   resource acceptance remains open. Mock screens are not feature parity.
2. **Cross-platform foundations (implemented; acceptance open).** Bring Windows and Linux renderer
   prototypes alongside AppKit using the same fixture scenarios below. Compare
   candidates before selecting production renderers. Make resources and scenario
   expectations platform-independent; keep backend measurement adapters separate.
   Shared-core extraction can proceed in parallel, preserving the legacy host's
   behavior, but do not build a backlog of Mac-only production features while
   other hosts lack the ability to render and exercise them.
3. **First shared feature slices.** Start with persisted appearance/preferences
   and host lifecycle, then display screenshot → preview → copy/save → history.
   Add region selection as its own slice. Each slice includes the shared Rust
   contract, all three native hosts, real engine integration, and platform checks.
   Test ownership, permission denial, errors, cancellation, session lock and DPI
   where relevant. A display-capture slice does not close the whole capture gate.
4. **Remaining workflow slices.** Work through onboarding, shortcuts, remaining
   capture modes/countdowns, preview pile/drag/effects, recording selector/HUD,
   history operations and notices. Close one narrowly defined behavior across
   platforms before treating it as complete; use the inventory for full coverage.
5. **Editor slices.** Port shared document math/persistence first, then editing
   actions and their native presentation across platforms. Start with screenshot
   editing, then recording playback/export. Differential fixtures, crash recovery
   and real media outputs gate each slice, not a mock editor shell.
6. **Cross-platform release cutover.** Packaging, updater, accessibility, energy
   and long-run tests, storage rollback, signed release testing. Only after parity
   is accepted remove Tauri/React desktop dependencies and the legacy frontend.
   No automatic stable release or installer replacement; the website may use React.

### PR size and platform acceptance

A small slice can fit in one PR covering all platforms. Larger slices may use a
behavior-preserving Rust extraction PR followed by focused host PRs for that same
slice. Do not duplicate domain logic in Swift or platform UI code to make one
host advance faster. Do not force unrelated OS changes into a shared-core-only PR.

Each implementation PR records the slice's behavior/non-default cases and status
for **macOS, Windows, Linux X11, and Linux Wayland**. Use explicit states:
`not implemented`, `implemented / unverified`, `verified` (with evidence), or
`unsupported` (with the existing capability limitation and visible fallback).
Mocks, stubs, compilation, and missing hardware are not functional acceptance.
When host work is split across PRs, link the companion work and keep the slice
open until its platform gates pass. Never silently drop an OS to close a gate.

Run platform compilation/tests in CI where available. Maintainer runs on Mac and
Windows supply real desktop/input/GPU evidence; Linux evidence must distinguish
X11 from Wayland and hardware from the orb's graphics environment. Each handoff
includes exact commands, expected behavior, captures and raw measurement output.
Hardware results pending need not block unrelated shared work, but must remain
visible and cannot justify a renderer selection or performance claim.

## Windows and Linux evaluation plan

Native AppKit and wgpu Preferences now connect explicit, optional feedback through
`captures-feedback`. Like shipping, both hosts open it in its own Send Feedback
window (About → Open or tray Send Feedback…) with `Feedback.tsx`'s layout, copy,
category cards, placeholders and limits shared through `captures_app::feedback`
(AppKit reads them through the feedback bridge's `copy` operation). The form
displays its app/system context directly below the header before editable fields, permits
an optional contact, blocks duplicate submissions, and retains drafts after errors
or closing/reopening. Submission runs separately from capture/settings workers;
fixtures cannot send. No captures, files, or crash diagnostics are attached and
no startup network request is introduced. The local-diagnostics slice below may
explicitly add a visible summary to the editable message, never a hidden attachment.
This advances the manual feedback slice,
not automatic crash reporting or full accessibility/physical-platform acceptance.
The window layout is verified on private X11/software GL (`x11_feedback_smoke.py`,
dark and light); the AppKit window relies on CI XCTests, and Windows and Wayland
remain unverified.

### Local native crash lifecycle and review

Live primary processes now start `captures_app::crash::Session` before native
renderer/capture initialization. Forwarded secondaries and fixture scenes do not
touch diagnostics. The canonical History profile owns `.crash-diagnostics`, which
History's retention scanner excludes. A normal accepted Quit drains existing work,
disarms OS callbacks and cleans its current marker before releasing election.
Rejected editor Quit leaves the marker armed. AppKit permission restart cleans
while still owning election; failed spawn rearms only after winning election again.
Marker identity and synchronized panic writes prevent late old-host cleanup or
panic handling from changing the replacement's evidence.

Unix SIGTERM/SIGHUP/SIGINT clean only current markers and preserve the prior signal
disposition; SIGKILL/exception signals are not normal exits. Windows handles
query/confirmed/cancelled logoff/shutdown, restoring the same marker on cancellation.
Retained evidence is never deleted by current-session cleanup or OS callbacks.

An interactive launch offers retained evidence locally (after setup in wgpu);
hidden login launches do not raise it, and Send Feedback can revisit it. A marker
alone is an **unclean exit, not a confirmed crash**. Rust panic summaries remain
bounded and home-path redacted. Copy is local. Add to Feedback/message appends
visible editable text, preserving draft/contact and respecting busy/8,000-character
limits; only explicit Send shares it with the already displayed app/system context.
Dismiss removes prior evidence only; Later/closing retains it. No telemetry or
startup upload is added. OS report discovery was not part of this slice; later
an unclean exit's review adds the prior session's own OS crash report through the
shared `crash_diagnostics` summarizer: macOS DiagnosticReports, Windows Error
Reporting, and on Linux Apport (`/var/crash`, `~/.cache/apport`, as shipping) or
else systemd-coredump (`coredumpctl --json=short list`, bounded to 1.5 s).

| Platform | Implementation / verification |
| --- | --- |
| macOS | AppKit startup/Quit/restart and Unix shutdown implemented; a visible launch with evidence opens Send Feedback with the native hosts' token-drawn review card (title, `.help-text`, 128 pt mono summary scroller, Copy summary / Add to message / Dismiss diagnostics with leading shipping icons, refusal note) in place of the earlier `NSAlert`; physical logoff/restart unverified |
| Windows | Shared wgpu review and Windows shutdown watcher implemented; classifier/cancellation/ownership unit tests run on Linux, actual Windows compilation/session-end delivery unverified locally |
| Windows (Win32) | `live.rs` starts the session in the elected primary and cleans it in `stop()` before releasing election; a visible non-setup launch with evidence opens Send Feedback, whose review card (`feedback.rs`, GTK's title, `.help-text`, 128 px mono summary scroller, Copy summary / Add to message / Dismiss diagnostics, refusal alert) is in UI Automation. Verified on Windows 11 with a disposable profile under UIA: forced kill then relaunch opens the review, Add and Dismiss work, clean Quit and `WM_QUERYENDSESSION` before a kill leave no review, cancelled `WM_ENDSESSION` restores it; a real logoff is unverified |
| Linux X11 | Verified on private X11/software GL: both appearances/default and minimum size, redaction, secondary ownership, copy/add without network, retained evidence, dismiss, accepted Quit and SIGTERM; Rust subprocess panic/TERM/HUP/INT/KILL and disarmed replacement tests pass |
| Linux Wayland | Shared review/session/Unix shutdown implemented, live-host review/input/shutdown unverified; existing capture and hidden-startup gates remain |

`apps/native/x11_crash_smoke.py` seeds retained panic text, rather than inducing an
actual host panic. Isolated Rust subprocess tests exercise the installed panic and
signal handlers. These checks do not close lifecycle/privacy physical-platform
acceptance or establish installed-data migration, OS exception collection or a
renderer choice. Reproduction commands are in `apps/native/README.md`.

No renderer is selected for these platforms yet. The same fixture scenes, token
resources, resource budgets, visual checkpoints and input scripts are mandatory.

The first domain slice now extracts shipping settings types/defaults/migrations
and persistence into `captures-settings`, with a versioned `captures-settings-ffi`
static library for AppKit. Both native Preferences screens edit a separate
development settings file. Shared custom-theme derivation is checked against
TypeScript-generated golden values. This advances settings persistence and
presentation, not lifecycle/capture integration or full Preferences acceptance;
all checklist gates above remain open until end-to-end verification.

The next shared-core slice moves history metadata, 30-day retention, atomic
artifact replacement, recording recovery, and basic sRGB PNG/thumbnail encoding
into `captures-history`. The shipping desktop delegates to it; callers provide
their own history root and presentation URLs. Native capture integration can use
the same lifecycle without accessing installed history. This extraction alone
adds no native capture UI and closes no platform gate.

Screenshot editor draft storage now also lives in `captures-history::editor_draft`.
The shipping Tauri commands delegate save/load/discard and asset reads to this
shared module, supplying their existing directory and protocol URLs. The v1
manifest, opaque document JSON, incremental PNG assets, limits and broken-draft
cleanup policy are unchanged. Callers can use isolated native development roots;
no installed-data migration occurs. Each file is replaced atomically, but the
whole draft is not a transaction: the existing prune/assets/manifest write order
is preserved. Portable filesystem tests cover compatibility, byte preservation,
error paths and root isolation. This is an editor persistence prerequisite, not
a native document model or editor UI. Native editor recovery acceptance remains
open on macOS, Windows, X11 and Wayland; no platform parity gate is closed.

Recording platform dispatch, microphone enumeration and capability/exclusion
policy now live in `captures-recording-platform`; the shipping host delegates to the
same macOS ScreenCaptureKit and Windows/Linux xcap engines. Hosts still own
permissions, worker scheduling, window exclusion, recording lifecycle and media
finalization. This behavior-preserving extraction does not connect the native
Record button or close a recording acceptance gate.

The wgpu host's serialized session worker lives in
`captures-recording-platform::worker`. It owns blocking session operations and the
recovery lease; hosts supply tool discovery, a UI-loop wake and a capture-generation
check. Tool discovery stays off the UI thread. First-frame portal region selection
queues owned pixels and a reply channel, then waits cancellation-aware; terminal
retirement releases the lease without deleting recoverable media. The wgpu adapter
still wakes its root viewport even while an editor is active. GTK can reuse this
worker, but its live Record controls and HUD remain unconnected. AppKit's existing
worker and the shipping Tauri host are unchanged.

Native recording microphone mute now shares one `RecordingSession` operation
across AppKit and wgpu. Running changes durably complete the accepted segment,
persist only `audio.microphone_muted`, then reopen with the same target/options;
paused changes stay paused, unchanged values do not rotate, and stale generation,
invalid-state, missing-device and reopen-failure paths preserve recovery media. A
reopen failure leaves the take paused with the error on the HUD (see the failure
and retry slice below).
Both 430×102 HUDs expose Mute/Unmute names, selected muted state, lifecycle busy
gating and an explicit mic-less explanation. Status: macOS AppKit and Windows are
implemented / unverified on physical hosts; Linux X11 is verified on the private
software-rendered Xvfb desktop with a disposable PulseAudio null-sink microphone;
Wayland remains gated with native live capture. A synthetic tone verifies decoded
audible/silent/audible intervals across mute/unmute, not physical microphone
fidelity or gapless device/encoder transitions.

The shared recording session also exposes a read-only live microphone peak through
`microphone_level` on the existing v1 recording request: `{microphone_peak}` is
finite in 0–1, and zero for countdown, pause, stopped/failed/discarded, muted or
mic-less sessions. The engine clears a disconnected microphone's meter while
retaining its warning and captured media. Both HUDs sample the existing serialized
session worker at up to 10 Hz while visible and unmuted, with one read in flight.
Their neutral fixed-glass meters clear during pause, mute and lifecycle work;
stale completions cannot revive a previous take. Hidden controls retain only the
existing warning polling cadence. Private X11 virtual-audio tests check changing
volume, silence, mute/unmute and pause alongside decoded media. Physical macOS and
Windows microphones, accessibility and Wayland acceptance remain open.

The opt-in `--live` workspace now connects full-display PNG capture and local
screenshot history on both native hosts through `captures-app`. It includes
explicit copy, export, reveal and history deletion while keeping exports and the
installed app's data separate. Image decode and capture/file operations run
off the UI thread. It preserves permission/session checks and hides its window
before capture. Wayland capture remains gated by the candidate's missing window
visibility support. Automatic copy and output folder/format preferences are now
connected; JPEG/WebP encoding is shared with the legacy host and history remains
lossless PNG. Screenshot countdown and temporary global Escape now share Rust
deadlines, generation invalidation, and a cancellation/commit boundary across
hosts; native countdown windows use the fixed media palette. Both hosts use the
shipping "Screenshot in" / "Recording starts in" headings and hold "Cancelling…"
for the shipping 180 ms exit window after Escape, fading in and out as shipped.
HUD, tray, guidance and Preferences copy follow the shipping strings, and recording
times use the shared `h:mm:ss` formatter. The HUD's Delete recording asks the
shipping "Delete recording?" question before discarding a take (AppKit alert,
wgpu confirmation window). Real mixed-DPI,
focus, compositor, accessibility, and animation acceptance remains open.
Cursor inclusion now shares sampling/compositing with the shipping host (macOS
and Windows system pixels, X11 synthetic arrow). Full region/window parity, recording, editor,
preview-stack interactions and full UI/UX parity are still open; this slice closes no complete
platform acceptance row. Hardware capture and clipboard tests remain required.

Both hosts now connect retained screenshot mini-preview stacks, backed by shared
Rust membership, layout and visibility policy. Copy uses full pixels; Save reads current output
preferences and becomes Reveal after export; Edit opens that screenshot directly;
Dismiss preserves history and exports. Edit leaves a hidden workspace hidden and
does not switch Preferences or change the selected History item. It reuses the
existing native editor/session rather than reimporting media or resetting drafts.
AppKit real-bridge tests cover a different selected History item and refocusing
pending crop edits; wgpu tests exercise the dispatcher, stale/busy guards, target
identity and root visibility commands. Private-X11 checks direct editor focus,
repeat activation, unchanged History and clean close. Physical-platform focus,
accessibility and Wayland live acceptance remain open.
Dragging a collapsed pile now changes its expansion anchor and control side on
both native hosts through `preview::move_collapsed_stack` (AppKit uses
`captures_preview_move_v1`). The shipping ±0.2 gravity/side thresholds retain the
previous corner through the center band. Anchor conversion keeps the front card
fixed; arrival, cancellation and expansion retain the dragged position, while an
empty stack or changed placement preference returns to the configured corner.
The private-X11 stack smoke crosses the screen thresholds, copies distinct oldest
and newest pixels from the new order and clears through the relocated toolbar,
without deleting History or exports. AppKit has window/ABI regressions and fixtures;
physical macOS/Windows/X11, Wayland placement and accessibility acceptance remain open.
The native chrome now follows the shipping Tauri card rather than a permanent
button footer: full-bleed cover images, idle dimensions, hover-revealed corner
icons and centered Copy/Save file/Show in Folder controls. Saved cards expose
Close plus Delete; unsaved Delete only dismisses. Right placements mirror the
corner controls. The stack toolbar appears only for two or more expanded
previews: an outer Clear all icon (tooltip "Clear all") and a Minimize icon that
swaps to a "Show less" label and widens inward on hover or focus with the
shipping width/crossfade morph. Card icons (Close, Delete, Edit) and Clear all show the shipping
instant glass tip, on hover or keyboard focus with no delay: centered, above
the icon in bottom-anchored stacks and below it in top-anchored ones, fading
and nudging 2 pt (`.icon-button::after`). AppKit and wgpu share this chip with
the recording HUD's tooltip; the system/egui hover texts are gone, including
the native-only "Click to expand; drag to move the preview pile", "Drag the
original file to another app", overflow-cue, metadata and Copy/Save tips that
shipping lacks. `captures_app::preview_chrome` owns the tip geometry.
AppKit's glass chips now measure and paint one attributed string rather than
placing a separate truncating text-field cell inside the measured chip. The
mini-preview Delete and recording-HUD Hide controls fixtures exposed visible
ellipses despite correct stored copy; the HUD regression now inspects the final
letter's painted height. Font/padding tokens, placement, mouse transparency and
hover animations remain unchanged. The regression passes in
[macOS CI](https://github.com/joswayski/captures/actions/runs/38262922016); inspected
top/bottom Delete and Hide controls fixtures show full copy. The overall run still
has five existing VideoToolbox recording-export failures. Windows, X11 and Wayland
retain the unchanged egui tooltip path. Physical cross-platform text/accessibility
acceptance remains open.
When an expanded stack overflows, centered chevron cues at the window edges
("Show older captures" / "Show newer captures", swapped for top placements)
scroll one card slot; `captures_app::preview` owns the edge tolerance, slot
target and copy for both hosts.
AppKit and wgpu use the same 12-point radius token and fixed-glass palette.
X11 checks exercise four corners, overflow, exact pixels, nonactivating actions,
idle/hover media contrast and repeat outbound drags that start right after a
control click (see [handoff](native-preview-handoff.md)). AppKit fixture coverage
checks mirrored geometry, hidden controls and in-place saved-state updates;
macOS CI must verify it. Windows physical presentation and input, screen-reader
and physical keyboard traversal on nonactivating panels (see the keyboard slice
below), and Wayland live-host rendering
remain unverified. Cards now show shared `W × H · size` metadata, the shipping
"Copied to clipboard" chip with Copy hidden while the clipboard still holds that
capture, and a one-second ✓ Saved confirmation. Ownership follows the shared
`captures_app::clipboard` model: the macOS pasteboard change count, the Windows
clipboard sequence number, or on Linux a host write counter plus a throttled
pixel comparison that notices other apps replacing the clipboard. New cards play
the shipping arrival (see the motion slice).

Windows/Linux mini-preview Edit no longer waits for Copy, Save or Show in Folder,
on the same card or another card. Main actions still wait for their busy state;
the OS file-drag and Trash gates are unchanged. Editor admission still rejects
stale generations, capture selection/acquisition and recording startup/restart,
recovery and an external-media import whose open-editor snapshot is in flight.
Active and paused recording do not block Edit. Renderer-input and runtime
regressions exercise these states with real screenshot-editor source loading;
their held worker states are injected, not physical clipboard/export timing.
AppKit is unchanged by this slice. Windows/Wayland and physical acceptance
remain separate from the shared code and private-X11 checks.

Editor presence, hover media and stale-pointer suppression now follow the
shipping `ThumbnailCard`, with rules in `captures_app::preview_chrome` (AppKit
through the `captures_preview_editor_*`, `_hover_lock_v1`,
`_icon_tooltip_frame_v1` and `_hover_media_v1` ABI):

- **Editor presence.** While a screenshot editor window shows a card's capture
  (visible or minimized), its Edit icon morphs into the "In editor" pill and
  the card gains the 2 pt accent ring with its glow (`.thumbnail-editor-active`).
  Hover or focus offers "Show in editor", which focuses the existing editor;
  the click that opened it keeps the passive label until the pointer leaves.
  Closing the editor plays the shipping 550 ms leave (the ring eases out, the
  pill shrinks and ignores clicks), then the plain Edit icon lingers for 3 s
  without hover. wgpu reads its open-editor map each frame; AppKit's screenshot
  editor reports presence changes to the preview controller. The optimistic
  morph while an editor opens is not separate: presence arrives in the same
  frame (wgpu) or after the settings read (AppKit). Shipping's viewer-active
  ring has no emitter in the shipping backend, so it has no native equivalent.
  Ring and pill appear on expanded cards only. AppKit carries a surviving
  generation's in-flight badge width, original morph clock and ring fade across
  settings/stack rebuilds rather than snapping or replaying them. Reduced motion
  settles immediately; replacement generations cannot inherit those transitions.
  The normal/reduced rebuild regression services the idle panel before starting
  the morph, then observes an intermediate width between 70 and 280 ms instead
  of assuming a timer fired before a fixed 70 ms run-loop deadline. It rebuilds
  immediately without intervening display/flush work and checks both directions
  against the original 280 ms clock. Settlement observes the exact delivered
  endpoint before a restarted clock could finish, rather than assuming the last
  timer fired by the original +300 ms run-loop deadline. The hosted diagnostic
  reproduced stale endpoint samples with preserved clocks and valid timers
  49–77 ms overdue. Missing intermediate frames and samples too late to
  distinguish a restarted clock still fail rather than bypass continuity.
  Rendering follows the timing assertions. This checks an already-serviced
  preview, not cold-presentation latency or animation smoothness; servicing idle
  alone did not reliably prevent the hosted test's delayed first timer delivery.
  Cold-presentation latency and the reported physical-Mac suite timeouts remain
  unresolved; cross-platform presentation acceptance remains open.
- **Hover media.** Hover or focus applies `blur(2px) brightness(.5)
  scale(1.015)` over the shipping 180/220 ms transitions. AppKit uses a Core
  Image Gaussian blur on the image layer, a 50% black layer and a clipped
  scale. wgpu fades in a card-sized copy blurred off the UI thread (a real
  2 pt Gaussian that fades past the card edge, composited over the card
  fill) over the darkened, scaled sharp image.
- **Stale-pointer suppression.** After an expand or a new card, hover chrome
  and the blur stay idle until the pointer moves 4 pt from its first sample or
  leaves the stack (`data-thumbnail-suppress-card-hover`); a pointer already
  outside releases it at once, and keyboard focus still reveals chrome.

The Show less morph now follows shipping's toolbar lifecycle rules on both hosts:
Collapse holds the full 92 pt label while leaving; enter, last-card exit and Clear
hold the 28 pt icon without accepting hover/focus morphs. Idle interaction resumes
after entrance. AppKit also rejects an obsolete entrance completion after a newer
exit/Clear starts, preventing it from unlocking the disappearing controls. Shared
Rust and native UI regressions cover the locked shapes and idle resumption;
`x11_preview_smoke.py --stack --record-stack-motion` records leaving-pointer and
held-hover expansion scenarios on the disposable desktop. AppKit CI must exercise
its window regressions; Windows/Wayland share the egui path but physical input,
presentation and accessibility acceptance remain open. This does not close the
visual parity gate.

The idle-hover follow-up fixes wgpu's interrupted Show less morph: leaving
mid-animation previously switched easing formulas and jumped the drawn width
from about 77 pt to 28 pt, then jumped back on reentry. Width and label opacity now
retarget from their sampled presentation values, following AppKit's existing
behavior. Lifecycle overrides and Reduce Motion still snap to their forced shapes.
The existing rendered-output regression checks both reversal directions for
width and opacity, and the same X11 recording now includes three rapid
hover/leave/reentry cycles at each corner. AppKit is unchanged; Windows and
Wayland share the corrected wgpu path but host acceptance remains open.
Share/sign-in UI is deliberately outside this slice.
Show less/expand preserves capture order, overflow scrolls without a
count cap, and Clear all dismisses only snapshotted IDs, not later captures.
The Clear all presentation follow-up mirrors shipping [#1023](https://github.com/joswayski/captures/pull/1023):
AppKit freezes the presented media and card layers; wgpu carries per-card filter,
scale, arrival blur and pose snapshots into its exits. Neither forces idle cards
into hover dimming, and both compose the streak relative to its first frame to
avoid double-applying hover scale. Close/Delete keep their existing behavior.
Directed tests distinguish idle, partial and full hover, independent scale,
partial opacity/pose, top/bottom staggers and later captures. The private-X11
stack smoke covers retained bytes and new captures in all four corners; its
optional `--record-clear` records only that disposable desktop. AppKit tests
require macOS execution. Windows and physical macOS/X11 animation acceptance,
mixed-DPI and accessibility remain open; Wayland preview positioning is still
unsupported. Recording-ready notices are separate, not video-stack coverage.
Optimized llvmpipe recordings retain the base media treatment but skip exit
frames (roughly 130–170 ms between major paint changes in the right-edge sample).
They do not establish smooth-motion acceptance; CPU effect preparation remains
a performance follow-up. The reduced-motion smoke also reacquires the restored
X11 window after a failed Trash instead of sampling its destroyed predecessor.
Reveal uses the current exported path, with file checks off the UI thread and
guarded async completion. A missing export reports an error without another save
or removal of the capture. Saves through History also update the preview action.
AppKit selects the export in Finder; Windows uses Explorer selection; Linux asks
the session's `org.freedesktop.FileManager1.ShowItems` implementer to select the
`file://` URI, as shipping `reveal_item_in_dir` does, and opens the parent
directory with `xdg-open` when no file manager answers. Private X11 checks both the
exact ShowItems URI and the fallback; file-manager behavior on physical desktops
remains unverified.
Trash uses the shared `trash_preview` operation: move the explicit saved export
to OS trash, then dismiss that card; unsaved cards only dismiss. Private History
bytes and metadata remain untouched, matching shipping screenshot Trash rather
than Delete from History. Saved-path snapshots and in-flight/presentation guards
reject stale actions and callbacks. Missing exports and OS errors keep the card
available for retry; directories, symlinks and private History paths are rejected.
The existing trash backend may request Finder automation permission on macOS;
Windows isolates its COM initialization on a fresh worker thread. Private-X11
smoke uses disposable XDG Trash and checks exact bytes and `.trashinfo` paths,
failure/retry, focus and History preservation. Actual Finder/Recycle Bin behavior
and Wayland desktop interaction remain unverified, not completed parity gates.
The four corner placements use actual monitor work areas. Private-X11
tests exercise placement, focus, minimized-root actions, exact capture inclusion/
exclusion and cancellation. AppKit tests cover panel/decode/action
lifecycles and fixed-glass rendering. Windows runtime, physical macOS, mixed-DPI,
screen-reader and compositor acceptance remain open; Wayland stays unsupported.
Overlapping native exits now hold each survivor's current presentation, including
zero, until the second exit is motion-ready; pruning rebases offsets without
displacing the surviving cards. AppKit's presentation-layer fixtures now select
motion through an internal preference reader and restore it afterwards, without
changing the runner's desktop accessibility settings. The wgpu three-card
private-X11 probe acknowledges both exact
artifact exits, verifies the second starts before the first settle, and compares
survivor edge pixels through the overlapping hold at all four corners. The probe
now observes past the first exit's 2.9-second completion, not just its earlier
settle deadline: wgpu retains finished slots until the whole removal batch fits
behind every remaining visible card (`far-edge index + shift >= removed slots`).
Trash replies use the same pruning path; filesystem Trash timing is unchanged.
Exit/settle wake-ups continue until the viewport can shrink, including the shorter
fallback exit, without polling once only a Trash reply remains. Clear all keeps
the slots needed by remaining staggered exits; reduced motion still
settles immediately. AppKit already retains its panel until the latest rebuild
deadline and is unchanged. This is shared Windows/X11 wgpu behavior, with live
software-X11 evidence; physical Windows/macOS and Wayland previews remain open.
wgpu also retains a revealed control's press/release eligibility when its card moves in the
input-consuming pass; never-revealed and busy controls remain inactive. Delete
does not prepare unused Close streak textures. These checks do not close the
physical-host, accessibility or performance acceptance gates.
Collapsed front-card drag and hover fan are connected on AppKit and wgpu. The
shared Rust pose expands rear-card spacing from 13 to 16 points in the correct
direction for top and bottom anchors while leaving the front card and window
fixed. Rear cards remain noninteractive; press/drag holds the fan open. Both
hosts settle a 200 ms transition. AppKit follows the system Reduce Motion setting;
wgpu supports explicit `--reduced-motion` and reads Windows client-area animation
or the Linux Settings portal's standardized reduced-motion preference off the UI
thread on live startup and workspace foreground return. Reads coalesce, never
write settings, and retain the last known value if temporarily unavailable.
Live wgpu also subscribes to changes for the life of the process
(`captures_session::watch_reduced_motion`), so a change applies while the workspace
stays unfocused: on Windows a hidden top-level window on its own thread receives the
`WM_SETTINGCHANGE` broadcast for `SPI_SETCLIENTAREAANIMATION` (message-only windows
miss broadcasts) and re-reads it; on Linux a session-bus thread takes the Settings
portal's `SettingChanged` signal for `org.freedesktop.appearance` / `reduced-motion`
and applies its value without another read. Neither polls. Where no notification
source exists (no session bus or portal, or a portal that never emits the key), the
foreground re-read remains the only refresh; macOS AppKit reads
`accessibilityDisplayShouldReduceMotion` at each animation, so it is always current.
Fixtures stay independent of the host preference. Linux desktops without that key
use ordinary motion unless explicitly overridden. The private-X11 system-motion
smoke checks startup, foreground refresh and unfocused `SettingChanged` signals; the
Windows watcher is compiled only by Windows CI, and physical Windows/Linux
accessibility acceptance remains open.
Reduced motion switches immediately. AppKit
uses native frame animation; wgpu repaints only while egui's transition is active.
Both hosts also paint the shipping `glass-strong-solid` depth overlay on compact
rear cards: shared Rust calculates `min(.72, poseDepth * .14)`, with no shade on
the front or expanded images. AppKit uses a clipped native view overlay; wgpu
paints the same token over the retained image without altering source pixels.
This connects translation and depth shading; the preview effects slice below
adds the 3D tilt, depth blur, shadows and hover glow. The hover fan now eases over
`--stack-fan-dur`/`--stack-fan-ease` (`--dur-3`, `--ease-standard`) with shipping's
16 ms stagger per layer: the transform, glow and position wait `pose depth × 16 ms`
and the media blur `slot depth × 16 ms` (shared `preview_motion::StackFan`, which
retargets each card from where it is; AppKit delays each layer's Core Animation).
Expand clears the blur each card had on screen when it began, usually the fanned
pile's (`thumbnail-card-expand-blur` from `--thumbnail-stack-expand-blur-from`), over
the 0.52 s flight; wgpu also starts the flight from the fanned pose. Carrying the
pile now plays shipping's drag sway: once the fan has held open for its gather
(`--stack-fan-dur` plus the deepest layer's stagger), the rear cards lean with the
pointer's velocity through the shared under-damped spring
(`preview_motion::DragSway`, `captures_preview_drag_sway_tick_v1`) and the
`.thumbnail-stack-drag-sway` pose (`collapsed_card_sway_pose`,
`captures_preview_pile_sway_pose_v1`); dropping eases the lean back over the fan's
staggered transition. wgpu ticks the spring once per frame from desktop pointer
samples; AppKit on a display-rate timer that stops once the lean settles. Reduce
Motion never leans. Shipping keeps the pile on the primary
monitor; both hosts already open it on the capture display. Physical
AppKit, Windows and Wayland presentation/interaction are unverified; private X11
provides the Linux rendering/input evidence. The effects parity gate remains open.

### Preview effects fidelity — connected, acceptance open

The preview stack now draws its shipping CSS filters, box shadows and 3D pile
tilt from the shipping values instead of approximations:

- **3D pile tilt.** `captures-app::preview::collapsed_card_pose` also returns the
  whole `translate3d rotateZ rotateX scale` pose seen through `perspective: 900px`
  as a 2D projective map (`captures_preview_pile_projection_v1`), so the
  `rotateX` tilt keeps its keystone instead of the old vertical squash. AppKit sets
  it as the card layer's `CATransform3D` (Core Animation divides by w); wgpu
  tessellates each rear card flat and moves its vertices through the map. Unit tests
  compare the map with a direct CSS 3D evaluation.
- **Rear-card depth blur.** `filter: blur(pose × 1.15px)`, `× 0.75px` while the
  pile fans (`captures_preview_pile_media_blur_v1`). AppKit animates the media's
  Core Image Gaussian with the fan and the list ↔ pile flight. wgpu builds real
  Gaussians of the card media once per radius and cross-fades the two nearest
  prepared radii while a transition runs; settled frames show the exact radius.
- **Gaussian blur in wgpu.** `effects::gaussian_blur` is a separable Gaussian
  (σ = the CSS radius, transparent past the element like a CSS filter). It
  replaces `fast_blur` for the hover media and the averaged offset copies of the
  Close streak, which now steps through the shipping `feGaussianBlur
  stdDeviation="3.5/8/14 0"` filters at each keyframe midpoint (CSS cannot
  interpolate `url()` filters), dropping the hover brightness after the first step
  as shipping does. Blurs of a point or more run at one pixel per point. AppKit's
  streak still uses `CIMotionBlur`.
- **Box shadows.** `prepare.mjs` exports every `box-shadow` token plus the preview's
  `--thumbnail-card-shadow` (read from the shipping rule). Cards (expanded, pile and
  exiting), card icon buttons (`--shadow-sm`), main actions (`--shadow-md`), the
  editor control and pill, stack toolbar buttons (`--thumbnail-control-shadow`,
  which fades within the toolbar's 16 px window margin; GTK uses `--shadow-sm`),
  overflow cues (`--glass-shadow`)
  and the capture guidance chip draw them (AppKit's present editor pill keeps only
  its accent glow, without `--shadow-sm`). AppKit uses one masked shadow sublayer
  per layer (`shadowRadius` = blur / 2, clipped outside the element like CSS);
  wgpu draws cached Gaussian masks (σ = blur / 2) cut out under the element and
  mapped through the card's transform. The hovered or pressed pile adds shipping's
  `0 0 0 1px rgba(accent, .55), 0 0 22px rgba(accent, .28)` on every card.

Masks and blurs are built once per size or radius, so settled frames stay idle.
- **Arrival blur.** `thumbnail-arrive`'s `filter: blur(3px → 0)` plays on the
  media: AppKit animates a second Core Image Gaussian that is removed once the
  card lands; wgpu cross-fades a copy blurred at 3 pt (built with the hover blur
  off the UI thread) out as the radius falls. The card's border and chrome are not
  blurred.
- **History hover shadow.** `.history-card` draws `--shadow-sm` and eases to
  `--shadow-md` with the hover lift (`--dur-3`, `--ease-standard`). Both hosts
  cross-fade the two token shadows instead of interpolating each layer, so their
  cached masks serve every frame.

Still open: `backdrop-filter` glass (wgpu cannot read the desktop behind its
window; AppKit's `NSVisualEffectView` materials add their own tint over the 82–93%
opaque token fills, so neither host blurs the backdrop yet). Verified with Rust unit
tests, `node --test scripts/native-tokens.test.mjs` and the private-X11 preview
smoke; AppKit XCTests run only in macOS CI, and physical macOS/Windows/Wayland
visual acceptance remains open.

### Outbound preview file dragging — connected, acceptance open

Expanded screenshot media starts a COPY-only native file drag; collapsed piles
still move. Shared preparation chooses the saved artifact, otherwise copies the
full PNG or recording media (never the poster) to a unique retained export.
Temporary exports survive completion and History deletion and are cleaned at
the next startup. This is not a new recording-preview presentation slice.

AppKit uses `NSDraggingSource`; wgpu uses Windows `drag` 2.1.1/OLE and a private
winit 0.30.13 patch for XDND and Wayland, on the window's existing connection.
wgpu preparation runs off the UI thread and checks the originating press before
starting; both hosts guard completion by artifact generation. Only an accepted
external COPY dismisses. Own-app drops retain, and a drop back on the stack
lands the card in the slot under the pointer (see below; it shook for 420 ms
until November 2026). Native completion resets consumed pointer
state; X11 cancellation, disappearing targets and missing Finished have bounded
cleanup. See `apps/native/wgpu/vendor/README.md` for provenance/update obligations.

While a card's file is out, its slot plays the drag style chosen in
Preferences (`mini_preview_drag_style`, shared `preview_drag_style`):
Dock gap (default since November 2026; the card lifts, holds a 50 ms beat,
then leaves while its slot eases shut on an ease-in-out curve), Frosted imprint
(the card's glass and chrome leave, the capture stays as a blurred
half-strength imprint inside a hairline) or Quiet well (a recessed tile with
the shared `drag-out` glyph). This replaces the Tauri-era transparent shell
with its buttons, at the maintainer's request (November 2026). An accepted
external drop keeps the card until its fade and slot close have played; older
cards glide toward the anchored edge by `closing_shift`, so the rebuilt stack
lands on the same positions with no snap, for top and bottom corners. Cancel,
retain and reject return the card. A drop back on the stack (reject) lands it
in the slot under the pointer (`preview_drag_style::drop_index`), at the
maintainer's request: a dock whose gap has closed moves the card there at once
and reopens the gap there, otherwise the cards it passes glide aside
(`Reorder::landing`) while it returns; the order commits through
`PreviewStack::move_card` as a reorder does. A mostly vertical press
on an expanded stack of two or more carries the card up or down
(`preview_drag_style::Reorder`) and commits `PreviewStack::move_card`; a
horizontal press, a lone card, or a carry that leaves the stack starts the
file drag. Preferences shows a looping demo tile per style (still under reduced
motion, ticking only while visible). A new card generation, even at the same ID
and path, cannot inherit an old source's drag pose or completion.

| Host | Drag styles, reorder and Preferences picker (November 2026) |
| --- | --- |
| macOS | AppKit. XCTest on the maintainer's MacBook: each style's accepted drop at top and bottom corners (no frame moves the older card more than 0.6 of a slot), reorder in both orientations and its escape, style-only setting changes keep the panel; full suite 658 run, 0 failures. Real pointer drags into another app, the live demo loop and VoiceOver unverified |
| Windows | Win32/Direct2D. Unit tests under Wine (positions after a closed slot for top and bottom stacks, outcome mapping, reorder commit, UIA radio group); Wine renders of each style, a top-stack slot close, a reorder and the Preferences row. Wine draws no Gaussian blur or layer opacity. Real OLE drags, mouse reorder and Narrator unverified |
| X11 | GTK4. Unit tests (slot hand-off, closing offsets, reorder commit, Preferences save) and a live Xvfb + picom run: reorder, reorder escaping to a file drag, cancel, and an accepted drop that closed its slot and shrank the window keeping its bottom edge. Physical desktop and Orca unverified |
| Wayland | GTK4 code path compiled (including layer-shell); the reorder hand-off through `gdk::Drag::begin` and the post-drop shrink were not run |

| Host | Implementation | Verification / remaining acceptance |
| --- | --- | --- |
| macOS | AppKit source, async identity guards, COPY/landing policy | XCTest lifecycle cases added; physical Finder transfer still unverified |
| Windows | GUI-thread OLE adapter, retained window, preloaded icon | Isolated adapter cross-compiled; real Explorer transfer and mixed-DPI own-window classification unverified |
| X11 | wgpu bridge, same-connection XDND, Escape/timeout recovery | Real private-X11 original-byte and Unicode saved-path transfers, self-drop, reject/cancel/target loss/repeat; physical desktop acceptance open |
| Wayland | Same-connection source and serial, own-offer completion, five-second post-drop deadline | Headless Sway → independent GTK receiver verifies exact URI/bytes, reject/cancel/repeat/self-drop, target loss and missing-Finished recovery; full capture host and physical compositor acceptance open |

Windows classifies the final cursor against viewport rectangles conservatively;
mixed-DPI/overlapping windows need physical verification. Wayland tests exercise
protocol recovery on one disposable compositor, not a physical desktop or the
full capture host. No shipping Tauri behavior or parity gate changes.

### Direct History file dragging — connected, acceptance open

Shipping Tauri and both native History grids offer a capture's file directly
from its thumbnail, without Restore. Screenshot, GIF and video sources reuse
the mini-preview COPY transport and persisted-media preparation; posters are
only drag images. Saved files win, otherwise private media is retained until
the next startup. Every drop outcome leaves History and any mini preview intact.
Clicks still open the editor; action controls, missing recordings and busy cards
cannot start a drag. AppKit delays click dispatch until release and checks the
same press/artifact before publishing asynchronous preparation; virtualized or
released cards reject late results. wgpu reuses the event-loop press guards and
an independent History completion channel, never preview dismissal callbacks.
X11 and Wayland same-app COPY adapters now deliver hovered/dropped file events
to the editor, rather than only acknowledging the drop to the source.

| Host | Implementation | Verification / remaining acceptance |
| --- | --- | --- |
| macOS | AppKit History thumbnail source and worker preparation | XCTest click/drag, file URL, COPY-only, stale/removal and missing/busy cases added; macOS compilation and physical transfer not run in the Linux orb |
| Windows | wgpu History source through existing OLE adapter | Shared gesture tests; Windows host compilation, Explorer transfer and mixed-DPI History drops unverified |
| X11 | wgpu History source through existing XDND adapter | Private-X11 History smoke passes original bytes, saved Unicode paths, repeat/cancel, no Restore and a persisted editor layer with its existing preview retained; physical desktop acceptance open |
| Wayland | wgpu History source through existing serial-bound adapter | Disposable compositor protocol smoke passes external URI/bytes, repeated/cancelled/rejected/timed-out/disappeared targets and same-app file delivery to a different window; live History-host execution and physical acceptance unverified |

No platform parity gate closes from shared source or unit tests alone.

The resident lifecycle slice adds live-only menu-bar/tray actions and three
persisted screenshot shortcuts. One Rust dispatcher owns capture-launch and
temporary Escape delivery; native event loops drain queued actions. Focused
Preferences and capture preparation suppress launch keys. Hidden capture restores
hidden state; explicit Quit drains accepted work and drops shortcuts/tray.
Linux uses session D-Bus SNI/KSNI, requires a registered host before close-to-hide,
and recovers a hidden root when the host disappears. No watcher/host gives a
visible close-to-quit fallback. The private-X11 `--lifecycle` test uses real Xfce
SNI/DBusMenu and global input, not fake tray dispatch. AppKit has native menu,
focus, restoration and ordered-cleanup tests. Windows compilation/fixtures do
not replace real tray/input testing; physical Mac, Windows, Wayland, mixed-DPI
and accessibility acceptance remain open. Login items, physical OS shortcut
takeover acceptance and the other lifecycle checklist requirements remain open.

The live single-instance slice elects one native process per canonical History
root before starting UI, capture workers or global keys. Shared Rust uses an OS
file lock plus private Unix sockets / current-user Windows named pipes; no TCP
listener, fixture singleton or installed Tauri identity is added. Sender-relative
paths become absolute without requiring files to exist; the existing host queues
retain per-file errors, source deduplication and editor/draft safety. Empty
requests restore native workspace/Preferences or hidden recording controls.
Framing, queue length and whole-exchange deadlines are bounded; only a lock holder
reclaims a stale Unix socket. Acknowledgement means queued, not successfully
opened or durable across quit/crash. A lost acknowledgement is never retried
automatically. Event-loop wakes replace idle polling. Accepted quit stops delivery,
drains host workers, then releases the lock; cancelled quit retains the owner.
Windows connections now close synchronously at that boundary rather than leaving
dirty named-pipe handles in interprocess's background flush pool. The server keeps
its reply until the caller closes, within the existing exchange deadline; normal
callers consume the reply before closing. Timeout or shutdown abandons any unread
bytes without replaying an accepted request. This avoids an unbounded blocking
flush and preserves the protected current-user pipe permissions and wire format.
Rust tests exercise concurrent election, cross-process sender CWD, killed-owner
recovery, late wake registration, queue overflow, malformed/stalled peers and
ordered delivery. AppKit and Windows include executable-level CI smoke coverage;
until those jobs pass their runtime status is implemented / unverified. Linux X11
has private software-rendered editor/forwarding tests, not physical acceptance.
Wayland uses the same transport and host implementation but remains runtime/
presentation-unverified. Installed associations, physical input/accessibility
and full lifecycle/OS-integration acceptance remain open on all platforms.

The shortcut-editor slice adds all seven Preferences recorder rows to both hosts.
Rust owns modifier/key policy, cancellation, display tokens and persisted-field
validation, checked against 585 shipping TypeScript recording/display vectors.
AppKit intercepts focused recorder events before menu equivalents; wgpu observes
root winit physical keys before egui loses PrintScreen, keypad or Super identity.
Only an active focused recorder temporarily releases OS grabs, retaining desired
bindings and restoring the latest saved mapping on completion, cancellation or blur.
Preferences focus alone does not suppress capture. Registration failures
leave capture routing suspended and report an error. The recording bindings, then
storage-only, now open the capture menu in Record mode (see the recording shortcut
notes). The private-X11 `--lifecycle --shortcut-editing`
test covers real input, collision rejection, persistence and global reactivation;
AppKit XCTest covers controller/bridge semantics and both-appearance renders.
Physical Mac external/media keys, Windows real input, Wayland and screen-reader
acceptance remain open; this does not close the full Preferences/input gate.

The recording-shortcut follow-up connects all seven saved bindings to the shared
dispatcher and both hosts. Idle recording keys open the existing selector in
Record mode at the requested target. Within the selector, screenshot/recording
keys switch mode and target without replacing the flow, discarding the settled
region, or starting capture. Preparation, countdown and active recording remain
blocked; an active focused recorder releases all seven OS grabs. This does not add
recording control keys or close physical platform/input acceptance gates.

The native recording Restart slice replaces the current running or paused take
inside `captures-recording-platform`, retaining its target/options while deleting
only that recovery bundle's active and completed segments and resetting elapsed
time. AppKit and wgpu require confirmation, rearm global Escape on the accepted
flow generation, run the stored countdown, and preserve stale-start checks before
and after replacement-engine opening. Countdown cancellation discards the replaced
session. Private X11 exercises running/paused restart and replacement-only decoded
pixels; AppKit and Windows remain implemented but require native CI/hardware, and
Wayland remains gated by the existing native recording limitation. This does not
close the Recording HUD gate: physical accessibility/compositor acceptance remains
open; the later Screenshot and saved-notice slices below supply those controls.

The recording-ready notice slice connects successful finalization to a fixed-glass,
nonactivating top-right notice in both native hosts. Save file reuses the shared
original-recording export operation; saved state offers Show in Folder. Pending
saves pause the 15.2-second expiry; failure keeps retry available. Dismiss, expiry
and new capture only remove presentation, and stale callbacks cannot revive it.
Both hosts lay it out as the shipping single row (positive check tile, copy, Save
file / Show in Folder with its icon, and a quiet × dismiss). The "Recording
controls hidden" notice shares its copy and card size through `captures-app`
(`hidden_notice` on the recording HUD ABI for AppKit) and draws the shipping
accent tile, left-aligned copy and New Capture key chips.
Both hosts now honour `open_editor_after_recording` like the shipping app: a
finished take opens the recording editor, and the notice appears when a recording
editor closes (including editors opened from History). With the preference off,
no editor or notice appears. Private-X11 input tests exercise export byte equality,
failure/retry, missing exports, intercepted OS-reveal arguments, hidden-root expiry,
dismissal and capture cleanup; AppKit provides state and render fixtures. Both
hosts play the shipping lifecycle animation (see the motion slice). Physical
macOS/Windows, Wayland and accessibility acceptance remain open.

The launch notice slice adds the shipping "Captures is ready to use" pill to both
native hosts: fixed dark glass, a painted triangle caret pointing at the tray or
menu bar item, the saved New Capture shortcut as key chips, and Close. It appears
for 15 seconds after first-run setup completes and 5 seconds on a hidden,
tray-resident live launch without media. It never appears on a visible relaunch.
The Tauri placement policy and its tests moved into `captures_app::tray_notice`,
and AppKit reaches it through `captures_startup_notice_placement_v1`. AppKit uses a
nonactivating, floating, all-Spaces `NSPanel` anchored to the status item. It
flips coordinates at the ABI boundary and retries briefly while the item is
unplaced. wgpu uses a transparent, undecorated, always-on-top, nonactivating
viewport. On Windows it anchors to `TrayIcon::rect()` with the same retry. X11 has
no StatusNotifier rect, so it uses the panel-edge fallback. Private-X11 onboarding
smoke checks the setup-completion notice title, size, focus retention and Close
dismissal. AppKit has XCTest layout/copy/dismiss coverage. The macOS, Windows,
Wayland and quiet-login paths have not been verified on physical hosts.

The unanchored launch notice now follows the compact fallback selected for
shipping [#1026](https://github.com/joswayski/captures/pull/1026): a 296px-wide,
54px-minimum-height, left-aligned dark card, 10px corners, glass border and the
smaller shared drop shadow. Both hosts measure wrapped shortcut rows before
creating the native window and reserve space for the unchanged 28px Close control.
Actual anchors retain the centered pill/triangle, geometry and lifetime. No tray
coordinates are fabricated. The existing X11 onboarding smoke also exercises
long-shortcut quiet launches in both appearances and Close without activating
the hidden root (`--notices-only` runs the focused default/long-shortcut checks).
Broader onboarding runs did not complete consistently here around initial root
hiding/recovery input; the focused checks do not close that gate.
AppKit adds measured-layout XCTest coverage; it is source-only
in this Linux orb. Windows, Wayland and physical/macOS renderer acceptance remain
open; this presentation change is not updater/restart acceptance.

Native region recordings now retain a passive display-local guide from countdown
until finalization/discard/cancellation. AppKit and wgpu paint the fixed glass veil
and accent border strictly outside an outward-pixel-rounded transparent hole;
no centered stroke or antialias fringe enters recorded pixels. The guide does not
take focus or pointer input, survives pause/restart/hidden controls, and is absent
for window/display targets. Private-X11 checks cover the input shape, composited
inner-edge pixels, decoded MP4 corners, Hide/restore, and cleanup. AppKit has
alpha-channel render tests; physical macOS/Windows, fractional-DPI compositor and
multi-display acceptance remain open. Wayland remains gated.

The recording Hide slice keeps the accepted AppKit/wgpu session and capture-flow
generation alive while removing only its HUD. A 6.2-second click-through fixed-glass
notice replaces no controls. The menu bar/tray New Capture item, app reactivation and a
restore-only New Capture shortcut bring the HUD back; screenshot shortcuts and tray items
screenshot beside the take instead (see below), and no other busy shortcut is enabled.
Stop, Discard, Restart/countdown, session loss and teardown clear hidden state; generation
checks reject stale restoration. Linux requires a live SNI host and restores the HUD plus
workspace on host loss. Windows/AppKit physical acceptance remains open and Wayland stays gated.

The recording Screenshot slice gives an accepted recording a temporary child
capture generation instead of replacing or reopening its disarmed parent. The child
owns region selection, screenshot countdown, Escape and one persistence commit;
cancel, stale replies and cleanup cannot cancel or commit the recording generation.
AppKit and wgpu reuse the existing region capture, native History, mini-preview and
auto-copy paths while preserving running/paused, microphone, guide and hidden-control
state. AppKit and Windows use their capture-UI exclusion policy. X11 hides the HUD
and guide from the still image, but its selector remains visible in the ongoing
recording because X11 cannot exclude overlay windows. The wgpu child capture waits
for a completed root pass to retire its selector/countdown viewport, then settles
for 150 ms before reading pixels, matching the ordinary capture path's compositor
allowance. Escape still cancels the child during this wait without ending the take.
This applies to the Windows/X11/Wayland host; Wayland capture remains gated, and
AppKit keeps its separate native-window removal path. Private-X11 acceptance covers
running publication, paused countdown cancellation, selection Escape, asymmetric
saved pixels, same-session continuity, final decode and recovery cleanup. AppKit CI
renders/tests the enabled HUD; real macOS/Windows capture and Wayland remain open,
so this does not close the Recording HUD parity gate.

The screenshots during recording slices match shipping's screenshots beside a take.
Shipping's region, window and display shortcuts and `start_capture_from_tray` all call
`start_capture_inner(mode)` while `recording_session_is_active`, exactly as the recording
controls' Screenshot button does for region (`lib.rs` capture-shortcut handlers and
`start_capture_inner`). `captures_app::capture_error::screenshot_route` holds the rule,
with `display_route` for display's idle capture menu, and AppKit reads it through the
settings ABI: no session opens the region or window selector, or the capture menu on
Full screen for display; a running or paused take takes the screenshot beside it; a
take that is selecting, counting down, finalizing or in its editor refuses silently,
like `screenshot_capture_is_blocked` (`recording.rs`). The shared shortcut routes pass
every chord to the host while a take owns the capture flow, including while its
controls are hidden (see the busy capture slice below). The recording shortcuts and tray
items do nothing there (`prepare_capture_selector_inner` returns `CaptureInProgress`,
which they ignore), so a second recording cannot start. New Capture
restores hidden controls; with the controls showing it reports "capture already in
progress" in the "Captures" error dialog, as shipping's `open_capture_controls` does
(`capture_error::new_capture_route`). Only New Capture restores hidden controls; the
other tray items leave them hidden.

The busy capture slice matches what shipping does with a capture shortcut or tray item
while a capture is already open or in flight. `captures_app::capture_error::busy_route`
holds the rule (AppKit reads it through the settings ABI's `busy_capture_route`), and
the shared shortcut routes now deliver every chord to the host while a capture or
recording owns the flow (`CaptureShortcuts::set_capture_busy`), so shortcuts and tray
items take the same path:

- **Recapture.** Over an open region or window selector (`overlay_visible` /
  `should_recapture_visible_capture_ui`), Screenshot Region and Window open that
  selector again, and New Capture, Screenshot Display and the Record items open the
  capture menu (Record mode for Record), each on a frozen snapshot of the display under
  the pointer taken with the old selector still on screen. With the menu open, the
  shortcut of its own screenshot target (New Capture on Region) recaptures the menu the
  same way (`should_recapture_open_capture_menu`); other targets and modes switch it in
  place. That target is the one the menu opened on or its shortcuts and tray items last
  set, like shipping's selection summary (`open_menu_screenshot_target`); a target picked
  inside the menu does not change it. The old UI stays up until the new snapshot is ready, and a recaptured
  selection never counts down (`screenshot_countdown_seconds_for_capture_ui`). wgpu
  prepares the new session on the same capture generation and swaps the viewport when
  it arrives; AppKit keeps the old panel on screen with `sharingType = .readOnly` so it
  is in the snapshot, then closes it.
- **Beside a recording.** Screenshot Region and Window over the take's screenshot
  selector recapture it on its child generation; Screenshot Display saves the display
  under the pointer at once with the selector in it, then closes the selector.
- **Busy.** New Capture reports "capture already in progress" in the "Captures" dialog
  during a screenshot countdown, preparation or capture outside a recording, and
  during any recording state (`prepare_capture_selector_inner`), including a recording
  countdown or finalize. Screenshot Display reports it too outside a recording, since it
  opens the menu through the same path. Region, window and Record are refused silently
  (`screenshot_capture_is_blocked`, `CaptureInProgress`).
- **Concealed controls.** Shipping's `restore_hidden_recording_controls` shows the
  recording controls whenever their window is off screen, so New Capture during a
  screenshot beside a running or paused take brings back controls that the screenshot
  concealed (the default, without "include recording controls"); only with the
  controls showing does it report the busy take.

Shipping's brief preparing and capturing gaps race its prefetch and session maps (a
region shortcut there drops the stale session and starts again); native hosts treat
them like a countdown. Private-X11 acceptance (`x11_capture_smoke.py --recapture`) presses
the region shortcut over a live region selector and checks the new selector stays on the
frozen desktop after it changes, and the saved pixels are that desktop under the old
selector's veil, saved without a countdown; replaces
the selector with the window selector, New Capture and Screenshot Display; and during a
countdown checks the busy dialog and that other shortcuts start nothing. The
`--target-shortcuts` smoke checks the busy Screenshot Display dialog during a menu
countdown. The shared `busy_route` tests cover every action against every activity and
recording state; wgpu unit tests cover how its capture states map to those activities
and what each route requests, and AppKit XCTest covers the route through the settings
ABI and the recapture preferences. `x11_recording_smoke.py --display-screenshot-only`
checks, over the take's region selector, that New Capture brings the concealed controls
back without closing the selector and that Screenshot Display saves the display at once
without a countdown. The region and window recapture beside a recording and the menu
recapture's snapshot pixels have no end-to-end smoke. wgpu reuses the selector's
viewport for a recapture and repaints it when the new snapshot arrives. The AppKit side has not yet been built or run on macOS, and real macOS
and Windows capture, Wayland and multi-monitor acceptance remain open.

Each screenshot reuses the child generation above. Region and window open their normal
selector over the take on the display under the pointer with the current screenshot
preferences (the controls' Screenshot button keeps the recording's display); display captures the pointer's display after the screenshot countdown.
Both hosts hide the recording controls for the selector, countdown and capture unless
they are opted into captures (shipping `conceal_capture_chrome_for_snapshot`, restored
in `finish_capture`), keep the region guide and, unless opted in, mini previews out of
the image, and publish to History, the clipboard (when auto-copy is on) and the mini
previews. Hidden controls stay hidden, as in shipping. The take keeps its segments,
display, guide and output, and Escape during selection or countdown cancels only the
screenshot. On X11 the selector and countdown windows still appear in the ongoing
recording, as they do in shipping; AppKit selection panels are excluded from capture.
Private-X11 acceptance (`x11_recording_smoke.py --display-screenshot-only`) takes the
display shortcut screenshot while running and the real tray Screenshot Display while
paused, the region shortcut screenshot while running and the real tray Screenshot Window
while paused, cancels a countdown, dismisses the busy New Capture dialog, and checks the
saved pixels, the clipboard, the mini preview, same-session continuity and the decoded
recording. AppKit is covered by XCTest only; real macOS/Windows capture, Wayland and
multi-monitor acceptance remain open.

The recording HUD failure and retry slice ports the shipping `RecordingHud` failure
states to both hosts through `captures_app::recording_hud` (AppKit calls it through
`captures_recording_hud_request_v1`). That policy owns each state's enabled
controls, accessible names, tooltip copy, status label/dot, `recordingErrorMessage`
cleanup, the inline error line and tooltip placement. Behavior now matches shipping:

- **Start failure.** When the engine cannot start a take (for example a missing
  selected microphone or denied screen access), the HUD stays up in its Failed
  state: a static subtle dot, "FAILED", the error on one signal-text line below
  the controls, and only **Retry recording** and Delete enabled. The region guide
  is removed and Escape is released. Retry restarts the countdown at once, with no
  "Restart recording?" question, and a repeat failure returns to the same state.
  Delete still asks "Delete recording?". Shipping leaves Hide enabled here, but its
  command refuses a failed take, so native hosts disable it instead.
- **Resume or microphone change failure.** `RecordingSession` now leaves the take
  paused with its completed segments when the next segment cannot open, instead of
  failing it. The HUD shows the error inline so the take can be resumed again or
  saved. Cancellation (a stale generation or a locked session) still saves the take.
- **Saving.** Stop keeps the HUD up as "SAVING…" with the info dot, a frozen timer
  and every control disabled until publication. Finalize or encode failures still
  close the HUD and keep the recovery bundle, as shipping does, so the retry for a
  failed save is History's recording recovery, not the HUD.
- **Inline error line.** Engine warnings (a disconnected microphone, unwritable
  desktop audio) and HUD action failures (screenshot start, discard) move from the
  privacy line to shipping's `.recording-hud-error` line, and the privacy notice stays.
  The line clears when the next HUD action starts. A warning shows once per change,
  and a new take starts clear.
- **Styled tooltips.** A fixed-glass tooltip replaces system/egui hover text. It uses
  shipping copy ("Stop and save", "Retry recording", "Hide controls"…) and appears
  under the hovered or focused button, disabled buttons included, with no delay. It
  fades and slides 3 pt over `--dur-1` with `--ease-standard`, and the last three
  right-align. Reduce Motion makes both showing and hiding immediate on AppKit
  and wgpu; normal motion keeps the fade and slide. Inline errors
  do not suppress tooltips: like shipping and AppKit, the tooltip may temporarily
  cover part of the error, which stays intact and reappears when hover/focus ends.
- wgpu also keeps the HUD window alive, with controls disabled, while pausing,
  resuming or changing the microphone. Previously the window closed and reopened.

Status: Linux X11 is verified on the private Xvfb/PulseAudio desktop.
`x11_recording_smoke.py --start-failure` covers the failed HUD, the inline error,
disabled controls, the tooltip, a failing and a succeeding Retry and Delete in
dark/light CI. Before a second recording, it waits for rendered History actions
to become enabled: recorder retirement/recovery refresh can outlast window
restoration, and shortcuts deliberately remain blocked until that work finishes.
`--reduced-motion` selects the live host's explicit motion preference, while
`--record-tooltip-motion` records repeated hover/leave over Retry and disabled Stop
in that failed-HUD scenario. The egui rendered-output regression covers reduced
hover/focus and immediate leave in both appearances, with normal motion as a
positive control; AppKit's visible-window regression checks immediate show/hide.
`--device-change explicit` now covers a paused take with the inline error that is
then saved. macOS AppKit has XCTest coverage but no physical-host run, and Windows
is implemented but unverified. Wayland stays gated. Onboarding/selector permission
flows are separate slices, so this does not close the Recording HUD gate.

The screenshot-editor shared-core prerequisite models the persisted layered
document separately from the bitmap renderer and ports initialization, bounded
crop, translation, canvas sizing, lossless D4 image orientation and 100-snapshot
undo/redo semantics. TypeScript-generated vectors cover fractional/off-canvas
geometry, hidden and locked layers, every orientation and history branching.
Unknown document fields survive native operations, remaining compatible with the
opaque version-1 draft manifest. This prerequisite alone does not close a native
editor acceptance gate; the first connected host slice is recorded below.

The first shared editor-rendering unit converts visible image layers into the
existing `captures-image` compositor using caller-supplied in-memory assets. It
retains canvas background/alpha, clipping, order, opacity, six blend modes,
lossless D4 bitmap orientation and arbitrary layer rotation while explicitly
rejecting unsupported visible annotation layers and invalid or oversized inputs.
It performs no host I/O; host sessions supply the decoded assets.

The closed-shape renderer follow-up adds rectangle, ellipse, triangle, diamond
and star layers in shared stack order with shipping drag-box geometry, rounded
rectangle corners, star proportions, authored rotation origin, fill/stroke
defaults, opacity and blending. At that checkpoint, visible text, line/arrow,
freehand and drop-shadow content was an explicit rendering error rather than
disappearing. This is shared rendering support, not native drawing-tool presentation
or full acceptance.

The open-stroke renderer follow-up matches shipping straight, quadratic and
multi-control lines, filled tapered arrows and midpoint-smoothed freehand paths.
Shared rendering preserves their authored rotation origins, round line/freehand
strokes, mitered tapered-arrow outlines, opacity, blending, clipping and layer order.
Visible text and enabled annotation shadows remain explicit errors. This remains
host-independent preparation only; host drawing-tool presentation and physical
acceptance are not part of this slice.

The shared editor-session boundary now opens isolated History screenshots and
version-1 drafts, owns decoded image assets and snapshot history, and validates
and renders edits before replacing the current state. Crop/canvas sizing,
document commits and undo/redo retain previous frames safely through `Arc`;
the versioned C ABI exposes independently retained frames without JSON pixels.
Draft save/discard are explicit worker operations; save failures do not mark
edits persisted, and discard does not remove a draft if its original cannot be
reopened. Existing draft storage is atomic per file, not a multi-file transaction.
Image input bytes/dimensions and the aggregate decoded asset pixels are bounded;
drafts cannot load arbitrary filesystem/network image sources. Visible unsupported
annotations remain errors rather than silently missing output. This is the same
host-independent implementation for macOS, Windows, X11 and Wayland.

The session also accepts one host-decoded in-memory RGBA image at a time without
putting pixels or asset URLs in JSON. It matches shipping visible-layer target
resolution, natural edge placement, capped stack sizing and fully-outside canvas
expansion, then validates retained asset limits, renders and commits one undo step
atomically. Imported assets survive undo/redo and draft save/reopen. Hosts still own
file decoding, pickers and batch/drag presentation; none is connected by this shared
prerequisite.

`captures_editor_import_image_v1` exposes that single-image operation on the
serialized C session boundary. Hosts pass borrowed top-down straight-alpha sRGB
RGBA8 rows plus JSON name/selection/point metadata; the adapter validates shared
render limits and all length/stride/pointer arithmetic before reading, copies into
session-owned storage, and returns the stable layer ID with the current snapshot.
Failures preserve document, frame, history, assets and files. This is an import
transport prerequisite only: decoding, file pickers, clipboard, batch import and
macOS, Windows, X11 or Wayland host acceptance remain open.

Editor sessions can encode the current edited frame through the shared PNG/JPEG/
WebP quality and hard-byte-budget policy. The C ABI returns independently owned
encoded bytes, borrowed through an explicit pointer/length view and released
separately from the session. Options and result metadata use JSON; image bytes
never do. Encoding success or failure leaves document, undo/redo, draft dirty
state and original History files unchanged. Shared Rust can also publish a new
edited-file copy without clobbering an existing destination, then add a distinct
lossless History artifact; a post-publication History failure retains the saved
path for recovery. `captures_editor_save_new_v1` exposes this on the serialized
session worker with tagged result JSON and no pixel transport; null/invalid
inputs, collisions and partial success are covered without changing draft state.
Hosts still own save dialogs, overwrite-original confirmation (now connected above)
and clipboard behavior. These shared prerequisites are unit-verified in the Linux
orb; they do not connect native export controls or complete macOS, Windows, X11
or Wayland output/physical acceptance.

Shared layer commands now cover visibility, locking, opacity, movement, deletion,
duplication, image renaming, ordering and the four lossless image transforms through
the same transactional session and C ABI. Shipping TypeScript fixtures check all
four duplicate element kinds, reorder placements across locked boundaries and D4
orientation composition. Hidden and locked images remain transformable; transform
requests for non-image layers are no-ops, matching the shipping editor. Locked
layers otherwise block movement/deletion/reordering but permit the other panel
actions. A sole visible full-canvas image rotates its canvas, ordinary layered
overhang remains clipped and a fully off-canvas result expands the document.
Duplicates share owned image assets and remain draft-compatible.
These commands are shared across all four platforms; host integration and
physical acceptance are tracked separately below.

Shared editor sessions can also create completed rectangle, ellipse, triangle, diamond and star layers from
typed start/end geometry, existing element styles and opacity. The command assigns
the stable layer ID and shipping unlocked/visible/source-over defaults, preserves
partial clipping, and expands/translates the document only when the annotation is
fully outside, including painted bounds from enabled default or custom shadows.
Degenerate closed-shape geometry is rejected transactionally instead of becoming a
synthetic filled pixel. TypeScript-derived reverse/fractional vectors and rendered
session tests cover rollback, undo/redo and draft reopen. This prerequisite is
shared by macOS, Windows, X11 and Wayland; host status is tracked separately below.

Shared sessions can likewise create completed straight lines and tapered arrows
from signed endpoints, existing element styles and opacity. Open shapes force the
shipping null fill and unlocked/visible/source-over defaults; click-only,
horizontal and vertical lines remain valid. Arrows below the renderer's 1.5
document-pixel cutoff are rejected transactionally, while hosts retain the
screen-scale `max(1.5, 3 / displayScale)` gesture cancellation policy. Creation
and transient host previews share one public tapered-arrow polygon helper with
the renderer. TypeScript-derived bounds cover reverse/fractional geometry,
partial clipping, shadow-only overlap and fully-outside sibling translation;
session tests cover pixels, rollback, undo/redo and draft reopen. This is shared
preparation for AppKit, Windows, X11 and Wayland. Connected host controls are tracked
below; physical, input and accessibility acceptance remain open on every platform.

Shared sessions can create one completed freehand path from ordered document-space
samples, existing element styles and opacity. Creation assigns the stable layer ID
and shipping null-fill, unlocked, visible and source-over defaults; one-point and
repeated-point paths remain valid. Authored sample bounds plus stroke and resolved
shadow padding preserve partial clipping and drive fully-outside canvas expansion,
including translation of every existing sibling and every path sample. Hosts retain
the shipping `1.5 / displayScale` pointer-sampling threshold, transient gesture state
and cancellation. A public centerline helper uses the compositor's midpoint-quadratic
sampling so native previews do not duplicate smoothing math. TypeScript-derived
vectors cover fractional/negative geometry, sample hulls that differ from the smooth
centerline, shadow-only overlap and outside translation; session tests cover pixels,
rollback, undo/redo and v1 draft reopen. This is shared preparation for AppKit,
Windows, X11 and Wayland. Connected freehand host controls are tracked below;
physical/input/accessibility acceptance remains open on all four platforms.

The shared layer command also accepts typed partial style patches for existing
shape and freehand-path annotations. Locked and hidden annotations remain editable;
closed-shape-only fill/stroke toggles do not mutate open shapes or paths, and shadow
customization uses the renderer's bounded defaults while preserving stored custom
and unknown fields when toggled off. Unsupported image/text targets and exact
no-ops retain history, redo and frame identity; failed rendering rolls back the
whole patch. This is a common prerequisite for AppKit, Windows, X11 and Wayland.
Host property controls are tracked below; physical-platform acceptance remains open.

The first wgpu editor window now opens isolated History screenshots on its own
serialized worker, with fit preview, numeric crop/canvas fields, undo/redo,
and a draft that autosaves after each change. Closing flushes the draft without a
prompt, as in shipping. Normal quit drains queued
edits and saves dirty sessions; failure cancels quit and focuses the recoverable
editor. The original History PNG and exports remain unchanged. Live workspace and
editor windows use persisted appearance without first visiting Preferences.
`apps/native/x11_editor_smoke.py` checks real input, asymmetric crop/resize pixels,
draft geometry/reopen, prior-draft preservation, discard, failed save/quit and
successful quit retry in dark and light. Minimum-size error/scroll states are
visually inspected. Unit tests cover queued edits and stale replies during close.
Status: X11 verified on private software GL; Windows and Wayland use the same
implemented host but remain presentation-unverified.

The wgpu editor's Layers panel now exposes those shared commands with stable-ID
selection, safe long-name truncation and independent geometry/layer scrolling.
Undo, deletion and rejected commands restore valid selection and field state.
Real X11 input checks cover asymmetric movement, half-opacity/hidden preview
pixels, locks, ordering, deletion, empty-document undo and saved-layer reopening
in dark and light, including minimum-window scrolling. Windows and Wayland use
this implementation but remain presentation-unverified; AppKit layer controls
are described below. Image layers expose a **Transform image** menu for lossless
left/right rotation and horizontal/vertical flips through the shared worker commands.
Hidden and locked images can transform, matching shipping policy; full-canvas
photos rotate their canvas, and undo/draft restore retain the orientation.
Both native hosts expose Merge down, Merge visible and Flatten image through the
Layers heading menu and clicked-row context menus. The shared session publishes
capabilities and commits each combination as one undo step only after rendering
succeeds. Merge down paints the adjacent unlocked pair even when hidden; Merge
visible keeps hidden slots and ignores locks; Flatten discards hidden layers and
bakes the canvas background into a locked image. New owned assets retain draft
and undo pixels without changing History originals. Aggregate image limits are
checked before allocating the combined raster. Rust tests cover asymmetric alpha,
ordering, atomic failure, undo/redo and reopen; X11 real-input coverage exercises
both appearances, menus, hidden layers, draft reopen and clipboard pixels.
AppKit has action and rendered-fixture coverage; macOS and Windows physical input,
accessibility and Wayland presentation acceptance remain open.

The wgpu Draw panel connects rectangle, ellipse, triangle, diamond, star, straight line, tapered arrow and freehand Pen
gestures. Preview points remain host-local until release sends one shared creation
command to the worker.
The new stable layer ID is selected and stale encoded output is cleared. Reverse
and off-canvas drags, zero-area closed-shape no-ops, cancellation, undo/redo,
persisted pixels and draft reopening have automated coverage. Shipping default fill and rounded
rectangle geometry are used. Open shapes keep signed endpoints and no fill;
horizontal, vertical and zero-length lines are retained. Arrow release requires
max(1.5, 3/displayScale) document pixels. The transient preview triangulates the
same concave tapered polygon used for shared rendering and painted bounds.
Pen keeps authored samples at least 1.5/displayScale document pixels apart,
including every accepted movement in a frame, and previews the shared smoothed
centerline. Input events are consumed once even during extra layout passes.
Click-only dots, cancellation preserving redo, exact quadratic versus polyline
pixels, off-canvas expansion and draft reopening have automated coverage.
Resize, rotation, endpoint and curve grips and the other tools arrived in later slices.
Windows/X11/Wayland share this host code; private X11 is the exercised UI, not
physical input/accessibility acceptance.
AppKit connects the same five drawing tools below.

The wgpu Layers panel connects annotation-style fields with one explicit Apply
style transaction. Local fields and color pickers emit only changed patch values;
displaying resolved defaults does not materialize legacy fields or overwrite unknown
data. A disabled shadow does not submit hidden custom controls. Reset and selection
changes discard unapplied fields; worker errors restore published values. Styled
pixels, undo/redo, draft restore and light/dark/minimum layouts are exercised on
private X11. Windows/Wayland presentation remains unverified; AppKit style controls
are described below. Physical input/accessibility acceptance stays open.

The wgpu Add images action picks PNG/JPEG/WebP/TIFF/GIF/BMP/SVG files independently
of the session worker. The worker bounds encoded input and decoded dimensions,
normalizes EXIF orientation and supplies owned RGBA to the shared import command.
Shipping decodes Add images and dropped layers in the webview, which color-manages
them into its 8-bit sRGB canvas; native import follows the same rules. RGB/grayscale
ICC profiles convert to sRGB before publication, preserving straight alpha;
untagged files assume sRGB. CMYK JPEGs (Adobe CMYK or YCCK) and CMYK TIFFs with a
CMYK profile convert their original ink samples through that profile; untagged
CMYK keeps the naive conversion shipping's decoders use. PNGs follow PNG 3
precedence: a supported cICP chunk (any H.273 primaries with an SDR transfer)
outranks iCCP, then sRGB, then gAMA/cHRM, which build a power-law source profile.
HDR PQ and HLG cICP PNGs map BT.2408 reference white (203 nits; HLG on a 1000-nit
display) to SDR white and clip brighter highlights, as an 8-bit sRGB canvas
receives them. Narrow-range or unspecified cICP falls back to the other chunks,
as in browsers; non-RGB cICP is rejected by the png decoder shipping's Open path
also uses. HDR/wide-gamut editing is not a shipping feature either: both
normalize to 8-bit sRGB. Malformed ICC profiles, or profiles whose color space
does not match the samples, still fail recoverably rather than being ignored as
browsers do. Undecodable imports report shipping's "<name> could not be loaded."
TIFF import matches the macOS webview (WebView2 and WebKitGTK cannot decode TIFF,
so native accepts more there). GIF imports decode frame zero into its logical canvas,
preserving offsets and transparent uncovered pixels; opening GIFs remains a recording
workflow. BMP rows normalize to top-down RGBA, with declared bitfield alpha retained
and the unused byte of legacy 32-bit BI_RGB discarded. V5 embedded RGB ICC profiles
convert through the existing pipeline. Calibrated/linked/unknown BMP descriptions
fail recoverably instead of silently importing wrong colors; linked profiles never
cause filesystem/network reads. ImageIO supplies AppKit's GIF/BMP decoding and color
management. AVIF, HEIC and broader SVG layer parity remains open. Analytic fixtures in
`captures-app` cover GIF first-frame offset/transparency/later-frame exclusion,
BMP row direction/alpha/profile bounds, ICC transport through PNG, JPEG, WebP, TIFF and BMP plus
grayscale alpha, a generated CMYK lut16 profile through Adobe CMYK and YCCK JPEGs
and a CMYK TIFF, cICP precedence/primaries/fallback, PQ/HLG reference white, and
gamma/chromaticity-only PNGs.
The GIF/BMP slice adds private-X11 dark/light picker, exact asset/rendered pixels,
undo/redo, detached draft reopening and normal/minimum captures. AppKit has matching
offset-GIF and asymmetric-BMP ImageIO tests; macOS CI and physical acceptance status
are recorded in its PR. Windows and Wayland share the implementation; their physical
dialogs/input/rendering are unverified. This does not complete a platform parity gate.
The SVG follow-up accepts self-contained vector/text documents through shared resvg
on both hosts (AppKit uses `captures_editor_decode_image_v1` and the existing retained
frame ownership). It rasterizes intrinsic size/viewBox into straight-alpha sRGB RGBA;
only bundled Liberation/Nunito faces are loaded, with substitution for unavailable
faces. Root dimensions accept two absolute lengths or one absolute length plus a
valid `viewBox` aspect ratio. Chromium image probes independently confirm width-only,
height-only and physical-unit inference; shared tests check asymmetric offsets,
straight alpha and inferred allocation limits. Percentages, `viewBox`-only sizes
and missing dimensions with `preserveAspectRatio="none"` remain rejected because
their browser defaults differ from resvg's standalone bounds.
Cargo disables system fonts, raster-image and SVGZ defaults. XML rejects DTD
entities and is bounded to 4 MiB, 32,768 nodes and 32 element levels; output is bounded
to 4,194,304 pixels and the existing side limit. Nested document-local `use`
references accept `href`/`xlink:href`, preserving transforms and straight alpha.
Preflight recursively charges every copied occurrence against the node and depth
limits before usvg expansion, including copies inside definitions. An active-target
chain rejects cycles without rejecting shared sibling references; duplicate IDs
use usvg's first-ID-wins rule. Explicit attribute namespaces keep preflight on the
same target as usvg regardless of attribute order. Conflicting hrefs,
external/unresolved references and cycles fail recoverably, as do
image/feImage and foreignObject, rather than silently publishing partial content.
Both image resolvers reject all resources.
Broader SVG parity is explicitly unfinished. Shared tests independently check viewBox,
offsets, alpha, generic font mapping and resource/size/depth/node failures; the ABI
retains exact pixels after removing a Unicode-named source and returns owned errors.
Private-X11 picker/pixel/Undo/Redo/detached-reopen checks include SVG in both appearances.
The inferred-size/nested-reuse follow-ups retain independent 90×50 pixels with omitted height
in that host suite; AppKit's omitted-width/nested-reuse ABI XCTest retains its independent 3×4
pixels. X11 runs dark/light normal/minimum and conversion-error states. AppKit
XCTest covers the same asymmetric SVG and conversion error; its first compile
is macOS CI, not physical acceptance. Windows and Wayland share the implementation
but remain presentation-unverified. No platform parity gate closes.
The returned stable ID selects the new layer. Cancellation, decode failures and
late results after close preserve the editor; a completed selection waits for
already accepted edits before importing. Imports do not write a draft or History
until explicitly saved, and saved assets survive deleting the external source.
Private-X11 checks exercise the actual rfd D-Bus transport with a disposable file
chooser fixture, asymmetric rendered pixels, cancellation/retry, undo/redo,
reopen and stale-close handling in both appearances. That fixture does not verify
physical file dialogs, input, accessibility or IME. Windows and Wayland share the
implementation but remain presentation-unverified; AppKit import is described below.
Shipping Tauri import is unchanged.

Both hosts now port the shipping canvas interactions from shared
`captures_app::editor_canvas` geometry and copy. Image files dropped on the
canvas (egui hovered/dropped files, AppKit `NSDraggingDestination`) show the
shared `image_drop_guide` target, edge glow or stack light and toast, then
import the accepted files as one atomic batch at the drop sample; later files
retain the chosen edge relative to the previous import and unsupported drops
report an error. A selected layer past the canvas edge shows the overflow tint and
an Expand canvas action whose hover shows the dashed ghost; `expand_canvas` is one
undo step. Lines/arrows show endpoints, curve dots and starter dots with shipping
hover hints; drags preview live and commit one `curve` edit on release, double-clicks
add/remove points, and the Layers Curve slider (#841 `RangeSlider`/`TokenSlider`)
or Straighten action commit once. Curves persist in saves and drafts. Private X11
exercises a real XDND drop, Expand canvas, curve dots, undo/redo and draft reopen
in both appearances; AppKit is covered by XCTest only. Windows/Wayland share the
wgpu code but are presentation-unverified.

The final editor-parity slice adds the shipping Trim edges rule and hover
preview, the Wand colour loupe, `DrawToolPreview` and the Apply crop pulse to both
hosts. `captures_app::editor_canvas` owns `can_trim_to_content`/`trim_preview`
(snapshots carry `can_trim` and `trim_preview`); Trim edges is disabled when the
trim is a no-op, and hover or keyboard focus tints the discarded margins, dashes the
kept area and pulses the cut edges with blooms and `SNAP_PARTICLES`. The loupe
samples the same image and natural pixel as a Wand click
(`editor_image_background::wand_loupe`; AppKit through
`captures_editor_wand_loupe_v1`) and places itself with `wand_loupe_position`.
`editor_chrome::draw_preview` supplies the stroke/brush sample geometry, and
`motion` adds `editor_cta_pulse`, the trim breathing loops and the particle spec;
all rest under reduced motion (no particles, no halo). Private X11 smokes check the
disabled state, the hover tint, the loupe's sampled colour, the brush preview and
the Apply crop halo in both appearances; AppKit is covered by XCTest only (macOS
CI is its first compile). Windows/Wayland share the wgpu code but are
presentation-unverified.

Add images now matches shipping's multi-select file input on both hosts (rfd
`pick_files`, `NSOpenPanel.allowsMultipleSelection`). The chosen files feed the
canvas-drop import queue with no drop point: unsupported files are skipped (all
unsupported reports the drop error), the first image takes the default placement and
each later one stacks below the previous import, one undo step per selection. The drop
guide's snapped edge and the armed Expand canvas ghost now animate like shipping:
`motion` adds `snap_bloom_breathe` (opacity and scale about the bloom's center),
`snap_edge_pulse` and `expand_ghost_breathe`, and `editor_canvas` the accent bloom
geometry (`min(96px, 42%)` with an 8 % overhang for the drop guide, 96 px for
Expand canvas). Both hosts share one bloom/bar/particle painter with the Trim edges
preview, whose bloom now breathes too. Under reduced motion every loop rests on the
element's own style (bloom opacity 0.95, bar and ghost 1) with no particles and no
redraw timer. The bar pulses' `brightness(1.15)` (drop guide, Expand canvas) and
`brightness(1.12)` (Trim edges) now cross the ABI as keyframe data and scale the
bar's and its glows' colour channels on both hosts. Private X11 checks
the multi-select portal request and import in both appearances; AppKit is covered by
XCTest only (macOS CI is its first compile). Windows/Wayland share the wgpu code but
are presentation-unverified.

Separately, both live development hosts open external PNG/JPEG/WebP/GIF/MP4/WebM
paths through the shared History-backed `open_media` request using repeatable
`--open-media` arguments (`--open-image` remains an ordered alias). The strict
`open_image` API remains available. AppKit also handles a running app's file-open
callback. Both queue startup inputs and serialize opens against editor focus and
History refresh; unsupported
paths do not block later ones. Still images reuse the bounded, color-managed decoder
above. As in shipping's `open_media`, TIFF and other stills are rejected with
"Captures can open PNG, JPEG, WebP, GIF, MP4, and WebM files." Shipping's Open
relabels decoded samples as sRGB; native converts ICC, CMYK, cICP/HDR and
gamma-only sources as described above. Already-open canonical sources preserve active edits; a
closed source reloads under the same History ID and, as in shipping, drops its
autosaved draft, but only after the new pixels decode (a bad source keeps the draft).
AppKit waits for its current editor open to settle before advancing the batch;
pending text blocks switching without losing the new History item, and edits in the
replaced capture autosave first. Screenshot source bytes stay untouched and the
source path remains the export bar's default overwrite target. Private X11 exercises bad-file
continuation, three editors, canonical aliases, decoded pixels, untouched sources,
History draft restoration and same-ID source reload that drops the draft in both
appearances. Windows and Wayland use the same host code but this
entry point remains presentation-unverified there; AppKit uses macOS CI bridge/window
tests. Neither host registers file associations or claims physical file-open acceptance.
Broader platform image formats remain separate work; live single-instance
forwarding is described above. AppKit waits for recording frame and thumbnail settlement before
advancing, focuses canonical active recordings without losing staged work, and
refuses unsafe editor switches. wgpu keeps one editor per active artifact and
includes recording IDs when requesting canonical-source focus.
GIF/MP4/WebM enter History as external recording references without copying the
source. The request matches canonical active sources before requiring FFmpeg,
validates a decoded editor frame and poster before History publication, and keeps
the same ID on closed reopen. FFprobe's combined MOV/MP4 and Matroska/WebM
demuxers are disambiguated with bounded container headers; MOV and MKV are not
silently labeled as supported formats. WebM Preserve-to-MP4 transcodes instead of
copying source bytes. Reference-backed recordings keep **Save as new file** locked
on; the existing private-recovery and permanent-save identity checks still guard
the backend operation. The private-X11 external-media fixture exercises a mixed
batch, staged GIF trim through alias focus, real container metadata despite a
misleading suffix, same-ID closed WebM reopen, H.264 MP4 export with decoded output
pixels, source-byte identity and normal/minimum recording and error states.
These checks do not close Windows, Wayland or physical-host acceptance gates.

The wgpu export settings encode shared PNG/JPEG/WebP output with the shipping
quality modes, Compress presets and maximum file size. Encoding and decoding run
off the editor worker; the canvas shows decoded output in the automatic comparison
split. Edits and option changes refresh the comparison; encoding failures appear in
the comparison frame and retain recoverable edits.
Preview never writes files or saves a draft. The same Windows/X11/Wayland host
code is implemented; private-X11 and unit checks do not establish physical-host
acceptance. Save runs shared publication on the same worker; new files never
replace existing files and add a distinct History entry without modifying the
original or draft. A post-publication History failure shows the saved path and
warning. Accepted writes drain before application quit. The wgpu host also connects
an output-folder picker and edited-image clipboard output. AppKit export and
clipboard controls are described below; physical-platform acceptance remains open.

The AppKit editor host now enables **Edit screenshot** only for screenshot History
entries. Its dedicated serialized worker owns the shared Rust session and publishes
independently retained RGBA frames to a fit preview. The window exposes crop geometry,
canvas sizing, Undo/Redo and an autosaved draft; shared Rust
remains the only geometry/render authority. Geometry and Layers views retain the fit
preview; the front-to-back layer panel exposes visibility, lock, opacity, absolute
X/Y movement through shared deltas, image rename, duplicate, delete and adjacent
ordering. Stable IDs preserve selection across replies, and shared Rust remains the
authority for locked barriers and duplicate behavior. The export settings run shared
PNG/JPEG/WebP encoding on that worker, report exact bytes and switch the fit preview
between the edited canvas and decoded output. Option or document changes invalidate
stale output; previewing has no draft, undo, clipboard or file side effects. **Change…**
chooses a directory independently of the worker; Save then serializes publication on
that worker without mutating the draft. New files never replace an existing file and
add a distinct History entry, and partial History failure preserves the saved path.
**Copy image** encodes the full-resolution edited frame as lossless PNG on that same
worker, then publishes retained bytes to the AppKit pasteboard only if the session's
generation and artifact still match. Export options (including invalid byte budgets)
do not affect copy. Copy preserves encoded-preview selection, document, undo and draft
state without writing files or History. Encoding/clipboard failures leave a retryable
editor; stale completions after termination cannot write to the clipboard. Automated
tests cover cropped PNG pixels on a named pasteboard and byte ownership after worker
close; physical cross-application paste and accessibility acceptance remain open.
Windows/X11/Wayland retain the existing wgpu clipboard path unchanged.
Drafts use
the same isolated sibling root and reopen with the screenshot. The Layers view also
imports one still image at a time through AppKit's color-managed ImageIO decoder,
normalizing EXIF orientation and straight-alpha sRGB RGBA8 pixels before the worker
copies them into the shared session. Imported layers reopen without their source file;
ImageIO-supported sources use their first image, and files without a usable color
description are rejected instead of silently relabeled.
Image layers expose shared rotate-left, rotate-right, flip-horizontal and flip-vertical
commands, including hidden or locked layers; shared Rust owns orientation, canvas fit,
clipping and expansion policy while AppKit retains the stable selected layer.
The AppKit **Draw** view connects Rectangle, Ellipse, Line, Arrow and Pen gestures to the fitted
edited preview. Pointer state stays host-local; release submits one shared
creation command, selects the returned fresh layer ID and invalidates stale encoded
output. Preview mapping preserves reverse and off-canvas coordinates without reading
unapplied numeric fields. Escape, focus loss, close, or changing sections cancels a
drag without editing the document. Shared Rust remains the authority for default
style, clipping, fully-outside expansion, rendering and undo/draft transactionality.
The C ABI supplies the shared arrow polygon and smoothed Pen centerline without
per-event JSON or session-worker access. AppKit paints round caps/joins and click
dots. Axis-aligned/zero-length lines remain valid; arrows enforce both the three-view-
point threshold and the shared minimum document length. Pen accepts each delivered
movement at least 1.5/displayScale document pixels from its last accepted sample,
including off-canvas samples, without appending the release location. Mouse event
coalescing is disabled only during a Pen stroke; every completion/cancellation restores
the previous setting. Physical mouse/tablet sample delivery and mixed-DPI remain
unverified. Windows/X11/Wayland retain their existing drawing implementation.
Both hosts also expose **Triangle**, **Diamond** and **Star**. Preview vertices and
committed pixels share the renderer's normalized Rust polygon geometry, including
the star's 0.39 inner radius; Swift does not duplicate the geometry. Creation uses
the existing worker transaction, fresh-ID selection and output invalidation.
Zero-area and cancelled drags do not create a layer. All five closed kinds support
selection bounds and existing annotation controls. TypeScript creation/expansion
vectors and rendered geometry, C ABI, host gesture, undo/redo and draft tests cover
these paths. Linux X11 is exercised with software rendering; AppKit has automated
host tests/fixtures. Physical macOS input/accessibility, Windows and Wayland
presentation remain unverified, and this does not close a migration acceptance gate.
The AppKit **Layers** view connects fill/stroke toggles for closed shapes, annotation
color/width, opacity, and shadow color/opacity/blur/offset controls. Each change
submits a minimal shared patch live through the existing serialized worker and
invalidates encoded output; selection changes restore published values.
Rust projects resolved defaults separately from the authored document. Merely opening
controls does not materialize legacy fields or truncate full-precision numbers to the
three-decimal display. Disabled shadow fields cannot accidentally re-enable a shadow.
Styles remain editable on hidden/locked annotations. The scrolling panel has light,
dark, disabled and minimum-height error fixtures; automated macOS validation is not
physical input/accessibility/IME acceptance. Windows/X11/Wayland retain the existing
wgpu controls unchanged; this slice does not close their presentation gates.
Closing an unsaved session offers save-and-close,
close without saving the current session (retaining any older persisted draft), or
cancel. Quit drains accepted work and cancels termination if its draft save fails.
AppKit CI covers bridge/export/import lifetime, pending-edit ownership, locale-aware
geometry, drawing gesture cancellation and mapping, failure/close/output/import
behavior, real shape pixels/history/draft reopen, and rendered light/dark fixtures.
Physical AppKit input, accessibility and IME acceptance remain unverified.

Internal layer copy/paste is connected in both hosts through shared session
commands. Cmd/Ctrl C retains an immutable selected-layer snapshot without
changing the document, history or encoded preview, and claims the OS clipboard
with an opaque private marker. Cmd/Ctrl V, while that marker still matches,
creates a fresh visible/unlocked layer after the current selection (or at the
front when no selection remains), offsets each successful paste by another 24px,
and switches to Select only after acceptance. Source edits/deletion/undo do not
replace the copied snapshot. Failed paste does not consume an offset; successful
paste uses existing render-before-publish, undo/redo, asset and draft contracts.
Clipboard state is per open editor and is cleared by successful discard or close,
not persisted or shared across windows. Copy image remains separate.
External clipboard PNG/TIFF bytes on AppKit, RGBA on wgpu, or supported local
image files import through Add images placement, sizing and canvas expansion,
selecting the last image and Select tool. Imported pixels belong to the draft;
no URL/HTML image resolution or drag-cache fallback is used. Both native hosts
decode clipboard images before submitting one batch to the shared session.
The session validates cumulative retained pixels and renders the entire candidate
before publishing document, frame, owned assets and one undo/redo step, matching
Tauri. A late decode, dimension/budget or final-render failure publishes nothing
and preserves existing Undo/Redo. The additive batch C ABI copies borrowed pixel
buffers before returning; the single-image ABI remains compatible. Host collection
also bounds cumulative decoded pixels. Add images and file drops now decode their
whole accepted selection before submitting that same atomic batch transaction.
The first drop retains its pointer-guide placement; later files keep the original
edge (including top/left after canvas expansion) relative to the preceding image,
matching Tauri. Picker and clipboard batches default below. Formats and focused
text paste remain unchanged. Late file-decode or candidate-render failure adds no
layer or Undo step, preserves Redo, and permits retry. Shared tests cover all four
edges and stacked placement; native controller/worker regressions cover picker and
drop batching, one Undo/Redo and failures. Physical file dialogs, drag/drop,
clipboard managers, IME and accessibility acceptance remain open on every OS.
External Wayland COPY offers now reach that batch path through the core data-device
protocol. Previously only same-client source drags delivered files. The destination
prefetches URI lists for hover feedback using nonblocking reads, with a 1 MiB payload,
two-second absolute receive deadline and at most eight retained transfers. It keeps
each dropped offer alive across leave/new enter, freezes its release position and
checks the original window identity before delivery. Only a complete valid local
file list with negotiated COPY is finished; malformed/remote paths, MOVE, cancellation
and timeout import nothing. Eframe preserves offer boundaries per viewport instead
of combining delayed per-file events with the latest pointer. The shared Windows/X11
raw-file path and AppKit implementation remain unchanged. Physical compositor,
mixed-DPI and assistive-input acceptance are still open.
AppKit compares a private pasteboard token; Windows uses a registered private
format and OS sequence; X11 serves a private selection with owner identity.
Wayland uses the existing vendored winit/SCTK queue and focused input serial,
authorizes only a matching private MIME offer and invalidates on source
cancellation/replacement. No app-local revision substitutes for external change
detection. External Wayland image reads still require the existing arboard
data-control support; local files use the focused core selection offer. Linux
URI-list parsing splits literal CRLF before percent decoding and bounds transfers
to 1 MiB/two seconds per selection transfer. X11 supports direct and ICCCM `INCR`
transfers for both advertised formats and URI lists. It acknowledges each property
once, accepts the size hint only as a lower bound, and waits for a typed empty
terminator before parsing or importing anything. Malformed chunks, oversized
hints/payloads and incomplete streams fail without publishing partial images;
closing the private requestor connection abandons the transfer. Private-X11
light/dark checks cover split URI escapes/CRLF, the exact byte limit, malformed
and stalled owners, a slow stream that must not reset the deadline, retry and Undo.
AppKit, Windows and Wayland transports are unchanged by this X11-specific
follow-up; physical clipboard-manager acceptance remains open.
Real private-X11 and headless-Sway input checks pass in light/dark, including
image pixels, private offers, replacement/cancellation and ordered file paste;
X11 also covers text-field paste and owned draft reopen after source deletion.
Fresh AppKit named-pasteboard/real-FFI tests cover external-image precedence,
owned draft pixels and Undo/Redo. The broader AppKit editor suite retains an
exact-float zoom assertion failure also reproduced on the unchanged base;
clipboard tests pass without relaxing it. Physical AppKit/Windows/X11/Wayland input, IME,
accessibility and clipboard-manager acceptance remain open; no parity gate closes.

wgpu now matches Tauri/AppKit's silent no-op for empty or text/HTML-only Paste
outside fields, preserving the selected layer, tool, document and encoded output.
X11 checks advertised TARGETS; Wayland checks the focused core selection offer
before requesting pixels. Windows distinguishes absent image/file formats from
failed reads, including CF_HDROP access under the clipboard lock. Image decoding,
format/transfer and clipboard-access errors remain visible, rather than treating
every clipboard error as absence. The existing X11 and headless-Sway light/dark
smokes reproduce the old status error and now check unchanged status pixels/drafts
for unsupported content, visible corrupt-image errors, and successful retry with
real PNG pixels. AppKit already ignored absent input and is unchanged; Windows
runtime and physical input acceptance remain unverified for this follow-up.

Both hosts expose these layer actions through a native right-click menu. The
clicked stable layer ID, not the previous selection, owns Copy/Paste/Duplicate/
Delete. Opening or cancelling a menu preserves selection and encoded output;
stale IDs, busy work and confirmations reject dispatch. Locked layers remain
copyable/duplicable but cannot be deleted. Empty list space offers Paste. The
wgpu Duplicate button now waits for accepted fresh selection like its shortcut;
a failed duplicate keeps the prior selection. AppKit tests exercise native menu
targeting/dispatch; wgpu tests use secondary pointer/menu clicks, and private-X11
captures cover normal/minimum light/dark presentation. Windows/Wayland and physical
AppKit menu input/accessibility remain unverified.

Across both hosts, physical input/accessibility/IME acceptance remains open.
The current native screenshot editor is a functional workbench, not a visual match
for the shipping Tauri editor. Functional controls and inspected fixtures do not
complete the editor layout/interaction/design parity gate.
Both hosts now place the scrolling inspector on the right of the canvas. The wgpu
placement is exercised with real X11 input in all editor test modes and normal/
minimum-size light/dark fixtures; Windows and Wayland use the same implementation
but their physical presentation remains unverified. Both hosts center the Fit canvas, retaining the 2–100%
range and no-upscale cap. wgpu centers the actual document/output texture after
crop, resize and reopen; pointer mapping and zoom anchoring use that same rectangle.
AppKit now allows window resizing down to 760×540, matching the wgpu minimum.
The canvas and inspector grow, bottom controls remain anchored, and real size
changes cancel crop/drawing/selection/pan gestures while preserving manual zoom,
pan and the published draft. Same-size notifications do not cancel gestures.
Below 1000 points wide, AppKit moves canvas dimensions to a second footer row;
the inspector retains its width and scrolling access to every section's controls.
Windows/X11/Wayland keep their existing responsive layout; physical resize/input
acceptance remains open on all hosts.
Both native screenshot inspectors now expose a Tab-focusable vertical divider
named "Resize properties panel", with the actual width and window-constrained
minimum/maximum available to accessibility. Left/Right grow/shrink by 10 points,
Shift uses 40, Home/End select the bounds, and Enter resets to 280 at window widths
up to 1040 or 320 above it. AppKit and AccessKit increment/decrement use 10;
AccessKit also accepts finite SetValue requests. Explicit adjustments clamp from
the displayed width; merely shrinking a window preserves the wider preference.
Focused-divider keys do not edit layers or invoke document/viewport shortcuts.
Pointer dragging and double-click reset keep the active text field focused.
AppKit uses its native focus ring; wgpu uses the existing token focus ring.
Host tests cover keyboard order, width limits, preference retention and assistive
values; the X11 inspector smoke covers real Tab/arrow input, exact divider pixels,
unchanged draft bytes and pointer resizing during text entry. Physical macOS,
Windows, Wayland and screen-reader acceptance remain open.
Both hosts replace the pinned Copy/Save footer and Output section with the
shipping-style bottom export bar, available in Geometry, Layers and Draw at every
size down to 760×540 (the default AppKit window grows to 1000×780 to keep the
canvas area, shrinking to fit shorter displays' visible frames). The collapsed bar shows an **Export settings** disclosure with a
`PNG · 1920 × 1080 · ≈ 240 KB` summary, **Saving to** with **Change…**, the filename
with a format-suffix menu, **Copy image** (four-second **Copied** confirmation),
a **Save as new file** switch, primary **Save**, **Show in Folder** after a save and a
hint/status line. Expanding it reveals size, the quality mode and Compress preset
(each menu item carries its shipping description), **Maximum file size** as a value
with a KB/MB/GB unit, and **Est. size** with the % change from the original. The
native-only PNG colors and canvas preview groups are gone: while Compress or Maximum
is chosen and the settings are open, the canvas shows shipping's automatic
before/after comparison (`captures_app::compression_compare`; AppKit encodes through
`captures_editor_frame_encode_v1`) 280 ms after the last change, with size badges,
"% smaller", a draggable handle and **Hide** (**Show before / after** restores it). The estimate re-encodes 220 ms after the last edit or option change,
off the session worker, replacing the explicit preview requirement.

`captures_app::editor_export` owns the save model for both hosts (AppKit reaches it
through `captures_editor_export_bar_v1`, `captures_editor_save_v1` and
`captures_editor_estimate_v1`): Save overwrites the saved source by default; turning
on the switch suggests an `-edited` filename, and renaming, choosing another folder or
changing format saves a new file (a format change always does). Overwrite needs no
confirmation because shared Rust re-checks the History entry, saved path and format
at write time and publishes through a sibling temp file; the previous confirmation
dialog is removed. New files that collide with an existing file are refused with a
filename error. A saved file with a History entry is adopted as the next overwrite
target. As in Tauri, every successful Save (overwrite or new file, with no preference
gating it) then shows the saved file in its folder through the same reveal as the
preview card: Finder on AppKit, FileManager1 `ShowItems` or the folder fallback on
wgpu, where a failed handoff changes the notice to "Saved … — its folder could not
be opened"; **Show in Folder** reveals it again on request. CI records the reveal
requests (a stub FileManager1 on X11); physical file-manager selection remains
open. Copy still uses full-resolution edited PNG pixels. Both actions retain the serialized worker and accepted-work lifecycle. Native fixtures
exercise section/resize visibility, pending-work gates, overwrite/new-file/adoption
and estimate states; X11 export tests save from every section. Windows/Wayland
presentation and physical AppKit acceptance remain open, rather than being inferred
from shared code or rendered CI fixtures. The inspector follows shipping's
sections, with the remaining differences listed in the inspector sections slice. The comparison's split follows shipping
`CompressionPreview`: the round handle drags on both hosts even with a drawing tool,
the bottom strip and the focused split's range keys (arrows 0.1 %, Page Up/Down a
tenth of the 6–94 % span, Home/End) are off while drawing or processing, and
Preserve recentres it. Private X11 drags the handle and steps the keys; AppKit XCTests
drive the same handle and keys.
The viewport controls and every shipping drawing tool are connected (see the viewport,
drawing, Wand and brush slices).
Recording editing remains open on both hosts; the
screenshot-editor parity gate stays open.

New Capture connects its persisted shortcut, tray action and workspace entry to
fixed-glass screenshot controls on both hosts. Region, Window and Full screen
share one prepared Rust session and desktop snapshot, retaining selections across
target switches. A display replacement invalidates stale preparation and local
selections. Region confirmation reuses the existing audited crop/cursor policy;
countdown refresh and the cancellation/commit boundary are unchanged. The
controls include aspect selection, Enter/Escape and auto-start behavior; Record,
disabled in this first slice, is connected by the recording slices. Existing direct screenshot paths remain
available. Global region/window/display keys now switch targets inside the open
menu under its exact capture generation, without a new session or keyboard
Full screen auto-start, and New Capture switches it to Screenshot on Region. As in
shipping, the shortcut of the screenshot target already selected (New Capture on
Region) recaptures the menu instead (see the busy capture slice below). Leaving
selection clears held/pending target keys before preparation or countdown. Recording, physical
platform input/display acceptance and full capture-menu visual/accessibility
parity remain open.

The X11 Window-reselection correction places capture-key grabs and mouse input
on winit's existing X connection/event queue. A presentation revision rejects
earlier gestures after target changes; separate worker receipt times could not
recover this ordering. Raw-input ownership comes from the actual viewport's weak
native-window reference, not the window whose redraw dispatched the pass. The
shared target queue preserves Display → Window → Display instead of deduplicating
targets. Window confirmation follows release position and ordered Return input;
Region's inactive release/Shift settlement remains unchanged. The unchanged
seven-scenario private-X11 smoke reproduced a Window Return failure on the base;
the corrected transport passed all seven with 15 exact-pixel/History captures.
A separate native-queue probe covered repeated presses, modifier-first release,
four lock-key variants, duplicate registration, partial-grab rollback and cleanup.
Same-target/direct recapture and countdown refusal passed separately. Selection
is reduced before target painting/naming; an extended AccessKit regression fails
with the previous-frame target and passes restored. Some fixed-time software-GL
screenshots still caught an earlier presentation; a fresh uninstrumented Window
rerun rendered the correct outline/title, but atomic visual transitions are not
proven. Heavy concurrent Rust builds also reproduced a toolbar-drag checkpoint
failure on both base and candidate; quiet runs passed without changing timing.
This is an X11 transport fix, not Windows input-order, Wayland portal chronology,
macOS, physical hardware, mixed-DPI or accessibility acceptance. Windows needs
its own ordered observation path; Wayland must retain portal authority rather
than invent comparable global key/pointer timestamps. No native cutover follows
from these development-host results.

The capture-menu parity slice moves shipping `RecordingSelector` copy and small
policies into `captures-app::capture_menu`, exposed to AppKit through
`captures_capture_menu_v1` (JSON, freed with `captures_settings_free_v1`) and an
allocation-free guidance hit test. Both hosts now compute the controls-visibility
note from recording capabilities ("These controls **won’t**/**will** show in
screenshots|recordings"; Linux adds the Hide controls hint and never links). Where
controls can be excluded the note, and "Auto-capture is on…", link to Preferences:
the menu closes and Preferences scrolls to that row and highlights it for the
shipping 2.4 s. Full screen shows the display identity (OS name, W × H, and
"· N FPS" in Record) instead of guidance. The recording row uses labelled
FPS (60/30/15) / Max resolution selects, Show cursor / Show clicks / Desktop audio
switches with On/Off/Unavailable text and unavailable-reason tooltips, coupled
cursor/clicks, and the microphone select's "Selected microphone" and "Loading
microphones…" states. The primary button uses
the shipping labels and hides under auto-start unless a start failed; AppKit Record
now honors auto-start like shipping and wgpu, while tray/shortcut Record Full Screen
never auto-starts. Guidance uses the shipping copy and chip placement, stays until a
window is selected, hides while dragging a region and fades within 28 points of the
pointer (12-point leave slack). The wgpu region drag also settles at the release
point when a slow frame batches the release with later motion, including when a
target shortcut changes the rendered surface to Window/Full screen before that
release is consumed. The owned drag uses pointer-up position and Shift with the
retained aspect; inactive settlement emits no capture action. Returning to Region
keeps the selection confirmable rather than leaving Capture/Enter disabled.
The controls/input regression forces that interleaving with distinct last-motion,
release and later-motion positions, Free/16:9/Shift geometry and both auto-start
settings. AppKit's separate input path is unchanged; Windows shares this wgpu fix
but host execution is unverified, and Wayland region capture remains gated.
Private-X11/software-GL checks do not close physical input, compositor, mixed-DPI
or accessibility acceptance on any platform. The segmented
indicators slide and the Record row arrives as shipped (see the motion slice below);
both hosts draw the shared segment icons (wgpu `SegmentGlyph::Icon`), and Full screen
now shows shipping's `.recording-display-icon` above the display identity: a 68 × 50
glass tile (`--glass`, `--glass-border-strong`, `--r-xl`, `--glass-shadow`) holding the
34-point display icon at a 1.4 stroke, one `--s-4` gap above the name, with the group
still raised 60% of its height. Wayland remains open.

The menu's in-flight states now follow shipping `RecordingSelector` on both hosts,
through the shared `capture_menu::primary_action` state. A start shows "Capturing…"
(Screenshot) or "Starting…" (Record) and disables the primary; under auto-start the
hidden primary reappears for it. Shipping hides the selector as soon as
`capture_selection_screenshot` begins, so a screenshot's "Capturing…" lasts only
until the host closes the menu (a frame or so); a Record start keeps the menu up with
"Starting…" until the take is prepared (the recovery bundle, and on AppKit the FFmpeg
check), as `start_recording` does until its HUD is ready. Choosing another display in
Full screen keeps the current menu, its snapshot and its selections, up with
"Switching…" until the new display's session is ready, then replaces it (wgpu declares
one viewport per monitor). While either is in flight, further starts, display changes
and shortcut routing are ignored and Escape or Close still cancels.

A failed Record start or display switch now keeps the menu open on both hosts, as
shipping `RecordingSelector` does when `start_recording` or `select_capture_display`
returns an error: the in-flight label ends, the mode, target, region, window, aspect and
Record options stay, a switch returns to the display it was on (its session, snapshot
and select value), and the error shows inline until the next start or switch clears it,
so the user can retry or choose something else. Under auto-start the hidden primary
returns as Retry capture / Retry recording. The error is shipping's
`.recording-selector-error`: the panel's last row, a full-width band under the note
with a `--danger-border` top rule, `rgba(--theme-signal-rgb, 0.16)`,
`--theme-signal-text` at `--text-sm`, `--s-4 --s-5` padding and the panel's `--r-2xl`
bottom corners (wgpu `capture_controls::show_error_band`, AppKit
`CaptureMenuErrorBand`, which also posts a VoiceOver announcement for `role="alert"`).
Inline, as in shipping: the recording toolchain check, a vanished display, target
validation, the recording draft (`RecordingSession::prepare`, on AppKit also the
FFmpeg check) and the new display's session or snapshot. The host dialog stays only
where shipping's selector is already gone: a screenshot capture (shipping hides the
selector first), the countdown or HUD after a prepared take, and failures opening the
menu. Escape with a menu select open matches shipping on wgpu: shipping's selector
takes Escape on `window` in the capture phase, so one press closes an open
`CustomSelect` and cancels the capture ("lets one Escape close an open control and
cancel the selector exactly once"), and wgpu reads Escape before its select and closes
the listbox on the same press. AppKit's `NSPopUpButton` menu tracking consumes the
first Escape natively (it closes only the menu) and a second press cancels, an accepted
platform-native difference. Verified with wgpu unit tests and AppKit XCTest sources.
Microphones enumerate as shipping `loadAudioDevices` does: once per menu, the first
time it shows Record with a microphone available (no longer when the menu opens, and
kept across a display switch), with the select disabled and "Loading microphones…" /
"Loading microphone…" until the list arrives. Rust unit tests and AppKit XCTests (not
run here) cover the labels, the disabled and hidden primary, blocked starts and the
one-time microphone request; the private-X11 capture and recording smokes exercise
the menu's start paths.
Verified with Rust/XCTest source tests and private-X11 capture/recording smokes;
AppKit compiles and runs only in macOS CI, and Windows presentation is unverified.

The overlay guidance slice gives the direct Region and Window overlays the shipping
`CaptureGuidance` chip that New Capture already drew, one implementation per host
(AppKit `CaptureGuidanceChip`, wgpu `capture_controls::paint_guidance`). The
two-row glass chip sits 16% from the top, fades and slides in from 6 points higher,
hides while a region is dragged out and fades within 28 points of the pointer
(12-point leave slack). The window overlay switches to "Click to capture this
display" over the desktop or shell chrome. A click without a drag re-keys the chip
like shipping: the "Click and drag" copy, an 80% accent border and the sideways
nudge for 1.8 s. Placement, feedback timing and the pure pose model
(`capture_menu::GuidanceChip`) live in `captures-app`; the fade, slide and nudge
are `motion` catalog entries, so reduced motion lands every change at once. The
manual (confirm with Enter) fixture mode adds "Press Enter to confirm" to the hint
row on both hosts. Both hosts draw its `--glass-shadow` (see the preview effects
slice). Verified with Rust unit tests,
XCTest sources and the private-X11 capture smoke, which checks the chip's 16% top
edge and ducking with settled pixels; AppKit runs only in macOS CI, and Windows and
Wayland presentation are unverified.

The motion slice moves shipping animation into `captures_app::motion`: each
shipping `@keyframes` rule with its `animation` timing, and each `transition`,
as data whose durations and easings name the `--dur-*` / `--ease-*` tokens
(literal values only where the shipping CSS hard-codes them, such as the 0.52 s
preview arrival). `prepare.mjs` exports the `--ease-*` tokens as cubic-bezier
control points; wgpu samples poses with the shared solver, and AppKit reads the
same keyframes through the settings ABI's `motion` operation and hands them to
Core Animation as presentation-only animations, so model frames and alpha stay
settled for code and tests that read them. Both hosts now play:

- update notice `ui-pop-in` (`--dur-4`) and the restart exit 3 s into the restart
  state, which since November 2026 crumbles the card into the mini previews'
  Delete dust (`update_notice::restart_dust_particles`) on every host instead of
  fading it (the stub closes once the dust ends);
- launch notice `startup-arrive`, rising from below when the caret points down;
- the recording-saved (15 s) and controls-hidden (6 s) lifecycles: arrive, hold,
  and fade out ending 200 ms before the window closes. A save that extends the
  saved notice's life holds it steady instead of replaying the entrance;
- mini-preview `thumbnail-arrive` for each newly decoded card, including its
  3 px media blur;
- countdown scrim/content fade-in and the cancelling fade-out;
- capture menu `recording-options-arrive` on the Record row, and sliding
  `.capture-segmented-indicator`s for Screenshot/Record, Region/Window/Full
  screen and the Preferences Appearance control (`--dur-4` `--ease-standard`);
- the Preferences save-status pop-in (`--dur-2`);
- History card hover lift (2 pt over `--dur-3`) with its `--shadow-sm` →
  `--shadow-md` shadow; wgpu also eases the border.

Reduced motion follows the shipping global rule (0.01 ms animations and
transitions): entrances and transitions land at rest with no frames between,
and an exit keeps its delay and lands on its final keyframe. The two lifecycle
notices are the exception: shipping's rule would jump straight to their
invisible final keyframe, so both hosts keep them still and visible until their
windows close. The existing system Reduce Motion wiring (AppKit workspace
setting; wgpu portal/Windows preference or `--reduced-motion`) drives all of it.
wgpu requests repaints only while a pose changes, and its motion wrapper keeps
widget ids stable when an animation settles. The preview arrival's 3 px blur and
the History hover shadow now play too (see the preview effects slice), as do
segment label colours (`color var(--dur-3) var(--ease-standard)` toward the
hovered or active label, `segment_label`) on the Preferences segmented controls
and the capture menu's Screenshot/Record and target switches, and the shared
select listbox's `ui-pop-in` (`--dur-2`, `--ease-out`) in wgpu. AppKit's capture
menu segments now rest on `--glass-text-muted` like shipping instead of always
`--glass-text`. Not reproduced: AppKit's History hover border easing, pop-ins on
AppKit's select menus (system menus) and on the wgpu screenshot editor's Format
and Output size menus, which are still egui `ComboBox` popups where shipping uses
`CustomSelect` (its crop aspect and font menus are native `<select>`s). Confirmation dialogs are native in shipping and have no
entrance to match. Verified with Rust/XCTest source tests and private-X11 smokes;
AppKit runs only in macOS CI, and physical macOS/Windows motion acceptance remains
open.

Region preparation starts with `captures-app::selection`: shared create/move/
corner-resize and settled-aspect geometry, including Shift precedence, fractional
coordinates and the shipping minimum/clamping rules. A checked, allocation-free
C ABI exposes the same functions to AppKit without per-pointer-event JSON.
176 differential vectors execute the shipping TypeScript oracle; Rust compares
both drag and settled-aspect outputs. Regenerate intentionally with
`node scripts/native-selection.test.mjs --write`; the normal repository gate
rejects stale vectors. `captures-app::region` now owns a bounded frozen-frame
session, or a live-desktop session without a retained frame. Confirmation uses
fresh pixels/cursor after any countdown, rejects changed display geometry/scale,
crops using actual buffer edges, and shares the cancellation/commit gate before
persisting region history. Cursor compositing happens after cropping so an
outside hotspot cannot leave a clipped arrow fragment. Its opaque C ABI lends
read-only pixels without a full-desktop temporary file or JSON image transfer;
hosts must retain the session until every image provider and worker has finished.
Rust pixel/source-selection tests and Swift ABI tests cover these contracts.
The AppKit host now connects a native region panel with draw/move/corner resize,
all six aspect presets, Shift-square override, Enter/Cancel and automatic start.
Its layer-backed frozen image stays separate from the input-driven scrim canvas
and native controls. Preparation/selection keep the same Escape generation; the
countdown starts only after confirmation. The Windows/X11 candidate connects the
same shared session and selection geometry, with a private-X11 repeated-capture
pixel/persistence gate. Wayland's host visibility/placement gate remains open.
Neither this stage nor its synthetic input/render checks close the
capture-overlay gate: real display/permission/session/VoiceOver verification,
and full capture-menu UI parity remain required. Shipping's overlay has no magnifier and
only dims (`capture.css`: "never blur"); the editor's Wand loupe, which both hosts have,
is its only magnifier, and the glass panels' `backdrop-filter` stays with the other
backdrop-blur work.

Window capture begins with a behavior-preserving extraction of pixel-source
policy into `captures-capture`. The shipping host uses the shared stack-occlusion
check, composited-crop/native fallback and blank-frame heuristic. A failed native
capture must never fall back to pixels from a covering window; known same-app
untitled transients retain the existing exception. Error messages/categories and
the existing shipping tests are preserved. Native-coordinate buffer scaling,
clipped window rectangles, freeze-frame corner-radius inference and antialiased
macOS corner masking now use the same shared algorithms. The host still supplies
the macOS fallback radius and decides where that mask applies; Windows and Linux
do not gain rounded masks. This extraction alone implements no new native capture
mode on any OS.

A follow-up shared-core stage moves window target classification into
`captures-capture`: display membership, empty/minimum-size filtering, Captures'
internal surfaces, shell edge strips, desktop backdrops and excluded system apps
now produce shared capturable/shell-chrome groups. The macOS Screenshot and
Windows NVIDIA overlay exclusions retain their compile-time platform gates. The
shipping host still owns enumeration failures/logging and applies snapshot chrome
refinement after classification.

`captures-app::window::WindowSession` now owns native preparation, frozen pixels,
target descriptors and window/display confirmation. Its versioned C ABI exposes
the same session to AppKit, including borrowed RGBA storage with the region
session's lifetime contract. Hosts supply the OS corner-radius fallback, hide and
settle their windows before capture, and retain the event-loop capture-flow guard.
No pixels enter JSON or temporary preview files. Safe frozen crops keep their
original pixels/cursor; countdowns always refresh pixels, window geometry and
cursor. Unsafe/blank crops use the shared native-surface fallback, never a crop of
an occluding window. Display/shell selections persist display-mode history;
window selections persist window-mode history. Cancellation and session checks
surround capture and use the existing commit gate before persistence.

The native session deliberately fails closed when live target enumeration fails,
the target disappears or moves to another display, or display geometry changes.
It retains the **unfiltered** stack for occlusion checks: a window too small to
pick may still cover the selected target. These are stricter than the legacy
host's stale-descriptor fallback and filtered frozen stack; legacy behavior is
unchanged. Unit tests distinguish frozen/fresh geometry and pixels, small
occluders, source failures, cursor spaces, output metadata and macOS-only masks.
Native window selection now connects that session to AppKit and the Windows/X11
wgpu candidate: hover bounds/name, click selection, Enter/Capture, automatic start,
freeze/live selection and countdown. Both retain the flow/session through worker
completion and close native selectors before capturing. Wayland window targeting
remains unsupported. Shared-core tests and ABI compilation do not close the
cross-platform capture gate or select a Windows/Linux renderer.

Window-slice acceptance remains explicit: macOS and Windows are implemented but
real-desktop behavior is unverified; Linux X11 has private-Xvfb pixel/persistence
and injected-input coverage, not hardware acceptance; Wayland is unsupported.
The X11 test checks repeated asymmetric window pixels, frozen/fresh countdown,
live selection, native-surface fallback under occlusion, disappearing targets,
desktop fallback, manual versus automatic confirmation, cross-app Escape and
simulated session cancellation. Real permissions, multiple displays/DPI, system
lock, accessibility and compositor/GPU behavior remain open.

The window session also owns pointer hit testing: native z-order, stable equal-
level ordering, half-open edges, negative origins and Windows DIP conversion.
Shell chrome and empty desktop hits select the display. The allocation-free C ABI
returns a prepared-window index, not JSON on every pointer event. 120 differential
vectors execute the shipping TypeScript picker; regenerate intentionally with
`node scripts/native-window-hit.test.mjs --write`. The normal gate rejects stale
fixtures. Hosts still own drawing, focus and confirmation.

The macOS version-to-window-radius fallback also lives in `captures-capture`,
shared by the shipping adapter and allocation-free native C ABI. AppKit supplies
its OS major version; Rust owns the pre-26/26+ policy. Native hosts do not import
the Tauri-dependent `captures-macos-window` adapter.

The first [shared wgpu candidate](../apps/native/wgpu/README.md) uses egui/winit
with retained image textures and event-driven immediate-mode UI, an additional
approach to evaluate against the retained/native candidates below. It implements
fixture preferences/history/HUD, a fade/settle probe, editor rendering and hidden
idle. It does **not** implement dust parity, production domain logic or complete
accessibility/IME/overlay behavior. No performance win or renderer decision follows
from its existence. Compare equivalent workloads only; the AppKit dust and wgpu
fade/settle probes are deliberately not equivalent effects.

The next implementation milestone is **comparable workbenches on all OSes**, not
the next Mac-only screen. Exercise each candidate with:

- Preferences: Captures-styled controls, light/dark/themes, editable search text,
  keyboard focus and scrolling; expose accessibility roles and values.
- History: empty, 100 and 1,000 image-backed rows, filtering/scrolling, bounded
  thumbnail residency and release after closing.
- A transparent desktop preview and HUD: hover/hit regions, running/paused/hidden
  states, cold/warm dust and survivor settle, cancellation and reduced motion.
- An editor rendering probe: large image, multiple layers, pan/zoom/rotate and
  editable text/IME. This tests renderer suitability, not editor feature parity.
- Lifecycle: hidden/minimized/occluded idle, mixed/fractional DPI, repeated
  open/close and resource recovery. No recurring redraw loop for static scenes.

Extend the AppKit workbench to these same cases where it is incomplete. Reuse
tokens/assets and deterministic effect fixtures; do not translate the entire app
into each candidate just to evaluate it. Preserve custom Captures styling and
compare equivalent work, including setup costs, rather than native stock widgets
against fully styled screens. Record missing input/accessibility support as a
candidate cost, not as a task deferred until after renderer selection.

| Platform | Candidates | Questions the prototype must settle |
| --- | --- | --- |
| Windows 11 | Win32 host + DirectComposition/Direct2D/DirectWrite; shared Rust retained scene renderer using wgpu + native text/accessibility adapters | Idle wakeups, GPU allocations, composition-only motion vs texture uploads, custom controls, UI Automation/IME, transparent click-through windows, mixed DPI, device loss |
| Linux X11 + Wayland | GTK4 host/custom snapshot nodes (not default widget styling); shared Rust wgpu renderer with winit/Wayland/X11 host and AccessKit | Fractional scale, text quality/IME, AT-SPI, transparent overlays, compositor/frame callbacks, portal permissions, tray support, occlusion, integrated GPU/software fallback |

GPUI remains a comparator only: its tested CPU-raster/texture-upload dust path was
expensive; that result does not disqualify every GPU implementation of the effect.
Use ordinary custom Captures controls, not stock GTK/WinUI visual styling. Prefer
shared components only after representative screens meet parity and resource
gates. If one scene needs platform rendering, isolate that component rather than
forcing all screens into the same renderer. Record toolchain, dependency/license,
binary size and accessibility cost with the performance decision.

### Custom color picker — macOS, GTK and Win32

Every native host opens one token-drawn picker from the editor's custom
color tile and the Preferences theme wells instead of the system color UI
(macOS Colors panel, GTK's color chooser, `ChooseColorW`): a hue/saturation
wheel drawn at the current brightness (red at 3 o'clock, hue turning
counterclockwise, white at the center), a brightness track and, where the
color keeps alpha, an opacity track over a checkerboard, on a
`--surface-overlay` card with `--shadow-lg`. Tab moves between channels,
arrows step them by 1%, Escape/Return or a press outside close it. Opacity
is stored as `#rrggbbaa`, which the shared renderer reads, for stroke, fill,
text, text plate and canvas background colors; shadow colors (own Opacity
field) and the theme accent/signal stay `#rrggbb`, so their picker has no
opacity track. The color math, wheel mapping and layout are shared in
`captures_app::editor_chrome::colors::picker`.

- macOS (`EditorPickers.swift`, `PickerColorWell`): a child panel with
  VoiceOver sliders per channel; `NSColorPanel` is never built. Built and
  tested on macOS 26.6.2 (EditorPickersTests, ScreenshotEditorTests); a
  real click on Preferences' Accent well opened the card.
- GTK (`editor/color_picker.rs`): a popover; channel values are the
  group's accessible description. Unit-tested; X11 (Xvfb) click on the
  Accent well saved a picked color. Wayland not run.
- Win32 (`color_picker.rs`): an owned popup with its own message loop near
  the pointer, reporting after each drag, held arrow key or close (one undo
  step per gesture); the window name carries the channel values for
  Narrator. `--select color-picker|color-picker-opaque` renders it over
  Preferences. Cross-compiled, clippy-clean and unit-tested under Wine;
  its pixels were rendered through Direct2D under Wine and inspected. Wine
  has no DirectComposition, so the live popup, pointer and keyboard input,
  placement and Narrator need a real Windows run.

## Measurement protocol

The prior [AppKit experiment](https://github.com/joswayski/captures/pull/529)
passed 24/24 dust/settle checkpoints. Its AC-run dust medians were 54 MiB / 8.0%
of one CPU core / 97.5 observed changed frames/s, versus 196 MiB / 27.5% / 40.9 for
Tauri. AppKit preparation was about 132 ms. These are **component results**, not
whole-app budgets, GPU presentation timestamps, or proof this workbench is faster.

Run release builds, same machine, power mode, scale and refresh rate. Separate
resource trials from screenshots/frame observation. One discarded warmup and at
least three measured trials, rotating renderer order. Keep raw results and build
identity. Compare equivalent content and functionality; a mock screen versus a
full application is not a valid whole-app performance comparison.

| Workload | Required observations |
| --- | --- |
| Cold launch → first usable screen | Process-tree physical footprint, startup latency, first input latency |
| No windows; Preferences idle; HUD idle; history idle | 60-second CPU time, wakeups, memory; no continuous display link or polling for static screens |
| Preferences | Search/type, focus, appearance/theme switching, scroll; input p50/p95, text and accessibility parity |
| History | Empty / 100 / 1,000 entries, scroll/filter/open; image cache residency and eviction |
| Editor | Large image + multiple layers, pan/zoom/rotate, text input; recording playback/seek/export in later stages |
| Transparent preview | Hover controls, pile expand/move, new captures, self-drop shake, cold/new-image dust, warm repeat dust, survivor settle, reduced motion |
| Recording | Running/paused/hidden HUD and indicator, mic changes, real recording overhead separated from UI |
| Lifecycle | Hidden/minimized/occluded, screen sleep/wake, 1×/2× display changes, 30-minute churn, memory after close/GC/resource release |

Measure preparation in distinct phases: decode, cover crop, atlas filtering,
layer construction, animation submission, and total first-action latency. Moving
work before a timer or prewarming does not remove its cost. The workbench batches
isolated padded chips into one filter atlas to reduce repeated Core Image renders;
this is an **unverified optimization candidate** until the original visual gate
passes and cold setup improves. Do not blur a whole source image and then slice:
that changes chip edges. Do not hide preparation in an unbounded cache.

Acceptance targets to validate on hardware: no application-owned recurring frame
callbacks when static/hidden; UI-only idle CPU median below 0.5% of one core;
p95 ordinary input response below 50 ms; animation work within the display budget
(16.7 ms at 60 Hz / 8.3 ms at 120 Hz); no sustained memory growth after repeated
open/close cycles. Cold dust preparation target is under 16.7 ms, with a responsive
fallback if it cannot meet the deadline. These are targets, not measured claims.
Preserve physical-footprint/process-tree measurement from #529 for comparisons;
the initial runner's `ps` RSS is only a diagnostic, never a substitute.

### Win32 updates, Open With and startup recovery

The Win32 host now ports the packaged wgpu host's remaining installed-app behavior
through shared code. Open With: an installed release accepts plain path and
`file:` URI arguments (`preview_channel::local_media_path`), development builds
`--open-media PATH` or `-- FILE...` with `--live`; files forward through the
existing `captures_app::instance` election and import one at a time through
`Request::OpenMedia` (the same import wgpu and GTK use), then open the screenshot
or recording editor. Open With launches open only the editors, as shipping.
Updates: the resident app owns `CheckWorker::preview`, checks at launch and
every five minutes, and drives Preferences' Updates card with shipping's
`UpdateSettings` copy (Check Now, Version N is available with Update now, the
progress bar, Up to date, “Couldn’t check for updates”, “Update failed” with
Try again, the captur.es fallback). The tray's Check for Updates checks and
scrolls to the card. Update now downloads and verifies, then calls
`launch_preview_install` with a restart intent (previews, editors, Preferences)
and quits; it refuses during a capture or recording. The floating update notice
followed later (see the Win32 update notice slice below). Startup recovery: `recovery::Startup` arms before profile
import, readiness is acknowledged after settings, a Direct2D device and the
bundled media tools check out, forwarding and normal Quit finish it, and only
the elected primary consumes the restart intent.

Renderer: Win32 keeps reporting `updater::Renderer::Wgpu`. The release update path
(`preview::Client`) reads the Tauri-compatible `latest.json`, which has no
renderer field; `ReleaseInfo.renderer` only labels the release and is compared
in shutdown intents, and the recovery helper hard-codes `Wgpu` for non-macOS
hosts. Only the signed development manifest (`UpdateClient`) matches
`renderer`, and its published Windows/Linux manifests say `wgpu`. A new `Win32`
or `Gtk` value would break the recovery helper's matching and every existing
`wgpu` development manifest without changing what the release channel installs,
so it waits until native publication resumes with per-host manifests.

Verified only under Wine (x86_64-pc-windows-gnu): clippy, 54 tests (argument
parsing for paths, file URIs, UNC URIs, flags and readiness pairs; card states)
and offscreen renders of each card state. Physical Windows, a real NSIS install,
Open With from Explorer, a real update and recovery after a failed launch are
unverified. macOS, Linux: unchanged.

### Win32 update notice

The Win32 host now draws shipping's floating update notice
(`apps/native/windows/src/update_notice.rs`) from the shared
`update_notice::present` copy: a solid `--surface-raised` card with
`--shadow-md`, a 1 px border and `--r-xl`, in a `WS_EX_NOACTIVATE` topmost
DirectComposition window that never takes focus, placed by the shared
`update_notice::placement` with a caret toward the notification-area icon, or
the caretless tray-corner fallback when the icon has no rect. Rows follow
shipping's four-track grid (compact cards share spare height; notes take it
otherwise). The resident app maps `CheckWorker::preview` to shipping's
`UpdateStatus` (verifying reads as a finished download, a verified package
after Update now as the three-second restart, a failed download as "Could not
install the update: …" with Try again installing). Shipping's
`schedule_update_notice`/`notice_disposition`: a newly available version opens
the notice once per session (forgotten after an up-to-date result), deferred
while a capture, selector or recording runs; a failed install started from the
notice shows even mid-capture; the tray's Check for Updates shows it while an
update is available or downloading. The tray's update row and tooltip follow
the same status through the shared `tray_update_item`/`tray_tooltip`
(shipping's `refresh_tray_update_state`: the available row pinned above New
Capture with a separator, Installing/Restarting disabled, the update tooltips);
a unit test checks the pinned order, while a real Preview update reaching the
tray is unverified on Windows. Later/Close hide it except while
downloading or restarting; What's new / Hide persist `show_update_changelog`
(through Preferences when open, moving its switch); Update now, Try again and
Check again use the Updates card's steps; View release, pull request numbers
and "download from captur.es" open the browser; an install refused by a
running capture becomes the notice's error. Notes scroll with the wheel. UI
Automation reuses `panel_uia.rs`: title heading, description, notes headings
and items, progress/restart/close-warning as status lines, the error as an
alert, and every button invokable by its shipping name ("Open pull request N"
for numbers). `--scene update --update NAME [--tool fallback] [--select
notes-hidden]` renders the shared fixtures offscreen. Not ported: the
`ui-pop-in` entrance and restart exit fade (the spinner, indeterminate bar and
emptying restart bar do animate). The restart exit is now the shared Delete
dust, drawn with the mini previews' chips (`--dust-at MS` renders it).

Physical recheck at 8ce4447b (Windows 11, 4K at 150%, Narrator, UIA
inspection) and what changed after it, none physically rechecked:

- After Hide the caret vanished and the card moved 12 px left (8 pt: the
  caretless fallback's frame). The height change re-resolved the placement
  from a fresh tray lookup, which failed. A re-placement now keeps the last
  tray rect that gave a caret (`anchored`, Wine-tested).
- From tray Check for Updates the notice had no caret and sat about 75 px
  above the taskbar: it was placed once, while the tray menu was closing and
  the icon had no rect. It now polls the rect like the launch notice
  (`should_retry_tray_rect`, 20 × 50 ms) before showing or falling back.
- Opening raised no UIA event: the announcement was raised before the
  window had a provider a client knew of. Once shown, the notice raises
  WindowOpened, a structure change and an `ImportantAll` notification with
  its title and description, without taking focus. Headings report the
  localized control type "heading" (with their level) instead of plain text.
- `--scene update` refused to run without `--screenshot`. It now opens the
  fixture as the live notice, anchored to the taskbar's notification area
  (`--tool fallback`: the corner), and quits on Later/Close; its buttons
  reach no worker and it never writes settings. Under Wine every live window
  fails to create its DirectComposition target, so this is unverified.

Checked for these fixes: fmt, clippy `-D warnings` and 60 Wine tests (new:
the placement keeps its caret and edge across a failed lookup, and History's
UIA tree holds the recovery rows' text and error), and offscreen renders of
the notes-hidden and notes-shown notice identical to the earlier ones.

Physical recheck at 5b4b82ef (Windows 11, 4K at 150%, Narrator, UIA
inspection):

- PASS: the caret stays put after Hide and What's new, and on launch-check
  opens. History's interrupted-recording rows are read. The hovered pile
  glows.
- The update and launch notices raise their UIA notifications, but Narrator
  did not speak them. In that setup it did not speak a WPF control app's own
  notifications either, so the environment may be the cause. Unchanged.
- From tray Check for Updates with the Captures icon in the hidden-icons
  flyout, the notice opened caretless at 3129,1725 (684×336), above the
  still-open flyout, and stayed there once it closed. While the flyout is
  open the icon's rect lies inside it, above the taskbar, so the 20 × 50 ms
  poll ended in the fallback. The notice now ignores the tray rect while a
  popup menu or the overflow flyout is visible (`capture::shell_menus_open`,
  New Capture's check from 59aa2a22), waits up to New Capture's 750 ms for
  them to close, then polls as before. If it still shows by the caretless
  fallback, it polls every 250 ms for up to a minute and moves to the first
  usable rect (the hidden-icons chevron), without activating
  (`next_poll`, Wine-tested).
- History's title and section headings were Text without the localized type
  "heading", and the interrupted-recordings group had no name. UIA has no
  heading control type; Narrator's heading navigation reads
  `UIA_HeadingLevelPropertyId` on Text or Group elements. History's `h1` and
  `h2`s already reported HeadingLevel1/2 (as panel headings did), so these
  now also report the localized type "heading", and the group is named
  "Interrupted recordings" (Wine-tested). Why Narrator's H found no History
  heading is therefore not explained by a missing level.

These fixes are not physically rechecked. Checked: fmt, clippy `-D warnings`
and 62 Wine tests (new: the flyout wait and fallback re-placement decision,
and History's heading levels).

Windows: implemented, verified under Wine only (x86_64-pc-windows-gnu): fmt,
clippy `-D warnings`, 58 tests (4 new: status mapping, disposition, per-version
dedupe with capture deferral, failed-install reopening) and offscreen renders of
every fixture in light and dark compared with the Tauri harness
(`?view=update&mock=1`). A live notice window, its placement against a real tray
icon, focus behavior, Narrator and a real update are unverified. macOS, X11,
Wayland: unchanged.

### GTK updates and startup recovery

The GTK host now installs release updates through the same shared code as
Win32 (`apps/native/gtk/src/updates.rs`). The resident app, not Preferences,
owns `CheckWorker::preview` (still `Renderer::Wgpu`, for the reason in the
Win32 slice): it checks at launch and every five minutes, and Preferences'
Updates card follows shipping's `UpdatePreferences` copy: Check Now, Checking
now…, "Version N is available" with its download size and Update now,
Installing… with the status detail and a 4 px accent progress bar (a pulse
while verifying), Up to date in positive text, "Couldn’t check for updates",
"Update failed" with Try again, Update complete / Restarting…, shipping's
open-captures warning, the error as an alert and the Linux captur.es fallback
with a real "download from captur.es" button. The old Package verification row
and disabled "Restart and install" note are gone. Update now downloads and
verifies, then (refusing while a capture, selector or recording runs) calls
`launch_preview_install` with the open previews, editors and Preferences,
closes the editors so their drafts save, and quits; the copied helper replaces
the AppImage (`InstallTarget::AppImage`, from `$APPIMAGE`) once the package-use
lock is released, keeps `.Captures-previous-<uuid>.AppImage` until readiness,
and relaunches with the readiness pair. A `.deb` install is
`InstallTarget::Manual`, so the worker never stages it; the card then shows
shipping's View release (the GitHub releases page), without a size, with the
wgpu host's Debian copy as its description, and the fallback paragraph says
Debian packages replace the app. The tray's Check for Updates now follows
shipping's `handle_tray_action` (see the GTK live update notice slice). `recovery::Startup` arms before the native
profile import; `--native-update-ready-file`/`--native-update-ready-token`
parse as on Win32; only the elected primary takes the restart intent, which
reopens previews, editors and Preferences instead of the launch window; the
acknowledgement waits for loaded settings, a GDK display and the packaged
FFmpeg/FFprobe beside the executable; forwarding and a normal Quit finish the
companion. The fallback's Debian/AppImage sentence sits on its own line under
the inline link (GTK's inline-link row cannot wrap a long tail).

Verified on X11 (Xvfb) only: GTK fmt, clippy `-D warnings`, 11 tests (9 new:
card states, the `.deb` card, readiness flag parsing, fixtures);
`smoke.py --only update_card` (9 card states over AT-SPI: button name and
sensitivity, status text, progress bar, error alert, fallback button) plus the
preferences, live, tray, open_with and notices steps; `--update-card` renders of
every state compared with Tauri's card markup and CSS; and a development
`--live` launch with a hand-written ready file and restart intent, which
reopened Preferences, one preview and one editor and wrote the token. A real
AppImage replacement, a real `.deb`, recovery after a failed launch, Orca and
Wayland are unverified. Windows, macOS: unchanged.

### GTK live update notice

Live update checks now open the GTK floating update notice, following
shipping's `apps/desktop/src-tauri/src/updates.rs`. `updates::notice_status`
maps the resident worker's `CheckStatus` to an `UpdateStatus` for the
shared `update_notice::present`: Available carries the display version, the
release notes, the download size, the open-captures warning and, for a `.deb`,
`installable: false` with the GitHub releases page; Downloading keeps its
progress; Verifying and Cancelling are an indeterminate download; a package
held by a capture reads as Available again (Update now installs it); a failed
download or install is `Error { retry_install: true }`; and a check's progress
or failure shows only after a manual check (`check_error_status`). Once Update
now hands off, the native install starts the helper and quits in the same
main-loop turn, so the notice shows the finished download (a full bar) and
does not use shipping's three-second "Reopening in N seconds…" countdown,
which would promise a relaunch time the helper does not keep. The notice
closes as the app quits.

`updates::Schedule` holds shipping's policy as a pure function: one notice per
newly available version (`notified_version`, cleared on Up to date), deferred
while a capture, selector or recording runs and shown afterwards only if that
version is still available (`schedule_update_notice`, `notice_disposition`).
A visible notice updates in place without raising or focusing; on X11 it maps
with a zero user time, like shipping's non-focusable window. Notice actions
run the real paths: Update now/Try again download (or install a held
package), View release opens the releases page, Check again checks, and pull
request and captur.es links open in the default browser. Hide/What's new still
persist `show_update_changelog`, and dismissal is refused while busy. The
tray's Check for Updates matches `handle_tray_action`: an update in hand shows
the notice without rechecking; otherwise it checks and shows the notice for an
update, or a "Captures is up to date" or "Could not check for updates" dialog.
It no longer opens Preferences, as shipping's does not.

`--scene update --update-live NAME` renders a live worker state through the
same mapping; a development `--live` app takes `--update-script
available|retry`, a scripted update source (no network, no install; the
install only quits) that the smoke's new `update_notice_live` step drives.

X11: implemented and verified under Xvfb: GTK fmt, clippy `-D warnings` with
and without `layer-shell`, unit tests for the status mapping and the
show/defer/dedupe/tray decisions, the smoke's `update_card`, `notices`,
`live`, `tray` and `update_notice_live` steps, and light and dark
`--update-live` renders compared with the fixture renders and shipping's
`.update-*` CSS. Wayland: `notices` and `update_notice_live` passed on
headless Sway 1.9. A real release check, download and AppImage install from
the notice, a real `.deb`, focus behaviour under a real window manager and
Orca are unverified. Windows, macOS: unchanged.

### Performance and UX pass (November 2026)

Shared (every host): an inline text keystroke no longer recomposites the
canvas, since the edited layer is hidden and nothing else can change while the
input is open; only its geometry is measured again. Compositing copies fully
opaque rows as bytes when building the source pixmap and composing back, and a
transparent editor background starts from a zeroed buffer. The default Save
(PNG, Preserve) reuses History's PNG as the export (the same bytes) instead of
encoding the frame twice, and other formats encode alongside History's pair.
The recording editor's unedited source frame uses the fast preview PNG level,
like edited preview frames (lossless, same pixels).

GTK: the screenshot editor now autosaves its draft 700 ms after each edit on
its worker through `DraftAutosave`, waiting while a label is open, as the
Win32 and AppKit editors do. Quitting (tray Quit, SIGTERM, `--quit-after`)
closes open editors first, because `GApplication::quit` skips
`close-request`, where the draft is flushed. In Capture History, Escape
disarms an armed Delete, Delete all or recovery Discard, as on macOS.

Win32: History's Escape disarms the same confirmations. The tray's Capture
History and Open Save Location failures now show an error dialog instead of
only writing to the absent console.

X11: verified under Xvfb with the smoke's `history` (Escape disarming Delete
all), `editor_close_keeps_open_text` and new `editor_autosave_survives_kill`
(an edit restored after SIGKILL) steps, and shared crate tests. Wayland:
not run. Windows: built on CI only. macOS: unchanged apart from the shared
crates; not run.
