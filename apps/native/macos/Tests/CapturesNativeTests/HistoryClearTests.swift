import AppKit
import XCTest
@testable import CapturesNative

final class HistoryClearTests: XCTestCase {
    func testHistoryThumbnailClickWaitsForReleaseAndDragPreparationIsPressScoped() throws {
        _ = NSApplication.shared
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let thumbnail = HistoryThumbnailView(tokens: tokens)
        thumbnail.frame = NSRect(x: 0, y: 0, width: 200, height: 120)
        thumbnail.image = NSImage(size: NSSize(width: 20, height: 20))
        thumbnail.configureInteraction(artifactID: "first", openable: true, draggable: true)
        var opened = 0
        var preparations = 0
        var prepared: ((Result<String, Error>) -> Void)?
        thumbnail.onOpen = { opened += 1 }
        thumbnail.onPrepareDrag = { preparations += 1; prepared = $0 }

        thumbnail.mouseDown(with: try mouseEvent(.leftMouseDown, at: NSPoint(x: 10, y: 10)))
        XCTAssertEqual(opened, 0, "pressing a draggable thumbnail must not open the editor")
        XCTAssertEqual(preparations, 1, "full-resolution media is prepared only after a press")
        thumbnail.mouseUp(with: try mouseEvent(.leftMouseUp, at: NSPoint(x: 10, y: 10)))
        XCTAssertEqual(opened, 1, "an undragged click opens on release")

        var staleErrorCount = 0
        thumbnail.onDragError = { _ in staleErrorCount += 1 }
        prepared?(.failure(AppBridgeError.invalidResponse))
        XCTAssertEqual(staleErrorCount, 0, "preparation finishing after release is ignored")

        thumbnail.mouseDown(with: try mouseEvent(.leftMouseDown, at: NSPoint(x: 10, y: 10)))
        let removedCardCompletion = prepared
        thumbnail.configureInteraction(artifactID: "replacement", openable: true, draggable: true)
        removedCardCompletion?(.failure(AppBridgeError.invalidResponse))
        XCTAssertEqual(staleErrorCount, 0, "a recycled/removed card rejects its old callback")

        thumbnail.mouseDown(with: try mouseEvent(.leftMouseDown, at: NSPoint(x: 10, y: 10)))
        thumbnail.mouseDragged(with: try mouseEvent(.leftMouseDragged, at: NSPoint(x: 15, y: 10)))
        thumbnail.mouseUp(with: try mouseEvent(.leftMouseUp, at: NSPoint(x: 15, y: 10)))
        XCTAssertEqual(opened, 1, "a drag awaiting preparation must never become an editor click")
        prepared?(.success("/tmp/late.png"))

        thumbnail.mouseDown(with: try mouseEvent(.leftMouseDown, at: NSPoint(x: 10, y: 10)))
        thumbnail.viewDidMoveToWindow() // A virtualized card detached from its window.
        prepared?(.failure(AppBridgeError.invalidResponse))
        XCTAssertEqual(staleErrorCount, 0, "a detached card rejects pending preparation")
    }

    func testHistoryThumbnailDragUsesCopyOnlyFileURLAndHonorsMissingBusyGates() throws {
        _ = NSApplication.shared
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let thumbnail = HistoryThumbnailView(tokens: tokens)
        thumbnail.image = NSImage(size: NSSize(width: 20, height: 20))
        XCTAssertEqual(thumbnail.sourceOperationMask(for: .outsideApplication), .copy)
        let path = "/tmp/history recording.gif"
        let item = HistoryThumbnailView.draggingItem(path: path, image: thumbnail.image!,
                                                     frame: NSRect(x: 0, y: 0, width: 20, height: 20))
        let writer = try XCTUnwrap(item.item as? NSURL)
        XCTAssertTrue(writer.isFileURL)
        XCTAssertEqual(writer.path, path)

        var preparations = 0
        thumbnail.onPrepareDrag = { preparations += 1; $0(.success(path)) }
        thumbnail.configureInteraction(artifactID: "missing", openable: false, draggable: false)
        thumbnail.mouseDown(with: try mouseEvent(.leftMouseDown, at: .zero))
        thumbnail.mouseUp(with: try mouseEvent(.leftMouseUp, at: .zero))
        thumbnail.configureInteraction(artifactID: "busy", openable: false, draggable: false)
        thumbnail.mouseDown(with: try mouseEvent(.leftMouseDown, at: .zero))
        XCTAssertEqual(preparations, 0, "missing and busy cards never prepare a drag")
    }

    func testSharedHistoryPresentationMatchesShippingCopy() throws {
        let copy = try HistoryCopy(transport: SettingsBridge())
        XCTAssertEqual(copy.backToPreferences, "Back to Preferences")
        XCTAssertEqual(copy.title, "Capture History")
        XCTAssertEqual(copy.emptyTitle, "No captures yet")
        XCTAssertEqual(copy.deleteAllConfirm, "Delete all forever")
        XCTAssertEqual(copy.label(.saveFile), "Save file")
        XCTAssertEqual(copy.busyLabel(.edit), "Opening…")
        XCTAssertEqual(copy.confirmTimeout, 4, accuracy: 0.001)
        XCTAssertEqual(copy.label(.copy), "Copy")
        XCTAssertEqual(copy.busyLabel(.copy), "Copying…")
        XCTAssertEqual(copy.doneLabel(.copy), "Copied")
        XCTAssertEqual(copy.tooltip(.copy), "Copy image to clipboard")
        XCTAssertFalse(copy.isIconOnly(.copy))
        XCTAssertEqual(copy.label(.restore), "Restore")
        XCTAssertEqual(copy.busyLabel(.restore), "Restoring…")
        XCTAssertEqual(copy.doneLabel(.restore), "Restored")
        XCTAssertEqual(copy.tooltip(.restore), "Bring this screenshot back as a floating preview")
        XCTAssertTrue(copy.isIconOnly(.restore))
        XCTAssertNil(copy.doneLabel(.saveFile))
        XCTAssertEqual(copy.tooltip(.saveFile), "Save a permanent copy to your Captures folder")
        XCTAssertEqual(copy.feedbackDuration, 2.5, accuracy: 0.001)
        let entry: [String: Any] = ["id": "v", "kind": "video", "preview_url": "", "full_url": "",
            "width": 640, "height": 480, "size_bytes": 2_048, "created_at": "2026-09-26T15:04:05Z",
            "duration_ms": 65_000, "dropped_frames": 2]
        let cards = try HistoryCard.cards(for: [["entry": entry, "missing": false],
                                                ["entry": entry, "missing": true], ["entry": [String: Any]()]])
        XCTAssertEqual(cards.count, 3)
        XCTAssertEqual(cards[0]?.details, "640 × 480 · 2 KB · 1:05")
        XCTAssertEqual(cards[0]?.warning, "2 frames dropped while recording")
        XCTAssertEqual(cards[0]?.actions, [.edit, .copyFile, .saveFile])
        XCTAssertEqual(cards[1]?.missing, true)
        XCTAssertEqual(cards[1]?.actions, [])
        XCTAssertEqual(cards[1]?.deleteRequiresConfirmation, false)
        XCTAssertNil(cards[2], "a malformed entry has no card")
        let layout = try XCTUnwrap(HistoryGridLayout.make(width: 944))
        XCTAssertEqual(layout.columns, 3)
        XCTAssertEqual(layout.visibleItems(5, in: NSRect(x: 0, y: 0, width: 944, height: 100)), 0..<3)
        XCTAssertEqual(layout.step(1, count: 5, columns: 0, rows: 1), 4)
        XCTAssertEqual(layout.step(4, count: 5, columns: 1, rows: 0), 4)
    }

