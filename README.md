# Captures

A cross-platform screen capture utility for macOS, Windows, and Linux.

**[captur.es](https://captur.es)**

> [!NOTE]
> Captures is under active development. See [Platform status](#platform-status) below for current OS support and known limitations.

## A quick look

<table>
  <tr>
    <td width="50%">
      <img src="docs/images/capture-selection.jpg" alt="Captures New Capture bar in Screenshot mode with a region drawn over an aerial view of a container ship wedged across a canal" width="100%">
      <br>
      <sub><strong>Capture what you need</strong> · A region, a window, or a full display. Screenshot or record from the same menu.</sub>
    </td>
    <td width="50%">
      <img src="docs/images/screenshot-editor.jpg" alt="Captures screenshot editor with a desert canal, a Choke point label and arrow, a tiger on the left bank, and a container ship hanging off the right edge with an Expand canvas button" width="100%">
      <br>
      <sub><strong>Edit right away</strong> · Annotate screenshots with text, arrows, shapes, and crops.</sub>
    </td>
  </tr>
  <tr>
    <td width="50%">
      <img src="docs/images/collapsed-mini-previews.jpg" alt="Captures mini preview cards collapsed into a compact corner stack, with a close-up portrait on top marked Copied to clipboard" width="100%">
      <br>
      <sub><strong>Keep captures handy</strong> · Collapse recent captures into a compact corner stack until you need them.</sub>
    </td>
    <td width="50%">
      <img src="docs/images/video-editor.jpg" alt="Captures video editor trimming a total solar eclipse to a few seconds of totality, with crop handles and save controls" width="100%">
      <br>
      <sub><strong>Trim and export</strong> · Preview, trim, crop, and export MP4 or GIF with quality and audio controls.</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2">
      <img src="docs/images/preferences.jpg" alt="Captures Preferences showing the appearance, accent color, and capture settings" width="50%">
      <br>
      <sub><strong>Make it yours</strong> · Light or dark appearance, accent colors, shortcuts, and capture defaults.</sub>
    </td>
  </tr>
</table>

## Download

Captures runs on macOS, Windows, and Linux:

| Platform | Download |
| --- | --- |
| macOS 13+ (Apple silicon) | [Captures-macOS-Apple-Silicon.dmg](https://github.com/joswayski/captures/releases/download/preview/Captures-macOS-Apple-Silicon.dmg) |
| Windows 11 (x64) | [Captures-Windows-x64-setup.exe](https://github.com/joswayski/captures/releases/download/preview/Captures-Windows-x64-setup.exe) |
| Ubuntu / Debian (x64) | [Captures-Linux-x64.deb](https://github.com/joswayski/captures/releases/download/preview/Captures-Linux-x64.deb) |
| Other Linux (x64 AppImage) | [Captures-Linux-x64.AppImage](https://github.com/joswayski/captures/releases/download/preview/Captures-Linux-x64.AppImage) |

- **Automatic updates:** Installed apps check for signed updates on launch and every few minutes, or manually from Preferences and the menu bar / tray. Except for Debian packages, new versions download and verify in the background, so **Update now** only restarts Captures (reopening Preferences and open editors where they were), and quitting Captures installs a downloaded update so it opens on the new version next time. A new version opens an update notice with its download size; turn on **Hide update pop-ups** in Preferences to keep it to the menu bar / tray and Preferences (for example while screen recording). If Captures will not open or cannot install an update, reinstall using the links above. Older dated releases live in the [release archive](https://github.com/joswayski/captures/releases).
- **macOS:** Open the disk image and launch Captures. If it is running from the disk image, Captures offers to move itself to Applications. Once it runs from Applications, it ejects the disk image and offers to move the downloaded `.dmg` to the Trash. Dragging Captures to Applications yourself still works.
- **Windows:** The installer is not Authenticode-signed yet, so SmartScreen may warn on first install.
- **AppImage:** Replace your existing copy (normally `~/.local/bin/Captures.AppImage`) and mark it executable (`chmod +x`).
- **Release notes:** The update notice lists the changes for your platform.
- **Upgrading from older builds:** Earlier installs update automatically and import existing settings read-only. See [docs/releases.md](docs/releases.md) for backup and recovery details.

## Features

- **Flexible capture:** Regions (with aspect-ratio presets or `Shift` for a square), windows, or full displays. Screenshot or record from the same menu, with optional countdowns and auto-start.
- **Freeze screen:** Freeze the desktop while choosing a region or window so hover states, tooltips, and menus stay put (toggleable in Preferences). One switch shows the cursor in screenshots and recordings, keeping the active system cursor shape; the frozen screen shows where it will appear.
- **Screen recording & GIFs:** Record MP4 at 15, 30 or 60 FPS or at your display's refresh rate (up to 240 FPS), in H.264, or HEVC on Macs where only HEVC keeps every frame at that size and rate. When the video encoder cannot keep up, the capture menu and the recording say so and record at a lower, evenly spaced rate, with desktop audio and microphone, pause/resume/restart/mute mid-recording, take screenshots while recording, keep the capture region highlighted, and export as MP4 or GIF (WebM export is not supported).
- **Built-in screenshot editor:** Annotate with bold or regular text labels (placed text is ready to drag, with a quick bar for font, size, and alignment; images, shapes, and drawings get one for rotate, flip, and opacity), arrows, shapes, freehand drawings, drop shadows, rotation, crop, canvas expansion, eraser, clipboard image paste (`Cmd`/`Ctrl`+`V`), and PNG/JPEG/WebP export with live before/after compression previews. Unsaved edits restore if you reopen.
- **Built-in recording editor:** Zoom the preview anywhere from Fit to 800%, zoom into the timeline for frame-accurate scrubbing and stepping, adjust preview playback speed with a slider (`5%`–`200%`), trim, crop, resize, adjust audio, estimate output file size, and compare compression quality before saving. After saving, Copy puts the file itself on the clipboard, ready to paste into a folder, an email, or a chat.
- **Open existing files:** Open PNG, JPEG, WebP, GIF, MP4, and WebM files directly with Captures from Finder, File Explorer, or your file manager.
- **Mini previews & 30-day history:** Copy, save, or drag recent captures straight into other apps, drag a preview up or down (or out and back onto the stack) to reorder it, collapse previews into a movable corner stack, and browse, copy, or drag directly from 30-day history filtered by screenshots, video, or GIF. Copying a video or GIF from History copies the file, as Finder or Explorer would. A screenshot's preview follows its open editor as you draw, and dragging it or its History card out carries your unsaved edits. In Preferences, choose what a preview's spot shows while you drag it out: Dock gap (the default), Frosted imprint, or Quiet well.
- **Customizable & private:** Light, dark, or system appearance, accent colors, customizable shortcuts, searchable Preferences (`Cmd`/`Ctrl`+`F`), optional launch on login, and optional in-app feedback (never includes your captures). After an unexpected quit, Captures may send a redacted crash diagnostic (app version, OS, and crash summary; never captures or home-directory paths).

## Optional cloud accounts (in development)

Screenshots, GIFs, and recordings work completely offline and never require an account. Accounts, hosted uploads, and link sharing are not available yet.

## Wishlist

- Scrolling capture for content larger than the screen
- On-device text recognition (OCR)
- Repeat the previous capture area
- Pinned captures that stay above other windows
- Editable click highlights and keystroke overlays after recording
- Hosted sharing with `captur.es/<id>` links
- Faster recording on Windows and Linux

## Platform status

| Platform | Status |
| --- | --- |
| macOS 13+ | Supported (primary development target) |
| Windows 11 | Supported (active native parity work) |
| Linux X11 | Supported (hide recording controls manually during recording; physical-hardware verification pending) |
| Linux Wayland | Partial support (no window targeting, cursor capture, or click highlights; mini-preview stack cannot poll the pointer and may cover apps underneath) |

## Shortcuts

Defaults match each platform’s built-in screenshot keys. `Esc` cancels an active capture or countdown and returns to other apps as soon as the capture flow closes. Global shortcuts can be changed in Preferences. If another app already holds one (1Password’s Quick Access uses `Cmd`/`Ctrl`+`Shift`+`Space`, for example), the menu bar or tray menu and Preferences say so and link to the shortcut to change it; neither macOS nor Windows reveals which app holds it. System shortcuts such as macOS Visual Intelligence and keys assigned through the Wayland desktop portal are not detected this way.

### macOS

| Default shortcut | Action |
| --- | --- |
| `Cmd`+`Shift`+`Space` | Open New Capture |
| `Cmd`+`Shift`+`4` | Capture a region |
| `Cmd`+`Shift`+`W` | Capture a window |
| `Cmd`+`Shift`+`3` | Choose a display for a full-screen screenshot |
| `Cmd`+`Shift`+`5` | Record a region |
| `Cmd`+`Shift`+`Option`+`W` | Record a window |
| `Cmd`+`Shift`+`Option`+`3` | Choose a display to record full screen |
| `Esc` | Cancel an active capture or countdown |

### Windows

| Default shortcut | Action |
| --- | --- |
| `Ctrl`+`Shift`+`Space` | Open New Capture |
| `Win`+`Shift`+`S` | Capture a region |
| `Alt`+`PrtScn` | Capture a window |
| `PrtScn` | Choose a display for a full-screen screenshot |
| `Win`+`Alt`+`R` | Record a region |
| `Ctrl`+`Shift`+`Alt`+`W` | Record a window |
| `Ctrl`+`Shift`+`Alt`+`3` | Choose a display to record full screen |
| `Esc` | Cancel an active capture or countdown |

### Linux (GNOME / Ubuntu)

| Default shortcut | Action |
| --- | --- |
| `PrtScn` | Open New Capture |
| `Super`+`Shift`+`S` | Capture a region |
| `Alt`+`PrtScn` | Capture a window |
| `Shift`+`PrtScn` | Choose a display for a full-screen screenshot |
| `Ctrl`+`Shift`+`Alt`+`R` | Record a region |
| `Ctrl`+`Shift`+`Alt`+`W` | Record a window |
| `Ctrl`+`Shift`+`Alt`+`3` | Choose a display to record full screen |
| `Esc` | Cancel an active capture or countdown |

**System shortcuts & editor keys:** Captures clears overlapping system screenshot shortcuts on macOS, GNOME, KDE, and Windows when configured to use them. While an overlay is open, capture shortcuts switch modes in place, or press the same shortcut again to capture the overlay itself. In the screenshot editor: `Cmd`/`Ctrl`+`S` saves, `Cmd`/`Ctrl`+`Shift`+`C` copies, `Cmd`/`Ctrl`+`D` duplicates layers, `Cmd`/`Ctrl`+`V` pastes images, and `Enter` applies a crop. In the recording editor: `Space` plays/pauses, `,`/`.` or `Left`/`Right` steps frames (`Shift` for 1 second), `+`/`-`/`0` (or `Cmd`/`Ctrl`+`+`/`-`/`0`, pinch, or `Ctrl`/Option+scroll) zooms the timeline, `Cmd`/`Ctrl`+scroll or pinch over the preview zooms it, `[`/`]` adjusts preview playback speed, `I`/`O` sets trim in/out, `Home`/`End` jumps to trim bounds, and `Cmd`/`Ctrl`+`S` saves.

## Development

See [DEVELOPMENT.md](DEVELOPMENT.md) for local setup, validation, and packaging, [docs/releases.md](docs/releases.md) for release and updater operations, and [docs/native-rewrite.md](docs/native-rewrite.md) for native host architecture and parity tracking.

## License and trademarks

The source code is licensed under the [Apache License 2.0](LICENSE).

The Captures name and logo are governed by the [Captures Trademark Policy](TRADEMARKS.md) and are not licensed under the Apache License 2.0.
