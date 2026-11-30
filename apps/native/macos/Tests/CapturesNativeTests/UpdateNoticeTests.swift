import AppKit
import QuartzCore
import XCTest
@testable import CapturesNative

final class UpdateNoticeTests: XCTestCase {
    func testSuspendedSignedNoticeCannotReopenOnResultOrAppearanceChange() throws {
        _ = NSApplication.shared
        guard NSScreen.main != nil else { throw XCTSkip("A window server is required") }
        let bridge = UpdateNoticeBridge()
        let status = try XCTUnwrap(bridge.request(["operation": "fixture", "name": "checking"])["status"])
        let presentation = try bridge.request(["operation": "present", "status": status,
            "view": ["show_changelog": true, "action_error": NSNull(), "installing": false]])
        let controller = UpdateNoticeController(tokens: Tokens.variants["dark-mustard"]!, tray: "none")
        defer { controller.close() }
        controller.model.event = { _, _ in }
        let panelVisible = { NSApp.windows.contains { $0.title == "Captures Update" && $0.isVisible } }
        controller.setSuspended(true)
        try controller.model.receiveCheck(presentation, generation: 1)
        XCTAssertFalse(panelVisible())
        controller.restyle(Tokens.variants["light-mustard"]!)
        XCTAssertFalse(panelVisible(), "restyling cannot bypass suspension")
        controller.setSuspended(false)
        XCTAssertTrue(panelVisible(), "retained state returns after capture/permissions")
        controller.setSuspended(true)
        XCTAssertFalse(panelVisible())
        try controller.model.receiveCheck(presentation, generation: 1)
        XCTAssertFalse(panelVisible(), "a reply cannot bypass suspension")
        controller.model.perform(.dismiss)
        controller.setSuspended(false)
        XCTAssertFalse(panelVisible(), "restoring must respect dismissal")
    }

    func testLiveRestartCountsDownAndHoldsTheQuitUntilItsFadeEnds() throws {
        _ = NSApplication.shared
        guard NSScreen.main != nil else { throw XCTSkip("A window server is required") }
        let bridge = UpdateNoticeBridge()
        // A live restart always reports three seconds; the host counts.
        let status = try XCTUnwrap(bridge.request(["operation": "fixture", "name": "restarting"])["status"])
        let presentation = try bridge.request(["operation": "present", "status": status,
            "view": ["show_changelog": true, "action_error": NSNull(), "installing": true]])
        let controller = UpdateNoticeController(tokens: Tokens.variants["dark-mustard"]!, tray: "none")
        defer { controller.close() }
        controller.model.event = { _, _ in }
        func texts(_ view: NSView?) -> [String] {
            guard let view else { return [] }
            return ((view as? NSTextField).map { [$0.stringValue] } ?? []) + view.subviews.flatMap(texts)
        }
        // Quitting to install (`.terminateLater`) runs the main loop in the
        // modal panel mode until AppKit gets its reply; count there.
        func spin(_ seconds: TimeInterval) {
            let end = Date(timeIntervalSinceNow: seconds)
            while Date() < end {
                if !RunLoop.main.run(mode: .modalPanel, before: end) { Thread.sleep(forTimeInterval: 0.01) }
            }
        }
        try controller.model.receiveCheck(presentation, generation: 1)
        XCTAssertTrue(texts(controller.contentView).contains("Restarting in 3…"))
        let hold = try XCTUnwrap(controller.restartExitEnd?.timeIntervalSinceNow, "the quit hold")
        XCTAssertGreaterThan(hold, 2.5, "the hold covers the countdown (and its dust)")
        spin(1.2)
        XCTAssertTrue(texts(controller.contentView).contains("Restarting in 2…"))
        // A refresh with the same three-second status keeps counting.
        try controller.model.receiveCheck(presentation, generation: 1)
        XCTAssertTrue(texts(controller.contentView).contains("Restarting in 2…"))
        spin(1.0)
        XCTAssertTrue(texts(controller.contentView).contains("Restarting in 1…"))
    }