    func testMixedHistoryCardsFiltersSelectionAndSave() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let settingsPath = directory.appendingPathComponent("settings.json").path
        let settingsBridge = SettingsBridge()
        var settings = try XCTUnwrap(settingsBridge.request(["operation": "load", "path": settingsPath])["settings"] as? [String: Any])
        settings["output_directory"] = directory.appendingPathComponent("exports").path
        settings["screenshot_format"] = "jpeg"
        _ = try settingsBridge.request(["operation": "save", "path": settingsPath, "settings": settings])
        for appearance in ["light", "dark"] {
            let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
            let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            defer { window.close() }
            let root = Surface(frame: frame); window.contentView = root
            let tokens = try XCTUnwrap(Tokens.variants["\(appearance)-mustard"])
            root.wantsLayer = true; root.layer!.backgroundColor = tokens.color("surface-canvas").cgColor
            window.appearance = NSAppearance(named: appearance == "dark" ? .darkAqua : .aqua)
            let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
                failPartway: false, kinds: ["video", "screenshot", "gif", "screenshot", "video"])
            var preferenceRequests: [String?] = []
            let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
                historyRoot: directory.path, settingsPath: settingsPath, transport: transport,
                recoveryWorker: EmptyRecoveryWorker(), showPreferenceSetting: { preferenceRequests.append($0) })
            defer { withExtendedLifetime(controller) {} }
            window.makeKeyAndOrderFront(nil)
            let grid = try historyGrid(root)
            func button(_ title: String) throws -> NSButton {
                try XCTUnwrap(root.subviews.compactMap { $0 as? NSButton }.first { $0.title == title })
            }
            func labels() -> [String] {
                root.subviews.compactMap { $0 as? NSTextField }.filter { !$0.isHidden }.map(\.stringValue)
            }
            func actions(_ row: Int) -> [String] {
                grid.card(at: row)?.actionButtons.filter { !$0.isHidden }.map(\.title) ?? []
            }
            let back = try button("Back to Preferences")
            XCTAssertTrue(back.isEnabled, "navigation is available before History finishes loading")
            back.performClick(nil)
            XCTAssertEqual(preferenceRequests.count, 1)
            XCTAssertNil(preferenceRequests[0], "Back must not jump to a particular setting")
            XCTAssertTrue(window.isVisible, "Back leaves History open")
            try waitUntil { grid.numberOfRows == 5 && grid.visibleCards.count == 5 }
            XCTAssertEqual(grid.selectedRow, -1, "loading History never selects a card")
            XCTAssertFalse(labels().contains("ON THIS DEVICE"))
            back.performClick(nil)
            XCTAssertEqual(preferenceRequests.count, 2)
            XCTAssertEqual(grid.numberOfRows, 5)
            XCTAssertTrue(labels().contains("Capture History"))
            XCTAssertTrue(labels().contains { $0.contains("appear here for 30 days") })
            XCTAssertEqual(try button("All 5").state, .on)
            XCTAssertEqual(try button("Delete all").accessibilityLabel(), "Delete all captures")
            let first = try XCTUnwrap(grid.card(at: 0))
            XCTAssertFalse(first.dateLabel.stringValue.isEmpty)
            XCTAssertTrue(first.detailsLabel.stringValue.hasPrefix("\(image.width) × \(image.height) · 2 KB"))
            XCTAssertEqual(actions(0), ["Edit", "", "Save file"], "recordings add an icon-only Copy")
            XCTAssertEqual(first.deleteButton.accessibilityLabel(), "Delete from History")
            try waitUntil { grid.visibleCards.allSatisfy { $0.thumbnail.image != nil } }

            try button("Screenshots 2").performClick(nil)
            try waitUntil { grid.numberOfRows == 2 }
            XCTAssertEqual(actions(0), ["Edit", "Copy", ""], "screenshot cards offer Edit, Copy, and icon-only Restore")
            XCTAssertEqual(grid.card(at: 0)?.actionButtons.filter { !$0.isHidden }.compactMap { $0.accessibilityLabel() },
                           ["Edit", "Copy", "Restore"])
            grid.selectRowIndexes([1], byExtendingSelection: false)
            XCTAssertEqual(grid.selectedRow, 1)
            XCTAssertTrue(try XCTUnwrap(grid.card(at: 1)).selected)
            transport.promote(id: "item-3")
            // Shipping reloads History on `capture-history-changed`; it has no Refresh button.
            controller.refreshHistory()
            try waitUntil { grid.selectedRow == 0 && grid.card(at: 0)?.artifactID == "item-3" }
            XCTAssertEqual(try button("Screenshots 2").state, .on)
            // Keyboard: arrows move the explicit selection within the filter.
            window.makeFirstResponder(grid)
            grid.keyDown(with: try key(124, window))
            XCTAssertEqual(grid.selectedRow, 1)
            grid.keyDown(with: try key(126, window))
            XCTAssertEqual(grid.selectedRow, 0)
            try button("Video 2").performClick(nil)
            try waitUntil { grid.numberOfRows == 2 }
            XCTAssertEqual(grid.selectedRow, -1, "a hidden selection is cleared, not replaced")
            XCTAssertEqual(actions(1), ["Edit", "", "Save file"])
            try button("GIF 1").performClick(nil)
            try waitUntil { grid.numberOfRows == 1 }
            XCTAssertEqual(try button("GIF 1").state, .on)
            let gif = try XCTUnwrap(grid.card(at: 0))
            XCTAssertEqual(actions(0), ["Edit", "", "Save file"])
            XCTAssertEqual(gif.actionButtons[1].accessibilityLabel(), "Copy")
            gif.actionButtons[2].performClick(nil)
            try waitUntil { transport.saveCount == 1 && actions(0) == ["Edit", "", "Show in Folder"] }
            XCTAssertFalse(labels().contains { $0.contains("Saved recording to") },
                           "shipping History has no status line")
            XCTAssertEqual(transport.savedDirectory, settings["output_directory"] as? String)
            XCTAssertEqual(grid.selectedRow, 0, "a card action selects its card")
            for title in ["All 5", "Screenshots 2", "Video 2", "GIF 1", "Delete all"] {
                XCTAssertTrue(root.bounds.contains(try button(title).frame))
            }
            if let output = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] {
                try button("All 5").performClick(nil)
                try waitUntil { grid.visibleCards.count == 5 && grid.visibleCards.allSatisfy { $0.thumbnail.image != nil } }
                try capture(root, to: URL(fileURLWithPath: output).appendingPathComponent("history-grid-\(appearance).png"))
                try button("GIF 1").performClick(nil)
                try waitUntil { grid.numberOfRows == 1 }
            }
            transport.remove(kind: "gif")
            controller.refreshHistory()
            // Shipping's filtered-empty state lives in the grid area.
            func descendants(in view: NSView) -> [NSView] {
                view.subviews + view.subviews.flatMap { descendants(in: $0) }
            }
            func filteredEmpty() -> Bool {
                descendants(in: root).contains { view in
                    (view as? NSTextField)?.stringValue == "No captures in this filter"
                        && !view.isHiddenOrHasHiddenAncestor
                }
            }
            try waitUntil { grid.numberOfRows == 0 && filteredEmpty() }
            if let output = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] {
                try capture(root, to: URL(fileURLWithPath: output).appendingPathComponent("history-filtered-empty-\(appearance).png"))
            }
            XCTAssertEqual(grid.selectedRow, -1)
            XCTAssertFalse(try button("GIF 0").isEnabled)
            XCTAssertEqual(try button("GIF 0").state, .on)
            try button("All 4").performClick(nil)
            try waitUntil { grid.numberOfRows == 4 }
            XCTAssertFalse(filteredEmpty())
            XCTAssertEqual(transport.clearCount, 0, "filtering never deletes files")
        }
    }

    func testClosedHistoryKeepsNoCardsAndReopensWithItsThumbnails() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let root = Surface(frame: frame); window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["dark-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "screenshot", "screenshot"])
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: directory.appendingPathComponent("settings.json").path,
            transport: transport, recoveryWorker: EmptyRecoveryWorker(), showPreferenceSetting: { _ in })
        defer { withExtendedLifetime(controller) {} }
        let grid = try historyGrid(root)
        // Launch builds History hidden and releases it at once: nothing is
        // tiled until the first show, which tiles before the window draws.
        controller.releaseHistoryResources()
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        XCTAssertTrue(grid.visibleCards.isEmpty, "History built hidden tiles no cards")
        window.makeKeyAndOrderFront(nil)
        controller.historyDidShow()
        XCTAssertEqual(grid.visibleCards.count, 3, "the first show tiles its cards at once")
        XCTAssertTrue(grid.visibleCards.allSatisfy { $0.thumbnail.image != nil },
                      "thumbnails decoded while hidden, so the first show draws them at once")

        window.orderOut(nil)
        controller.releaseHistoryResources()
        XCTAssertTrue(grid.visibleCards.isEmpty, "a closed History window keeps no card views")
        controller.refreshHistory()
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        XCTAssertTrue(grid.visibleCards.isEmpty, "reloading History while closed tiles nothing")

        window.makeKeyAndOrderFront(nil)
        controller.historyDidShow()
        XCTAssertEqual(grid.visibleCards.count, 3)
        XCTAssertTrue(grid.visibleCards.allSatisfy { $0.thumbnail.image != nil },
                      "the cards it showed reopen with their thumbnails, without a reload")
    }

    func testHiddenHistoryMovesToAFreshWindowThatStillHidesOnClose() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let first = AppWindows.makeWindow(.history)
        first.setFrame(NSRect(x: 120, y: 140, width: 1000, height: 640), display: false)
        let root = Surface(frame: first.contentLayoutRect); first.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["dark-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "screenshot", "screenshot"])
        let controller = LiveCaptureController(root: root, window: first, tokens: tokens,
            historyRoot: directory.path, settingsPath: directory.appendingPathComponent("settings.json").path,
            transport: transport, recoveryWorker: EmptyRecoveryWorker(), showPreferenceSetting: { _ in })
        defer { withExtendedLifetime(controller) {} }
        var hidden = 0, terminated = 0
        let handler = RootWindowCloseHandler(rootWindow: first, closePreviews: {},
                                             terminate: { terminated += 1 }, hidesRootWindow: true)
        handler.rootWindowHidden = { hidden += 1 }
        first.delegate = handler
        var windows = [first]
        defer { windows.forEach { $0.delegate = nil; $0.orderOut(nil) } }
        let grid = try historyGrid(root)
        controller.releaseHistoryResources()
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))

        first.makeKeyAndOrderFront(nil)
        controller.historyDidShow()
        XCTAssertEqual(grid.visibleCards.count, 3)
        XCTAssertTrue(first.makeFirstResponder(grid))
        first.performClose(nil)
        XCTAssertFalse(first.isVisible)
        XCTAssertEqual(hidden, 1)

        let second = try XCTUnwrap(handler.recycleHiddenRootWindow(making: { AppWindows.makeWindow(.history) }))
        windows.append(second)
        XCTAssertFalse(second === first)
        XCTAssertTrue(second.contentView === root, "History's content moves to the new window")
        XCTAssertFalse(first.contentView === root)
        XCTAssertEqual(second.frame, first.frame)
        XCTAssertTrue(second.firstResponder === grid, "focus moves with the content")
        XCTAssertTrue(handler.rootWindow === second)
        XCTAssertTrue(second.delegate === handler)
        XCTAssertNil(first.delegate, "the old window keeps no delegate")
        XCTAssertFalse(second.isVisible, "the swap does not show History")

        controller.historyWindowReplaced(second)
        second.makeKeyAndOrderFront(nil)
        controller.historyDidShow()
        XCTAssertEqual(grid.visibleCards.count, 3, "History shows its cards in the new window")
        second.performClose(nil)
        XCTAssertFalse(second.isVisible)
        XCTAssertEqual(hidden, 2, "closing the new window still hides History")
        first.close()
        XCTAssertEqual(terminated, 0, "neither window's close quits")

        let third = try XCTUnwrap(handler.recycleHiddenRootWindow(making: { AppWindows.makeWindow(.history) }),
                                  "a second close recycles again")
        windows.append(third)
        XCTAssertTrue(third.contentView === root)
        XCTAssertTrue(third.delegate === handler)
        XCTAssertNil(second.delegate)

        // Reopened inside the recycle delay: the visible window stays as it is.
        third.makeKeyAndOrderFront(nil)
        XCTAssertNil(handler.recycleHiddenRootWindow(making: { AppWindows.makeWindow(.history) }))
        XCTAssertTrue(handler.rootWindow === third)
        XCTAssertTrue(third.contentView === root)
        XCTAssertTrue(third.isVisible)
    }

    func testHistoryWindowReflowsDownToItsMinimumSize() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let settingsPath = directory.appendingPathComponent("settings.json").path
        let history = AppWindowKind.history
        let window = AppWindows.makeWindow(history)
        defer { window.close() }
        XCTAssertEqual(window.title, "Capture History")
        XCTAssertTrue(window.styleMask.contains(.resizable))
        XCTAssertEqual(window.contentMinSize, NSSize(width: 640, height: 440))
        // Test windows stay at most 600 pt tall.
        window.setContentSize(NSSize(width: history.size.width, height: 600))
        let root = Surface(frame: NSRect(origin: .zero, size: window.contentLayoutRect.size))
        window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "video"])
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: settingsPath, transport: transport,
            recoveryWorker: EmptyRecoveryWorker())
        defer { withExtendedLifetime(controller) {} }
        window.orderFront(nil)
        let grid = try historyGrid(root)
        try waitUntil { grid.numberOfRows == 2 && grid.visibleCards.count == 2 }
        func control(_ title: String) throws -> NSView {
            try XCTUnwrap(root.subviews.first { ($0 as? NSButton)?.title == title })
        }
        let lede = try XCTUnwrap(root.subviews.compactMap { $0 as? NSTextField }
            .first { $0.stringValue.contains("appear here for 30 days") })
        func assertInside(_ width: CGFloat) throws {
            for title in ["Back to Preferences", "All 2", "Screenshots 1", "Video 1", "Delete all"] {
                let frame = try control(title).frame
                XCTAssertGreaterThanOrEqual(frame.minX, 24, "\(title) at \(width)")
                XCTAssertLessThanOrEqual(frame.maxX, width - 24 + 0.5, "\(title) at \(width)")
            }
            XCTAssertLessThanOrEqual(grid.visibleCards.map(\.frame.maxX).max() ?? 0, grid.bounds.width + 0.5)
            // Shipping History is only the header, filters and grid: the
            // filters sit 3 pt inside the segmented filterTrack below the header gap.
            let headerBottom = max(lede.frame.maxY, try control("Delete all").frame.maxY)
            XCTAssertEqual(try control("All 2").frame.minY, headerBottom + tokens.number("s-6") + 3,
                           accuracy: 0.5, "filters at \(width)")
        }
        // Capture, display and permission actions remain outside History.
        // Preferences is offered only by the navigation button above the title.
        for title in ["New Capture…", "Preferences", "Refresh", "Screen access",
                      "Capture display", "Capture region", "Capture window"] {
            XCTAssertNil(root.subviews.first { ($0 as? NSButton)?.title == title }, title)
        }
        XCTAssertFalse(root.subviews.contains { $0 is NSPopUpButton }, "no display picker")
        XCTAssertFalse(root.subviews.contains {
            guard let label = $0 as? NSTextField, !label.isHidden else { return false }
            return label.stringValue.contains(" captures · ")
        }, "shipping shows counts on the filters, not a status line")

        // Wide: three columns of cards.
        try assertInside(root.bounds.width)
        XCTAssertFalse(grid.compact)
        let wideTop = grid.visibleCards[0].frame.minY
        XCTAssertEqual(grid.visibleCards[1].frame.minY, wideTop, "two cards share the first row")

        // Minimum: Delete all stacks under the heading and the grid is one compact column.
        window.setContentSize(history.minimumSize)
        try waitUntil { root.bounds.width == history.minimumSize.width }
        try assertInside(root.bounds.width)
        XCTAssertGreaterThan(try control("Delete all").frame.minY, lede.frame.minY)
        XCTAssertTrue(grid.compact)
        try waitUntil { grid.visibleCards.count >= 1 }
        let cards = grid.visibleCards.sorted { $0.frame.minY < $1.frame.minY }
        if cards.count > 1 { XCTAssertGreaterThan(cards[1].frame.minY, cards[0].frame.minY) }

        // And back: the header and grid widen again.
        window.setContentSize(NSSize(width: history.size.width, height: 600))
        try waitUntil { !grid.compact }
        try assertInside(root.bounds.width)
    }

    func testRestoreBringsAScreenshotBackAsAFloatingPreview() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let settingsPath = directory.appendingPathComponent("settings.json").path
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let root = Surface(frame: frame); window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "video"])
        let loader = RestoreImageLoader(NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height)))
        let previews = MiniPreviewController(tokens: tokens, imageLoader: { try loader.load($0) })
        defer { previews.close() }
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: settingsPath, transport: transport,
            recoveryWorker: EmptyRecoveryWorker(), miniPreviews: previews)
        defer { withExtendedLifetime(controller) {} }
        window.makeKeyAndOrderFront(nil)
        let grid = try historyGrid(root)
        try waitUntil { grid.numberOfRows == 2 && grid.visibleCards.count == 2 }
        func restoreLabel() -> String? { grid.card(at: 0)?.actionButtons[2].accessibilityLabel() }
        func clickRestore() throws { try XCTUnwrap(grid.card(at: 0)).actionButtons[2].performClick(nil) }
        XCTAssertEqual(grid.card(at: 0)?.artifactID, "item-0")
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[1].title, "Copy")
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[1].toolTip, "Copy image to clipboard")
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[2].title, "", "Restore renders as a compact icon button")
        XCTAssertEqual(restoreLabel(), "Restore")
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[2].toolTip, "Bring this screenshot back as a floating preview")
        XCTAssertEqual(grid.card(at: 1)?.actionButtons.filter { !$0.isHidden }.map(\.title) ?? [], ["Edit", "", "Save file"],
                       "recordings copy their file and never offer Restore")
        XCTAssertTrue(previews.presentedArtifactIDs.isEmpty)

        try clickRestore()
        try waitUntil { previews.decodedArtifactIDs == ["item-0"] && restoreLabel() == "Restored" }
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[2].glyph, .check)
        XCTAssertTrue(previews.isPanelVisible)
        XCTAssertFalse(previews.isClipboardCurrent(for: "item-0"), "Restore never copies")
        // "✓ Restored" reverts after the shipping 2.5 s.
        try waitUntil { restoreLabel() == "Restore" }
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[2].glyph, .restore)

        // Already showing: no duplicate or reorder, but still confirmed.
        try clickRestore()
        try waitUntil { restoreLabel() == "Restored" }
        XCTAssertEqual(previews.presentedArtifactIDs, ["item-0"])

        // An unreadable preview reports the error on its card, like shipping's
        // `.history-card-error`, and leaves no preview behind.
        previews.dismiss("item-0")
        let actionsTop = try XCTUnwrap(grid.card(at: 0)).actionButtons[2].frame.minY
        let baseHeight = try XCTUnwrap(grid.card(at: 0)).frame.height
        loader.setFailing(true)
        try clickRestore()
        try waitUntil { restoreLabel() == "Restore" && grid.card(at: 0)?.errorBox.isHidden == false }
        let failed = try XCTUnwrap(grid.card(at: 0))
        XCTAssertFalse(failed.errorLabel.stringValue.isEmpty)
        XCTAssertFalse(root.subviews.contains {
            ($0 as? NSTextField)?.stringValue.hasPrefix("Couldn’t restore screenshot") == true
        }, "the workspace status line stays clear")
        XCTAssertGreaterThan(failed.frame.height, baseHeight, "the error grows its row")
        XCTAssertEqual(failed.actionButtons[2].frame.minY, actionsTop, accuracy: 0.5)
        XCTAssertGreaterThanOrEqual(failed.errorBox.frame.minY, failed.actionButtons[2].frame.maxY)
        XCTAssertLessThanOrEqual(failed.errorBox.frame.maxY, failed.frame.height)
        let sibling = try XCTUnwrap(grid.card(at: 1))
        XCTAssertEqual(sibling.frame.height, failed.frame.height, accuracy: 0.5,
                       "cards in a grown row stretch together")
        XCTAssertTrue(sibling.errorBox.isHidden)
        XCTAssertTrue(previews.presentedArtifactIDs.isEmpty)
        // The next action on that card clears it.
        loader.setFailing(false)
        try clickRestore()
        try waitUntil { restoreLabel() == "Restored" && grid.card(at: 0)?.errorBox.isHidden == true }
        XCTAssertEqual(try XCTUnwrap(grid.card(at: 0)).frame.height, baseHeight, accuracy: 0.5)
        XCTAssertEqual(transport.saveCount, 0)
        XCTAssertEqual(transport.deletedIDs, [], "Restore never changes History")
    }

    func testCopyButtonAndCommandCCopyScreenshotImageWithFeedback() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let png = try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]))
        let path = directory.appendingPathComponent("fixture.png")
        try png.write(to: path)
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let root = Surface(frame: frame); window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "video"])
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: nil, transport: transport,
            recoveryWorker: EmptyRecoveryWorker())
        defer { withExtendedLifetime(controller) {} }
        window.makeKeyAndOrderFront(nil)
        let grid = try historyGrid(root)
        try waitUntil { grid.numberOfRows == 2 && grid.visibleCards.count == 2 }
        root.layoutSubtreeIfNeeded()

        let screenshot = try XCTUnwrap(grid.card(at: 0))
        let copyButton = screenshot.actionButtons[1]
        let restoreButton = screenshot.actionButtons[2]
        XCTAssertEqual(copyButton.title, "Copy")
        XCTAssertEqual(copyButton.glyph, .copy)
        XCTAssertEqual(restoreButton.frame.width, restoreButton.frame.height, accuracy: 0.5,
                       "Restore renders as a square icon button")
        XCTAssertEqual(screenshot.actionButtons[0].frame.width, copyButton.frame.width, accuracy: 0.5,
                       "Edit and Copy share the remaining width equally")

        NSPasteboard.general.clearContents()
        copyButton.performClick(nil)
        try waitUntil { copyButton.title == "Copied" && copyButton.glyph == .check }
        XCTAssertEqual(NSPasteboard.general.data(forType: .png), png)
        try waitUntil { copyButton.title == "Copy" && copyButton.glyph == .copy }

        // Cmd+C / Edit -> Copy copies the selected card: a screenshot's image or a recording's file.
        let copyMenuItem = NSMenuItem(title: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        grid.selectRowIndexes([1], byExtendingSelection: false)
        XCTAssertTrue(grid.validateMenuItem(copyMenuItem), "recordings copy their file with Cmd+C")
        grid.selectRowIndexes([0], byExtendingSelection: false)
        XCTAssertTrue(grid.validateMenuItem(copyMenuItem))
        NSPasteboard.general.clearContents()
        grid.copy(nil)
        try waitUntil { copyButton.title == "Copied" }
        XCTAssertEqual(NSPasteboard.general.data(forType: .png), png)
    }

    func testEditRestoresTheFloatingPreviewBeforeOpeningTheEditor() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let settingsPath = directory.appendingPathComponent("settings.json").path
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let root = Surface(frame: frame); window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "video"])
        let loader = RestoreImageLoader(NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height)))
        let previews = MiniPreviewController(tokens: tokens, imageLoader: { try loader.load($0) })
        defer { previews.close() }
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: settingsPath, transport: transport,
            recoveryWorker: EmptyRecoveryWorker(), miniPreviews: previews)
        defer { withExtendedLifetime(controller) {} }
        window.makeKeyAndOrderFront(nil)
        let grid = try historyGrid(root)
        try waitUntil { grid.numberOfRows == 2 && grid.visibleCards.count == 2 }
        let edit = try XCTUnwrap(grid.card(at: 0)?.actionButtons[0])
        XCTAssertEqual(edit.title, "Edit")
        XCTAssertTrue(previews.presentedArtifactIDs.isEmpty)

        // Shipping History Edit calls restore_history_artifact first: the
        // screenshot comes back as the front preview, without Restore's
        // "Restored" feedback or a clipboard copy, then the editor opens.
        edit.performClick(nil)
        try waitUntil { previews.decodedArtifactIDs == ["item-0"] }
        XCTAssertTrue(previews.isPanelVisible)
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[1].title, "Copy")
        XCTAssertEqual(grid.card(at: 0)?.actionButtons[2].accessibilityLabel(), "Restore")
        XCTAssertFalse(previews.isClipboardCurrent(for: "item-0"))
        XCTAssertEqual(transport.deletedIDs, [], "Edit never changes History")
    }

    func testCardDeleteNeedsSecondClickExceptMissingRecordings() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let root = Surface(frame: frame); window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "video", "screenshot"], missing: ["item-1"])
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: nil, transport: transport,
            recoveryWorker: EmptyRecoveryWorker())
        defer { withExtendedLifetime(controller) {} }
        window.makeKeyAndOrderFront(nil)
        let grid = try historyGrid(root)
        try waitUntil { grid.numberOfRows == 3 && grid.visibleCards.count == 3 }
        let missing = try XCTUnwrap(grid.card(at: 1))
        XCTAssertEqual(missing.artifactID, "item-1")
        XCTAssertFalse(missing.missingLabel.isHidden)
        XCTAssertEqual(missing.missingLabel.stringValue, "File missing")
        XCTAssertTrue(missing.actionButtons.allSatisfy(\.isHidden), "a missing recording has no actions")
        XCTAssertEqual(missing.deleteButton.accessibilityLabel(), "Remove missing entry")

        let screenshot = try XCTUnwrap(grid.card(at: 0))
        screenshot.deleteButton.performClick(nil)
        XCTAssertEqual(transport.deletedIDs, [], "the first click only arms deletion")
        XCTAssertEqual(try XCTUnwrap(grid.card(at: 0)).deleteButton.accessibilityLabel(), "Confirm permanent deletion")
        XCTAssertEqual(try XCTUnwrap(grid.card(at: 0)).deleteButton.toolTip, "Delete forever")
        window.makeFirstResponder(grid)
        grid.keyDown(with: try key(53, window))
        XCTAssertEqual(try XCTUnwrap(grid.card(at: 0)).deleteButton.accessibilityLabel(), "Delete from History",
                       "Escape backs out without deleting")
        try XCTUnwrap(grid.card(at: 0)).deleteButton.performClick(nil)
        try XCTUnwrap(grid.card(at: 0)).deleteButton.performClick(nil)
        try waitUntil { transport.deletedIDs == ["item-0"] && grid.numberOfRows == 2 }
        try XCTUnwrap(grid.card(at: 0)).deleteButton.performClick(nil)
        try waitUntil { transport.deletedIDs == ["item-0", "item-1"] && grid.numberOfRows == 1 }
        XCTAssertEqual(grid.card(at: 0)?.artifactID, "item-2")
    }

    func testCancelConfirmationClearAndPartialFailureRefresh() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let png = try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:]))
        let path = directory.appendingPathComponent("fixture.png")
        try png.write(to: path)

        for failPartway in [false, true] {
            let appearance = failPartway ? "dark" : "light"
            let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
            let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
            window.isReleasedWhenClosed = false
            defer { window.close() }
            let tokens = Tokens.variants["\(appearance)-mustard"]!
            let root = Surface(frame: frame); window.contentView = root
            root.wantsLayer = true; root.layer!.backgroundColor = tokens.color("surface-canvas").cgColor
            window.appearance = NSAppearance(named: failPartway ? .darkAqua : .aqua)
            let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
                failPartway: failPartway, kinds: failPartway ? ["screenshot", "video", "gif"] : ["video", "gif"])
            let controller = LiveCaptureController(root: root, window: window,
                tokens: tokens, historyRoot: directory.path,
                settingsPath: nil, transport: transport,
                recoveryWorker: EmptyRecoveryWorker())
            defer { withExtendedLifetime(controller) {} }
            window.makeKeyAndOrderFront(nil)
            let clear = try XCTUnwrap(root.subviews.compactMap { $0 as? HistoryButton }
                .first { $0.accessibilityLabel() == "Delete all captures" })
            let cancel = try XCTUnwrap(root.subviews.compactMap { $0 as? HistoryButton }
                .first { $0.accessibilityLabel() == "Cancel delete all captures" })
            let grid = try historyGrid(root)
            let empty = try XCTUnwrap(root.subviews.compactMap { $0 as? HistoryEmptyView }.first)
            try waitUntil { grid.numberOfRows == (failPartway ? 3 : 2) && clear.isEnabled && !clear.isHidden }
            XCTAssertEqual(clear.title, "Delete all")
            XCTAssertTrue(cancel.isHidden)
            XCTAssertTrue(empty.isHidden)
            let gif = try XCTUnwrap(root.subviews.compactMap { $0 as? NSButton }.first { $0.title == "GIF 1" })
            gif.performClick(nil)
            try waitUntil { grid.numberOfRows == 1 }

            clear.performClick(nil)
            XCTAssertEqual(clear.title, "Delete all forever")
            XCTAssertEqual(clear.accessibilityLabel(), "Confirm delete all captures")
            XCTAssertFalse(cancel.isHidden)
            XCTAssertEqual(transport.clearCount, 0, "arming confirmation cannot delete anything")
            cancel.performClick(nil)
            XCTAssertEqual(clear.title, "Delete all")
            XCTAssertTrue(cancel.isHidden)
            XCTAssertEqual(transport.clearCount, 0)
            XCTAssertEqual(grid.numberOfRows, 1)

            clear.performClick(nil)
            let blockedGate = failPartway ? nil : transport.blockNextHistoryAfterClear()
            clear.performClick(nil)
            if !failPartway {
                var historyStarted = false
                try waitUntil {
                    historyStarted = historyStarted || transport.blockedHistoryStarted.wait(timeout: .now()) == .success
                    return historyStarted
                }
                controller.refreshHistory() // supersedes clear-owned reload before it returns
                blockedGate?.signal()
            }
            try waitUntil {
                transport.clearCount == 1 && grid.numberOfRows == (failPartway ? 1 : 0)
                    && clear.isEnabled == failPartway && clear.isHidden == !failPartway
            }
            if !failPartway {
                try waitUntil { controller.historyIdle }
                XCTAssertFalse(empty.isHidden)
                XCTAssertEqual(empty.titleLabel.stringValue, "No captures yet")
                XCTAssertEqual(empty.bodyLabel.stringValue, "New screenshots, videos, and GIFs appear here automatically.")
                XCTAssertTrue(root.subviews.compactMap { $0 as? HistoryFilterPill }.allSatisfy(\.isHidden),
                              "filters are hidden while History is empty")
                let back = try XCTUnwrap(root.subviews.compactMap { $0 as? HistoryButton }
                    .first { $0.title == "Back to Preferences" })
                XCTAssertFalse(back.isHidden)
                XCTAssertTrue(back.isEnabled, "empty History retains navigation")
            } else {
                XCTAssertTrue(root.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
                    .contains { $0.contains("Couldn’t delete capture history") && $0.contains("fixture deletion failed") })
            }
            if let output = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] {
                window.display(); root.layoutSubtreeIfNeeded()
                let bitmap = try XCTUnwrap(root.bitmapImageRepForCachingDisplay(in: root.bounds))
                root.cacheDisplay(in: root.bounds, to: bitmap)
                XCTAssertEqual(try XCTUnwrap(bitmap.colorAt(x: 500, y: 50)).alphaComponent, 1, accuracy: 0.01,
                    "render the same opaque canvas as the real workspace")
                let png = try XCTUnwrap(bitmap.representation(using: .png, properties: [:]))
                let folder = URL(fileURLWithPath: output)
                try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
                try png.write(to: folder.appendingPathComponent("history-clear-\(appearance)-\(failPartway ? "error" : "empty").png"))
            }
            if failPartway {
                clear.performClick(nil)
                clear.performClick(nil)
                try waitUntil { transport.clearCount == 2 && grid.numberOfRows == 0 && clear.isHidden }
            }
        }
    }

    func testHistoryTabOrderFollowsShippingHeaderFiltersRecoveryThenGridAndCardControls() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let root = Surface(frame: frame); window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: ["screenshot", "video"], missing: [])
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: nil, transport: transport,
            recoveryWorker: EmptyRecoveryWorker())
        defer { withExtendedLifetime(controller) {} }
        let grid = try historyGrid(root)
        try waitUntil { grid.numberOfRows == 2 }
        XCTAssertTrue(window.initialFirstResponder === grid, "The grid starts focused for its arrow keys")
        let order = KeyViewLoop.order(from: grid)
        // Like shipping, each card's controls follow in DOM order: open, Delete, actions.
        let card = try XCTUnwrap(grid.card(at: 0))
        let cardControls: [NSView] = [card.thumbnail, card.deleteButton] + card.actionButtons
        XCTAssertEqual(Array(order[1...cardControls.count]).map(ObjectIdentifier.init),
                       cardControls.map(ObjectIdentifier.init), "The first card's controls follow the grid")
        let second = try XCTUnwrap(grid.card(at: 1))
        let secondOpen = try XCTUnwrap(order.firstIndex { $0 === second.thumbnail })
        XCTAssertEqual(secondOpen, cardControls.count + 1, "The next card's controls come after the first's")
        let copy = HistoryCopy.current
        let back = try XCTUnwrap(order.firstIndex { $0.accessibilityLabel() == copy.backToPreferences })
        let cancel = try XCTUnwrap(order.firstIndex { $0.accessibilityLabel() == copy.cancelLabel })
        let deleteAll = try XCTUnwrap(order.firstIndex { $0.accessibilityLabel() == copy.deleteAllLabel })
        XCTAssertLessThan(back, cancel, "Back to Preferences starts the header's keyboard order")
        XCTAssertLessThan(cancel, deleteAll, "Cancel precedes Delete all, like shipping")
        let pills = order.indices.filter { order[$0] is HistoryFilterPill }
        XCTAssertEqual(pills.count, CaptureHistoryFilter.allCases.count)
        XCTAssertGreaterThan(pills.first ?? 0, deleteAll)
        let retry = try XCTUnwrap(keyViewIndex(order, "Retry list"))
        XCTAssertGreaterThan(retry, pills.last ?? 0, "Interrupted recordings follow the filters")
        XCTAssertTrue(order.last?.nextKeyView === grid, "The grid ends the loop after interrupted recordings")
        let lastCard = try XCTUnwrap(grid.card(at: 1)?.actionButtons.last)
        XCTAssertTrue(lastCard.nextKeyView === order.first { !$0.isDescendant(of: grid) },
                      "The last card control leads back to the header")
    }

    func testHoveredTopRowHistoryCardStaysInsideScrollClip() throws {
        _ = NSApplication.shared
        let directory = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: directory) }
        let image = PreviewView.fixtureImage(scale: 1)
        let path = directory.appendingPathComponent("fixture.png")
        try XCTUnwrap(NSBitmapImageRep(cgImage: image).representation(using: .png, properties: [:])).write(to: path)
        let frame = NSRect(x: 0, y: 0, width: 1000, height: 600)
        let window = NSWindow(contentRect: frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.isReleasedWhenClosed = false
        defer { window.close() }
        let root = Surface(frame: frame); window.contentView = root
        let tokens = try XCTUnwrap(Tokens.variants["dark-mustard"])
        root.wantsLayer = true; root.layer?.backgroundColor = tokens.color("surface-canvas").cgColor
        window.appearance = NSAppearance(named: .darkAqua)
        let transport = HistoryTransport(path: path.path, width: image.width, height: image.height,
            failPartway: false, kinds: Array(repeating: "screenshot", count: 6))
        let controller = LiveCaptureController(root: root, window: window, tokens: tokens,
            historyRoot: directory.path, settingsPath: nil, transport: transport,
            recoveryWorker: EmptyRecoveryWorker())
        defer { withExtendedLifetime(controller) {} }
        window.makeKeyAndOrderFront(nil)
        let grid = try historyGrid(root)
        try waitUntil { grid.numberOfRows == 6 && grid.visibleCards.count >= 3 }
        try waitUntil { grid.card(at: 0)?.thumbnail.image != nil }
        root.layoutSubtreeIfNeeded()

        let scroll = try XCTUnwrap(grid.enclosingScrollView)
        let card = try XCTUnwrap(grid.card(at: 0))
        let topInset = tokens.number("s-6")
        XCTAssertEqual(card.frame.minY, topInset, accuracy: 0.5,
                       "row 0 carries top inset inside the scroll document")
        XCTAssertEqual(card.frame.minX, 24, accuracy: 0.5,
                       "column 0 carries side padding inside the scroll document")

        grid.selectRowIndexes([0], byExtendingSelection: false)
        let hover = try XCTUnwrap(NSEvent.enterExitEvent(with: .mouseEntered, location: .zero,
            modifierFlags: [], timestamp: 0, windowNumber: window.windowNumber, context: nil,
            eventNumber: 0, trackingNumber: 0, userData: nil))
        card.mouseEntered(with: hover)
        let layer = try XCTUnwrap(card.layer)
        XCTAssertEqual(abs(layer.transform.m42), 2, accuracy: 0.01, "hovering lifts the card by 2 pt")

        let lifted = card.frame.offsetBy(dx: 0, dy: -2)
        let clipBounds = scroll.contentView.bounds
        XCTAssertGreaterThanOrEqual(lifted.minY, clipBounds.minY + topInset - 2 - 0.5,
                                    "lifted top-row card must stay completely inside the scroll clip view")
        XCTAssertGreaterThanOrEqual(lifted.minX, clipBounds.minX + 24 - 0.5)
        XCTAssertLessThanOrEqual(grid.visibleCards.map(\.frame.maxX).max() ?? 0, clipBounds.maxX - 24 + 0.5)
        let liftedInRoot = grid.convert(lifted, to: root)
        XCTAssertGreaterThanOrEqual(liftedInRoot.minY, scroll.frame.minY + topInset - 2 - 0.5,
                                    "lifted top-row card must stay below the top bar divider")
        XCTAssertGreaterThanOrEqual(grid.frame.height,
                                    topInset + card.frame.height * 2 + tokens.number("s-6") + tokens.number("s-11") - 0.5,
                                    "scroll document carries top and bottom padding for card shadows")
        if let output = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] {
            try capture(root, to: URL(fileURLWithPath: output).appendingPathComponent("history-grid-hover-dark.png"))
        }
    }

    private func historyGrid(_ root: NSView) throws -> HistoryGridView {
        try XCTUnwrap(root.subviews.compactMap { $0 as? NSScrollView }.first?.documentView as? HistoryGridView)
    }

    private func key(_ code: UInt16, _ window: NSWindow) throws -> NSEvent {
        let characters: String
        switch code {
        case 53: characters = "\u{1b}"
        case 123: characters = "\u{F702}"
        case 124: characters = "\u{F703}"
        case 125: characters = "\u{F701}"
        default: characters = "\u{F700}"
        }
        return try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [],
            timestamp: 0, windowNumber: window.windowNumber, context: nil, characters: characters,
            charactersIgnoringModifiers: characters, isARepeat: false, keyCode: code))
    }

    private func capture(_ view: NSView, to url: URL) throws {
        view.window?.display(); view.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: url)
    }

    private func waitUntil(_ condition: () -> Bool) throws {
        let deadline = Date().addingTimeInterval(5)
        while !condition() && Date() < deadline { RunLoop.current.run(until: Date().addingTimeInterval(0.01)) }
        XCTAssertTrue(condition(), "native history action did not settle")
        guard condition() else { throw AppBridgeError.invalidResponse }
    }
}

