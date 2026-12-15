import AppKit
import XCTest
@testable import CapturesNative

final class WindowStackingTests: XCTestCase {
    private func info(_ number: Int, pid: Int, layer: Int = 0, alpha: Double = 1) -> [String: Any] {
        [kCGWindowNumber as String: number, kCGWindowOwnerPID as String: pid,
         kCGWindowLayer as String: layer, kCGWindowAlpha as String: alpha]
    }

    func testRecordAnchorsToTheNormalWindowDirectlyAboveSkippingOurOthers() {
        let me = 42
        // Front to back: a menu bar item, the user's browser, our History (not
        // reopened), our editor, a transparent overlay, our Preferences, the
        // user's terminal, and an editor at the very front of a second group.
        let windows = [
            info(1, pid: 7, layer: 25), info(10, pid: 7), info(20, pid: me), info(30, pid: me),
            info(11, pid: 8, alpha: 0), info(40, pid: me), info(12, pid: 9),
        ]
        let found = WindowStacking.record([30, 40], windows: windows, pid: me)
        XCTAssertEqual(found[30], WindowStacking(window: 30, below: 10), "History is skipped as an anchor")
        XCTAssertEqual(found[40], WindowStacking(window: 40, below: 30), "another reopened window anchors it")
        let front = WindowStacking.record([30], windows: [info(30, pid: me), info(10, pid: 7)], pid: me)
        XCTAssertEqual(front[30], WindowStacking(window: 30, below: nil), "the front window has nothing above")
        XCTAssertNil(WindowStacking.record([99], windows: windows, pid: me)[99], "minimized windows are not listed")
    }

    func testIntentRoundTripsTheSharedSchema() throws {
        let stacking = WindowStacking(window: 7, below: 3)
        XCTAssertEqual(WindowStacking(stacking.json), stacking)
        XCTAssertEqual(WindowStacking(window: 7, below: nil).json.count, 1, "a front window omits below, like serde")
        let reopen = UpdateReopen(restart: [
            "restore_preferences": true,
            WindowStacking.preferencesKey: ["window": 5],
            WindowStacking.captureKey: ["editor": ["window": 6, "below": 900]],
        ])
        XCTAssertTrue(reopen.opensInFront(UpdateReopen.preferences))
        XCTAssertFalse(reopen.opensInFront("editor"))
        XCTAssertTrue(reopen.opensInFront("unrecorded"), "an older intent reopens in front")
    }

    func testReopenedWindowsComeBackWhereTheySatAtTheSameSize() throws {
        _ = NSApplication.shared
        guard let screen = NSScreen.main?.visibleFrame else { throw XCTSkip("A window server is required") }
        let editor = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 200, height: 160),
                              styleMask: [.titled, .resizable], backing: .buffered, defer: false)
        editor.isReleasedWhenClosed = false
        defer { editor.close() }
        editor.setFrame(NSRect(x: screen.minX + 37, y: screen.minY + 41, width: 433, height: 311), display: false)
        let recorded = try XCTUnwrap(UpdateReopen.frame(editor))
        XCTAssertEqual(recorded, ["x": Int(screen.minX) + 37, "y": Int(screen.minY) + 41, "width": 433, "height": 311])
        editor.setFrame(NSRect(x: screen.minX, y: screen.minY, width: 200, height: 160), display: false)
        // A frame no display shows is ignored rather than losing the window.
        let reopen = UpdateReopen(restart: [UpdateReopen.framesKey: [
            "editor": recorded, "offscreen": ["x": -90000, "y": -90000, "width": 300, "height": 200],
        ]])
        reopen.activate = {}
        reopen.show(editor, for: "editor")
        XCTAssertEqual(editor.frame, NSRect(x: screen.minX + 37, y: screen.minY + 41, width: 433, height: 311))
        reopen.show(editor, for: "offscreen")
        XCTAssertEqual(editor.frame.size, NSSize(width: 433, height: 311))
    }

    func testReopenedWindowsOnlyActivateWhenTheyWereInFront() throws {
        _ = NSApplication.shared
        guard NSScreen.main != nil else { throw XCTSkip("A window server is required") }
        func window() -> NSWindow {
            let made = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 200, height: 160),
                                styleMask: [.titled], backing: .buffered, defer: false)
            made.isReleasedWhenClosed = false
            return made
        }
        let preferences = window(), editor = window(), behindPreferences = window()
        defer { [preferences, editor, behindPreferences].forEach { $0.close() } }
        // Preferences sat behind another app's window that has since closed;
        // one editor was in front; another sat behind Preferences.
        let reopen = UpdateReopen(restart: [
            WindowStacking.preferencesKey: ["window": 50, "below": 900],
            WindowStacking.captureKey: ["front": ["window": 51], "back": ["window": 52, "below": 50]],
        ])
        var activations = 0
        reopen.activate = { activations += 1 }
        reopen.anchorOnScreen = { _ in false }
        reopen.show(behindPreferences, for: "back")
        XCTAssertEqual(activations, 0, "a window that sat behind never takes focus")
        XCTAssertTrue(behindPreferences.isVisible)
        reopen.show(preferences, for: UpdateReopen.preferences)
        XCTAssertEqual(activations, 0)
        XCTAssertTrue(preferences.isVisible)
        reopen.show(editor, for: "front")
        XCTAssertEqual(activations, 1, "the window that was in front comes back in front")
        let order = NSApp.orderedWindows
        let index = { (window: NSWindow) in try XCTUnwrap(order.firstIndex(of: window)) }
        XCTAssertLessThan(try index(editor), try index(preferences))
        XCTAssertLessThan(try index(preferences), try index(behindPreferences),
                          "a window behind another reopened one goes back behind it")
    }
}
