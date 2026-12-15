import AppKit
import CoreGraphics

/// Where Preferences or an editor sat among the desktop's windows when an
/// update began (`captures_app::updater::WindowStacking`): its window number
/// and the visible window directly above it, if any. The restart reopens it
/// there instead of in front of what the user moved on to, as on Windows.
struct WindowStacking: Equatable {
    let window: Int
    let below: Int?

    init(window: Int, below: Int?) { self.window = window; self.below = below }

    init?(_ value: Any?) {
        guard let object = value as? [String: Any],
              let window = (object["window"] as? NSNumber)?.intValue else { return nil }
        self.window = window; below = (object["below"] as? NSNumber)?.intValue
    }

    var json: [String: Any] { below.map { ["window": window, "below": $0] } ?? ["window": window] }

    /// The restart intent's keys for one window's stacking.
    static let preferencesKey = "preferences_stacking"
    static let captureKey = "capture_stacking"

    /// Each of `ours`' place among the on-screen, normal-level windows
    /// (`windows`, front to back as the window server lists them). Captures'
    /// other windows (History, previews, notices), which an update does not
    /// reopen, are skipped so nothing anchors to a window that will not return.
    static func record(_ ours: Set<Int>, windows: [[String: Any]] = onScreenWindows(),
                       pid: Int = Int(ProcessInfo.processInfo.processIdentifier)) -> [Int: WindowStacking] {
        var found: [Int: WindowStacking] = [:]
        var above: Int?
        for info in windows {
            guard let number = (info[kCGWindowNumber as String] as? NSNumber)?.intValue,
                  (info[kCGWindowLayer as String] as? NSNumber)?.intValue == 0,
                  (info[kCGWindowAlpha as String] as? NSNumber)?.doubleValue ?? 1 > 0 else { continue }
            if ours.contains(number) {
                found[number] = WindowStacking(window: number, below: above)
            } else if (info[kCGWindowOwnerPID as String] as? NSNumber)?.intValue == pid {
                continue
            }
            above = number
        }
        return found
    }

    static func onScreenWindows() -> [[String: Any]] {
        CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID)
            as? [[String: Any]] ?? []
    }

    /// Whether another app's window `number` is still on screen.
    static func isOnScreen(_ number: Int) -> Bool {
        guard number > 0, let info = (CGWindowListCopyWindowInfo(.optionIncludingWindow, CGWindowID(number))
            as? [[String: Any]])?.first else { return false }
        return info[kCGWindowIsOnscreen as String] as? Bool == true
    }
}

/// An update restart reopening Preferences and editors where they sat: one
/// that was in front (or has no record) opens in front and activates
/// Captures, as any open does; one that sat behind another window goes back
/// behind it without taking focus, and behind everything when that window
/// closed meanwhile. Windows reopen one at a time, so each reopen restacks
/// every reopened window topmost first: one that sat behind another of ours
/// finds it once both are back.
final class UpdateReopen {
    private final class WeakWindow {
        weak var value: NSWindow?
        init(_ value: NSWindow) { self.value = value }
    }

    /// The key for Preferences; editors use their artifact ID.
    static let preferences = "preferences"
    /// The restart intent's key for each window's frame (`window_frames`).
    static let framesKey = "window_frames"
    private let stacking: [String: WindowStacking]
    private let frames: [String: NSRect]
    private var reopened: [String: WeakWindow] = [:]
    var anchorOnScreen: (Int) -> Bool = WindowStacking.isOnScreen
    var activate: () -> Void = { NSApp.activate(ignoringOtherApps: true) }

    init(restart: [String: Any]) {
        var stacking: [String: WindowStacking] = [:]
        stacking[Self.preferences] = WindowStacking(restart[WindowStacking.preferencesKey])
        for (id, value) in restart[WindowStacking.captureKey] as? [String: Any] ?? [:] {
            stacking[id] = WindowStacking(value)
        }
        self.stacking = stacking
        var frames: [String: NSRect] = [:]
        for (key, value) in restart[Self.framesKey] as? [String: Any] ?? [:] {
            guard let frame = value as? [String: Any],
                  let x = (frame["x"] as? NSNumber)?.intValue, let y = (frame["y"] as? NSNumber)?.intValue,
                  let width = (frame["width"] as? NSNumber)?.intValue,
                  let height = (frame["height"] as? NSNumber)?.intValue,
                  width > 0, height > 0 else { continue }
            frames[key] = NSRect(x: x, y: y, width: width, height: height)
        }
        self.frames = frames
    }

    /// `window`'s frame for the restart intent, unless it is minimized,
    /// zoomed or full screen (which reopen at their usual place).
    static func frame(_ window: NSWindow) -> [String: Int]? {
        guard !window.isMiniaturized, !window.isZoomed, !window.styleMask.contains(.fullScreen) else { return nil }
        let frame = window.frame.integral
        return ["x": Int(frame.minX), "y": Int(frame.minY), "width": Int(frame.width), "height": Int(frame.height)]
    }

    /// Whether `key`'s window reopens in front.
    func opensInFront(_ key: String) -> Bool { stacking[key]?.below == nil }

    private var activation: NSObjectProtocol?
    deinit { activation.map(NotificationCenter.default.removeObserver) }

    /// Show `window`, reopened for `key`.
    func show(_ window: NSWindow, for key: String) {
        reopened[key] = WeakWindow(window)
        // Where it sat, at the same size, while a display still shows it.
        if let frame = frames[key], NSScreen.screens.contains(where: { $0.visibleFrame.intersects(frame) }) {
            window.setFrame(frame, display: false)
        }
        if opensInFront(key) {
            window.makeKeyAndOrderFront(nil)
            // Activation can raise every Captures window once it lands:
            // put the ones that sat behind back again once, then stop observing
            // so future app activations behave normally.
            if activation == nil {
                activation = NotificationCenter.default.addObserver(
                    forName: NSApplication.didBecomeActiveNotification, object: nil, queue: .main) { [weak self] _ in
                    guard let self else { return }
                    if let observer = self.activation {
                        NotificationCenter.default.removeObserver(observer)
                        self.activation = nil
                    }
                    self.restack()
                }
            }
            activate()
        }
        restack()
    }

    func restack() {
        let live: [(String, NSWindow)] = reopened.compactMap { key, box in
            box.value.map { (key, $0) }
        }
        let ours = Dictionary(stacking.values.map { ($0.window, $0) }, uniquingKeysWith: { first, _ in first })
        let current = Dictionary(live.compactMap { key, window in
            stacking[key].map { ($0.window, window) }
        }, uniquingKeysWith: { first, _ in first })
        // How many of our windows sit above this one.
        func depth(_ entry: WindowStacking, _ seen: Int = 0) -> Int {
            guard seen < ours.count, let below = entry.below, let anchor = ours[below] else { return 0 }
            return depth(anchor, seen + 1) + 1
        }
        let behind = live.compactMap { key, window in
            stacking[key].flatMap { $0.below == nil ? nil : ($0, window) }
        }.sorted { depth($0.0) < depth($1.0) }
        for (entry, window) in behind {
            guard let below = entry.below else { continue }
            if let anchor = current[below], anchor.isVisible {
                window.order(.below, relativeTo: anchor.windowNumber)
            } else if ours[below] == nil, anchorOnScreen(below) {
                window.order(.below, relativeTo: below)
            } else {
                // Its window is not back yet, or closed: out of the way.
                window.orderBack(nil)
            }
        }
    }
}