private func mouseEvent(_ type: NSEvent.EventType, at point: NSPoint) throws -> NSEvent {
    try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 0,
                                    windowNumber: 0, context: nil, eventNumber: 0,
                                    clickCount: 1, pressure: 1))
}

private final class EmptyRecoveryWorker: RecordingRecoveryWorking {
    func list(historyRoot: String, completion: @escaping (Result<[RecordingRecoveryDraft], Error>) -> Void) {
        completion(.success([]))
    }
    func recover(historyRoot: String, draft: RecordingRecoveryDraft, cancel: NativeRecordingEditorCancel,
                 progress: @escaping (String) -> Void,
                 completion: @escaping (Result<RecordingRecoveryResult, Error>) -> Void) {
        XCTFail("History-only fixture must not recover a recording")
    }
    func discard(historyRoot: String, draft: RecordingRecoveryDraft,
                 completion: @escaping (Result<Void, Error>) -> Void) {
        XCTFail("History-only fixture must not discard a recording")
    }
}

/// Mini-preview image loading that can be switched to fail.
private final class RestoreImageLoader {
    private let lock = NSLock()
    private let image: NSImage
    private var failing = false

    init(_ image: NSImage) { self.image = image }
    func setFailing(_ value: Bool) { lock.lock(); failing = value; lock.unlock() }
    func load(_ path: String) throws -> NSImage {
        lock.lock(); defer { lock.unlock() }
        if failing { throw AppBridgeError.invalidResponse }
        return image
    }
}

