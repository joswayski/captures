import AppKit
import XCTest
@testable import CapturesNative

final class CountdownTests: XCTestCase {
    func testCountdownKeepsViewsAndMediaPaletteAcrossAppearance() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let tokens = Tokens.variants["\(appearance)-mustard"]!
            let frame = NSRect(x: 0, y: 0, width: 1000, height: 720)
            let window = NSWindow(contentRect: frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            let view = ScreenshotCountdownContent(frame: frame, tokens: tokens, remaining: 3)
            window.contentView = view
            view.layoutSubtreeIfNeeded()
            let identities = view.subviews.map(ObjectIdentifier.init)
            view.setRemaining(7)
            XCTAssertEqual(view.subviews.map(ObjectIdentifier.init), identities)
            let labels = view.subviews.compactMap { $0 as? NSTextField }
            XCTAssertEqual(labels.map(\.stringValue), ["SCREENSHOT IN", "7", "Press Esc to cancel"])
            // One spoken element, like shipping's live region.
            XCTAssertTrue(view.isAccessibilityElement())
            XCTAssertEqual(view.accessibilityLabel(), "Screenshot in 7. Press Esc to cancel")
            XCTAssertFalse(labels.contains { $0.isAccessibilityElement() })
            XCTAssertEqual(labels[1].textColor, tokens.color("glass-text"))
            // Shipping letter-spacing: wide heading, tighter numeral.
            let kern = { (field: NSTextField) in
                field.attributedStringValue.attribute(.kern, at: 0, effectiveRange: nil) as? CGFloat ?? 0 }
            XCTAssertGreaterThan(kern(labels[0]), 0)
            XCTAssertLessThan(kern(labels[1]), 0)
            for label in labels { XCTAssertTrue(view.bounds.contains(label.frame)) }
            XCTAssertLessThanOrEqual(labels[0].frame.maxY, labels[1].frame.minY)
            XCTAssertLessThanOrEqual(labels[1].frame.maxY, labels[2].frame.minY)

            if let directory = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] {
                window.display()
                let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
                view.cacheDisplay(in: view.bounds, to: bitmap)
                let url = URL(fileURLWithPath: directory).appendingPathComponent("countdown-\(appearance).png")
                try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
                try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: url)
            }
            window.close()
        }
    }

    func testRecordingCountdownUsesShippingHeadingAndCancellingCopy() throws {
        _ = NSApplication.shared
        let tokens = try XCTUnwrap(Tokens.variants["dark-mustard"])
        let view = ScreenshotCountdownContent(frame: NSRect(x: 0, y: 0, width: 1000, height: 720),
            tokens: tokens, remaining: 3, kind: .recording)
        let identities = view.subviews.map(ObjectIdentifier.init)
        var labels = view.subviews.compactMap { $0 as? NSTextField }
        XCTAssertEqual(labels.map(\.stringValue), ["RECORDING STARTS IN", "3", "Press Esc to cancel"])
        XCTAssertEqual(view.accessibilityLabel(), "Recording starts in 3. Press Esc to cancel")
        XCTAssertFalse(view.cancelling)
        view.setCancelling()
        XCTAssertTrue(view.cancelling)
        XCTAssertEqual(view.subviews.map(ObjectIdentifier.init), identities)
        labels = view.subviews.compactMap { $0 as? NSTextField }
        XCTAssertEqual(labels.map(\.stringValue), ["RECORDING STARTS IN", "3", "Cancelling…"])
        XCTAssertEqual(view.accessibilityLabel(), "Recording starts in 3. Cancelling…")
    }

    /// Capture flows leave Captures inactive (nonactivating selectors), so the
    /// countdown must reach the screen without Captures being the active app.
    func testCountdownIsOnScreenWhileCapturesIsInactive() throws {
        _ = NSApplication.shared
        let screen = try XCTUnwrap(NSScreen.main, "needs a display")
        try XCTSkipIf(NSApp.isActive, "the test process must be inactive")
        let panel = ScreenshotCountdownPanel(screen: screen, tokens: try XCTUnwrap(Tokens.variants["dark-mustard"]),
                                             remaining: 3, kind: .recording)
        defer { panel.close() }
        panel.orderFrontRegardless()
        RunLoop.main.run(until: Date().addingTimeInterval(0.2))
        let windows = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] ?? []
        let info = try XCTUnwrap(windows.first { $0[kCGWindowNumber as String] as? Int == panel.windowNumber })
        XCTAssertEqual(info[kCGWindowIsOnscreen as String] as? Bool, true,
                       "an inactive app's panel hides unless it opts out")
        XCTAssertEqual(info[kCGWindowAlpha as String] as? Double, 1)
    }
}