    func testLiveRestartCrumblesIntoDustAroundTheCardBeforeTheQuit() throws {
        _ = NSApplication.shared
        guard NSScreen.main != nil else { throw XCTSkip("A window server is required") }
        guard (try? DustTextures()) != nil else { throw XCTSkip("A Metal device is required for dust") }
        let preference = NativeMotion.motionPreference
        NativeMotion.motionPreference = { false }
        defer { NativeMotion.motionPreference = preference }
        let bridge = UpdateNoticeBridge()
        let status = try XCTUnwrap(bridge.request(["operation": "fixture", "name": "restarting"])["status"])
        let presentation = try bridge.request(["operation": "present", "status": status,
            "view": ["show_changelog": true, "action_error": NSNull(), "installing": true]])
        let controller = UpdateNoticeController(tokens: Tokens.variants["light-mustard"]!, tray: "top")
        defer { controller.close() }
        controller.model.event = { _, _ in }
        func spin(_ seconds: TimeInterval) {
            let end = Date(timeIntervalSinceNow: seconds)
            while Date() < end {
                if !RunLoop.main.run(mode: .modalPanel, before: end) { Thread.sleep(forTimeInterval: 0.01) }
            }
        }
        try controller.model.receiveCheck(presentation, generation: 1)
        let view = try XCTUnwrap(controller.contentView as? UpdateNoticeView)
        let window = try XCTUnwrap(view.window)
        let counting = try XCTUnwrap(view.card)
        let before = window.convertToScreen(counting.convert(counting.bounds, to: nil))
        let hold = try XCTUnwrap(controller.restartExitEnd?.timeIntervalSinceNow)
        XCTAssertEqual(hold, 5.55, accuracy: 0.1, "the quit waits for the countdown and the dust")
        XCTAssertNil(controller.dustOverlay)
        // Termination holds the modal panel mode; the dust starts there.
        spin(3.3)
        let overlay = try XCTUnwrap(controller.dustOverlay, "the card crumbles as the countdown ends")
        // The countdown renders the card again each second: read it now.
        let card = try XCTUnwrap(view.card)
        XCTAssertGreaterThan(overlay.content.sublayers?.count ?? 0, 100)
        let after = window.convertToScreen(card.convert(card.bounds, to: nil))
        XCTAssertEqual(after.minX, before.minX, accuracy: 0.5, "the card stays put")
        XCTAssertEqual(after.maxY, before.maxY, accuracy: 0.5, "the card stays put")
        let pad = PreviewMotionTables.shared.dustPad
        // Room for the dust around the card, as far as the screen goes.
        XCTAssertEqual(window.frame.minX, before.minX - pad, accuracy: 0.5, "room for the dust")
        XCTAssertTrue(window.frame.contains(before))
        XCTAssertTrue(window.ignoresMouseEvents)
        // Hold two frames mid-dissolve and keep them for review.
        for (name, offset) in [("update-restart-dust-350ms", 0.35), ("update-restart-dust-900ms", 0.9)] {
            UpdateNoticeController.hold(overlay: overlay, card: card, at: offset)
            CATransaction.flush()
            let image = try XCTUnwrap(render(view))
            if let directory = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] {
                try XCTUnwrap(image.representation(using: .png, properties: [:]))
                    .write(to: URL(fileURLWithPath: directory).appendingPathComponent("\(name).png"))
            }
        }
    }

    private func render(_ view: NSView) throws -> NSBitmapImageRep? {
        guard let layer = view.layer?.presentation() else { return nil }
        let scale = view.window?.backingScaleFactor ?? 2
        let width = Int(ceil(view.bounds.width * scale)), height = Int(ceil(view.bounds.height * scale))
        let context = try XCTUnwrap(CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
            bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue))
        context.translateBy(x: 0, y: CGFloat(height))
        context.scaleBy(x: scale, y: -scale)
        layer.render(in: context)
        return NSBitmapImageRep(cgImage: try XCTUnwrap(context.makeImage()))
    }

    func testSignedCheckNoticeDismissalSurvivesResultsAndNeverEntersStubInstall() throws {
        let bridge = UpdateNoticeBridge()
        let status = try XCTUnwrap(bridge.request(["operation": "fixture", "name": "checking"])["status"])
        var presentation = try bridge.request(["operation": "present", "status": status,
            "view": ["show_changelog": true, "action_error": NSNull(), "installing": false]])
        presentation["title"] = "Checking native updates"
        let model = UpdateNoticeModel()
        model.event = { _, _ in }
        var checks = 0
        model.checkAgain = { checks += 1 }
        try model.receiveCheck(presentation, generation: 1)
        XCTAssertTrue(model.visible)
        model.perform(.dismiss)
        XCTAssertFalse(model.visible)
        presentation["title"] = "Native development up to date"
        try model.receiveCheck(presentation, generation: 1)
        XCTAssertFalse(model.visible, "the response must not undo dismissal")
        XCTAssertEqual(try model.presentation().title, "Native development up to date")
        try model.receiveCheck(presentation, generation: 2)
        XCTAssertTrue(model.visible, "a new explicit check reveals again")
        model.perform(.install); model.tick()
        XCTAssertFalse(model.simulating)
        XCTAssertNil(model.tickInterval)
        XCTAssertNil(model.status)
        model.perform(.check)
        XCTAssertEqual(checks, 1)
        var acquisitions: [UpdateNoticeAction] = []
        model.acquire = { acquisitions.append($0) }
        model.perform(.downloadVerify); model.perform(.cancelDownload)
        XCTAssertEqual(acquisitions, [.downloadVerify, .cancelDownload])
        var opened: [String] = []
        model.openPullRequest = { opened.append($0); return true }
        model.perform(.openPullRequest("https://github.com/joswayski/captures/pull/321"))
        XCTAssertEqual(opened, ["https://github.com/joswayski/captures/pull/321"])
        let fixture = UpdateNoticeModel()
        fixture.event = { _, _ in }
        fixture.openPullRequest = { opened.append($0); return true }
        fixture.acquire = { acquisitions.append($0) }
        try fixture.load(fixture: "available")
        fixture.perform(.openPullRequest("https://github.com/joswayski/captures/pull/999"))
        fixture.perform(.downloadVerify); fixture.perform(.cancelDownload)
        XCTAssertEqual(acquisitions.count, 2, "fixture actions cannot start acquisition")
        XCTAssertEqual(opened.count, 1, "fixtures must not open a browser")
    }

    func testHeaderIconsUseShippingPathsAndSpinnerGeometry() throws {
        let tokens = Tokens.variants["dark-mustard"]!
        let frame = NSRect(x: 0, y: 0, width: 36, height: 36)
        for (icon, name) in [("app", "capture"), ("check", "check"), ("warning", "warning")] {
            let view = UpdateNoticeIconView(frame: frame, icon: icon, tone: "accent", tokens: tokens)
            XCTAssertEqual(view.iconName, name)
            XCTAssertFalse(ShippingIcons.polylines(name).isEmpty)
            XCTAssertTrue(view.subviews.isEmpty, "no platform-symbol image view")
        }
        let view = UpdateNoticeIconView(frame: frame, icon: "spinner", tone: "neutral", tokens: tokens)
        let ring = try XCTUnwrap(view.layer?.sublayers?.first as? CAShapeLayer)
        XCTAssertEqual(ring.frame, NSRect(x: 11, y: 11, width: 14, height: 14))
        XCTAssertEqual(ring.lineWidth, 2)
        XCTAssertEqual(ring.strokeEnd, 0.75)
        if NativeMotion.reduceMotion {
            XCTAssertNil(ring.animation(forKey: "update-spin"), "Reduce Motion keeps the spinner still")
        } else {
            XCTAssertEqual(try XCTUnwrap(ring.animation(forKey: "update-spin")).duration, 0.72)
        }
    }

    func testSharedPresentationCopyForEveryFixture() throws {
        let model = UpdateNoticeModel()
        model.event = { _, _ in }
        for name in UpdateNoticeModel.fixtures {
            try model.load(fixture: name)
            XCTAssertFalse(try model.presentation().title.isEmpty, name)
        }
        XCTAssertThrowsError(try model.load(fixture: "unknown"))

        try model.load(fixture: "available")
        var p = try model.presentation()
        XCTAssertEqual(p.title, "Captures update available")
        XCTAssertEqual(p.icon, "none")
        XCTAssertEqual(p.description, "Version 2026.08.27.5 · 12.6 MB")
        XCTAssertEqual(p.notes?.stacked, true)
        XCTAssertEqual(p.notes?.groups.map(\.displayVersion), ["2026.08.27.5", "2026.08.27.3"])
        XCTAssertNil(p.notes?.groups.first?.tag, "the newest release reads untagged")
        XCTAssertEqual(p.notes?.groups.last?.tag, UpdateNoticeVersionLink(text: "2026.08.27.3",
            url: "https://github.com/joswayski/captures/releases/tag/v2026.08.27.3"))
        XCTAssertEqual(p.notes?.groups.first?.items.first?.pullNumber, 265)
        XCTAssertEqual(p.notes?.groups.first?.items.first?.pullURL, "https://github.com/joswayski/captures/pull/265")
        XCTAssertEqual(p.dismiss?.label, "Not now")
        XCTAssertEqual(p.primary?.label, "Update")
        XCTAssertEqual(p.footerNote,
            "Captures restarts to finish. Open captures reopen, unsaved screenshot edits included.")
        XCTAssertEqual(p.versionLink, UpdateNoticeVersionLink(text: "Version 2026.08.27.5",
            url: "https://github.com/joswayski/captures/releases/tag/v2026.08.27.5"))
        XCTAssertNil(p.notes?.groups.first?.items.first?.title)

        try model.load(fixture: "highlights")
        p = try model.presentation()
        XCTAssertEqual(p.description, "Version 2026.11.22.3 · 12.6 MB")
        XCTAssertEqual(p.versionLink?.url, "https://github.com/joswayski/captures/releases/tag/v2026.11.22.3")
        let highlight = try XCTUnwrap(p.notes?.groups.first?.items.first)
        XCTAssertEqual(highlight.title, "Shortcuts survive a taken chord")
        XCTAssertEqual(highlight.text,
            "When another app already owns one of your shortcuts, the rest keep working instead of all going quiet.")
        var raw: [String: Any] = ["visual_state": "available", "icon": "app", "icon_tone": "accent",
            "title": "Update available", "description": "Version 2026.11.22.3", "card_width": 400.0,
            "card_height": 168.0, "version_link": ["text": "Version 2026.11.22.3", "url": "https://example.com/v"]]
        XCTAssertEqual(try UpdateNoticePresentation(raw).versionLink?.url, "https://example.com/v")
        raw["version_link"] = ["text": "not in the description", "url": "https://example.com"]
        XCTAssertNil(try UpdateNoticePresentation(raw).versionLink, "the link text must appear in the description")
        raw["version_link"] = NSNull()
        XCTAssertNil(try UpdateNoticePresentation(raw).versionLink)

        model.showChangelog = false
        p = try model.presentation()
        XCTAssertNil(p.notes, "Preferences can still turn release notes off")
        XCTAssertEqual(p.cardHeight, 192)

        try model.load(fixture: "closing")
        XCTAssertEqual(try model.presentation().footerNote,
            "Captures restarts to finish. Open captures reopen, unsaved screenshot edits included.",
            "open captures change nothing: the same note shows")

        try model.load(fixture: "restarting")
        p = try model.presentation()
        XCTAssertEqual(p.title, "Captures updated")
        XCTAssertEqual(p.restartMessage, "Restarting in 3…")
        XCTAssertTrue(p.dismissBlocked)
        XCTAssertFalse(p.hasFooter)

        try model.load(fixture: "error")
        p = try model.presentation()
        XCTAssertEqual(p.title, "Update failed")
        XCTAssertEqual(p.primary?.label, "Try again")
        XCTAssertEqual(p.primary?.action, .install)
        XCTAssertEqual(p.error?.fallbackLink, "download from captur.es")
    }

    func testStubSourceSimulatesInstallWithoutSideEffectsAndBlocksEscape() throws {
        let model = UpdateNoticeModel()
        var events: [String] = []
        model.event = { name, _ in events.append(name) }
        try model.load(fixture: "available")
        model.perform(.openPullRequest("https://github.com/joswayski/captures/pull/265"))
        XCTAssertTrue(events.contains("update-notice-open-url"))

        let offered = try model.presentation()
        XCTAssertNotNil(offered.notes)
        model.perform(.install)
        XCTAssertEqual(model.status?["state"] as? String, "downloading")
        XCTAssertEqual(model.tickInterval, 0.4)
        let downloading = try model.presentation()
        XCTAssertEqual(downloading.download?.percent, 0)
        XCTAssertEqual(downloading.notes?.groups.count, offered.notes?.groups.count,
                       "the offered list stays on while it downloads")
        model.perform(.dismiss)
        XCTAssertTrue(model.visible, "Escape must not dismiss while downloading")
        XCTAssertTrue(events.contains("update-notice-dismiss-blocked"))

        var ticks = 0
        while model.status?["state"] as? String == "downloading", ticks < 20 { model.tick(); ticks += 1 }
        XCTAssertEqual(model.status?["state"] as? String, "restarting")
        XCTAssertNotNil(try model.presentation().notes, "and while it restarts")
        model.tick(); model.tick(); model.tick()
        XCTAssertNil(model.status)
        XCTAssertFalse(model.visible)
        XCTAssertTrue(events.contains("update-notice-restart-simulated"))

        try model.load(fixture: "up-to-date")
        model.perform(.dismiss)
        XCTAssertFalse(model.visible)
    }

    func testTrayPlacementAndCoordinateConversion() throws {
        let model = UpdateNoticeModel()
        let monitor = CGRect(x: 0, y: 0, width: 1440, height: 900)
        let placed = try model.placement(monitor: monitor, workArea: monitor,
            tray: CGRect(x: 1200, y: 0, width: 24, height: 24), cardWidth: 400, cardHeight: 168)
        XCTAssertEqual(placed.caret, "top")
        XCTAssertEqual(placed.frame.minY, 22)
        XCTAssertEqual(placed.frame.minX + placed.caretX, 1212)
        XCTAssertEqual(placed.card.minX, 28)
        let fallback = try model.placement(monitor: monitor, workArea: monitor, tray: nil,
            cardWidth: 400, cardHeight: 168)
        XCTAssertEqual(fallback.caret, "none")
        let cocoa = UpdateNoticePlacement.cocoaFrame(CGRect(x: 10, y: 20, width: 100, height: 50), primaryHeight: 900)
        XCTAssertEqual(cocoa, NSRect(x: 10, y: 830, width: 100, height: 50))
        XCTAssertEqual(UpdateNoticePlacement.topLeft(cocoa, primaryHeight: 900), CGRect(x: 10, y: 20, width: 100, height: 50))
    }

    func testViewRendersEveryFixtureWithCaret() throws {
        let model = UpdateNoticeModel()
        let tokens = Tokens.variants["dark-mustard"]!
        let monitor = CGRect(x: 0, y: 0, width: 1440, height: 900)
        for name in UpdateNoticeModel.fixtures {
            try model.load(fixture: name)
            let p = try model.presentation()
            let placement = try model.placement(monitor: monitor, workArea: monitor,
                tray: CGRect(x: 1200, y: 0, width: 24, height: 24), cardWidth: p.cardWidth, cardHeight: p.cardHeight)
            let view = UpdateNoticeView(frame: NSRect(origin: .zero, size: placement.frame.size), tokens: tokens)
            var actions: [UpdateNoticeAction] = []
            view.onAction = { actions.append($0) }
            view.render(p, placement: placement)
            XCTAssertEqual(view.layer?.sublayers?.filter { $0.name == "update-caret" }.count, 1, name)
            if let note = p.footerNote {
                let card = try XCTUnwrap(view.subviews.first)
                XCTAssertNotNil(card.subviews.first { $0.accessibilityLabel() == note }, name)
                let glyph = try XCTUnwrap(card.subviews.compactMap { $0 as? NSImageView }.first)
                let image = try XCTUnwrap(glyph.image)
                XCTAssertTrue(image.representations.contains { $0 is NSCustomImageRep },
                              "the restart note uses shipping paths, not SF Symbols")
                XCTAssertEqual(image.size, NSSize(width: 12, height: 12))
                XCTAssertFalse(glyph.isAccessibilityElement(), "the note's text names it")
            }
            let links = view.subviews.flatMap(\.subviews).compactMap { $0 as? UpdateNoticeLinkHotspot }
            XCTAssertEqual(links.count, p.versionLink == nil ? 0 : 1, name)
            if let link = links.first, let version = p.versionLink {
                XCTAssertEqual(link.accessibilityRole(), .link)
                XCTAssertEqual(link.accessibilityLabel(), version.text)
                XCTAssertTrue(link.accessibilityPerformPress())
                XCTAssertEqual(actions.last, .openRelease(version.url), name)
            }
            let buttons = view.subviews.flatMap(\.subviews).compactMap { $0 as? CaptureButton }
            XCTAssertEqual(buttons.map(\.title), [p.dismiss?.label, p.primary?.label].compactMap { $0 }, name)
            buttons.last?.performClick(nil)
            if let primary = p.primary { XCTAssertEqual(actions.last, primary.action, name) }
        }
    }

    func testLongNotesFadeOnlyAtAnEdgeWithMoreToRead() throws {
        _ = NSApplication.shared
        let model = UpdateNoticeModel()
        let monitor = CGRect(x: 0, y: 0, width: 1440, height: 900)
        for appearance in ["dark", "light"] {
            let tokens = try XCTUnwrap(Tokens.variants["\(appearance)-mustard"])
            for name in ["long", "highlights"] {
                try model.load(fixture: name)
                let p = try model.presentation()
                let placement = try model.placement(monitor: monitor, workArea: monitor,
                    tray: CGRect(x: 1200, y: 0, width: 24, height: 24), cardWidth: p.cardWidth, cardHeight: p.cardHeight)
                let view = UpdateNoticeView(frame: NSRect(origin: .zero, size: placement.frame.size), tokens: tokens)
                view.render(p, placement: placement)
                view.layoutSubtreeIfNeeded()
                let scroll = try XCTUnwrap(descendants(view).compactMap { $0 as? UpdateNoticeNotesScroll }.first, name)
                scroll.tile()
                let (offset, maximum) = scroll.scrollOffsets
                XCTAssertEqual(offset, 0, name)
                XCTAssertTrue(scroll.topFade.isHidden, "\(name): nothing above the first note")
                if name == "highlights" {
                    XCTAssertEqual(maximum, 0, "highlights fit")
                    XCTAssertTrue(scroll.bottomFade.isHidden, "a list that fits never fades")
                    try write(view, "update-\(name)-\(appearance)")
                    continue
                }
                XCTAssertGreaterThan(maximum, 0, "six skipped releases overflow the card")
                XCTAssertFalse(scroll.bottomFade.isHidden)
                XCTAssertEqual(scroll.bottomFade.frame.height, min(16, scroll.contentView.frame.height / 4), accuracy: 0.5)
                XCTAssertEqual(scroll.bottomFade.color, tokens.color("surface-raised"), "an update's list fades into its card")
                XCTAssertNil(scroll.bottomFade.hitTest(NSPoint(x: 4, y: 4)), "links under the fade stay clickable")
                if let scroller = scroll.verticalScroller {
                    let order = scroll.subviews
                    XCTAssertLessThan(try XCTUnwrap(order.firstIndex(of: scroll.bottomFade)),
                                      try XCTUnwrap(order.firstIndex(of: scroller)), "the thumb stays above the fade")
                }
                try write(view, "update-\(name)-\(appearance)")
                // Scrolled into the middle, both edges have more to read.
                scroll.contentView.scroll(to: NSPoint(x: 0, y: maximum / 2))
                scroll.reflectScrolledClipView(scroll.contentView)
                XCTAssertFalse(scroll.topFade.isHidden); XCTAssertFalse(scroll.bottomFade.isHidden)
                try write(view, "update-\(name)-middle-\(appearance)")
                // At the end, only the top fades.
                scroll.contentView.scroll(to: NSPoint(x: 0, y: maximum))
                scroll.reflectScrolledClipView(scroll.contentView)
                XCTAssertEqual(scroll.scrollOffsets.offset, maximum, accuracy: 0.5)
                XCTAssertFalse(scroll.topFade.isHidden); XCTAssertTrue(scroll.bottomFade.isHidden)
                try write(view, "update-\(name)-end-\(appearance)")
            }
        }
    }

    private func descendants(_ view: NSView) -> [NSView] {
        view.subviews + view.subviews.flatMap(descendants)
    }

    private func write(_ view: NSView, _ name: String) throws {
        guard let directory = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] else { return }
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(name).png")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: url)
    }

    func testOptionsAcceptUpdateFixtureOnlyForTheUpdateScene() throws {
        let options = try Options(["--scene", "update", "--update-state", "error", "--update-tray", "none"])
        XCTAssertEqual(options.scene, "update")
        XCTAssertEqual(options.updateState, "error")
        XCTAssertEqual(options.updateTray, "none")
        XCTAssertThrowsError(try Options(["--update-state", "error"]))
        XCTAssertThrowsError(try Options(["--scene", "update", "--update-state", "unknown"]))
        XCTAssertThrowsError(try Options(["--scene", "update", "--exercise"]))
        XCTAssertThrowsError(try Options(["--live", "--scene", "update"]))
        XCTAssertEqual(Workbench.sceneTitle("update"), "Update notice")
    }
}