private final class HistoryTransport: AppTransport {
    private let lock = NSLock()
    private var artifacts: [[String: Any]]
    private var clears = 0
    private var deletes: [String] = []
    private var blockedHistory: DispatchSemaphore?
    let blockedHistoryStarted = DispatchSemaphore(value: 0)
    private var failPartway: Bool
    private var saves = 0
    private var exportDirectory: String?

    init(path: String, width: Int, height: Int, failPartway: Bool,
         kinds: [String] = ["screenshot", "screenshot"], missing: Set<String> = []) {
        self.failPartway = failPartway
        artifacts = kinds.enumerated().map { index, kind in
            ["entry": ["id": "item-\(index)", "kind": kind, "width": width + index, "height": height,
                       "preview_url": "", "full_url": "", "size_bytes": 2_048,
                       "created_at": "2026-09-18T00:00:0\(kinds.count - index)Z"],
             "image_path": path, "preview_path": path, "missing": missing.contains("item-\(index)")]
        }
    }

    func remove(kind: String) {
        lock.lock(); defer { lock.unlock() }
        artifacts.removeAll { ($0["entry"] as? [String: Any])?["kind"] as? String == kind }
    }

    func promote(id: String) {
        lock.lock(); defer { lock.unlock() }
        for index in artifacts.indices {
            guard var entry = artifacts[index]["entry"] as? [String: Any], entry["id"] as? String == id else { continue }
            entry["created_at"] = "2026-09-19T00:00:00Z"; artifacts[index]["entry"] = entry
        }
    }

    var clearCount: Int { lock.lock(); defer { lock.unlock() }; return clears }
    var deletedIDs: [String] { lock.lock(); defer { lock.unlock() }; return deletes }
    var saveCount: Int { lock.lock(); defer { lock.unlock() }; return saves }
    var savedDirectory: String? { lock.lock(); defer { lock.unlock() }; return exportDirectory }

    func blockNextHistoryAfterClear() -> DispatchSemaphore {
        let gate = DispatchSemaphore(value: 0)
        lock.lock(); blockedHistory = gate; lock.unlock()
        return gate
    }

    func request(_ object: [String: Any]) throws -> [String: Any] {
        lock.lock(); defer { lock.unlock() }
        switch object["operation"] as? String {
        case "history":
            if clears > 0, let blockedHistory {
                blockedHistoryStarted.signal()
                _ = blockedHistory.wait(timeout: .now() + 5)
                self.blockedHistory = nil
            }
            return ["kind": "history", "artifacts": artifacts]
        case "displays": return ["kind": "displays", "displays": []]
        case "delete":
            guard let id = object["id"] as? String else { throw AppBridgeError.invalidResponse }
            deletes.append(id)
            artifacts.removeAll { ($0["entry"] as? [String: Any])?["id"] as? String == id }
            return ["kind": "deleted", "id": id]
        case "save_recording":
            guard let directory = object["directory"] as? String,
                  let index = artifacts.firstIndex(where: { ($0["entry"] as? [String: Any])?["id"] as? String == object["id"] as? String }),
                  var entry = artifacts[index]["entry"] as? [String: Any],
                  entry["kind"] as? String == "gif" else { throw AppBridgeError.invalidResponse }
            let path = URL(fileURLWithPath: directory).appendingPathComponent("saved.gif").path
            entry["saved_path"] = path; artifacts[index]["entry"] = entry
            saves += 1; exportDirectory = directory
            return ["kind": "saved", "artifact": artifacts[index], "path": path]
        case "clear_history":
            clears += 1
            artifacts.removeFirst()
            if failPartway { failPartway = false; throw AppBridgeError.backend("fixture deletion failed") }
            artifacts.removeAll()
            return ["kind": "history", "artifacts": artifacts]
        default: throw AppBridgeError.invalidResponse
        }
    }
}
