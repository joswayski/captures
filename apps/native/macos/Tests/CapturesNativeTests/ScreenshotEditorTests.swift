import AppKit
import XCTest
@testable import CapturesNative

final class ScreenshotEditorTests: XCTestCase {
    /// Files Save revealed through editors that use the default Finder reveal.
    private var defaultRevealed: [URL] = []
    private var finderReveal: (([URL]) -> Void)?

    override func setUp() {
        super.setUp()
        // Save reveals every saved file, as shipping does; never open Finder here.
        finderReveal = ScreenshotEditorController.defaultRevealFiles
        ScreenshotEditorController.defaultRevealFiles = { [weak self] urls in
            self?.defaultRevealed.append(contentsOf: urls)
        }
    }

    override func tearDown() {
        if let finderReveal { ScreenshotEditorController.defaultRevealFiles = finderReveal }
        super.tearDown()
    }

    func testLayerPixelsShareBoundedQueueButKeepDrawingAndCancellationOwnershipSeparate() throws {
        _ = NSApplication.shared
        for action in ["drag_move", "rotate", "resize", "curve"] {
            for release in [false, true] {
                let element: [String: Any] = ["kind": "shape", "id": "front",
                    "shape": action == "curve" ? "line" : "rectangle",
                    "x": action == "curve" ? 180.0 : 100.0, "y": action == "curve" ? 150.0 : 80.0,
                    "endX": action == "curve" ? 580.0 : 220.0, "endY": action == "curve" ? 150.0 : 140.0,
                    "controls": [], "locked": false, "visible": true, "opacity": 100.0,
                    "blendMode": "source-over", "style": ["color": "#ff3b5c", "fill": NSNull(), "strokeWidth": 8.0]]
                // Real worker snapshots publish cached selection outlines;
                // document JSON alone is not the host's transform-grip contract.
                // Half the 8px stroke plus 1px selection pad extends each edge by 5px;
                // the horizontal line retains the selection box's 1px minimum height.
                let outline: [[String: Double]] = action == "curve" ? [
                    ["x": 175, "y": 145], ["x": 585, "y": 145],
                    ["x": 585, "y": 156], ["x": 175, "y": 156],
                ] : [
                    ["x": 95, "y": 75], ["x": 225, "y": 75],
                    ["x": 225, "y": 145], ["x": 95, "y": 145],
                ]
                let original = snapshot(id: "shot", layers: [element],
                    extra: ["selection_outlines": ["front": outline],
                            "curve_handles": action == "curve" ? ["front": curveHandlesValue()] : [:]])
                let worker = FakeEditorWorker(snapshot: original)
                worker.deferDrawingPreviews = true
                let controller = fittedController(worker)
                defer { controller.window.orderOut(nil) }
                try showLayers(in: controller.root)
                try table("Screenshot layers", in: controller.root).selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
                let overlay = controller.selectionOverlay
                let image = overlay.presentedImageRect, scale = image.width / 640
                func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint {
                    CGPoint(x: image.minX + x * scale, y: image.minY + y * scale)
                }
                let start: CGPoint, first: CGPoint, last: CGPoint
                switch action {
                case "curve": start = point(380, 150); first = point(380, 230); last = point(400, 240)
                case "resize":
                    let grip = try XCTUnwrap(overlay.resizeHandlePoints.dropFirst(4).first)
                    start = point(grip.x, grip.y)
                    first = point(grip.x + 30, grip.y + 20); last = point(grip.x + 45, grip.y + 25)
                case "rotate":
                    let handle = try XCTUnwrap(NativeEditorRotationHandle(outline: try XCTUnwrap(overlay.selectedOutline),
                        radians: 0, displayScale: scale, canvas: overlay.canvasSize))
                    start = point(handle.handle.x, handle.handle.y); first = point(250, 110); last = point(240, 70)
                default: start = point(160, 110); first = point(170, 120); last = point(195, 130)
                }
                overlay.begin(at: start)
                XCTAssertTrue(worker.drawingPreviews.isEmpty, "press does not render")
                overlay.drag(to: first); overlay.drag(to: last)
                XCTAssertEqual(worker.drawingPreviews.count, 1, "one render in flight")
                XCTAssertTrue(worker.requests.isEmpty)
                XCTAssertEqual(controller.state.snapshot, original)
                worker.completeDrawingPreview()
                XCTAssertTrue(overlay.pixelPreviewVisible, "completed frames remain visible while the latest pointer sample renders")
                XCTAssertNotNil(overlay.workerPreview)
                XCTAssertEqual(worker.drawingPreviews.count, 2, "only the latest pending geometry renders")
                let latest = try XCTUnwrap(worker.drawingPreviews.last)
                XCTAssertEqual(latest["id"] as? String, "front")
                XCTAssertEqual((latest["edit"] as? [String: Any])?["action"] as? String, action)
                controller.drawOverlay.cancelGesture()
                XCTAssertTrue(overlay.pixelPreviewVisible, "inactive drawing cleanup retains layer pixels")
                XCTAssertNotNil(overlay.workerPreview, "inactive drawing cleanup retains matching geometry")
                if release {
                    overlay.end(at: last)
                    XCTAssertEqual(worker.requests.count, 1)
                    XCTAssertEqual(try JSONSerialization.data(withJSONObject: worker.requests[0], options: .sortedKeys),
                        try JSONSerialization.data(withJSONObject: latest, options: .sortedKeys))
                } else { overlay.cancelGesture() }
                worker.completeDrawingPreview()
                XCTAssertFalse(overlay.pixelPreviewVisible, "late pixels cannot overwrite a released/cancelled gesture")
                XCTAssertNil(overlay.workerPreview, "late geometry cannot overwrite a released/cancelled gesture")
                XCTAssertEqual(worker.drawingPreviews.count, 2)
                XCTAssertEqual(controller.state.snapshot, original)
            }
        }
    }

    func testMeasuredTextPickingAndTransformOutlinesFollowWorkerFrames() throws {
        _ = NSApplication.shared
        var text = textLayer(id: "text", text: "WWW iii WWW iii")
        text["width"] = 120.0; text["autoWidth"] = false
        text["blendMode"] = "source-over" // This fixture crosses the Rust document ABI.
        let outline: [[String: Double]] = [
            ["x": 16, "y": 20], ["x": 144, "y": 20], ["x": 144, "y": 200], ["x": 16, "y": 200],
        ]
        let original = snapshot(id: "shot", layers: [text], extra: [
            "selection_outlines": ["text": outline],
            "text_bounds": ["text": ["x": -4, "y": -4, "width": 128, "height": 180]],
        ])
        let bounds = try XCTUnwrap(original.textBoundsJSON)
        XCTAssertEqual(try NativeEditorHitTesting.hit(documentJSON: original.documentJSON, textBoundsJSON: bounds,
            point: CGPoint(x: 80, y: 180), tolerance: 0), "text", "pick the measured lower lines before selection")
        for action in ["drag_move", "resize", "rotate"] {
            let worker = FakeEditorWorker(snapshot: original)
            worker.deferDrawingPreviews = true
            let controller = fittedController(worker)
            defer { controller.window.orderOut(nil) }
            try showLayers(in: controller.root)
            if action != "drag_move" {
                try table("Screenshot layers", in: controller.root).selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
            }
            let overlay = controller.selectionOverlay
            let image = overlay.presentedImageRect, scale = image.width / 640
            func point(_ p: CGPoint) -> CGPoint { CGPoint(x: image.minX + p.x * scale, y: image.minY + p.y * scale) }
            let start: CGPoint
            if action == "rotate" {
                start = try XCTUnwrap(NativeEditorRotationHandle(outline: try XCTUnwrap(overlay.selectedOutline),
                    radians: 0, displayScale: scale, canvas: overlay.canvasSize)).handle
            } else { start = action == "resize" ? CGPoint(x: 144, y: 200) : CGPoint(x: 80, y: 180) }
            overlay.begin(at: point(start))
            overlay.drag(to: point(CGPoint(x: start.x + 40, y: start.y + 20)))
            XCTAssertEqual((worker.drawingPreviews.last?["edit"] as? [String: Any])?["action"] as? String, action)
            XCTAssertNil(overlay.resizePreview, "text must never use the fontless resize preview")
            let measured = outline.map { ["x": $0["x"]! + 17, "y": $0["y"]! + 29] }
            worker.completeDrawingPreview(geometry: ["selection_outlines": ["text": measured],
                "guides": [["orientation": "vertical", "position": 33.0]]])
            let accepted = try XCTUnwrap(overlay.workerPreview)
            XCTAssertEqual(overlay.displayedOutline, accepted.selectionOutlines["text"])
            XCTAssertEqual(accepted.guides.count, 1)
            overlay.drag(to: point(CGPoint(x: start.x + 60, y: start.y + 35)))
            XCTAssertEqual(overlay.displayedOutline, accepted.selectionOutlines["text"],
                           "new pointer geometry cannot overwrite the last matching worker pixels")
            overlay.cancelGesture()
            worker.completeDrawingPreview(geometry: ["selection_outlines": ["text": measured], "guides": []])
            XCTAssertNil(overlay.workerPreview)
            XCTAssertFalse(overlay.pixelPreviewVisible)
            XCTAssertEqual(controller.state.snapshot, original)
        }
    }

    func testDrawingPixelsCoalesceAndRejectResultsAfterCancellationCommitAndClose() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot")
        let worker = FakeEditorWorker(snapshot: original)
        worker.deferDrawingPreviews = true
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let overlay = controller.drawOverlay
        let image = overlay.presentedImageRect
        let start = NSPoint(x: image.minX + 40, y: image.minY + 30)
        let middle = NSPoint(x: start.x + 70, y: start.y + 20)
        let end = NSPoint(x: start.x + 110, y: start.y + 60)
        overlay.begin(at: start); overlay.drag(to: middle); overlay.drag(to: end)
        XCTAssertEqual(worker.drawingPreviews.count, 1, "one render in flight")
        worker.completeDrawingPreview()
        XCTAssertTrue(overlay.pixelPreviewVisible, "continuous pointer input must not starve completed frames")
        XCTAssertEqual(worker.drawingPreviews.count, 2, "replace intermediate pointer geometry")
        let pendingEnd = try XCTUnwrap(worker.drawingPreviews.last?["end"] as? [String: CGFloat])
        XCTAssertEqual(pendingEnd["x"], overlay.canvasPoint(for: end).x)
        XCTAssertEqual(pendingEnd["y"], overlay.canvasPoint(for: end).y)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty && worker.encodes.isEmpty)
        overlay.cancelGesture(); overlay.begin(at: middle); overlay.drag(to: end)
        worker.completeDrawingPreview()
        XCTAssertFalse(overlay.pixelPreviewVisible, "old gesture cannot paint over a new one")
        XCTAssertEqual(worker.drawingPreviews.count, 3)
        worker.completeDrawingPreview()
        XCTAssertTrue(overlay.pixelPreviewVisible)
        XCTAssertEqual(worker.drawingPreviews.count, 3, "static gesture does not render repeatedly")
        overlay.drag(to: NSPoint(x: end.x + 7, y: end.y - 9))
        overlay.end(at: end)
        XCTAssertFalse(overlay.pixelPreviewVisible)
        XCTAssertEqual(worker.requests.count, 1, "only release commits")
        worker.completeDrawingPreview()
        XCTAssertFalse(overlay.pixelPreviewVisible, "late preview cannot replace committed pixels")
        overlay.begin(at: start); overlay.drag(to: end)
        XCTAssertTrue(controller.prepareForTermination())
        worker.completeDrawingPreview()
        XCTAssertFalse(overlay.pixelPreviewVisible, "closed editor rejects a late frame")
        XCTAssertFalse(controller.window.isVisible)
    }

    func testFreshAndRestoredEditorsStartWithoutSelectingALayer() throws {
        _ = NSApplication.shared
        for draft in [false, true] {
            let image = layer(id: "base", name: "Base", x: 0, y: 0,
                              visible: true, locked: false, opacity: 100)
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", draft: draft, layers: [image]))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            let layers = try table("Screenshot layers", in: controller.root)
            XCTAssertEqual(try segmented("Editor section", in: controller.root).selectedSegment, 1,
                           "Select is the initial tool")
            XCTAssertTrue(controller.window.firstResponder === controller.selectionOverlay,
                          "opening must give document keys to the canvas, not the inspector divider")
            XCTAssertEqual(layers.selectedRow, -1)
            XCTAssertNil(controller.selectionOverlay.selectedLayerID)
            layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
            XCTAssertEqual(controller.selectionOverlay.selectedLayerID, "base")
            XCTAssertTrue(worker.requests.isEmpty, "selection is UI state, not a document edit")
        }
    }

    func testOpenEditorTakesANewThemeInPlace() throws {
        _ = NSApplication.shared
        // Shipping re-themes every open window on `settings-changed`: an editor
        // restyled in place draws exactly like one opened in the new theme.
        func open(_ theme: String) throws -> ScreenshotEditorController {
            let base = layer(id: "base", name: "Base", x: 0, y: 0, visible: true, locked: false, opacity: 100)
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, layers: [
                base, shapeLayer(id: "shape", x: 30, y: 30), textLayer(id: "text", text: "Hello")]))
            let controller = ScreenshotEditorController(tokens: Tokens.variants[theme]!, worker: worker,
                                                        writeClipboard: { _ in true })
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.window.setContentSize(NSSize(width: 1200, height: 760))
            controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
            try table("Screenshot layers", in: controller.root)
                .selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
            controller.toggleLayerMenu(id: "shape")
            RunLoop.current.run(until: Date().addingTimeInterval(0.6))
            return controller
        }
        let restyled = try open("light-mustard")
        defer { restyled.window.orderOut(nil) }
        restyled.restyle(Tokens.variants["dark-cobalt"]!)
        let fresh = try open("dark-cobalt")
        defer { fresh.window.orderOut(nil) }
        // The filename carries the second each editor opened.
        let filename = try XCTUnwrap(descendants(in: fresh.root).first { $0 is EditorFilenameBox })
        XCTAssertEqual(try differingPixels(restyled.root, fresh.root,
                                           excluding: filename.convert(filename.bounds, to: fresh.root)), 0)
        try render(restyled.root, name: "screenshot-editor-restyled-dark-cobalt")
    }

    func testToolRailSelectionMenuFocusBusyGatesAndMinimumLayout() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let base = layer(id: "base", name: "Base", x: 0, y: 0,
                             visible: true, locked: true, opacity: 100)
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [base]))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: worker, writeClipboard: { _ in true })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
            let labels = ["Select & move (V)", "Crop (C)", "Text (T)", "Shapes", "Arrow (A)", "Freehand (P)", "Eraser (B)"]
            let rail = try labels.map { label in
                try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
                    .first { $0.accessibilityLabel() == label })
            }
            XCTAssertEqual(rail.map { $0.frame.minY }, rail.map { $0.frame.minY }.sorted())
            for button in rail {
                XCTAssertTrue(controller.root.bounds.contains(button.frame))
                XCTAssertFalse(button.isHidden)
                XCTAssertTrue(button.isEnabled)
                XCTAssertEqual(button.frame.size, NSSize(width: 38, height: 38))
                if button.accessibilityLabel() == "Shapes" {
                    XCTAssertEqual(button.toolTip, "Shapes · Rectangle (R)", "shipping names the current shape")
                } else {
                    XCTAssertEqual(button.toolTip, button.accessibilityLabel())
                }
            }
            // Shipping's glass hover tip shows the label without the shortcut.
            rail[6].highlightChanged?(rail[6], true)
            let tip = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSTextField }
                .first { $0.stringValue == "Eraser" && !$0.isHidden })
            XCTAssertEqual(tip.frame.minX, rail[6].frame.maxX + 10)
            rail[6].highlightChanged?(rail[6], false)
            XCTAssertTrue(tip.isHidden)
            XCTAssertEqual(rail[0].frame.minY, 52 + 8)
            XCTAssertEqual(rail[1].frame.minY - rail[0].frame.minY, 40, "38pt buttons with 2pt gaps")
            let sections = try segmented("Editor section", in: controller.root)
            let layers = try table("Screenshot layers", in: controller.root)
            layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
            rail[0].performClick(nil)
            XCTAssertEqual(controller.selectionOverlay.selectedLayerID, "base", "Select retains selection")
            rail[2].performClick(nil)
            XCTAssertEqual(layers.selectedRow, -1, "Text clears selection")
            XCTAssertNil(controller.selectionOverlay.selectedLayerID)
            XCTAssertEqual(sections.selectedSegment, 2)
            XCTAssertEqual(controller.drawOverlay.shape, .text)
            XCTAssertTrue(controller.window.firstResponder === controller.drawOverlay)
            XCTAssertTrue(rail[2].selected)
            layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
            rail[1].performClick(nil)
            XCTAssertEqual(layers.selectedRow, -1, "Crop clears selection")
            XCTAssertNil(controller.selectionOverlay.selectedLayerID)
            XCTAssertTrue(controller.cropOverlay.croppingEnabled)
            XCTAssertTrue(rail[1].selected)
            rail[0].performClick(nil)
            XCTAssertFalse(controller.cropOverlay.croppingEnabled)
            XCTAssertTrue(controller.selectionOverlay.selectionEnabled)
            XCTAssertTrue(rail[0].selected)
            XCTAssertEqual(rail.filter(\.selected).count, 1)
            // Shipping's three-column Shapes flyout replaces a native menu.
            XCTAssertNil(rail[3].menu)
            let flyout = try XCTUnwrap(controller.shapeFlyout)
            XCTAssertTrue(flyout.isHidden)
            rail[3].performClick(nil)
            XCTAssertFalse(flyout.isHidden, "Shapes opens its flyout")
            XCTAssertTrue(controller.window.firstResponder === flyout.buttons[0].button)
            XCTAssertEqual(flyout.frame.minX, rail[3].frame.maxX + 10)
            // Typed parts keep Xcode 26.6's type checker from timing out.
            let flyoutWidth: CGFloat = 6 + 3 * 44 + 2 * 4 + 6
            let flyoutHeight: CGFloat = 6 + 2 * 44 + 4 + 6
            XCTAssertEqual(flyout.frame.size, NSSize(width: flyoutWidth, height: flyoutHeight),
                           "three 44pt columns, --s-2 gaps and --s-3 padding")
            XCTAssertEqual(flyout.buttons.map { $0.button.toolTip ?? "" },
                           ["Rectangle (R)", "Ellipse (O)", "Line (L)", "Triangle", "Diamond (D)", "Star (S)"])
            XCTAssertEqual(flyout.buttons.map { $0.button.frame.size }, Array(repeating: NSSize(width: 44, height: 44), count: 6))
            try render(controller.root, name: "screenshot-editor-shapes-flyout-\(appearance)")
            for (index, shape) in [EditorDrawOverlay.Shape.rectangle, .ellipse, .line, .triangle, .diamond, .star].enumerated() {
                controller.showShapeFlyout(true)
                flyout.buttons[index].button.performClick(nil)
                XCTAssertEqual(controller.drawOverlay.shape, shape)
                XCTAssertTrue(rail[3].selected)
                XCTAssertTrue(flyout.isHidden, "choosing a shape closes the flyout")
                XCTAssertTrue(flyout.buttons[index].button.active)
                XCTAssertEqual(flyout.buttons.filter { $0.button.active }.count, 1)
                XCTAssertTrue(controller.window.firstResponder === rail[3], "choice restores the trigger")
            }
            let editsBeforeNavigation = worker.requests.count
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 125, characters: "\u{f701}"))
            XCTAssertFalse(flyout.isHidden, "arrow opens from the trigger")
            XCTAssertTrue(controller.window.firstResponder === flyout.buttons[5].button, "reopen focuses the current shape")
            let navigation: [(UInt16, String, Int)] = [
                (124, "\u{f703}", 0), (123, "\u{f702}", 5),
                (125, "\u{f701}", 2), (126, "\u{f700}", 5),
                (115, "\u{f729}", 0), (119, "\u{f72b}", 5),
            ]
            for (code, characters, index) in navigation {
                controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: code, characters: characters))
                XCTAssertTrue(controller.window.firstResponder === flyout.buttons[index].button)
                XCTAssertEqual(controller.drawOverlay.shape, .star, "navigation does not choose")
            }
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 115, characters: "\u{f729}"))
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 125, characters: "\u{f701}"))
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 36, characters: "\r"))
            XCTAssertEqual(controller.drawOverlay.shape, .triangle)
            XCTAssertTrue(flyout.isHidden)
            XCTAssertTrue(controller.window.firstResponder === rail[3])
            for code in [UInt16(53), 48] {
                controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 126, characters: "\u{f700}"))
                XCTAssertFalse(flyout.isHidden)
                controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: code, characters: code == 53 ? "\u{1b}" : "\t"))
                XCTAssertTrue(flyout.isHidden)
                XCTAssertTrue(controller.window.firstResponder === rail[3], "dismissal restores the trigger")
            }
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 49, characters: " "))
            XCTAssertFalse(flyout.isHidden, "Space opens from the trigger")
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 49, characters: " "))
            XCTAssertTrue(flyout.isHidden, "Space chooses the focused shape")
            XCTAssertTrue(controller.window.firstResponder === rail[3])
            controller.showShapeFlyout(true)
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 48, characters: "\t", modifiers: .shift))
            XCTAssertTrue(flyout.isHidden)
            XCTAssertTrue(controller.window.firstResponder === rail[3], "Shift+Tab restores the trigger too")
            XCTAssertEqual(worker.requests.count, editsBeforeNavigation, "menu keys do not edit the document")
            for (index, shape) in [(4, EditorDrawOverlay.Shape.arrow), (5, .pen), (6, .wand)] {
                rail[index].performClick(nil)
                XCTAssertEqual(controller.drawOverlay.shape, shape)
                XCTAssertTrue(rail[index].selected)
            }
            try showGeometry(in: controller.root)
            XCTAssertEqual(rail.filter(\.selected), [rail[1]], "shipping's Crop section is the Crop tool")
            XCTAssertTrue(rail.allSatisfy { $0.isEnabled && !$0.isHidden })
            rail[4].performClick(nil)
            try render(controller.root, name: "screenshot-editor-tool-rail-minimum-\(appearance)")
            worker.deferEncodes = true
            try copyButton(in: controller.root).performClick(nil)
            XCTAssertTrue(controller.state.busy)
            // Shipping's Copy greys nothing; disabling the editor for it flashed the window.
            XCTAssertTrue(rail.allSatisfy(\.isEnabled))
            rail[5].performClick(nil)
            XCTAssertEqual(controller.drawOverlay.shape, .pen)
            worker.completePendingEncode()
            XCTAssertTrue(rail.allSatisfy(\.isEnabled))
            worker.failEncode = true
            try copyButton(in: controller.root).performClick(nil)
            XCTAssertEqual(worker.encodes.count, 2)
            XCTAssertTrue(rail.allSatisfy(\.isEnabled))
            try render(controller.root, name: "screenshot-editor-tool-rail-error-\(appearance)")
            XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty)
        }
    }

    func testToolKeysSelectExistingToolsPreserveRepeatsAndCancelUnfinishedGestures() throws {
        _ = NSApplication.shared
        let base = layer(id: "base", name: "Base", x: 0, y: 0,
                         visible: true, locked: true, opacity: 100)
        let original = snapshot(id: "shot", unsaved: true, draft: true, layers: [base])
        let worker = FakeEditorWorker(snapshot: original)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        controller.window.makeFirstResponder(nil)
        let sections = try segmented("Editor section", in: controller.root)
        let layers = try table("Screenshot layers", in: controller.root)
        for (key, shape) in [("T", EditorDrawOverlay.Shape.text), ("r", .rectangle),
                             ("o", .ellipse), ("l", .line), ("d", .diamond), ("s", .star),
                             ("a", .arrow), ("p", .pen), ("b", .wand)] {
            layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
            controller.window.makeFirstResponder(nil)
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: key))
            XCTAssertEqual(sections.selectedSegment, 2)
            XCTAssertEqual(controller.drawOverlay.shape, shape)
            XCTAssertTrue(controller.drawOverlay.drawingEnabled)
            XCTAssertEqual(layers.selectedRow, -1, "\(key) clears selection")
            XCTAssertNil(controller.selectionOverlay.selectedLayerID)
        }
        // The rail alone picks tools; Eraser offers shipping's mode group.
        XCTAssertFalse(descendants(in: controller.root).contains {
            ($0 as? NSPopUpButton)?.accessibilityLabel() == "Drawing tool"
        }, "no duplicate tool picker")
        let eraser = try segmented("Eraser mode", in: controller.root)
        XCTAssertFalse(eraser.isHidden)
        for (index, mode) in [(1, EditorDrawOverlay.Shape.erase), (2, .restore)] {
            eraser.selectedSegment = index; _ = eraser.sendAction(eraser.action, to: eraser.target)
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: "p"))
            XCTAssertTrue(eraser.isHidden, "only Eraser shows its modes")
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: "b"))
            XCTAssertEqual(controller.drawOverlay.shape, mode, "B recalls the previous background-removal mode")
            XCTAssertEqual(eraser.selectedSegment, index)
        }
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: "r"))
        let image = controller.presentedImageRect
        controller.drawOverlay.begin(at: NSPoint(x: image.minX + 40, y: image.minY + 50))
        let start = controller.drawOverlay.startPoint
        XCTAssertNotNil(start)
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: "r"))
        XCTAssertEqual(controller.drawOverlay.startPoint, start, "same tool does not cancel a gesture")
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: "c"))
        XCTAssertNil(controller.drawOverlay.startPoint)
        XCTAssertEqual(sections.selectedSegment, 0)
        XCTAssertTrue(controller.cropOverlay.croppingEnabled)
        XCTAssertNil(controller.cropSelection, "the Crop tool starts without a selection, like shipping")
        controller.cropOverlay.begin(at: NSPoint(x: image.minX + 40, y: image.minY + 50))
        controller.cropOverlay.end(at: NSPoint(x: image.minX + 180, y: image.minY + 120))
        let candidate = try XCTUnwrap(controller.cropSelection)
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: "c"))
        XCTAssertTrue(controller.cropOverlay.croppingEnabled)
        XCTAssertEqual(controller.cropSelection, candidate, "repeating the tool key keeps the selection")
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 0, characters: "v"))
        XCTAssertEqual(sections.selectedSegment, 1)
        XCTAssertFalse(controller.cropOverlay.croppingEnabled)
        XCTAssertNil(controller.cropSelection, "switching tools cancels, not applies, crop")
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty && worker.encodes.isEmpty && worker.saves.isEmpty)
    }

    func testToolKeysRespectFieldsControlsModifiersAndPendingWork() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!,
            worker: worker, writeClipboard: { _ in true })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showGeometry(in: controller.root)
        let sections = try segmented("Editor section", in: controller.root)
        let canvasWidth = try field("Canvas width", in: controller.root)
        XCTAssertTrue(controller.window.makeFirstResponder(canvasWidth))
        let pen = try keyEvent(window: controller.window, keyCode: 35, characters: "p")
        XCTAssertFalse(controller.window.performKeyEquivalent(with: pen))
        XCTAssertEqual(sections.selectedSegment, 0)
        try showDraw(in: controller.root)
        XCTAssertTrue(controller.window.makeFirstResponder(sections))
        XCTAssertFalse(controller.window.performKeyEquivalent(with: pen))
        controller.window.makeFirstResponder(nil)
        for flags in [NSEvent.ModifierFlags.command, .control, .option] {
            let event = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
                timestamp: 0, windowNumber: controller.window.windowNumber, context: nil,
                characters: "p", charactersIgnoringModifiers: "p", isARepeat: false, keyCode: 35))
            _ = controller.window.performKeyEquivalent(with: event)
            XCTAssertEqual(controller.drawOverlay.shape, .rectangle)
        }
        worker.deferEncodes = true
        try copyButton(in: controller.root).performClick(nil)
        XCTAssertTrue(controller.state.busy)
        // Tool keys follow the tool rail, which Copy leaves enabled.
        XCTAssertTrue(controller.window.performKeyEquivalent(with: pen))
        XCTAssertEqual(controller.drawOverlay.shape, .pen)
        worker.completePendingEncode()
        XCTAssertEqual(controller.drawOverlay.shape, .pen)
        XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty)
        XCTAssertEqual(worker.encodes.count, 1)
    }

    func testInspectorDividerKeyboardWidthAccessibilityAndResetBreakpoints() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", unsaved: true, canRedo: true)
        let worker = FakeEditorWorker(snapshot: original)
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        let divider = try XCTUnwrap(descendants(in: controller.root)
            .first { $0.accessibilityLabel() == "Resize properties panel" })
        let panel = try XCTUnwrap(descendants(in: controller.root)
            .first { $0.accessibilityLabel() == "Layer controls" })
        controller.window.setContentSize(NSSize(width: 1200, height: 600))
        controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
        XCTAssertTrue(divider.acceptsFirstResponder)
        XCTAssertTrue(controller.window.makeFirstResponder(divider))
        XCTAssertEqual(divider.focusRingType, .exterior)
        XCTAssertEqual(divider.focusRingMaskBounds, divider.bounds)
        XCTAssertEqual(divider.accessibilityRole(), .splitter)
        XCTAssertEqual(divider.accessibilityOrientation(), .vertical)
        XCTAssertEqual((divider.accessibilityMinValue() as? NSNumber)?.intValue, 280)
        XCTAssertEqual((divider.accessibilityMaxValue() as? NSNumber)?.intValue, 480)

        func press(_ code: UInt16, _ characters: String, width: CGFloat,
                   shift: Bool = false, file: StaticString = #filePath, line: UInt = #line) throws {
            let frame = controller.window.frame
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: code,
                characters: characters, modifiers: shift ? .shift : []))
            XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, width, file: file, line: line)
            XCTAssertEqual(panel.frame.width + 12, width, file: file, line: line)
            XCTAssertEqual((divider.accessibilityValue() as? NSNumber)?.doubleValue,
                           Double(width), file: file, line: line)
            XCTAssertEqual(divider.accessibilityValueDescription(), "\(Int(width)) pixels wide", file: file, line: line)
            XCTAssertEqual(controller.window.frame, frame, file: file, line: line)
            XCTAssertTrue(controller.window.firstResponder === divider, file: file, line: line)
        }
        // The unset preference follows the widened window (shipping's null
        // `preferredSidebarWidth`), so the first step starts from 320.
        try press(123, "\u{f702}", width: 330)
        try press(123, "\u{f702}", width: 370, shift: true)
        try press(124, "\u{f703}", width: 360)
        try press(124, "\u{f703}", width: 320, shift: true)
        try press(115, "\u{f729}", width: 280)
        try press(124, "\u{f703}", width: 280)
        try press(119, "\u{f72b}", width: 480)
        try press(123, "\u{f702}", width: 480, shift: true)
        try press(115, "\u{f729}", width: 280)
        try press(36, "\r", width: 320)
        try press(119, "\u{f72b}", width: 480)
        try press(76, "\u{3}", width: 320)
        for (windowWidth, resetWidth) in [(1040.0, 280.0), (1041.0, 320.0)] {
            controller.window.setContentSize(NSSize(width: windowWidth, height: 600))
            controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
            XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, CGFloat(resetWidth),
                           "a reset width follows the window without another Enter")
            try press(36, "\r", width: CGFloat(resetWidth))
        }
        XCTAssertTrue(divider.accessibilityPerformIncrement())
        XCTAssertEqual((divider.accessibilityValue() as? NSNumber)?.intValue, 330)
        XCTAssertTrue(divider.accessibilityPerformDecrement())
        XCTAssertEqual((divider.accessibilityValue() as? NSNumber)?.intValue, 320)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty && worker.encodes.isEmpty)
    }

    func testInspectorDividerNarrowBoundsRetainPreferenceUntilExplicitResize() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        let divider = try XCTUnwrap(descendants(in: controller.root)
            .first { $0.accessibilityLabel() == "Resize properties panel" })
        XCTAssertTrue(controller.window.makeFirstResponder(divider))
        func windowWidth(_ width: CGFloat, inspector: CGFloat, maximum: Int) {
            controller.window.setContentSize(NSSize(width: width, height: 600))
            controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
            XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, inspector)
            XCTAssertEqual((divider.accessibilityValue() as? NSNumber)?.doubleValue, Double(inspector))
            XCTAssertEqual((divider.accessibilityMaxValue() as? NSNumber)?.intValue, maximum)
        }
        let end = try keyEvent(window: controller.window, keyCode: 119, characters: "\u{f72b}")
        controller.window.sendEvent(end)
        windowWidth(1200, inspector: 480, maximum: 480)
        windowWidth(860, inspector: 444, maximum: 444)
        windowWidth(1200, inspector: 480, maximum: 480)
        windowWidth(860, inspector: 444, maximum: 444)
        let frame = controller.window.frame
        controller.window.sendEvent(end)
        XCTAssertEqual(controller.window.frame, frame)
        windowWidth(1200, inspector: 444, maximum: 480) // End uses today's constrained max, not 480.
        windowWidth(860, inspector: 444, maximum: 444)
        let left = try keyEvent(window: controller.window, keyCode: 123, characters: "\u{f702}", modifiers: .shift)
        for _ in 0..<3 { controller.window.sendEvent(left) }
        XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, 444)
        windowWidth(1200, inspector: 444, maximum: 480)
        windowWidth(860, inspector: 444, maximum: 444)
        XCTAssertTrue(divider.accessibilityPerformIncrement())
        windowWidth(1200, inspector: 444, maximum: 480)
        windowWidth(860, inspector: 444, maximum: 444)
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 124, characters: "\u{f703}"))
        XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, 434, "steps start at actual, not preferred width")
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 115, characters: "\u{f729}"))
        XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, 280)
        controller.window.sendEvent(end)
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 36, characters: "\r"))
        XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, 280)
        XCTAssertEqual(controller.window.frame, frame)
        XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty && worker.encodes.isEmpty)
    }

    func testFocusedInspectorDividerOwnsDocumentKeysButAllowsTabTraversal() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", unsaved: true, canRedo: true, layers: [
            layer(id: "front", name: "Front", x: 8, y: 21, visible: true, locked: false, opacity: 100),
        ])
        let worker = FakeEditorWorker(snapshot: original)
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        try showLayers(in: controller.root)
        let divider = try XCTUnwrap(descendants(in: controller.root)
            .first { $0.accessibilityLabel() == "Resize properties panel" })
        XCTAssertTrue(controller.keyViewOrder.contains { $0 === divider })
        let previous = try XCTUnwrap(divider.previousValidKeyView)
        XCTAssertTrue(controller.window.makeFirstResponder(previous))
        controller.window.selectNextKeyView(nil)
        XCTAssertTrue(controller.window.firstResponder === divider, "the real key loop reaches the divider")
        let frame = controller.window.frame
        let viewport = controller.viewport
        let events: [(UInt16, String, NSEvent.ModifierFlags)] = [
            (123, "\u{f702}", []), (124, "\u{f703}", []),
            (125, "\u{f701}", []), (126, "\u{f700}", .shift),
            (51, "\u{7f}", []), (117, "\u{f728}", []), (53, "\u{1b}", []),
            (35, "p", []), (2, "d", .command), (6, "z", .command), (6, "z", [.command, .shift]),
            (8, "c", .command), (9, "v", .command), (24, "+", .command), (27, "-", .command),
        ]
        for (code, characters, modifiers) in events {
            let event = try keyEvent(window: controller.window, keyCode: code, characters: characters, modifiers: modifiers)
            XCTAssertTrue(controller.window.performKeyEquivalent(with: event))
            controller.window.sendEvent(event)
        }
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, "front")
        XCTAssertEqual(try segmented("Editor section", in: controller.root).selectedSegment, 1)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertEqual(controller.viewport, viewport)
        XCTAssertEqual(controller.window.frame, frame)
        XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty && worker.encodes.isEmpty)

        for modifiers in [NSEvent.ModifierFlags(), .shift] {
            XCTAssertTrue(controller.window.makeFirstResponder(divider))
            let tab = try keyEvent(window: controller.window, keyCode: 48, characters: "\t", modifiers: modifiers)
            XCTAssertFalse(controller.window.performKeyEquivalent(with: tab))
            controller.window.sendEvent(tab)
            XCTAssertFalse(controller.window.firstResponder === divider, "Tab and Shift-Tab must leave the divider")
        }
    }

    func testInspectorPointerResizeAndDoubleClickPreserveFieldAndInlineTextFocus() throws {
        _ = NSApplication.shared
        for inline in [false, true] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
            worker.response = { request in
                guard ["begin_text_input", "update_text_input"].contains(request["operation"] as? String ?? "")
                    else { return nil }
                return self.snapshot(id: "shot",
                    layers: [self.textLayer(id: "fresh", text: request["text"] as? String ?? "")],
                    activeTextInput: ["input_id": request["input_id"] as! String,
                                      "layer_id": "fresh", "is_new": true])
            }
            let controller = fittedController(worker)
            defer { controller.window.orderOut(nil) }
            let editor: NSTextView
            if inline {
                try button("Text (T)", in: controller.root).performClick(nil)
                let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
                controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
                try typeInline("Uncommitted text", in: controller)
                editor = try textView("Edit text on canvas", in: controller.root)
            } else {
                try showGeometry(in: controller.root)
                XCTAssertTrue(controller.window.makeFirstResponder(try field("Canvas width", in: controller.root)))
                editor = try XCTUnwrap(controller.window.firstResponder as? NSTextView)
            }
            editor.setSelectedRange(NSRange(location: 1, length: 2))
            let text = editor.string, selection = editor.selectedRange()
            let original = controller.state.snapshot, requests = worker.requests.count
            let frame = controller.window.frame
            let divider = try XCTUnwrap(descendants(in: controller.root)
                .first { $0.accessibilityLabel() == "Resize properties panel" })
            let start = divider.convert(NSPoint(x: divider.bounds.midX, y: divider.bounds.midY), to: nil)
            func mouse(_ type: NSEvent.EventType, point: NSPoint, clicks: Int = 1) throws -> NSEvent {
                try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [], timestamp: 0,
                    windowNumber: controller.window.windowNumber, context: nil, eventNumber: 0,
                    clickCount: clicks, pressure: 1))
            }
            controller.window.sendEvent(try mouse(.leftMouseDown, point: start))
            XCTAssertTrue(controller.window.firstResponder === editor, "mouse down must not blur text even briefly")
            let dragged = NSPoint(x: start.x - 40.5, y: start.y)
            controller.window.sendEvent(try mouse(.leftMouseDragged, point: dragged))
            XCTAssertTrue(controller.window.firstResponder === editor)
            controller.window.sendEvent(try mouse(.leftMouseUp, point: dragged))
            XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, 320.5)
            XCTAssertEqual(divider.accessibilityValueDescription(), "320.5 pixels wide")
            controller.window.sendEvent(try mouse(.leftMouseDown, point: dragged, clicks: 2))
            XCTAssertTrue(controller.window.firstResponder === editor)
            controller.window.sendEvent(try mouse(.leftMouseUp, point: dragged, clicks: 2))
            XCTAssertEqual(controller.root.bounds.width - divider.frame.midX, 280)
            RunLoop.current.run(until: Date(timeIntervalSinceNow: 0.02)) // Flush any accidental inline blur callback.
            XCTAssertTrue(controller.window.firstResponder === editor)
            XCTAssertEqual(editor.string, text)
            XCTAssertEqual(editor.selectedRange(), selection)
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertEqual(worker.requests.count, requests, "resizing must not finish an inline text transaction")
            XCTAssertEqual(controller.window.frame, frame)
            XCTAssertTrue(worker.saves.isEmpty && worker.encodes.isEmpty)
        }
    }

    func testArrowNudgesKeepTypingLocksAndOneAcceptedCommand() throws {
        _ = NSApplication.shared
        let hidden = layer(id: "hidden", name: "Hidden", x: 8, y: 21,
                           visible: false, locked: false, opacity: 60)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [hidden]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        func arrow(_ code: UInt16, shift: Bool = false) throws -> NSEvent {
            let characters = [123: "\u{f702}", 124: "\u{f703}", 125: "\u{f701}", 126: "\u{f700}"][Int(code)]!
            return try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
                modifierFlags: shift ? .shift : [], timestamp: 0,
                windowNumber: controller.window.windowNumber, context: nil,
                characters: characters, charactersIgnoringModifiers: characters, isARepeat: true, keyCode: code))
        }
        XCTAssertTrue(controller.window.makeFirstResponder(try field("Shift rotation snap", in: controller.root)))
        controller.window.sendEvent(try arrow(123))
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertTrue(controller.window.makeFirstResponder(try table("Screenshot layers", in: controller.root)))
        controller.window.sendEvent(try arrow(126))
        XCTAssertTrue(worker.requests.isEmpty, "table navigation must not move document content")
        XCTAssertTrue(controller.window.makeFirstResponder(try button("Add image layer", in: controller.root)))
        worker.deferRequests = true
        let cases: [(UInt16, Bool, Double, Double)] = [
            (123, false, -1, 0), (124, true, 10, 0), (126, true, 0, -10), (125, false, 0, 1),
        ]
        for (index, item) in cases.enumerated() {
            controller.window.sendEvent(try arrow(item.0, shift: item.1))
            controller.window.sendEvent(try arrow(item.0, shift: item.1))
            XCTAssertEqual(worker.requests.count, index + 1, "busy repeats cannot queue movement")
            XCTAssertEqual(worker.requests.last?["id"] as? String, "hidden")
            let edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
            XCTAssertEqual(edit["action"] as? String, "translate", "keyboard movement must not snap or expand")
            XCTAssertEqual(edit["delta_x"] as? Double, item.2)
            XCTAssertEqual(edit["delta_y"] as? Double, item.3)
            let result = index == 3
                ? layer(id: "hidden", name: "Hidden", x: 8, y: 21, visible: false, locked: true, opacity: 60)
                : hidden
            worker.completePending(with: snapshot(id: "shot", layers: [result]))
        }
        controller.window.sendEvent(try arrow(123, shift: true))
        XCTAssertEqual(worker.requests.count, 4, "locked selection cannot be nudged")
    }

    func testEscapePreservesFieldAndFlyoutOwnershipThenClearsLayerTargetsWithoutEditing() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", layers: [layer(id: "front", name: "Front", x: 8, y: 21,
            visible: true, locked: false, opacity: 60)])
        let worker = FakeEditorWorker(snapshot: original)
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        try showLayers(in: controller.root)
        let layers = try table("Screenshot layers", in: controller.root)
        layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        let escape = try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}")
        XCTAssertTrue(controller.window.makeFirstResponder(try field("Shift rotation snap", in: controller.root)))
        XCTAssertFalse(controller.window.performKeyEquivalent(with: escape), "the field owns Escape")
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, "front")
        controller.window.makeFirstResponder(nil)
        controller.showShapeFlyout(true)
        controller.window.sendEvent(escape)
        XCTAssertTrue(controller.shapeFlyout.isHidden)
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, "front", "closing a flyout is not canvas Escape")
        controller.window.sendEvent(escape)
        XCTAssertNil(controller.selectionOverlay.selectedLayerID)
        XCTAssertEqual(layers.selectedRow, -1)
        XCTAssertTrue(controller.selectionOverlay.selectionEnabled, "Escape does not change tools")
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 51, characters: "\u{7f}"))
        controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 124, characters: "\u{f703}"))
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty)
    }

    func testLayerShortcutsRespectTypingLocksAcceptedSelectionAndBusyCommands() throws {
        _ = NSApplication.shared
        let original = layer(id: "original", name: "Original", x: 8, y: 21,
                             visible: false, locked: true, opacity: 60)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        func event(_ key: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags = []) throws -> NSEvent {
            try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers,
                timestamp: 0, windowNumber: controller.window.windowNumber, context: nil,
                characters: key, charactersIgnoringModifiers: key, isARepeat: true, keyCode: code))
        }
        let nameField = try field("Shift rotation snap", in: controller.root)
        XCTAssertTrue(controller.window.makeFirstResponder(nameField))
        _ = controller.window.performKeyEquivalent(with: try event("d", 2, .command))
        controller.window.sendEvent(try event("\u{7f}", 51))
        XCTAssertTrue(worker.requests.isEmpty, "typing/deletion must stay in the field")
        let duplicate = try button("Add image layer", in: controller.root)
        XCTAssertTrue(controller.window.makeFirstResponder(duplicate))
        controller.window.sendEvent(try event("\u{7f}", 51))
        controller.window.sendEvent(try event("\u{f728}", 117))
        XCTAssertTrue(worker.requests.isEmpty, "locked layers cannot be deleted with either key")
        worker.deferRequests = true
        XCTAssertTrue(controller.window.performKeyEquivalent(with: try event("d", 2, .control)))
        XCTAssertEqual(worker.requests.count, 1)
        XCTAssertEqual(worker.requests[0]["id"] as? String, "original")
        let edit = try XCTUnwrap(worker.requests[0]["edit"] as? [String: Any])
        XCTAssertEqual(edit["action"] as? String, "duplicate")
        let newID = try XCTUnwrap(edit["new_id"] as? String)
        XCTAssertNotNil(UUID(uuidString: newID))
        XCTAssertNotEqual(newID, "original")
        _ = controller.window.performKeyEquivalent(with: try event("d", 2, .command))
        controller.window.sendEvent(try event("\u{7f}", 51))
        XCTAssertEqual(worker.requests.count, 1, "busy shortcuts cannot queue commands")
        let copy = layer(id: newID, name: "Copy", x: 32, y: 45, visible: true, locked: false, opacity: 60)
        worker.completePending(with: snapshot(id: "shot", unsaved: true, layers: [original, copy]))
        XCTAssertTrue(controller.window.makeFirstResponder(nameField))
        controller.window.sendEvent(try event("\u{7f}", 51))
        _ = controller.window.performKeyEquivalent(with: try event("d", 2, .command))
        XCTAssertEqual(worker.requests.count, 1, "typing must protect an unlocked selection too")
        XCTAssertTrue(controller.window.makeFirstResponder(duplicate))
        controller.window.sendEvent(try event("\u{f728}", 117))
        XCTAssertEqual(worker.requests.count, 2)
        XCTAssertEqual(worker.requests.last?["id"] as? String, newID, "accepted copy becomes selected")
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["action"] as? String, "delete")
        worker.completePending(with: snapshot(id: "shot", unsaved: true, layers: [original]))
        worker.deferRequests = false; worker.failLayerAction = "duplicate"
        _ = controller.window.performKeyEquivalent(with: try event("d", 2, .command))
        XCTAssertEqual(worker.requests.count, 3)
        XCTAssertEqual(try selectedLayerName(in: controller), "Original",
                       "failed duplication preserves the original selection")
        controller.window.sendEvent(try event("\u{7f}", 51))
        XCTAssertEqual(worker.requests.count, 3, "fallback selection is still locked")
    }

    func testHistoryShortcutsUseAcceptedCommandsAndLeaveFieldUndoAlone() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        func event(_ modifiers: NSEvent.ModifierFlags) throws -> NSEvent {
            try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers,
                timestamp: 0, windowNumber: controller.window.windowNumber, context: nil,
                characters: "z", charactersIgnoringModifiers: "z", isARepeat: true, keyCode: 6))
        }
        let undo = try button("Undo", in: controller.root)
        let redo = try button("Redo", in: controller.root)
        XCTAssertTrue(undo.keyEquivalent.isEmpty && redo.keyEquivalent.isEmpty)
        let field = try field("Canvas width", in: controller.root)
        XCTAssertTrue(controller.window.makeFirstResponder(field))
        _ = controller.window.performKeyEquivalent(with: try event(.command))
        _ = controller.window.performKeyEquivalent(with: try event([.control, .shift]))
        XCTAssertTrue(worker.requests.isEmpty, "field editors must not dispatch document history")

        // Document history also works from a focused header button.
        controller.window.makeFirstResponder(try button("Add images", in: controller.root))
        worker.deferRequests = true
        XCTAssertTrue(controller.window.performKeyEquivalent(with: try event(.control)))
        XCTAssertEqual(worker.requests.map { $0["operation"] as? String }, ["undo"])
        XCTAssertTrue(controller.state.busy)
        _ = controller.window.performKeyEquivalent(with: try event(.command))
        _ = controller.window.performKeyEquivalent(with: try event([.command, .shift]))
        XCTAssertEqual(worker.requests.count, 1, "repeats do not queue behind accepted work")
        worker.completePending(with: snapshot(id: "shot", canRedo: true))
        XCTAssertTrue(controller.window.performKeyEquivalent(with: try event([.command, .shift])))
        XCTAssertEqual(worker.requests.map { $0["operation"] as? String }, ["undo", "redo"])
        worker.completePending(with: snapshot(id: "shot"))
        _ = controller.window.performKeyEquivalent(with: try event(.command))
        _ = controller.window.performKeyEquivalent(with: try event([.control, .shift]))
        XCTAssertEqual(worker.requests.count, 2, "disabled history actions stay disabled")
    }

    func testCanvasSizeSteppersCommitOneResizeLikeShipping() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 640, height: 360))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        controller.window.setContentSize(NSSize(width: 1400, height: 800))
        controller.root.layoutSubtreeIfNeeded()
        let width = try XCTUnwrap(try field("Canvas width", in: controller.root) as? TokenNumberField)
        let height = try XCTUnwrap(try field("Canvas height", in: controller.root) as? TokenNumberField)
        // Shipping compact `NumberInput`: 74 x 28 with a 22 pt stepper column.
        XCTAssertEqual(width.frame.size, NSSize(width: 74, height: 28))
        XCTAssertEqual(width.increaseHalf.frame.width, 22)
        XCTAssertFalse(width.increaseHalf.isHidden)
        XCTAssertEqual(width.increaseHalf.accessibilityLabel(), "Increase Canvas width")
        // Shipping steps call onTextChange and onCommit: one resize per press.
        // The fake worker answers with the resized document.
        worker.snapshot = snapshot(id: "shot", width: 641, height: 360)
        XCTAssertTrue(width.increaseHalf.accessibilityPerformPress())
        XCTAssertEqual(worker.requests.count, 1)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "resize_canvas")
        XCTAssertEqual(worker.requests.last?["width"] as? Double, 641)
        XCTAssertEqual(worker.requests.last?["height"] as? Double, 360)
        XCTAssertEqual(width.stringValue, "641")
        XCTAssertTrue(height.decreaseHalf.accessibilityPerformPress())
        XCTAssertEqual(worker.requests.last?["width"] as? Double, 641)
        XCTAssertEqual(worker.requests.last?["height"] as? Double, 359)
        // The 1 pt floor disables Decrease, as shipping's `min={1}` does.
        height.stringValue = "1"
        XCTAssertFalse(height.decreaseHalf.available)
        XCTAssertTrue(height.increaseHalf.available)
    }

    func testZoomSliderUsesSharedLogScaleAndRetainsDocumentAndOutput() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let original = snapshot(id: "shot", width: 160, height: 90, unsaved: true, draft: true)
            let worker = FakeEditorWorker(snapshot: original)
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            let slider = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSSlider }
                .first { $0.accessibilityLabel() == "Canvas zoom" })
            XCTAssertEqual(slider.doubleValue, 0.5902718572045537, accuracy: 1e-12,
                           "Fit uses the small image's actual 100%, not the zero sentinel")
            XCTAssertTrue(slider.isContinuous)
            XCTAssertEqual((slider.accessibilityValue() as? NSNumber)?.doubleValue, 100)
            XCTAssertEqual((slider.accessibilityMinValue() as? NSNumber)?.doubleValue, 5)
            XCTAssertEqual((slider.accessibilityMaxValue() as? NSNumber)?.doubleValue, 800)
            XCTAssertEqual(slider.accessibilityValueDescription(), "Fit (100%)")
            try showComparison(controller, worker)
            for (position, percent) in [(0.0, 5.0), (0.5, 63.2), (0.75, 224.9), (1.0, 800.0)] {
                slider.doubleValue = position
                _ = slider.sendAction(slider.action, to: slider.target)
                XCTAssertEqual(controller.viewport.zoomPercent, percent)
                XCTAssertEqual((slider.accessibilityValue() as? NSNumber)?.doubleValue, percent)
                XCTAssertEqual(controller.state.snapshot, original)
                // Zoom moves the comparison with the canvas without re-encoding.
                XCTAssertNotNil(controller.compareView.afterImage)
                XCTAssertEqual(controller.compareView.mediaRect,
                               controller.compareView.convert(controller.presentedImageRect,
                                                              from: controller.compareView.superview))
                XCTAssertEqual(slider.accessibilityValueDescription(), "\(percent == floor(percent) ? String(Int(percent)) : String(percent))%")
            }
            XCTAssertTrue(worker.requests.isEmpty)
            XCTAssertEqual(worker.compares.count, 1)
            XCTAssertTrue(worker.encodes.isEmpty, "the comparison never occupies the session queue")
            try render(controller.root, name: "screenshot-editor-zoom-slider-maximum-\(appearance)")
            try press("Fit canvas", in: controller.root)
            XCTAssertEqual(controller.viewport, NativeEditorViewport())
            XCTAssertEqual(slider.doubleValue, 0.5902718572045537, accuracy: 1e-12)
            try render(controller.root, name: "screenshot-editor-zoom-slider-fit-\(appearance)")

            XCTAssertTrue(controller.window.makeFirstResponder(slider))
            let steps: [(UInt16, String, Double)] = [
                (124, "\u{f703}", 105.2), (115, "\u{f729}", 5),
                (126, "\u{f700}", 5.3), (125, "\u{f701}", 5),
                (119, "\u{f72b}", 800), (124, "\u{f703}", 800),
                (123, "\u{f702}", 760.4),
            ]
            for (code, characters, expected) in steps {
                controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: code,
                                                        characters: characters))
                XCTAssertEqual(controller.viewport.zoomPercent, expected)
                XCTAssertEqual((slider.accessibilityValue() as? NSNumber)?.doubleValue, expected)
                XCTAssertTrue(controller.window.firstResponder === slider, "zoom keys retain slider focus")
            }
            for (code, characters, expected) in [(UInt16(116), "\u{f72c}", 166.1),
                                                 (UInt16(121), "\u{f72d}", 60.2)] {
                slider.setAccessibilityValue(NSNumber(value: 100))
                controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: code,
                                                        characters: characters))
                XCTAssertEqual(controller.viewport.zoomPercent, expected, "Page keys move 10% of the log track")
            }
            slider.setAccessibilityValue(NSNumber(value: 50))
            XCTAssertEqual(controller.viewport.zoomPercent, 50, "AX values are percentages, not track positions")
            XCTAssertTrue(slider.accessibilityPerformIncrement())
            XCTAssertEqual(controller.viewport.zoomPercent, 52.6)
            XCTAssertTrue(slider.accessibilityPerformDecrement())
            XCTAssertEqual(controller.viewport.zoomPercent, 50)
            for invalid in [Double.nan, Double.infinity, -Double.infinity] {
                slider.setAccessibilityValue(NSNumber(value: invalid))
                XCTAssertEqual(controller.viewport.zoomPercent, 50)
            }
            slider.setAccessibilityValue(NSNumber(value: 900))
            XCTAssertEqual(controller.viewport.zoomPercent, 800)
            XCTAssertFalse(slider.accessibilityPerformIncrement())
            XCTAssertFalse(slider.isAccessibilitySelectorAllowed(NSSelectorFromString("accessibilityPerformIncrement")))
            slider.setAccessibilityValue(NSNumber(value: -10))
            XCTAssertEqual(controller.viewport.zoomPercent, 5)
            XCTAssertFalse(slider.accessibilityPerformDecrement())
            XCTAssertFalse(slider.isAccessibilitySelectorAllowed(NSSelectorFromString("accessibilityPerformDecrement")))
            controller.window.sendEvent(try keyEvent(window: controller.window, keyCode: 48, characters: "\t"))
            XCTAssertFalse(controller.window.firstResponder === slider, "Tab leaves the slider")
            slider.isEnabled = false
            slider.setAccessibilityValue(NSNumber(value: 200))
            XCTAssertFalse(slider.accessibilityPerformIncrement())
            XCTAssertFalse(slider.accessibilityPerformDecrement())
            XCTAssertFalse(slider.isAccessibilitySelectorAllowed(NSSelectorFromString("setAccessibilityValue:")))
            slider.keyDown(with: try keyEvent(window: controller.window, keyCode: 119, characters: "\u{f72b}"))
            XCTAssertEqual(controller.viewport.zoomPercent, 5, "disabled slider ignores all adjustment paths")
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertTrue(worker.requests.isEmpty && worker.encodes.isEmpty)
            XCTAssertEqual(worker.compares.count, 1, "view-only zoom does not re-encode the comparison")
        }
        XCTAssertNil(NativeEditorViewport.sliderZoom(position: .nan))
        XCTAssertNil(NativeEditorViewport.sliderPosition(percent: .infinity))
    }

    func testSaveOverwritesSavedOriginalByDefaultWithoutConfirmation() throws {
        _ = NSApplication.shared
        let folder = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let original = folder.appendingPathComponent("Original shot.png")
        try Data([1]).write(to: original)
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true,
                                                              originalExportPath: original.path))
            worker.exportSaveResult = .success(EditorExportSaved(path: original.path, artifactID: "shot",
                sizeBytes: 321, warning: nil, notice: "Saved changes to the original"))
            var replaced: [String] = [], copies = 0
            var revealed: [URL] = []
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                didSaveCopy: { copies += 1 }, didReplaceOriginal: { replaced.append($0) },
                revealFiles: { revealed.append(contentsOf: $0) })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot", mode: "window"), historyRoot: "/native/History",
                               outputDirectory: "/exports")
            XCTAssertEqual(try field("Saved filename", in: controller.root).stringValue, "Original shot")
            XCTAssertEqual(try field("Save location", in: controller.root).stringValue, folder.path)
            let newFile = try saveAsNewSwitch(in: controller.root)
            XCTAssertFalse(newFile.isHidden); XCTAssertEqual(newFile.state, .off)
            XCTAssertEqual(try button("Save", in: controller.root).toolTip,
                "Save keeps original quality as PNG and overwrites the original.")
            XCTAssertEqual(try popup("Format", in: controller.root).titleOfSelectedItem, ".png")
            try render(controller.root, name: "screenshot-editor-save-overwrite-\(appearance)")
            try button("Save", in: controller.root).performClick(nil)
            XCTAssertNil(controller.window.attachedSheet,
                         "like the shipping editor, Save overwrites without a second step")
            let request = try XCTUnwrap(worker.exportSaves.last)
            let plan = try XCTUnwrap(request["plan"] as? [String: Any])
            XCTAssertEqual(plan["kind"] as? String, "overwrite")
            XCTAssertEqual(plan["artifact_id"] as? String, "shot")
            XCTAssertEqual(plan["path"] as? String, original.path)
            XCTAssertEqual(request["history_root"] as? String, "/native/History")
            XCTAssertEqual(request["mode"] as? String, "window")
            XCTAssertEqual((request["options"] as? [String: Any])?["format"] as? String, "png")
            XCTAssertEqual(replaced, ["shot"]); XCTAssertEqual(copies, 0)
            XCTAssertTrue(labels(in: controller.root).contains("Saved changes to the original"))
            XCTAssertEqual(revealed.map(\.path), [original.path],
                           "like shipping, Save reveals the overwritten file in its folder")
            let reveal = try button("Show in Folder", in: controller.root)
            XCTAssertFalse(reveal.isHidden)
            XCTAssertEqual(controller.lastSavedPath, original.path)
            XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true, "saving never changes the draft")
            XCTAssertTrue(worker.saves.isEmpty && worker.originalSaves.isEmpty)
            try render(controller.root, name: "screenshot-editor-save-overwrite-saved-\(appearance)")
        }
    }

    func testSaveAsNewFileSwitchRenameFolderAndFormatFollowTheSharedModel() throws {
        _ = NSApplication.shared
        let folder = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let original = folder.appendingPathComponent("Shot.png")
        try Data([1]).write(to: original)
        let copyURL = folder.appendingPathComponent("Shot-edited.png")
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, originalExportPath: original.path))
        var replaced: [String] = [], copies = 0
        var revealed: [URL] = []
        let controller = ScreenshotEditorController(
            tokens: Tokens.variants["light-mustard"]!, worker: worker,
            didSaveCopy: { copies += 1 }, didReplaceOriginal: { replaced.append($0) },
            revealFiles: { revealed.append(contentsOf: $0) })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        let filename = try field("Saved filename", in: controller.root)
        let newFile = try saveAsNewSwitch(in: controller.root)
        newFile.state = .on; _ = newFile.sendAction(newFile.action, to: newFile.target)
        XCTAssertEqual(filename.stringValue, "Shot-edited", "the switch suggests a name beside the source")
        XCTAssertEqual(try button("Save", in: controller.root).toolTip,
            "Save writes a new PNG at original quality and leaves the original untouched.")
        // The published copy exists before the shared model adopts it as the next target.
        try Data([2]).write(to: copyURL)
        worker.exportSaveResult = .success(EditorExportSaved(path: copyURL.path, artifactID: "copy-id",
            sizeBytes: 9, warning: nil, notice: "Saved \(copyURL.path)"))
        try button("Save", in: controller.root).performClick(nil)
        var plan = try XCTUnwrap(worker.exportSaves.last?["plan"] as? [String: Any])
        XCTAssertEqual(plan["kind"] as? String, "new_file")
        XCTAssertEqual(plan["path"] as? String, copyURL.path)
        XCTAssertEqual(copies, 1); XCTAssertTrue(replaced.isEmpty)
        XCTAssertEqual(controller.presentArtifactID, "shot", "draft ownership stays with the open window")
        XCTAssertEqual(controller.restartSourceArtifactID, "copy-id", "restart follows the adopted History source")
        XCTAssertEqual(newFile.state, .off, "the saved copy becomes the file Save overwrites")
        XCTAssertEqual(filename.stringValue, "Shot-edited")
        XCTAssertEqual(revealed.map(\.path), [copyURL.path], "Save reveals the new file")
        try button("Show in Folder", in: controller.root).performClick(nil)
        XCTAssertEqual(revealed.map(\.path), [copyURL.path, copyURL.path])
        worker.exportSaveResult = .success(EditorExportSaved(path: copyURL.path, artifactID: "copy-id",
            sizeBytes: 9, warning: nil, notice: "Saved changes to the original"))
        try button("Save", in: controller.root).performClick(nil)
        plan = try XCTUnwrap(worker.exportSaves.last?["plan"] as? [String: Any])
        XCTAssertEqual(plan["kind"] as? String, "overwrite")
        XCTAssertEqual(plan["artifact_id"] as? String, "copy-id")
        XCTAssertEqual(replaced, ["copy-id"])
        XCTAssertEqual(revealed.map(\.path), [copyURL.path, copyURL.path, copyURL.path],
                       "overwriting the adopted copy reveals it too")

        filename.stringValue = "Renamed"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        XCTAssertEqual(newFile.state, .on, "a different filename turns on Save as new file")
        XCTAssertTrue(try button("Show in Folder", in: controller.root).isHidden,
                      "a different target is no longer the saved file")
        let format = try popup("Format", in: controller.root)
        format.selectItem(withTitle: ".webp"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertTrue(newFile.isHidden, "a format change always saves a copy")
        try button("Save", in: controller.root).performClick(nil)
        plan = try XCTUnwrap(worker.exportSaves.last?["plan"] as? [String: Any])
        XCTAssertEqual(plan["kind"] as? String, "new_file")
        XCTAssertEqual(plan["path"] as? String, folder.appendingPathComponent("Renamed.webp").path)
        XCTAssertEqual((worker.exportSaves.last?["options"] as? [String: Any])?["format"] as? String, "webp")
        let owner = controller.presentArtifactID
        let source = controller.restartSourceArtifactID
        let drained = expectation(description: "accepted update drain")
        controller.prepareForTermination { accepted in
            XCTAssertTrue(accepted)
            XCTAssertEqual(owner, "shot", "snapshot the owner before draining")
            XCTAssertNil(controller.presentArtifactID, "closed session cannot supply the owner afterward")
            XCTAssertEqual(controller.restartSourceArtifactID, source, "adopted export identity survives the drain")
            drained.fulfill()
        }
        wait(for: [drained], timeout: 5)
    }

    func testSaveFailuresAndHistoryWarningsStayRecoverableInTheExportBar() throws {
        _ = NSApplication.shared
        let folder = try temporaryFolder()
        defer { try? FileManager.default.removeItem(at: folder) }
        let original = folder.appendingPathComponent("Shot.png")
        try Data([1]).write(to: original)
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true,
                                                              originalExportPath: original.path))
            var errors: [String] = [], replaced: [String] = []
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                reportError: { errors.append($0) }, didReplaceOriginal: { replaced.append($0) })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            worker.exportSaveResult = .failure(AppBridgeError.backend(
                "The original screenshot History entry changed; reopen the editor before replacing it."))
            try button("Save", in: controller.root).performClick(nil)
            XCTAssertFalse(controller.state.busy); XCTAssertTrue(controller.window.isVisible)
            XCTAssertTrue(errors.last?.contains("History entry changed") == true)
            XCTAssertTrue(labels(in: controller.root).contains { $0.contains("History entry changed") })
            XCTAssertTrue(replaced.isEmpty, "failed publication must not notify")
            XCTAssertTrue(try button("Show in Folder", in: controller.root).isHidden)
            XCTAssertTrue(defaultRevealed.isEmpty, "a failed Save reveals nothing")
            try render(controller.root, name: "screenshot-editor-save-error-\(appearance)")

            worker.exportSaveResult = .success(EditorExportSaved(path: original.path, artifactID: nil,
                sizeBytes: nil, warning: "database locked",
                notice: "Saved \(original.path). History was not updated: database locked"))
            try button("Save", in: controller.root).performClick(nil)
            XCTAssertEqual(replaced, ["shot"], "partial publication still notifies the replaced artifact")
            XCTAssertEqual(defaultRevealed.map(\.path), [original.path],
                           "the file is on disk, so Save still reveals it")
            defaultRevealed.removeAll()
            XCTAssertTrue(errors.last?.contains("couldn’t update History: database locked") == true)
            XCTAssertTrue(labels(in: controller.root).contains { $0.contains("History was not updated") })
            XCTAssertFalse(try button("Show in Folder", in: controller.root).isHidden)
            try render(controller.root, name: "screenshot-editor-save-history-warning-\(appearance)")
        }
    }

    func testMissingOriginalAndInvalidFilenamesNeverOverwrite() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", originalExportPath: "/missing/original.png"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        XCTAssertTrue(try saveAsNewSwitch(in: controller.root).isHidden)
        XCTAssertTrue(labels(in: controller.root).contains(
            "The original was deleted. You can still copy or save this edit."))
        try button("Save", in: controller.root).performClick(nil)
        let plan = try XCTUnwrap(worker.exportSaves.last?["plan"] as? [String: Any])
        XCTAssertEqual(plan["kind"] as? String, "new_file")
        let filename = try field("Saved filename", in: controller.root)
        // The missing original's warning already gives the footer its row.
        let footerHeight = try XCTUnwrap(try field("Export status", in: controller.root).superview).frame.height
        filename.stringValue = "bad/name"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        XCTAssertFalse(try button("Save", in: controller.root).isEnabled)
        XCTAssertTrue(labels(in: controller.root).contains(
            "Enter a filename without folders or reserved characters."))
        XCTAssertEqual(worker.exportSaves.count, 1)
        // The narrow footer shows the whole error above Copy image and Save,
        // without growing.
        let status = try field("Export status", in: controller.root)
        let bar = try XCTUnwrap(status.superview)
        // The label insets its text 2 pt per side; its line cap must not hide lines.
        let needed = ceil(status.attributedStringValue.boundingRect(with: NSSize(width: status.bounds.width - 4,
            height: .greatestFiniteMagnitude), options: [.usesLineFragmentOrigin]).height)
        XCTAssertGreaterThan(needed, 16, "the error wraps at this width")
        XCTAssertNotEqual(status.maximumNumberOfLines, 1)
        XCTAssertLessThanOrEqual(needed, status.bounds.height + 0.5, "the filename error is not truncated")
        XCTAssertGreaterThanOrEqual(status.frame.minY, 1)
        XCTAssertLessThanOrEqual(status.frame.maxY, try copyButton(in: controller.root).frame.minY)
        XCTAssertEqual(bar.frame.height, footerHeight, "the error does not move the canvas")
        // Selecting the error keeps its colour inside the label's frame.
        status.selectText(nil)
        let editor = try XCTUnwrap(status.currentEditor() as? NSTextView)
        XCTAssertEqual(editor.textStorage?.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? NSColor,
                       Tokens.variants["light-mustard"]!.color("danger-text"))
        XCTAssertTrue(status.clipsToBounds)
        editor.selectAll(nil)
        try render(controller.root, name: "screenshot-editor-filename-error-selected-light")
        controller.window.makeFirstResponder(filename)
        try render(controller.root, name: "screenshot-editor-missing-original-minimum-light")
    }

    func testViewportBridgeKeepsAsymmetricAnchorAfterPanAndRejectsInvalidInput() throws {
        let fit = CGRect(x: 17, y: 29, width: 503, height: 251.5)
        let canvas = CGSize(width: 1600, height: 800)
        let anchor = CGPoint(x: 411, y: 87)
        let panned = NativeEditorViewport(zoomPercent: 175, panX: -83, panY: 41)
        let before = try XCTUnwrap(panned.rect(fit: fit, canvas: canvas))
        let document = CGPoint(x: (anchor.x - before.minX) * canvas.width / before.width,
                               y: (anchor.y - before.minY) * canvas.height / before.height)
        let zoomed = try XCTUnwrap(panned.zoomed(to: 287.5, anchor: anchor,
                                                 fit: fit, canvas: canvas))
        let after = try XCTUnwrap(zoomed.rect(fit: fit, canvas: canvas))
        XCTAssertEqual(after.minX + document.x * after.width / canvas.width, anchor.x,
                       accuracy: 0.001)
        XCTAssertEqual(after.minY + document.y * after.height / canvas.height, anchor.y,
                       accuracy: 0.001)
        XCTAssertNil(NativeEditorViewport.wheelFactor(deltaPixels: .nan))
        XCTAssertNil(NativeEditorViewport().rect(fit: fit, canvas: .zero))
    }

    func testFitCapsSmallImagesAndPreservesManualZoomWithoutDocumentWork() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let original = snapshot(id: "shot", width: 160, height: 90, unsaved: true, draft: true)
            let worker = FakeEditorWorker(snapshot: original)
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            let input = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorViewportGestureView }
                .first { $0.accessibilityLabel() == "Screenshot viewport" })
            XCTAssertEqual(controller.presentedImageRect.size, NSSize(width: 160, height: 90))
            XCTAssertEqual(controller.presentedImageRect.midX, input.bounds.midX, accuracy: 0.001)
            XCTAssertEqual(controller.presentedImageRect.midY, input.bounds.midY, accuracy: 0.001)
            try render(controller.root, name: "screenshot-editor-fit-small-\(appearance)")
            try press("Zoom in", in: controller.root)
            XCTAssertEqual(controller.viewport.zoomPercent, 125, "step starts from capped Fit")
            XCTAssertEqual(controller.presentedImageRect.size, NSSize(width: 200, height: 112.5))
            try chooseZoomPreset("200%", in: controller.root)
            XCTAssertEqual(controller.presentedImageRect.size, NSSize(width: 320, height: 180))
            input.onViewportPan?(NSPoint(x: 37, y: -21))
            try chooseZoomPreset("Fit", in: controller.root)
            XCTAssertEqual(controller.viewport, NativeEditorViewport())
            XCTAssertEqual(controller.presentedImageRect.size, NSSize(width: 160, height: 90))
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertTrue(worker.requests.isEmpty); XCTAssertTrue(worker.encodes.isEmpty)
        }
    }

    func testViewportControlsAreAccessibleAndDoNotMutateEditorState() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", unsaved: true, draft: true)
        let worker = FakeEditorWorker(snapshot: original)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        // Shipping zoom group: Fit, −, slider, + and presets, with shipping tooltips.
        let group = try XCTUnwrap(descendants(in: controller.root).first {
            $0.accessibilityLabel() == "Canvas zoom controls" })
        let fit = try button("Fit canvas", in: controller.root)
        let zoomOut = try button("Zoom out", in: controller.root)
        let zoomIn = try button("Zoom in", in: controller.root)
        for control in [fit, zoomOut, zoomIn] {
            XCTAssertTrue(control.isDescendant(of: group))
            XCTAssertTrue(control.title.isEmpty, "icon-only, like shipping")
        }
        XCTAssertEqual(fit.toolTip, "Fit canvas to window")
        XCTAssertEqual(try popup("Canvas zoom preset", in: controller.root).toolTip, "Zoom presets")
        XCTAssertTrue(fit.selected, "Fit is the active zoom mode")
        try chooseZoomPreset("100%", in: controller.root)
        XCTAssertEqual(controller.viewport.zoomPercent, 100)
        XCTAssertFalse(fit.selected)
        zoomIn.performClick(nil)
        XCTAssertEqual(controller.viewport.zoomPercent, 125)
        // Recenter appears only once pan leaves the canvas mostly off screen.
        let recenter = try button("Recenter", in: controller.root)
        XCTAssertTrue(recenter.isHidden)
        let input = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorViewportGestureView }
            .first { $0.accessibilityLabel() == "Screenshot viewport" })
        input.onViewportPan?(NSPoint(x: 5000, y: 5000))
        XCTAssertFalse(recenter.isHidden)
        recenter.performClick(nil)
        XCTAssertEqual(controller.viewport.zoomPercent, 125)
        XCTAssertEqual(controller.viewport.panX, 0); XCTAssertEqual(controller.viewport.panY, 0)
        XCTAssertTrue(recenter.isHidden)
        fit.performClick(nil)
        XCTAssertEqual(controller.viewport, NativeEditorViewport())
        XCTAssertTrue(fit.selected)
        try chooseZoomPreset("200%", in: controller.root)
        for _ in 0..<12 { zoomIn.performClick(nil) }
        XCTAssertEqual(controller.viewport.zoomPercent, 800)
        XCTAssertFalse(zoomIn.isEnabled, "+ disables at 800%")
        XCTAssertTrue(zoomOut.isEnabled)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty)
        for control in [fit, zoomOut, zoomIn] {
            XCTAssertTrue(controller.root.bounds.contains(control.convert(control.bounds, to: controller.root)))
        }
    }

    func testWindowResizeKeepsInspectorAndZoomControlsVisibleAndFitCentered() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let original = snapshot(id: "shot", width: 640, height: 360, unsaved: true, draft: true)
            let worker = FakeEditorWorker(snapshot: original)
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            XCTAssertTrue(controller.window.styleMask.contains(.resizable))
            XCTAssertEqual(controller.window.contentMinSize, NSSize(width: 860, height: 600))
            let input = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorViewportGestureView }
                .first { $0.accessibilityLabel() == "Screenshot viewport" })
            let section = try segmented("Editor section", in: controller.root)
            XCTAssertTrue(section.isHidden, "the rail chooses the inspector, as in shipping")
            let inspector = try XCTUnwrap(descendants(in: controller.root)
                .first { $0.accessibilityLabel() == "Geometry controls" })
            let layersSection = try XCTUnwrap(descendants(in: controller.root)
                .first { $0.accessibilityLabel() == "Layer controls" })
            let header = try XCTUnwrap(descendants(in: controller.root)
                .first { $0.accessibilityLabel() == "Screenshot editor toolbar" })
            let undo = try button("Undo", in: controller.root)
            // A draft found at open shows shipping's restored-edits banner above the header.
            XCTAssertTrue(controller.draftRestored)
            XCTAssertEqual(header.frame.minY, 40)
            XCTAssertFalse(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
                .contains { $0.title == "Discard" })
            try render(controller.root, name: "screenshot-editor-draft-restored-\(appearance)")
            try press("Dismiss restored-edits notice", in: controller.root)
            XCTAssertFalse(controller.draftRestored)
            XCTAssertEqual(controller.state.snapshot, original, "Dismiss preserves the restored edits")
            XCTAssertTrue(worker.requests.isEmpty)
            try render(controller.root, name: "screenshot-editor-draft-dismissed-\(appearance)")
            XCTAssertEqual(header.frame, NSRect(x: 0, y: 0, width: controller.root.bounds.width, height: 52))
            // The export bar adds 80pt below the historical 1000×700 layout,
            // but a display whose visible frame is shorter keeps the whole
            // window, export bar included, on screen.
            let visible = try XCTUnwrap((controller.window.screen ?? NSScreen.main)?.visibleFrame)
            let defaultHeight = min(780, controller.window.contentRect(forFrameRect: visible).height)
            XCTAssertEqual(controller.root.bounds.width, 1000)
            XCTAssertEqual(controller.root.bounds.height, defaultHeight, accuracy: 1)
            XCTAssertTrue(undo.isHidden, "shipping hides Undo/Redo at or below 1040pt")
            let bar = try XCTUnwrap(descendants(in: controller.root).first { $0.accessibilityLabel() == "Export bar" })
            XCTAssertEqual(bar.frame.maxY, controller.root.bounds.height)
            XCTAssertEqual(bar.frame.height, 77, "an idle narrow footer has no status row")
            // Exercise both axes without exceeding the CI display's height.
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            waitUntil { input.bounds.size == NSSize(width: 488, height: 435) }
            controller.window.setContentSize(NSSize(width: 1200, height: 600))
            controller.root.layoutSubtreeIfNeeded()
            // An unset inspector width follows the window (320pt above 1040pt),
            // like shipping's null `preferredSidebarWidth`. 788×435, less the
            // Fit inset, holds the 640×360 screenshot at its actual size, centred.
            waitUntil { input.bounds.size == NSSize(width: 788, height: 435)
                && abs(controller.presentedImageRect.height - 360) < 1e-7 }
            XCTAssertEqual(controller.root.bounds.size, NSSize(width: 1200, height: 600))
            // Panels start --s-5 inside the 320pt sidebar column, and Layers
            // takes max(188pt, 40%) above Properties.
            XCTAssertEqual(layersSection.frame, NSRect(x: 892, y: 64, width: 308, height: 188))
            XCTAssertFalse(layersSection.isHidden, "Layers shows whatever the tool")
            XCTAssertEqual(inspector.frame, NSRect(x: 892, y: 252, width: 308, height: 271))
            XCTAssertFalse(undo.isHidden)
            let zoomGroup = try XCTUnwrap(descendants(in: controller.root)
                .first { $0.accessibilityLabel() == "Canvas zoom controls" })
            XCTAssertLessThan(undo.frame.maxX, zoomGroup.frame.minX)
            XCTAssertEqual(controller.presentedImageRect, NSRect(x: 74, y: 37.5, width: 640, height: 360))
            XCTAssertEqual(bar.frame, NSRect(x: 0, y: 523, width: 1200, height: 77))
            for control in descendants(in: controller.root) where
                ["Canvas zoom", "Canvas zoom preset", "Canvas width"]
                    .contains(control.accessibilityLabel() ?? "") {
                let frame = control.convert(control.bounds, to: controller.root)
                XCTAssertTrue(controller.root.bounds.contains(frame))
                XCTAssertFalse(frame.intersects(bar.frame), "\(control) stays above the export bar")
            }
            try render(controller.root, name: "screenshot-editor-resized-fit-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            controller.root.layoutSubtreeIfNeeded()
            // Fit leaves 10pt a side: 468 of the 488pt viewport at the 860pt minimum.
            waitUntil { abs(controller.presentedImageRect.width - 468) < 0.001 }
            XCTAssertEqual(input.bounds.size, NSSize(width: 488, height: 435))
            XCTAssertEqual(layersSection.frame, NSRect(x: 592, y: 64, width: 268, height: 188))
            XCTAssertEqual(inspector.frame, NSRect(x: 592, y: 252, width: 268, height: 271))
            XCTAssertTrue(undo.isHidden)
            let fit = controller.presentedImageRect
            for (actual, expected) in [(fit.minX, 10.0), (fit.minY, 85.875), (fit.width, 468), (fit.height, 263.25)] {
                XCTAssertEqual(actual, expected, accuracy: 0.001)
            }
            try render(controller.root, name: "screenshot-editor-resized-minimum-\(appearance)")
            XCTAssertEqual(controller.viewport, NativeEditorViewport())
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertTrue(worker.requests.isEmpty)
            XCTAssertTrue(worker.encodes.isEmpty)
        }
    }

    func testExportActionsStayVisibleAcrossSectionsAndSaveWaitsForCopy() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true))
            worker.deferEncodes = true; worker.deferExportSaves = true
            var copies = 0
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: worker, writeClipboard: { _ in copies += 1; return true })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History",
                               outputDirectory: "/native/Exports")
            let copy = try copyButton(in: controller.root)
            let save = try button("Save", in: controller.root)
            let disclosure = try exportDisclosure(in: controller.root)
            let bar = try XCTUnwrap(save.superview)
            XCTAssertEqual(bar.accessibilityLabel(), "Export bar")
            XCTAssertTrue(bar.superview === controller.root)
            XCTAssertTrue(try saveAsNewSwitch(in: controller.root).isHidden, "a first save always writes a new file")
            let sections = try segmented("Editor section", in: controller.root)
            XCTAssertEqual(sections.segmentCount, 3)
            for size in [NSSize(width: 1200, height: 600), NSSize(width: 860, height: 600)] {
                controller.window.setContentSize(size)
                controller.root.layoutSubtreeIfNeeded()
                // Shipping `.screenshot-save-row`: 12 pt insets, the 44 pt
                // disclosure and 36 pt controls on one bottom edge. Without a
                // warning the footer stays 77 pt at every width.
                let row = ScreenshotEditorController.exportRow(width: size.width, secondary: copy.frame.width,
                                                               actions: save.frame.width)
                let gap: CGFloat = row.wide ? 12 : 8
                let height: CGFloat = 77
                XCTAssertEqual(bar.frame, NSRect(x: 0, y: size.height - height, width: size.width, height: height))
                XCTAssertEqual(disclosure.frame, NSRect(x: 12, y: 25, width: row.disclosure, height: 44))
                XCTAssertEqual(copy.frame, NSRect(x: 12 + row.disclosure + gap + row.filename + gap,
                                                  y: 33, width: copy.frame.width, height: 36))
                XCTAssertEqual(save.frame, NSRect(x: size.width - 12 - 106, y: 33, width: 106, height: 36))
                XCTAssertGreaterThanOrEqual(copy.frame.width, 86)
                for index in 0..<3 {
                    sections.selectedSegment = index
                    _ = sections.sendAction(sections.action, to: sections.target)
                    for action in [copy, save, disclosure] {
                        XCTAssertTrue(action.superview === bar)
                        XCTAssertNil(action.enclosingScrollView)
                        XCTAssertFalse(action.isHiddenOrHasHiddenAncestor)
                        XCTAssertTrue(action.isEnabled)
                        XCTAssertTrue(bar.bounds.contains(action.frame))
                    }
                }
            }
            try showDraw(in: controller.root)
            copy.performClick(nil)
            XCTAssertTrue(controller.state.busy)
            // Shipping keeps Copy enabled while it runs; a repeat click is ignored.
            XCTAssertTrue(copy.isEnabled); XCTAssertTrue(save.isEnabled)
            copy.performClick(nil)
            XCTAssertEqual(worker.encodes.count, 1)
            save.performClick(nil)
            XCTAssertTrue(worker.exportSaves.isEmpty)
            try render(controller.root, name: "screenshot-editor-export-bar-pending-\(appearance)")
            worker.completePendingEncode()
            XCTAssertEqual(copies, 1)
            XCTAssertEqual(copy.title, "Copied"); XCTAssertEqual(copy.accessibilityLabel(), "Copied")
            if case .shipping(let name)? = copy.icon { XCTAssertEqual(name, "check") }
            else { XCTFail("copy confirmation uses the shared check icon") }
            XCTAssertEqual(worker.exportSaves.count, 1, "accepted Save follows Copy")
            XCTAssertTrue(controller.state.busy)
            XCTAssertFalse(copy.isEnabled); XCTAssertFalse(save.isEnabled)
            worker.completePendingExportSave()
            XCTAssertTrue(copy.isEnabled); XCTAssertTrue(save.isEnabled)
            try render(controller.root, name: "screenshot-editor-export-bar-copied-\(appearance)")
            waitUntil(timeout: ScreenshotEditorController.copyConfirmationDuration + 2) {
                copy.title == "Copy image"
            }
            // Shipping's Copy image keeps its copy icon once the confirmation ends.
            if case .shipping(let name)? = copy.icon { XCTAssertEqual(name, "copy") }
            else { XCTFail("Copy image returns to the shared copy icon") }
            XCTAssertTrue(worker.requests.isEmpty)
        }
    }

    func testExportSettingsDisclosureSummaryAndDebouncedEstimate() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 1920, height: 1080))
            worker.estimateResult = .success(EditorEstimate(bytes: 240_000, baselineBytes: 300_000))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                                                         worker: worker)
            defer { controller.window.orderOut(nil) }
            var fixture = artifact(id: "shot")
            fixture = CaptureArtifact(["entry": [
                "id": "shot", "kind": "screenshot", "width": 1920, "height": 1080,
                "created_at": "2026-09-20T00:00:00Z", "mode": "region", "size_bytes": 300_000,
            ], "image_path": fixture.imagePath, "preview_path": fixture.previewPath])!
            controller.present(artifact: fixture, historyRoot: "/native/History")
            let summary = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSTextField }
                .first { $0.accessibilityLabel() == "Export summary" })
            waitUntil { summary.stringValue == "PNG · 1920 × 1080 · ≈ 240 KB" }
            XCTAssertEqual(worker.estimates.count, 1, "one debounced estimate, not one per update")
            let request = try XCTUnwrap(worker.estimates.last)
            XCTAssertEqual(request["original_bytes"] as? UInt64, 300_000)
            XCTAssertEqual((request["options"] as? [String: Any])?["format"] as? String, "png")
            XCTAssertTrue(worker.encodes.isEmpty, "estimates never occupy the session's encode path")
            let panel = try XCTUnwrap(descendants(in: controller.root).first {
                !($0 is CaptureButton) && $0.accessibilityLabel() == "Export settings" })
            XCTAssertTrue(panel.isHidden)
            let chevron = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorExportChevron }.first)
            XCTAssertEqual(chevron.glyph, "editor-chevron-down")
            XCTAssertNil(chevron.hitTest(.zero), "the disclosure owns icon clicks")
            try showOutput(in: controller.root)
            XCTAssertFalse(panel.isHidden)
            XCTAssertTrue(controller.exportSettingsOpen)
            XCTAssertEqual(chevron.glyph, "editor-chevron-up")
            XCTAssertEqual(controller.exportBarHeight, 147)
            XCTAssertTrue(labels(in: controller.root).contains("≈ 240 KB"))
            XCTAssertTrue(labels(in: controller.root).contains("−20%"))
            XCTAssertTrue(labels(in: controller.root).contains("1,920 × 1,080")
                || labels(in: controller.root).contains("1920 × 1080"))
            try render(controller.root, name: "screenshot-editor-export-settings-\(appearance)")
            let size = try popup("Output size", in: controller.root)
            size.selectItem(withTitle: "50%"); _ = size.sendAction(size.action, to: size.target)
            waitUntil { worker.estimates.count == 2 }
            XCTAssertEqual(((worker.estimates.last?["options"] as? [String: Any])?["size"] as? [String: Any])?["percent"] as? Int, 50)
            waitUntil { summary.stringValue == "PNG · 960 × 540 · ≈ 240 KB" }
            try exportDisclosure(in: controller.root).performClick(nil)
            XCTAssertTrue(panel.isHidden)
            XCTAssertEqual(controller.exportBarHeight, 77)
            XCTAssertTrue(worker.requests.isEmpty && worker.exportSaves.isEmpty)
        }
    }

    func testExportSettingsHeightFollowsWrappingAndModeChanges() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 640, height: 360))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                                                         worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.window.setContentSize(NSSize(width: 1032, height: 700))
            try showOutput(in: controller.root)
            let panel = try exportSettingsPanel(in: controller.root)
            let save = try button("Save", in: controller.root)
            let copy = try button("Copy image", in: controller.root)
            let quality = try popup("Save quality", in: controller.root)
            let size = try popup("Output size", in: controller.root)
            let viewport = try XCTUnwrap(descendants(in: controller.root).first {
                $0.accessibilityLabel() == "Screenshot viewport" })

            func checkPanel(height: CGFloat, bottomPadding: CGFloat = 8) {
                XCTAssertEqual(controller.exportBarHeight, height)
                let visible = panel.subviews.filter { !$0.isHidden }
                XCTAssertFalse(visible.isEmpty)
                XCTAssertTrue(visible.allSatisfy { panel.bounds.contains($0.frame) },
                              "wrapped captions and controls stay inside the settings card")
                XCTAssertEqual(panel.bounds.height - (visible.map { $0.frame.maxY }.max() ?? 0),
                               bottomPadding, accuracy: 0.1, "no blank row below the controls")
                for action in [save, copy] {
                    let rect = controller.root.convert(action.bounds, from: action)
                    // Below them: only the 8 pt padding while no notice or warning shows.
                    XCTAssertEqual(controller.root.bounds.maxY - rect.maxY, 8, accuracy: 0.1,
                                   "actions remain pinned when the settings height changes")
                }
                XCTAssertGreaterThan(viewport.bounds.height, 140)
            }

            quality.selectItem(withTitle: "Compress"); _ = quality.sendAction(quality.action, to: quality.target)
            checkPanel(height: 147)
            try render(controller.root, name: "screenshot-editor-export-compact-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            waitUntil { controller.root.bounds.width == 860 }
            checkPanel(height: 147)
            let singleRowViewport = viewport.bounds.height
            quality.selectItem(withTitle: "Maximum file size")
            _ = quality.sendAction(quality.action, to: quality.target)
            checkPanel(height: 147) // Size, quality, maximum and estimate still fit at 860pt.
            size.selectItem(withTitle: "Custom"); _ = size.sendAction(size.action, to: size.target)
            checkPanel(height: 199)
            XCTAssertEqual(singleRowViewport - viewport.bounds.height, 52, accuracy: 0.1,
                           "wrapping also updates the canvas, not just the export card")
            XCTAssertFalse(try field("Custom output width", in: controller.root).isHidden)
            try render(controller.root, name: "screenshot-editor-export-wrapped-custom-\(appearance)")
            size.selectItem(withTitle: "Original"); _ = size.sendAction(size.action, to: size.target)
            quality.selectItem(withTitle: "Compress"); _ = quality.sendAction(quality.action, to: quality.target)
            checkPanel(height: 147)
            controller.compareView.onDismiss?()
            checkPanel(height: 199)
            XCTAssertFalse(try button("Show before / after", in: controller.root).isHiddenOrHasHiddenAncestor)
            try render(controller.root, name: "screenshot-editor-export-wrapped-comparison-\(appearance)")
            try button("Show before / after", in: controller.root).performClick(nil)
            checkPanel(height: 147)
            try exportDisclosure(in: controller.root).performClick(nil)
            XCTAssertEqual(controller.exportBarHeight, 77)
            XCTAssertTrue(panel.isHidden)
            XCTAssertTrue(worker.requests.isEmpty && worker.exportSaves.isEmpty && worker.encodes.isEmpty,
                          "layout changes neither edit nor export the document")
        }
    }

    func testWindowResizeCancelsGesturesWithoutResettingManualViewportOrDraft() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", unsaved: true, draft: true)
        let worker = FakeEditorWorker(snapshot: original)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        let input = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorViewportGestureView }
            .first { $0.accessibilityLabel() == "Screenshot viewport" })
        try showGeometry(in: controller.root)
        let image = controller.presentedImageRect
        controller.cropOverlay.begin(at: NSPoint(x: image.minX + 60, y: image.minY + 70))
        controller.cropOverlay.drag(to: NSPoint(x: image.minX + 240, y: image.minY + 180))
        XCTAssertTrue(controller.cropOverlay.croppingEnabled)
        let staged = try XCTUnwrap(controller.cropSelection)
        controller.windowDidResize(Notification(name: NSWindow.didResizeNotification, object: controller.window))
        controller.cropOverlay.drag(to: NSPoint(x: image.minX + 250, y: image.minY + 190))
        let dragged = try XCTUnwrap(controller.cropSelection)
        XCTAssertNotEqual(dragged, staged, "same-size notifications preserve the gesture")
        let viewportWidth = input.bounds.width
        controller.window.setContentSize(NSSize(width: 1100, height: 580))
        waitUntil { input.bounds.width != viewportWidth }
        controller.cropOverlay.drag(to: NSPoint(x: image.minX + 300, y: image.minY + 200))
        XCTAssertEqual(controller.cropSelection, dragged, "a resize cancels the drag and keeps the staged crop")
        XCTAssertTrue(controller.cropOverlay.croppingEnabled, "the Crop tool stays ready")
        XCTAssertFalse(try field("Crop width", in: controller.root).stringValue.isEmpty)
        try chooseZoomPreset("200%", in: controller.root)
        input.onViewportPan?(NSPoint(x: 37, y: -21))
        let viewport = controller.viewport
        try showDraw(in: controller.root)
        controller.drawOverlay.begin(at: NSPoint(x: 120, y: 140))
        XCTAssertNotNil(controller.drawOverlay.startPoint)
        controller.window.setContentSize(NSSize(width: 1200, height: 600))
        // An unset inspector follows the window to 320pt above 1040pt.
        waitUntil { controller.drawOverlay.startPoint == nil && input.bounds.width == 788
            && controller.presentedImageRect.midX == 394 + CGFloat(viewport.panX) }
        controller.drawOverlay.end(at: NSPoint(x: 260, y: 220))
        XCTAssertEqual(controller.viewport, viewport)
        XCTAssertEqual(controller.presentedImageRect.midX, 394 + CGFloat(viewport.panX), accuracy: 1e-7)
        // 1200×600 leaves a 788×395 viewport between the restored-draft banner,
        // the 52pt header and the 77pt export bar.
        XCTAssertEqual(controller.presentedImageRect.midY, 197.5 + CGFloat(viewport.panY), accuracy: 1e-7)
        let point = NSPoint(x: 160, y: 180)
        let down = try XCTUnwrap(NSEvent.mouseEvent(with: .leftMouseDown,
            location: controller.drawOverlay.convert(point, to: nil), modifierFlags: [.command],
            timestamp: 0, windowNumber: controller.window.windowNumber, context: nil,
            eventNumber: 0, clickCount: 1, pressure: 1))
        controller.drawOverlay.mouseDown(with: down)
        XCTAssertTrue(controller.drawOverlay.isViewportPanning)
        controller.window.setContentSize(NSSize(width: 1000, height: 600))
        waitUntil { !controller.drawOverlay.isViewportPanning }
        XCTAssertEqual(controller.viewport, viewport)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertTrue(worker.encodes.isEmpty)
    }

    func testCompactWindowWrapsFooterAndKeepsEveryInspectorReachable() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let original = snapshot(id: "shot", width: 640, height: 360, unsaved: true, draft: true)
            let worker = FakeEditorWorker(snapshot: original)
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try press("Dismiss restored-edits notice", in: controller.root)
            let input = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorViewportGestureView }
                .first { $0.accessibilityLabel() == "Screenshot viewport" })
            let zoom = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSSlider }
                .first { $0.accessibilityLabel() == "Canvas zoom" })
            let canvasToolbar = try XCTUnwrap(descendants(in: controller.root)
                .first { !($0 is NSTextField) && $0.accessibilityLabel() == "Canvas" })
            let zoomGroup = try XCTUnwrap(descendants(in: controller.root)
                .first { $0.accessibilityLabel() == "Canvas zoom controls" })
            let undo = try button("Undo", in: controller.root)
            let trim = try button("Trim edges", in: controller.root)
            let sections = try segmented("Editor section", in: controller.root)
            // Both sides of shipping's 1040pt header rule, the minimum and a return
            // to wide, catch stale offsets and cumulative drift.
            for width in [CGFloat(1041), 1040, 860, 1000] {
                controller.window.setContentSize(NSSize(width: width, height: 600))
                controller.root.layoutSubtreeIfNeeded()
                // The unset inspector width is 320pt above 1040pt, else 280pt. The
                // canvas fills its column like `.screenshot-canvas-viewport`.
                waitUntil { input.bounds.width == width - (width > 1040 ? 412 : 372) }
                // The idle footer is 77pt at every width; routine save copy is Save's tooltip.
                XCTAssertEqual(input.bounds.height, 435)
                XCTAssertEqual(undo.isHidden, width <= 1040)
                // 92pt/72pt slider cells minus their 8pt/6pt padding and 1pt
                // divider; at 860pt the overflowing header shrinks the slider to 50.2pt.
                XCTAssertEqual(zoom.frame.width, width > 1040 ? 75 : width == 860 ? 50.2 : 59, accuracy: 0.1)
                XCTAssertLessThanOrEqual(canvasToolbar.frame.maxX, zoomGroup.frame.minX - 12)
                XCTAssertFalse(trim.isHiddenOrHasHiddenAncestor)
                XCTAssertTrue(controller.root.bounds.contains(trim.convert(trim.bounds, to: controller.root)))
            }
            // Shipping's header flex row as WebKit lays it out on macOS: past the
            // natural width both sides shrink in proportion, the zoom group
            // through its buttons and slider, and the Canvas toolbar keeps its
            // label while Background color clips. Widths follow the bundled
            // Figtree labels; the 16pt and 8pt gaps between the groups are the rule.
            let addImages = try button("Add images", in: controller.root)
            let canvasLabel = try XCTUnwrap(canvasToolbar.subviews
                .first { ($0 as? NSTextField)?.stringValue == "Canvas" })
            for (width, toolbar, zoomX, zoomWidth) in [(CGFloat(860), 485.7, 513.7, 214.3),
                                                       (900, 509.2, 537.2, 230.8),
                                                       (1040, 516.8, 672, 236), (1400, 516.8, 1008, 260)] {
                controller.window.setContentSize(NSSize(width: width, height: 600))
                controller.root.layoutSubtreeIfNeeded()
                waitUntil { abs(addImages.frame.maxX - (width - 12)) < 0.01 }
                XCTAssertEqual(canvasToolbar.frame.minX, 12)
                XCTAssertEqual(canvasToolbar.frame.width, toolbar, accuracy: 0.6, "toolbar at \(width)")
                XCTAssertEqual(zoomGroup.frame.minX, zoomX, accuracy: 0.6, "zoom group at \(width)")
                XCTAssertEqual(zoomGroup.frame.width, zoomWidth, accuracy: 0.6, "zoom group at \(width)")
                XCTAssertEqual(addImages.frame.width, 112, accuracy: 0.6)
                XCTAssertFalse(canvasLabel.isHiddenOrHasHiddenAncestor)
            }
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            // Fit leaves 10pt a side: 468 of the 488pt viewport at the 860pt minimum.
            waitUntil { abs(controller.presentedImageRect.width - 468) < 0.001 }
            let fit = controller.presentedImageRect
            for (actual, expected) in [(fit.minX, 10.0), (fit.minY, 85.875), (fit.width, 468), (fit.height, 263.25)] {
                XCTAssertEqual(actual, expected, accuracy: 0.001)
            }
            XCTAssertFalse(trim.iconOnly, "like shipping, the 860pt minimum header still labels Trim edges")
            XCTAssertEqual(trim.title, "Trim edges")
            XCTAssertEqual(trim.toolTip, "Shrink the canvas to the edges of visible layers")
            for control in controller.root.subviews where !control.isHidden {
                XCTAssertTrue(controller.root.bounds.contains(control.frame), "\(control) must fit at minimum size")
            }
            try render(controller.root, name: "screenshot-editor-compact-fit-\(appearance)")
            let controls: [NSView] = [try popup("Crop aspect", in: controller.root),
                try table("Screenshot layers", in: controller.root),
                // Like shipping, a closed shape with Stroke off hides Size;
                // Opacity is always shown for the default Rectangle.
                try rangeSlider("New drawing opacity", in: controller.root)]
            for control in [try button("Change…", in: controller.root), try button("Save", in: controller.root),
                            try copyButton(in: controller.root)] as [NSView] {
                XCTAssertNil(control.enclosingScrollView, "export actions are pinned, not scrolled")
                XCTAssertFalse(control.isHiddenOrHasHiddenAncestor)
                XCTAssertTrue(controller.root.bounds.contains(control.convert(control.bounds, to: controller.root)))
            }
            for (index, control) in controls.enumerated() {
                sections.selectedSegment = index
                _ = sections.sendAction(sections.action, to: sections.target)
                let scroll = try XCTUnwrap(control.enclosingScrollView)
                control.scrollToVisible(control.bounds)
                controller.root.layoutSubtreeIfNeeded()
                XCTAssertTrue(scroll.contentView.bounds.contains(control.convert(control.bounds, to: scroll.contentView)),
                              "Section \(index) remains reachable in a compact inspector")
                XCTAssertFalse(control.isHiddenOrHasHiddenAncestor)
                try render(controller.root, name: "screenshot-editor-compact-section-\(index)-\(appearance)")
            }
            sections.selectedSegment = 0
            _ = sections.sendAction(sections.action, to: sections.target)
            // A staged crop shows shipping's Clear / Apply crop pair, reachable
            // in the compact inspector; Clear drops it without an edit.
            let image = controller.presentedImageRect
            controller.cropOverlay.begin(at: NSPoint(x: image.minX + 20, y: image.minY + 20))
            controller.cropOverlay.end(at: NSPoint(x: image.minX + 120, y: image.minY + 90))
            let crop = try button("Apply crop", in: controller.root)
            XCTAssertFalse(crop.isHiddenOrHasHiddenAncestor)
            let cropScroll = try XCTUnwrap(crop.enclosingScrollView)
            crop.scrollToVisible(crop.bounds)
            controller.root.layoutSubtreeIfNeeded()
            XCTAssertTrue(cropScroll.contentView.bounds.contains(crop.convert(crop.bounds, to: cropScroll.contentView)))
            try render(controller.root, name: "screenshot-editor-compact-crop-\(appearance)")
            try button("Clear", in: controller.root).performClick(nil)
            XCTAssertNil(controller.cropSelection)
            XCTAssertTrue(crop.isHidden)
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertTrue(worker.requests.isEmpty)
            XCTAssertTrue(worker.encodes.isEmpty)
        }
    }

    func testZoomPresetsTrackCustomZoomAndFitWithoutDocumentWork() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let original = snapshot(id: "shot", width: 640, height: 360, unsaved: true, draft: true)
            let worker = FakeEditorWorker(snapshot: original)
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            let preset = try popup("Canvas zoom preset", in: controller.root)
            XCTAssertEqual(preset.itemTitles, ["Fit", "50%", "100%", "200%"])
            XCTAssertEqual(preset.titleOfSelectedItem, "Fit")
            try chooseZoomPreset("50%", in: controller.root)
            XCTAssertEqual(controller.presentedImageRect.size, NSSize(width: 320, height: 180))
            try render(controller.root, name: "screenshot-editor-zoom-preset-50-\(appearance)")
            try chooseZoomPreset("200%", in: controller.root)
            XCTAssertEqual(controller.presentedImageRect.size, NSSize(width: 1280, height: 720))
            try chooseZoomPreset("100%", in: controller.root)
            try press("Zoom in", in: controller.root)
            try press("Zoom in", in: controller.root)
            XCTAssertEqual(preset.titleOfSelectedItem, "156.3%")
            XCTAssertEqual(preset.itemTitles, ["Fit", "156.3%", "50%", "100%", "200%"])
            try render(controller.root, name: "screenshot-editor-zoom-preset-custom-minimum-\(appearance)")
            let input = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorViewportGestureView }
                .first { $0.accessibilityLabel() == "Screenshot viewport" })
            input.onViewportPan?(NSPoint(x: -71, y: 39))
            try chooseZoomPreset("Fit", in: controller.root)
            XCTAssertEqual(controller.viewport, NativeEditorViewport())
            XCTAssertEqual(preset.itemTitles, ["Fit", "50%", "100%", "200%"])
            input.onViewportPan?(NSPoint(x: 37, y: -21))
            XCTAssertNotEqual(controller.viewport.panX, 0)
            XCTAssertEqual(preset.titleOfSelectedItem, "Fit")
            try chooseZoomPreset("Fit", in: controller.root)
            XCTAssertEqual(controller.viewport, NativeEditorViewport())
            XCTAssertTrue(controller.root.bounds.contains(preset.convert(preset.bounds, to: controller.root)))
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertTrue(worker.requests.isEmpty); XCTAssertTrue(worker.encodes.isEmpty)
        }
    }

    func testZoomShortcutsUseActualSizeAndWorkInFieldsWithoutEditing() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", width: 640, height: 360)
        let worker = FakeEditorWorker(snapshot: original)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        func event(_ key: String, code: UInt16, flags: NSEvent.ModifierFlags) -> NSEvent {
            NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: flags,
                timestamp: 0, windowNumber: controller.window.windowNumber, context: nil,
                characters: key, charactersIgnoringModifiers: key, isARepeat: true, keyCode: code)!
        }
        try showDraw(in: controller.root)
        controller.drawOverlay.begin(at: NSPoint(x: 120, y: 140))
        XCTAssertNotNil(controller.drawOverlay.startPoint)
        XCTAssertTrue(controller.window.performKeyEquivalent(with: event("0", code: 29, flags: .command)))
        XCTAssertEqual(controller.viewport.zoomPercent, 100, "zero is actual size, not Fit")
        XCTAssertNil(controller.drawOverlay.startPoint)
        let section = try segmented("Editor section", in: controller.root)
        section.selectedSegment = 0; _ = section.sendAction(section.action, to: section.target)
        let field = try field("Canvas width", in: controller.root)
        field.selectText(nil)
        let content = field.stringValue
        controller.window.sendEvent(event("=", code: 24, flags: .control))
        XCTAssertEqual(controller.viewport.zoomPercent, 125)
        XCTAssertTrue(controller.window.performKeyEquivalent(with: event("+", code: 69, flags: .command)))
        XCTAssertEqual(controller.viewport.zoomPercent, 156.3)
        XCTAssertTrue(controller.window.performKeyEquivalent(with: event("_", code: 27, flags: [.command, .shift])))
        XCTAssertEqual(controller.viewport.zoomPercent, 125)
        XCTAssertTrue(controller.window.performKeyEquivalent(with: event("-", code: 78, flags: .command)))
        XCTAssertEqual(controller.viewport.zoomPercent, 100)
        XCTAssertEqual(field.stringValue, content)
        XCTAssertFalse(controller.window.performKeyEquivalent(with: event("+", code: 69, flags: [])))
        for _ in 0..<20 { controller.window.sendEvent(event("+", code: 69, flags: .command)) }
        XCTAssertEqual(controller.viewport.zoomPercent, 800)
        for _ in 0..<30 { controller.window.sendEvent(event("-", code: 78, flags: .command)) }
        XCTAssertEqual(controller.viewport.zoomPercent, 5)
        XCTAssertTrue(controller.window.performKeyEquivalent(with: event("0", code: 82, flags: .control)))
        XCTAssertEqual(controller.viewport.zoomPercent, 100)
        let sheet = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 120, height: 80),
                             styleMask: [.titled], backing: .buffered, defer: false)
        controller.window.beginSheet(sheet)
        _ = controller.window.performKeyEquivalent(with: event("+", code: 69, flags: .command))
        XCTAssertEqual(controller.viewport.zoomPercent, 100, "a sheet owns keyboard input")
        controller.window.endSheet(sheet)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty)
    }

    func testViewportPanEventsUseReleasePointAndZoomCancelsDrawing() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", width: 640, height: 360, unsaved: false, draft: false)
        let worker = FakeEditorWorker(snapshot: original)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let overlay = controller.drawOverlay
        func event(_ type: NSEvent.EventType, _ point: CGPoint) -> NSEvent {
            NSEvent.mouseEvent(with: type, location: overlay.convert(point, to: nil),
                modifierFlags: [.command], timestamp: 0, windowNumber: controller.window.windowNumber,
                context: nil, eventNumber: 0, clickCount: 1, pressure: 1)!
        }
        overlay.begin(at: CGPoint(x: 120, y: 140))
        XCTAssertNotNil(overlay.startPoint)
        overlay.mouseDown(with: event(.leftMouseDown, CGPoint(x: 120, y: 140)))
        XCTAssertNil(overlay.startPoint, "pan has priority over drawing")
        overlay.mouseDragged(with: event(.leftMouseDragged, CGPoint(x: 137, y: 129)))
        overlay.mouseUp(with: event(.leftMouseUp, CGPoint(x: 143, y: 133)))
        XCTAssertEqual(controller.viewport.panX, 23, accuracy: 1e-7)
        XCTAssertEqual(controller.viewport.panY, -7, accuracy: 1e-7)
        XCTAssertFalse(overlay.isViewportPanning)
        overlay.begin(at: CGPoint(x: 120, y: 140))
        try chooseZoomPreset("100%", in: controller.root)
        XCTAssertNil(overlay.startPoint, "toolbar zoom cancels the original gesture")
        overlay.end(at: CGPoint(x: 240, y: 200))
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(overlay.superview?.layer?.masksToBounds == true,
                      "pixels and overlays clip to the same viewport, not the outer panel")
    }

    func testHighZoomUsesOneRectForDrawingAndSelectionAndCancelsGestures() {
        let rect = CGRect(x: -137, y: 53, width: 2400, height: 1200)
        let draw = EditorDrawOverlay(frame: CGRect(x: 0, y: 0, width: 604, height: 468))
        let selection = EditorSelectionOverlay(frame: draw.frame)
        draw.canvasSize = CGSize(width: 1600, height: 800)
        selection.canvasSize = draw.canvasSize
        draw.imageRect = { rect }; selection.imageRect = { rect }
        let viewPoint = CGPoint(x: 463, y: 353)
        XCTAssertEqual(draw.canvasPoint(for: viewPoint), selection.canvasPoint(for: viewPoint))
        XCTAssertEqual(draw.canvasPoint(for: viewPoint).x, 400, accuracy: 0.001)
        XCTAssertEqual(draw.canvasPoint(for: viewPoint).y, 200, accuracy: 0.001)
        draw.drawingEnabled = true; draw.begin(at: viewPoint)
        selection.selectionEnabled = true; selection.begin(at: viewPoint)
        draw.setFrameSize(NSSize(width: 500, height: 420))
        selection.setFrameSize(NSSize(width: 500, height: 420))
        XCTAssertNil(draw.startPoint); XCTAssertNil(selection.startPoint)
    }

    func testManualZoomAndPanRenderWithoutDraftOrPixelWork() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let original = snapshot(id: "shot", width: 1200, height: 500,
                                    unsaved: true, draft: true)
            let worker = FakeEditorWorker(snapshot: original)
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try chooseZoomPreset("100%", in: controller.root)
            let input = try XCTUnwrap(descendants(in: controller.root)
                .compactMap { $0 as? EditorViewportGestureView }
                .first { $0.accessibilityLabel() == "Screenshot viewport" })
            input.onViewportPan?(NSPoint(x: -117, y: 63))
            XCTAssertEqual(controller.viewport.panX, -117, accuracy: 1e-7)
            XCTAssertEqual(controller.viewport.panY, 63, accuracy: 1e-7)
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertTrue(worker.requests.isEmpty)
            XCTAssertTrue(worker.encodes.isEmpty)
            try render(controller.root, name: "screenshot-editor-viewport-manual-\(appearance)")
        }
    }

    func testStateRejectsStaleOpenAndCommandCompletions() throws {
        var state = ScreenshotEditorState()
        let first = state.beginOpen(artifactID: "first")
        let second = state.beginOpen(artifactID: "second")
        XCTAssertFalse(state.complete(snapshot(id: "first"), generation: first))
        XCTAssertTrue(state.busy)
        XCTAssertTrue(state.complete(snapshot(id: "second"), generation: second))
        XCTAssertFalse(state.busy)
        let command = try XCTUnwrap(state.beginCommand())
        state.close()
        XCTAssertFalse(state.complete(snapshot(id: "second", unsaved: true), generation: command))
        XCTAssertNil(state.artifactID)
    }

    func testCloseFlushesTheDraftWithoutAskingAndDismissPreservesRestoredEdits() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        XCTAssertEqual(worker.draftsRoot, "/native/editor-drafts")

        // Shipping closes without a prompt and flushes the draft first.
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        XCTAssertNil(controller.window.attachedSheet)
        XCTAssertEqual(worker.autosaves, 1, "closing writes unsaved edits to the draft")
        XCTAssertEqual(worker.closeCount, 1)
        XCTAssertFalse(controller.window.isVisible)
        XCTAssertFalse(worker.requests.contains { $0["operation"] as? String == "discard_draft" })
        XCTAssertFalse(worker.requests.contains { $0["operation"] as? String == "save_draft" })

        // Dismiss hides the notice but keeps the already-saved restored edits.
        let restored = snapshot(id: "shot", width: 713, height: 419, unsaved: false, draft: true)
        let restoredWorker = FakeEditorWorker(snapshot: restored)
        let restoredController = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: restoredWorker)
        defer { restoredController.window.orderOut(nil) }
        restoredController.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        XCTAssertTrue(restoredController.draftRestored)
        XCTAssertTrue(descendants(in: restoredController.root).compactMap { $0 as? CaptureButton }
            .allSatisfy { $0.accessibilityLabel() != "Draft actions" }, "no header draft menu")
        try press("Dismiss restored-edits notice", in: restoredController.root)
        XCTAssertFalse(restoredController.draftRestored)
        XCTAssertEqual(restoredController.state.snapshot, restored)
        XCTAssertTrue(restoredWorker.requests.isEmpty)
        // A saved session closes without writing anything.
        XCTAssertFalse(restoredController.windowShouldClose(restoredController.window))
        XCTAssertEqual(restoredWorker.autosaves, 0)
        XCTAssertEqual(restoredWorker.closeCount, 1)
    }

    func testAutosaveRunsInTheBackgroundAndFailuresStayQuiet() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: false, draft: false))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        XCTAssertEqual(ScreenshotEditorController.autosaveDelay, 0.7, accuracy: 1e-9)
        worker.snapshot = snapshot(id: "shot", width: 321, height: 199, unsaved: true, draft: false)
        worker.autosavedSnapshot = snapshot(id: "shot", width: 321, height: 199, unsaved: false, draft: true)
        try commitCanvasSize("321", "199", in: controller.root)
        waitUntil { !controller.state.busy }
        XCTAssertEqual(controller.window.title, EditorWindowTitle.screenshot, "no Unsaved title; drafts autosave")
        RunLoop.current.run(until: Date().addingTimeInterval(0.3))
        XCTAssertEqual(worker.autosaves, 0, "not before 700 ms")
        waitUntil(timeout: 3) { worker.autosaves == 1 }
        XCTAssertFalse(controller.state.busy, "autosave never blocks editing")
        XCTAssertTrue(controller.state.snapshot?.hasDraft == true)
        XCTAssertFalse(controller.state.snapshot?.unsavedChanges ?? true)
        XCTAssertFalse(worker.requests.contains { $0["operation"] as? String == "save_draft" })

        // A failed autosave stays quiet, as in shipping; quitting still reports.
        worker.failOperation = "autosave_draft"
        worker.autosavedSnapshot = nil
        worker.snapshot = snapshot(id: "shot", width: 300, height: 199, unsaved: true, draft: true)
        try commitCanvasSize("300", "199", in: controller.root)
        waitUntil(timeout: 3) { worker.autosaves == 2 }
        XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true)
        XCTAssertTrue(controller.window.isVisible)
        XCTAssertFalse(labels(in: controller.root).contains { $0.contains("fixture save failed") })
        worker.terminationResult = .failure(AppBridgeError.backend("fixture quit save failed"))
        XCTAssertFalse(controller.prepareForTermination())
        XCTAssertTrue(controller.window.isVisible)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("fixture quit save failed") })
        XCTAssertEqual(worker.closeCount, 0)
    }

    func testClosePersistsBeforeFreeingSession() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: false))
        var order: [String] = []
        worker.onAutosave = { order.append("autosave") }
        worker.onClose = { order.append("close") }
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")

        XCTAssertFalse(controller.windowShouldClose(controller.window))
        XCTAssertEqual(order, ["autosave", "close"], "the draft is written before the session is freed")
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertNil(controller.state.artifactID)
        XCTAssertFalse(controller.window.isVisible)
    }

    func testMenuCloseWindowRunsTheEditorCloseFlush() throws {
        _ = NSApplication.shared
        let placeholder = Selector(("menuPlaceholder:"))
        let menu = AppMainMenu(appName: "Captures", quitTitle: "Quit Captures",
            actions: AppMainMenuActions(target: NSObject(), quit: placeholder, find: placeholder,
                                        findNext: placeholder, findPrevious: placeholder))
        let close = try XCTUnwrap(menu.windowsMenu.items.first { $0.title == "Close Window" })
        XCTAssertEqual(close.keyEquivalent, "w")
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: false))
        var order: [String] = []
        worker.onAutosave = { order.append("autosave") }
        worker.onClose = { order.append("close") }
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")

        // ⌘W sends performClose:, which runs `windowShouldClose` like the close button.
        controller.window.perform(try XCTUnwrap(close.action), with: close)
        XCTAssertEqual(order, ["autosave", "close"], "⌘W flushes the draft before freeing the session")
        XCTAssertNil(controller.state.artifactID)
        XCTAssertFalse(controller.window.isVisible)
    }

    func testPendingEditCannotBeReplacedAndDirtyCompletionRemainsRecoverable() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "first"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "first"), historyRoot: "/native/History")
        worker.deferRequests = true

        try stageCrop(NSRect(x: 13, y: 7, width: 321, height: 199), in: controller)
        try button("Apply crop", in: controller.root).performClick(nil)
        XCTAssertTrue(controller.state.busy)

        controller.present(artifact: artifact(id: "second"), historyRoot: "/native/History")
        XCTAssertEqual(worker.openArtifactIDs, ["first"], "a pending accepted edit must own the session")
        XCTAssertEqual(controller.state.artifactID, "first")

        worker.completePending(with: snapshot(id: "first", width: 321, height: 199,
                                              unsaved: true, draft: false))
        waitUntil { !controller.state.busy }
        XCTAssertEqual(controller.state.artifactID, "first")
        XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true)
        waitUntil(timeout: 3) { worker.autosaves == 1 }
    }

    func testCropOverlayMapsScaledImageCoordinatesAndLatchesSharedAspect() {
        let overlay = EditorCropOverlay(frame: NSRect(x: 0, y: 0, width: 700, height: 400))
        overlay.canvasSize = NSSize(width: 1200, height: 480)
        overlay.imageRect = { NSRect(x: 30, y: 40, width: 600, height: 240) }
        overlay.croppingEnabled = true
        var values: [NSRect] = []
        overlay.onChange = { values.append($0) }
        overlay.begin(at: NSPoint(x: 40, y: 55))
        overlay.end(at: NSPoint(x: 41, y: 55))
        XCTAssertTrue(values.isEmpty, "a click must not replace the candidate with a 1px crop")
        overlay.begin(at: NSPoint(x: 40, y: 55))
        overlay.drag(to: NSPoint(x: 100, y: 75))
        XCTAssertEqual(values.last, NSRect(x: 20, y: 30, width: 120, height: 40))
        overlay.updateModifier(shift: true)
        overlay.drag(to: NSPoint(x: 160, y: 85), shift: true)
        XCTAssertEqual(values.last, NSRect(x: 20, y: 30, width: 240, height: 80))
        overlay.updateModifier(shift: false)
        XCTAssertEqual(values.last, NSRect(x: 20, y: 30, width: 240, height: 60))
        overlay.aspect = 1
        XCTAssertEqual(values.last, NSRect(x: 20, y: 30, width: 240, height: 240))
        overlay.cancelGesture()
        let count = values.count
        overlay.end(at: NSPoint(x: 300, y: 200))
        XCTAssertEqual(values.count, count, "cancelled input cannot later update the fields")
        overlay.aspect = 0
        overlay.begin(at: NSPoint(x: 100, y: 100))
        overlay.end(at: NSPoint(x: -80, y: 600))
        XCTAssertEqual(values.last, NSRect(x: 0, y: 120, width: 140, height: 360))
    }

    func testCropCandidateCancelFailureAndApplyUseOneWorkerTransaction() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 0; _ = sections.sendAction(sections.action, to: sections.target)
        // Shipping's Crop tool is ready at once; there is no Draw crop or X/Y.
        XCTAssertTrue(controller.cropOverlay.croppingEnabled)
        XCTAssertFalse(descendants(in: controller.root).contains {
            ["Crop X", "Crop Y", "Draw crop"].contains(($0 as? NSControl)?.accessibilityLabel() ?? "")
        })
        let fields = try ["Crop width", "Crop height"].map { try field($0, in: controller.root) }
        XCTAssertTrue(fields.allSatisfy { !$0.isEditable }, "shipping shows the size read-only")
        let apply = try button("Apply crop", in: controller.root)
        let clear = try button("Clear", in: controller.root)
        XCTAssertTrue(apply.isHidden && clear.isHidden && fields.allSatisfy(\.isHidden),
                      "the drag hint shows until a crop is dragged")
        XCTAssertTrue(labels(in: controller.root).contains { $0.hasPrefix("Drag over the area you want to keep.") })
        let image = controller.presentedImageRect
        func drag() {
            controller.cropOverlay.begin(at: NSPoint(x: image.minX + image.width * 0.75, y: image.minY + image.height * 0.8))
            controller.cropOverlay.end(at: NSPoint(x: image.minX + image.width * 0.25, y: image.minY + image.height * 0.3))
        }
        let staged = NSRect(x: 160, y: 108, width: 320, height: 180)
        drag()
        XCTAssertEqual(controller.cropSelection, staged)
        XCTAssertEqual(fields.map(\.stringValue), ["320", "180"])
        XCTAssertFalse(apply.isHidden || clear.isHidden)
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertFalse(controller.state.snapshot?.unsavedChanges ?? true)
        XCTAssertNotNil(controller.compareView.afterImage, "a crop candidate keeps the comparison")
        controller.cropOverlay.keyDown(with: try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}"))
        XCTAssertNil(controller.cropSelection, "Escape clears the selection")
        XCTAssertTrue(controller.cropOverlay.croppingEnabled, "the Crop tool stays ready for a new drag")
        XCTAssertTrue(apply.isHidden)
        drag()
        XCTAssertTrue(controller.window.makeFirstResponder(try field("Canvas width", in: controller.root)))
        let escape = try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}")
        XCTAssertFalse(controller.window.performKeyEquivalent(with: escape))
        XCTAssertEqual(controller.cropSelection, staged, "a numeric field owns Escape, not the canvas")
        controller.window.makeFirstResponder(nil)
        controller.window.sendEvent(escape)
        XCTAssertNil(controller.cropSelection)
        XCTAssertNotNil(controller.compareView.afterImage)
        drag()
        clear.performClick(nil)
        XCTAssertNil(controller.cropSelection, "Clear drops the selection without an edit")
        XCTAssertTrue(worker.requests.isEmpty)
        drag()
        worker.failOperation = "crop"
        apply.performClick(nil)
        XCTAssertEqual(worker.requests.count, 1)
        XCTAssertEqual(controller.state.snapshot?.width, 640)
        XCTAssertEqual(controller.cropSelection, staged, "a rejected crop stays staged for a retry")
        XCTAssertEqual(fields.map(\.stringValue), ["320", "180"])
        worker.failOperation = nil; worker.deferRequests = true
        apply.performClick(nil)
        XCTAssertEqual(worker.requests.count, 2)
        XCTAssertEqual(worker.requests.last?["rect"] as? [String: Double],
                       ["x": 160, "y": 108, "width": 320, "height": 180])
        // A brief command leaves the controls alone (greying them all flashed
        // the window) but still runs once; a slow one greys them.
        XCTAssertTrue(apply.isEnabled, "a brief command keeps the controls as they were")
        apply.performClick(nil)
        XCTAssertEqual(worker.requests.count, 2, "a running command ignores another Apply")
        waitUntil { !apply.isEnabled }
        worker.completePending(with: snapshot(id: "shot", width: 320, height: 180, unsaved: true))
        XCTAssertNil(controller.cropSelection)
        XCTAssertTrue(apply.isHidden)
        XCTAssertTrue(controller.cropOverlay.croppingEnabled, "the Crop tool stays ready after Apply crop")
        XCTAssertTrue(controller.state.snapshot?.canUndo == true)
    }

    func testShippingDocumentKeysSaveCopyImageRedoAndApplyCrop() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, canRedo: true))
        var writes: [Data] = []
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, writeClipboard: { writes.append($0); return true })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History",
                           outputDirectory: "/exports")
        let window = controller.window
        // ⇧⌘C copies the edited image (the Copy image button), not the layer.
        XCTAssertTrue(window.performKeyEquivalent(with: try keyEvent(window: window, keyCode: 8,
            characters: "C", modifiers: [.command, .shift])))
        XCTAssertEqual(writes.count, 1)
        XCTAssertTrue(worker.requests.isEmpty)
        // ⌘Y redoes, like ⇧⌘Z.
        XCTAssertTrue(window.performKeyEquivalent(with: try keyEvent(window: window, keyCode: 16,
            characters: "y", modifiers: .command)))
        XCTAssertEqual(worker.requests.map { $0["operation"] as? String }, ["redo"])
        // Return applies a dragged crop, as Escape clears it.
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 0; _ = sections.sendAction(sections.action, to: sections.target)
        let image = controller.presentedImageRect
        controller.cropOverlay.begin(at: NSPoint(x: image.minX + image.width * 0.75, y: image.minY + image.height * 0.8))
        controller.cropOverlay.end(at: NSPoint(x: image.minX + image.width * 0.25, y: image.minY + image.height * 0.3))
        XCTAssertNotNil(controller.cropSelection)
        XCTAssertEqual(try button("Apply crop", in: controller.root).toolTip, "Apply crop (Return)")
        window.makeFirstResponder(nil)
        window.sendEvent(try keyEvent(window: window, keyCode: 36, characters: "\r"))
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "crop")
        XCTAssertEqual(worker.requests.last?["rect"] as? [String: Double],
                       ["x": 160, "y": 108, "width": 320, "height": 180])
        // ⌘S saves from anywhere, a focused field included.
        XCTAssertTrue(window.makeFirstResponder(try field("Saved filename", in: controller.root)))
        XCTAssertTrue(window.performKeyEquivalent(with: try keyEvent(window: window, keyCode: 1,
            characters: "s", modifiers: .command)))
        XCTAssertEqual(worker.exportSaves.count, 1)
    }

    func testCropFieldsViewportCancellationAndMinimumRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showGeometry(in: controller.root)
            try render(controller.root, name: "screenshot-editor-crop-hint-\(appearance)")
            let aspect = try popup("Crop aspect", in: controller.root)
            XCTAssertEqual(aspect.itemTitles, ["Free", "1 : 1", "4 : 3", "3 : 2", "16 : 9"])
            aspect.selectItem(withTitle: "4 : 3"); _ = aspect.sendAction(aspect.action, to: aspect.target)
            let image = controller.presentedImageRect
            controller.cropOverlay.begin(at: NSPoint(x: image.minX + image.width * 0.1, y: image.minY + image.height * 0.2))
            controller.cropOverlay.drag(to: NSPoint(x: image.minX + image.width * 0.5, y: image.minY + image.height * 0.6))
            XCTAssertEqual(controller.cropOverlay.selection, NSRect(x: 64, y: 72, width: 256, height: 192))
            XCTAssertEqual(controller.cropSelection, controller.cropOverlay.selection)
            XCTAssertEqual(try field("Crop width", in: controller.root).stringValue, "256")
            XCTAssertEqual(try field("Crop height", in: controller.root).stringValue, "192")
            try render(controller.root, name: "screenshot-editor-crop-drag-\(appearance)")
            try press("Zoom in", in: controller.root)
            let candidate = controller.cropOverlay.selection
            controller.cropOverlay.end(at: NSPoint(x: 500, y: 400))
            XCTAssertEqual(controller.cropOverlay.selection, candidate, "zoom cancels only the active pointer gesture")
            controller.window.setContentSize(NSSize(width: 1000, height: 780))
            let apply = try button("Apply crop", in: controller.root)
            let scroll = try XCTUnwrap(apply.enclosingScrollView)
            // Layers sits above Properties, and short CI screens clamp this
            // height, so Crop scrolls like shipping's 1fr Properties row.
            apply.scrollToVisible(apply.bounds)
            controller.root.layoutSubtreeIfNeeded()
            XCTAssertTrue(scroll.contentView.bounds.contains(apply.convert(apply.bounds, to: scroll.contentView)))
            try render(controller.root, name: "screenshot-editor-crop-minimum-\(appearance)")
            controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification, object: controller.window))
            XCTAssertTrue(controller.cropOverlay.croppingEnabled, "losing key focus keeps the Crop tool")
            XCTAssertEqual(controller.cropSelection, candidate, "and its staged selection")
            XCTAssertTrue(worker.requests.isEmpty)
            try showDraw(in: controller.root)
            XCTAssertFalse(controller.cropOverlay.croppingEnabled, "leaving the Crop tool cancels crop mode")
            XCTAssertNil(controller.cropSelection, "without applying the selection")
            XCTAssertTrue(worker.requests.isEmpty)
        }
    }

    func testGeometryParsingAndFormattingUseTheSameCommaDecimalLocale() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 640.5, height: 360.25))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, numberLocale: Locale(identifier: "fr_FR"))
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        XCTAssertEqual((try field("Canvas width", in: controller.root)).stringValue, "640,5")
        XCTAssertEqual((try field("Canvas height", in: controller.root)).stringValue, "360,25")
        XCTAssertEqual(controller.cropOverlay.canvasSize, NSSize(width: 640, height: 360),
                       "pointer crops use the rendered pixels, like wgpu, rather than fractional document dimensions")

        try stageCrop(NSRect(x: 1.5, y: 2.25, width: 300.75, height: 150.5), in: controller)
        XCTAssertEqual((try field("Crop width", in: controller.root)).stringValue, "300,75")
        XCTAssertEqual((try field("Crop height", in: controller.root)).stringValue, "150,5")
        try button("Apply crop", in: controller.root).performClick(nil)

        let rect = try XCTUnwrap(worker.requests.last?["rect"] as? [String: Double])
        XCTAssertEqual(rect, ["x": 1.5, "y": 2.25, "width": 300.75, "height": 150.5])
    }

    func testComparisonUsesShippingOptionsAndReencodesAfterEditsAndOptions() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                     worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showOutput(in: controller.root)
        let format = try popup("Format", in: controller.root)
        let quality = try popup("Save quality", in: controller.root)
        let preset = try popup("Compression quality", in: controller.root)
        let maximum = try field("Maximum file size", in: controller.root)
        let unit = try popup("Screenshot file size unit", in: controller.root)
        XCTAssertTrue(preset.isHidden); XCTAssertTrue(maximum.isHidden); XCTAssertTrue(unit.isHidden)
        XCTAssertFalse(labels(in: controller.root).contains("PNG colors"),
                       "shipping derives the PNG palette from the Compress preset")
        XCTAssertNil(descendants(in: controller.root).compactMap { $0 as? NSSegmentedControl }
            .first { $0.accessibilityLabel() == "Output preview image" }, "no Edited/Encoded toggle")
        XCTAssertNil(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
            .first { $0.title == "Preview output" })
        // Shipping `CustomSelect` descriptions for the current format.
        XCTAssertEqual(quality.item(at: 1)?.toolTip, "Smaller PNG with Tiny through Highest quality presets.")
        XCTAssertEqual(quality.item(at: 2)?.toolTip, "Set a hard size limit for the saved file.")
        RunLoop.current.run(until: Date().addingTimeInterval(0.4))
        XCTAssertFalse(controller.comparisonVisible, "Preserve never compares")
        XCTAssertTrue(worker.compares.isEmpty)
        XCTAssertTrue(controller.compareView.isHidden)

        quality.selectItem(withTitle: "Compress"); _ = quality.sendAction(quality.action, to: quality.target)
        format.selectItem(withTitle: ".webp"); _ = format.sendAction(format.action, to: format.target)
        preset.selectItem(withTitle: "Tiny"); _ = preset.sendAction(preset.action, to: preset.target)
        format.selectItem(withTitle: ".jpg"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(preset.titleOfSelectedItem, "Tiny", "format changes retain the chosen preset")
        XCTAssertEqual(quality.item(at: 1)?.toolTip, "Smaller JPEG with Tiny through Highest quality presets.")
        preset.selectItem(withTitle: "Smaller"); _ = preset.sendAction(preset.action, to: preset.target)
        XCTAssertTrue(controller.comparisonPending, "the After side waits for the 280 ms refresh")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.count, 1, "the refresh coalesces option changes")
        let options = try XCTUnwrap(worker.compares.last)
        XCTAssertEqual(options["format"] as? String, "jpeg")
        XCTAssertEqual(options["quality"] as? String, "compress")
        XCTAssertEqual(options["quality_value"] as? UInt64, 70)
        XCTAssertNil(options["max_size_bytes"])
        XCTAssertTrue((options["png"] as? [String: Any])?.isEmpty == true)
        XCTAssertTrue(worker.encodes.isEmpty, "the comparison never occupies the session queue")
        XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true,
                      "encoding does not mutate draft state")
        XCTAssertFalse(controller.compareView.isHidden)
        XCTAssertEqual(controller.compareView.badges.after, "After · 12.3 KB")
        XCTAssertTrue(controller.exportSettingsOpen, "the comparison lives with the export settings")

        try stageCrop(NSRect(x: 3, y: 5, width: 300, height: 200), in: controller)
        try button("Apply crop", in: controller.root).performClick(nil)
        XCTAssertNil(controller.compareView.afterImage, "an accepted edit drops the stale After side")
        XCTAssertEqual(controller.compareView.badges.after, "After · Processing…")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.count, 2)
        format.selectItem(withTitle: ".webp"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertNil(controller.compareView.afterImage, "changed options cannot leave stale output current")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.last?["format"] as? String, "webp")

        // Hide keeps it away until Show before / after or a new quality mode.
        controller.compareView.onDismiss?()
        XCTAssertTrue(controller.comparisonDismissed); XCTAssertTrue(controller.compareView.isHidden)
        let show = try button("Show before / after", in: controller.root)
        XCTAssertFalse(show.isHiddenOrHasHiddenAncestor)
        show.performClick(nil)
        XCTAssertFalse(controller.comparisonDismissed)
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.count, 4)
        controller.compareView.onDismiss?()
        quality.selectItem(withTitle: "Maximum file size"); _ = quality.sendAction(quality.action, to: quality.target)
        XCTAssertFalse(controller.comparisonDismissed, "a new quality mode shows it again")
        XCTAssertFalse(maximum.isHidden)
        XCTAssertEqual(maximum.stringValue, "10"); XCTAssertEqual(unit.titleOfSelectedItem, "MB")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.last?["max_size_bytes"] as? UInt64, 10_000_000)
        unit.selectItem(withTitle: "KB"); _ = unit.sendAction(unit.action, to: unit.target)
        XCTAssertEqual(maximum.stringValue, "10000", "switching units converts the value")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.last?["max_size_bytes"] as? UInt64, 10_000_000)
        let encodedCount = worker.compares.count
        maximum.stringValue = "9"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: maximum))
        waitUntil(timeout: 3) { !controller.comparisonPending }
        XCTAssertEqual(worker.compares.count, encodedCount, "an invalid cap never encodes")
        XCTAssertTrue(controller.compareView.failureMessage?.contains("10 KB") == true)
        XCTAssertFalse(try button("Save", in: controller.root).isEnabled)
        quality.selectItem(withTitle: "Preserve quality"); _ = quality.sendAction(quality.action, to: quality.target)
        XCTAssertFalse(controller.comparisonVisible)
        XCTAssertTrue(controller.compareView.isHidden)
    }

    func testComparisonSplitHandleDragsFromTheCanvasAndTakesShippingRangeKeys() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        controller.window.setContentSize(NSSize(width: 1000, height: 560))
        controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
        try showComparison(controller, worker)
        let compare: CompressionCompareView = controller.compareView
        let host = try XCTUnwrap(compare.superview)
        waitUntil(timeout: 3) {
            compare.mediaRect.width > 1
                && compare.mediaRect == compare.convert(controller.presentedImageRect, from: host)
                && compare.visibleRect.contains(compare.handleRect)
        }
        XCTAssertEqual(compare.split, 0.5)
        let media = compare.mediaRect
        let centre = NSPoint(x: compare.handleRect.midX, y: compare.handleRect.midY)
        // The canvas routes a press on the round handle to the split, not to drawing.
        let parent = try XCTUnwrap(host.superview)
        XCTAssertTrue(host.hitTest(parent.convert(centre, from: compare)) === compare)
        func mouse(_ type: NSEvent.EventType, _ x: CGFloat) throws -> NSEvent {
            try XCTUnwrap(NSEvent.mouseEvent(with: type, location: compare.convert(NSPoint(x: x, y: centre.y), to: nil),
                modifierFlags: [], timestamp: 0, windowNumber: controller.window.windowNumber,
                context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
        }
        var reported: [CGFloat] = []
        compare.onSplitChanged = { reported.append($0) }
        let snapshotBeforeDrag = controller.state.snapshot
        let comparesBeforeDrag = worker.compares.count
        compare.mouseDown(with: try mouse(.leftMouseDown, centre.x))
        compare.mouseDragged(with: try mouse(.leftMouseDragged, media.minX + media.width * 0.4))
        XCTAssertEqual(compare.split, 0.4, accuracy: 0.001)
        compare.mouseUp(with: try mouse(.leftMouseUp, media.minX + media.width * 0.25))
        XCTAssertEqual(compare.split, 0.25, accuracy: 0.001)
        XCTAssertEqual(compare.handleRect.midX, media.minX + media.width * 0.25, accuracy: 0.5)
        XCTAssertFalse(reported.isEmpty)
        XCTAssertTrue(controller.window.firstResponder === compare, "dragging focuses the split")
        XCTAssertEqual(controller.state.snapshot, snapshotBeforeDrag, "moving the split never edits the image")
        XCTAssertEqual(worker.compares.count, comparesBeforeDrag, "moving the split never re-encodes")

        // Shipping's range keys: 0.1 % arrows, a tenth of the span for Page Up/Down, Home/End.
        func key(_ code: UInt16) throws -> NSEvent {
            let functionKeys: [UInt16: String] = [123: "\u{F702}", 124: "\u{F703}", 125: "\u{F701}",
                                                   115: "\u{F729}", 119: "\u{F72B}", 116: "\u{F72C}",
                                                   121: "\u{F72D}"]
            let characters = functionKeys[code] ?? ""
            return try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: [.function],
                timestamp: 0, windowNumber: controller.window.windowNumber, context: nil,
                characters: characters, charactersIgnoringModifiers: characters, isARepeat: false,
                keyCode: code))
        }
        compare.keyDown(with: try key(124)); XCTAssertEqual(compare.split, 0.251, accuracy: 1e-6)
        compare.keyDown(with: try key(125)); XCTAssertEqual(compare.split, 0.25, accuracy: 1e-6)
        compare.keyDown(with: try key(116)); XCTAssertEqual(compare.split, 0.338, accuracy: 1e-6)
        compare.keyDown(with: try key(121)); XCTAssertEqual(compare.split, 0.25, accuracy: 1e-6)
        compare.keyDown(with: try key(119)); XCTAssertEqual(compare.split, 0.94, accuracy: 1e-6)
        compare.keyDown(with: try key(115)); XCTAssertEqual(compare.split, 0.06, accuracy: 1e-6)
        XCTAssertTrue(compare.accessibilityPerformIncrement())
        XCTAssertEqual(compare.split, 0.061, accuracy: 1e-6)
        // Dragging past either end stops at the shipping 6-94 % bounds.
        compare.mouseDown(with: try mouse(.leftMouseDown, compare.handleRect.midX))
        compare.mouseUp(with: try mouse(.leftMouseUp, media.maxX + 40))
        XCTAssertEqual(compare.split, 0.94, accuracy: 1e-6)

        // A drawing tool disables the range and its keys; the handle still drags.
        compare.stripEnabled = false
        XCTAssertFalse(compare.pressSplitKey(.home))
        XCTAssertEqual(compare.split, 0.94, accuracy: 1e-6)
        compare.mouseDown(with: try mouse(.leftMouseDown, compare.handleRect.midX))
        compare.mouseUp(with: try mouse(.leftMouseUp, media.minX + media.width * 0.7))
        XCTAssertEqual(compare.split, 0.7, accuracy: 0.001)
        compare.stripEnabled = true

        // Preserve recentres the split, like shipping `applyQualityMode`.
        let quality = try popup("Save quality", in: controller.root)
        quality.selectItem(withTitle: "Preserve quality"); _ = quality.sendAction(quality.action, to: quality.target)
        XCTAssertEqual(compare.split, 0.5)
        try showComparison(controller, worker)
        XCTAssertEqual(compare.split, 0.5)
    }

    func testOutputSizingControlsSendOptionsLockAspectAndRetainDocument() throws {
        _ = NSApplication.shared
        let original = snapshot(id: "shot", width: 641, height: 359, unsaved: true, draft: true)
        let worker = FakeEditorWorker(snapshot: original)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        let size = try popup("Output size", in: controller.root)
        let width = try field("Custom output width", in: controller.root)
        let height = try field("Custom output height", in: controller.root)
        let lock = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSButton }
            .first { $0.accessibilityLabel() == "Lock output aspect ratio" })
        func settled() {
            waitUntil(timeout: 3) { !controller.comparisonPending }
        }

        size.selectItem(withTitle: "75%"); _ = size.sendAction(size.action, to: size.target)
        XCTAssertTrue(labels(in: controller.root).contains("481 × 269"))
        settled()
        XCTAssertEqual((worker.compares.last?["size"] as? [String: Any])?["mode"] as? String, "percent")
        XCTAssertEqual((worker.compares.last?["size"] as? [String: Any])?["percent"] as? Int, 75)
        XCTAssertNotNil(controller.compareView.afterImage)

        size.selectItem(withTitle: "Custom"); _ = size.sendAction(size.action, to: size.target)
        XCTAssertEqual(width.stringValue, "641"); XCTAssertEqual(height.stringValue, "359")
        XCTAssertNil(controller.compareView.afterImage, "size changes drop the stale After side")
        width.stringValue = "320"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: width))
        XCTAssertEqual(height.stringValue, "179", "locked output dimensions use the document ratio")
        // Shipping `NumberInput` steppers: one step up keeps the lock.
        let stepper = try XCTUnwrap(width as? TokenNumberField)
        stepper.step(up: true)
        XCTAssertEqual(width.stringValue, "321"); XCTAssertEqual(height.stringValue, "180")
        stepper.step(up: false)
        XCTAssertEqual(width.stringValue, "320"); XCTAssertEqual(height.stringValue, "179")
        lock.performClick(nil)
        height.stringValue = "123"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: height))
        XCTAssertEqual(width.stringValue, "320", "unlocked axes change independently")
        settled()
        let custom = try XCTUnwrap(worker.compares.last?["size"] as? [String: Any])
        XCTAssertEqual(custom["mode"] as? String, "custom")
        XCTAssertEqual(custom["width"] as? UInt64, 320); XCTAssertEqual(custom["height"] as? UInt64, 123)
        XCTAssertEqual(controller.state.snapshot, original)
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertTrue(worker.encodes.isEmpty)

        width.stringValue = "16385"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: width))
        let count = worker.compares.count
        settled()
        XCTAssertEqual(worker.compares.count, count)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("100 million pixels") })
        XCTAssertTrue(controller.compareView.failureMessage?.contains("100 million pixels") == true)
        XCTAssertEqual(controller.state.snapshot, original)
        lock.performClick(nil)
        width.stringValue = String(UInt64.max)
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: width))
        XCTAssertTrue(labels(in: controller.root).contains("Invalid size"))
        settled()
        XCTAssertEqual(worker.compares.count, count, "invalid text must not overflow or encode")
        let quality = try popup("Save quality", in: controller.root)
        quality.selectItem(withTitle: "Maximum file size"); _ = quality.sendAction(quality.action, to: quality.target)
        let maximum = try XCTUnwrap(try field("Maximum file size", in: controller.root) as? TokenNumberField)
        maximum.step(up: true)
        XCTAssertEqual(maximum.stringValue, "10.01", "megabytes step by 0.01 like shipping")
        try render(controller.root, name: "screenshot-editor-output-maximum-stepper-light")

    }

    func testOutputCompressionPresetsAreTheOnlyQualityControlAndRetainTheirValue() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showOutput(in: controller.root)
        let mode = try popup("Save quality", in: controller.root)
        let preset = try popup("Compression quality", in: controller.root)
        XCTAssertFalse(descendants(in: controller.root).contains {
            $0.accessibilityLabel() == "Output quality value"
        }, "shipping has no arbitrary numeric compression control")
        XCTAssertTrue(preset.isHidden)
        mode.selectItem(withTitle: "Compress"); _ = mode.sendAction(mode.action, to: mode.target)
        XCTAssertEqual(preset.itemTitles, ["Tiny", "Smaller", "Balanced", "High", "Highest"])
        XCTAssertEqual(preset.titleOfSelectedItem, "Highest")
        // Shipping `SCREENSHOT_QUALITY_OPTIONS` describe each preset per format.
        XCTAssertEqual(preset.item(withTitle: "Tiny")?.toolTip, "Smallest PNG with the most visible dithering.")
        XCTAssertEqual(preset.item(withTitle: "Highest")?.toolTip, "Same pixels, tighter packing. No color reduction.")

        preset.selectItem(withTitle: "Tiny"); _ = preset.sendAction(preset.action, to: preset.target)
        waitUntil(timeout: 3) { !controller.comparisonPending && !worker.compares.isEmpty }
        XCTAssertEqual(worker.compares.last?["quality_value"] as? UInt64, 55)

        let format = try popup("Format", in: controller.root)
        format.selectItem(withTitle: ".jpg"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(preset.titleOfSelectedItem, "Tiny")
        XCTAssertEqual(preset.item(withTitle: "Tiny")?.toolTip, "Smallest file with the most visible compression.")
        format.selectItem(withTitle: ".png"); _ = format.sendAction(format.action, to: format.target)
        for (label, value) in [("Smaller", UInt64(70)), ("Balanced", 85), ("High", 92), ("Highest", 98)] {
            preset.selectItem(withTitle: label); _ = preset.sendAction(preset.action, to: preset.target)
            waitUntil(timeout: 3) { !controller.comparisonPending }
            XCTAssertEqual(worker.compares.last?["quality_value"] as? UInt64, value)
            XCTAssertTrue((worker.compares.last?["png"] as? [String: Any])?.isEmpty == true)
        }
        mode.selectItem(withTitle: "Preserve quality"); _ = mode.sendAction(mode.action, to: mode.target)
        XCTAssertTrue(preset.isHidden)
        mode.selectItem(withTitle: "Compress"); _ = mode.sendAction(mode.action, to: mode.target)
        XCTAssertEqual(preset.titleOfSelectedItem, "Highest", "mode changes retain the preset")
        XCTAssertEqual(preset.itemTitles, ["Tiny", "Smaller", "Balanced", "High", "Highest"])
        XCTAssertEqual(controller.state.snapshot?.hasDraft, true)
        XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true)
    }

    func testTrimControlsUseSharedGeometryAndInvalidateOutput() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fixture = try makeHistoryFixture()
            defer { try? FileManager.default.removeItem(at: fixture.root) }
            let worker = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            let initial = try XCTUnwrap(controller.state.snapshot)
            try commitCanvasSize("10", "5", in: controller.root)
            waitUntil { controller.state.snapshot?.width == 10 && !controller.state.busy }
            try showComparison(controller)
            let encoded = try XCTUnwrap(controller.compareView.afterImage)
            // Trim edges lives in the header Canvas toolbar, as in shipping.
            let trim = try button("Trim edges", in: controller.root)
            XCTAssertNil(trim.enclosingScrollView)
            XCTAssertFalse(trim.isHiddenOrHasHiddenAncestor)
            try render(controller.root, name: "screenshot-editor-trim-minimum-\(appearance)")
            trim.performClick(nil)
            XCTAssertTrue(controller.state.busy, "one shared command owns busy state")
            waitUntil { !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.width, initial.width)
            XCTAssertEqual(controller.state.snapshot?.height, initial.height)
            XCTAssertEqual(controller.state.snapshot?.layers, initial.layers)
            waitUntil(timeout: 5) {
                controller.compareView.afterImage.map { $0 !== encoded } == true && !controller.comparisonPending
            }
            XCTAssertEqual(controller.compareView.afterImage?.width, Int(initial.width),
                           "trim re-encodes the After side from the new pixels")
            try render(controller.root, name: "screenshot-editor-trim-applied-\(appearance)")
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.width, 10)
            XCTAssertEqual(controller.state.snapshot?.height, 5)
            try press("Redo", in: controller.root)
            waitUntil { !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.width, initial.width)
        }
    }

    func testTrimFailureRetainsAcceptedStateAndCanRetry() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let initial = snapshot(id: "shot", width: 640, height: 360)
            let worker = FakeEditorWorker(snapshot: initial)
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            let trim = try button("Trim edges", in: controller.root)
            worker.failOperation = "trim_canvas"
            worker.failureMessage = "The trimmed canvas exceeds the image dimension limit. The accepted pixels and draft are unchanged."
            trim.performClick(nil)
            XCTAssertEqual(controller.state.snapshot, initial)
            XCTAssertTrue(trim.isEnabled)
            try render(controller.root, name: "screenshot-editor-trim-error-minimum-\(appearance)")
            worker.failOperation = nil
            trim.performClick(nil)
            XCTAssertEqual(worker.requests.filter { $0["operation"] as? String == "trim_canvas" }.count, 2)
        }
    }

    func testCanvasBackgroundControlsCommitRestoreAndCopyTransparentPixels() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fixture = try makeHistoryFixture()
            defer { try? FileManager.default.removeItem(at: fixture.root) }
            let worker = EditorWorker()
            var copied: Data?
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: worker, writeClipboard: { copied = $0; return true })
            defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            try commitCanvasSize("10", "5", in: controller.root)
            waitUntil { controller.state.snapshot?.width == 10 && !controller.state.busy }
            let layers = controller.state.snapshot?.layers
            try showComparison(controller)
            let encoded = try XCTUnwrap(controller.compareView.afterImage)
            // Shipping's header Background color trigger opens the canvas background card.
            try showBackgroundCard(in: controller.root)
            let solid = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSButton }
                .first { $0.accessibilityLabel() == "Solid background" })
            let blue = try swatchButton("Canvas background: #2d9cff", in: controller.root)
            let red = try swatchButton("Canvas background: #ff3b5c", in: controller.root)
            let white = try swatchButton("Canvas background: #ffffff", in: controller.root)
            XCTAssertEqual(solid.state, .on)
            XCTAssertEqual(controller.state.snapshot?.background, "#f7f7f5", "opening the card is not an edit")
            XCTAssertFalse(blue.active)
            blue.performClick(nil)
            // performClick pumps AppKit; a fast real worker can finish before
            // it returns. Accepted pending work and already-applied work are valid.
            XCTAssertTrue(controller.state.busy || controller.state.snapshot?.background == "#2d9cff",
                          "a swatch applies at once, without Apply")
            XCTAssertTrue(solid.isEnabled, "the card stays live while a change applies")
            waitUntil { !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.background, "#2d9cff")
            XCTAssertTrue(blue.active); XCTAssertFalse(red.active)
            waitUntil(timeout: 5) {
                controller.compareView.afterImage.map { $0 !== encoded } == true && !controller.comparisonPending
            }
            XCTAssertEqual(controller.state.snapshot?.layers, layers)
            try render(controller.root, name: "screenshot-editor-background-solid-\(appearance)")

            // Re-choosing the current swatch adds no undo step; a choice made while
            // the worker is busy queues, and only the latest one applies.
            blue.performClick(nil)
            waitUntil { !controller.state.busy }
            red.performClick(nil)
            XCTAssertTrue(controller.state.busy || controller.state.snapshot?.background == "#ff3b5c")
            white.performClick(nil)
            XCTAssertTrue(white.active, "the queued choice shows at once")
            waitUntil(timeout: 5) {
                !controller.state.busy && controller.state.snapshot?.background == "#ffffff"
            }
            solid.performClick(nil)
            XCTAssertEqual(solid.state, .off)
            waitUntil { !controller.state.busy }
            XCTAssertNil(controller.state.snapshot?.background)
            XCTAssertTrue(white.active, "swatches keep the last solid color")
            try render(controller.root, name: "screenshot-editor-background-transparent-\(appearance)")
            for expected in ["#ffffff", "#ff3b5c", "#2d9cff", "#f7f7f5"] {
                try press("Undo", in: controller.root)
                waitUntil { !controller.state.busy }
                XCTAssertEqual(controller.state.snapshot?.background, expected)
                XCTAssertEqual(solid.state, .on)
            }
            for _ in 0..<4 {
                try press("Redo", in: controller.root)
                waitUntil { !controller.state.busy }
            }
            XCTAssertNil(controller.state.snapshot?.background)
            XCTAssertEqual(solid.state, .off)
            // Solid on restores the last solid color.
            solid.performClick(nil)
            waitUntil { !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.background, "#ffffff")
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy }
            XCTAssertNil(controller.state.snapshot?.background)
            try showOutput(in: controller.root)
            try copyButton(in: controller.root).performClick(nil)
            waitUntil { !controller.state.busy && copied != nil }
            let bitmap = try XCTUnwrap(NSBitmapImageRep(data: XCTUnwrap(copied)))
            XCTAssertEqual(bitmap.pixelsWide, 10); XCTAssertEqual(bitmap.pixelsHigh, 5)
            XCTAssertEqual(try XCTUnwrap(bitmap.colorAt(x: 9, y: 4)).alphaComponent, 0)
            XCTAssertEqual(try XCTUnwrap(bitmap.colorAt(x: 2, y: 1)).alphaComponent, 1)
            // Edits autosave the draft, as in shipping; closing flushes it.
            waitUntil(timeout: 5) { !controller.state.busy && controller.state.snapshot?.hasDraft == true }
            _ = controller.windowShouldClose(controller.window)
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            XCTAssertNil(controller.state.snapshot?.background)
            XCTAssertEqual(controller.state.snapshot?.layers, layers)
        }
    }

    func testCopyUsesEditedPixelsIgnoresExportOptionsAndPreservesOutputAndDraftState() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let original = snapshot(id: "shot", unsaved: true, draft: true)
            let worker = FakeEditorWorker(snapshot: original)
            var writes: [Data] = []; var clipboardAvailable = true
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: worker, writeClipboard: { png in writes.append(png); return clipboardAvailable })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showComparison(controller, worker)
            let encoded = try XCTUnwrap(controller.compareView.afterImage)
            let compared = worker.compares.count
            let copy = try copyButton(in: controller.root)
            XCTAssertEqual(copy.accessibilityLabel(), "Copy image")
            copy.performClick(nil)
            XCTAssertTrue(controller.compareView.afterImage === encoded, "Copy must not replace the comparison")
            XCTAssertEqual(worker.compares.count, compared)
            XCTAssertEqual(writes.count, 1)
            XCTAssertEqual(copy.accessibilityLabel(), "Copied", "Copy confirms on its button, like shipping")
            try render(controller.root, name: "screenshot-editor-clipboard-success-\(appearance)")

            let format = try popup("Format", in: controller.root)
            format.selectItem(withTitle: ".jpg"); _ = format.sendAction(format.action, to: format.target)
            let quality = try popup("Save quality", in: controller.root)
            quality.selectItem(withTitle: "Maximum file size"); _ = quality.sendAction(quality.action, to: quality.target)
            (try field("Maximum file size", in: controller.root)).stringValue = "invalid"
            clipboardAvailable = false
            copy.performClick(nil)
            let options = try XCTUnwrap(worker.encodes.last)
            XCTAssertEqual(options["format"] as? String, "png")
            XCTAssertEqual(options["quality"] as? String, "preserve")
            XCTAssertTrue(options["max_size_bytes"] is NSNull)
            XCTAssertTrue((options["png"] as? [String: Any])?["max_colors"] is NSNull)
            XCTAssertTrue(labels(in: controller.root).contains { $0.contains("clipboard is unavailable") })
            XCTAssertFalse(controller.state.busy); XCTAssertTrue(copy.isEnabled)
            try render(controller.root, name: "screenshot-editor-clipboard-error-minimum-\(appearance)")
            clipboardAvailable = true; copy.performClick(nil)
            XCTAssertEqual(writes.count, 3)
            worker.failEncode = true; copy.performClick(nil)
            XCTAssertEqual(writes.count, 3, "encoding failure must not touch the clipboard")
            XCTAssertFalse(controller.state.busy); XCTAssertTrue(copy.isEnabled)
            XCTAssertEqual(controller.state.snapshot, original)
            XCTAssertTrue(worker.requests.isEmpty && worker.saves.isEmpty)
        }
    }

    func testSaveDuringCopyCoalescesAndRunsAfterCopySuccessOrFailure() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            for failure in ["none", "encode", "clipboard"] {
                let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true))
                worker.deferEncodes = true; worker.deferExportSaves = true
                let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                    worker: worker, writeClipboard: { _ in failure != "clipboard" })
                defer { controller.window.orderOut(nil) }
                controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History",
                                   outputDirectory: "/exports")
                let copy = try copyButton(in: controller.root)
                let save = try button("Save", in: controller.root)
                let freehand = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
                    .first { $0.accessibilityLabel() == "Freehand (P)" })
                let filename = try field("Saved filename", in: controller.root)
                copy.performClick(nil)
                XCTAssertTrue(controller.state.busy)
                // Shipping's Copy greys nothing, so the editor doesn't flash.
                XCTAssertTrue(copy.isEnabled && freehand.isEnabled && filename.isEnabled)
                XCTAssertTrue(save.isEnabled); XCTAssertEqual(save.title, "Save")
                save.performClick(nil); save.performClick(nil)
                XCTAssertTrue(worker.exportSaves.isEmpty, "Save waits for Copy, not the other way around")
                filename.stringValue = "latest-request"
                controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification,
                                                              object: filename))
                worker.failEncode = failure == "encode"
                worker.completePendingEncode()
                XCTAssertEqual(worker.exportSaves.count, 1, "repeated Save clicks coalesce even after Copy fails")
                XCTAssertEqual((worker.exportSaves.last?["plan"] as? [String: Any])?["path"] as? String,
                               "/exports/latest-request.png", "the queued Save validates current inputs")
                XCTAssertTrue(controller.state.busy)
                XCTAssertEqual(save.title, "Saving…"); XCTAssertFalse(save.isEnabled)
                XCTAssertFalse(copy.isEnabled)
                // Save greys the export bar at once and the editor only once it runs long.
                XCTAssertFalse(filename.isEnabled); XCTAssertTrue(freehand.isEnabled)
                copy.performClick(nil); save.performClick(nil)
                XCTAssertEqual(worker.encodes.count, 1, "Copy cannot queue during Save")
                XCTAssertEqual(worker.exportSaves.count, 1)
                try render(controller.root, name: "screenshot-editor-queued-save-\(failure)-\(appearance)")
                waitUntil(timeout: ScreenshotEditorController.busyControlsDelay + 2) { !freehand.isEnabled }
                worker.completePendingExportSave()
                XCTAssertFalse(controller.state.busy)
                XCTAssertEqual(save.title, "Save"); XCTAssertTrue(copy.isEnabled)
                XCTAssertTrue(freehand.isEnabled && filename.isEnabled)
            }
        }
    }

    func testQueuedSaveRevalidatesInvalidFilenameAfterCopy() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        worker.deferEncodes = true
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker,
                                                    writeClipboard: { _ in true })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try copyButton(in: controller.root).performClick(nil)
        try button("Save", in: controller.root).performClick(nil)
        let filename = try field("Saved filename", in: controller.root)
        filename.stringValue = "invalid/name"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        worker.completePendingEncode()
        XCTAssertTrue(worker.exportSaves.isEmpty)
        XCTAssertFalse(controller.state.busy)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("filename") })
        filename.stringValue = "recovered"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        try button("Save", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.exportSaves.count, 1, "invalid queued Save does not get stuck or retry itself")
    }

    func testAsyncQuitDrainsCopyAndQueuedSaveBeforeItsFailureAwareBarrier() throws {
        _ = NSApplication.shared
        for copyFails in [false, true] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, layers: [captureLayer("shot")]))
            worker.deferEncodes = true; worker.deferExportSaves = true
            var writes = 0, historyChanges = 0, replies: [Bool] = []
            let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                worker: worker, didSaveCopy: { historyChanges += 1 },
                writeClipboard: { _ in writes += 1; return true })
            var presence: [Set<String>] = []
            controller.presenceChanged = { presence.append($0) }
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try copyButton(in: controller.root).performClick(nil)
            try button("Save", in: controller.root).performClick(nil)
            try button("Save", in: controller.root).performClick(nil)
            XCTAssertFalse(controller.prepareForTermination(), "synchronous restart refuses pending UI work")
            XCTAssertTrue(worker.terminationTextInputs.isEmpty)
            XCTAssertFalse(controller.windowShouldClose(controller.window))
            waitUntil { !controller.window.isVisible }
            XCTAssertEqual(worker.closeCount, 0, "retain the hidden session until callbacks drain")

            let finished = expectation(description: "failed final draft cancels Quit")
            worker.terminationResult = .failure(AppBridgeError.backend("disk unavailable"))
            controller.prepareForTermination { accepted in
                XCTAssertTrue(Thread.isMainThread)
                replies.append(accepted); finished.fulfill()
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
            XCTAssertTrue(worker.terminationTextInputs.isEmpty && replies.isEmpty)
            worker.failEncode = copyFails
            worker.completePendingEncode()
            XCTAssertEqual(writes, copyFails ? 0 : 1)
            XCTAssertEqual(worker.exportSaves.count, 1, "Save follows successful or failed Copy")
            RunLoop.current.run(until: Date().addingTimeInterval(0.05))
            XCTAssertTrue(worker.terminationTextInputs.isEmpty, "the barrier must still wait for Save")
            worker.completePendingExportSave()
            wait(for: [finished], timeout: 5)
            XCTAssertEqual(replies, [false])
            XCTAssertEqual(controller.presentArtifactID, "shot", "a veto retains the open owner for a later snapshot")
            XCTAssertEqual(historyChanges, 1, "accepted Save retains its History callback")
            XCTAssertTrue(controller.window.isVisible)
            XCTAssertEqual(controller.state.artifactID, "shot")
            XCTAssertEqual(presence, [["shot"], [], ["shot"]], "failed Quit restores mini-preview presence")
            XCTAssertTrue(try copyButton(in: controller.root).isEnabled)
            XCTAssertEqual(worker.closeCount, 0)

            worker.terminationResult = .success(())
            let retried = expectation(description: "retry final draft only")
            controller.prepareForTermination { accepted in
                replies.append(accepted); retried.fulfill()
            }
            wait(for: [retried], timeout: 5)
            XCTAssertEqual(replies, [false, true])
            XCTAssertEqual(worker.encodes.count, 1)
            XCTAssertEqual(worker.exportSaves.count, 1)
            XCTAssertEqual(historyChanges, 1, "retry never repeats completed output")
            XCTAssertNil(controller.state.artifactID)
            XCTAssertFalse(controller.window.isVisible)
            XCTAssertEqual(presence, [["shot"], [], ["shot"], []])
        }
    }

    func testCloseHidesPendingCopyAndReopensAfterQueuedSaveAndBackgroundDrain() throws {
        _ = NSApplication.shared
        XCTAssertEqual(ScreenshotEditorController.closeDelay, 0.4, accuracy: 1e-9)
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true))
            worker.deferEncodes = true; worker.deferExportSaves = true; worker.deferRequests = true
            var order: [String] = []
            worker.onAutosave = { order.append("draft") }
            worker.onClose = { order.append("close") }
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: worker, didSaveCopy: { order.append("save") },
                writeClipboard: { _ in order.append("copy"); return true })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showBackgroundCard(in: controller.root)
            let blue = try swatchButton("Canvas background: #2d9cff", in: controller.root)
            try copyButton(in: controller.root).performClick(nil)
            try button("Save", in: controller.root).performClick(nil)
            blue.performClick(nil)
            XCTAssertFalse(controller.windowShouldClose(controller.window))
            XCTAssertTrue(controller.window.isVisible, "pending work gets the visible grace period")
            XCTAssertFalse(controller.windowShouldClose(controller.window))
            waitUntil { !controller.window.isVisible }
            XCTAssertEqual(controller.state.artifactID, "shot")
            XCTAssertNil(controller.presentArtifactID)
            XCTAssertFalse(blue.isEnabled)
            XCTAssertTrue(order.isEmpty)
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            XCTAssertEqual(worker.openArtifactIDs, ["shot"], "reopen waits for accepted work")
            worker.completePendingEncode()
            XCTAssertEqual(order, ["copy"])
            worker.completePendingExportSave()
            waitUntil { worker.requests.last?["operation"] as? String == "set_background" }
            XCTAssertEqual(worker.requests.last?["color"] as? String, "#2d9cff")
            XCTAssertEqual(order, ["copy", "save"])
            worker.completePending(with: snapshot(id: "shot", background: "#2d9cff", unsaved: true))
            waitUntil { worker.openArtifactIDs.count == 2 }
            XCTAssertEqual(order, ["copy", "save", "draft", "close"])
            XCTAssertEqual(worker.exportSaves.count, 1)
            XCTAssertEqual(controller.state.snapshot?.background, "#2d9cff")
            XCTAssertTrue(controller.window.isVisible)
            try render(controller.root, name: "screenshot-editor-close-reopened-\(appearance)")
        }
    }

    func testAsyncQuitDrainsLatestQueuedBackgroundBeforeBarrier() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        worker.deferRequests = true
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showBackgroundCard(in: controller.root)
        try swatchButton("Canvas background: #2d9cff", in: controller.root).performClick(nil)
        try swatchButton("Canvas background: #ff3b5c", in: controller.root).performClick(nil)
        let finished = expectation(description: "drain latest queued background before Quit")
        controller.prepareForTermination { accepted in XCTAssertTrue(accepted); finished.fulfill() }
        XCTAssertTrue(worker.terminationTextInputs.isEmpty)
        worker.completePending(with: snapshot(id: "shot", background: "#2d9cff", unsaved: true))
        waitUntil { worker.requests.count == 2 }
        XCTAssertEqual(worker.requests.last?["color"] as? String, "#ff3b5c")
        XCTAssertTrue(worker.terminationTextInputs.isEmpty)
        worker.completePending(with: snapshot(id: "shot", background: "#ff3b5c", unsaved: true))
        wait(for: [finished], timeout: 5)
        XCTAssertEqual(worker.terminationTextInputs.count, 1)
    }

    func testRealClipboardContainsCroppedEditedPngAfterWorkerCloseWithoutCopyPersistence() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let originalURL = fixture.history.appendingPathComponent(fixture.id).appendingPathComponent("capture.png")
        let original = try Data(contentsOf: originalURL)
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let worker = EditorWorker()
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, writeClipboard: { png in
                pasteboard.clearContents(); return pasteboard.setData(png, forType: .png)
            })
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }
        try stageCrop(NSRect(x: 2, y: 1, width: 4, height: 2), in: controller)
        try button("Apply crop", in: controller.root).performClick(nil)
        waitUntil { controller.state.snapshot?.width == 4 && !controller.state.busy }
        let edited = controller.state.snapshot
        // Copy is available while editing geometry, without switching to Output.
        try copyButton(in: controller.root).performClick(nil)
        waitUntil { !controller.state.busy && pasteboard.data(forType: .png) != nil }
        let png = try XCTUnwrap(pasteboard.data(forType: .png))
        let bitmap = try XCTUnwrap(NSBitmapImageRep(data: png))
        XCTAssertEqual(bitmap.pixelsWide, 4); XCTAssertEqual(bitmap.pixelsHigh, 2)
        // Check encoded samples, not AppKit's display-profile conversion of an
        // untagged PNG. Opaque lossless PNGs pack as 24-bit RGB (`!hasAlpha`).
        var pixel = [UInt](repeating: 0, count: bitmap.samplesPerPixel)
        bitmap.getPixel(&pixel, atX: 0, y: 0)
        let rgba = bitmap.hasAlpha ? pixel : pixel + [255]
        XCTAssertEqual(rgba, [62, 71, 19, 255])
        XCTAssertEqual(controller.state.snapshot, edited)
        XCTAssertFalse(FileManager.default.fileExists(atPath: fixture.drafts.path))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: fixture.history.path), [fixture.id])
        XCTAssertEqual(try Data(contentsOf: originalURL), original)
        worker.close(); EditorWorker.flush()
        XCTAssertEqual(pasteboard.data(forType: .png), png, "pasteboard owns bytes after the editor worker closes")
    }

    func testRealClipboardImageReplacesRetainedLayerAndPersistsOwnedPixels() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let originalURL = fixture.history.appendingPathComponent(fixture.id).appendingPathComponent("capture.png")
        let original = try Data(contentsOf: originalURL)
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let worker = EditorWorker()
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, layerPasteboard: pasteboard)
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }
        func shortcut(_ key: String, _ code: UInt16, shift: Bool = false) throws {
            XCTAssertTrue(controller.window.performKeyEquivalent(with: try keyEvent(
                window: controller.window, keyCode: code, characters: key,
                modifiers: shift ? [.command, .shift] : .command)))
        }
        pasteboard.clearContents(); XCTAssertTrue(pasteboard.setData(original, forType: .png))
        try shortcut("v", 9)
        waitUntil { controller.state.snapshot?.layers.count == 2 && !controller.state.busy }
        let imported = try XCTUnwrap(controller.state.snapshot?.layers.first)
        XCTAssertEqual(imported.name, "Clipboard image")
        XCTAssertEqual(imported.width, 7); XCTAssertEqual(imported.height, 3)
        XCTAssertEqual(controller.state.snapshot?.height, 6, "Add images expands below the original")
        try shortcut("c", 8)
        waitUntil { !controller.state.busy && controller.state.snapshot?.canPasteLayer == true }
        XCTAssertNil(pasteboard.string(forType: .string), "no visible clipboard token")
        try shortcut("v", 9)
        try shortcut("v", 9) // Accepted before the first worker completion.
        waitUntil { controller.state.snapshot?.layers.count == 4 && !controller.state.busy }
        let twice = try XCTUnwrap(controller.state.snapshot?.layers.first { $0.x == imported.x + 48 })
        XCTAssertEqual(twice.x, imported.x + 48); XCTAssertEqual(twice.y, imported.y + 48)
        try shortcut("z", 6)
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        try shortcut("z", 6)
        waitUntil { controller.state.snapshot?.layers.count == 2 && !controller.state.busy }
        try shortcut("z", 6, shift: true)
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        let pasted = try XCTUnwrap(controller.state.snapshot?.layers.first)
        XCTAssertEqual(pasted.x, imported.x + 24); XCTAssertEqual(pasted.y, imported.y + 24)

        // Redo restores the document, not the pasted layer's selection. Select
        // that row explicitly before checking external-image placement below it.
        try table("Screenshot layers", in: controller.root)
            .selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, pasted.id)

        // External replacement must import pixels, not reuse the old snapshot's
        // next 48px offset. Text/HTML-only copying must not paste that snapshot.
        pasteboard.clearContents(); XCTAssertTrue(pasteboard.setString("ordinary text", forType: .string))
        try shortcut("v", 9)
        XCTAssertEqual(controller.state.snapshot?.layers.count, 3)
        pasteboard.clearContents(); XCTAssertTrue(pasteboard.setData(original, forType: .png))
        try shortcut("v", 9)
        waitUntil { controller.state.snapshot?.layers.count == 4 && !controller.state.busy }
        let external = try XCTUnwrap(controller.state.snapshot?.layers.first)
        XCTAssertEqual(external.name, "Clipboard image")
        XCTAssertEqual(external.y, pasted.y + (pasted.height ?? 0))
        try shortcut("z", 6)
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        try shortcut("z", 6, shift: true)
        waitUntil { controller.state.snapshot?.layers.count == 4 && !controller.state.busy }
        XCTAssertEqual(controller.state.snapshot?.layers.first?.id, external.id)
        try worker.prepareForTermination().get()
        let reopened = EditorWorker()
        defer { reopened.close(); EditorWorker.flush() }
        let restored = expectation(description: "clipboard draft restored")
        reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                      artifactID: fixture.id) { result in
            guard case .success(let presentation) = result else { XCTFail("draft open failed"); restored.fulfill(); return }
            XCTAssertEqual(presentation.snapshot.layers.count, 4)
            XCTAssertEqual(presentation.snapshot.layers.first?.id, external.id)
            XCTAssertFalse(presentation.snapshot.canPasteLayer, "snapshot clipboard is session-local")
            restored.fulfill()
        }
        wait(for: [restored], timeout: 5)
        XCTAssertEqual(try Data(contentsOf: originalURL), original)
    }

    func testRepeatedImageImportsQueueOwnedClipboardPickerAndDropBatches() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let originalURL = fixture.history.appendingPathComponent(fixture.id).appendingPathComponent("capture.png")
        let original = try Data(contentsOf: originalURL)
        let first = fixture.root.appendingPathComponent("First.tiff")
        let second = fixture.root.appendingPathComponent("Second.tiff")
        let corrupt = fixture.root.appendingPathComponent("Corrupt.png")
        let tall = fixture.root.appendingPathComponent("Tall.tiff")
        let colorSpace = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        try writeTiff(url: first, width: 3, height: 2,
            bytes: Array(repeating: [31, 70, 133, 255], count: 6).flatMap { $0 },
            colorSpace: colorSpace, bitsPerPixel: 32, alpha: .last)
        try writeTiff(url: second, width: 1, height: 4,
            bytes: Array(repeating: [219, 19, 53, 255], count: 4).flatMap { $0 },
            colorSpace: colorSpace, bitsPerPixel: 32, alpha: .last)
        try writeTiff(url: tall, width: 1, height: 16_384,
            bytes: Array(repeating: [53, 127, 19, 255], count: 16_384).flatMap { $0 },
            colorSpace: colorSpace, bitsPerPixel: 32, alpha: .last)
        try Data("not an image".utf8).write(to: corrupt)
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let started = DispatchSemaphore(value: 0)
        let resume = DispatchSemaphore(value: 0)
        defer { resume.signal() }
        let worker = EditorWorker()
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker,
            imagePicker: { _, completion in completion([first]) },
            imageDecoder: { url in
                if url == second {
                    started.signal()
                    guard resume.wait(timeout: .now() + 10) == .success else {
                        throw AppBridgeError.backend("Test decoder was not released")
                    }
                }
                return try EditorImageDecoder.decode(url)
            }, layerPasteboard: pasteboard)
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }
        func shortcut(_ key: String, _ code: UInt16) throws {
            XCTAssertTrue(controller.window.performKeyEquivalent(with: try keyEvent(
                window: controller.window, keyCode: code, characters: key, modifiers: .command)))
        }
        // Hold the first batch mid-decode. All later input must be accepted
        // without cancelling it, losing a batch or rereading the clipboard.
        XCTAssertTrue(controller.handleFileDrop(.drop, urls: [first, second], at: .zero))
        XCTAssertEqual(started.wait(timeout: .now() + 2), .success)
        XCTAssertTrue(controller.handleFileDrop(.drop, urls: [first, corrupt], at: .zero))
        XCTAssertTrue(controller.handleFileDrop(.drop, urls: [tall], at: .zero))
        try showLayers(in: controller.root)
        let add = try button("Add image layer", in: controller.root)
        XCTAssertTrue(add.isEnabled)
        add.performClick(nil)
        // Picker completion uses the main queue; drain it before the next paste.
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        pasteboard.clearContents(); XCTAssertTrue(pasteboard.setData(original, forType: .png))
        try shortcut("v", 9)
        pasteboard.clearContents(); XCTAssertTrue(pasteboard.setString("replacement", forType: .string))
        resume.signal()
        waitUntil(timeout: 5) { controller.state.snapshot?.layers.count == 5 && !controller.state.busy }
        let imported = try XCTUnwrap(controller.state.snapshot)
        XCTAssertEqual(imported.layers.prefix(4).map(\.name), ["Clipboard image", "First", "Second", "First"])
        XCTAssertEqual(imported.width, 7); XCTAssertEqual(imported.height, 14)
        let frame = try canvasPreviewImage(in: controller.root)
        XCTAssertEqual(rgba(frame, x: 2, y: 3), [31, 70, 133, 255])
        XCTAssertEqual(rgba(frame, x: 3, y: 8), [219, 19, 53, 255])
        XCTAssertEqual(rgba(frame, x: 2, y: 9), [31, 70, 133, 255])
        XCTAssertEqual(rgba(frame, x: 2, y: 12), [62, 71, 19, 255])
        // Decode and render failures contribute neither pixels nor Undo steps.
        for count in [4, 3, 1] {
            try shortcut("z", 6)
            waitUntil { controller.state.snapshot?.layers.count == count && !controller.state.busy }
        }
        XCTAssertFalse(controller.state.snapshot?.canUndo == true)
        XCTAssertEqual(try Data(contentsOf: originalURL), original)
    }

    func testRealClipboardBatchIsAtomicAcrossDecodeFailureUndoAndOwnedDraftReopen() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let originalURL = fixture.history.appendingPathComponent(fixture.id).appendingPathComponent("capture.png")
        let original = try Data(contentsOf: originalURL)
        let first = fixture.root.appendingPathComponent("First é.tiff")
        let second = fixture.root.appendingPathComponent("Second #.tiff")
        let corrupt = fixture.root.appendingPathComponent("Corrupt.png")
        let colorSpace = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        try writeTiff(url: first, width: 3, height: 2,
            bytes: Array(repeating: [31, 70, 133, 255], count: 6).flatMap { $0 },
            colorSpace: colorSpace, bitsPerPixel: 32, alpha: .last)
        try writeTiff(url: second, width: 1, height: 4,
            bytes: Array(repeating: [219, 19, 53, 255], count: 4).flatMap { $0 },
            colorSpace: colorSpace, bitsPerPixel: 32, alpha: .last)
        try Data("not an image".utf8).write(to: corrupt)
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let worker = EditorWorker()
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, layerPasteboard: pasteboard)
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }
        func shortcut(_ key: String, _ code: UInt16, shift: Bool = false) throws {
            XCTAssertTrue(controller.window.performKeyEquivalent(with: try keyEvent(
                window: controller.window, keyCode: code, characters: key,
                modifiers: shift ? [.command, .shift] : .command)))
        }
        func publish(_ urls: [URL]) {
            let items = urls.map { url -> NSPasteboardItem in
                let item = NSPasteboardItem()
                XCTAssertTrue(item.setString(url.absoluteString, forType: .fileURL))
                return item
            }
            pasteboard.clearContents(); XCTAssertTrue(pasteboard.writeObjects(items))
        }
        publish([first, second]); try shortcut("v", 9)
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        let imported = try XCTUnwrap(controller.state.snapshot)
        XCTAssertEqual(imported.layers.prefix(2).map(\.name), ["Second #", "First é"])
        XCTAssertEqual(imported.width, 7); XCTAssertEqual(imported.height, 9)
        let frame = try canvasPreviewImage(in: controller.root)
        XCTAssertEqual(rgba(frame, x: 2, y: 3), [31, 70, 133, 255])
        XCTAssertEqual(rgba(frame, x: 3, y: 8), [219, 19, 53, 255])
        XCTAssertTrue(controller.window.firstResponder === controller.selectionOverlay,
                      "asynchronous import must return document keys to the canvas")
        try shortcut("z", 6)
        waitUntil { controller.state.snapshot?.layers.count == 1 && !controller.state.busy }
        XCTAssertTrue(controller.state.snapshot?.canRedo == true)
        XCTAssertFalse(controller.state.snapshot?.canUndo == true)

        // The valid first file must not become a partial edit when decoding
        // the second fails; the preceding batch remains available to Redo.
        publish([first, corrupt]); try shortcut("v", 9)
        waitUntil { labels(in: controller.root).contains { $0.contains("could not be loaded") } }
        XCTAssertEqual(controller.state.snapshot?.layers.count, 1)
        XCTAssertTrue(controller.state.snapshot?.canRedo == true)
        XCTAssertFalse(controller.state.snapshot?.canUndo == true)
        try shortcut("z", 6, shift: true)
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        XCTAssertEqual(controller.state.snapshot?.layers, imported.layers)
        try shortcut("z", 6)
        waitUntil { controller.state.snapshot?.layers.count == 1 && !controller.state.busy }
        publish([first, second]); try shortcut("v", 9)
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        let retried = try XCTUnwrap(controller.state.snapshot)
        try FileManager.default.removeItem(at: first)
        try FileManager.default.removeItem(at: second)
        try worker.prepareForTermination().get()
        let reopened = EditorWorker()
        defer { reopened.close(); EditorWorker.flush() }
        let restored = expectation(description: "clipboard batch draft restored")
        reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                      artifactID: fixture.id) { result in
            guard case .success(let presentation) = result else {
                XCTFail("draft open failed"); restored.fulfill(); return
            }
            XCTAssertEqual(presentation.snapshot.layers, retried.layers)
            XCTAssertEqual(self.rgba(presentation.image, x: 2, y: 3), [31, 70, 133, 255])
            XCTAssertEqual(self.rgba(presentation.image, x: 3, y: 8), [219, 19, 53, 255])
            restored.fulfill()
        }
        wait(for: [restored], timeout: 5)
        XCTAssertEqual(try Data(contentsOf: originalURL), original)
    }

    func testRealAsyncQuitRetainsQueuedSavePixelsAndFinalDraft() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let exports = fixture.root.appendingPathComponent("Exports")
        try FileManager.default.createDirectory(at: exports, withIntermediateDirectories: true)
        let originalURL = fixture.history.appendingPathComponent(fixture.id).appendingPathComponent("capture.png")
        let original = try Data(contentsOf: originalURL)
        let worker = EditorWorker()
        var copied: Data?, historyChanges = 0
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, didSaveCopy: { historyChanges += 1 }, revealFiles: { _ in },
            writeClipboard: { copied = $0; return true })
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path,
                           outputDirectory: exports.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }
        try stageCrop(NSRect(x: 2, y: 1, width: 4, height: 2), in: controller)
        try button("Apply crop", in: controller.root).performClick(nil)
        waitUntil { controller.state.snapshot?.width == 4 && !controller.state.busy }
        let filename = try field("Saved filename", in: controller.root)
        filename.stringValue = "quit-export"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        try copyButton(in: controller.root).performClick(nil)
        try button("Save", in: controller.root).performClick(nil)
        let finished = expectation(description: "real accepted Copy and queued Save survive Quit")
        controller.prepareForTermination { accepted in XCTAssertTrue(accepted); finished.fulfill() }
        wait(for: [finished], timeout: 10)
        XCTAssertEqual(historyChanges, 1)
        XCTAssertNil(controller.state.artifactID)
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: exports.path), ["quit-export.png"])
        let bitmap = try XCTUnwrap(NSBitmapImageRep(data: Data(contentsOf: exports.appendingPathComponent("quit-export.png"))))
        XCTAssertEqual(bitmap.pixelsWide, 4); XCTAssertEqual(bitmap.pixelsHigh, 2)
        var pixel = [UInt](repeating: 0, count: bitmap.samplesPerPixel)
        bitmap.getPixel(&pixel, atX: 3, y: 1)
        let rgba = bitmap.hasAlpha ? pixel : pixel + [255]
        XCTAssertEqual(rgba, [155, 142, 19, 255], "independent source pixel (5,2) survives the crop and Save")
        XCTAssertNotNil(copied)
        XCTAssertEqual(try Data(contentsOf: originalURL), original)
        let reopened = expectation(description: "final draft reopens")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            let presentation = try? result.get()
            XCTAssertEqual(presentation?.snapshot.width, 4)
            XCTAssertEqual(presentation?.snapshot.height, 2)
            XCTAssertTrue(presentation?.snapshot.hasDraft == true)
            reopened.fulfill()
        }
        wait(for: [reopened], timeout: 5)
    }

    func testMaximumFileSizeTakesAValueAndUnitAndFailuresStayInTheComparison() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!,
            worker: worker, numberLocale: Locale(identifier: "fr_FR"))
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showOutput(in: controller.root)
        let quality = try popup("Save quality", in: controller.root)
        quality.selectItem(withTitle: "Maximum file size")
        _ = quality.sendAction(quality.action, to: quality.target)
        let maximum = try field("Maximum file size", in: controller.root)
        let unit = try popup("Screenshot file size unit", in: controller.root)
        XCTAssertFalse(maximum.isHidden); XCTAssertFalse(unit.isHidden)
        XCTAssertEqual(maximum.stringValue, "10", "shipping's default: 10 MB")
        XCTAssertEqual(unit.itemTitles, ["KB", "MB", "GB"]); XCTAssertEqual(unit.titleOfSelectedItem, "MB")
        XCTAssertTrue(maximum.toolTip?.hasPrefix("Uses stronger PNG compression") == true)
        XCTAssertTrue((try popup("Compression quality", in: controller.root)).isHidden)
        XCTAssertFalse(labels(in: controller.root).contains { $0.contains("(bytes)") })
        waitUntil(timeout: 3) { !controller.comparisonPending && !worker.compares.isEmpty }
        XCTAssertEqual(worker.compares.last?["max_size_bytes"] as? UInt64, 10_000_000)
        XCTAssertEqual(worker.compares.last?["quality"] as? String, "maximum")

        func type(_ text: String) {
            maximum.stringValue = text
            controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification,
                                                          object: maximum))
            waitUntil(timeout: 3) { !controller.comparisonPending }
        }
        // Decimal units, floored to whole bytes: 0.0099 MB is 9,900 bytes.
        type("0.0099")
        XCTAssertEqual(worker.compares.count, 1)
        XCTAssertFalse(controller.state.busy)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("at least 10 KB") })
        XCTAssertTrue(controller.compareView.failureMessage?.contains("at least 10 KB") == true)
        type("0.01")
        XCTAssertEqual(worker.compares.last?["max_size_bytes"] as? UInt64, 10_000)
        unit.selectItem(withTitle: "GB"); _ = unit.sendAction(unit.action, to: unit.target)
        XCTAssertEqual(maximum.stringValue, "0.00001")

        worker.failCompare = true
        worker.failureMessage = "fixture encode failed"
        type("0.00002")
        XCTAssertFalse(controller.state.busy)
        XCTAssertNotNil(controller.state.snapshot)
        XCTAssertTrue(controller.window.isVisible)
        XCTAssertEqual(controller.compareView.failureMessage, "fixture encode failed")
        XCTAssertNil(controller.compareView.afterImage)
    }

    func testStaleComparisonCompletionCannotReopenClosedEditor() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        worker.deferCompares = true
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                     worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showOutput(in: controller.root)
        let quality = try popup("Save quality", in: controller.root)
        quality.selectItem(withTitle: "Compress"); _ = quality.sendAction(quality.action, to: quality.target)
        waitUntil(timeout: 3) { !worker.compares.isEmpty }
        XCTAssertFalse(controller.state.busy, "the comparison never blocks editing")
        XCTAssertTrue(controller.prepareForTermination())
        worker.completePendingCompare()
        XCTAssertNil(controller.state.artifactID)
        XCTAssertFalse(controller.window.isVisible)
        XCTAssertNil(controller.compareView.afterImage)
    }

    func testComparisonEncodesOneAtATimeThenOnlyTheNewestSettings() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        worker.deferCompares = true
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                     worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showOutput(in: controller.root)
        let quality = try popup("Save quality", in: controller.root)
        let preset = try popup("Compression quality", in: controller.root)
        quality.selectItem(withTitle: "Compress"); _ = quality.sendAction(quality.action, to: quality.target)
        waitUntil(timeout: 3) { worker.compares.count == 1 }
        // Two settings settle while the first encode runs: neither starts.
        for title in ["Tiny", "Smaller"] {
            preset.selectItem(withTitle: title); _ = preset.sendAction(preset.action, to: preset.target)
            RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        }
        XCTAssertEqual(worker.compares.count, 1, "a settled comparison waits for the running encode")
        XCTAssertTrue(controller.comparisonPending)
        worker.completePendingCompare()
        XCTAssertNil(controller.compareView.afterImage, "the superseded encode is never shown")
        XCTAssertEqual(worker.compares.count, 2, "only the newest settings encode next")
        XCTAssertEqual(worker.compares.last?["quality_value"] as? UInt64, 70)
        worker.completePendingCompare()
        XCTAssertFalse(controller.comparisonPending)
        XCTAssertNotNil(controller.compareView.afterImage)
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        XCTAssertEqual(worker.compares.count, 2)
    }

    func testFirstSaveWritesNewFileInOutputFolderWithSharedOptionsWithoutChangingDraft() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true))
        var refreshCount = 0
        var errors: [String] = []
        let controller = ScreenshotEditorController(
            tokens: Tokens.variants["light-mustard"]!, worker: worker,
            reportError: { errors.append($0) }, didSaveCopy: { refreshCount += 1 })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot", mode: "window"),
                           historyRoot: "/native/History", outputDirectory: "/exports")
        let filename = try field("Saved filename", in: controller.root)
        XCTAssertTrue(filename.stringValue.hasPrefix("Captures_") && filename.stringValue.hasSuffix("_edited"))
        XCTAssertEqual(try field("Save location", in: controller.root).stringValue, "/exports")
        XCTAssertTrue(try saveAsNewSwitch(in: controller.root).isHidden, "a first save always writes a new file")
        // Routine save copy rides on Save's tooltip; the footer keeps no
        // status row for it in the default narrow window.
        XCTAssertEqual(try button("Save", in: controller.root).toolTip, "Save writes a PNG at original quality.")
        XCTAssertFalse(labels(in: controller.root).contains("Save writes a PNG at original quality."))
        XCTAssertLessThan(controller.root.bounds.width, 1041)
        XCTAssertEqual(controller.exportBarHeight, 1 + 8 + 60 + 8)

        let format = try popup("Format", in: controller.root)
        format.selectItem(withTitle: ".jpg")
        _ = format.sendAction(format.action, to: format.target)
        filename.stringValue = "asymmetric-edited"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        try showDraw(in: controller.root)
        worker.exportSaveResult = .success(EditorExportSaved(path: "/exports/asymmetric-edited.jpg",
            artifactID: "new-id", sizeBytes: 12, warning: nil,
            notice: "Saved /exports/asymmetric-edited.jpg"))
        try button("Save", in: controller.root).performClick(nil)

        let request = try XCTUnwrap(worker.exportSaves.last)
        XCTAssertEqual(request["history_root"] as? String, "/native/History")
        XCTAssertEqual(request["mode"] as? String, "window")
        let plan = try XCTUnwrap(request["plan"] as? [String: Any])
        XCTAssertEqual(plan["kind"] as? String, "new_file")
        XCTAssertEqual(plan["path"] as? String, "/exports/asymmetric-edited.jpg")
        let options = try XCTUnwrap(request["options"] as? [String: Any])
        XCTAssertEqual(options["format"] as? String, "jpeg")
        XCTAssertEqual(options["quality"] as? String, "preserve")
        XCTAssertEqual(refreshCount, 1)
        XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true)
        XCTAssertTrue(controller.state.snapshot?.hasDraft == true)
        XCTAssertTrue(labels(in: controller.root).contains("Saved /exports/asymmetric-edited.jpg"))
        XCTAssertTrue(worker.saves.isEmpty, "the export bar uses the shared plan, not the legacy copy call")

        worker.exportSaveResult = .failure(AppBridgeError.backend(
            "asymmetric-edited.jpg already exists. Choose another filename."))
        try button("Save", in: controller.root).performClick(nil)
        XCTAssertFalse(controller.state.busy)
        XCTAssertTrue(controller.window.isVisible)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("already exists") })
        XCTAssertTrue(errors.last?.contains("already exists") == true)

        filename.stringValue = "recovered"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        XCTAssertFalse(labels(in: controller.root).contains { $0.contains("already exists") },
                       "editing the filename clears the failure")
        worker.exportSaveResult = .success(EditorExportSaved(path: "/exports/recovered.jpg", artifactID: nil,
            sizeBytes: nil, warning: "fixture History failure",
            notice: "Saved /exports/recovered.jpg. History was not updated: fixture History failure"))
        try button("Save", in: controller.root).performClick(nil)
        XCTAssertEqual((worker.exportSaves.last?["plan"] as? [String: Any])?["path"] as? String,
                       "/exports/recovered.jpg")
        XCTAssertTrue(labels(in: controller.root).contains {
            $0.contains("recovered.jpg") && $0.contains("fixture History failure")
        })
        XCTAssertEqual(refreshCount, 1, "partial publication does not claim a History refresh")
    }

    func testDirectoryPickerPreservesFilenameAndCancelOrStaleCompletionChangesNothing() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        var pickerCurrent: URL?
        var pickerCompletion: ((URL?) -> Void)?
        let controller = ScreenshotEditorController(
            tokens: Tokens.variants["light-mustard"]!, worker: worker,
            directoryPicker: { _, current, completion in
                pickerCurrent = current; pickerCompletion = completion
            })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History",
                           outputDirectory: "/first folder")
        let filename = try field("Saved filename", in: controller.root)
        filename.stringValue = "keep-this-name"
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: filename))
        try button("Change…", in: controller.root).performClick(nil)
        XCTAssertEqual(pickerCurrent?.path, "/first folder")
        pickerCompletion?(nil)
        XCTAssertEqual(filename.stringValue, "keep-this-name")
        XCTAssertEqual((try field("Save location", in: controller.root)).stringValue, "/first folder")
        XCTAssertFalse(controller.state.busy, "the folder panel does not occupy the editor worker")

        try button("Change…", in: controller.root).performClick(nil)
        pickerCompletion?(URL(fileURLWithPath: "/selected folder", isDirectory: true))
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        XCTAssertEqual((try field("Save location", in: controller.root)).stringValue, "/selected folder")
        XCTAssertEqual(filename.stringValue, "keep-this-name")
        worker.exportSaveResult = .success(EditorExportSaved(path: "/selected folder/keep-this-name.png",
            artifactID: nil, sizeBytes: nil, warning: "fixture History failure",
            notice: "Saved /selected folder/keep-this-name.png. History was not updated: fixture History failure"))
        try button("Save", in: controller.root).performClick(nil)
        XCTAssertEqual((worker.exportSaves.last?["plan"] as? [String: Any])?["path"] as? String,
                       "/selected folder/keep-this-name.png")

        try button("Change…", in: controller.root).performClick(nil)
        XCTAssertEqual(pickerCurrent?.path, "/selected folder")
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        pickerCompletion?(URL(fileURLWithPath: "/stale folder", isDirectory: true))
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        XCTAssertEqual((try field("Save location", in: controller.root)).stringValue,
                       "/selected folder", "a retired editor ignores the folder reply")

        // A longer home folder reads whole, as ~, instead of a 170 pt stub.
        let home = NSHomeDirectory() + "/Pictures/Captures Screenshots/2026"
        let shown = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                               worker: FakeEditorWorker(snapshot: snapshot(id: "home")))
        defer { shown.window.orderOut(nil) }
        shown.present(artifact: artifact(id: "home"), historyRoot: "/native/History", outputDirectory: home)
        let location = try field("Save location", in: shown.root)
        XCTAssertEqual(location.stringValue, "~/Pictures/Captures Screenshots/2026")
        XCTAssertEqual(location.toolTip, home)
        XCTAssertGreaterThanOrEqual(location.frame.width, ceil((location.stringValue as NSString)
            .size(withAttributes: [.font: location.font as Any]).width))

        let panel = ScreenshotEditorController.outputDirectoryPanel(
            current: URL(fileURLWithPath: "/first folder", isDirectory: true))
        XCTAssertEqual(panel.title, "Choose save location")
        XCTAssertEqual(panel.message, "Choose save location")
        XCTAssertTrue(panel.canChooseDirectories); XCTAssertFalse(panel.canChooseFiles)
        XCTAssertTrue(panel.canCreateDirectories); XCTAssertEqual(panel.directoryURL?.path, "/first folder")
    }

    func testImagePickerImportsStraightRgbaAndSelectsReturnedStableID() throws {
        _ = NSApplication.shared
        let background = layer(id: "background", name: "Original", x: 0, y: 0,
                               visible: true, locked: true, opacity: 100)
        let selected = layer(id: "selected", name: "Selected", x: 17, y: -9,
                             visible: false, locked: false, opacity: 63)
        let imported = layer(id: "returned-id", name: "Asymmetric import", x: 41, y: 23,
                             visible: true, locked: false, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [background, selected]))
        worker.importLayerID = "returned-id"
        worker.importedSnapshot = snapshot(id: "shot", unsaved: true,
                                           layers: [background, selected, imported])
        var pickerCompletion: (([URL]) -> Void)?
        let bytes = Data([11, 29, 47, 61, 73, 89, 101, 127, 131, 149, 167, 191,
                          193, 211, 223, 239, 17, 37, 59, 83, 97, 109, 137, 251])
        let controller = ScreenshotEditorController(
            tokens: Tokens.variants["light-mustard"]!, worker: worker,
            imagePicker: { _, completion in pickerCompletion = completion },
            imageDecoder: { url in
                XCTAssertEqual(url.path, "/tmp/asymmetric.png")
                return EditorDecodedImage(data: bytes, width: 3, height: 2,
                                          bytesPerRow: 12, name: "Asymmetric import")
            })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)

        try button("Add image layer", in: controller.root).performClick(nil)
        XCTAssertFalse(controller.state.busy, "the picker does not occupy the session worker")
        pickerCompletion?([URL(fileURLWithPath: "/tmp/asymmetric.png")])
        waitUntil { worker.imports.count == 1 && !controller.state.busy }

        let call = try XCTUnwrap(worker.imports.first)
        XCTAssertEqual(call.image.data, bytes)
        XCTAssertEqual(call.image.width, 3); XCTAssertEqual(call.image.height, 2)
        XCTAssertEqual(call.image.bytesPerRow, 12); XCTAssertEqual(call.selectedID, "selected")
        XCTAssertEqual(try selectedLayerName(in: controller),
                       "Asymmetric import", "the FFI-returned stable ID is selected")
        XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true)

        let panel = ScreenshotEditorController.imagePanel()
        XCTAssertEqual(panel.title, "Choose images")
        XCTAssertEqual(panel.message, "Choose images to add as new layers")
        XCTAssertTrue(panel.canChooseFiles); XCTAssertFalse(panel.canChooseDirectories)
        XCTAssertTrue(panel.allowsMultipleSelection, "shipping's file input is multiple")
    }

    func testInternalPasteDoesNotWaitForExternalDecodeAndExternalBatchesStayFIFO() throws {
        _ = NSApplication.shared
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let source = layer(id: "source", name: "Source", x: 0, y: 0,
                           visible: true, locked: false, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [source], canPaste: true))
        let started = DispatchSemaphore(value: 0), allowDecode = DispatchSemaphore(value: 0)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, imageDecoder: { url in
                if url.lastPathComponent == "first.png" {
                    started.signal(); _ = allowDecode.wait(timeout: .now() + 5)
                }
                return EditorDecodedImage(data: Data(repeating: 0xff, count: 4),
                    width: 1, height: 1, bytesPerRow: 4, name: url.lastPathComponent)
            }, layerPasteboard: pasteboard)
        defer { allowDecode.signal(); controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        let menu = try XCTUnwrap(controller.layerContextMenu(row: 0))
        menu.performActionForItem(at: try XCTUnwrap(menu.items.firstIndex { $0.title == "Copy layer" }))
        XCTAssertTrue(controller.handleFileDrop(.drop, urls: [URL(fileURLWithPath: "/tmp/first.png")], at: .zero))
        XCTAssertEqual(started.wait(timeout: .now() + 2), .success)
        XCTAssertTrue(controller.handleFileDrop(.drop, urls: [URL(fileURLWithPath: "/tmp/second.png")], at: .zero))
        menu.performActionForItem(at: try XCTUnwrap(menu.items.firstIndex { $0.title == "Paste layer" }))
        XCTAssertEqual(worker.pastedClipboards.count, 1, "free mutation slot is independent of the external decoder")
        XCTAssertTrue(worker.imports.isEmpty)
        allowDecode.signal()
        waitUntil { worker.imports.count == 2 && !controller.state.busy }
        XCTAssertEqual(worker.imports.map { $0.image.name }, ["first.png", "second.png"])
    }

    func testDecodedImportWaitsBehindAcceptedEditAndLateOrCancelledPickerRepliesAreIgnored() throws {
        _ = NSApplication.shared
        let background = layer(id: "background", name: "Original", x: 0, y: 0,
                               visible: true, locked: true, opacity: 100)
        let selected = layer(id: "selected", name: "Selected", x: 17, y: -9,
                             visible: true, locked: false, opacity: 63)
        let imported = layer(id: "queued-import", name: "Queued", x: 8, y: 5,
                             visible: true, locked: false, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [background, selected]))
        worker.importLayerID = "queued-import"
        worker.importedSnapshot = snapshot(id: "shot", unsaved: true,
                                           layers: [background, selected, imported])
        let decodeStarted = DispatchSemaphore(value: 0)
        let allowDecode = DispatchSemaphore(value: 0)
        var pickerCompletion: (([URL]) -> Void)?
        let controller = ScreenshotEditorController(
            tokens: Tokens.variants["light-mustard"]!, worker: worker,
            imagePicker: { _, completion in pickerCompletion = completion },
            imageDecoder: { _ in
                decodeStarted.signal(); _ = allowDecode.wait(timeout: .now() + 2)
                return EditorDecodedImage(data: Data(repeating: 0x7f, count: 8),
                                          width: 2, height: 1, bytesPerRow: 8, name: "Queued")
            })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)

        try button("Add image layer", in: controller.root).performClick(nil)
        pickerCompletion?([])
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        XCTAssertTrue(worker.imports.isEmpty, "picker cancellation has no editor side effect")

        try button("Add image layer", in: controller.root).performClick(nil)
        pickerCompletion?([URL(fileURLWithPath: "/tmp/queued.png")])
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        XCTAssertEqual(decodeStarted.wait(timeout: .now() + 2), .success)
        worker.deferRequests = true
        try button("Hide Selected", in: controller.root).performClick(nil)
        XCTAssertTrue(controller.state.busy)
        allowDecode.signal()
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        XCTAssertTrue(worker.imports.isEmpty, "decoded pixels wait behind the accepted edit")
        worker.deferRequests = false
        worker.completePending(with: snapshot(id: "shot", unsaved: true,
                                              layers: [background, selected]))
        waitUntil { worker.imports.count == 1 && !controller.state.busy }

        let lateStarted = DispatchSemaphore(value: 0)
        let allowLate = DispatchSemaphore(value: 0)
        var lateCompletion: (([URL]) -> Void)?
        let lateWorker = FakeEditorWorker(snapshot: snapshot(id: "late"))
        let late = ScreenshotEditorController(
            tokens: Tokens.variants["dark-mustard"]!, worker: lateWorker,
            imagePicker: { _, completion in lateCompletion = completion },
            imageDecoder: { url in
                lateStarted.signal(); _ = allowLate.wait(timeout: .now() + 2)
                return EditorDecodedImage(data: Data(repeating: 0xff, count: 4),
                                          width: 1, height: 1, bytesPerRow: 4, name: url.lastPathComponent)
            })
        defer { late.window.orderOut(nil) }
        late.present(artifact: artifact(id: "late"), historyRoot: "/native/History")
        try showLayers(in: late.root)
        try button("Add image layer", in: late.root).performClick(nil)
        lateCompletion?([URL(fileURLWithPath: "/tmp/late.png")])
        RunLoop.current.run(until: Date().addingTimeInterval(0.05))
        XCTAssertEqual(lateStarted.wait(timeout: .now() + 2), .success)
        XCTAssertTrue(late.handleFileDrop(.drop, urls: [URL(fileURLWithPath: "/tmp/queued.png")], at: .zero))
        XCTAssertFalse(late.windowShouldClose(late.window))
        allowLate.signal()
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        XCTAssertTrue(lateWorker.imports.isEmpty, "a closed editor rejects late decoded pixels")
        late.present(artifact: artifact(id: "late"), historyRoot: "/native/History")
        lateCompletion?([URL(fileURLWithPath: "/tmp/stale-picker.png")])
        allowLate.signal()
        XCTAssertTrue(late.handleFileDrop(.drop, urls: [URL(fileURLWithPath: "/tmp/new.png")], at: .zero))
        waitUntil { lateWorker.imports.count == 1 && !late.state.busy }
        RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        XCTAssertEqual(lateWorker.imports.count, 1, "reopening cannot revive queued imports or an old picker")
        XCTAssertEqual(lateWorker.imports.first?.image.name, "new.png")
    }

    func testLayerSnapshotOrderAndCommandsUseStableIDs() throws {
        _ = NSApplication.shared
        let background = layer(id: "background", name: "Original screenshot", x: 0, y: 0,
                               visible: true, locked: true, opacity: 100)
        let foreground = layer(id: "foreground", name: "A very long foreground image layer name",
                               x: 13.5, y: -7.25, visible: false, locked: false, opacity: 42.5)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [background, foreground]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                     worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)

        XCTAssertEqual(controller.state.snapshot?.layers.map(\.id), ["foreground", "background"])
        XCTAssertEqual(try selectedLayerName(in: controller), "A very long foreground image layer name")
        // Shipping shows whole-pixel Width/Height/X/Y for the selected image.
        XCTAssertEqual((try field("Layer X", in: controller.root)).stringValue, "14")
        XCTAssertEqual((try field("Layer Y", in: controller.root)).stringValue, "-7")
        XCTAssertTrue(try layerRowButton("Show A very long foreground image layer name", in: controller).isEnabled,
                      "hidden layers remain editable")

        try layerRowButton("Show A very long foreground image layer name", in: controller).performClick(nil)
        let visibility = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual(visibility["action"] as? String, "visibility")
        XCTAssertEqual(visibility["visible"] as? Bool, true)
        XCTAssertEqual(worker.requests.last?["id"] as? String, "foreground")

        // Geometry applies live; each field's burst shares one undo key.
        let layerX = try field("Layer X", in: controller.root)
        typeLive("29.5", into: layerX, controller: controller)
        let move = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual(move["action"] as? String, "geometry")
        XCTAssertEqual(move["x"] as? Double, 29.5)
        XCTAssertNil(move["y"])
        XCTAssertEqual(worker.liveKeys.last, "geometry:foreground:x")
        let layerY = try field("Layer Y", in: controller.root)
        typeLive("4.75", into: layerY, controller: controller)
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["y"] as? Double, 4.75)
        XCTAssertEqual(worker.liveKeys.last, "geometry:foreground:y")
        XCTAssertNil(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
            .first { $0.title == "Move" || $0.title == "Set" || $0.title == "Rename" },
                     "no staged Move, Set or Rename buttons")

        // Double-click renames inline; Enter commits one rename.
        controller.beginLayerRename(id: "foreground")
        let rename = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSTextField }
            .first { $0.accessibilityLabel() == "Rename layer" && !$0.isHiddenOrHasHiddenAncestor })
        rename.stringValue = "Foreground renamed"
        rename.currentEditor()?.string = "Foreground renamed"
        controller.finishLayerRename(commit: true)
        XCTAssertNil(controller.renamingLayerID)
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["action"] as? String, "rename")
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["name"] as? String,
                       "Foreground renamed")

        // Opacity lives in the row's ⋯ popover and applies live.
        controller.toggleLayerMenu(id: "foreground")
        XCTAssertEqual(controller.layerMenuID, "foreground")
        let opacity = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSSlider }
            .first { $0.accessibilityLabel() == "Layer opacity" })
        XCTAssertFalse(opacity.isHiddenOrHasHiddenAncestor)
        opacity.doubleValue = 73
        _ = opacity.sendAction(opacity.action, to: opacity.target)
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["opacity"] as? Double, 73)
        XCTAssertEqual(worker.liveKeys.last, "opacity:foreground")
        let lock = try layerRowButton("Lock A very long foreground image layer name", in: controller)
        XCTAssertTrue(lock.isEnabled)
        _ = lock.sendAction(lock.action, to: lock.target)
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["locked"] as? Bool, true)

        worker.response = { request in
            guard let edit = request["edit"] as? [String: Any],
                  edit["action"] as? String == "duplicate",
                  let newID = edit["new_id"] as? String else { return nil }
            return self.snapshot(id: "shot", unsaved: true,
                layers: [background, foreground,
                         self.layer(id: newID, name: "A very long foreground image layer name copy",
                                    x: 37.5, y: 16.75, visible: true, locked: false, opacity: 42.5)])
        }
        try press("Duplicate", in: controller.root)
        XCTAssertEqual(try selectedLayerName(in: controller), "A very long foreground image layer name copy")
        XCTAssertNil(controller.layerMenuID, "Duplicate closes the popover")
        XCTAssertEqual((try field("Layer X", in: controller.root)).stringValue, "38")
        XCTAssertEqual((try field("Layer Y", in: controller.root)).stringValue, "17")
    }

    func testLayerMenuBlendModeArrangeAndLiveRowThumbnails() throws {
        _ = NSApplication.shared
        let back = layer(id: "back", name: "Back", x: 0, y: 0, visible: true, locked: false, opacity: 100)
        let front = layer(id: "front", name: "Front", x: 4, y: 6, visible: true, locked: false, opacity: 80)
        // A 2×1 PNG preview, as the shared session's `layer_thumbnails` sends it.
        let preview = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAABCAYAAAD0In+KAAAADklEQVR4nGP4z8AAQg0AD3oDfnfpf5cAAAAASUVORK5CYII="
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [back, front],
            extra: ["layer_thumbnails": ["front": preview]]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        controller.window.setContentSize(NSSize(width: 1000, height: 600))
        try showLayers(in: controller.root)
        let layers = try XCTUnwrap(controller.state.snapshot?.layers)
        XCTAssertEqual(layers.map(\.id), ["front", "back"])
        XCTAssertEqual(layers[0].thumbnail, preview)
        XCTAssertNil(layers[1].thumbnail, "rows without a preview show their kind icon")
        XCTAssertEqual(layers[0].blendMode, "source-over")
        XCTAssertEqual(EditorLayerThumbnails.image(layers[0].thumbnail)?.size, NSSize(width: 2, height: 1))
        XCTAssertNil(EditorLayerThumbnails.image("data:image/png;base64,not base64"))
        XCTAssertNil(EditorLayerThumbnails.image(nil))

        controller.toggleLayerMenu(id: "front")
        XCTAssertEqual(controller.layerMenuID, "front")
        XCTAssertEqual(try selectedLayerName(in: controller), "Front", "⋯ selects its row")
        let blend = try popup("Blend mode", in: controller.root)
        XCTAssertEqual(blend.titleOfSelectedItem, "Normal")
        blend.selectItem(withTitle: "Multiply")
        _ = blend.sendAction(blend.action, to: blend.target)
        let edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual(edit["action"] as? String, "blend_mode")
        XCTAssertEqual(edit["blend_mode"] as? String, "multiply")
        XCTAssertEqual(worker.requests.last?["id"] as? String, "front")
        XCTAssertFalse(try button("Bring to front", in: controller.root).isEnabled,
                       "the front layer is already in front")
        try press("Send to back", in: controller.root)
        let arrange = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual(arrange["action"] as? String, "arrange")
        XCTAssertEqual(arrange["front"] as? Bool, false)
        XCTAssertEqual(controller.layerMenuID, "front", "arrange keeps the popover open, like shipping")
        controller.toggleLayerMenu(id: "front")
        XCTAssertNil(controller.layerMenuID, "the ⋯ button toggles its popover closed")
        try render(controller.root, name: "screenshot-editor-layer-rows")
    }

    func testImageTransformCommandsKeepHiddenLockedSelectionAndInvalidateOutput() throws {
        _ = NSApplication.shared
        let transformed = layer(id: "stable-image", name: "Hidden locked image", x: 31.5, y: -14.25,
                                visible: false, locked: true, opacity: 67)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true,
                                                          layers: [transformed]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                     worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        // Layers with the export settings (and so the comparison) still open.
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 1; _ = sections.sendAction(sections.action, to: sections.target)
        XCTAssertEqual(worker.compares.count, 1)
        // Shipping's Transform tiles live in the row's ⋯ layer popover.
        controller.toggleLayerMenu(id: "stable-image")
        for title in ["Rotate left", "Rotate right", "Flip horizontal", "Flip vertical"] {
            XCTAssertTrue(try button(title, in: controller.root).isEnabled,
                          "hidden and locked image layers remain transformable")
            try button(title, in: controller.root).performClick(nil)
            XCTAssertEqual(try selectedLayerName(in: controller),
                           "Hidden locked image", "stable selection survives each reply")
            XCTAssertEqual(controller.layerMenuID, "stable-image", "the popover stays open like shipping")
        }
        let transforms = worker.requests.compactMap { request -> String? in
            guard request["operation"] as? String == "layer",
                  request["id"] as? String == "stable-image",
                  let edit = request["edit"] as? [String: Any],
                  edit["action"] as? String == "image_transform" else { return nil }
            return edit["transform"] as? String
        }
        XCTAssertEqual(transforms, ["rotate-counterclockwise", "rotate-clockwise",
                                    "flip-horizontal", "flip-vertical"])
        XCTAssertNil(controller.compareView.afterImage,
                     "an accepted image transform drops the stale After side")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.count, 2, "the refresh coalesces the four transforms")
        XCTAssertTrue(controller.state.snapshot?.unsavedChanges == true)
    }

    func testShapeDragMapsPreviewCoordinatesSelectsFreshLayerAndCancelsWithoutEdits() throws {
        _ = NSApplication.shared
        let original = layer(id: "original", name: "Original", x: 0, y: 0,
                             visible: true, locked: true, opacity: 100)
        let created = shapeLayer(id: "fresh-shape", x: 142.222, y: -64)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 1280, height: 640,
                                                          unsaved: true, layers: [original]))
        worker.response = { request in
            guard request["operation"] as? String == "create_closed_shape" else { return nil }
            return self.snapshot(id: "shot", width: 1280, height: 640,
                                 unsaved: true, draft: true, layers: [original, created],
                                 annotations: ["fresh-shape": self.annotationStyle()])
        }
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                     worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        controller.window.setContentSize(NSSize(width: 1000, height: 600))
        XCTAssertEqual(controller.root.bounds.size, NSSize(width: 1000, height: 600))
        try showDraw(in: controller.root)

        controller.selectDrawTool(.ellipse)
        let overlay = controller.drawOverlay
        // The 280pt inspector and 77pt export bar leave a 628×435 viewport. Fit keeps shipping's
        // 28pt a side, scaling the 1280×640 canvas by 608/1280 = 0.475.
        XCTAssertEqual(overlay.presentedImageRect,
                       NSRect(x: 10, y: 65.5, width: 608, height: 304))
        overlay.begin(at: NSPoint(x: 500, y: 275))
        overlay.drag(to: NSPoint(x: 60, y: 5))
        XCTAssertTrue(worker.requests.isEmpty, "transient drawing never mutates the document")
        overlay.end(at: NSPoint(x: 60, y: 5))

        let request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "create_closed_shape")
        XCTAssertEqual(request["shape"] as? String, "ellipse")
        let start = try XCTUnwrap(request["start"] as? [String: CGFloat])
        let end = try XCTUnwrap(request["end"] as? [String: CGFloat])
        XCTAssertEqual(try XCTUnwrap(start["x"]), 1_031.579, accuracy: 0.001)
        XCTAssertEqual(try XCTUnwrap(start["y"]), 441.053, accuracy: 0.001)
        XCTAssertEqual(try XCTUnwrap(end["x"]), 105.263, accuracy: 0.001)
        XCTAssertEqual(try XCTUnwrap(end["y"]), -127.368, accuracy: 0.001,
                       "preview whitespace maps to off-canvas document coordinates")
        XCTAssertEqual((request["style"] as? [String: Any])?["color"] as? String, "#FF3B5C")
        XCTAssertEqual(request["opacity"] as? Double, 100)
        XCTAssertTrue(controller.compareView.isHidden, "Preserve with settings closed never compares")
        XCTAssertTrue(worker.compares.isEmpty)
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, "fresh-shape",
                       "drawing selects the result without switching tools")
        let properties = try XCTUnwrap(descendants(in: controller.root).first {
            $0.accessibilityLabel() == "Layer properties"
        })
        let defaults = try XCTUnwrap(descendants(in: controller.root).first {
            $0.accessibilityLabel() == "Drawing controls"
        })
        XCTAssertFalse(properties.isHidden, "the created layer's Properties replace drawing defaults")
        XCTAssertTrue(defaults.isHidden)
        XCTAssertEqual(try rangeSlider("Stroke width", in: properties).value, 4,
                       "Properties reflect the selected layer, not the 8px creation default")
        XCTAssertEqual(try rangeSlider("New drawing stroke width", in: defaults).value, 8)
        XCTAssertTrue(overlay.drawingEnabled)
        XCTAssertEqual(overlay.shape, .ellipse, "showing Properties keeps the drawing tool active")
        XCTAssertTrue(controller.selectionOverlay.selectionEnabled,
                      "newly placed shapes keep their transform grips live")
        XCTAssertTrue(controller.selectionOverlay.selectedOnly,
                      "empty space still belongs to the active drawing tool")
        try render(controller.root, name: "screenshot-editor-created-properties")
        controller.selectDrawTool(.ellipse)
        XCTAssertNil(controller.selectionOverlay.selectedLayerID,
                     "reactivating the same tool clears the freshly selected shape")
        XCTAssertEqual(try table("Screenshot layers", in: controller.root).selectedRow, -1)
        XCTAssertTrue(properties.isHidden)
        XCTAssertFalse(defaults.isHidden, "clearing selection restores drawing defaults")
        XCTAssertTrue(overlay.drawingEnabled)
        try render(controller.root, name: "screenshot-editor-tool-deselection")
        try showLayers(in: controller.root)
        XCTAssertEqual(try selectedLayerName(in: controller), "Shape")
        XCTAssertEqual(try table("Screenshot layers", in: controller.root).selectedRow, 0,
                       "the returned fresh stable layer is selected")

        let acceptedCount = worker.requests.count
        try showDraw(in: controller.root)
        overlay.begin(at: NSPoint(x: 200, y: 200)); overlay.drag(to: NSPoint(x: 260, y: 260))
        overlay.keyDown(with: try keyEvent(window: controller.window, keyCode: 53,
                                           characters: "\u{1b}"))
        overlay.end(at: NSPoint(x: 260, y: 260))
        XCTAssertEqual(worker.requests.count, acceptedCount, "Escape cancels without an edit")

        overlay.begin(at: NSPoint(x: 210, y: 210)); overlay.drag(to: NSPoint(x: 270, y: 270))
        try showLayers(in: controller.root)
        overlay.end(at: NSPoint(x: 270, y: 270))
        XCTAssertEqual(worker.requests.count, acceptedCount, "leaving Draw cancels")

        try showDraw(in: controller.root)
        overlay.begin(at: NSPoint(x: 220, y: 220)); overlay.drag(to: NSPoint(x: 280, y: 280))
        controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification,
                                                   object: controller.window))
        overlay.end(at: NSPoint(x: 280, y: 280))
        XCTAssertEqual(worker.requests.count, acceptedCount, "focus loss cancels")

        overlay.begin(at: NSPoint(x: 300, y: 200)); overlay.end(at: NSPoint(x: 300, y: 350))
        XCTAssertEqual(worker.requests.count, acceptedCount, "zero-width shapes are host no-ops")

        overlay.begin(at: NSPoint(x: 230, y: 230)); overlay.drag(to: NSPoint(x: 290, y: 290))
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        overlay.end(at: NSPoint(x: 290, y: 290))
        XCTAssertEqual(worker.requests.count, acceptedCount, "closing cancels the transient drag")
        if let sheet = controller.window.attachedSheet {
            controller.window.endSheet(sheet, returnCode: .alertThirdButtonReturn)
        }
    }

    func testPolygonToolsUseSharedVerticesAndCommitOnlyOnRelease() throws {
        _ = NSApplication.shared
        for (title, count) in [("Triangle", 3), ("Diamond", 4), ("Star", 10)] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 1280, height: 640))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.window.setContentSize(NSSize(width: 1000, height: 600))
            XCTAssertEqual(controller.root.bounds.size, NSSize(width: 1000, height: 600))
            try showDraw(in: controller.root)
            controller.selectDrawTool(try XCTUnwrap(EditorDrawOverlay.Shape(rawValue: title.lowercased())))
            let overlay = controller.drawOverlay
            let geometry = try XCTUnwrap(NativeEditorDrawGeometry(
                kind: try XCTUnwrap(overlay.shape.polygonGeometryKind),
                samples: [CGPoint(x: 90, y: 70), CGPoint(x: 10, y: 20)]))
            XCTAssertEqual(geometry.points.count, count)
            XCTAssertEqual(geometry.points[0].x, 50, accuracy: 0.00001)
            XCTAssertEqual(geometry.points[0].y, 20, accuracy: 0.00001)
            overlay.begin(at: NSPoint(x: 500, y: 275)); overlay.drag(to: NSPoint(x: 60, y: 5))
            XCTAssertTrue(worker.requests.isEmpty)
            overlay.end(at: NSPoint(x: 60, y: 5))
            XCTAssertEqual(worker.requests.count, 1)
            let request = try XCTUnwrap(worker.requests.last)
            XCTAssertEqual(request["operation"] as? String, "create_closed_shape")
            XCTAssertEqual(request["shape"] as? String, title.lowercased())
            let end = try XCTUnwrap(request["end"] as? [String: CGFloat])
            XCTAssertEqual(try XCTUnwrap(end["y"]), -127.368, accuracy: 0.001)
            overlay.begin(at: NSPoint(x: 300, y: 200)); overlay.end(at: NSPoint(x: 300, y: 350))
            overlay.begin(at: NSPoint(x: 300, y: 200)); overlay.end(at: NSPoint(x: 400, y: 200))
            overlay.begin(at: NSPoint(x: 200, y: 200)); overlay.drag(to: NSPoint(x: 260, y: 260))
            overlay.keyDown(with: try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}"))
            overlay.end(at: NSPoint(x: 260, y: 260))
            overlay.begin(at: NSPoint(x: 200, y: 200))
            controller.selectDrawTool(.rectangle)
            overlay.end(at: NSPoint(x: 260, y: 260))
            XCTAssertEqual(worker.requests.count, 1, "degenerate and cancelled gestures do not commit")
        }
    }

    func testRejectedDuplicateAndDeletionKeepRecoverableStableSelection() throws {
        _ = NSApplication.shared
        let back = layer(id: "back", name: "Back", x: 0, y: 0, visible: true,
                         locked: true, opacity: 100)
        let middle = layer(id: "middle", name: "Middle", x: 8, y: 21, visible: true,
                           locked: false, opacity: 80)
        let front = layer(id: "front", name: "Front", x: -3, y: 5, visible: false,
                          locked: false, opacity: 60)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [back, middle, front]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let table = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSTableView }.first)
        table.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
        controller.tableViewSelectionDidChange(Notification(name: NSTableView.selectionDidChangeNotification,
                                                              object: table))
        XCTAssertEqual(try selectedLayerName(in: controller), "Middle")

        // Dragging a row above the front row is one reorder command.
        XCTAssertTrue(controller.dropLayer("middle", aboveRow: 0))
        let reorder = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual(reorder["action"] as? String, "reorder")
        XCTAssertEqual(reorder["target_id"] as? String, "front")
        XCTAssertEqual(reorder["placement"] as? String, "before")

        XCTAssertFalse(controller.dropLayer("middle", aboveRow: 2), "dropping a row onto itself is a no-op")
        XCTAssertFalse(controller.dropLayer("back", aboveRow: 0), "locked rows do not drag")
        worker.failLayerAction = "duplicate"
        try press("Duplicate", in: controller.root)
        XCTAssertEqual(try selectedLayerName(in: controller), "Middle")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("fixture save failed") })

        worker.failLayerAction = nil
        worker.response = { request in
            guard let edit = request["edit"] as? [String: Any], edit["action"] as? String == "delete"
            else { return nil }
            return self.snapshot(id: "shot", unsaved: true, layers: [back, front])
        }
        try press("Delete", in: controller.root)
        XCTAssertEqual(try selectedLayerName(in: controller), "Back",
                       "deletion selects the nearest surviving panel row")
        XCTAssertFalse(try field("Layer X", in: controller.root).isEnabled)
        XCTAssertFalse(try button("Delete", in: controller.root).isEnabled)
        XCTAssertTrue(try button("Hide Back", in: controller.root).isEnabled,
                      "locked layers still permit visibility")
        XCTAssertTrue(try button("Duplicate", in: controller.root).isEnabled,
                      "locked layers still permit duplication")

        worker.response = { request in
            guard request["operation"] as? String == "undo" else { return nil }
            return self.snapshot(id: "shot", unsaved: true, canRedo: true, layers: [back, middle, front])
        }
        let staged = NSRect(x: 1, y: 1, width: 20, height: 10)
        let unavailableRedo = try button("Redo", in: controller.root)
        XCTAssertFalse(unavailableRedo.isEnabled)
        let requestCount = worker.requests.count
        unavailableRedo.performClick(nil)
        XCTAssertEqual(worker.requests.count, requestCount)
        XCTAssertEqual(try selectedLayerName(in: controller), "Back")
        try press("Undo", in: controller.root)
        XCTAssertEqual(table.selectedRow, -1, "undo clears even a surviving stable layer selection")
        XCTAssertNil(controller.selectionOverlay.selectedLayerID)

        for (title, operation) in [("Undo", "undo"), ("Redo", "redo")] {
            // Layer and Crop selections belong to mutually exclusive tools.
            for cropping in [false, true] {
                if cropping { try stageCrop(staged, in: controller) }
                else {
                    table.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
                    controller.tableViewSelectionDidChange(Notification(name: NSTableView.selectionDidChangeNotification,
                                                                          object: table))
                }
                let expectedID: String? = cropping ? nil : "middle"
                worker.failOperation = operation
                let accepted = controller.state.snapshot
                try press(title, in: controller.root)
                XCTAssertEqual(controller.state.snapshot, accepted, "failed history preserves the document")
                XCTAssertEqual(controller.selectionOverlay.selectedLayerID, expectedID)
                XCTAssertEqual(controller.cropSelection, cropping ? staged : nil)

                worker.failOperation = nil
                worker.deferRequests = true
                try press(title, in: controller.root)
                XCTAssertEqual(controller.selectionOverlay.selectedLayerID, expectedID,
                               "history must not clear selection before its response is accepted")
                XCTAssertEqual(controller.cropSelection, cropping ? staged : nil)
                worker.completePending(with: snapshot(id: "shot", unsaved: true, canRedo: true,
                                                       layers: [back, middle, front]))
                worker.deferRequests = false
                XCTAssertEqual(table.selectedRow, -1, "successful history clears the layer selection")
                XCTAssertNil(controller.selectionOverlay.selectedLayerID)
                XCTAssertNil(controller.cropSelection, "history clears crop even without a canvas-size change")
            }
        }
    }

    func testEditorControlsRenderAndSendSharedGeometryCommands() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 640, height: 360))
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            let geometry = try XCTUnwrap(descendants(in: controller.root).first {
                $0.accessibilityLabel() == "Geometry controls"
            })
            XCTAssertTrue(geometry.isFlipped)
            try stageCrop(NSRect(x: 13, y: 7, width: 321, height: 199), in: controller)
            let cropLabel = try XCTUnwrap(descendants(in: geometry).compactMap { $0 as? NSTextField }
                .first { $0.stringValue == "Width" })
            let cropField = try field("Crop width", in: geometry)
            XCTAssertNotNil(cropField.enclosingScrollView)
            XCTAssertLessThan(cropLabel.frame.minY, cropField.frame.minY,
                              "top-down geometry places labels above fields")
            try button("Apply crop", in: controller.root).performClick(nil)
            XCTAssertEqual(worker.requests.last?["operation"] as? String, "crop")
            let rect = try XCTUnwrap(worker.requests.last?["rect"] as? [String: Double])
            XCTAssertEqual(rect, ["x": 13, "y": 7, "width": 321, "height": 199])

            try commitCanvasSize("800", "500", in: controller.root)
            XCTAssertEqual(worker.requests.last?["operation"] as? String, "resize_canvas")
            XCTAssertEqual(worker.requests.last?["width"] as? Double, 800)
            XCTAssertEqual(worker.requests.last?["height"] as? Double, 500)
            XCTAssertFalse(try button("Undo", in: controller.root).isEnabled)
            XCTAssertFalse(try button("Redo", in: controller.root).isEnabled)
            try render(controller.root, name: "screenshot-editor-\(appearance)")

            worker.snapshot = snapshot(id: "shot", width: 640, height: 360,
                                       unsaved: true, draft: true)
            try stageCrop(NSRect(x: 13, y: 7, width: 321, height: 199), in: controller)
            try button("Apply crop", in: controller.root).performClick(nil)
            // Shipping closes without a save prompt; the draft flushes first.
            XCTAssertFalse(controller.windowShouldClose(controller.window))
            XCTAssertNil(controller.window.attachedSheet)
            XCTAssertEqual(worker.autosaves, 1)
            XCTAssertFalse(controller.window.isVisible)
        }
    }

    func testLayerPanelRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let layers = [
                layer(id: "locked-background", name: "Original screenshot", x: 0, y: 0,
                      visible: true, locked: true, opacity: 100),
                layer(id: "hidden-locked", name: "Hidden locked reference", x: 12, y: 8,
                      visible: false, locked: true, opacity: 75),
                layer(id: "hidden-image", name: "A layer name long enough to require truncation in the panel",
                      x: 43.5, y: -12.25, visible: false, locked: false, opacity: 57.5),
            ]
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true,
                                                              draft: true, layers: layers,
                                                              mergeDownIDs: ["hidden-image"],
                                                              canMergeVisible: true, canFlatten: true))
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showLayers(in: controller.root)
            let layerPanel = try XCTUnwrap(descendants(in: controller.root).first {
                $0.accessibilityLabel() == "Layer controls"
            })
            XCTAssertTrue(layerPanel.isFlipped)
            let properties = try XCTUnwrap(descendants(in: controller.root).first {
                $0.accessibilityLabel() == "Layer properties"
            })
            XCTAssertFalse(properties.isHidden)
            XCTAssertEqual(layerPanel.frame.maxY, properties.frame.minY, "Layers sits directly above Properties")
            let widthLabel = try XCTUnwrap(descendants(in: properties).compactMap { $0 as? NSTextField }
                .first { $0.stringValue == "Width" })
            let widthField = try field("Layer width", in: properties)
            XCTAssertLessThan(widthLabel.frame.minY, widthField.frame.minY,
                              "top-down layer controls place labels above fields")
            // Shipping Layers heading: title, count pill and Add image layer.
            XCTAssertEqual(try field("Layer count", in: layerPanel).stringValue, "3")
            XCTAssertEqual(try button("Add image layer", in: layerPanel).toolTip, "Add image layer")
            let table = try XCTUnwrap(descendants(in: layerPanel).compactMap { $0 as? NSTableView }.first)
            controller.root.layoutSubtreeIfNeeded(); table.layoutSubtreeIfNeeded()
            XCTAssertEqual(table.rect(ofRow: 1).minY - table.rect(ofRow: 0).minY, 58,
                           "54pt rows with shipping's 2pt margins")
            let combinedStateCell = try XCTUnwrap(table.view(atColumn: 0, row: 1,
                makeIfNecessary: true) as? NSTableCellView)
            combinedStateCell.layoutSubtreeIfNeeded()
            // Shipping rows: name over muted kind, then eye/lock/⋯ quick actions
            // that show Hidden and Locked instead of metadata text.
            let kindLabel = try XCTUnwrap(combinedStateCell.subviews.compactMap {
                $0 as? NSTextField
            }.first { $0 !== combinedStateCell.textField })
            XCTAssertEqual(kindLabel.stringValue, "Image")
            XCTAssertEqual(combinedStateCell.textField?.stringValue, "Hidden locked reference")
            XCTAssertLessThan(try XCTUnwrap(combinedStateCell.textField).frame.maxY, kindLabel.frame.maxY,
                              "the name sits above the kind")
            XCTAssertEqual(combinedStateCell.textField?.alphaValue ?? 1, 0.42, accuracy: 0.001,
                           "hidden layers fade like shipping")
            let quick = combinedStateCell.subviews.compactMap { $0 as? CaptureButton }
            XCTAssertEqual(quick.map { $0.accessibilityLabel() ?? "" },
                           ["Show Hidden locked reference", "Unlock Hidden locked reference",
                            "Layer settings for Hidden locked reference"])
            XCTAssertTrue(quick.prefix(2).allSatisfy(\.selected), "hidden and locked states read as active")
            XCTAssertFalse(quick[2].selected, "the ⋯ button is active only while its popover is open")
            XCTAssertEqual(quick.map { $0.toolTip ?? "" },
                           ["Show layer", "Unlock layer", "Layer settings and actions"])
            for control in quick {
                XCTAssertLessThanOrEqual(control.frame.maxX, combinedStateCell.visibleRect.maxX,
                                         "quick actions respect the clipped cell's visible edge")
            }
            try render(controller.root, name: "screenshot-editor-layers-\(appearance)")

            // The ⋯ popover floats beside the inspector with Combine inside.
            controller.toggleLayerMenu(id: "hidden-image")
            let card = try XCTUnwrap(descendants(in: controller.root).first {
                $0.accessibilityLabel() == "Layer settings"
            })
            XCTAssertFalse(card.isHidden)
            XCTAssertLessThanOrEqual(card.frame.maxX, layerPanel.frame.minX, "the popover does not cover the list")
            XCTAssertEqual(try popup("Blend mode", in: card).itemTitles,
                           ["Normal", "Multiply", "Screen", "Overlay", "Darken", "Lighten"])
            for title in ["Merge down", "Merge visible", "Flatten image"] {
                XCTAssertTrue(try button(title, in: card).isEnabled, title)
            }
            XCTAssertTrue(try button("Bring to front", in: card).isEnabled == false,
                          "the front layer cannot move further forward")
            XCTAssertTrue(try button("Send to back", in: card).isEnabled)
            try render(controller.root, name: "screenshot-editor-combine-normal-\(appearance)")

            controller.window.setContentSize(NSSize(width: 860, height: 600))
            controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
            XCTAssertNil(controller.layerMenuID, "resizing closes the popover")
            controller.toggleLayerMenu(id: "hidden-image")
            try render(controller.root, name: "screenshot-editor-combine-minimum-\(appearance)")
            controller.closeLayerMenu()

            worker.failLayerAction = "duplicate"
            worker.failureMessage = "The selected layer could not be duplicated because its shared image asset is unavailable. The current draft remains open and recoverable."
            try press("Duplicate", in: controller.root)
            try render(controller.root, name: "screenshot-editor-layers-error-minimum-\(appearance)")

            let emptyWorker = FakeEditorWorker(snapshot: snapshot(id: "empty"))
            let empty = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: emptyWorker)
            defer { empty.window.orderOut(nil) }
            empty.present(artifact: artifact(id: "empty"), historyRoot: "/native/History")
            try showLayers(in: empty.root)
            try render(empty.root, name: "screenshot-editor-layers-empty-\(appearance)")
        }
    }

    func testOutputPanelRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true))
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showOutput(in: controller.root)
            let preset = try popup("Compression quality", in: controller.root)
            XCTAssertTrue(preset.isHidden)
            try render(controller.root, name: "screenshot-editor-output-normal-\(appearance)")

            let size = try popup("Output size", in: controller.root)
            size.selectItem(withTitle: "Custom"); _ = size.sendAction(size.action, to: size.target)
            let width = try field("Custom output width", in: controller.root)
            width.stringValue = "420"
            controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: width))
            try render(controller.root, name: "screenshot-editor-output-size-custom-\(appearance)")

            let quality = try popup("Save quality", in: controller.root)
            quality.selectItem(withTitle: "Compress")
            _ = quality.sendAction(quality.action, to: quality.target)
            XCTAssertFalse(preset.isHidden)
            XCTAssertTrue(controller.root.bounds.contains(preset.convert(preset.bounds, to: controller.root)))
            waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
            let compare = controller.compareView!
            XCTAssertTrue(controller.root.bounds.contains(compare.convert(compare.dismissRect, to: controller.root)))
            try render(controller.root, name: "screenshot-editor-output-comparison-\(appearance)")

            quality.selectItem(withTitle: "Maximum file size")
            _ = quality.sendAction(quality.action, to: quality.target)
            XCTAssertTrue(preset.isHidden)
            let maximum = try field("Maximum file size", in: controller.root)
            maximum.stringValue = "0.000099"
            controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: maximum))
            waitUntil(timeout: 3) { !controller.comparisonPending }
            try render(controller.root, name: "screenshot-editor-output-error-\(appearance)")

            maximum.stringValue = "0.01"
            worker.failCompare = true
            worker.failureMessage = "The encoded screenshot cannot meet this byte budget without exceeding the supported quality limits. The current draft and undo history remain unchanged and recoverable."
            controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: maximum))
            waitUntil(timeout: 3) { !controller.comparisonPending }
            XCTAssertEqual(controller.compareView.failureMessage, worker.failureMessage)
            try render(controller.root, name: "screenshot-editor-output-error-minimum-\(appearance)")
        }
    }

    func testExportBarRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true))
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History",
                               outputDirectory: "/Users/test/Pictures/Captures Export")
            try render(controller.root, name: "screenshot-editor-export-bar-normal-\(appearance)")

            worker.exportSaveResult = .success(EditorExportSaved(
                path: "/Users/test/Pictures/Captures Export/Captures_2026-09-20_edited.png",
                artifactID: "saved", sizeBytes: 12, warning: nil,
                notice: "Saved /Users/test/Pictures/Captures Export/Captures_2026-09-20_edited.png"))
            try button("Save", in: controller.root).performClick(nil)
            try render(controller.root, name: "screenshot-editor-export-bar-success-\(appearance)")

            worker.exportSaveResult = .failure(AppBridgeError.backend(
                "Captures_2026-09-20_edited.png already exists. Choose another filename."))
            try button("Save", in: controller.root).performClick(nil)
            try render(controller.root, name: "screenshot-editor-export-bar-error-\(appearance)")

            worker.exportSaveResult = .success(EditorExportSaved(
                path: "/Users/test/Pictures/Captures Export/Captures_2026-09-20_edited.png",
                artifactID: nil, sizeBytes: nil,
                warning: "The new file is safe, but the isolated native History location is unavailable.",
                notice: "Saved /Users/test/Pictures/Captures Export/Captures_2026-09-20_edited.png. History was not updated: The new file is safe, but the isolated native History location is unavailable."))
            try button("Save", in: controller.root).performClick(nil)
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            try render(controller.root, name: "screenshot-editor-export-bar-warning-minimum-\(appearance)")
            try showOutput(in: controller.root)
            try render(controller.root, name: "screenshot-editor-export-settings-minimum-\(appearance)")
            for control in controller.root.subviews where !control.isHidden {
                XCTAssertTrue(controller.root.bounds.contains(control.frame), "\(control) must fit at minimum size")
            }
        }
    }

    func testImageImportRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let background = layer(id: "background", name: "Original screenshot", x: 0, y: 0,
                                   visible: true, locked: true, opacity: 100)
            let imported = layer(id: "imported", name: "Asymmetric transparent overlay", x: 37, y: -11,
                                 visible: true, locked: false, opacity: 100)
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [background]))
            worker.importLayerID = "imported"
            worker.importedSnapshot = snapshot(id: "shot", unsaved: true,
                                               layers: [background, imported])
            var pickerCompletion: (([URL]) -> Void)?
            var decodeError: String?
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                imagePicker: { _, completion in pickerCompletion = completion },
                imageDecoder: { _ in
                    if let decodeError { throw AppBridgeError.backend(decodeError) }
                    return EditorDecodedImage(data: Data([
                        211, 17, 53, 255, 29, 197, 71, 127,
                        83, 37, 223, 191, 149, 101, 47, 255,
                    ]), width: 2, height: 2, bytesPerRow: 8,
                        name: "Asymmetric transparent overlay")
                })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showLayers(in: controller.root)
            try scrollLayerPropertiesEnd(in: controller.root)
            try render(controller.root, name: "screenshot-editor-import-normal-\(appearance)")

            try button("Add image layer", in: controller.root).performClick(nil)
            pickerCompletion?([URL(fileURLWithPath: "/tmp/import.png")])
            waitUntil { worker.imports.count == 1 && !controller.state.busy }
            try scrollLayersTop(in: controller.root)
            try render(controller.root, name: "screenshot-editor-import-success-\(appearance)")

            try scrollLayerPropertiesEnd(in: controller.root)
            decodeError = "The selected file does not contain a decodable still image."
            try button("Add image layer", in: controller.root).performClick(nil)
            pickerCompletion?([URL(fileURLWithPath: "/tmp/not-an-image.png")])
            waitUntil { labels(in: controller.root).contains { $0.contains("decodable still image") } }
            try render(controller.root, name: "screenshot-editor-import-error-\(appearance)")

            decodeError = nil; worker.failImport = true
            worker.failureMessage = "The decoded image exceeds the retained editor asset budget. The current draft, layer selection, undo history, and previously imported pixels remain open and recoverable."
            try button("Add image layer", in: controller.root).performClick(nil)
            pickerCompletion?([URL(fileURLWithPath: "/tmp/too-large.png")])
            waitUntil { !controller.state.busy && labels(in: controller.root).contains {
                $0.contains("retained editor asset budget")
            } }
            try render(controller.root,
                       name: "screenshot-editor-import-error-minimum-\(appearance)")
        }
    }

    func testImageTransformRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let transformed = layer(id: "stable-image", name: "Hidden locked asymmetric image",
                                    x: 37.5, y: -11.25, visible: false, locked: true, opacity: 64)
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true,
                                                              draft: true, layers: [transformed]))
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showLayers(in: controller.root)
            controller.toggleLayerMenu(id: "stable-image")
            try render(controller.root, name: "screenshot-editor-transform-controls-\(appearance)")

            worker.failLayerAction = "image_transform"
            worker.failureMessage = "The selected image transform could not be applied. The hidden locked layer, asymmetric pixels, draft, undo history, and selection remain recoverable."
            try button("Rotate right", in: controller.root).performClick(nil)
            try render(controller.root,
                       name: "screenshot-editor-transform-error-minimum-\(appearance)")
        }
    }

    func testClosedShapeRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 960, height: 540,
                                                              unsaved: true, draft: true,
                                                              layers: [shapeLayer(id: "existing-shape",
                                                                                  x: 48, y: 32)]))
            let controller = ScreenshotEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(at: appearance == "light" ? 0 : 1)
            _ = tool.sendAction(tool.action, to: tool.target)
            controller.drawOverlay.begin(at: NSPoint(x: 500, y: 390))
            controller.drawOverlay.drag(to: NSPoint(x: 90, y: 125))
            try render(controller.root, name: "screenshot-editor-draw-preview-\(appearance)")

            worker.failOperation = "create_closed_shape"
            worker.failureMessage = "The closed shape could not be created. The previous draft, layer selection, pixels, and undo history remain open and recoverable."
            controller.drawOverlay.end(at: NSPoint(x: 90, y: 125))
            try render(controller.root,
                       name: "screenshot-editor-draw-error-minimum-\(appearance)")
        }
    }

    func testPolygonRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: 960, height: 540))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            for title in ["Triangle", "Diamond", "Star"] {
                tool.selectItem(withTitle: title); _ = tool.sendAction(tool.action, to: tool.target)
                controller.drawOverlay.begin(at: NSPoint(x: 500, y: 390))
                controller.drawOverlay.drag(to: NSPoint(x: 90, y: 125))
                try render(controller.root, name: "screenshot-editor-polygon-\(title.lowercased())-\(appearance)")
                controller.drawOverlay.cancelGesture()
            }
            worker.failOperation = "create_closed_shape"
            worker.failureMessage = "The star could not be created. The previous draft, selection and undo history remain recoverable."
            controller.drawOverlay.begin(at: NSPoint(x: 500, y: 390))
            controller.drawOverlay.end(at: NSPoint(x: 90, y: 125))
            try render(controller.root, name: "screenshot-editor-polygon-error-minimum-\(appearance)")
        }
    }

    func testRealBridgeCropSaveReopenDiscardAndRetainedFrame() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        let opened = expectation(description: "open")
        var original: EditorPresentation?
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            original = try? result.get(); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        XCTAssertEqual(original?.snapshot.width, 7)
        XCTAssertEqual(original?.snapshot.height, 3)

        let cropped = expectation(description: "crop")
        var edited: EditorPresentation?
        worker.request(["operation": "crop", "rect": [
            "x": 2, "y": 1, "width": 4, "height": 2,
        ]]) { result in edited = try? result.get(); cropped.fulfill() }
        wait(for: [cropped], timeout: 5)
        XCTAssertEqual(edited?.image.width, 4); XCTAssertEqual(edited?.image.height, 2)
        XCTAssertEqual(rgba(try XCTUnwrap(edited?.image), x: 0, y: 0), [62, 71, 19, 255])

        let saved = expectation(description: "save")
        worker.request(["operation": "save_draft", "updated_at_ms": 123]) { result in
            XCTAssertFalse((try? result.get().snapshot.unsavedChanges) ?? true); saved.fulfill()
        }
        wait(for: [saved], timeout: 5)
        worker.close(); EditorWorker.flush()
        XCTAssertEqual(rgba(try XCTUnwrap(original?.image), x: 6, y: 2), [186, 142, 19, 255],
                       "an old CGImage/provider must retain its immutable Rust frame after close")

        let reopenedWorker = EditorWorker()
        let reopened = expectation(description: "reopen")
        reopenedWorker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                            artifactID: fixture.id) { result in
            let value = try? result.get()
            XCTAssertEqual(value?.image.width, 4); XCTAssertTrue(value?.snapshot.hasDraft == true)
            reopened.fulfill()
        }
        wait(for: [reopened], timeout: 5)
        let discarded = expectation(description: "discard")
        reopenedWorker.request(["operation": "discard_draft"]) { result in
            let value = try? result.get()
            XCTAssertEqual(value?.image.width, 7); XCTAssertFalse(value?.snapshot.hasDraft ?? true)
            discarded.fulfill()
        }
        wait(for: [discarded], timeout: 5)
        reopenedWorker.close(); EditorWorker.flush()
    }

    func testRealBridgeEncodesPngJpegAndWebpWithIndependentBytesAndAlphaPolicy() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture(transparentOrigin: true)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let fixtureData = try Data(contentsOf: fixture.history.appendingPathComponent(fixture.id)
            .appendingPathComponent("capture.png"))
        let fixtureSource = try XCTUnwrap(CGImageSourceCreateWithData(fixtureData as CFData, nil))
        XCTAssertEqual(renderedAlphaRange(try XCTUnwrap(
            CGImageSourceCreateImageAtIndex(fixtureSource, 0, nil))).lowerBound, 0,
            "the real-bridge fixture itself retains transparency")
        let worker = EditorWorker()
        let opened = expectation(description: "open for export")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            if case .failure(let error) = result { XCTFail("open failed: \(error)") }
            opened.fulfill()
        }
        wait(for: [opened], timeout: 5)

        // Copy's encode returns only the bytes; decode them here to check them.
        func decoded(_ data: Data?) -> CGImage? {
            guard let data, let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
            return CGImageSourceCreateImageAtIndex(source, 0, nil)
        }
        var outputs: [String: Data] = [:]
        for format in ["png", "jpeg", "webp"] {
            let encoded = expectation(description: "encode \(format)")
            worker.encode(["format": format, "quality": "compress", "quality_value": 85,
                           "png": format == "png" ? ["max_colors": 128] : [:]]) { result in
                outputs[format] = try? result.get(); encoded.fulfill()
            }
            wait(for: [encoded], timeout: 5)
        }
        XCTAssertEqual(Array(outputs["png"]?.prefix(4) ?? Data()), [137, 80, 78, 71])
        XCTAssertEqual(Array(outputs["jpeg"]?.prefix(2) ?? Data()), [255, 216])
        XCTAssertEqual(String(data: outputs["webp"]?.subdata(in: 8..<12) ?? Data(),
                              encoding: .ascii), "WEBP")
        XCTAssertEqual(decoded(outputs["png"])?.width, 7); XCTAssertEqual(decoded(outputs["webp"])?.height, 3)
        XCTAssertEqual(renderedAlphaRange(try XCTUnwrap(decoded(outputs["png"]))), 255...255,
                       "the default editor background composites transparent source pixels")
        XCTAssertEqual(renderedAlphaRange(try XCTUnwrap(decoded(outputs["jpeg"]))), 255...255,
                       "lossy output remains opaque")
        let resized = expectation(description: "encode asymmetric custom output")
        worker.encode(["format": "png", "quality": "preserve", "quality_value": 100, "png": [:],
                       "size": ["mode": "custom", "width": 5, "height": 2]]) { result in
            let output = decoded(try? result.get())
            XCTAssertEqual(output?.width, 5); XCTAssertEqual(output?.height, 2)
            resized.fulfill()
        }
        wait(for: [resized], timeout: 5)
        worker.close(); EditorWorker.flush()
        XCTAssertFalse(outputs["webp"]?.isEmpty ?? true,
                       "copied export bytes remain valid after session close")
    }

    func testRealBridgeSavesNewLossyCopyPublishesHistoryAndNeverOverwrites() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let output = fixture.root.appendingPathComponent("exports")
            .appendingPathComponent("edited-window.jpg")
        let worker = EditorWorker()
        let opened = expectation(description: "open for save")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            if case .failure(let error) = result { XCTFail("open failed: \(error)") }
            opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let request: [String: Any] = [
            "history_root": fixture.history.path,
            "destination": output.path,
            "options": ["format": "jpeg", "quality": "compress", "quality_value": 73,
                        "png": [:], "size": ["mode": "custom", "width": 4, "height": 6]],
            "mode": "display",
        ]
        let saved = expectation(description: "save new copy")
        worker.saveNew(request) { result in
            XCTAssertEqual(try? result.get(), .saved(path: output.path)); saved.fulfill()
        }
        wait(for: [saved], timeout: 5)
        let bytes = try Data(contentsOf: output)
        XCTAssertEqual(Array(bytes.prefix(2)), [255, 216])
        let historyEntries = try FileManager.default.contentsOfDirectory(at: fixture.history,
            includingPropertiesForKeys: nil).filter { $0.hasDirectoryPath }
        XCTAssertEqual(historyEntries.count, 2)
        let published = try XCTUnwrap(historyEntries.first { $0.lastPathComponent != fixture.id })
        let metadata = try JSONSerialization.jsonObject(with: Data(contentsOf:
            published.appendingPathComponent("metadata.json"))) as? [String: Any]
        XCTAssertEqual(metadata?["mode"] as? String, "display")
        XCTAssertEqual(metadata?["saved_path"] as? String, output.path)
        XCTAssertEqual(metadata?["width"] as? Int, 4); XCTAssertEqual(metadata?["height"] as? Int, 6)
        let savedSource = try XCTUnwrap(CGImageSourceCreateWithURL(output as CFURL, nil))
        let savedImage = try XCTUnwrap(CGImageSourceCreateImageAtIndex(savedSource, 0, nil))
        XCTAssertEqual(savedImage.width, 4); XCTAssertEqual(savedImage.height, 6)

        let collision = expectation(description: "reject overwrite")
        worker.saveNew(request) { result in
            if case .success = result { XCTFail("an existing export must not be overwritten") }
            collision.fulfill()
        }
        wait(for: [collision], timeout: 5)
        XCTAssertEqual(try Data(contentsOf: output), bytes)

        let drainedOutput = output.deletingLastPathComponent().appendingPathComponent("drained.jpg")
        var drainedRequest = request; drainedRequest["destination"] = drainedOutput.path
        let drained = expectation(description: "drained save callback")
        worker.saveNew(drainedRequest) { result in
            XCTAssertEqual(try? result.get(), .saved(path: drainedOutput.path)); drained.fulfill()
        }
        XCTAssertNoThrow(try worker.prepareForTermination().get(),
                         "quit drains an accepted publication before freeing the session")
        XCTAssertTrue(FileManager.default.fileExists(atPath: drainedOutput.path))
        wait(for: [drained], timeout: 5)
    }

    func testRealBridgeExportBarSaveOverwritesAdoptedFileAndEstimatesExactBytes() throws {
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "opened")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            XCTAssertNotNil(try? result.get()); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let options: [String: Any] = ["format": "png", "quality": "preserve", "quality_value": 100,
                                      "png": [String: Any](), "size": ["mode": "original"]]
        var estimate: EditorEstimate?
        let estimated = expectation(description: "estimated")
        worker.estimate(["options": options, "original_bytes": UInt64(1_234)]) { result in
            estimate = try? result.get(); estimated.fulfill()
        }
        wait(for: [estimated], timeout: 5)
        XCTAssertEqual(estimate?.baselineBytes, 1_234, "Preserve compares with the original file size")

        let output = fixture.root.appendingPathComponent("exports/edited.png")
        func save(_ plan: [String: Any]) -> Result<EditorExportSaved, Error>? {
            var saved: Result<EditorExportSaved, Error>?
            let done = expectation(description: "saved")
            worker.save(["history_root": fixture.history.path, "plan": plan, "options": options,
                         "mode": "region"]) { saved = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            return saved
        }
        let first = try XCTUnwrap(try save(["kind": "new_file", "path": output.path])?.get())
        XCTAssertEqual(first.path, output.path)
        XCTAssertEqual(first.notice, "Saved \(output.path)")
        XCTAssertNil(first.warning)
        let written = try Data(contentsOf: output)
        XCTAssertEqual(first.sizeBytes, UInt64(written.count))
        XCTAssertEqual(estimate?.bytes, UInt64(written.count), "Est. size is exactly what Save writes")
        let artifactID = try XCTUnwrap(first.artifactID)
        XCTAssertNotEqual(artifactID, fixture.id)

        let bar = try NativeExportBar.present([
            "init": ["source": ["artifact_id": artifactID, "path": output.path],
                     "default_directory": "/unused", "default_stem": "unused"],
            "options": options, "document_size": [7, 3],
        ])
        XCTAssertTrue(bar.planOverwrites)
        XCTAssertEqual(bar.planArtifactID, artifactID)
        XCTAssertEqual(bar.stem, "edited")
        XCTAssertEqual(bar.suffix, ".png")
        XCTAssertFalse(bar.formatRequiresCopy)
        let second = try XCTUnwrap(try save(try XCTUnwrap(bar.plan))?.get())
        XCTAssertEqual(second.notice, "Saved changes to the original")
        XCTAssertEqual(second.artifactID, artifactID)
        guard case .failure(let error)? = save(["kind": "new_file", "path": output.path]) else {
            return XCTFail("a new file never replaces an existing one")
        }
        XCTAssertEqual(error.localizedDescription, "edited.png already exists. Choose another filename.")
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(atPath: fixture.history.path).count, 2)

        worker.close(); EditorWorker.flush()
        let restored = expectation(description: "restored adopted source under stable draft owner")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id, sourceArtifactID: artifactID) { result in
            switch result {
            case .success(let presentation):
                XCTAssertEqual(presentation.snapshot.artifactID, fixture.id)
                XCTAssertEqual(presentation.snapshot.sourceArtifactID, artifactID)
                XCTAssertEqual(presentation.snapshot.originalExportPath, output.path)
            case .failure(let error): XCTFail(error.localizedDescription)
            }
            restored.fulfill()
        }
        wait(for: [restored], timeout: 5)
    }

    func testImageIODecoderAppliesExifOrientationAndProducesStraightSrgbRgba() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let sourcePixels: [[UInt8]] = [
            [10, 20, 30, 255], [40, 50, 60, 255],
            [70, 80, 90, 128], [100, 110, 120, 255],
            [130, 140, 150, 255], [160, 170, 180, 255],
        ]
        let oriented = root.appendingPathComponent("asymmetric-oriented.tiff")
        try writeTiff(url: oriented, width: 2, height: 3, bytes: sourcePixels.flatMap { $0 },
                      colorSpace: try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB)),
                      bitsPerPixel: 32, alpha: .last, orientation: 6)
        let decoded = try EditorImageDecoder.decode(oriented)
        XCTAssertEqual(decoded.width, 3); XCTAssertEqual(decoded.height, 2)
        XCTAssertEqual(decoded.bytesPerRow, 12); XCTAssertEqual(decoded.name, "asymmetric-oriented")
        let expected: [[UInt8]] = [sourcePixels[4], sourcePixels[2], sourcePixels[0],
                                   sourcePixels[5], sourcePixels[3], sourcePixels[1]]
        for (index, value) in expected.enumerated() {
            let actual = Array(decoded.data[(index * 4)..<(index * 4 + 4)])
            for channel in 0..<4 {
                XCTAssertEqual(Double(actual[channel]), Double(value[channel]), accuracy: 2,
                               "oriented pixel \(index), channel \(channel)")
            }
        }

        let p3URL = root.appendingPathComponent("display-p3.tiff")
        let p3 = try XCTUnwrap(CGColorSpace(name: CGColorSpace.displayP3))
        try writeTiff(url: p3URL, width: 1, height: 1, bytes: [180, 80, 40, 255],
                      colorSpace: p3, bitsPerPixel: 32, alpha: .last)
        let convertedP3 = try EditorImageDecoder.decode(p3URL)
        XCTAssertEqual(convertedP3.data[3], 255)
        XCTAssertNotEqual(Array(convertedP3.data.prefix(3)), [180, 80, 40],
                          "Display P3 samples are color-converted, not relabeled as sRGB")

        let cmykURL = root.appendingPathComponent("cmyk.tiff")
        try writeTiff(url: cmykURL, width: 1, height: 1, bytes: [0, 255, 255, 0],
                      colorSpace: CGColorSpaceCreateDeviceCMYK(), bitsPerPixel: 32, alpha: .none)
        let convertedCMYK = try EditorImageDecoder.decode(cmykURL)
        XCTAssertGreaterThan(convertedCMYK.data[0], 200)
        XCTAssertGreaterThan(Int(convertedCMYK.data[0]) - Int(convertedCMYK.data[1]), 150)
        XCTAssertGreaterThan(Int(convertedCMYK.data[0]) - Int(convertedCMYK.data[2]), 150)
        XCTAssertEqual(convertedCMYK.data[3], 255)
    }

    func testSvgImportUsesSharedBoundedStraightAlphaDecoder() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("Vector é.SVG")
        // Nested uses compose (2+1, 1-2) + (3-2, 4-1) = (4,2).
        // Shift shapes by (-4,-2); the 0.5 viewBox scale leaves the expected pixels unchanged.
        let svg = """
        <svg xmlns="http://www.w3.org/2000/svg" height="4" viewBox="0 0 6 8">
          <defs><g id="shapes">
            <rect x="-2" y="2" width="2" height="2" fill="#0b49d3" opacity="0.5"/>
            <path d="M0 -2H2V0H0Z" fill="#359711"/>
          </g><g id="nested">
            <use href="#shapes" x="3" y="4" transform="translate(-2 -1)"/>
          </g></defs>
          <use href="#nested" x="2" y="1" transform="translate(1 -2)"/>
        </svg>
        """
        try Data(svg.utf8).write(to: url)
        XCTAssertTrue(NativeEditorCanvas.isSupportedImage(url))
        let decoded = try EditorImageDecoder.decode(url)
        XCTAssertEqual(decoded.name, "Vector é")
        XCTAssertEqual(decoded.width, 3); XCTAssertEqual(decoded.height, 4)
        XCTAssertEqual(decoded.bytesPerRow, 12)
        try FileManager.default.removeItem(at: url)
        for y in 0..<4 {
            for x in 0..<3 {
                let actual = Array(decoded.data[((y * 3 + x) * 4)..<((y * 3 + x + 1) * 4)])
                if x == 1 && y == 2 {
                    for (actual, expected) in zip(actual, [11, 73, 211, 128]) {
                        XCTAssertLessThanOrEqual(abs(Int(actual) - expected), 1)
                    }
                } else {
                    XCTAssertEqual(actual, x == 2 && y == 0 ? [53, 151, 17, 255] : [0, 0, 0, 0])
                }
            }
        }
        try Data("<svg xmlns='http://www.w3.org/2000/svg' width='3' height='4'><use href='private.svg#shapes'/></svg>".utf8).write(to: url)
        XCTAssertThrowsError(try EditorImageDecoder.decode(url)) { error in
            XCTAssertTrue(error.localizedDescription.contains("Convert"))
        }
    }

    func testImageIOImportsOnlyTheOffsetGifFirstFrameWithLogicalCanvasTransparency() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("animation.GIF")
        // Same independently specified two-frame GIF as the shared Rust test:
        // 3×4 logical canvas, blue then transparent at (1,2), later black at (0,0).
        let bytes: [UInt8] = [
            71, 73, 70, 56, 57, 97, 3, 0, 4, 0, 128, 1, 0, 0, 0, 0, 11, 73, 211,
            33, 249, 4, 1, 0, 0, 0, 0, 44, 1, 0, 2, 0, 2, 0, 1, 0, 0, 2, 2, 12, 10, 0,
            33, 249, 4, 0, 0, 0, 0, 0, 44, 0, 0, 0, 0, 2, 0, 1, 0, 0, 2, 2, 4, 10, 0, 59,
        ]
        try Data(bytes).write(to: url)
        XCTAssertTrue(NativeEditorCanvas.isSupportedImage(url))
        let decoded = try EditorImageDecoder.decode(url)
        XCTAssertEqual(decoded.width, 3); XCTAssertEqual(decoded.height, 4)
        XCTAssertEqual(decoded.bytesPerRow, 12)
        for y in 0..<4 {
            for x in 0..<3 {
                let offset = (y * 3 + x) * 4
                let expected: [UInt8] = x == 1 && y == 2 ? [11, 73, 211, 255] : [0, 0, 0, 0]
                XCTAssertEqual(Array(decoded.data[offset..<(offset + 4)]), expected, "\(x),\(y)")
            }
        }
    }

    func testImageIOBmpImportsNormalizeAsymmetricTopDownAndBottomUpRows() throws {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: root) }
        let url = root.appendingPathComponent("layer.BMP")
        let pixels: [[UInt8]] = [[11, 73, 211], [31, 51, 91], [53, 97, 17],
                                 [107, 7, 61], [41, 131, 83], [149, 23, 193]]
        for topDown in [false, true] {
            var bytes = [UInt8](repeating: 0, count: 54)
            bytes[0..<2] = [66, 77][...]
            func word(_ offset: Int, _ value: UInt32) {
                bytes.replaceSubrange(offset..<(offset + 4), with: (0..<4).map { UInt8((value >> ($0 * 8)) & 255) })
            }
            word(2, 78); word(10, 54); word(14, 40); word(18, 2)
            word(22, UInt32(bitPattern: topDown ? -3 : 3))
            bytes[26] = 1; bytes[28] = 24
            for row in 0..<3 {
                let y = topDown ? row : 2 - row
                for x in 0..<2 {
                    let pixel = pixels[y * 2 + x]
                    bytes += [pixel[2], pixel[1], pixel[0]]
                }
                bytes += [0, 0] // 24-bit rows pad to four-byte boundaries.
            }
            try Data(bytes).write(to: url)
            XCTAssertTrue(NativeEditorCanvas.isSupportedImage(url))
            let decoded = try EditorImageDecoder.decode(url)
            XCTAssertEqual(decoded.width, 2); XCTAssertEqual(decoded.height, 3)
            XCTAssertEqual(Array(decoded.data), pixels.flatMap { $0 + [255] })
        }
    }

    func testRealBridgeImportedPixelsSurviveSourceRemovalDraftSaveAndReopen() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let external = fixture.root.appendingPathComponent("external.png")
        let importPixels = Data([
            211, 17, 53, 255, 29, 197, 71, 127,
            83, 37, 223, 191, 149, 101, 47, 255,
        ])
        try importPixels.write(to: external)
        let decoded = EditorDecodedImage(data: importPixels, width: 2, height: 2,
                                         bytesPerRow: 8, name: "Detached source")
        let worker = EditorWorker()
        let opened = expectation(description: "open for import")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            if case .failure(let error) = result { XCTFail("open failed: \(error)") }
            opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let imported = expectation(description: "import")
        var importedLayerID: String?
        worker.importImage(decoded, selectedID: nil, point: nil) { result in
            let value = try? result.get()
            importedLayerID = value?.layerID
            XCTAssertTrue(value?.presentation.snapshot.unsavedChanges == true)
            XCTAssertEqual(value?.presentation.snapshot.layers.first?.name, "Detached source")
            imported.fulfill()
        }
        wait(for: [imported], timeout: 5)
        try FileManager.default.removeItem(at: external)
        let undone = expectation(description: "undo imported layer")
        worker.request(["operation": "undo"]) { result in
            XCTAssertFalse((try? result.get().snapshot.layers.contains {
                $0.id == importedLayerID
            }) ?? true)
            undone.fulfill()
        }
        wait(for: [undone], timeout: 5)
        let redone = expectation(description: "redo imported layer")
        worker.request(["operation": "redo"]) { result in
            XCTAssertTrue((try? result.get().snapshot.layers.contains {
                $0.id == importedLayerID
            }) ?? false)
            redone.fulfill()
        }
        wait(for: [redone], timeout: 5)
        let saved = expectation(description: "save imported draft")
        worker.request(["operation": "save_draft", "updated_at_ms": 456]) { result in
            XCTAssertFalse((try? result.get().snapshot.unsavedChanges) ?? true); saved.fulfill()
        }
        wait(for: [saved], timeout: 5)
        worker.close(); EditorWorker.flush()

        let reopened = EditorWorker()
        let restored = expectation(description: "restore imported draft")
        reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                      artifactID: fixture.id) { result in
            let value = try? result.get()
            XCTAssertEqual(value?.snapshot.layers.first?.id, importedLayerID)
            XCTAssertEqual(value?.snapshot.layers.first?.name, "Detached source")
            XCTAssertTrue(value?.snapshot.hasDraft == true)
            restored.fulfill()
        }
        wait(for: [restored], timeout: 5)
        reopened.close(); EditorWorker.flush()
    }

    func testRealBridgeImageTransformPixelsUndoRedoAndDraftReopen() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        let opened = expectation(description: "open for transform")
        var layerID: String?
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            layerID = (try? result.get())?.snapshot.layers.first?.id
            opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let selectedID = try XCTUnwrap(layerID)
        let transform = expectation(description: "rotate clockwise")
        worker.request(["operation": "layer", "id": selectedID,
                        "edit": ["action": "image_transform", "transform": "rotate-clockwise"]]) {
            result in
            let value = try? result.get()
            XCTAssertEqual(value?.snapshot.artifactID, fixture.id)
            XCTAssertEqual(value?.snapshot.layers.first?.id, selectedID)
            XCTAssertEqual(value?.image.width, 3); XCTAssertEqual(value?.image.height, 7)
            if let image = value?.image {
                XCTAssertEqual(self.rgba(image, x: 0, y: 0), [0, 142, 19, 255])
                XCTAssertEqual(self.rgba(image, x: 2, y: 6), [186, 0, 19, 255])
            }
            transform.fulfill()
        }
        wait(for: [transform], timeout: 5)

        let undone = expectation(description: "undo transform")
        worker.request(["operation": "undo"]) { result in
            let value = try? result.get()
            XCTAssertEqual(value?.image.width, 7); XCTAssertEqual(value?.image.height, 3)
            if let image = value?.image {
                XCTAssertEqual(self.rgba(image, x: 6, y: 2), [186, 142, 19, 255])
            }
            undone.fulfill()
        }
        wait(for: [undone], timeout: 5)
        let redone = expectation(description: "redo transform")
        worker.request(["operation": "redo"]) { result in
            XCTAssertEqual((try? result.get().image.width), 3); redone.fulfill()
        }
        wait(for: [redone], timeout: 5)
        let saved = expectation(description: "save transformed draft")
        worker.request(["operation": "save_draft", "updated_at_ms": 789]) { result in
            XCTAssertFalse((try? result.get().snapshot.unsavedChanges) ?? true); saved.fulfill()
        }
        wait(for: [saved], timeout: 5)
        worker.close(); EditorWorker.flush()

        let reopened = EditorWorker()
        let restored = expectation(description: "reopen transformed draft")
        reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                      artifactID: fixture.id) { result in
            let value = try? result.get()
            XCTAssertEqual(value?.snapshot.layers.first?.id, selectedID)
            XCTAssertTrue(value?.snapshot.hasDraft == true)
            XCTAssertEqual(value?.image.width, 3); XCTAssertEqual(value?.image.height, 7)
            restored.fulfill()
        }
        wait(for: [restored], timeout: 5)
        reopened.close(); EditorWorker.flush()
    }

    func testRealBridgeClosedShapePixelsClippingExpansionHistoryAndDraftReopen() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        let opened = expectation(description: "open for shape creation")
        var original: EditorPresentation?
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            original = try? result.get(); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let originalID = try XCTUnwrap(original?.snapshot.layers.first?.id)

        let rectangle = expectation(description: "reverse partially clipped rectangle")
        var rectangleID: String?
        worker.request([
            "operation": "create_closed_shape", "shape": "rectangle",
            "start": ["x": 6.0, "y": 3.0], "end": ["x": 2.0, "y": -1.0],
        ]) { result in
            let value = try? result.get()
            rectangleID = value?.snapshot.layers.first?.id
            XCTAssertNotEqual(rectangleID, originalID)
            XCTAssertEqual(value?.snapshot.width, 7); XCTAssertEqual(value?.snapshot.height, 3,
                           "a partially clipped shape does not expand the canvas")
            if let image = value?.image {
                XCTAssertEqual(self.rgba(image, x: 3, y: 2), [255, 59, 92, 255])
            }
            rectangle.fulfill()
        }
        wait(for: [rectangle], timeout: 5)

        let undone = expectation(description: "undo shape")
        worker.request(["operation": "undo"]) { result in
            let value = try? result.get()
            XCTAssertEqual(value?.snapshot.layers.map(\.id), [originalID])
            if let image = value?.image {
                XCTAssertEqual(self.rgba(image, x: 3, y: 2), [93, 142, 19, 255])
            }
            undone.fulfill()
        }
        wait(for: [undone], timeout: 5)
        let redone = expectation(description: "redo shape")
        worker.request(["operation": "redo"]) { result in
            XCTAssertEqual((try? result.get())?.snapshot.layers.first?.id, rectangleID)
            redone.fulfill()
        }
        wait(for: [redone], timeout: 5)

        let ellipse = expectation(description: "fully outside ellipse expands")
        var expanded: EditorPresentation?
        worker.request([
            "operation": "create_closed_shape", "shape": "ellipse",
            "start": ["x": -20.0, "y": -15.0], "end": ["x": -16.0, "y": -11.0],
        ]) { result in
            expanded = try? result.get(); ellipse.fulfill()
        }
        wait(for: [ellipse], timeout: 5)
        let expandedValue = try XCTUnwrap(expanded)
        XCTAssertEqual(expandedValue.snapshot.width, 32)
        XCTAssertEqual(expandedValue.snapshot.height, 23)
        XCTAssertEqual(expandedValue.snapshot.layers.count, 3)
        XCTAssertNotEqual(expandedValue.snapshot.layers[0].id, rectangleID)
        XCTAssertEqual(rgba(expandedValue.image, x: 7, y: 7), [255, 59, 92, 255])
        XCTAssertEqual(rgba(expandedValue.image, x: 25, y: 20), [0, 0, 19, 255])

        let saved = expectation(description: "save shape draft")
        worker.request(["operation": "save_draft", "updated_at_ms": 987]) { result in
            XCTAssertFalse((try? result.get().snapshot.unsavedChanges) ?? true)
            saved.fulfill()
        }
        wait(for: [saved], timeout: 5)
        worker.close(); EditorWorker.flush()

        let reopened = EditorWorker()
        let restored = expectation(description: "reopen shape draft")
        reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                      artifactID: fixture.id) { result in
            let value = try? result.get()
            XCTAssertTrue(value?.snapshot.hasDraft == true)
            XCTAssertEqual(value?.snapshot.width, 32); XCTAssertEqual(value?.snapshot.height, 23)
            XCTAssertEqual(value?.snapshot.layers.count, 3)
            if let image = value?.image {
                XCTAssertEqual(self.rgba(image, x: 7, y: 7), [255, 59, 92, 255])
                XCTAssertEqual(self.rgba(image, x: 25, y: 20), [0, 0, 19, 255])
            }
            restored.fulfill()
        }
        wait(for: [restored], timeout: 5)
        reopened.close(); EditorWorker.flush()
    }

    func testAnnotationFieldsApplyLiveMinimalPatchesFoldedByField() throws {
        _ = NSApplication.shared
        let formatter = NumberFormatter()
        formatter.locale = Locale(identifier: "de_DE"); formatter.numberStyle = .decimal
        formatter.usesGroupingSeparator = false; formatter.maximumFractionDigits = 3
        let controls = EditorAnnotationControls(tokens: Tokens.variants["light-mustard"]!, formatter: formatter,
                                                width: ScreenshotEditorController.contentWidth)
        var values = annotationStyle()
        values["color"] = "legacy-color"; values["strokeWidth"] = 8.123456
        let original = try XCTUnwrap(NativeAnnotationStyle(values))
        controls.setStyle(original); controls.setReady(true)
        var patches: [[String: Any]] = []
        var keys: [String?] = []
        var opacities: [Double] = []
        controls.apply = { patch, field in patches.append(patch); keys.append(field) }
        controls.opacityChanged = { opacities.append($0) }
        XCTAssertTrue(descendants(in: controls).compactMap { $0 as? CaptureButton }
            .allSatisfy { $0.title != "Apply style" && $0.title != "Reset fields" },
                      "shipping applies style changes as they are made")
        // Shipping order, labels above controls: Stroke, Stroke color, Stroke
        // width, Opacity, Drop shadow and its settings, Filled shape, Fill color.
        let order: [NSView] = [controls.strokeCheck, controls.strokeSwatches, controls.strokeWidthSlider,
                               controls.opacitySlider, controls.shadowCheck, controls.shadowFields,
                               controls.fillCheck, controls.fillSwatches]
        XCTAssertTrue(order.allSatisfy { !$0.isHidden })
        XCTAssertEqual(order.map(\.frame.minY), order.map(\.frame.minY).sorted())
        XCTAssertEqual(Set(order.map(\.frame.minY)).count, order.count, "one control per row")
        XCTAssertEqual(controls.shadowFields.frame.minX, EditorDropShadowFields.indent,
                       "shadow settings align with the Drop shadow label")
        XCTAssertEqual([controls.strokeCheck, controls.shadowCheck, controls.fillCheck].map(\.title),
                       ["Stroke", "Drop shadow", "Filled shape"])
        // Shipping RangeSliders with value readouts; offsets stay NumberInputs.
        let width = try rangeSlider("Stroke width", in: controls)
        XCTAssertEqual(width.slider.minValue, 2); XCTAssertEqual(width.slider.maxValue, 40)
        XCTAssertEqual(width.readout.stringValue, "8 px")
        let shadowOpacity = try rangeSlider("Shadow opacity", in: controls)
        XCTAssertEqual(shadowOpacity.slider.maxValue, 100)
        XCTAssertEqual(shadowOpacity.readout.stringValue, "70%")
        let blur = try rangeSlider("Shadow blur", in: controls)
        XCTAssertEqual(blur.slider.maxValue, 100)
        XCTAssertEqual(blur.readout.stringValue, "3 px")
        XCTAssertTrue(patches.isEmpty, "displaying resolved values is not an edit")
        let shadowY = try field("Shadow Y offset", in: controls)
        XCTAssertTrue(shadowY is TokenNumberField)
        XCTAssertEqual(shadowY.stringValue, "-3")
        // Shipping `commitOffset`: an unparsable entry keeps the offset; a
        // number commits rounded and clamped to ±500.
        shadowY.stringValue = "-"
        _ = shadowY.sendAction(shadowY.action, to: shadowY.target)
        XCTAssertTrue(patches.isEmpty)
        XCTAssertEqual(shadowY.stringValue, "-3")
        shadowY.stringValue = "-12,75"
        _ = shadowY.sendAction(shadowY.action, to: shadowY.target)
        XCTAssertEqual(patches.count, 1)
        XCTAssertEqual(patches[0] as NSDictionary, ["dropShadowStyle": ["offsetY": -13.0]] as NSDictionary)
        XCTAssertEqual(keys, ["shadow-y"])
        XCTAssertEqual(shadowY.stringValue, "-13")
        shadowY.stringValue = "900"
        _ = shadowY.sendAction(shadowY.action, to: shadowY.target)
        XCTAssertEqual(patches.last as NSDictionary?, ["dropShadowStyle": ["offsetY": 500.0]] as NSDictionary)
        XCTAssertEqual(keys.last, "shadow-y", "one field's changes fold into one undo step")
        // Stroke, fill and shadow colors use the shared shipping swatch row.
        for name in ["Stroke color", "Fill color", "Shadow color"] {
            let row = try swatchRow(name, in: controls)
            XCTAssertEqual(row.swatchButtons.map(\.swatchHex), EditorColors.swatches)
            XCTAssertEqual(row.swatchButtons.map { $0.accessibilityLabel() ?? "" },
                           EditorColors.swatches.map { "\(name): \($0)" })
            XCTAssertEqual(row.customWell.accessibilityLabel(), "Custom color")
        }
        XCTAssertFalse(try swatchRow("Stroke color", in: controls).swatchButtons.contains(where: \.active),
                       "a legacy value matches no swatch")
        try swatchButton("Stroke color: #2d9cff", in: controls).performClick(nil)
        XCTAssertEqual(patches.last?["color"] as? String, "#2d9cff", "a swatch applies at once")
        XCTAssertEqual(keys.last, "stroke-color")
        XCTAssertTrue(try swatchButton("Stroke color: #2d9cff", in: controls).active)
        let picker = try swatchRow("Stroke color", in: controls).customWell
        picker.color = NSColor(srgbRed: 0.2, green: 0.4, blue: 0.6, alpha: 1)
        _ = picker.sendAction(picker.action, to: picker.target)
        XCTAssertEqual(patches.last?["color"] as? String, "#336699")
        XCTAssertEqual(keys.last, "stroke-color", "one color burst folds into one undo step")
        try swatchButton("Shadow color: #2d9cff", in: controls).performClick(nil)
        XCTAssertEqual((patches.last?["dropShadowStyle"] as? [String: Any])?["color"] as? String, "#2d9cff")
        XCTAssertEqual(keys.last, "shadow-color")

        // The published style catches up; a slider then patches against it.
        var landed = original
        landed.color = "#336699"; landed.shadowY = 500; landed.shadowColor = "#2d9cff"
        controls.setStyle(landed)
        let count = patches.count
        width.slider.doubleValue = 13.4
        _ = width.slider.sendAction(width.slider.action, to: width.slider.target)
        XCTAssertEqual(patches.count, count + 1)
        XCTAssertEqual(patches.last as NSDictionary?, ["strokeWidth": 13.0] as NSDictionary)
        XCTAssertEqual(keys.last, "stroke-width")
        XCTAssertEqual(width.readout.stringValue, "13 px")
        blur.slider.doubleValue = 40
        _ = blur.slider.sendAction(blur.slider.action, to: blur.slider.target)
        XCTAssertEqual((patches.last?["dropShadowStyle"] as? [String: Any])?["blur"] as? Double, 40)
        XCTAssertEqual(keys.last, "shadow-blur")

        controls.setStyle(original)
        controls.shadowCheck.performClick(nil)
        XCTAssertEqual(patches.last as NSDictionary?, ["dropShadow": false] as NSDictionary)
        XCTAssertEqual(keys.last, .some(nil), "each toggle is its own undo step")
        XCTAssertTrue(controls.shadowFields.isHidden)
        controls.fillCheck.performClick(nil)
        XCTAssertEqual(patches.last as NSDictionary?, ["dropShadow": false, "fill": NSNull()] as NSDictionary)
        XCTAssertTrue(controls.fillSwatches.isHidden)
        controls.fillCheck.performClick(nil)
        XCTAssertEqual(patches.last?["fill"] as? String, "legacy-color",
                       "shipping fills with the stroke color when Filled shape turns on")
        controls.strokeCheck.performClick(nil)
        XCTAssertEqual(patches.last?["strokeEnabled"] as? Bool, false)
        XCTAssertTrue(controls.strokeSwatches.isHidden && controls.strokeWidthSlider.isHidden,
                      "an unstroked shape hides Stroke color and Stroke width")

        let opacity = try rangeSlider("Opacity", in: controls)
        controls.setOpacity(80)
        XCTAssertEqual(opacity.slider.doubleValue, 80)
        XCTAssertEqual(opacity.readout.stringValue, "80%")
        opacity.slider.doubleValue = 42.4
        _ = opacity.slider.sendAction(opacity.slider.action, to: opacity.slider.target)
        XCTAssertEqual(opacities, [42])

        values["closed"] = false
        controls.setStyle(try XCTUnwrap(NativeAnnotationStyle(values)))
        XCTAssertTrue(controls.strokeCheck.isHidden)
        XCTAssertTrue(controls.fillCheck.isHidden && controls.fillSwatches.isHidden)
        XCTAssertFalse(controls.strokeSwatches.isHidden, "open shapes always stroke")
        width.slider.doubleValue = 3
        _ = width.slider.sendAction(width.slider.action, to: width.slider.target)
        XCTAssertEqual(patches.last as NSDictionary?, ["strokeWidth": 3.0] as NSDictionary)
        XCTAssertEqual(keys.last, "stroke-width")
        controls.setReady(false)
        XCTAssertFalse(width.isEnabled)
        XCTAssertFalse(shadowY.isEnabled)
    }

    func testAnnotationStylesApplyLiveQueueWhileBusyAndFoldUndoByField() throws {
        _ = NSApplication.shared
        var hidden = shapeLayer(id: "shape", x: 5, y: 7)
        hidden["locked"] = true; hidden["visible"] = false
        let published = snapshot(id: "shot", layers: [
            layer(id: "image", name: "Original", x: 0, y: 0, visible: true, locked: true, opacity: 100), hidden,
        ], annotations: ["shape": annotationStyle()])
        let worker = FakeEditorWorker(snapshot: published)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.window.setContentSize(NSSize(width: 1000, height: 600))
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 1; _ = sections.sendAction(sections.action, to: sections.target)
        try table("Screenshot layers", in: controller.root)
            .selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertNotNil(controller.compareView.afterImage, "showing the style is not an edit")
        worker.deferRequests = true
        try swatchButton("Fill color: #36c96b", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.requests.last?["id"] as? String, "shape")
        let edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual(edit as NSDictionary, ["action": "annotation_style", "patch": ["fill": "#36c96b"]] as NSDictionary)
        XCTAssertEqual(worker.liveKeys, ["style:shape:fill-color"])
        XCTAssertTrue(controller.state.busy)
        XCTAssertEqual(worker.compares.count, 1, "a pending edit does not encode")
        // Fields stay live while an edit applies; the newest change per field queues.
        XCTAssertTrue(try swatchRow("Fill color", in: controller.root).isEnabled)
        try swatchButton("Fill color: #2d9cff", in: controller.root).performClick(nil)
        try swatchButton("Fill color: #8b5cf6", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.requests.count, 1)
        XCTAssertEqual(try swatchRow("Fill color", in: controller.root).selectedHex, "#8b5cf6",
                       "a queued change is not reset by the landing edit")
        worker.completePending(with: published)
        XCTAssertEqual(try swatchRow("Fill color", in: controller.root).selectedHex, "#8b5cf6")
        waitUntil { worker.liveKeys.count == 2 }
        XCTAssertEqual(worker.liveKeys, ["style:shape:fill-color", "style:shape:fill-color"],
                       "one fill burst is one undo step")
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["patch"] as? NSDictionary,
                       ["fill": "#8b5cf6"] as NSDictionary)
        worker.deferRequests = false
        worker.completePending(with: published)
        try annotationToggle("Drop shadow", in: controller.root).performClick(nil)
        XCTAssertTrue(worker.liveKeys.last?.hasPrefix("style:once:") == true, "a toggle is its own step")
        let opacity = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSSlider }
            .first { $0.accessibilityLabel() == "Opacity" })
        opacity.doubleValue = 55
        _ = opacity.sendAction(opacity.action, to: opacity.target)
        XCTAssertEqual(worker.liveKeys.last, "opacity:shape")
        XCTAssertEqual(worker.requests.last?["edit"] as? NSDictionary,
                       ["action": "opacity", "opacity": 55.0] as NSDictionary)

        worker.failLayerAction = "annotation_style"
        try swatchButton("Stroke color: #2d9cff", in: controller.root).performClick(nil)
        XCTAssertFalse(controller.state.busy)
        XCTAssertEqual(try table("Screenshot layers", in: controller.root).selectedRow, 0)
        let layerTable = try table("Screenshot layers", in: controller.root)
        layerTable.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
        XCTAssertTrue(try swatchRow("Fill color", in: controller.root).isHiddenOrHasHiddenAncestor)
        layerTable.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        XCTAssertEqual(try swatchRow("Fill color", in: controller.root).selectedHex, "#E04090")
    }

    func testPropertiesHeadingsStayOutsideTheScrolledFieldsAtMinimumSize() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true,
                layers: [shapeLayer(id: "shape", x: 5, y: 7)], annotations: ["shape": annotationStyle()]))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            for tool in ["selected", "text", "crop", "erase"] {
                let control: NSView
                switch tool {
                case "selected":
                    try showLayers(in: controller.root)
                    control = try field("Shadow Y offset", in: controller.root)
                case "text":
                    controller.selectDrawTool(.text)
                    control = try field("New text size", in: controller.root)
                case "crop":
                    try showGeometry(in: controller.root)
                    control = try popup("Crop aspect", in: controller.root)
                default:
                    controller.selectDrawTool(.erase)
                    control = try rangeSlider("Brush softness", in: controller.root).slider
                }
                let scroll = try XCTUnwrap(control.enclosingScrollView)
                let heading = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSTextField }
                    .first { $0.accessibilityLabel() == "Properties heading" && !$0.isHiddenOrHasHiddenAncestor })
                XCTAssertNil(heading.enclosingScrollView, "\(tool): title cannot scroll with the fields")
                XCTAssertFalse(heading.stringValue.isEmpty)
                for size in [NSSize(width: 1000, height: 600), NSSize(width: 860, height: 600)] {
                    controller.window.setContentSize(size)
                    let initial = heading.convert(heading.bounds, to: controller.root)
                    let document = try XCTUnwrap(scroll.documentView)
                    scroll.contentView.scroll(to: NSPoint(x: 0, y: max(0,
                        document.bounds.height - scroll.contentView.bounds.height)))
                    scroll.reflectScrolledClipView(scroll.contentView)
                    control.scrollToVisible(control.bounds)
                    controller.root.layoutSubtreeIfNeeded()
                    XCTAssertEqual(heading.convert(heading.bounds, to: controller.root), initial)
                    XCTAssertTrue(heading.visibleRect.contains(heading.bounds))
                    let clip = scroll.contentView.convert(scroll.contentView.bounds, to: controller.root)
                    XCTAssertGreaterThanOrEqual(clip.minY, initial.maxY, "title cannot cover a reachable control")
                    XCTAssertTrue(scroll.contentView.bounds.contains(control.convert(control.bounds, to: scroll.contentView)),
                                  "\(tool): the requested field remains reachable")
                }
                try render(controller.root, name: "screenshot-editor-pinned-\(tool)-\(appearance)")
            }
            XCTAssertTrue(worker.requests.isEmpty, "scrolling and tool changes never edit the document")
        }
    }

    func testAnnotationRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true, draft: true,
                layers: [shapeLayer(id: "shape", x: 5, y: 7)], annotations: ["shape": annotationStyle()]))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.window.setContentSize(NSSize(width: 1000, height: 600))
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showLayers(in: controller.root)
            let shadowY = try field("Shadow Y offset", in: controller.root)
            let scroll = try XCTUnwrap(shadowY.enclosingScrollView)
            let document = try XCTUnwrap(scroll.documentView)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: 550))
            scroll.reflectScrolledClipView(scroll.contentView)
            controller.root.layoutSubtreeIfNeeded()
            for row in descendants(in: controller.root).compactMap({ $0 as? ColorSwatchRow })
                where !row.isHiddenOrHasHiddenAncestor {
                let tiles: [NSView] = row.swatchButtons + [row.customWell]
                XCTAssertTrue(tiles.allSatisfy { row.bounds.contains($0.frame) },
                              "\(row.fieldLabel) tiles stay inside their row")
            }
            try render(controller.root, name: "screenshot-editor-style-\(appearance)")
            // Short windows still scroll the style form. Reaching the last
            // field means scrolling can reveal it below the pinned heading.
            XCTAssertGreaterThan(document.bounds.height, scroll.contentView.bounds.height,
                                 "the style form scrolls in the short window")
            _ = shadowY.scrollToVisible(shadowY.bounds)
            scroll.reflectScrolledClipView(scroll.contentView)
            let visible = scroll.contentView.bounds
            let fieldRect = shadowY.convert(shadowY.bounds, to: scroll.contentView)
            XCTAssertTrue(fieldRect.minY >= visible.minY - 0.5 && fieldRect.maxY <= visible.maxY + 0.5,
                          "the last style field remains reachable in the minimum window")
            worker.failLayerAction = "annotation_style"
            worker.failureMessage = "The annotation style could not be applied. The previous draft, layer selection, pixels and undo history remain recoverable."
            try swatchButton("Fill color: #36c96b", in: controller.root).performClick(nil)
            try render(controller.root, name: "screenshot-editor-style-error-minimum-\(appearance)")
            worker.failLayerAction = nil
            try annotationToggle("Drop shadow", in: controller.root).performClick(nil)
            try annotationToggle("Filled shape", in: controller.root).performClick(nil)
            try render(controller.root, name: "screenshot-editor-style-disabled-\(appearance)")
        }
    }

    func testRealBridgeAnnotationPixelsUndoRedoAndDraftReopen() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open annotation fixture")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            XCTAssertNotNil(try? result.get()); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        func request(_ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "annotation request")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { result in response = result; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        _ = try request(["operation": "resize_canvas", "width": 32, "height": 24])
        let created = try request(["operation": "create_closed_shape", "shape": "rectangle",
                                  "start": ["x": 5, "y": 7], "end": ["x": 15, "y": 17]])
        let shape = try XCTUnwrap(created.snapshot.layers.first)
        let original = try XCTUnwrap(shape.annotation)
        XCTAssertFalse(original.strokeEnabled); XCTAssertFalse(original.dropShadow)
        var edited = original
        edited.fill = "#E04090"; edited.shadowColor = "#20C060"
        edited.shadowOpacity = 100; edited.shadowBlur = 0
        edited.shadowX = 8; edited.shadowY = -3; edited.dropShadow = true
        let styled = try request(["operation": "layer", "id": shape.id,
                                 "edit": ["action": "annotation_style", "patch": edited.patch(from: original)]])
        XCTAssertEqual(styled.snapshot.layers.first?.id, shape.id)
        XCTAssertEqual(styled.snapshot.layers.first?.annotation, edited)
        XCTAssertEqual(rgba(styled.image, x: 10, y: 12), [224, 64, 144, 255])
        XCTAssertEqual(rgba(styled.image, x: 20, y: 10), [32, 192, 96, 255])
        let undone = try request(["operation": "undo"])
        XCTAssertEqual(undone.snapshot.layers.first?.annotation, original)
        XCTAssertEqual(rgba(undone.image, x: 10, y: 12), [255, 59, 92, 255])
        // Outside the original 7×3 image, Undo reveals the #f7f7f5 canvas.
        XCTAssertEqual(rgba(undone.image, x: 20, y: 10), [247, 247, 245, 255])
        _ = try request(["operation": "redo"])
        _ = try request(["operation": "save_draft", "updated_at_ms": 1357])
        worker.close(); EditorWorker.flush()
        let reopened = expectation(description: "reopen styled draft")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            let value = try? result.get()
            XCTAssertEqual(value?.snapshot.layers.first?.annotation, edited)
            XCTAssertTrue(value?.snapshot.hasDraft == true)
            if let image = value?.image {
                XCTAssertEqual(self.rgba(image, x: 20, y: 10), [32, 192, 96, 255])
            }
            reopened.fulfill()
        }
        wait(for: [reopened], timeout: 5)
    }

    func testOpenDrawingThresholdsAndPenSamplingRestoreMouseCoalescing() throws {
        _ = NSApplication.shared
        let coalescing = NSEvent.isMouseCoalescingEnabled
        defer { NSEvent.isMouseCoalescingEnabled = coalescing }
        let overlay = EditorDrawOverlay(frame: NSRect(x: 0, y: 0, width: 200, height: 120))
        overlay.canvasSize = NSSize(width: 400, height: 200); overlay.drawingEnabled = true
        var completed: [(EditorDrawOverlay.Shape, NSPoint, NSPoint, [NSPoint])] = []
        overlay.onComplete = { completed.append(($0, $1, $2, $3)) }
        overlay.shape = .line
        for end in [NSPoint(x: 80, y: 30), NSPoint(x: 20, y: 80), NSPoint(x: 20, y: 30)] {
            overlay.begin(at: NSPoint(x: 20, y: 30)); overlay.end(at: end)
        }
        XCTAssertEqual(completed.count, 3, "axis-aligned and zero-length lines survive")
        XCTAssertEqual(completed[0].1, NSPoint(x: 40, y: 40))
        XCTAssertEqual(completed[0].2, NSPoint(x: 160, y: 40))
        overlay.shape = .arrow
        for (size, below, accepted) in [(NSSize(width: 400, height: 200), 2.99, 3.0),
                                         (NSSize(width: 50, height: 25), 5.99, 6.0)] {
            overlay.canvasSize = size
            let count = completed.count
            overlay.begin(at: NSPoint(x: 20, y: 30)); overlay.end(at: NSPoint(x: 20 + below, y: 30))
            XCTAssertEqual(completed.count, count)
            overlay.begin(at: NSPoint(x: 20, y: 30)); overlay.end(at: NSPoint(x: 20 + accepted, y: 30))
            XCTAssertEqual(completed.count, count + 1, "both screen and shared document minima apply")
        }
        overlay.canvasSize = NSSize(width: 400, height: 200); overlay.shape = .pen
        NSEvent.isMouseCoalescingEnabled = true
        overlay.begin(at: NSPoint(x: 20, y: 30))
        XCTAssertFalse(NSEvent.isMouseCoalescingEnabled)
        overlay.drag(to: NSPoint(x: 21.49, y: 30))
        overlay.drag(to: NSPoint(x: 21.5, y: 30))
        overlay.drag(to: NSPoint(x: -5, y: 50))
        overlay.end(at: NSPoint(x: 99, y: 99))
        XCTAssertEqual(completed.last?.3, [NSPoint(x: 40, y: 40), NSPoint(x: 43, y: 40), NSPoint(x: -10, y: 80)])
        XCTAssertTrue(NSEvent.isMouseCoalescingEnabled)
        overlay.begin(at: NSPoint(x: 30, y: 35)); overlay.end(at: NSPoint(x: 90, y: 90))
        XCTAssertEqual(completed.last?.3, [NSPoint(x: 60, y: 50)], "click-only Pen remains a dot")
        let count = completed.count
        for originallyCoalesced in [false, true] {
            NSEvent.isMouseCoalescingEnabled = originallyCoalesced
            overlay.begin(at: NSPoint(x: 20, y: 30)); overlay.shape = .arrow
            XCTAssertEqual(NSEvent.isMouseCoalescingEnabled, originallyCoalesced)
            overlay.end(at: NSPoint(x: 90, y: 90)); overlay.shape = .pen
            overlay.begin(at: NSPoint(x: 20, y: 30)); _ = overlay.resignFirstResponder()
            XCTAssertEqual(NSEvent.isMouseCoalescingEnabled, originallyCoalesced)
            overlay.end(at: NSPoint(x: 90, y: 90))
        }
        XCTAssertEqual(completed.count, count, "cancellation never commits partial samples")
        let geometry = try XCTUnwrap(NativeEditorDrawGeometry(arrow: false,
            samples: [CGPoint(x: 2, y: 3), CGPoint(x: 10, y: 19), CGPoint(x: 26, y: 7)]))
        XCTAssertEqual(geometry.points.count, 26)
        XCTAssertEqual(geometry.points[12], CGPoint(x: 10, y: 13.5))
        XCTAssertEqual(geometry.strokeWidth, 8)
    }

    func testDrawingDefaultsAreLocalAndApplyToClosedOpenAndPenRequests() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "styled"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "styled"), historyRoot: "/native/History")
        controller.window.setContentSize(NSSize(width: 1000, height: 1000))
        controller.root.layoutSubtreeIfNeeded()
        try showDraw(in: controller.root)

        // Shipping order under the heading: the grouped-shape picker, Stroke,
        // Stroke color, Size, Opacity, Filled shape, Fill color and Drop
        // shadow, each label above its control.
        let toggles = descendants(in: controller.root).compactMap { $0 as? NSButton }
        let stroke = try XCTUnwrap(toggles.first { $0.accessibilityLabel() == "New drawing stroke" })
        let fill = try XCTUnwrap(toggles.first { $0.accessibilityLabel() == "New drawing fill" })
        let shadow = try XCTUnwrap(toggles.first { $0.accessibilityLabel() == "New drawing drop shadow" })
        XCTAssertEqual([stroke.title, fill.title, shadow.title], ["Stroke", "Filled shape", "Drop shadow"])
        stroke.state = .on; _ = stroke.sendAction(stroke.action, to: stroke.target)
        fill.state = .on; _ = fill.sendAction(fill.action, to: fill.target)
        let picker = try XCTUnwrap(controller.shapePicker)
        let order: [NSView] = [picker, stroke,
                               try swatchRow("Stroke color", in: controller.root),
                               try rangeSlider("New drawing stroke width", in: controller.root),
                               try rangeSlider("New drawing opacity", in: controller.root), fill,
                               try swatchRow("Fill color", in: controller.root), shadow]
        XCTAssertTrue(order.allSatisfy { !$0.isHiddenOrHasHiddenAncestor })
        XCTAssertEqual(order.map(\.frame.minY), order.map(\.frame.minY).sorted())
        // Shipping Size (2–40 px) and Opacity RangeSliders replace number fields.
        let size = try rangeSlider("New drawing stroke width", in: controller.root)
        XCTAssertEqual(size.titleLabel.stringValue, "Size")
        XCTAssertEqual(size.slider.minValue, 2); XCTAssertEqual(size.slider.maxValue, 40)
        XCTAssertEqual(try rangeSlider("New drawing opacity", in: controller.root).readout.stringValue, "100%")

        // Shipping ColorField swatch rows replace the hex fields.
        try swatchButton("Stroke color: #111318", in: controller.root).performClick(nil)
        try swatchButton("Fill color: #36c96b", in: controller.root).performClick(nil)
        try slide("New drawing stroke width", to: 13, in: controller.root)
        try slide("New drawing opacity", to: 37, in: controller.root)
        XCTAssertEqual(size.readout.stringValue, "13 px")
        XCTAssertTrue(worker.requests.isEmpty, "changing creation defaults is not a document command")
        shadow.state = .on; _ = shadow.sendAction(shadow.action, to: shadow.target)
        let settings = try XCTUnwrap(descendants(in: controller.root).first {
            $0.accessibilityLabel() == "New drawing shadow settings" })
        XCTAssertFalse(settings.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(settings.frame.minX, EditorDropShadowFields.indent)
        XCTAssertGreaterThan(settings.frame.minY, shadow.frame.minY)
        XCTAssertEqual(try rangeSlider("New drawing shadow blur", in: controller.root).readout.stringValue, "11 px",
                       "untouched settings follow the renderer's default for the stroke width")
        let customShadow = try swatchRow("New drawing shadow color", in: controller.root).customWell
        customShadow.color = try XCTUnwrap(NSColor(hex: "#2468ac"))
        _ = customShadow.sendAction(customShadow.action, to: customShadow.target)
        try slide("New drawing shadow opacity", to: 61, in: controller.root)
        try slide("New drawing shadow blur", to: 9, in: controller.root)
        try commit("-23", into: "New drawing shadow x offset", in: controller.root)
        try commit("17", into: "New drawing shadow y offset", in: controller.root)
        let expectedShadow: NSDictionary = ["color": "#2468AC", "opacity": 61.0, "blur": 9.0,
                                            "offsetX": -23.0, "offsetY": 17.0]
        XCTAssertTrue(worker.requests.isEmpty, "shadow controls do not send a document command")

        let overlay = controller.drawOverlay
        let imageRect = overlay.presentedImageRect
        let start = NSPoint(x: imageRect.minX + imageRect.width * 0.2,
                            y: imageRect.minY + imageRect.height * 0.2)
        let end = NSPoint(x: imageRect.minX + imageRect.width * 0.7,
                          y: imageRect.minY + imageRect.height * 0.6)
        overlay.begin(at: start); overlay.drag(to: end)
        try render(controller.root, name: "screenshot-editor-new-drawing-closed-light")
        overlay.end(at: end)
        var request = try XCTUnwrap(worker.requests.last)
        var style = try XCTUnwrap(request["style"] as? [String: Any])
        XCTAssertEqual(request["operation"] as? String, "create_closed_shape")
        XCTAssertEqual(style["color"] as? String, "#111318")
        XCTAssertEqual(style["fill"] as? String, "#36C96B")
        XCTAssertEqual(style["strokeWidth"] as? Double, 13)
        XCTAssertEqual(style["strokeEnabled"] as? Bool, true)
        XCTAssertEqual(style["dropShadow"] as? Bool, true)
        XCTAssertEqual(style["dropShadowStyle"] as? NSDictionary, expectedShadow)
        XCTAssertEqual(request["opacity"] as? Double, 37)

        let tool = DrawToolChoice(controller)
        tool.selectItem(at: 2); _ = tool.sendAction(tool.action, to: tool.target)
        XCTAssertTrue(stroke.isHidden, "Line always strokes regardless of the closed-shape toggle")
        XCTAssertEqual(try swatchRow("Color", in: controller.root).selectedHex, "#111318",
                       "open tools name the stroke color Color, like shipping")
        XCTAssertTrue(try swatchRow("Fill color", in: controller.root).isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(fill.isHidden)
        overlay.begin(at: start); overlay.drag(to: end)
        try render(controller.root, name: "screenshot-editor-new-drawing-line-light")
        overlay.end(at: end)
        request = try XCTUnwrap(worker.requests.last)
        style = try XCTUnwrap(request["style"] as? [String: Any])
        XCTAssertEqual(request["operation"] as? String, "create_open_shape")
        XCTAssertTrue(style["fill"] is NSNull,
                      "hidden fill input cannot block a line or enter its request")
        XCTAssertEqual(style["dropShadowStyle"] as? NSDictionary, expectedShadow)

        try slide("New drawing opacity", to: 0, in: controller.root)
        tool.selectItem(at: 4); _ = tool.sendAction(tool.action, to: tool.target)
        overlay.begin(at: NSPoint(x: 40, y: 40)); overlay.drag(to: NSPoint(x: 80, y: 70)); overlay.end(at: NSPoint(x: 90, y: 80))
        request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "create_freehand_path")
        XCTAssertEqual(request["opacity"] as? Double, 0)
        XCTAssertEqual((request["style"] as? [String: Any])?["strokeWidth"] as? Double, 13,
                       "worker responses and tool switches do not reset host-local defaults")
        XCTAssertEqual((request["style"] as? [String: Any])?["dropShadowStyle"] as? NSDictionary, expectedShadow)
        let count = worker.requests.count
        tool.selectItem(at: 0); _ = tool.sendAction(tool.action, to: tool.target)
        fill.state = .off; _ = fill.sendAction(fill.action, to: fill.target)
        fill.state = .on; _ = fill.sendAction(fill.action, to: fill.target)
        XCTAssertEqual(try swatchRow("Fill color", in: controller.root).selectedHex, "#111318",
                       "reenabling fill adopts current stroke color, matching shipping")
        XCTAssertEqual(worker.requests.count, count)
        shadow.state = .off; _ = shadow.sendAction(shadow.action, to: shadow.target)
        XCTAssertTrue(settings.isHidden)
        overlay.begin(at: start); overlay.end(at: end)
        XCTAssertEqual(worker.requests.count, count + 1)
        XCTAssertEqual((worker.requests.last?["style"] as? [String: Any])?["dropShadow"] as? Bool, false)
        shadow.state = .on; _ = shadow.sendAction(shadow.action, to: shadow.target)
        XCTAssertEqual(try rangeSlider("New drawing shadow blur", in: controller.root).readout.stringValue, "9 px",
                       "reenabling preserves local edits")
        try slide("New drawing stroke width", to: 29, in: controller.root)
        XCTAssertEqual(try rangeSlider("New drawing shadow blur", in: controller.root).readout.stringValue, "9 px",
                       "custom shadow stops following stroke width")
        overlay.begin(at: start); overlay.end(at: end)
        XCTAssertEqual(worker.requests.count, count + 2)
        XCTAssertEqual((worker.requests.last?["style"] as? [String: Any])?["dropShadowStyle"] as? NSDictionary, expectedShadow)
        // AppKit constrains windows to the runner's screen even after requesting
        // 1000 points. Reveal the entire expanded group within that real viewport.
        let shadowInputs: [NSView] = [
            try swatchRow("New drawing shadow color", in: controller.root),
            try rangeSlider("New drawing shadow opacity", in: controller.root),
            try rangeSlider("New drawing shadow blur", in: controller.root),
            try field("New drawing shadow x offset", in: controller.root),
            try field("New drawing shadow y offset", in: controller.root),
        ]
        // The 320 pt column stacks the group taller than the runner's viewport,
        // so each expanded input is revealed in turn.
        for input in shadowInputs {
            input.scrollToVisible(input.bounds)
            XCTAssertTrue(input.visibleRect.contains(input.bounds), "expanded \(input) is fully visible")
        }
        try render(controller.root, name: "screenshot-editor-new-drawing-shadow-retained-light")
        controller.window.setContentSize(NSSize(width: 860, height: 600))
        controller.root.layoutSubtreeIfNeeded()
        // The fixed title leaves less room than the entire multi-row color
        // group. Each swatch and custom well must still be fully reachable.
        let compactInputs = shadowInputs.flatMap { input -> [NSView] in
            if let row = input as? ColorSwatchRow { return row.swatchButtons + [row.customWell] }
            return [input]
        }
        for input in compactInputs {
            input.scrollToVisible(input.bounds)
            XCTAssertTrue(input.visibleRect.contains(input.bounds), "compact \(input) remains reachable by scrolling")
        }
        try render(controller.root, name: "screenshot-editor-new-drawing-shadow-compact-light")
    }

    func testArrowDefaultsToFourteenPixelsIndependentlyOfShapes() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "arrow-defaults"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "arrow-defaults"), historyRoot: "/native/History")
        controller.window.setContentSize(NSSize(width: 1000, height: 1000))
        controller.root.layoutSubtreeIfNeeded()
        try showDraw(in: controller.root)

        let size = try rangeSlider("New drawing stroke width", in: controller.root)
        XCTAssertEqual(size.value, 8, "closed shapes keep the 8 px default stroke width")

        controller.selectDrawTool(.arrow)
        XCTAssertEqual(size.value, 14, "Arrow starts at a 14 px default stroke width")
        XCTAssertEqual(size.readout.stringValue, "14 px")
        XCTAssertEqual(controller.drawOverlay.annotationStrokeWidth, 14)

        let overlay = controller.drawOverlay
        let imageRect = overlay.presentedImageRect
        let start = NSPoint(x: imageRect.minX + imageRect.width * 0.2,
                            y: imageRect.minY + imageRect.height * 0.2)
        let end = NSPoint(x: imageRect.minX + imageRect.width * 0.7,
                          y: imageRect.minY + imageRect.height * 0.6)
        overlay.begin(at: start); overlay.drag(to: end); overlay.end(at: end)
        let arrowRequest = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(arrowRequest["operation"] as? String, "create_open_shape")
        XCTAssertEqual(arrowRequest["shape"] as? String, "arrow")
        XCTAssertEqual((arrowRequest["style"] as? [String: Any])?["strokeWidth"] as? Double, 14)

        try slide("New drawing stroke width", to: 20, in: controller.root)
        controller.selectDrawTool(.rectangle)
        XCTAssertEqual(size.value, 8, "changing Arrow stroke width leaves shapes at 8 px")
        controller.selectDrawTool(.arrow)
        XCTAssertEqual(size.value, 20, "Arrow remembers its own stroke width across tool switches")
    }

    func testDrawingShadowDefaultsComeFromRustWithoutFreezingToInitialWidth() throws {
        let narrow = try NativeDrawingStyle.defaultShadow(strokeWidth: 2)
        XCTAssertEqual(narrow.blur, 6); XCTAssertEqual(narrow.offsetY, 2)
        let wide = try NativeDrawingStyle.defaultShadow(strokeWidth: 40)
        XCTAssertEqual(wide.blur, 34); XCTAssertEqual(wide.offsetY, 13)
        XCTAssertEqual(wide.color, "#000000"); XCTAssertEqual(wide.opacity, 45)
        XCTAssertThrowsError(try NativeDrawingStyle.defaultShadow(strokeWidth: 40.01))
        XCTAssertThrowsError(try NativeDrawingStyle.defaultShadow(strokeWidth: .nan))
    }

    func testDrawingPreviewCompositesOpacityOnceAndKeepsBrushGuidesVisible() throws {
        _ = NSApplication.shared
        let overlay = EditorDrawOverlay(frame: NSRect(x: 0, y: 0, width: 200, height: 120))
        overlay.canvasSize = NSSize(width: 200, height: 120)
        overlay.drawingEnabled = true
        overlay.annotationStrokeWidth = 13
        overlay.annotationStrokeEnabled = true
        overlay.annotationFillEnabled = true
        overlay.annotationOpacity = 0.37
        overlay.strokeColor = .black; overlay.fillColor = .white
        overlay.begin(at: NSPoint(x: 30, y: 30)); overlay.drag(to: NSPoint(x: 150, y: 90))
        let bitmap = try XCTUnwrap(overlay.bitmapImageRepForCachingDisplay(in: overlay.bounds))
        overlay.cacheDisplay(in: overlay.bounds, to: bitmap)
        let alpha = renderedAlphaRange(try XCTUnwrap(bitmap.cgImage)).upperBound
        XCTAssertTrue((92...96).contains(alpha), "fill/stroke overlap must use one 37% composite, not two")
        overlay.cancelGesture(); overlay.shape = .erase; overlay.annotationOpacity = 0
        overlay.begin(at: NSPoint(x: 30, y: 30)); overlay.drag(to: NSPoint(x: 150, y: 90))
        let brush = try XCTUnwrap(overlay.bitmapImageRepForCachingDisplay(in: overlay.bounds))
        overlay.cacheDisplay(in: overlay.bounds, to: brush)
        XCTAssertGreaterThan(renderedAlphaRange(try XCTUnwrap(brush.cgImage)).upperBound, 200,
                             "annotation opacity must not hide erase/restore feedback")
        overlay.cancelGesture()
        let arrow = try XCTUnwrap(NativeEditorDrawGeometry(kind: 0,
            samples: [CGPoint(x: 5, y: 9), CGPoint(x: 205, y: 9)], strokeWidth: 13))
        XCTAssertEqual(arrow.strokeWidth, 13)
    }

    func testCanvasSelectionMapsFittedCoordinatesAndDistinguishesClickFromMove() {
        _ = NSApplication.shared
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 200, height: 120))
        overlay.canvasSize = NSSize(width: 400, height: 200)
        overlay.selectionEnabled = true
        var hits: [(CGPoint, Double)] = []
        var selections: [String?] = []
        var moves: [(String, CGFloat, CGFloat)] = []
        overlay.hitTestLayer = { point, tolerance in hits.append((point, tolerance)); return "front" }
        overlay.onSelect = { selections.append($0) }
        overlay.onMove = { id, dx, dy, _ in moves.append((id, dx, dy)) }
        let front = ["kind": "shape", "id": "front", "shape": "rectangle", "x": 20.0, "y": 20.0,
                     "endX": 200.0, "endY": 150.0, "controls": [], "locked": false, "visible": true,
                     "opacity": 100.0, "blendMode": "source-over",
                     "style": ["color": "#ff3b5c", "fill": "#ff3b5c", "strokeWidth": 8.0]] as [String: Any]
        overlay.documentJSON = String(decoding: try! JSONSerialization.data(withJSONObject:
            ["width": 400.0, "height": 200.0, "elements": [front]]), as: UTF8.self)

        // The non-square canvas is fitted to 200 × 100 with ten-point letterboxing.
        overlay.begin(at: CGPoint(x: 20, y: 30)); overlay.end(at: CGPoint(x: 22.9, y: 30))
        XCTAssertEqual(hits.count, 1); XCTAssertEqual(hits[0].0, CGPoint(x: 40, y: 40))
        XCTAssertEqual(hits[0].1, 16); XCTAssertEqual(selections.count, 1); XCTAssertTrue(moves.isEmpty)
        overlay.begin(at: CGPoint(x: 80, y: 60)); overlay.drag(to: CGPoint(x: 76, y: 67))
        overlay.end(at: CGPoint(x: 76, y: 67))
        XCTAssertEqual(hits.count, 2, "hit testing occurs only on press")
        XCTAssertEqual(moves.first?.0, "front"); XCTAssertEqual(moves.first?.1, -8)
        XCTAssertEqual(moves.first?.2, 14)
        // A layer hanging past the canvas edge can be grabbed in the letterbox.
        overlay.begin(at: CGPoint(x: 20, y: 5)); overlay.end(at: CGPoint(x: 80, y: 80))
        XCTAssertEqual(hits.count, 3, "starts outside the fitted image still hit test")
        XCTAssertEqual(hits[2].0, CGPoint(x: 40, y: -10))
        XCTAssertEqual(moves.count, 2); XCTAssertEqual(moves[1].1, 120); XCTAssertEqual(moves[1].2, 150)
    }

    func testCanvasSelectionEmptyErrorAndCancellationNeverCommit() {
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 100, height: 100))
        overlay.canvasSize = NSSize(width: 100, height: 100); overlay.selectionEnabled = true
        var selections: [String?] = []; var moves = 0; var errors = 0
        overlay.onSelect = { selections.append($0) }; overlay.onMove = { _, _, _, _ in moves += 1 }
        overlay.onError = { _ in errors += 1 }; overlay.hitTestLayer = { _, _ in nil }
        overlay.begin(at: CGPoint(x: 20, y: 20)); overlay.end(at: CGPoint(x: 20, y: 20))
        XCTAssertEqual(selections.count, 1); XCTAssertNil(selections[0])
        overlay.hitTestLayer = { _, _ in throw AppBridgeError.backend("unsupported geometry") }
        overlay.begin(at: CGPoint(x: 30, y: 30)); overlay.end(at: CGPoint(x: 50, y: 50))
        XCTAssertEqual(errors, 1); XCTAssertEqual(moves, 0); XCTAssertEqual(selections.count, 1)
        overlay.hitTestLayer = { _, _ in "layer" }
        let layer = ["kind": "shape", "id": "layer", "shape": "rectangle", "x": 10.0, "y": 10.0,
                     "endX": 80.0, "endY": 80.0, "controls": [], "locked": false, "visible": true,
                     "opacity": 100.0, "blendMode": "source-over",
                     "style": ["color": "#ff3b5c", "fill": "#ff3b5c", "strokeWidth": 8.0]] as [String: Any]
        overlay.documentJSON = String(decoding: try! JSONSerialization.data(withJSONObject:
            ["width": 100.0, "height": 100.0, "elements": [layer]]), as: UTF8.self)
        overlay.begin(at: CGPoint(x: 30, y: 30)); overlay.cancelGesture(); overlay.end(at: CGPoint(x: 60, y: 60))
        XCTAssertEqual(moves, 0)
        overlay.begin(at: CGPoint(x: 30, y: 30)); overlay.setFrameSize(NSSize(width: 120, height: 100))
        overlay.end(at: CGPoint(x: 60, y: 60))
        overlay.begin(at: CGPoint(x: 30, y: 30)); overlay.selectionEnabled = false
        overlay.end(at: CGPoint(x: 60, y: 60))
        XCTAssertEqual(moves, 0); XCTAssertEqual(selections.count, 1)
    }

    func testCanvasMovePreviewSnapsNearEdgesWithStrictThresholdAndMultipleGuides() throws {
        let moving: [String: Any] = [
            "kind": "image", "id": "moving", "source": "imported", "src": "draft-asset:image",
            "name": "image.png", "x": 41.25, "y": 37.5, "width": 83.5, "height": 46.25,
            "naturalWidth": 183.0, "naturalHeight": 86.5, "locked": false, "visible": true,
            "opacity": 73.0, "blendMode": "multiply",
        ]
        var sibling = moving
        sibling["id"] = "same-size"; sibling["x"] = 190.0; sibling["y"] = 130.0
        let data = try JSONSerialization.data(withJSONObject:
            ["width": 300.0, "height": 220.0, "elements": [moving, sibling]])
        let json = String(decoding: data, as: UTF8.self)
        let drag = try NativeEditorMoveDrag.begin(documentJSON: json, layerID: "moving", displayScale: 1)

        let exact = try XCTUnwrap(drag.preview(delta: CGPoint(x: -31.25, y: -27.5)))
        XCTAssertEqual(exact.outline[0], CGPoint(x: 10, y: 10),
                       "the exact ten-view-point threshold is strict")
        XCTAssertTrue(exact.guides.isEmpty)
        let nearEdge = try XCTUnwrap(drag.preview(delta: CGPoint(x: -31.251, y: -27.501)))
        XCTAssertEqual(nearEdge.outline[0], .zero)
        XCTAssertEqual(nearEdge.guides, [
            NativeEditorAlignmentGuide(orientation: .vertical, position: 0),
            NativeEditorAlignmentGuide(orientation: .horizontal, position: 0),
        ])
        let multiple = try XCTUnwrap(drag.preview(delta: CGPoint(x: 148.4, y: 92.4)))
        XCTAssertEqual(multiple.outline[0].x, 190, accuracy: 1e-7)
        XCTAssertEqual(multiple.outline[0].y, 130, accuracy: 1e-7)
        XCTAssertEqual(multiple.guides.count, 4)
        for (guide, expected) in zip(multiple.guides, [190.0, 273.5, 130, 176.25]) {
            XCTAssertEqual(guide.position, expected, accuracy: 1e-7)
        }

        // A layer already inside the magnetic range must not jump on a click,
        // or when a drag returns below the three-view-point movement threshold.
        var near = moving; near["x"] = 5.0
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 300, height: 220))
        overlay.canvasSize = NSSize(width: 300, height: 220); overlay.selectionEnabled = true
        overlay.documentJSON = String(decoding: try JSONSerialization.data(withJSONObject:
            ["width": 300.0, "height": 220.0, "elements": [near]]), as: UTF8.self)
        overlay.hitTestLayer = { _, _ in "moving" }
        overlay.begin(at: CGPoint(x: 40, y: 50))
        XCTAssertNil(overlay.movePreview)
        overlay.drag(to: CGPoint(x: 42.9, y: 50))
        XCTAssertNil(overlay.movePreview)
        overlay.drag(to: CGPoint(x: 44, y: 50))
        XCTAssertEqual(overlay.movePreview?.outline[0].x, 0)
        overlay.drag(to: CGPoint(x: 41, y: 50))
        XCTAssertNil(overlay.movePreview)
    }

    func testShapeToolOverlayPassesEmptyCanvasThroughAndRetainsOwnedTransforms() throws {
        _ = NSApplication.shared
        // hitTest takes superview coordinates. Match the real viewport's
        // flipped Surface parent instead of an unattached top-level view.
        let container = Surface(frame: NSRect(x: 0, y: 0, width: 300, height: 220))
        let parent = EditorViewportGestureView(frame: NSRect(x: 0, y: 0, width: 300, height: 220))
        container.addSubview(parent)
        let drawing = EditorDrawOverlay(frame: parent.bounds)
        drawing.canvasSize = parent.bounds.size; drawing.drawingEnabled = true
        let overlay = EditorSelectionOverlay(frame: parent.bounds)
        parent.addSubview(drawing); parent.addSubview(overlay)
        overlay.canvasSize = parent.bounds.size; overlay.selectionEnabled = true; overlay.selectedOnly = true
        let element: [String: Any] = [
            "kind": "shape", "id": "selected", "shape": "rectangle", "x": 100.0, "y": 70.0,
            "endX": 180.0, "endY": 130.0, "controls": [], "locked": false, "visible": true,
            "opacity": 100.0, "blendMode": "source-over",
            "style": ["color": "#ff3b5c", "fill": "#ff3b5c", "strokeWidth": 8.0],
        ]
        let json = String(decoding: try JSONSerialization.data(withJSONObject: [
            "width": 300.0, "height": 220.0, "elements": [element],
        ]), as: UTF8.self)
        overlay.documentJSON = json; overlay.selectedLayerID = "selected"
        let outline = [CGPoint(x: 95, y: 65), CGPoint(x: 185, y: 65),
                       CGPoint(x: 185, y: 135), CGPoint(x: 95, y: 135)]
        overlay.selectedOutline = outline; overlay.rotationEnabled = true; overlay.resizeEnabled = true
        overlay.hitTestLayer = { point, tolerance in
            try NativeEditorCanvas.shapeBodyHit(documentJSON: json, layerID: "selected",
                shape: "rectangle", point: point, radius: tolerance * 10 / 8) ? "selected" : nil
        }
        overlay.outlineForLayer = { _ in outline }
        let empty = CGPoint(x: 20, y: 200), body = CGPoint(x: 140, y: 100)
        XCTAssertTrue(parent.hitTest(empty) === drawing)
        XCTAssertTrue(parent.hitTest(body) === overlay)
        overlay.begin(at: empty); overlay.end(at: empty)
        XCTAssertNil(overlay.startPoint, "empty canvas never becomes a deselection/move gesture")

        var moves: [(String, CGFloat, CGFloat)] = []
        overlay.onMove = { id, dx, dy, _ in moves.append((id, dx, dy)) }
        overlay.begin(at: body)
        XCTAssertTrue(parent.hitTest(empty) === overlay, "the original owner survives leaving the shape")
        overlay.drag(to: CGPoint(x: 155, y: 94))
        XCTAssertTrue(moves.isEmpty)
        overlay.end(at: CGPoint(x: 157, y: 91))
        XCTAssertEqual(moves.count, 1); XCTAssertEqual(moves[0].0, "selected")
        XCTAssertEqual(moves[0].1, 17); XCTAssertEqual(moves[0].2, -9)
        XCTAssertTrue(parent.hitTest(empty) === drawing)

        var resize: (String, String, CGPoint)?
        overlay.onResize = { id, handle, point, _, _ in resize = (id, handle, point) }
        XCTAssertTrue(parent.hitTest(outline[0]) === overlay)
        overlay.begin(at: outline[0]); overlay.end(at: CGPoint(x: 84, y: 55))
        XCTAssertEqual(resize?.0, "selected"); XCTAssertEqual(resize?.1, "nw")
        XCTAssertEqual(resize?.2, CGPoint(x: 84, y: 55))
        let grip = try XCTUnwrap(NativeEditorRotationHandle(outline: outline, radians: 0,
            displayScale: 1, canvas: overlay.canvasSize))
        XCTAssertTrue(parent.hitTest(grip.handle) === overlay)
        var rotations = 0; overlay.onRotate = { _, _ in rotations += 1 }
        overlay.begin(at: grip.handle); overlay.end(at: grip.handle)
        XCTAssertEqual(rotations, 0, "a grip click does not create a layer or undo entry")
        overlay.begin(at: grip.handle); overlay.drag(to: CGPoint(x: grip.handle.x + 12, y: grip.handle.y + 5))
        overlay.cancelGesture(); overlay.end(at: body)
        XCTAssertEqual(rotations, 0, "Escape/cancel cannot fall through into drawing")
        overlay.begin(at: grip.handle); overlay.end(at: CGPoint(x: grip.handle.x + 12, y: grip.handle.y + 5))
        XCTAssertEqual(rotations, 1)
        overlay.selectedOnly = false
        XCTAssertTrue(parent.hitTest(empty) === overlay, "Select still owns empty-space deselection")
    }

    func testCanvasRotationGripHasPriorityUsesReleaseAndNoOpDoesNotCommit() throws {
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 300, height: 200))
        overlay.canvasSize = NSSize(width: 300, height: 200); overlay.selectionEnabled = true
        let outline = [CGPoint(x: 100, y: 70), CGPoint(x: 160, y: 70),
                       CGPoint(x: 160, y: 120), CGPoint(x: 100, y: 120)]
        overlay.selectedOutline = outline; overlay.selectedLayerID = "selected"
        overlay.rotationEnabled = true
        let grip = try XCTUnwrap(NativeEditorRotationHandle(outline: outline, radians: 0,
            displayScale: 1, canvas: overlay.canvasSize))
        var bodyHits = 0; var rotations: [(String, Double)] = []
        overlay.hitTestLayer = { _, _ in bodyHits += 1; return "overlapping-front" }
        overlay.onRotate = { rotations.append(($0, $1)) }

        overlay.begin(at: grip.handle); overlay.end(at: grip.handle)
        XCTAssertEqual(bodyHits, 0, "the shared grip wins over an overlapping layer body")
        XCTAssertTrue(rotations.isEmpty, "a plain grip click does not create history")
        overlay.begin(at: grip.handle)
        overlay.drag(to: CGPoint(x: grip.handle.x + 24, y: grip.handle.y + 31), snap: true)
        overlay.end(at: CGPoint(x: grip.handle.x + 31, y: grip.handle.y + 24), snap: false)
        XCTAssertEqual(rotations.count, 1)
        XCTAssertEqual(rotations[0].0, "selected")
        XCTAssertEqual(rotations[0].1, atan2(31.0, 29.0), accuracy: 1e-12)
        overlay.begin(at: grip.handle)
        let angle = 40.0 * Double.pi / 180
        let current = CGPoint(x: 130 + 53 * sin(angle), y: 95 - 53 * cos(angle))
        overlay.drag(to: current)
        func flags(_ modifiers: NSEvent.ModifierFlags) throws -> NSEvent {
            try XCTUnwrap(NSEvent.keyEvent(with: .flagsChanged, location: .zero,
                modifierFlags: modifiers, timestamp: 0, windowNumber: 0, context: nil,
                characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: 56))
        }
        overlay.flagsChanged(with: try flags(.shift))
        XCTAssertEqual(try XCTUnwrap(overlay.rotationPreview?.radians), Double.pi / 4, accuracy: 1e-12)
        overlay.flagsChanged(with: try flags([]))
        XCTAssertEqual(try XCTUnwrap(overlay.rotationPreview?.radians), angle, accuracy: 1e-12)
        overlay.end(at: current)
        XCTAssertEqual(rotations[1].1, angle, accuracy: 1e-12)

        overlay.rotationSnapDegrees = 37
        overlay.begin(at: grip.handle); overlay.drag(to: current)
        overlay.flagsChanged(with: try flags(.shift))
        XCTAssertEqual(try XCTUnwrap(overlay.rotationPreview?.radians), 37 * Double.pi / 180, accuracy: 1e-12)
        overlay.end(at: current, snap: true)
        XCTAssertEqual(rotations[2].1, 37 * Double.pi / 180, accuracy: 1e-12)
        overlay.begin(at: grip.handle); overlay.drag(to: current, snap: true)
        overlay.rotationSnapDegrees = 45
        overlay.end(at: current, snap: true)
        XCTAssertEqual(rotations.count, 3, "changing the increment cancels an active gesture")
    }

    func testRotationSnapControlsDoNotEditDocumentOrInvalidateOutput() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [
                layer(id: "image", name: "Image", x: 10, y: 20, visible: true, locked: false, opacity: 100),
            ]))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: worker, numberLocale: Locale(identifier: "fr_FR"))
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showComparison(controller, worker)
            let snapshot = controller.state.snapshot
            let sections = try segmented("Editor section", in: controller.root)
            sections.selectedSegment = 1; _ = sections.sendAction(sections.action, to: sections.target)
            let field = try field("Shift rotation snap", in: controller.root)
            XCTAssertEqual(field.stringValue, "15")
            for (input, expected) in [("0", 1.0), ("181", 180.0), ("37,5", 38.0), ("invalid", 38.0)] {
                field.stringValue = input
                _ = field.sendAction(field.action, to: field.target)
                XCTAssertEqual(controller.selectionOverlay.rotationSnapDegrees, expected)
            }
            field.stringValue = "37"
            controller.controlTextDidEndEditing(Notification(name: NSControl.textDidEndEditingNotification, object: field))
            XCTAssertEqual(controller.selectionOverlay.rotationSnapDegrees, 37)
            XCTAssertTrue(worker.requests.isEmpty)
            XCTAssertEqual(controller.state.snapshot, snapshot)
            RunLoop.current.run(until: Date().addingTimeInterval(0.4))
            XCTAssertNotNil(controller.compareView.afterImage)
            XCTAssertEqual(worker.compares.count, 1, "rotation snap is not an edit")
            field.scrollToVisible(field.bounds)
            try render(controller.root, name: "screenshot-editor-rotation-snap-\(appearance)")
        }
    }

    func testCanvasRotationCancellationNeverCommits() throws {
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 200, height: 200))
        overlay.canvasSize = NSSize(width: 200, height: 200); overlay.selectionEnabled = true
        let outline = [CGPoint(x: 70, y: 70), CGPoint(x: 130, y: 70),
                       CGPoint(x: 130, y: 120), CGPoint(x: 70, y: 120)]
        overlay.selectedOutline = outline; overlay.selectedLayerID = "layer"; overlay.rotationEnabled = true
        let grip = try XCTUnwrap(NativeEditorRotationHandle(outline: outline, radians: 0,
            displayScale: 1, canvas: overlay.canvasSize))
        var commits = 0; overlay.onRotate = { _, _ in commits += 1 }
        for cancel in [{ overlay.cancelGesture() },
                       { overlay.selectionEnabled = false },
                       { overlay.setFrameSize(NSSize(width: 201, height: 200)) }] {
            overlay.selectionEnabled = true; overlay.begin(at: grip.handle)
            overlay.drag(to: CGPoint(x: grip.handle.x + 20, y: grip.handle.y + 20)); cancel()
            overlay.end(at: CGPoint(x: grip.handle.x + 30, y: grip.handle.y + 20))
        }
        XCTAssertEqual(commits, 0)
    }

    func testCanvasResizeEightHandlesPrecedeBodyAndUseCornerShiftSemantics() throws {
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 300, height: 220))
        overlay.canvasSize = NSSize(width: 300, height: 220); overlay.selectionEnabled = true
        let element: [String: Any] = [
            "kind": "shape", "id": "selected", "shape": "rectangle", "x": 100.0, "y": 70.0,
            "endX": 180.0, "endY": 130.0, "controls": [], "locked": false, "visible": true,
            "opacity": 100.0, "blendMode": "source-over",
            "style": ["color": "#ff3b5c", "fill": "#ff3b5c", "strokeWidth": 8.0],
        ]
        let document: [String: Any] = ["width": 300.0, "height": 220.0, "elements": [element]]
        overlay.documentJSON = String(decoding: try JSONSerialization.data(withJSONObject: document), as: UTF8.self)
        overlay.selectedLayerID = "selected"
        overlay.selectedOutline = [CGPoint(x: 95, y: 65), CGPoint(x: 185, y: 65),
                                   CGPoint(x: 185, y: 135), CGPoint(x: 95, y: 135)]
        overlay.resizeEnabled = true
        XCTAssertEqual(overlay.resizeHandlePoints.count, 8)
        var bodyHits = 0
        var commits: [(String, Bool)] = []
        overlay.hitTestLayer = { _, _ in bodyHits += 1; return "overlap" }
        overlay.onResize = { _, handle, _, _, lock in commits.append((handle, lock)) }
        for (index, grip) in overlay.resizeHandlePoints.enumerated() {
            overlay.begin(at: grip, snap: false)
            overlay.end(at: CGPoint(x: grip.x + 12, y: grip.y + 9), snap: false)
            XCTAssertEqual(commits[index].0, EditorSelectionOverlay.resizeHandleNames[index])
            XCTAssertEqual(commits[index].1, index.isMultiple(of: 2),
                           "Corner resize handles lock aspect ratio by default")
        }
        commits.removeAll()
        for (index, grip) in overlay.resizeHandlePoints.enumerated() {
            overlay.begin(at: grip, snap: true)
            overlay.end(at: CGPoint(x: grip.x + 12, y: grip.y + 9), snap: true)
            XCTAssertEqual(commits[index].0, EditorSelectionOverlay.resizeHandleNames[index])
            XCTAssertFalse(commits[index].1,
                           "Holding Shift unlocks freehand resize on corner handles")
        }
        XCTAssertEqual(bodyHits, 0, "resize grips win over an overlapping layer body")
    }

    func testCanvasResizeKeepsOriginalDragAcrossShiftAndCancellationOrClickNeverCommits() throws {
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 300, height: 220))
        overlay.canvasSize = NSSize(width: 300, height: 220); overlay.selectionEnabled = true
        let element: [String: Any] = [
            "kind": "shape", "id": "selected", "shape": "rectangle", "x": 100.0, "y": 70.0,
            "endX": 180.0, "endY": 130.0, "controls": [], "locked": false, "visible": true,
            "opacity": 100.0, "blendMode": "source-over",
            "style": ["color": "#ff3b5c", "fill": "#ff3b5c", "strokeWidth": 8.0],
        ]
        let document: [String: Any] = ["width": 300.0, "height": 220.0, "elements": [element]]
        overlay.documentJSON = String(decoding: try JSONSerialization.data(withJSONObject: document), as: UTF8.self)
        overlay.selectedLayerID = "selected"
        overlay.selectedOutline = [CGPoint(x: 95, y: 65), CGPoint(x: 185, y: 65),
                                   CGPoint(x: 185, y: 135), CGPoint(x: 95, y: 135)]
        overlay.resizeEnabled = true
        let grip = try XCTUnwrap(overlay.resizeHandlePoints.first)
        let current = CGPoint(x: grip.x - 23, y: grip.y - 11)
        var commits = 0; overlay.onResize = { _, _, _, _, _ in commits += 1 }
        overlay.begin(at: grip); overlay.drag(to: current, snap: false)
        let locked = try XCTUnwrap(overlay.resizePreview).outline
        func flags(_ modifiers: NSEvent.ModifierFlags) throws -> NSEvent {
            try XCTUnwrap(NSEvent.keyEvent(with: .flagsChanged, location: .zero,
                modifierFlags: modifiers, timestamp: 0, windowNumber: 0, context: nil,
                characters: "", charactersIgnoringModifiers: "", isARepeat: false, keyCode: 56))
        }
        overlay.flagsChanged(with: try flags(.shift))
        XCTAssertNotEqual(overlay.resizePreview?.outline, locked)
        overlay.flagsChanged(with: try flags([]))
        XCTAssertEqual(overlay.resizePreview?.outline, locked,
                       "modifier changes reuse the immutable original drag")
        overlay.cancelGesture(); overlay.end(at: current)
        overlay.begin(at: grip); overlay.end(at: grip)
        XCTAssertEqual(commits, 0)
        overlay.begin(at: grip); overlay.drag(to: current); _ = overlay.resignFirstResponder(); overlay.end(at: current)
        XCTAssertEqual(commits, 0)
    }

    func testSnapshotParsesRotatedSelectionOutlineAndCachesSortedDocument() throws {
        let element = shapeLayer(id: "rotated", x: 10, y: 20)
        var rotatedElement = element
        rotatedElement["rotation"] = Double.pi / 3
        let value: [String: Any] = [
            "artifact_id": "shot", "document": ["height": 100, "elements": [rotatedElement], "width": 200],
            "initial_text_size": 39,
            "initial_annotation_style": ["color": "#123456", "fill": "#abcdef",
                                           "strokeWidth": 13.0, "strokeEnabled": true,
                                           "dropShadow": false],
            "initial_arrow_stroke_width": 14.0,
            "selection_outlines": ["rotated": [
                ["x": 12, "y": 4], ["x": 26, "y": 18], ["x": 12, "y": 32], ["x": -2, "y": 18],
            ]],
            "can_undo": false, "can_redo": false, "unsaved_changes": false, "has_draft": false,
        ]
        let parsed = try XCTUnwrap(NativeEditorSnapshot(value))
        XCTAssertEqual(parsed.initialTextSize, 39, "capture size must not be inferred from draft dimensions")
        XCTAssertEqual(parsed.initialAnnotationStyle,
                       NativeDrawingStyle(["color": "#123456", "fill": "#abcdef",
                                           "strokeWidth": 13.0, "strokeEnabled": true,
                                           "dropShadow": false]))
        XCTAssertEqual(parsed.initialArrowStrokeWidth, 14.0)
        XCTAssertEqual(parsed.layers[0].selectionOutline,
                       [CGPoint(x: 12, y: 4), CGPoint(x: 26, y: 18),
                        CGPoint(x: 12, y: 32), CGPoint(x: -2, y: 18)])
        XCTAssertEqual(parsed.layers[0].rotation, Double.pi / 3)
        XCTAssertTrue(parsed.documentJSON.hasPrefix("{\"elements\""), "document JSON uses sorted keys")
        XCTAssertNil(snapshot(id: "old", layers: [element]).layers[0].selectionOutline)
    }

    func testSnapshotPasteCapabilityDefaultsAndRejectsMalformedValue() throws {
        XCTAssertFalse(snapshot(id: "legacy").canPasteLayer)
        var value: [String: Any] = [
            "artifact_id": "shot", "document": ["width": 200, "height": 100, "elements": []],
            "initial_text_size": 24, "can_undo": false, "can_redo": false,
            "unsaved_changes": false, "has_draft": false, "can_paste_layer": true,
        ]
        XCTAssertTrue(try XCTUnwrap(NativeEditorSnapshot(value)).canPasteLayer)
        value["can_paste_layer"] = "true"
        XCTAssertNil(NativeEditorSnapshot(value))
    }

    func testSnapshotCombineCapabilitiesDefaultParseAndRejectMalformedValues() throws {
        var value: [String: Any] = [
            "artifact_id": "shot", "document": ["width": 200, "height": 100, "elements": []],
            "initial_text_size": 24, "can_undo": false, "can_redo": false,
            "unsaved_changes": false, "has_draft": false,
        ]
        let legacy = try XCTUnwrap(NativeEditorSnapshot(value))
        XCTAssertEqual(legacy.mergeDownIDs, [])
        XCTAssertFalse(legacy.canMergeVisible)
        XCTAssertFalse(legacy.canFlatten)
        value["merge_down_ids"] = ["top", "middle"]
        value["can_merge_visible"] = true
        value["can_flatten"] = true
        let parsed = try XCTUnwrap(NativeEditorSnapshot(value))
        XCTAssertEqual(parsed.mergeDownIDs, ["top", "middle"])
        XCTAssertTrue(parsed.canMergeVisible)
        XCTAssertTrue(parsed.canFlatten)
        let malformedValues: [(String, Any)] = [
            ("merge_down_ids", "top"), ("can_merge_visible", "true"), ("can_flatten", 1),
        ]
        for (key, malformed) in malformedValues {
            let accepted = value[key]
            value[key] = malformed
            XCTAssertNil(NativeEditorSnapshot(value), "\(key) must preserve its shared snapshot type")
            value[key] = accepted
        }
    }

    func testSnapshotParsesAndValidatesActiveTextInputToken() throws {
        var value: [String: Any] = [
            "artifact_id": "shot", "document": ["width": 200, "height": 100,
                "elements": [textLayer(id: "preview", text: "pending")]],
            "initial_text_size": 24, "can_undo": false, "can_redo": false,
            "unsaved_changes": false, "has_draft": false,
            "active_text_input": ["input_id": "host-token", "layer_id": "preview", "is_new": true],
        ]
        let parsed = try XCTUnwrap(NativeEditorSnapshot(value))
        XCTAssertEqual(parsed.activeTextInput,
                       NativeActiveTextInput(["input_id": "host-token", "layer_id": "preview",
                                              "is_new": true]))
        value["active_text_input"] = ["input_id": "", "layer_id": "preview", "is_new": true]
        XCTAssertNil(NativeEditorSnapshot(value))
        value["active_text_input"] = "host-token"
        XCTAssertNil(NativeEditorSnapshot(value))
    }

    func testLayerCopyPasteShortcutsDispatchAndPreserveOrInvalidateOutput() throws {
        _ = NSApplication.shared
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let original = layer(id: "source", name: "Source", x: 10, y: 20,
                             visible: true, locked: false, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker,
                                                    layerPasteboard: pasteboard)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let layers = try table("Screenshot layers", in: controller.root)
        layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        controller.tableViewSelectionDidChange(Notification(name: NSTableView.selectionDidChangeNotification,
                                                              object: layers))
        try showComparison(controller, worker)

        _ = controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 9, characters: "v", modifiers: .command))
        XCTAssertTrue(worker.requests.isEmpty, "paste is rejected until the shared snapshot enables it")

        worker.response = { request in
            guard request["operation"] as? String == "copy_layer" else { return nil }
            return self.snapshot(id: "shot", layers: [original], canPaste: true)
        }
        XCTAssertTrue(controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 8, characters: "c", modifiers: .command)))
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "copy_layer")
        XCTAssertEqual(worker.requests.last?["id"] as? String, "source")
        XCTAssertTrue(controller.state.snapshot?.canPasteLayer == true)
        XCTAssertNotNil(controller.compareView.afterImage,
                        "copy changes capability only and keeps the encoded After side")
        XCTAssertTrue(controller.window.firstResponder === controller.selectionOverlay,
                      "a busy command must not leave focus on the divider")

        // Draw with the export settings (and so the comparison) still open.
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 2; _ = sections.sendAction(sections.action, to: sections.target)
        XCTAssertFalse(controller.selectionOverlay.isHidden, "Shapes retains transform controls")
        XCTAssertTrue(controller.window.firstResponder === controller.selectionOverlay,
                      "the still-visible overlay keeps focus rather than advancing to the divider")
        worker.response = { request in
            guard request["operation"] as? String == "paste_layer",
                  let id = request["new_id"] as? String else { return nil }
            let pasted = self.layer(id: id, name: "Source copy", x: 34, y: 44,
                                    visible: true, locked: false, opacity: 100)
            return self.snapshot(id: "shot", unsaved: true, layers: [original, pasted], canPaste: true)
        }
        XCTAssertTrue(controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 9, characters: "v", modifiers: .control)))
        let paste = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(paste["operation"] as? String, "paste_layer")
        XCTAssertEqual(paste["after_id"] as? String, "source")
        let newID = try XCTUnwrap(paste["new_id"] as? String)
        XCTAssertNotEqual(newID, "source")
        XCTAssertEqual(controller.state.snapshot?.layers.first?.id, newID)
        XCTAssertEqual(try segmented("Editor section", in: controller.root).selectedSegment, 1,
                       "accepted paste returns to Select & move")
        XCTAssertNil(controller.compareView.afterImage, "paste drops the stale After side")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertEqual(worker.compares.count, 2)
    }

    func testBusyLayerPasteRetainsPublishedGenerationTargetAndSurvivesClipboardReplacement() throws {
        _ = NSApplication.shared
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let source = layer(id: "source", name: "Source", x: 10, y: 20,
                           visible: true, locked: false, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [source], canPaste: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, layerPasteboard: pasteboard)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        func menuAction(_ title: String) throws {
            let menu = try XCTUnwrap(controller.layerContextMenu(row: 0))
            menu.performActionForItem(at: try XCTUnwrap(menu.items.firstIndex { $0.title == title }))
        }
        try menuAction("Copy layer")
        let a = try XCTUnwrap(worker.copiedClipboards.first)
        let marker = pasteboard.pasteboardItems?.first?.types.first.flatMap { pasteboard.string(forType: $0) }
        worker.deferRequests = true
        try menuAction("Copy layer") // B has not published; A remains available.
        XCTAssertEqual(worker.copiedClipboards.count, 1)
        try menuAction("Paste layer")
        try menuAction("Paste layer")
        XCTAssertTrue(worker.pastedClipboards.isEmpty)
        XCTAssertEqual(pasteboard.pasteboardItems?.first?.types.first.flatMap { pasteboard.string(forType: $0) }, marker)
        worker.completePending(with: worker.snapshot)
        XCTAssertEqual(worker.copiedClipboards.count, 2)
        XCTAssertTrue(worker.pastedClipboards.first === a)
        let first = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(first["after_id"] as? String, "source")
        pasteboard.clearContents()
        pasteboard.setString("replacement", forType: .string)
        worker.completePending(with: worker.snapshot)
        XCTAssertEqual(worker.pastedClipboards.count, 2)
        XCTAssertTrue(worker.pastedClipboards.last === a)
        XCTAssertEqual(worker.requests.last?["after_id"] as? String, "source")
        XCTAssertNotEqual(first["new_id"] as? String, worker.requests.last?["new_id"] as? String)
        worker.completePending(with: worker.snapshot)
        XCTAssertFalse(controller.state.busy)

        // A fresh published copy can queue, but close discards every waiter.
        worker.deferRequests = false
        try menuAction("Copy layer")
        worker.deferRequests = true
        try menuAction("Paste layer")
        try menuAction("Paste layer")
        let count = worker.pastedClipboards.count
        controller.window.performClose(nil)
        worker.completePending(with: worker.snapshot)
        XCTAssertEqual(worker.pastedClipboards.count, count)
    }

    func testLayerShortcutsRespectFocusedControlPendingRejectedAndClosedStates() throws {
        _ = NSApplication.shared
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let source = layer(id: "source", name: "Source", x: 10, y: 20,
                           visible: true, locked: false, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [source], canPaste: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker,
                                                    layerPasteboard: pasteboard)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let layers = try table("Screenshot layers", in: controller.root)
        layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        controller.tableViewSelectionDidChange(Notification(name: NSTableView.selectionDidChangeNotification,
                                                              object: layers))
        let focused = try field("Shift rotation snap", in: controller.root)
        controller.window.makeFirstResponder(focused)
        XCTAssertFalse(controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 8, characters: "c", modifiers: .command)))
        XCTAssertTrue(worker.requests.isEmpty, "native controls retain their own copy and paste")
        controller.window.makeFirstResponder(nil)
        _ = controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 8, characters: "c", modifiers: .command))
        worker.requests.removeAll()

        worker.deferRequests = true
        _ = controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 9, characters: "v", modifiers: .command))
        _ = controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 9, characters: "v", modifiers: .command))
        XCTAssertEqual(worker.requests.count, 1, "busy paste waits for the mutation slot")
        worker.completePending(with: snapshot(id: "shot", layers: [source], canPaste: true))
        XCTAssertEqual(worker.requests.count, 2, "accepted busy paste runs exactly once")
        worker.completePending(with: snapshot(id: "shot", layers: [source], canPaste: true))
        worker.deferRequests = false; worker.failOperation = "paste_layer"
        try showDraw(in: controller.root)
        _ = controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 9, characters: "v", modifiers: .command))
        XCTAssertEqual(try segmented("Editor section", in: controller.root).selectedSegment, 2,
                       "rejected paste does not transition tools")
        controller.window.performClose(nil)
        let count = worker.requests.count
        _ = controller.window.performKeyEquivalent(with: try keyEvent(
            window: controller.window, keyCode: 9, characters: "v", modifiers: .command))
        XCTAssertEqual(worker.requests.count, count, "closed sessions reject shortcuts")
    }

    func testCanvasSelectionControllerMovesOnlyOnDragAndPreservesSelectionOnFailure() throws {
        _ = NSApplication.shared
        func shape(_ id: String, x: Double, locked: Bool = false, visible: Bool = true) -> [String: Any] {
            ["kind": "shape", "id": id, "shape": "rectangle", "x": x, "y": 40.0,
             "endX": x + 60, "endY": 110.0, "controls": [], "locked": locked,
             "visible": visible, "opacity": 100.0, "blendMode": "source-over",
             "style": ["color": "#ff3b5c", "fill": "#ff3b5c", "strokeWidth": 8.0]]
        }
        let published = snapshot(id: "shot", layers: [shape("left", x: 40), shape("right", x: 240),
            shape("locked", x: 40, locked: true), shape("hidden", x: 40, visible: false)])
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: published)
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showLayers(in: controller.root)
            controller.root.layoutSubtreeIfNeeded()
            let overlay = controller.selectionOverlay
            let rect = overlay.presentedImageRect, scale = rect.width / 640
            func point(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: rect.minX + x * scale, y: rect.minY + y * scale) }
            overlay.begin(at: point(70, 70)); overlay.end(at: point(70, 70))
            XCTAssertEqual(try field("Layer X", in: controller.root).stringValue, "40")
            XCTAssertTrue(worker.requests.isEmpty)
            overlay.begin(at: point(550, 250)); overlay.end(at: point(550, 250))
            XCTAssertEqual(try table("Screenshot layers", in: controller.root).selectedRow, -1)
            XCTAssertTrue(worker.requests.isEmpty)
            XCTAssertEqual(try field("Layer X", in: controller.root).stringValue, "")
            XCTAssertFalse(try field("Layer X", in: controller.root).isEnabled)
            try render(controller.root, name: "screenshot-editor-canvas-empty-selection-\(appearance)")
            overlay.begin(at: point(70, 70)); overlay.end(at: point(70, 70))
            overlay.begin(at: point(270, 70)); overlay.drag(to: point(290, 90))
            try showOutput(in: controller.root)
            overlay.end(at: point(290, 90))
            XCTAssertTrue(worker.requests.isEmpty)
            try showLayers(in: controller.root)
            overlay.begin(at: point(270, 70)); overlay.drag(to: point(290, 90))
            controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
            overlay.end(at: point(290, 90)); XCTAssertTrue(worker.requests.isEmpty)
            worker.deferRequests = true
            overlay.begin(at: point(270, 70)); overlay.end(at: point(290, 100))
            XCTAssertEqual(worker.requests.count, 1)
            XCTAssertEqual(worker.requests[0]["id"] as? String, "right")
            let edit = try XCTUnwrap(worker.requests[0]["edit"] as? [String: Any])
            XCTAssertEqual(edit["action"] as? String, "drag_move")
            XCTAssertEqual(try XCTUnwrap(edit["delta_x"] as? Double), 20, accuracy: 1e-7)
            XCTAssertEqual(try XCTUnwrap(edit["delta_y"] as? Double), 30, accuracy: 1e-7)
            XCTAssertEqual(try XCTUnwrap(edit["display_scale"] as? Double), scale, accuracy: 1e-7)
            XCTAssertTrue(controller.state.busy)
            XCTAssertTrue(overlay.selectionEnabled, "a brief edit keeps the selection chrome on screen")
            XCTAssertEqual(try field("Layer X", in: controller.root).stringValue, "40")
            worker.completePending(with: published)
            XCTAssertEqual(try field("Layer X", in: controller.root).stringValue, "240")
            worker.deferRequests = false; worker.failLayerAction = "drag_move"
            overlay.begin(at: point(70, 70)); overlay.end(at: point(90, 90))
            XCTAssertEqual(try field("Layer X", in: controller.root).stringValue, "240")
            XCTAssertFalse(controller.state.busy)
            try render(controller.root, name: "screenshot-editor-move-error-minimum-\(appearance)")
        }
    }

    func testRealCanvasMovePixelsUndoDraftAndRenderedOutlines() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fixture = try makeHistoryFixture()
            defer { try? FileManager.default.removeItem(at: fixture.root) }
            let worker = EditorWorker()
            let opened = expectation(description: "canvas fixture")
            worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
                result in XCTAssertNotNil(try? result.get()); opened.fulfill()
            }
            wait(for: [opened], timeout: 5)
            func request(_ object: [String: Any], using worker: EditorWorker) throws -> EditorPresentation {
                let done = expectation(description: "canvas request")
                var response: Result<EditorPresentation, Error>?
                worker.request(object) { result in response = result; done.fulfill() }
                wait(for: [done], timeout: 5)
                return try XCTUnwrap(response).get()
            }
            _ = try request(["operation": "resize_canvas", "width": 640, "height": 360], using: worker)
            let created = try request(["operation": "create_closed_shape", "shape": "rectangle",
                "start": ["x": 100, "y": 80], "end": ["x": 200, "y": 160]], using: worker)
            let id = try XCTUnwrap(created.snapshot.layers.first?.id)
            _ = try request(["operation": "save_draft", "updated_at_ms": 4000], using: worker)
            worker.close(); EditorWorker.flush()
            let live = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: live)
            defer { controller.window.orderOut(nil); live.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            try showLayers(in: controller.root); controller.root.layoutSubtreeIfNeeded()
            let overlay = controller.selectionOverlay
            let rect = overlay.presentedImageRect, scale = rect.width / 640
            let start = CGPoint(x: rect.minX + 150 * scale, y: rect.minY + 120 * scale)
            let end = CGPoint(x: start.x - 95 * scale, y: start.y - 75 * scale)
            overlay.begin(at: start); overlay.drag(to: end)
            XCTAssertFalse(controller.state.snapshot!.unsavedChanges)
            XCTAssertEqual(overlay.movePreview?.outline.first, .zero,
                           "a raw near-edge move previews the independently derived snapped outline")
            waitUntil { overlay.pixelPreviewVisible }
            XCTAssertEqual(rgba(try canvasPreviewImage(in: controller.root), x: 10, y: 10), [255, 59, 92, 255])
            XCTAssertEqual(rgba(try canvasPreviewImage(in: controller.root), x: 110, y: 90), [247, 247, 245, 255])
            XCTAssertFalse(controller.state.snapshot!.unsavedChanges, "held pixels do not publish an edit")
            try render(controller.root, name: "screenshot-editor-move-active-\(appearance)")
            overlay.end(at: end)
            waitUntil { !controller.state.busy && controller.state.snapshot!.unsavedChanges }
            let moved = try request(["operation": "snapshot"], using: live)
            XCTAssertEqual(moved.snapshot.layers.first?.id, id)
            // The default ten-pixel stroke extends five pixels outside the shape.
            XCTAssertEqual(try XCTUnwrap(moved.snapshot.layers.first?.x), 5, accuracy: 1e-7)
            XCTAssertEqual(try XCTUnwrap(moved.snapshot.layers.first?.y), 5, accuracy: 1e-7)
            XCTAssertEqual(rgba(moved.image, x: 110, y: 90), [247, 247, 245, 255])
            XCTAssertEqual(rgba(moved.image, x: 10, y: 10), [255, 59, 92, 255])
            try render(controller.root, name: "screenshot-editor-move-committed-\(appearance)")
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.canRedo == true }
            let undone = try request(["operation": "snapshot"], using: live)
            XCTAssertEqual(rgba(undone.image, x: 110, y: 90), [255, 59, 92, 255])
            XCTAssertEqual(rgba(undone.image, x: 10, y: 10), [247, 247, 245, 255])
            try press("Redo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.canRedo == false }
            // The edit autosaves 700 ms later, as in shipping.
            waitUntil(timeout: 5) { !controller.state.busy && controller.state.snapshot?.unsavedChanges == false }
            live.close(); EditorWorker.flush()
            let reopened = EditorWorker()
            let done = expectation(description: "reopen moved canvas")
            reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) { result in
                if let value = try? result.get() {
                    XCTAssertEqual(value.snapshot.layers.first?.id, id)
                    XCTAssertEqual(self.rgba(value.image, x: 10, y: 10), [255, 59, 92, 255])
                } else { XCTFail("reopen failed") }
                done.fulfill()
            }
            wait(for: [done], timeout: 5); reopened.close(); EditorWorker.flush()
        }
    }

    func testRealCanvasRotationPixelsUndoDraftAndFailureFixtures() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fixture = try makeHistoryFixture()
            defer { try? FileManager.default.removeItem(at: fixture.root) }
            let worker = EditorWorker()
            let opened = expectation(description: "rotation fixture")
            worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
                result in XCTAssertNotNil(try? result.get()); opened.fulfill()
            }
            wait(for: [opened], timeout: 5)
            func request(_ object: [String: Any], using worker: EditorWorker) throws -> EditorPresentation {
                let done = expectation(description: "rotation request")
                var response: Result<EditorPresentation, Error>?
                worker.request(object) { result in response = result; done.fulfill() }
                wait(for: [done], timeout: 5)
                return try XCTUnwrap(response).get()
            }
            _ = try request(["operation": "resize_canvas", "width": 640, "height": 360], using: worker)
            let created = try request(["operation": "create_closed_shape", "shape": "rectangle",
                "start": ["x": 100, "y": 80], "end": ["x": 220, "y": 140]], using: worker)
            let id = try XCTUnwrap(created.snapshot.layers.first?.id)
            _ = try request(["operation": "save_draft", "updated_at_ms": 5000], using: worker)
            worker.close(); EditorWorker.flush()
            let live = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: live)
            defer { controller.window.orderOut(nil); live.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            try showLayers(in: controller.root); controller.root.layoutSubtreeIfNeeded()
            let overlay = controller.selectionOverlay
            let rect = overlay.presentedImageRect, scale = rect.width / 640
            // Authored 120x60 rectangle, 5px selection padding, 28-view-point grip offset.
            let pivot = CGPoint(x: rect.minX + 160 * scale, y: rect.minY + 110 * scale)
            let start = CGPoint(x: pivot.x, y: rect.minY + 75 * scale - 28)
            let end = CGPoint(x: pivot.x + pivot.y - start.y, y: pivot.y)
            overlay.begin(at: start); overlay.drag(to: end, snap: true)
            XCTAssertEqual(try XCTUnwrap(overlay.rotationPreview?.radians), Double.pi / 2, accuracy: 1e-12)
            XCTAssertFalse(controller.state.snapshot!.unsavedChanges)
            waitUntil { overlay.pixelPreviewVisible }
            XCTAssertEqual(rgba(try canvasPreviewImage(in: controller.root), x: 160, y: 60), [255, 59, 92, 255])
            XCTAssertEqual(rgba(try canvasPreviewImage(in: controller.root), x: 110, y: 110), [247, 247, 245, 255])
            XCTAssertFalse(controller.state.snapshot!.unsavedChanges)
            try render(controller.root, name: "screenshot-editor-rotation-active-\(appearance)")
            overlay.end(at: end, snap: true)
            waitUntil { !controller.state.busy && controller.state.snapshot!.unsavedChanges }
            let rotated = try request(["operation": "snapshot"], using: live)
            XCTAssertEqual(rotated.snapshot.layers.first?.id, id)
            XCTAssertEqual(try XCTUnwrap(rotated.snapshot.layers.first?.rotation), Double.pi / 2, accuracy: 1e-12)
            // A quarter-turn about (160,110) leaves bounds x130..190, y50..170.
            XCTAssertEqual(rgba(rotated.image, x: 110, y: 110), [247, 247, 245, 255])
            XCTAssertEqual(rgba(rotated.image, x: 160, y: 60), [255, 59, 92, 255])
            try render(controller.root, name: "screenshot-editor-rotation-committed-\(appearance)")
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.canRedo == true }
            let undone = try request(["operation": "snapshot"], using: live)
            XCTAssertEqual(rgba(undone.image, x: 110, y: 110), [255, 59, 92, 255])
            XCTAssertEqual(rgba(undone.image, x: 160, y: 60), [247, 247, 245, 255])
            try press("Redo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.canRedo == false }
            // The edit autosaves 700 ms later, as in shipping.
            waitUntil(timeout: 5) { !controller.state.busy && controller.state.snapshot?.unsavedChanges == false }
            live.close(); EditorWorker.flush()
            let reopened = EditorWorker()
            let restored = expectation(description: "reopen rotated draft")
            reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) { result in
                if let value = try? result.get() {
                    XCTAssertEqual(value.snapshot.layers.first?.id, id)
                    XCTAssertEqual(self.rgba(value.image, x: 160, y: 60), [255, 59, 92, 255])
                } else { XCTFail("rotated draft reopen failed") }
                restored.fulfill()
            }
            wait(for: [restored], timeout: 5); reopened.close(); EditorWorker.flush()

            let failureWorker = FakeEditorWorker(snapshot: rotated.snapshot)
            let failure = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: failureWorker)
            defer { failure.window.orderOut(nil) }
            failure.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            try showLayers(in: failure.root); failure.root.layoutSubtreeIfNeeded()
            let surface = failure.selectionOverlay
            let image = surface.presentedImageRect, displayScale = image.width / 640
            let grip = try XCTUnwrap(NativeEditorRotationHandle(outline: try XCTUnwrap(surface.selectedOutline),
                radians: surface.selectedRotation, displayScale: displayScale, canvas: surface.canvasSize))
            let press = CGPoint(x: image.minX + grip.handle.x * displayScale, y: image.minY + grip.handle.y * displayScale)
            let release = CGPoint(x: press.x + 20, y: press.y + 30)
            surface.begin(at: press); surface.end(at: press)
            XCTAssertTrue(failureWorker.requests.isEmpty)
            surface.begin(at: press); surface.drag(to: release)
            failure.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
            surface.end(at: release); XCTAssertTrue(failureWorker.requests.isEmpty)
            failureWorker.deferRequests = true
            surface.begin(at: press); surface.end(at: release)
            XCTAssertEqual(failureWorker.requests.count, 1); XCTAssertTrue(failure.state.busy)
            XCTAssertTrue(surface.selectionEnabled, "a brief edit keeps the selection chrome on screen")
            XCTAssertEqual(failureWorker.requests[0]["id"] as? String, id)
            XCTAssertEqual((failureWorker.requests[0]["edit"] as? [String: Any])?["action"] as? String, "rotate")
            failureWorker.completePending(with: rotated.snapshot)
            XCTAssertEqual(surface.selectedLayerID, id)
            failureWorker.deferRequests = false; failureWorker.failLayerAction = "rotate"
            failureWorker.failureMessage = "Rotation failed. The previous pixels, selection, undo history and saved draft remain recoverable."
            surface.begin(at: press); surface.end(at: release)
            XCTAssertEqual(failure.state.snapshot, rotated.snapshot)
            XCTAssertFalse(failure.state.busy); XCTAssertEqual(surface.selectedLayerID, id)
            try render(failure.root, name: "screenshot-editor-rotation-error-minimum-\(appearance)")
        }
    }

    func testRealCanvasResizePixelsUndoRedoDraftReopenAndFailureFixtures() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fixture = try makeHistoryFixture()
            defer { try? FileManager.default.removeItem(at: fixture.root) }
            func request(_ object: [String: Any], using worker: EditorWorker) throws -> EditorPresentation {
                let done = expectation(description: "resize request")
                var response: Result<EditorPresentation, Error>?
                worker.request(object) { response = $0; done.fulfill() }
                wait(for: [done], timeout: 5); return try XCTUnwrap(response).get()
            }
            let seed = EditorWorker()
            let opened = expectation(description: "resize fixture")
            seed.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
                XCTAssertNotNil(try? $0.get()); opened.fulfill()
            }
            wait(for: [opened], timeout: 5)
            _ = try request(["operation": "resize_canvas", "width": 640, "height": 360], using: seed)
            let created = try request(["operation": "create_closed_shape", "shape": "rectangle",
                "start": ["x": 100, "y": 80], "end": ["x": 220, "y": 140]], using: seed)
            let id = try XCTUnwrap(created.snapshot.layers.first?.id)
            _ = try request(["operation": "save_draft", "updated_at_ms": 5000], using: seed)
            seed.close(); EditorWorker.flush()

            let live = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: live)
            defer { controller.window.orderOut(nil); live.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            try showLayers(in: controller.root); controller.root.layoutSubtreeIfNeeded()
            let overlay = controller.selectionOverlay
            let image = overlay.presentedImageRect, scale = image.width / 640
            XCTAssertEqual(overlay.resizeHandlePoints.count, 8)
            let southeast = overlay.resizeHandlePoints[4]
            let pressPoint = CGPoint(x: image.minX + southeast.x * scale, y: image.minY + southeast.y * scale)
            let release = CGPoint(x: pressPoint.x + 60 * scale, y: pressPoint.y + 40 * scale)
            overlay.begin(at: pressPoint); overlay.drag(to: release)
            XCTAssertNotNil(overlay.resizePreview); XCTAssertFalse(controller.state.snapshot!.unsavedChanges)
            waitUntil { overlay.pixelPreviewVisible }
            XCTAssertEqual(rgba(try canvasPreviewImage(in: controller.root), x: 260, y: 165), [255, 59, 92, 255])
            XCTAssertFalse(controller.state.snapshot!.unsavedChanges)
            try render(controller.root, name: "screenshot-editor-resize-active-\(appearance)")
            let releasedOutline = try XCTUnwrap(overlay.displayedOutline)
            overlay.end(at: release)
            // Until the committed render lands, the canvas keeps the resized
            // frame and outline; restoring the old pixels first made the shape
            // snap back to its previous size for a moment.
            XCTAssertTrue(controller.state.busy)
            XCTAssertEqual(rgba(try canvasPreviewImage(in: controller.root), x: 260, y: 165), [255, 59, 92, 255])
            XCTAssertEqual(overlay.displayedOutline, releasedOutline)
            waitUntil { !controller.state.busy && controller.state.snapshot?.unsavedChanges == true }
            XCTAssertNil(overlay.heldOutline, "the committed selection replaces the held outline")
            let resized = try request(["operation": "snapshot"], using: live)
            XCTAssertEqual(resized.snapshot.layers.first?.id, id)
            XCTAssertEqual(rgba(resized.image, x: 260, y: 165), [255, 59, 92, 255])
            try render(controller.root, name: "screenshot-editor-resize-committed-\(appearance)")
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.canRedo == true }
            XCTAssertEqual(rgba(try request(["operation": "snapshot"], using: live).image,
                                x: 260, y: 165), [247, 247, 245, 255])
            try press("Redo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.canRedo == false }
            // The edit autosaves 700 ms later, as in shipping.
            waitUntil(timeout: 5) { !controller.state.busy && controller.state.snapshot?.unsavedChanges == false }
            live.close(); EditorWorker.flush()
            let reopened = EditorWorker(), restored = expectation(description: "reopen resized draft")
            reopened.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
                if let value = try? $0.get() {
                    XCTAssertEqual(self.rgba(value.image, x: 260, y: 165), [255, 59, 92, 255])
                } else { XCTFail("resized draft reopen failed") }
                restored.fulfill()
            }
            wait(for: [restored], timeout: 5); reopened.close(); EditorWorker.flush()

            let failingWorker = FakeEditorWorker(snapshot: resized.snapshot)
            let failure = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: failingWorker)
            defer { failure.window.orderOut(nil) }
            failure.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            try showLayers(in: failure.root); failure.root.layoutSubtreeIfNeeded()
            let surface = failure.selectionOverlay, fitted = surface.presentedImageRect
            XCTAssertEqual(surface.resizeHandlePoints.count, 8)
            let grip = surface.resizeHandlePoints[4]
            let start = CGPoint(x: fitted.minX + grip.x * fitted.width / 640,
                                y: fitted.minY + grip.y * fitted.width / 640)
            failingWorker.deferRequests = true
            surface.begin(at: start); surface.end(at: CGPoint(x: start.x + 20, y: start.y + 20))
            XCTAssertTrue(failure.state.busy)
            XCTAssertEqual((failingWorker.requests.last?["edit"] as? [String: Any])?["action"] as? String, "resize")
            failingWorker.completePending(with: resized.snapshot)
            XCTAssertEqual(surface.selectedLayerID, id)
            failingWorker.deferRequests = false; failingWorker.failLayerAction = "resize"
            failingWorker.failureMessage = "Resize failed; original pixels and selection remain recoverable."
            surface.begin(at: start); surface.end(at: CGPoint(x: start.x + 20, y: start.y + 20))
            XCTAssertFalse(failure.state.busy); XCTAssertEqual(surface.selectedLayerID, id)
            XCTAssertNil(surface.heldOutline, "a failed resize shows the original outline again")
            XCTAssertEqual(failure.state.snapshot, resized.snapshot)
            try render(failure.root, name: "screenshot-editor-resize-error-minimum-\(appearance)")
        }
    }

    func testOpenDrawingCommandsSelectFreshLayersInvalidateOutputAndCancelPen() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { worker.response = nil; controller.drawOverlay.cancelGesture(); controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        worker.response = { request in
            var layer = self.shapeLayer(id: "new-\(worker.requests.count)", x: 11, y: 17)
            if request["operation"] as? String == "create_freehand_path" { layer["kind"] = "path" }
            return self.snapshot(id: "shot", unsaved: true, layers: [layer],
                                 annotations: ["new-\(worker.requests.count)": self.annotationStyle()])
        }
        let tool = DrawToolChoice(controller)
        let overlay = controller.drawOverlay
        for (index, operation) in [(2, "create_open_shape"), (3, "create_open_shape"), (4, "create_freehand_path")] {
            try showDraw(in: controller.root)
            tool.selectItem(at: index); _ = tool.sendAction(tool.action, to: tool.target)
            overlay.begin(at: NSPoint(x: 350, y: 300)); overlay.drag(to: NSPoint(x: 80, y: 130))
            let count = worker.requests.count
            overlay.end(at: NSPoint(x: 40, y: 110))
            XCTAssertEqual(worker.requests.count, count + 1)
            XCTAssertEqual(worker.requests.last?["operation"] as? String, operation)
            XCTAssertEqual(controller.state.snapshot?.layers.first?.id, "new-\(count + 1)")
            XCTAssertTrue(controller.compareView.isHidden && worker.compares.isEmpty)
            XCTAssertEqual(try field("Shift rotation snap", in: controller.root).isHidden, index == 4,
                           "Line/Arrow expose transforms; Pen keeps only style Properties")
            if index == 4 {
                XCTAssertEqual((worker.requests.last?["points"] as? [[String: CGFloat]])?.count, 2)
                let heading = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSTextField }
                    .first { $0.accessibilityLabel() == "Properties heading" && !$0.isHiddenOrHasHiddenAncestor })
                XCTAssertEqual(heading.stringValue, "Freehand")
                XCTAssertEqual(try rangeSlider("Stroke width", in: controller.root).value, 4)
                try render(controller.root, name: "screenshot-editor-pen-properties-no-transform")
            } else { XCTAssertEqual(worker.requests.last?["shape"] as? String, index == 2 ? "line" : "arrow") }
        }
        let count = worker.requests.count
        let coalescing = NSEvent.isMouseCoalescingEnabled
        overlay.begin(at: NSPoint(x: 40, y: 110))
        overlay.keyDown(with: try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}"))
        overlay.end(at: NSPoint(x: 120, y: 150))
        XCTAssertEqual(worker.requests.count, count); XCTAssertEqual(NSEvent.isMouseCoalescingEnabled, coalescing)
        overlay.begin(at: NSPoint(x: 40, y: 110)); try showLayers(in: controller.root)
        overlay.end(at: NSPoint(x: 120, y: 150))
        XCTAssertEqual(worker.requests.count, count); XCTAssertEqual(NSEvent.isMouseCoalescingEnabled, coalescing)
        try showDraw(in: controller.root)
        worker.failOperation = "create_freehand_path"
        let published = controller.state.snapshot
        overlay.begin(at: NSPoint(x: 40, y: 110)); overlay.end(at: NSPoint(x: 40, y: 110))
        XCTAssertEqual(controller.state.snapshot, published)
        XCTAssertFalse(controller.state.busy); XCTAssertNil(overlay.startPoint)
        XCTAssertEqual(NSEvent.isMouseCoalescingEnabled, coalescing)
    }

    func testTextClickCreatesAtCanvasPointAndSelectsFreshID() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        worker.response = { request in
            guard request["operation"] as? String == "begin_text_input",
                  let inputID = request["input_id"] as? String else { return nil }
            return self.snapshot(id: "shot", layers: [self.textLayer(id: "fresh-text", text: "")],
                activeTextInput: ["input_id": inputID, "layer_id": "fresh-text", "is_new": true])
        }
        try showComparison(controller, worker)
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 2; _ = sections.sendAction(sections.action, to: sections.target)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        XCTAssertEqual(controller.compareView.afterHint,
                       "Edits apply to the original. This side updates after you finish.")
        XCTAssertFalse(controller.compareView.stripEnabled, "a drawing tool keeps the bottom strip")
        let image = controller.presentedImageRect
        let click = NSPoint(x: image.minX + image.width * 0.25, y: image.minY + image.height * 0.75)
        controller.drawOverlay.begin(at: click); controller.drawOverlay.end(at: click)
        let request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "begin_text_input")
        XCTAssertFalse((request["input_id"] as? String)?.isEmpty ?? true)
        let target = try XCTUnwrap(request["target"] as? [String: Any])
        XCTAssertEqual(target["kind"] as? String, "new")
        let create = try XCTUnwrap(target["create"] as? [String: Any])
        let point = try XCTUnwrap(create["point"] as? [String: CGFloat])
        XCTAssertEqual(try XCTUnwrap(point["x"]), 160, accuracy: 0.001)
        XCTAssertEqual(try XCTUnwrap(point["y"]), 270, accuracy: 0.001)
        XCTAssertEqual(create["text"] as? String, "")
        XCTAssertEqual(create["fontSize"] as? Double, 24)
        XCTAssertEqual(create["color"] as? String, "#ff3b5c")
        XCTAssertNil(create["stylePreset"], "drafts without named presets keep the plain family request")
        XCTAssertEqual(controller.state.snapshot?.layers.first?.id, "fresh-text")
        XCTAssertTrue(controller.compareView.isHidden, "inline text fades the comparison away")
        XCTAssertEqual(try textView("Edit text on canvas", in: controller.root).string, "")
        let inlineEditor = try textView("Edit text on canvas", in: controller.root)
        XCTAssertTrue(controller.window.firstResponder === inlineEditor)
    }

    func testTextClickOutsideCanvasEdgeCreatesAtOffCanvasPoint() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        worker.response = { request in
            guard request["operation"] as? String == "begin_text_input",
                  let inputID = request["input_id"] as? String else { return nil }
            return self.snapshot(id: "shot", layers: [self.textLayer(id: "off-canvas-text", text: "")],
                activeTextInput: ["input_id": inputID, "layer_id": "off-canvas-text", "is_new": true])
        }
        controller.selectDrawTool(.text)
        let overlay = controller.drawOverlay
        let image = overlay.presentedImageRect
        XCTAssertGreaterThan(image.minY, 4, "16:9 canvas should leave stage margin above its top edge")
        let outside = NSPoint(x: image.midX, y: image.minY / 2)
        XCTAssertTrue(overlay.bounds.contains(outside))
        XCTAssertFalse(image.contains(outside))

        // Dragging past the click threshold or clicking outside the viewport bounds still ignores.
        overlay.begin(at: outside); overlay.end(at: NSPoint(x: outside.x + 12, y: outside.y))
        let outOfBounds = NSPoint(x: -10, y: -10)
        overlay.begin(at: outOfBounds); overlay.end(at: outOfBounds)
        XCTAssertTrue(worker.requests.isEmpty)

        overlay.begin(at: outside); overlay.end(at: outside)
        let request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "begin_text_input")
        let target = try XCTUnwrap(request["target"] as? [String: Any])
        XCTAssertEqual(target["kind"] as? String, "new")
        let create = try XCTUnwrap(target["create"] as? [String: Any])
        let point = try XCTUnwrap(create["point"] as? [String: CGFloat])
        XCTAssertEqual(try XCTUnwrap(point["x"]), 320, accuracy: 0.001)
        XCTAssertLessThan(try XCTUnwrap(point["y"]), 0, "click above top canvas edge maps to negative document y")
        XCTAssertEqual(controller.state.snapshot?.layers.first?.id, "off-canvas-text")
        let inlineEditor = try textView("Edit text on canvas", in: controller.root)
        XCTAssertTrue(controller.window.firstResponder === inlineEditor)
    }

    func testNewTextDefaultsUsePinnedPresetAndRetainInputAcrossFailureAndSnapshots() throws {
        _ = NSApplication.shared
        let fonts = ["sans": "Liberation Sans", "mono": "Liberation Mono"]
        let initial = snapshot(id: "shot", initialTextSize: 39, fonts: fonts)
        let worker = FakeEditorWorker(snapshot: initial)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker,
                                                    numberLocale: Locale(identifier: "fr_FR"))
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 2; _ = sections.sendAction(sections.action, to: sections.target)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let preset = try popup("New text style", in: controller.root)
        XCTAssertEqual(preset.itemTitles, ["Plain", "Standard", "Outlined", "Mono", "Box", "Mono Box"])
        XCTAssertEqual(preset.titleOfSelectedItem, "Standard")
        preset.selectItem(withTitle: "Mono Box")
        let size = try field("New text size", in: controller.root)
        XCTAssertFalse(descendants(in: controller.root).compactMap { $0 as? ColorSwatchRow }
            .contains { !$0.isHiddenOrHasHiddenAncestor && $0.fieldLabel == "Color" },
            "shipping's Text section has no Color row: new text takes the drawing Color")
        let color = try swatchRow("Color", in: controller.root)
        XCTAssertEqual(size.stringValue, "39", "use shared capture size, not the restored canvas")
        size.stringValue = "48,5"
        // The one shared drawing Color, chosen with a drawing tool.
        tool.selectItem(withTitle: "Pen"); _ = tool.sendAction(tool.action, to: tool.target)
        try swatchButton("Color: #2d9cff", in: controller.root).performClick(nil)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        XCTAssertEqual(preset.titleOfSelectedItem, "Mono Box")
        XCTAssertTrue(worker.requests.isEmpty)
        RunLoop.current.run(until: Date().addingTimeInterval(0.4))
        XCTAssertNotNil(controller.compareView.afterImage,
                        "staging creation defaults must not drop the encoded After side")
        XCTAssertEqual(worker.compares.count, 1)

        worker.failOperation = "begin_text_input"
        let click = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: click); controller.drawOverlay.end(at: click)
        var create = try XCTUnwrap((worker.requests.last?["target"] as? [String: Any])?["create"] as? [String: Any])
        XCTAssertEqual(create["stylePreset"] as? String, "mono-box")
        XCTAssertEqual(create["fontSize"] as? Double, 48.5)
        XCTAssertEqual(create["color"] as? String, "#2d9cff")
        XCTAssertEqual(preset.titleOfSelectedItem, "Mono Box")
        XCTAssertEqual(size.stringValue, "48,5"); XCTAssertEqual(color.selectedHex, "#2d9cff")

        worker.failOperation = nil
        var inputID = ""
        worker.response = { request in
            switch request["operation"] as? String {
            case "begin_text_input":
                inputID = request["input_id"] as! String
                return self.snapshot(id: "shot",
                    layers: [self.textLayer(id: "fresh-default-text", text: "")], fonts: fonts,
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh-default-text", "is_new": true])
            case "update_text_input":
                return self.snapshot(id: "shot",
                    layers: [self.textLayer(id: "fresh-default-text", text: "Retry")], fonts: fonts,
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh-default-text", "is_new": true])
            case "finish_text_input":
                return self.snapshot(id: "shot", unsaved: true,
                    layers: [self.textLayer(id: "fresh-default-text", text: "Retry")], fonts: fonts)
            default: return nil
            }
        }
        // Shipping has no Done: Escape retries Begin for the typed buffer.
        try typeInline("Retry", in: controller)
        try finishInlineText(in: controller)
        let retriedBegin = worker.requests.last { $0["operation"] as? String == "begin_text_input" }
        create = try XCTUnwrap((retriedBegin?["target"] as? [String: Any])?["create"] as? [String: Any])
        XCTAssertEqual(create["stylePreset"] as? String, "mono-box")
        XCTAssertEqual(controller.state.snapshot?.layers.first?.id, "fresh-default-text")
        XCTAssertEqual(preset.titleOfSelectedItem, "Mono Box", "accepted snapshots must retain creation defaults")
        XCTAssertEqual(size.stringValue, "48,5"); XCTAssertEqual(color.selectedHex, "#2d9cff")

        let freshWorker = FakeEditorWorker(snapshot: snapshot(id: "fresh", fonts: fonts))
        let fresh = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: freshWorker)
        defer { fresh.window.orderOut(nil) }
        fresh.present(artifact: artifact(id: "fresh"), historyRoot: "/native/History")
        XCTAssertEqual(try popup("New text style", in: fresh.root).titleOfSelectedItem, "Standard")
        XCTAssertEqual(try field("New text size", in: fresh.root).stringValue, "24")
        let freshTool = DrawToolChoice(fresh)
        freshTool.selectItem(withTitle: "Text"); _ = freshTool.sendAction(freshTool.action, to: freshTool.target)
        XCTAssertEqual(try swatchRow("Color", in: fresh.root).selectedHex, "#ff3b5c")
    }

    func testNewTextSharesTheDrawingDefaultsDropShadowLikeShipping() throws {
        _ = NSApplication.shared
        let fonts = ["sans": "Liberation Sans"]
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", initialTextSize: 50, fonts: fonts))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let toggles = descendants(in: controller.root).compactMap { $0 as? NSButton }
        let shadow = try XCTUnwrap(toggles.first { $0.accessibilityLabel() == "New drawing drop shadow" })
        XCTAssertFalse(shadow.isHidden, "shipping's new-text section offers Drop shadow")
        shadow.state = .on; _ = shadow.sendAction(shadow.action, to: shadow.target)
        let blur = try rangeSlider("New drawing shadow blur", in: controller.root)
        XCTAssertFalse(blur.isHiddenOrHasHiddenAncestor)
        // Untouched defaults scale from the 50 pt text: max(6, max(4, 50 × 0.22) × 0.85),
        // shown rounded on shipping's whole-pixel Blur slider.
        XCTAssertEqual(blur.readout.stringValue, "9 px")
        let size = try field("New text size", in: controller.root)
        XCTAssertLessThan(size.frame.maxY, shadow.frame.minY, "Drop shadow follows New text size")
        XCTAssertTrue(worker.requests.isEmpty, "shadow defaults are not a document command")
        // A customized shadow is the drawing defaults' shadow too.
        try commit("17", into: "New drawing shadow y offset", in: controller.root)
        let click = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        worker.failOperation = "begin_text_input"
        controller.drawOverlay.begin(at: click); controller.drawOverlay.end(at: click)
        let create = try XCTUnwrap((worker.requests.last?["target"] as? [String: Any])?["create"] as? [String: Any])
        XCTAssertEqual(create["dropShadow"] as? Bool, true)
        let style = try XCTUnwrap(create["dropShadowStyle"] as? [String: Any])
        XCTAssertEqual(style["offsetY"] as? Double, 17)
        XCTAssertEqual(try XCTUnwrap(style["blur"] as? Double), 9.35, accuracy: 0.001)
    }

    func testRoundedBoxCreationDefaultRequiresOfferedFontAndRetainsUserChoice() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fonts = ["sans": "Liberation Sans", "rounded": "Nunito"]
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", initialTextSize: 39, fonts: fonts))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
            let preset = try popup("New text style", in: controller.root)
            XCTAssertEqual(preset.itemTitles, ["Plain", "Standard", "Rounded", "Outlined", "Box", "Rounded Box"])
            XCTAssertEqual(preset.titleOfSelectedItem, "Rounded Box")
            let size = try field("New text size", in: controller.root)
            let color = try swatchRow("Color", in: controller.root)
            XCTAssertEqual(size.stringValue, "39")
            XCTAssertEqual(color.selectedHex, "#ff3b5c")
            controller.window.setContentSize(NSSize(width: 1200, height: 820))
            try render(controller.root, name: "screenshot-editor-text-default-rounded-normal-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            let scroll = try XCTUnwrap(size.enclosingScrollView)
            // Layers keeps its 188pt row, so the Properties area scrolls
            // to each default in turn, like shipping's sidebar. New text has
            // no Color row: it shares the (hidden) drawing Color.
            XCTAssertTrue(color.isHiddenOrHasHiddenAncestor)
            for control in [preset, size] as [NSView] {
                control.scrollToVisible(control.bounds)
                controller.root.layoutSubtreeIfNeeded()
                XCTAssertTrue(scroll.contentView.bounds.contains(control.convert(control.bounds, to: scroll.contentView)),
                              "New text defaults must be reachable at minimum size")
            }
            try render(controller.root, name: "screenshot-editor-text-default-rounded-minimum-\(appearance)")

            worker.failOperation = "begin_text_input"
            let click = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: click); controller.drawOverlay.end(at: click)
            let first = try XCTUnwrap((worker.requests.last?["target"] as? [String: Any])?["create"] as? [String: Any])
            XCTAssertEqual(first["stylePreset"] as? String, "rounded-box")
            XCTAssertEqual(first["fontSize"] as? Double, 39)
            XCTAssertEqual(first["color"] as? String, "#ff3b5c")
            XCTAssertEqual(preset.titleOfSelectedItem, "Rounded Box", "failure must retain the creation default")

            preset.selectItem(withTitle: "Standard")
            size.stringValue = "52"
            // Like the preset and size above, set the shared drawing Color
            // directly while the failed creation is unresolved.
            color.selectedHex = "#2d9cff"
            worker.failOperation = nil
            worker.response = { request in
                switch request["operation"] as? String {
                case "begin_text_input":
                    return self.snapshot(id: "shot", layers: [self.textLayer(id: "new", text: "")],
                        fonts: fonts,
                        activeTextInput: ["input_id": request["input_id"] as! String,
                                          "layer_id": "new", "is_new": true])
                case "update_text_input":
                    return self.snapshot(id: "shot", layers: [self.textLayer(id: "new", text: "Retry")],
                        fonts: fonts,
                        activeTextInput: ["input_id": request["input_id"] as! String,
                                          "layer_id": "new", "is_new": true])
                case "finish_text_input": return self.snapshot(id: "shot", unsaved: true,
                    layers: [self.textLayer(id: "new", text: "Retry")], fonts: fonts)
                default: return nil
                }
            }
            try typeInline("Retry", in: controller)
            try finishInlineText(in: controller)
            let retry = try XCTUnwrap(worker.requests.last { $0["operation"] as? String == "begin_text_input" })
            let create = try XCTUnwrap((retry["target"] as? [String: Any])?["create"] as? [String: Any])
            XCTAssertEqual(create["stylePreset"] as? String, "rounded-box",
                           "retry keeps the pending creation target, not later picker changes")
            XCTAssertEqual(create["fontSize"] as? Double, 39)
            XCTAssertEqual(create["color"] as? String, "#ff3b5c")
            XCTAssertEqual(preset.titleOfSelectedItem, "Standard", "accepted snapshot must not reset user choice")
            XCTAssertEqual(size.stringValue, "52")
            XCTAssertEqual(color.selectedHex, "#2d9cff")
        }

        let sans = ["sans": "Liberation Sans"]
        for includeStandard in [true, false] {
            for includeRoundedBox in [true, false] {
                let worker = FakeEditorWorker(snapshot: snapshot(id: "old", fonts: sans,
                    includeStandardPreset: includeStandard, includeRoundedBoxPreset: includeRoundedBox))
                let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
                defer { controller.window.orderOut(nil) }
                controller.present(artifact: artifact(id: "old"), historyRoot: "/native/History")
                let preset = try popup("New text style", in: controller.root)
                XCTAssertFalse(preset.itemTitles.contains("Rounded"), "missing rounded font is not substituted")
                XCTAssertFalse(preset.itemTitles.contains("Rounded Box"), "Rounded Box also requires Nunito")
                XCTAssertEqual(preset.titleOfSelectedItem,
                               includeStandard ? "Standard" : "Plain")
            }
        }
    }

    func testInlineTextCoalescesRapidUnicodeTypingAndFlushesBeforeOneCommit() throws {
        _ = NSApplication.shared
        let fresh = textLayer(id: "fresh", text: "")
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        var inputID = ""
        worker.response = { request in
            switch request["operation"] as? String {
            case "begin_text_input":
                inputID = request["input_id"] as! String
                return self.snapshot(id: "shot", layers: [fresh],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            case "finish_text_input":
                return self.snapshot(id: "shot", unsaved: true,
                    layers: [self.textLayer(id: "fresh", text: "Ω\n漢字🙂")])
            default: return nil
            }
        }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 2; _ = sections.sendAction(sections.action, to: sections.target)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        let editor = try textView("Edit text on canvas", in: controller.root)
        XCTAssertTrue(controller.window.firstResponder === editor)

        worker.deferRequests = true
        editor.string = "Ω"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        editor.string = "Ω\n漢"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        editor.string = "Ω\n漢字🙂"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        XCTAssertEqual(worker.requests.filter { $0["operation"] as? String == "update_text_input" }.count, 1,
                       "typing remains local while one preview is in flight")
        XCTAssertTrue(editor.isEditable)

        worker.completePending(with: snapshot(id: "shot", layers: [textLayer(id: "fresh", text: "Ω")],
            activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true]))
        let updates = worker.requests.filter { $0["operation"] as? String == "update_text_input" }
        XCTAssertEqual(updates.count, 2)
        XCTAssertEqual(updates.last?["text"] as? String, "Ω\n漢字🙂",
                       "only the newest buffered replacement follows the accepted preview")
        worker.deferRequests = false
        worker.completePending(with: snapshot(id: "shot", layers: [textLayer(id: "fresh", text: "Ω\n漢字🙂")],
            activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true]))

        worker.deferRequests = true
        editor.keyDown(with: try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}"))
        let finish = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(finish["operation"] as? String, "finish_text_input")
        XCTAssertEqual(finish["input_id"] as? String, inputID)
        XCTAssertEqual(finish["commit"] as? Bool, true)
        XCTAssertFalse(editor.isEditable)
        XCTAssertFalse(descendants(in: controller.root).contains {
            ($0 as? CaptureButton)?.title == "Done" || ($0 as? CaptureButton)?.title == "Cancel"
        }, "shipping's inline editor has no Done or Cancel buttons")
        let requestCount = worker.requests.count
        editor.string = "typing after accepted Finish must not win"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        try finishInlineText(in: controller)
        XCTAssertEqual(worker.requests.count, requestCount,
                       "typing and another Escape cannot race an accepted Finish request")
        worker.completePending(with: snapshot(id: "shot", unsaved: true,
            layers: [textLayer(id: "fresh", text: "Ω\n漢字🙂")]))
        XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.text, "Ω\n漢字🙂")
        XCTAssertEqual(controller.state.snapshot?.canUndo, true,
                       "the shared finish publishes the grouped text transaction")
        XCTAssertNil(controller.compareView.afterImage, "the accepted commit drops the stale After side")
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertFalse(controller.compareView.isHidden, "the comparison returns once text is resolved")
        let properties = try XCTUnwrap(descendants(in: controller.root).first {
            $0.accessibilityLabel() == "Layer properties"
        })
        XCTAssertFalse(properties.isHidden, "finished text exposes its Properties")
        XCTAssertEqual(sections.selectedSegment, 1, "finished text switches to Select, ready to drag")
        XCTAssertTrue(controller.selectionOverlay.selectionEnabled)
        let content = try textView("Text content", in: properties)
        XCTAssertTrue(content.isEditable, "the selected text remains editable under Select")
        XCTAssertTrue(try field("Text size", in: properties).isEnabled)
        XCTAssertEqual(try field("Text size", in: properties).stringValue, "32")
        XCTAssertEqual(try field("New text size", in: controller.root).stringValue, "24",
                       "selected text size does not replace creation defaults")
        XCTAssertFalse(try field("Shift rotation snap", in: properties).isHidden,
                       "Select shows the transform settings")
        XCTAssertEqual(try field("Properties heading", in: properties).stringValue, "Text")
        try render(controller.root, name: "screenshot-editor-text-properties-no-transform")
        content.string = "Properties edit"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: content))
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "edit_text")
        XCTAssertEqual(worker.requests.last?["id"] as? String, "fresh")
        XCTAssertEqual(worker.requests.last?["patch"] as? NSDictionary,
                       ["text": "Properties edit"] as NSDictionary)
    }

    func testInlineTextRailChoiceWaitsForLatestBufferAndCancelsOnFailure() throws {
        _ = NSApplication.shared
        for fail in [false, true] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
            var inputID = ""
            worker.response = { request in
                guard request["operation"] as? String == "begin_text_input" else { return nil }
                inputID = request["input_id"] as! String
                return self.snapshot(id: "shot", layers: [self.textLayer(id: "fresh", text: "")],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            }
            let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.selectDrawTool(.text)
            let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            let editor = try textView("Edit text on canvas", in: controller.root)
            worker.deferRequests = true
            try typeInline("older preview", in: controller)
            // The rail must read the responder's latest string even before its
            // next textDidChange arrives, while the older preview is rendering.
            editor.string = "latest\nΩ🙂"
            let arrow = try button("Arrow (A)", in: controller.root)
            XCTAssertTrue(arrow.isEnabled)
            try press("Arrow (A)", in: controller.root)
            XCTAssertEqual(controller.drawOverlay.shape, .text, "Finish must accept before switching")
            XCTAssertFalse(editor.isHiddenOrHasHiddenAncestor)
            worker.completePending(with: snapshot(id: "shot", layers: [textLayer(id: "fresh", text: "older preview")],
                activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true]))
            XCTAssertEqual(worker.requests.last?["text"] as? String, "latest\nΩ🙂")
            worker.completePending(with: snapshot(id: "shot", layers: [textLayer(id: "fresh", text: "latest\nΩ🙂")],
                activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true]))
            XCTAssertEqual(controller.drawOverlay.shape, .text)
            XCTAssertFalse(editor.isEditable)
            if fail {
                worker.completePendingFailure("finish unavailable")
                XCTAssertEqual(controller.drawOverlay.shape, .text)
                XCTAssertTrue(editor.isEditable && !editor.isHiddenOrHasHiddenAncestor)
                XCTAssertEqual(editor.string, "latest\nΩ🙂")
                XCTAssertTrue(controller.window.firstResponder === editor)
                try finishInlineText(in: controller)
            }
            worker.completePending(with: snapshot(id: "shot", unsaved: true,
                layers: [textLayer(id: "fresh", text: "latest\nΩ🙂")]))
            XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.text, "latest\nΩ🙂")
            XCTAssertTrue(editor.isHiddenOrHasHiddenAncestor)
            XCTAssertEqual(controller.drawOverlay.shape, fail ? .text : .arrow)
            // A failed Finish drops the rail choice; the retried commit selects the text.
            XCTAssertTrue(controller.window.firstResponder
                === (fail ? controller.selectionOverlay as NSView : controller.drawOverlay))
        }
    }

    func testInlineTextFinishReleasesHiddenResponderWithoutStealingClickAwayFocus() throws {
        _ = NSApplication.shared
        for focusElsewhere in [false, true] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
            worker.response = { request in
                guard ["begin_text_input", "update_text_input"].contains(request["operation"] as? String ?? "")
                    else { return nil }
                return self.snapshot(id: "shot",
                    layers: [self.textLayer(id: "fresh", text: request["text"] as? String ?? "")],
                    activeTextInput: ["input_id": request["input_id"] as! String,
                                      "layer_id": "fresh", "is_new": true])
            }
            let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
            let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            let editor = try textView("Edit text on canvas", in: controller.root)
            try typeInline("Revised\nline two", in: controller)
            worker.deferRequests = true
            try finishInlineText(in: controller)
            XCTAssertEqual(worker.requests.last?["operation"] as? String, "finish_text_input")
            worker.completePendingFailure("finish failed")
            XCTAssertTrue(controller.window.firstResponder === editor)
            XCTAssertTrue(editor.isEditable && !editor.isHiddenOrHasHiddenAncestor)
            XCTAssertEqual(editor.string, "Revised\nline two", "failure preserves the editable buffer")

            let count = worker.requests.count
            var nextResponder: NSResponder?
            if focusElsewhere {
                // A real field editor must keep focus when click-away Finish
                // completes; its Undo belongs to the field, not the document.
                let other = NSTextField(string: "Another field")
                other.frame = NSRect(x: 20, y: 20, width: 150, height: 24)
                controller.root.addSubview(other)
                XCTAssertTrue(controller.window.makeFirstResponder(other))
                nextResponder = controller.window.firstResponder
            } else {
                try finishInlineText(in: controller)
            }
            waitUntil { worker.requests.count == count + 1 && controller.state.busy }
            XCTAssertEqual(worker.requests.last?["operation"] as? String, "finish_text_input")
            XCTAssertTrue(controller.drawOverlay.isHidden, "input keeps the canvas inactive until Finish resolves")
            if !focusElsewhere {
                XCTAssertTrue(controller.window.firstResponder === editor,
                              "Escape retains the text responder during the accepted Finish")
            }
            worker.completePending(with: snapshot(id: "shot", unsaved: true,
                layers: [textLayer(id: "fresh", text: "Revised\nline two")]))
            XCTAssertTrue(editor.isHiddenOrHasHiddenAncestor)
            // Committed text switches to Select with the layer selected.
            XCTAssertFalse(controller.selectionOverlay.isHidden, "the canvas must be available before receiving focus")
            XCTAssertEqual(controller.selectionOverlay.selectedLayerID, "fresh")
            let finishedCount = worker.requests.count
            let undo = try keyEvent(window: controller.window, keyCode: 6, characters: "z", modifiers: .command)
            if focusElsewhere {
                XCTAssertTrue(controller.window.firstResponder === nextResponder)
                _ = controller.window.performKeyEquivalent(with: undo)
                XCTAssertEqual(worker.requests.count, finishedCount, "field Undo must remain native")
            } else {
                XCTAssertTrue(controller.window.firstResponder === controller.selectionOverlay)
                XCTAssertTrue(controller.window.performKeyEquivalent(with: undo))
                XCTAssertEqual(worker.requests.count, finishedCount + 1)
                XCTAssertEqual(worker.requests.last?["operation"] as? String, "undo",
                               "the first Undo after Escape must reach document history")
                worker.completePending(with: snapshot(id: "shot", canRedo: true))
            }
        }
    }

    func testCommittedTextSwitchesToSelectWithQuickFormatBar() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let outline: [[String: Double]] = [
                ["x": 20, "y": 120], ["x": 220, "y": 120], ["x": 220, "y": 168], ["x": 20, "y": 168],
            ]
            let fonts = ["sans": "Inter", "mono": "Paper Mono"]
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", fonts: fonts))
            worker.response = { request in
                let operation = request["operation"] as? String ?? ""
                var layer = self.textLayer(id: "fresh", text: "Hello there")
                layer["y"] = 120.0
                let patch = request["patch"] as? [String: Any]
                if let size = patch?["fontSize"] as? Double { layer["fontSize"] = size }
                if let align = patch?["align"] as? String { layer["align"] = align }
                let active: [String: Any]? = ["begin_text_input", "update_text_input"].contains(operation)
                    ? ["input_id": request["input_id"] as! String, "layer_id": "fresh", "is_new": true] : nil
                return self.snapshot(id: "shot", layers: [layer], fonts: fonts, activeTextInput: active,
                                     extra: ["selection_outlines": ["fresh": outline]])
            }
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                                                        worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
            let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            try typeInline("Hello there", in: controller)
            try finishInlineText(in: controller)
            waitUntil { controller.selectionOverlay.selectedLayerID == "fresh" }
            XCTAssertEqual(try segmented("Editor section", in: controller.root).selectedSegment, 1,
                           "committed text switches to Select, ready to drag like a placed shape")
            XCTAssertFalse(controller.selectionOverlay.isHidden)
            XCTAssertTrue(controller.window.firstResponder === controller.selectionOverlay)

            let bar = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorTextQuickBar }.first)
            XCTAssertFalse(bar.isHiddenOrHasHiddenAncestor, "selected text shows its quick format bar")
            XCTAssertEqual(bar.accessibilityLabel(), "Text options")
            let image = controller.presentedImageRect, scale = image.width / 640
            XCTAssertLessThanOrEqual(bar.frame.maxY, image.minY + 120 * scale, "the bar sits above the text")
            XCTAssertEqual(bar.fontSize, 32)
            XCTAssertEqual(bar.font.numberOfItems, fonts.count)
            try render(controller.root, name: "screenshot-editor-text-quick-bar-\(appearance)")

            bar.larger.pressed?()
            waitUntil { bar.fontSize == 36 }
            let resize = try XCTUnwrap(worker.requests.last { $0["operation"] as? String == "edit_text" })
            XCTAssertEqual((resize["patch"] as? [String: Any])?["fontSize"] as? Double, 36,
                           "Larger steps 32 to the next ladder size")
            bar.format.alignButtons[1].button.pressed?()
            waitUntil { bar.format.align == "center" && !controller.state.busy }
            let align = try XCTUnwrap(worker.requests.last { $0["operation"] as? String == "edit_text" })
            XCTAssertEqual((align["patch"] as? [String: Any])?["align"] as? String, "center")
            XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.align, "center",
                           "the document follows the bar")
        }
    }

    func testInlineTextDelayedBeginPreservesSelectionAndMarkedEscapeStaysNative() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        worker.deferRequests = true
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.string = "abcdef"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        editor.setSelectedRange(NSRange(location: 1, length: 3))
        let inputID = try XCTUnwrap(worker.requests.last?["input_id"] as? String)
        worker.completePending(with: snapshot(id: "shot", layers: [textLayer(id: "fresh", text: "")],
            activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true]))
        XCTAssertEqual(editor.selectedRange(), NSRange(location: 1, length: 3),
                       "delayed Begin completion must not reset a live native selection")

        worker.deferRequests = false
        worker.completePending(with: snapshot(id: "shot", layers: [textLayer(id: "fresh", text: "abcdef")],
            activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true]))
        let finishesBeforeMarkedEscape = worker.requests.filter {
            $0["operation"] as? String == "finish_text_input"
        }.count
        editor.setMarkedText("候補", selectedRange: NSRange(location: 2, length: 0),
                             replacementRange: NSRange(location: NSNotFound, length: 0))
        XCTAssertTrue(editor.hasMarkedText())
        editor.keyDown(with: try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}"))
        XCTAssertEqual(worker.requests.filter { $0["operation"] as? String == "finish_text_input" }.count,
                       finishesBeforeMarkedEscape,
                       "Escape belongs to the native input context while marked text is active")
        editor.unmarkText()
        try finishInlineText(in: controller)
    }

    func testInlineTextQuitDrainsAcceptedFinishWithoutSendingAStaleToken() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        var inputID = ""
        worker.response = { request in
            switch request["operation"] as? String {
            case "begin_text_input":
                inputID = request["input_id"] as! String
                return self.snapshot(id: "shot", layers: [self.textLayer(id: "fresh", text: "")],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            case "update_text_input":
                return self.snapshot(id: "shot",
                    layers: [self.textLayer(id: "fresh", text: request["text"] as! String)],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            default: return nil
            }
        }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.string = "accepted before quit"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        worker.deferRequests = true
        try finishInlineText(in: controller)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "finish_text_input")

        let finished = expectation(description: "drain accepted text Finish before Quit")
        controller.prepareForTermination { accepted in XCTAssertTrue(accepted); finished.fulfill() }
        XCTAssertTrue(worker.terminationTextInputs.isEmpty, "do not retire ahead of the Finish callback")
        worker.completePending(with: snapshot(id: "shot", unsaved: true,
            layers: [textLayer(id: "fresh", text: "accepted before quit")]))
        wait(for: [finished], timeout: 5)
        XCTAssertNil(worker.terminationTextInputs.last!,
                     "termination does not replay the now-consumed token")
        XCTAssertNil(controller.state.snapshot)
    }

    func testInlineTextCloseFailureRestoresHiddenWindowAndTypedBuffer() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [captureLayer("shot")]))
        worker.response = { request in
            guard ["begin_text_input", "update_text_input"].contains(request["operation"] as? String ?? "")
                else { return nil }
            return self.snapshot(id: "shot",
                layers: [self.captureLayer("shot"), self.textLayer(id: "fresh", text: request["text"] as? String ?? "")],
                activeTextInput: ["input_id": request["input_id"] as! String,
                                  "layer_id": "fresh", "is_new": true])
        }
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        var presence: [Set<String>] = []
        controller.presenceChanged = { presence.append($0) }
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        controller.selectDrawTool(.text)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        try typeInline("recoverable\nΩ🙂", in: controller)
        let editor = try textView("Edit text on canvas", in: controller.root)
        worker.deferRequests = true
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        waitUntil { !controller.window.isVisible }
        XCTAssertFalse(editor.isEditable)
        worker.completePendingFailure("finish unavailable")
        XCTAssertTrue(controller.window.isVisible)
        XCTAssertTrue(editor.isEditable && !editor.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(editor.string, "recoverable\nΩ🙂")
        XCTAssertTrue(controller.window.firstResponder === editor)
        XCTAssertEqual(worker.closeCount, 0)
        XCTAssertEqual(controller.state.artifactID, "shot")
        XCTAssertEqual(presence, [["shot"], [], ["shot"]], "failed text Finish restores mini-preview presence")
        try render(controller.root, name: "screenshot-editor-close-text-recovered-dark")
        worker.deferRequests = false
        worker.response = { _ in self.snapshot(id: "shot", unsaved: true,
            layers: [self.captureLayer("shot"), self.textLayer(id: "fresh", text: "recoverable\nΩ🙂")]) }
        var order: [String] = []
        worker.onAutosave = { order.append("draft") }
        worker.onClose = { order.append("close") }
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        XCTAssertEqual(worker.closeCount, 1, "the recovered buffer can finish and close on retry")
        // The open label is committed, then the draft is flushed before the
        // session closes, so closing never drops the label being typed.
        let finish = try XCTUnwrap(worker.requests.last {
            $0["operation"] as? String == "finish_text_input" })
        XCTAssertEqual(finish["commit"] as? Bool, true)
        XCTAssertEqual(order, ["draft", "close"])
        XCTAssertEqual(presence, [["shot"], [], ["shot"], []])
    }

    func testQuitBarrierLeavesMainQueueResponsiveAndRejectsLateFocusFinish() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        worker.response = { request in
            guard request["operation"] as? String == "begin_text_input" else { return nil }
            return self.snapshot(id: "shot", layers: [self.textLayer(id: "fresh", text: "")],
                activeTextInput: ["input_id": request["input_id"] as! String,
                                  "layer_id": "fresh", "is_new": true])
        }
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        controller.selectDrawTool(.text)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.string = "latest local buffer"
        let gate = DispatchSemaphore(value: 0)
        defer { gate.signal() }
        worker.terminationGate = gate
        worker.terminationResult = .failure(AppBridgeError.backend("final draft unavailable"))
        let started = expectation(description: "worker barrier started off-main")
        worker.onTermination = { XCTAssertFalse(Thread.isMainThread); started.fulfill() }
        let finished = expectation(description: "failed barrier restores input")
        controller.prepareForTermination { accepted in XCTAssertFalse(accepted); finished.fulfill() }
        wait(for: [started], timeout: 5)
        XCTAssertTrue(controller.state.busy)
        let count = worker.requests.count
        controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification,
                                                   object: controller.window))
        XCTAssertEqual(worker.requests.count, count, "no Finish may enqueue behind the final barrier")
        let responsive = expectation(description: "main queue executes while barrier is blocked")
        DispatchQueue.main.async { responsive.fulfill() }
        wait(for: [responsive], timeout: 2)
        gate.signal()
        wait(for: [finished], timeout: 5)
        XCTAssertFalse(controller.state.busy)
        XCTAssertTrue(editor.isEditable)
        XCTAssertEqual(editor.string, "latest local buffer")
    }

    func testInlineTextBeginFailureRetainsLocalBufferRetriesAndDiscardsBlank() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        worker.deferRequests = true
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.string = "typed while Begin renders\nΩ🙂"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        XCTAssertEqual(worker.requests.count, 1)
        XCTAssertTrue(editor.isEditable)

        worker.completePendingFailure("font preview unavailable")
        XCTAssertEqual(editor.string, "typed while Begin renders\nΩ🙂")
        XCTAssertFalse(editor.isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("Press Escape to retry") })
        // Shipping has no Cancel: Escape retries Begin for the typed buffer…
        try finishInlineText(in: controller)
        XCTAssertEqual(worker.requests.count, 2)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "begin_text_input")
        worker.completePendingFailure("font preview still unavailable")
        XCTAssertFalse(editor.isHiddenOrHasHiddenAncestor)
        // …and clearing the box then finishing discards it.
        try typeInline("", in: controller)
        try press("Arrow (A)", in: controller.root)
        XCTAssertTrue(editor.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(controller.drawOverlay.shape, .arrow, "blank failed Begin still honors one rail click")
        XCTAssertEqual(worker.requests.count, 2, "discarding a rejected Begin needs no stale shared token")
        XCTAssertFalse(controller.state.snapshot?.unsavedChanges ?? true)
    }

    func testInlineTextBlankFinishPreservesOutputAndTerminationFailureRetainsLatestBuffer() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        var inputID = ""
        worker.response = { request in
            switch request["operation"] as? String {
            case "begin_text_input":
                inputID = request["input_id"] as! String
                return self.snapshot(id: "shot", layers: [self.textLayer(id: "fresh", text: "")],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            case "update_text_input":
                return self.snapshot(id: "shot",
                    layers: [self.textLayer(id: "fresh", text: request["text"] as! String)],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            case "finish_text_input": return self.snapshot(id: "shot")
            default: return nil
            }
        }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 2; _ = sections.sendAction(sections.action, to: sections.target)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.string = "latest\n🙂"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        worker.terminationResult = .failure(AppBridgeError.backend("disk unavailable"))
        XCTAssertFalse(controller.prepareForTermination())
        XCTAssertEqual(worker.terminationTextInputs.last!,
                       EditorTerminationTextInput(inputID: inputID, text: "latest\n🙂", commit: true))
        XCTAssertFalse(editor.isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(controller.window.firstResponder === editor)

        // Shipping discards a label cleared before it commits.
        try typeInline("", in: controller)
        try finishInlineText(in: controller)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "finish_text_input")
        XCTAssertEqual(worker.requests.last?["commit"] as? Bool, true)
        waitUntil(timeout: 3) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertFalse(controller.compareView.isHidden,
                       "finishing restores committed pixels and the comparison comes back")
        XCTAssertFalse(controller.state.snapshot?.unsavedChanges ?? true,
                       "blank new composition never enters committed state")
    }

    func testInlineTextTerminationAcceptsFinishedInputWhenDraftSaveFailsThenRetriesPersistence() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        var inputID = ""
        worker.response = { request in
            guard request["operation"] as? String == "begin_text_input" else { return nil }
            inputID = request["input_id"] as! String
            return self.snapshot(id: "shot", layers: [self.textLayer(id: "fresh", text: "")],
                activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
        }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.string = "accepted before disk failure"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))

        let accepted = snapshot(id: "shot", unsaved: true,
            layers: [textLayer(id: "fresh", text: "accepted before disk failure")])
        worker.terminationResult = .failure(EditorTerminationFailure(
            cause: AppBridgeError.backend("disk unavailable"),
            acceptedPresentation: EditorPresentation(snapshot: accepted,
                image: CGImage.fixture(width: Int(accepted.width), height: Int(accepted.height)))))
        XCTAssertFalse(controller.prepareForTermination())
        XCTAssertEqual(worker.terminationTextInputs.last!,
                       EditorTerminationTextInput(inputID: inputID,
                           text: "accepted before disk failure", commit: true))
        XCTAssertTrue(editor.isHiddenOrHasHiddenAncestor,
                      "the accepted Finish consumes the shared token despite later persistence failure")
        XCTAssertNil(controller.state.snapshot?.activeTextInput)
        XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.text,
                       "accepted before disk failure")

        worker.terminationResult = .success(())
        XCTAssertTrue(controller.prepareForTermination())
        XCTAssertNil(worker.terminationTextInputs.last!,
                     "retry saves the accepted state without reusing the consumed input token")
    }

    func testInlineTextRenderedNormalMinimumAndFailureStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            var inputID = ""
            worker.response = { request in
                guard request["operation"] as? String == "begin_text_input" else { return nil }
                inputID = request["input_id"] as! String
                return self.snapshot(id: "shot", layers: [self.textLayer(id: "fresh", text: "")],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
            let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            let editor = try textView("Edit text on canvas", in: controller.root)
            let frame = try XCTUnwrap(editor.superview as? EditorInlineTextFrame,
                                      "the text box sits on the canvas, not in a panel")
            XCTAssertFalse(descendants(in: controller.root).contains {
                ($0 as? CaptureButton)?.title == "Done" || ($0 as? CaptureButton)?.title == "Cancel"
            }, "shipping commits on click-away and Escape; there are no Done/Cancel buttons")
            editor.string = "Native multiline\nΩ and 日本語"
            try render(controller.root, name: "screenshot-editor-inline-text-normal-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            controller.root.layoutSubtreeIfNeeded()
            XCTAssertTrue(controller.presentedImageRect.intersects(frame.frame))
            // Shipping's 48 × 28 minimum, plus the outline outset on each side.
            XCTAssertGreaterThanOrEqual(frame.frame.width, 48 + 2 * frame.outset)
            XCTAssertGreaterThanOrEqual(frame.frame.height, 28 + 2 * frame.outset)
            XCTAssertEqual(frame.frameCenterRotation, 0)
            try render(controller.root, name: "screenshot-editor-inline-text-minimum-\(appearance)")
            worker.failOperation = "update_text_input"
            controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
            XCTAssertFalse(editor.isHiddenOrHasHiddenAncestor)
            try render(controller.root, name: "screenshot-editor-inline-text-error-\(appearance)")
        }
    }

    func testInlineTextFramesStayFiniteAndFocusedWhenPreviewMovesOffscreen() throws {
        _ = NSApplication.shared
        for (width, height) in [(640.0, 360.0), (1.0, 2_000.0)] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", width: width, height: height))
            var inputID = ""
            worker.response = { request in
                guard request["operation"] as? String == "begin_text_input" else { return nil }
                inputID = request["input_id"] as! String
                return self.snapshot(id: "shot", width: width, height: height,
                    layers: [self.textLayer(id: "fresh", text: "")],
                    activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
            }
            let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                        worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
            let point = NSPoint(x: controller.presentedImageRect.midX,
                                y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            let editor = try textView("Edit text on canvas", in: controller.root)
            let frame = try XCTUnwrap(editor.superview as? EditorInlineTextFrame)
            let viewport = try XCTUnwrap(descendants(in: controller.root)
                .compactMap { $0 as? EditorViewportGestureView }
                .first { $0.accessibilityLabel() == "Screenshot viewport" })
            func finite(_ rect: NSRect) -> Bool {
                [rect.minX, rect.minY, rect.width, rect.height].allSatisfy(\.isFinite)
            }

            viewport.onViewportZoom?(8, NSPoint(x: viewport.bounds.midX, y: viewport.bounds.midY))
            viewport.onViewportPan?(NSPoint(x: viewport.bounds.width * 20,
                                            y: -viewport.bounds.height * 20))
            XCTAssertFalse(controller.presentedImageRect.intersects(viewport.bounds),
                           "the regression requires the shared preview to be wholly offscreen")
            // Like shipping's textarea, the box moves with the canvas; its
            // frames stay finite and it keeps focus while offscreen.
            for view in [frame, editor] as [NSView] {
                XCTAssertTrue(finite(view.frame))
                XCTAssertFalse(view.frame.isNull)
            }
            XCTAssertGreaterThanOrEqual(editor.frame.width, 1)
            XCTAssertTrue(controller.window.firstResponder === editor)

            editor.string = "retained while preview is offscreen"
            worker.deferRequests = true
            controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
            try finishInlineText(in: controller)
            worker.completePending(with: snapshot(id: "shot", width: width, height: height,
                layers: [textLayer(id: "fresh", text: editor.string)],
                activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true]))
            XCTAssertEqual(worker.requests.last?["operation"] as? String, "finish_text_input")
            viewport.onViewportPan?(NSPoint(x: -viewport.bounds.width * 40,
                                            y: viewport.bounds.height * 40))
            for view in [frame, editor] as [NSView] {
                XCTAssertTrue(finite(view.frame), "accepted Finish retains finite UI until its callback resolves")
            }
            XCTAssertFalse(editor.isEditable)
        }
    }

    func testExternalArtifactSwitchRefusesPendingAndInlineTextAndAutosavesAcceptedEdits() throws {
        _ = NSApplication.shared
        let original = textLayer(id: "copy", text: "accepted")
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let staged = try textView("Text content", in: controller.root)
        worker.deferRequests = true
        staged.string = "pending, not in the document"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: staged))
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "edit_text", "text applies live")
        var accepted: Bool?
        controller.present(artifact: artifact(id: "other"), historyRoot: "/native/History", completion: {
            accepted = $0
        })
        XCTAssertEqual(accepted, false, "an in-flight text edit refuses another capture")
        XCTAssertEqual(worker.openArtifactIDs, ["shot"])
        XCTAssertEqual(controller.state.artifactID, "shot")
        XCTAssertEqual(staged.string, "pending, not in the document")
        worker.completePending(with: snapshot(id: "shot", unsaved: true,
            layers: [textLayer(id: "copy", text: "pending, not in the document")]))
        worker.deferRequests = false
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History", completion: {
            accepted = $0
        })
        XCTAssertEqual(accepted, true, "same-ID focus keeps the edited text")
        XCTAssertEqual(staged.string, "pending, not in the document")
        XCTAssertEqual(worker.openArtifactIDs, ["shot"], "same-ID focus does not reload")
        XCTAssertEqual(worker.autosaves, 0)
        // As in shipping, accepted edits autosave before another capture opens.
        // The fake opens whatever `snapshot` holds, so it must be the new capture.
        worker.snapshot = snapshot(id: "other")
        accepted = nil
        controller.present(artifact: artifact(id: "other"), historyRoot: "/native/History", completion: {
            accepted = $0
        })
        XCTAssertEqual(accepted, true, "an accepted, unsaved edit no longer blocks another capture")
        XCTAssertEqual(worker.autosaves, 1, "the replaced capture's edit is written to its draft first")
        XCTAssertEqual(worker.openArtifactIDs, ["shot", "other"])

        let inlineWorker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let inline = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: inlineWorker)
        defer { inline.window.orderOut(nil) }
        inlineWorker.response = { request in
            guard request["operation"] as? String == "begin_text_input" else { return nil }
            return self.snapshot(id: "shot", layers: [self.textLayer(id: "new", text: "")],
                activeTextInput: ["input_id": request["input_id"] as! String,
                                  "layer_id": "new", "is_new": true])
        }
        inline.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: inline.root)
        let tool = DrawToolChoice(inline)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let point = NSPoint(x: inline.presentedImageRect.midX, y: inline.presentedImageRect.midY)
        inline.drawOverlay.begin(at: point); inline.drawOverlay.end(at: point)
        let input = try textView("Edit text on canvas", in: inline.root)
        input.string = "in-progress input"
        inline.present(artifact: artifact(id: "other"), historyRoot: "/native/History", completion: {
            accepted = $0
        })
        XCTAssertEqual(accepted, false)
        XCTAssertEqual(inlineWorker.openArtifactIDs, ["shot"])
        XCTAssertEqual(inline.state.artifactID, "shot")
        XCTAssertEqual(input.string, "in-progress input")
    }

    func testTextEditsApplyLiveKeepRejectedTypingAndUnsupportedFamily() throws {
        _ = NSApplication.shared
        var original = textLayer(id: "copy", text: "accepted", family: "draft-custom")
        original["locked"] = true
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let family = try popup("Text font", in: controller.root)
        XCTAssertEqual(family.titleOfSelectedItem, "Saved font: draft-custom")
        XCTAssertFalse(family.isEnabled)
        let editor = try textView("Text content", in: controller.root)
        XCTAssertTrue(editor.isEditable, "locking prevents movement, not property edits")
        worker.failOperation = "edit_text"; worker.failureMessage = "missing glyph"
        editor.string = "pending\nsecond line"
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        XCTAssertEqual(editor.string, "pending\nsecond line", "a rejected live edit keeps multiline input")
        XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.text, "accepted")
        let patch = try XCTUnwrap(worker.requests.last?["patch"] as? [String: Any])
        XCTAssertEqual(Set(patch.keys), ["text"], "unchanged typography must not refit or replace the saved font")
        XCTAssertEqual(worker.liveKeys.last, "text:copy:content")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("missing glyph") })

        worker.failOperation = nil
        worker.response = { request in
            guard request["operation"] as? String == "edit_text",
                  let text = (request["patch"] as? [String: Any])?["text"] as? String else { return nil }
            return self.snapshot(id: "shot", unsaved: true,
                                 layers: [self.textLayer(id: "copy", text: text, family: "draft-custom")])
        }
        for typed in ["a", "ap", "applied"] {
            editor.string = typed
            controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
        }
        XCTAssertEqual(controller.state.snapshot?.layers.first?.id, "copy")
        XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.text, "applied")
        XCTAssertEqual(Array(worker.liveKeys.suffix(3)), Array(repeating: "text:copy:content", count: 3),
                       "one typing burst shares an undo key")
        XCTAssertEqual(editor.string, "applied")
    }

    func testTextFontMenuUsesSharedLabelsAndStyleMenusShowPreviewChips() throws {
        _ = NSApplication.shared
        let families = ["sans": "Liberation Sans", "serif": "Liberation Serif",
                        "mono": "Liberation Mono", "rounded": "Nunito"]
        // Shared Rust orders and labels the font menu (`editor_text::font_family_options`).
        let options = [["key": "sans", "label": "Sans serif"], ["key": "serif", "label": "Serif"],
                       ["key": "mono", "label": "Monospace"], ["key": "rounded", "label": "Nunito"],
                       ["key": "missing", "label": "Not pinned"]]
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot",
            layers: [textLayer(id: "copy", text: "accepted", family: "serif")],
            fonts: families, fontOptions: options))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        XCTAssertEqual(controller.state.snapshot?.fontFamilyOptions.map(\.key), ["sans", "serif", "mono", "rounded"],
                       "rows for fonts the draft does not pin are dropped")
        try showLayers(in: controller.root)
        let family = try popup("Text font", in: controller.root)
        XCTAssertEqual(family.itemTitles, ["Sans serif", "Serif", "Monospace", "Nunito"])
        XCTAssertEqual(family.titleOfSelectedItem, "Serif")
        XCTAssertFalse(family.itemTitles.contains { $0.hasPrefix("Liberation") || $0 == "Rounded" })
        let styles = try popup("Text style preset", in: controller.root)
        XCTAssertEqual(styles.itemTitles, ["Standard", "Rounded", "Outlined", "Mono", "Box",
                                           "Mono Box", "Rounded Box"])
        XCTAssertEqual(styles.titleOfSelectedItem, "Standard",
                       "like shipping's TextStylePicker, the trigger shows the layer's treatment")
        XCTAssertTrue(styles is ClosurePopUpButton, "a token select, not a stock pop-up")
        for item in styles.itemArray {
            XCTAssertEqual(item.image?.size, TextStyleChip.size, item.title)
            XCTAssertEqual(item.image?.accessibilityDescription, item.title)
        }
        let tool = DrawToolChoice(controller)
        tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
        let fresh = try popup("New text style", in: controller.root)
        XCTAssertEqual(fresh.titleOfSelectedItem, "Rounded Box")
        XCTAssertNil(fresh.item(at: 0)?.image, "Plain has no shipping chip")
        XCTAssertTrue(fresh.itemArray.dropFirst().allSatisfy { $0.image?.size == TextStyleChip.size })
        try render(controller.root, name: "screenshot-editor-text-style-chips")
    }

    func testTextFamilyChangesApplyLiveAndUseOnlySessionFonts() throws {
        _ = NSApplication.shared
        let families = ["sans": "Liberation Sans", "serif": "Liberation Serif", "mono": "Liberation Mono"]
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot",
            layers: [textLayer(id: "copy", text: "accepted")], fonts: families))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let family = try popup("Text font", in: controller.root)
        XCTAssertEqual(family.itemTitles, ["Liberation Mono", "Liberation Sans", "Liberation Serif"])
        XCTAssertEqual(family.titleOfSelectedItem, "Liberation Sans")
        worker.failOperation = "edit_text"
        family.selectItem(withTitle: "Liberation Serif")
        _ = family.sendAction(family.action, to: family.target)
        XCTAssertEqual(family.titleOfSelectedItem, "Liberation Serif", "a rejected family keeps the choice")
        XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.fontFamily, "sans")
        let patch = try XCTUnwrap(worker.requests.last?["patch"] as? [String: String])
        XCTAssertEqual(patch, ["fontFamily": "serif"])
        XCTAssertTrue(worker.liveKeys.last?.hasPrefix("text:once:") == true, "a menu choice is its own undo step")
        worker.failOperation = nil
        worker.deferRequests = true
        family.selectItem(withTitle: "Liberation Mono")
        _ = family.sendAction(family.action, to: family.target)
        XCTAssertTrue(family.isEnabled, "live text controls stay editable while an edit applies")
        worker.completePending(with: snapshot(id: "shot", unsaved: true,
            layers: [textLayer(id: "copy", text: "accepted", family: "mono")], fonts: families))
        XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.fontFamily, "mono")
        XCTAssertEqual(family.titleOfSelectedItem, "Liberation Mono")
        XCTAssertTrue(family.isEnabled)

        let pinned = FakeEditorWorker(snapshot: snapshot(id: "pinned",
            layers: [textLayer(id: "copy", text: "old")], fonts: ["sans": "Liberation Sans"]))
        let old = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: pinned)
        defer { old.window.orderOut(nil) }
        old.present(artifact: artifact(id: "pinned"), historyRoot: "/native/History")
        try showLayers(in: old.root)
        let oldFamily = try popup("Text font", in: old.root)
        XCTAssertEqual(oldFamily.itemTitles, ["Liberation Sans"])
        XCTAssertFalse(oldFamily.isEnabled, "host defaults must not expand a saved font set")
    }

    func testNamedTextStylesApplyLiveAndPreserveCustomValues() throws {
        _ = NSApplication.shared
        let fonts = ["sans": "Liberation Sans", "serif": "Liberation Serif", "mono": "Liberation Mono"]
        var original = textLayer(id: "copy", text: "keep this", family: "serif")
        original["background"] = "#abcdef"; original["roundedBackground"] = true
        original["dropShadow"] = true; original["bold"] = true; original["align"] = "right"
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original], fonts: fonts))
        worker.failOperation = "edit_text"
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let picker = try popup("Text style preset", in: controller.root)
        XCTAssertEqual(picker.itemTitles, ["Standard", "Outlined", "Mono", "Box", "Mono Box"])
        func choose(_ name: String) {
            picker.selectItem(withTitle: name); _ = picker.sendAction(picker.action, to: picker.target)
        }
        choose("Mono Box")
        XCTAssertEqual(worker.requests.last?["patch"] as? NSDictionary,
                       ["fontFamily": "mono", "roundedBackground": false] as NSDictionary,
                       "a named style applies at once and keeps the custom plate color")
        XCTAssertEqual(try swatchRow("Background color", in: controller.root).selectedHex, "#abcdef")
        XCTAssertEqual(try popup("Text font", in: controller.root).titleOfSelectedItem, "Liberation Mono",
                       "a rejected style keeps the chosen values")
        choose("Outlined")
        XCTAssertEqual(worker.requests.last?["patch"] as? NSDictionary,
                       ["fontFamily": "sans", "background": NSNull(), "outlined": true,
                        "roundedBackground": false] as NSDictionary)
        choose("Box")
        XCTAssertEqual(try swatchRow("Background color", in: controller.root).selectedHex, "#111318")
        XCTAssertEqual(worker.requests.count, 3, "each style choice is one live edit")
    }

    func testExplicitSelectedTextStyleCarriesOnlyPresetToFutureCreation() throws {
        _ = NSApplication.shared
        let fonts = ["sans": "Liberation Sans", "serif": "Liberation Serif", "rounded": "Nunito"]
        var original = textLayer(id: "selected", text: "Existing")
        original["blendMode"] = "source-over" // Rust hit testing requires a complete document layer.
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", initialTextSize: 39,
                layers: [original], fonts: fonts))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showLayers(in: controller.root)
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(withTitle: "Text"); _ = tool.sendAction(tool.action, to: tool.target)
            let future = try popup("New text style", in: controller.root)
            let futureSize = try field("New text size", in: controller.root)
            let futureColor = try swatchRow("Color", in: controller.root)
            try showLayers(in: controller.root)
            let selected = try popup("Text style preset", in: controller.root)
            let selectedSize = try field("Text size", in: controller.root)
            let selectedColor = try swatchRow("Text color", in: controller.root)
            let family = try popup("Text font", in: controller.root)
            XCTAssertEqual(future.titleOfSelectedItem, "Rounded Box",
                           "merely selecting a Standard-styled label must not carry its style")
            XCTAssertEqual(futureSize.stringValue, "39")
            XCTAssertEqual(futureColor.selectedHex, "#ff3b5c")
            func choose(_ name: String) {
                selected.selectItem(withTitle: name)
                _ = selected.sendAction(selected.action, to: selected.target)
            }

            choose("Standard")
            XCTAssertEqual(future.titleOfSelectedItem, "Standard",
                           "an explicit same-label choice still changes the future style")
            XCTAssertTrue(worker.requests.isEmpty, "an unchanged label sends no edit")
            selectedSize.stringValue = "71"; selectedColor.selectedHex = "#2d9cff"
            family.selectItem(withTitle: "Liberation Serif")
            XCTAssertEqual(future.titleOfSelectedItem, "Standard")
            XCTAssertEqual(futureSize.stringValue, "39")
            XCTAssertEqual(futureColor.selectedHex, "#ff3b5c")
            choose("Box")
            XCTAssertEqual(future.titleOfSelectedItem, "Box")
            XCTAssertEqual(selectedSize.stringValue, "71")
            XCTAssertEqual(selectedColor.selectedHex, "#2d9cff")
            controller.selectDrawTool(.text)
            controller.window.setContentSize(NSSize(width: 1200, height: 820))
            try render(controller.root, name: "screenshot-editor-future-text-style-normal-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            let scroll = try XCTUnwrap(future.enclosingScrollView)
            // The Properties area below Layers scrolls to each carried value.
            // Shipping's Text section has no Color row: new text takes the
            // drawing Color, which keeps its value while hidden.
            XCTAssertEqual(futureColor.selectedHex, "#ff3b5c")
            for control in [future, futureSize] as [NSView] {
                XCTAssertFalse(control.isHiddenOrHasHiddenAncestor)
                control.scrollToVisible(control.bounds)
                controller.root.layoutSubtreeIfNeeded()
                XCTAssertTrue(scroll.contentView.bounds.contains(control.convert(control.bounds, to: scroll.contentView)),
                              "carried style, size and color must each be reachable at minimum size")
            }
            try render(controller.root, name: "screenshot-editor-future-text-style-minimum-\(appearance)")

            XCTAssertEqual(worker.requests.last?["operation"] as? String, "edit_text",
                           "choosing a selected-label style applies it live")

            // Style choices apply live, so the accepting fake must be in place
            // before Outlined is chosen.
            worker.failOperation = nil
            worker.response = { request in
                switch request["operation"] as? String {
                case "edit_text":
                    var accepted = original; accepted["outlined"] = true
                    return self.snapshot(id: "shot", unsaved: true, initialTextSize: 39,
                        layers: [accepted], fonts: fonts)
                case "undo":
                    return self.snapshot(id: "shot", initialTextSize: 39,
                        layers: [original], fonts: fonts)
                case "begin_text_input":
                    let inputID = request["input_id"] as! String
                    return self.snapshot(id: "shot", initialTextSize: 39,
                        layers: [original, self.textLayer(id: "new", text: "")], fonts: fonts,
                        activeTextInput: ["input_id": inputID, "layer_id": "new", "is_new": true])
                default: return nil
                }
            }
            try showLayers(in: controller.root)
            choose("Outlined")
            XCTAssertEqual((worker.requests.last?["patch"] as? [String: Any])?["outlined"] as? Bool, true,
                           "fake accepted Outlined style must match the requested edit")
            XCTAssertTrue(controller.state.snapshot?.layers.first?.textStyle?.outlined == true)
            XCTAssertEqual(future.titleOfSelectedItem, "Outlined", "accepted edit must not reset future style")
            try press("Undo", in: controller.root)
            XCTAssertEqual(future.titleOfSelectedItem, "Outlined", "undo must not restore prior creation defaults")

            controller.selectDrawTool(.text)
            let overlay = controller.drawOverlay
            XCTAssertTrue(overlay.drawingEnabled)
            XCTAssertEqual(overlay.shape, .text)
            let visible = overlay.bounds.intersection(overlay.presentedImageRect)
            let point = NSPoint(x: visible.minX + visible.width * 0.75, y: visible.midY)
            XCTAssertTrue(overlay.bounds.contains(point))
            XCTAssertTrue(overlay.presentedImageRect.contains(point))
            XCTAssertNil(try NativeEditorHitTesting.hit(
                documentJSON: XCTUnwrap(controller.state.snapshot).documentJSON,
                point: overlay.canvasPoint(for: point), tolerance: 0),
                "blank-point hit testing must decode the fake document before creating new text")
            overlay.begin(at: point)
            XCTAssertNotNil(overlay.startPoint)
            overlay.end(at: point)
            let begin = try XCTUnwrap(worker.requests.last)
            XCTAssertEqual(begin["operation"] as? String, "begin_text_input")
            let create = try XCTUnwrap((begin["target"] as? [String: Any])?["create"] as? [String: Any])
            XCTAssertEqual(create["stylePreset"] as? String, "outlined")
            XCTAssertEqual(create["fontSize"] as? Double, 39)
            XCTAssertEqual(create["color"] as? String, "#ff3b5c")
            XCTAssertNil(create["bold"], "selected-label traits do not carry into new text")
            XCTAssertEqual(controller.state.snapshot?.activeTextInput?.layerID, "new")
        }
    }

    func testExplicitCreationPresetWinsAfterSelectedStyleAndNewEditorResets() throws {
        _ = NSApplication.shared
        let fonts = ["sans": "Liberation Sans", "rounded": "Nunito"]
        let original = textLayer(id: "selected", text: "Existing")
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original], fonts: fonts))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let future = try popup("New text style", in: controller.root)
        let selected = try popup("Text style preset", in: controller.root)
        selected.selectItem(withTitle: "Box"); _ = selected.sendAction(selected.action, to: selected.target)
        XCTAssertEqual(future.titleOfSelectedItem, "Box")
        controller.selectDrawTool(.text)
        future.selectItem(withTitle: "Plain")
        XCTAssertEqual(future.titleOfSelectedItem, "Plain")
        XCTAssertEqual(worker.requests.map { $0["operation"] as? String }, ["edit_text"],
                       "only the selected label's live style edit reached the worker")

        let freshWorker = FakeEditorWorker(snapshot: snapshot(id: "fresh", fonts: fonts))
        let fresh = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: freshWorker)
        defer { fresh.window.orderOut(nil) }
        fresh.present(artifact: artifact(id: "fresh"), historyRoot: "/native/History")
        XCTAssertEqual(try popup("New text style", in: fresh.root).titleOfSelectedItem, "Rounded Box")
    }

    func testTextFormatButtonsAndColorSwatchesApplyLive() throws {
        _ = NSApplication.shared
        var original = textLayer(id: "copy", text: "accepted")
        original["background"] = "#111318"
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.window.setContentSize(NSSize(width: 1000, height: 600))
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let format = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? EditorTextFormatButtons }
            .first { !($0.superview is EditorTextQuickBar) })
        // Shipping `.screenshot-format-buttons`: B, I, then three alignment icons.
        XCTAssertEqual([format.boldButton, format.italicButton].map { $0.accessibilityLabel() ?? "" }, ["Bold", "Italic"])
        XCTAssertEqual(format.alignButtons.map { $0.button.accessibilityLabel() ?? "" },
                       ["Align left", "Align center", "Align right"])
        XCTAssertEqual(format.alignButtons.map { $0.button.glyph },
                       [.icon("align-left"), .icon("align-center"), .icon("align-right")])
        XCTAssertTrue(format.alignButtons[0].button.active)
        XCTAssertFalse(format.boldButton.active)
        let widths = ([format.boldButton, format.italicButton] + format.alignButtons.map(\.button)).map(\.frame.width)
        XCTAssertEqual(Set(widths.map { Int($0.rounded()) }).count, 1, "five equal columns")
        XCTAssertEqual(format.frame.height, 32)
        worker.failOperation = "edit_text"
        format.boldButton.performClick(nil)
        XCTAssertEqual(worker.requests.last?["patch"] as? [String: Bool], ["bold": true])
        XCTAssertTrue(format.boldButton.active, "a rejected edit keeps the staged trait")
        format.alignButtons[2].button.performClick(nil)
        XCTAssertEqual((worker.requests.last?["patch"] as? [String: Any])?["align"] as? String, "right")
        XCTAssertTrue(format.alignButtons[2].button.active && !format.alignButtons[0].button.active)
        try swatchButton("Text color: #2d9cff", in: controller.root).performClick(nil)
        XCTAssertEqual((worker.requests.last?["patch"] as? [String: Any])?["color"] as? String, "#2d9cff")
        XCTAssertEqual(worker.liveKeys.last, "text:copy:color", "swatch choices in one field are one undo step")
        let plate = try swatchRow("Background color", in: controller.root)
        XCTAssertFalse(plate.isHiddenOrHasHiddenAncestor, "a plated label shows its Background color swatches")
        XCTAssertEqual(plate.selectedHex, "#111318")
        try swatchButton("Background color: #ffd22e", in: controller.root).performClick(nil)
        XCTAssertEqual((worker.requests.last?["patch"] as? [String: Any])?["background"] as? String, "#ffd22e")
        try render(controller.root, name: "screenshot-editor-text-format-swatches")
    }

    func testInlineTextFrameTurnsClockwiseWithTheLayerInTheFlippedViewport() {
        _ = NSApplication.shared
        let viewport = EditorViewportGestureView(frame: NSRect(x: 0, y: 0, width: 400, height: 400))
        let frame = EditorInlineTextFrame(tokens: Tokens.variants["light-mustard"]!)
        viewport.addSubview(frame)
        frame.frame = NSRect(x: 100, y: 100, width: 200, height: 100)
        // Document rotation is clockwise in y-down space, like the viewport.
        frame.frameCenterRotation = 30
        let corner = frame.convert(NSPoint(x: frame.bounds.maxX, y: frame.bounds.minY), to: viewport)
        let angle = Double.pi / 6
        XCTAssertEqual(Double(corner.x), 200 + 100 * cos(angle) + 50 * sin(angle), accuracy: 0.5)
        XCTAssertEqual(Double(corner.y), 150 + 100 * sin(angle) - 50 * cos(angle), accuracy: 0.5)
    }

    func testInlineTextHeightDoesNotShrinkWhenTypingAfterNewline() throws {
        _ = NSApplication.shared
        for autoWidth in [true, false] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            var inputID = ""
            func layer(text: String) -> [String: Any] {
                var value = self.textLayer(id: "fresh", text: text)
                value["autoWidth"] = autoWidth
                value["align"] = "center"
                value["background"] = "#ff3b5c"
                value["roundedBackground"] = true
                return value
            }
            worker.response = { request in
                switch request["operation"] as? String {
                case "begin_text_input":
                    inputID = request["input_id"] as! String
                    return self.snapshot(id: "shot", layers: [layer(text: "")],
                        activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
                case "update_text_input":
                    let text = request["text"] as? String ?? ""
                    return self.snapshot(id: "shot", layers: [layer(text: text)],
                        activeTextInput: ["input_id": inputID, "layer_id": "fresh", "is_new": true])
                default: return nil
                }
            }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            controller.selectDrawTool(.text)
            let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            let editor = try textView("Edit text on canvas", in: controller.root)
            let frame = try XCTUnwrap(editor.superview as? EditorInlineTextFrame)

            try typeInline("first line\nsecond line", in: controller)
            let twoLines = frame.frame.height
            try typeInline("first line\nsecond line\n", in: controller)
            let afterEnter = frame.frame.height
            try typeInline("first line\nsecond line\ns", in: controller)
            let afterTyping = frame.frame.height
            XCTAssertGreaterThan(afterEnter, twoLines,
                                 "pressing Enter must grow the inline text box for the new line (autoWidth=\(autoWidth))")
            XCTAssertEqual(afterEnter, afterTyping, accuracy: 0.5,
                           "typing on the new line must not shrink the inline text box (autoWidth=\(autoWidth))")

            try typeInline("\n", in: controller)
            let blankAfterEnter = frame.frame.height
            try typeInline("\ns", in: controller)
            let blankAfterTyping = frame.frame.height
            XCTAssertEqual(blankAfterEnter, blankAfterTyping, accuracy: 0.5,
                           "typing after a leading newline must keep the same height (autoWidth=\(autoWidth))")
        }
    }

    func testTextToolClickOutsidePresentedImageBeginsOffCanvasText() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        controller.selectDrawTool(.text)

        let overlay = controller.drawOverlay
        let bounds = overlay.bounds
        let image = overlay.presentedImageRect
        let outside = NSPoint(x: image.midX, y: (bounds.minY + image.minY) / 2)
        XCTAssertTrue(bounds.contains(outside))
        XCTAssertFalse(image.contains(outside))

        // Clicks outside the overlay bounds itself are still ignored.
        let outOfBounds = NSPoint(x: bounds.minX - 10, y: bounds.midY)
        overlay.begin(at: outOfBounds); overlay.end(at: outOfBounds)
        XCTAssertTrue(worker.requests.isEmpty)

        overlay.begin(at: outside); overlay.end(at: outside)
        let request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "begin_text_input")
        let target = try XCTUnwrap(request["target"] as? [String: Any])
        XCTAssertEqual(target["kind"] as? String, "new")
        let create = try XCTUnwrap(target["create"] as? [String: Any])
        let point = try XCTUnwrap(create["point"] as? [String: CGFloat])
        XCTAssertLessThan(try XCTUnwrap(point["y"]), 0,
                          "off-image text click maps into negative document space so the session expands the canvas")
    }

    func testTextShadowAppliesLiveAndOnlyPatchesTheEnabledFlag() throws {
        _ = NSApplication.shared
        let original = textLayer(id: "copy", text: "accepted")
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let shadow = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSButton }
            .first { $0.accessibilityLabel() == "Text drop shadow" })
        XCTAssertEqual(shadow.state, .off, "older drafts omit the enabled flag")
        worker.failOperation = "edit_text"
        shadow.performClick(nil)
        XCTAssertEqual(worker.requests.last?["patch"] as? [String: Bool], ["dropShadow": true],
                       "shipping applies the toggle at once")
        XCTAssertTrue(worker.liveKeys.last?.hasPrefix("text:once:") == true, "each toggle is its own undo step")
        XCTAssertEqual(shadow.state, .on, "a rejected edit keeps the toggle")
        XCTAssertFalse(controller.state.snapshot?.layers.first?.textStyle?.dropShadow ?? true)
        worker.failOperation = nil
        worker.response = { _ in
            var accepted = original; accepted["dropShadow"] = true
            return self.snapshot(id: "shot", unsaved: true, layers: [accepted])
        }
        shadow.performClick(nil)
        XCTAssertEqual(shadow.state, .off)
        XCTAssertEqual(worker.requests.count, 1, "returning to the accepted value sends nothing")
        shadow.performClick(nil)
        XCTAssertEqual(worker.requests.count, 2)
        XCTAssertTrue(controller.state.snapshot?.layers.first?.textStyle?.dropShadow == true)
        XCTAssertEqual(shadow.state, .on)
    }

    func testTextShadowSettingsApplyLivePreservePrecisionAndIgnoreInvalidInput() throws {
        _ = NSApplication.shared
        var original = textLayer(id: "copy", text: "accepted")
        original["dropShadow"] = true
        let resolved: [String: Any] = ["color": "#123456", "opacity": 61.234567,
                                      "blur": 14.96, "offsetX": -2.25, "offsetY": 6.75]
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original],
                                                        textShadows: ["copy": resolved]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        // Shipping `DropShadowFields`: Shadow color swatches, Opacity and Blur
        // sliders, then the X/Y offset NumberInputs, indented to the label.
        let settings = try XCTUnwrap(descendants(in: controller.root).first {
            $0.accessibilityLabel() == "Text shadow settings" })
        XCTAssertEqual(settings.frame.minX, EditorDropShadowFields.indent)
        let y = try field("Text shadow y offset", in: controller.root)
        let blur = try rangeSlider("Text shadow blur", in: controller.root)
        let opacity = try rangeSlider("Text shadow opacity", in: controller.root)
        XCTAssertEqual(try swatchRow("Text shadow color", in: controller.root).selectedHex, "#123456")
        let shadow = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSButton }
            .first { $0.accessibilityLabel() == "Text drop shadow" })
        XCTAssertLessThan(shadow.frame.maxY, settings.frame.minY)
        XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle?.shadowStyle?.opacity, 61.234567)
        XCTAssertEqual(opacity.readout.stringValue, "61%")
        XCTAssertEqual(blur.readout.stringValue, "15 px")
        XCTAssertEqual(y.stringValue, "7", "offsets show shipping's whole pixels")
        XCTAssertTrue(worker.requests.isEmpty, "showing rounded values is not an edit")
        worker.failOperation = "edit_text"
        try commit("-12.75", into: "Text shadow y offset", in: controller.root)
        XCTAssertEqual(worker.requests.last?["patch"] as? NSDictionary,
                       ["dropShadowStyle": ["offsetY": -13.0]] as NSDictionary,
                       "untouched settings keep their authored precision")
        XCTAssertEqual(worker.liveKeys.last, "text:copy:shadow-offsetY", "one field's changes are one undo step")
        XCTAssertEqual(y.stringValue, "-13", "failure retains pending settings")
        let count = worker.requests.count
        try commit("invalid", into: "Text shadow y offset", in: controller.root)
        XCTAssertEqual(worker.requests.count, count, "invalid numbers never enter the worker")
        XCTAssertEqual(y.stringValue, "-13")
        try slide("Text shadow blur", to: 20, in: controller.root)
        XCTAssertEqual(worker.requests.last?["patch"] as? NSDictionary,
                       ["dropShadowStyle": ["offsetY": -13.0, "blur": 20.0]] as NSDictionary)
        XCTAssertEqual(worker.liveKeys.last, "text:copy:shadow-blur")
        worker.failOperation = nil
        shadow.performClick(nil)
        XCTAssertTrue(settings.isHidden)
        XCTAssertEqual(worker.requests.last?["patch"] as? [String: Bool], ["dropShadow": false])
    }

    func testTextShadowNumbersUseTheDisplayedLocale() throws {
        _ = NSApplication.shared
        var original = textLayer(id: "copy", text: "accepted")
        original["dropShadow"] = true
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, numberLocale: Locale(identifier: "fr_FR"))
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        XCTAssertEqual(try rangeSlider("Text shadow blur", in: controller.root).readout.stringValue, "6 px")
        try commit("-7,6", into: "Text shadow x offset", in: controller.root)
        XCTAssertEqual(worker.requests.last?["patch"] as? NSDictionary,
                       ["dropShadowStyle": ["offsetX": -8.0]] as NSDictionary)
        XCTAssertEqual(try field("Text shadow x offset", in: controller.root).stringValue, "-8")
    }

    func testTextBackgroundMatchesShippingAndOutlineIsAStyle() throws {
        _ = NSApplication.shared
        var original = textLayer(id: "copy", text: "accepted")
        original["outlined"] = true
        // Style presets are offered only for pinned font families.
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [original],
            fonts: ["sans": "Liberation Sans"]))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let buttons = descendants(in: controller.root).compactMap { $0 as? NSButton }
        XCTAssertNil(buttons.first { $0.accessibilityLabel() == "Text outline" && !$0.isHiddenOrHasHiddenAncestor },
                     "shipping has no Outline control; the Outlined style sets it")
        XCTAssertEqual(try popup("Text style preset", in: controller.root).titleOfSelectedItem, "Outlined")
        let background = try XCTUnwrap(buttons.first { $0.accessibilityLabel() == "Text background" })
        XCTAssertEqual(background.state, .off)
        worker.failOperation = "edit_text"
        background.performClick(nil)
        XCTAssertEqual(worker.requests.last?["patch"] as? NSDictionary,
                       ["background": "#111318", "outlined": false] as NSDictionary,
                       "a new plate is #111318 and clears the outline, like shipping")
        XCTAssertEqual(background.state, .on, "a rejected edit keeps the staged toggle")
        XCTAssertEqual(try swatchRow("Background color", in: controller.root).selectedHex, "#111318")
    }

    func testTextControlsRenderedAtNormalAndMinimumSizes() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            var label = textLayer(id: "copy", text: "First line\nSecond line", family: "serif")
            label["dropShadow"] = true
            label["outlined"] = true
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true,
                layers: [label],
                fonts: ["sans": "Liberation Sans", "serif": "Liberation Serif", "mono": "Liberation Mono"]))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showLayers(in: controller.root)
            let editor = try textView("Text content", in: controller.root)
            let inputScroll = try XCTUnwrap(editor.enclosingScrollView)
            let properties = try XCTUnwrap(descendants(in: controller.root).first {
                $0.accessibilityLabel() == "Layer properties"
            })
            XCTAssertTrue(inputScroll.isDescendant(of: properties),
                          "selected text edits under Select, below Layers, like shipping")
            XCTAssertFalse(inputScroll.isHiddenOrHasHiddenAncestor)
            XCTAssertNil(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
                .first { $0.title == "Apply" }, "text applies live; there is no staged Apply")
            let last = try field("Text shadow y offset", in: controller.root)
            let scroll = try XCTUnwrap(inputScroll.enclosingScrollView)
            let document = try XCTUnwrap(scroll.documentView)
            let bar = try XCTUnwrap(descendants(in: controller.root).first { $0.accessibilityLabel() == "Export bar" })
            let preset = try popup("Text style preset", in: controller.root)
            let family = try popup("Text font", in: controller.root)
            let size = try field("Text size", in: controller.root)
            controller.window.setContentSize(NSSize(width: 1200, height: 820))
            XCTAssertEqual(properties.frame.maxY, bar.frame.minY,
                           "editor status must not take space from Properties")
            preset.scrollToVisible(preset.bounds)
            try render(controller.root, name: "screenshot-editor-text-normal-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            XCTAssertEqual(properties.frame.maxY, bar.frame.minY)
            for control in [preset, inputScroll, family, size, last] as [NSView] {
                control.scrollToVisible(control.bounds)
                controller.root.layoutSubtreeIfNeeded()
                XCTAssertFalse(control.isHiddenOrHasHiddenAncestor)
                XCTAssertTrue(scroll.contentView.bounds.contains(control.convert(control.bounds, to: scroll.contentView)))
                // NSView.hitTest expects the receiver's superview coordinates.
                let center = control.convert(NSPoint(x: control.bounds.midX, y: control.bounds.midY), to: controller.root.superview)
                let hit = try XCTUnwrap(controller.root.hitTest(center))
                XCTAssertTrue(hit === control || hit.isDescendant(of: control),
                              "\(control.accessibilityLabel() ?? "text control") must receive pointer input after scrolling")
            }
            scroll.contentView.scroll(to: NSPoint(x: 0, y: document.bounds.height - scroll.contentView.bounds.height))
            scroll.reflectScrolledClipView(scroll.contentView)
            controller.root.layoutSubtreeIfNeeded()
            XCTAssertTrue(scroll.contentView.bounds.contains(last.convert(last.bounds, to: scroll.contentView)),
                          "the last text control is reachable at minimum size")
            try render(controller.root, name: "screenshot-editor-text-minimum-\(appearance)")
            worker.failOperation = "edit_text"
            worker.failureMessage = "The supplied fonts cannot shape every glyph. Your accepted pixels and pending text are unchanged."
            editor.string = "Unaccepted text"
            controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
            XCTAssertEqual(editor.string, "Unaccepted text")
            let footer = try field("Export status", in: controller.root)
            XCTAssertTrue(footer.isDescendant(of: bar))
            XCTAssertFalse(footer.isHiddenOrHasHiddenAncestor)
            XCTAssertTrue(footer.stringValue.contains(worker.failureMessage))
            XCTAssertEqual(footer.toolTip, footer.stringValue, "a truncated failure keeps its full explanation")
            // Narrow windows put the notice over Copy image, inside the idle footer.
            XCTAssertLessThanOrEqual(footer.frame.maxY, try copyButton(in: controller.root).frame.minY)
            XCTAssertEqual(bar.frame.height, 77, "a notice never grows the narrow footer")
            XCTAssertEqual(properties.frame.maxY, bar.frame.minY, "failures must not shrink Properties")
            try render(controller.root, name: "screenshot-editor-text-error-minimum-\(appearance)")
            worker.failOperation = nil
            editor.string = "Recovered text"
            controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
            XCTAssertFalse(footer.stringValue.contains(worker.failureMessage), "an accepted retry clears the editor error")
        }
    }

    func testWandUsesViewportMappingAndRejectsDragAndOffCanvasClicks() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(at: 5); _ = tool.sendAction(tool.action, to: tool.target)
        // Shipping Tolerance RangeSlider: the wand's 0–255 distance, stopped at 120.
        let tolerance = try rangeSlider("Color tolerance", in: controller.root)
        XCTAssertEqual(tolerance.value, 36)
        XCTAssertEqual(tolerance.slider.maxValue, 120)
        XCTAssertEqual(tolerance.readout.stringValue, "36")
        XCTAssertEqual(tolerance.titleLabel.stringValue, "Tolerance")
        XCTAssertEqual(tolerance.markLabels.map(\.stringValue), ["0", "36", "80", "120"])
        XCTAssertTrue(labels(in: controller.root).contains("Click a color to remove that area."))
        let contiguous = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSButton }
            .first { $0.accessibilityLabel() == "Wand contiguous only" })
        XCTAssertEqual(contiguous.state, .on)

        let image = controller.presentedImageRect
        let click = NSPoint(x: image.minX + image.width * 0.25,
                            y: image.minY + image.height * 0.75)
        controller.drawOverlay.begin(at: click); controller.drawOverlay.end(at: click)
        let request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "remove_image_background")
        XCTAssertEqual(request["tolerance"] as? Double, 36)
        XCTAssertEqual(request["contiguous"] as? Bool, true)
        let point = try XCTUnwrap(request["point"] as? [String: CGFloat])
        XCTAssertEqual(try XCTUnwrap(point["x"]), 160, accuracy: 0.001)
        XCTAssertEqual(try XCTUnwrap(point["y"]), 270, accuracy: 0.001)

        let count = worker.requests.count
        controller.drawOverlay.begin(at: click)
        controller.drawOverlay.end(at: NSPoint(x: click.x + 12, y: click.y))
        controller.drawOverlay.begin(at: NSPoint(x: image.minX - 1, y: image.midY))
        controller.drawOverlay.end(at: NSPoint(x: image.minX - 1, y: image.midY))
        XCTAssertEqual(worker.requests.count, count)
    }

    func testWandFailurePreservesAcceptedStateAndAllowsRetry() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(at: 5); _ = tool.sendAction(tool.action, to: tool.target)
        let accepted = controller.state.snapshot
        worker.failOperation = "remove_image_background"
        worker.failureMessage = "No matching pixels were found. Try a higher tolerance."
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        XCTAssertEqual(controller.state.snapshot, accepted); XCTAssertFalse(controller.state.busy)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("No matching pixels") })
        worker.failOperation = nil
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        XCTAssertEqual(worker.requests.filter { $0["operation"] as? String == "remove_image_background" }.count, 2)
    }

    func testBackgroundBrushMapsEveryEventIncludesReleaseAndCancelsSafely() {
        _ = NSApplication.shared
        let overlay = EditorDrawOverlay(frame: NSRect(x: 0, y: 0, width: 200, height: 120))
        overlay.canvasSize = NSSize(width: 640, height: 360); overlay.drawingEnabled = true
        overlay.imageRect = { NSRect(x: 20, y: 10, width: 160, height: 90) }
        overlay.shape = .erase
        var strokes: [[NSPoint]] = []
        var previews: [[NSPoint]] = []
        overlay.onPreview = { mode, _, _, points in
            XCTAssertEqual(mode, .erase); previews.append(points)
        }
        overlay.onBackgroundBrush = { mode, points in
            XCTAssertEqual(mode, .erase); strokes.append(points)
        }
        overlay.begin(at: NSPoint(x: 60, y: 77.5))
        overlay.drag(to: NSPoint(x: 190, y: 55)) // outside the image; Rust filters this sample.
        overlay.drag(to: NSPoint(x: 140, y: 32.5))
        XCTAssertTrue(strokes.isEmpty, "preview must not commit before release")
        XCTAssertEqual(previews.map(\.count), [1, 2, 3])
        XCTAssertEqual(previews.last, [NSPoint(x: 160, y: 270), NSPoint(x: 680, y: 180),
                                       NSPoint(x: 480, y: 90)])
        overlay.end(at: NSPoint(x: 100, y: 55))
        XCTAssertEqual(strokes.count, 1)
        XCTAssertEqual(strokes[0], [NSPoint(x: 160, y: 270), NSPoint(x: 680, y: 180),
                                    NSPoint(x: 480, y: 90), NSPoint(x: 320, y: 180)])

        overlay.begin(at: NSPoint(x: 60, y: 77.5)); overlay.end(at: NSPoint(x: 60, y: 77.5))
        XCTAssertEqual(strokes.last, [NSPoint(x: 160, y: 270), NSPoint(x: 160, y: 270)],
                       "shipping stamps both down and release, including stationary soft edges")
        let count = strokes.count
        overlay.begin(at: NSPoint(x: 19, y: 55)); overlay.end(at: NSPoint(x: 100, y: 55))
        overlay.begin(at: NSPoint(x: 60, y: 55)); overlay.cancelGesture()
        overlay.end(at: NSPoint(x: 100, y: 55))
        XCTAssertEqual(strokes.count, count, "off-image starts and cancellation never edit")
    }

    func testBrushRingFollowsShippingHoverRulesAndPaintsPastTheImage() throws {
        _ = NSApplication.shared
        XCTAssertEqual(NativeBrushRing.diameter(size: 28, scale: 0.5), 14)
        XCTAssertEqual(NativeBrushRing.diameter(size: 4, scale: 0.1), 1)
        XCTAssertEqual(NativeBrushRing.hover(overImage: false, stroking: false, panning: false), .notAllowed)
        XCTAssertEqual(NativeBrushRing.hover(overImage: false, stroking: true, panning: false), .ring)
        XCTAssertEqual(NativeBrushRing.hover(overImage: true, stroking: false, panning: true), .pan)
        let overlay = EditorDrawOverlay(frame: NSRect(x: 0, y: 0, width: 200, height: 120))
        overlay.canvasSize = NSSize(width: 640, height: 360); overlay.drawingEnabled = true
        overlay.imageRect = { NSRect(x: 20, y: 10, width: 160, height: 90) }
        overlay.shape = .erase
        // A ⌘ held on the real keyboard during the run must not turn hover into panning.
        overlay.currentModifiers = { [] }
        var sampled: [NSPoint] = []
        // Only the left half of the canvas holds a visible image.
        overlay.brushOverImage = { point in sampled.append(point); return point.x < 320 }
        XCTAssertEqual(overlay.brushHover(at: NSPoint(x: 60, y: 55)), .ring)
        XCTAssertEqual(sampled.last, NSPoint(x: 160, y: 180))
        XCTAssertEqual(overlay.brushHover(at: NSPoint(x: 140, y: 55)), .notAllowed)
        XCTAssertEqual(overlay.brushHover(at: NSPoint(x: 5, y: 5)), .notAllowed)
        overlay.begin(at: NSPoint(x: 60, y: 55))
        XCTAssertEqual(overlay.brushHover(at: NSPoint(x: 5, y: 5)), .ring, "a stroke keeps the ring")

        // A 50 pt ring (200 document px at 0.25×) past the image's right edge:
        // shipping's fixed ring is not clipped to the image.
        overlay.brushDiameter = 200
        overlay.drag(to: NSPoint(x: 175, y: 55))
        let bitmap = try XCTUnwrap(overlay.bitmapImageRepForCachingDisplay(in: overlay.bounds))
        overlay.cacheDisplay(in: overlay.bounds, to: bitmap)
        let factor = CGFloat(bitmap.pixelsWide) / overlay.bounds.width
        func brightest(_ xs: ClosedRange<CGFloat>, y: CGFloat) -> CGFloat {
            stride(from: xs.lowerBound, through: xs.upperBound, by: 0.5).map { x -> CGFloat in
                guard let color = bitmap.colorAt(x: Int(x * factor), y: Int(y * factor))?
                        .usingColorSpace(.sRGB) else { return 0 }
                return min(color.redComponent, color.greenComponent, color.blueComponent) * color.alphaComponent
            }.max() ?? 0
        }
        XCTAssertGreaterThan(brightest(197...199.5, y: 55), 0.75, "white border outside the image")
        XCTAssertGreaterThan(brightest(150...152.5, y: 55), 0.75, "white border on the left")
        overlay.cancelGesture()
        overlay.shape = .rectangle
        XCTAssertNil(overlay.brushHover(at: NSPoint(x: 60, y: 55)))
    }

    func testBackgroundBrushOptionsIssueOneRetryableSerializedCommand() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(at: 6); _ = tool.sendAction(tool.action, to: tool.target)
        // Shipping Size and Softness RangeSliders replace the Diameter fields.
        let size = try rangeSlider("Brush size", in: controller.root)
        let softness = try rangeSlider("Brush softness", in: controller.root)
        XCTAssertEqual(size.value, 28); XCTAssertEqual(size.readout.stringValue, "28 px")
        XCTAssertEqual(size.titleLabel.stringValue, "Size")
        XCTAssertEqual(size.markLabels.map(\.stringValue), ["4", "28", "64", "120"])
        XCTAssertEqual(softness.value, 18); XCTAssertEqual(softness.readout.stringValue, "18%")
        XCTAssertEqual(softness.markLabels.map(\.stringValue), ["Hard", "50%", "Soft"])
        XCTAssertTrue(labels(in: controller.root).contains("Paint to erase."))
        let point = NSPoint(x: controller.presentedImageRect.midX, y: controller.presentedImageRect.midY)
        worker.failOperation = "paint_image_background"
        let accepted = controller.state.snapshot
        controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
        XCTAssertEqual(controller.state.snapshot, accepted); XCTAssertFalse(controller.state.busy)
        worker.failOperation = nil
        controller.drawOverlay.begin(at: point); controller.drawOverlay.drag(to: NSPoint(x: point.x + 9, y: point.y + 7))
        controller.drawOverlay.end(at: NSPoint(x: point.x + 12, y: point.y + 11))
        let requests = worker.requests.filter { $0["operation"] as? String == "paint_image_background" }
        XCTAssertEqual(requests.count, 2, "each completed gesture has exactly one retryable command")
        XCTAssertEqual(requests.last?["mode"] as? String, "erase")
        XCTAssertEqual(requests.last?["size"] as? Double, 28)
        XCTAssertEqual(requests.last?["softness"] as? Double, 18)
        XCTAssertEqual((requests.last?["points"] as? [[String: CGFloat]])?.count, 3,
                       "press, last movement, and release are serialized")
    }

    func testLayerContextMenuTargetsClickedStableLayerWithoutChangingSelection() throws {
        _ = NSApplication.shared
        let pasteboard = NSPasteboard(name: NSPasteboard.Name("es.captures.tests.\(UUID())"))
        defer { pasteboard.releaseGlobally() }
        let first = layer(id: "first", name: "First", x: 0, y: 0,
                          visible: true, locked: false, opacity: 100)
        let locked = layer(id: "locked", name: "Locked", x: 10, y: 10,
                           visible: false, locked: true, opacity: 80)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [first, locked], canPaste: true,
                                                     mergeDownIDs: ["locked"], canMergeVisible: true,
                                                     canFlatten: true))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker,
                                                    layerPasteboard: pasteboard)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showComparison(controller, worker)
        let sections = try segmented("Editor section", in: controller.root)
        sections.selectedSegment = 1; _ = sections.sendAction(sections.action, to: sections.target)
        let table = try table("Screenshot layers", in: controller.root)
        // The native table reverses the document's back-to-front order.
        table.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
        controller.tableViewSelectionDidChange(Notification(name: NSTableView.selectionDidChangeNotification))
        XCTAssertEqual(table.selectedRow, 1)

        let point = table.convert(NSPoint(x: 20, y: table.rect(ofRow: 0).midY), to: nil)
        let event = try XCTUnwrap(NSEvent.mouseEvent(with: .rightMouseDown, location: point,
            modifierFlags: [], timestamp: 0, windowNumber: controller.window.windowNumber,
            context: nil, eventNumber: 0, clickCount: 1, pressure: 1))
        let menu = try XCTUnwrap(table.menu(for: event))
        XCTAssertEqual(table.selectedRow, 1, "opening and cancelling a menu must not retarget selection")
        XCTAssertNotNil(controller.compareView.afterImage)
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertEqual(menu.items.filter { !$0.isSeparatorItem }.map(\.title),
                       ["Copy layer", "Paste layer", "Duplicate", "Delete", "Merge down",
                        "Merge visible", "Flatten image"])
        XCTAssertTrue(menu.item(withTitle: "Copy layer")!.isEnabled, "hidden locked layers remain copyable")
        XCTAssertTrue(menu.item(withTitle: "Paste layer")!.isEnabled)
        XCTAssertTrue(menu.item(withTitle: "Duplicate")!.isEnabled)
        XCTAssertFalse(menu.item(withTitle: "Delete")!.isEnabled)

        menu.performActionForItem(at: 0)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "copy_layer")
        XCTAssertEqual(worker.requests.last?["id"] as? String, "locked")
        XCTAssertEqual(table.selectedRow, 1)
        XCTAssertNotNil(controller.compareView.afterImage, "copy preserves the comparison")
        let pasteIndex = try XCTUnwrap(menu.items.firstIndex { $0.title == "Paste layer" })
        menu.performActionForItem(at: pasteIndex)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "paste_layer")
        XCTAssertEqual(worker.requests.last?["after_id"] as? String, "locked")
        XCTAssertNotNil(UUID(uuidString: try XCTUnwrap(worker.requests.last?["new_id"] as? String)))

        let blank = try XCTUnwrap(controller.layerContextMenu(row: -1))
        XCTAssertEqual(blank.items.map(\.title), ["Paste layer", "", "Merge visible", "Flatten image"])
        blank.performActionForItem(at: 0)
        XCTAssertNil(worker.requests.last?["after_id"])
    }

    func testCombineTargetsClickedRowSelectsReturnedIDAndPreservesStateOnFailure() throws {
        _ = NSApplication.shared
        let first = layer(id: "first", name: "First", x: 0, y: 0,
                          visible: true, locked: false, opacity: 100)
        let clicked = layer(id: "clicked", name: "Clicked", x: 10, y: 10,
                            visible: true, locked: false, opacity: 100)
        let initial = snapshot(id: "shot", layers: [first, clicked], mergeDownIDs: ["clicked"],
                               canMergeVisible: true, canFlatten: true)
        let worker = FakeEditorWorker(snapshot: initial)
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)
        let table = try table("Screenshot layers", in: controller.root)
        table.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
        controller.tableViewSelectionDidChange(Notification(name: NSTableView.selectionDidChangeNotification))
        let menu = try XCTUnwrap(controller.layerContextMenu(row: 0))
        worker.response = { request in
            guard request["operation"] as? String == "merge_down",
                  let newID = request["new_id"] as? String else { return nil }
            return self.snapshot(id: "shot", layers: [self.layer(id: newID, name: "Merged", x: 0, y: 0,
                visible: true, locked: false, opacity: 100)], canMergeVisible: true, canFlatten: true)
        }
        menu.performActionForItem(at: try XCTUnwrap(menu.items.firstIndex { $0.title == "Merge down" }))
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "merge_down")
        XCTAssertEqual(worker.requests.last?["id"] as? String, "clicked", "the clicked row, not selection, is merged")
        let newID = try XCTUnwrap(worker.requests.last?["new_id"] as? String)
        XCTAssertNotNil(UUID(uuidString: newID))
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, newID)
        XCTAssertEqual(try segmented("Editor section", in: controller.root).selectedSegment, 1)

        try showDraw(in: controller.root)
        let tool = DrawToolChoice(controller)
        tool.selectItem(at: 4); _ = tool.sendAction(tool.action, to: tool.target)
        let acceptedID = controller.selectionOverlay.selectedLayerID
        worker.failOperation = "merge_visible"
        worker.failureMessage = "fixture combine failed"
        try press("Merge visible", in: controller.root)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "merge_visible")
        worker.failOperation = "flatten"
        let flatten = try XCTUnwrap(controller.layerContextMenu(row: 0))
        flatten.performActionForItem(at: try XCTUnwrap(flatten.items.firstIndex { $0.title == "Flatten image" }))
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "flatten")
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, acceptedID)
        XCTAssertEqual(controller.drawOverlay.shape, .pen)
        XCTAssertEqual(try segmented("Editor section", in: controller.root).selectedSegment, 2)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("fixture combine failed") })
    }

    func testLayerContextMenuCapabilityBusyClosedAndStaleGuards() throws {
        _ = NSApplication.shared
        let target = layer(id: "target", name: "Target", x: 0, y: 0,
                           visible: true, locked: false, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [target], canPaste: false,
                                                     mergeDownIDs: ["target"], canMergeVisible: false,
                                                     canFlatten: false))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        let stale = try XCTUnwrap(controller.layerContextMenu(row: 0))
        XCTAssertTrue(stale.item(withTitle: "Paste layer")!.isEnabled,
                      "the OS may contain an image even without an internal layer")
        XCTAssertTrue(stale.item(withTitle: "Merge down")!.isEnabled)
        XCTAssertFalse(stale.item(withTitle: "Merge visible")!.isEnabled)
        XCTAssertFalse(stale.item(withTitle: "Flatten image")!.isEnabled)
        // The ⋯ popover's Combine actions follow the same capabilities.
        controller.toggleLayerMenu(id: "target")
        let mergeDown = try button("Merge down", in: controller.root)
        XCTAssertTrue(mergeDown.isEnabled)
        XCTAssertFalse(try button("Merge visible", in: controller.root).isEnabled)
        XCTAssertFalse(try button("Flatten image", in: controller.root).isEnabled)

        worker.deferRequests = true
        stale.performActionForItem(at: try XCTUnwrap(stale.items.firstIndex { $0.title == "Duplicate" }))
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["action"] as? String, "duplicate")
        let busy = try XCTUnwrap(controller.layerContextMenu(row: 0))
        XCTAssertEqual(busy.items.filter { !$0.isSeparatorItem && $0.isEnabled }.map(\.title),
                       ["Paste layer"], "external images can queue; immediate layer edits stay disabled")
        // The open popover keeps its buttons through a quick edit instead of
        // flashing grey, and greys them once the edit runs long.
        XCTAssertTrue(mergeDown.isEnabled)
        waitUntil(timeout: ScreenshotEditorController.busyControlsDelay + 2) { !mergeDown.isEnabled }
        let count = worker.requests.count
        busy.performActionForItem(at: 0)
        XCTAssertEqual(worker.requests.count, count)

        worker.completePending(with: snapshot(id: "shot", layers: [], canPaste: true))
        stale.performActionForItem(at: 0)
        stale.performActionForItem(at: try XCTUnwrap(stale.items.firstIndex { $0.title == "Delete" }))
        stale.performActionForItem(at: try XCTUnwrap(stale.items.firstIndex { $0.title == "Merge down" }))
        XCTAssertEqual(worker.requests.count, count, "stable menu IDs must reject removed targets")
        XCTAssertEqual(controller.layerContextMenu(row: -1)?.items.map(\.title),
                       ["Paste layer", "", "Merge visible", "Flatten image"])

        XCTAssertTrue(controller.prepareForTermination())
        XCTAssertNil(controller.layerContextMenu(row: -1), "closed editors expose no context actions")
        stale.performActionForItem(at: try XCTUnwrap(stale.items.firstIndex { $0.title == "Paste layer" }))
        XCTAssertEqual(worker.requests.count, count)
    }

    func testOpenDrawingRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", unsaved: true))
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.drawOverlay.cancelGesture(); controller.window.orderOut(nil) }
            controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            for (index, name) in [(2, "line"), (3, "arrow"), (4, "pen")] {
                tool.selectItem(at: index); _ = tool.sendAction(tool.action, to: tool.target)
                controller.drawOverlay.begin(at: NSPoint(x: 100, y: 220))
                controller.drawOverlay.drag(to: NSPoint(x: 250, y: 90))
                controller.drawOverlay.drag(to: NSPoint(x: 420, y: 320))
                try render(controller.root, name: "screenshot-editor-\(name)-preview-\(appearance)")
                controller.drawOverlay.cancelGesture()
            }
            controller.drawOverlay.begin(at: NSPoint(x: 240, y: 210))
            try render(controller.root, name: "screenshot-editor-pen-dot-\(appearance)")
            worker.failOperation = "create_freehand_path"
            worker.failureMessage = "The Pen stroke could not be created. The previous draft, selection, pixels and undo history remain recoverable."
            controller.drawOverlay.end(at: NSPoint(x: 240, y: 210))
            try render(controller.root, name: "screenshot-editor-pen-error-minimum-\(appearance)")
            worker.failOperation = nil
            controller.drawOverlay.begin(at: NSPoint(x: 100, y: 220))
            controller.drawOverlay.end(at: NSPoint(x: 240, y: 210))
            tool.selectItem(at: 5); _ = tool.sendAction(tool.action, to: tool.target)
            try render(controller.root, name: "screenshot-editor-wand-minimum-\(appearance)")
            worker.failOperation = "remove_image_background"
            worker.failureMessage = "No matching pixels were found. Try a higher tolerance."
            let point = NSPoint(x: controller.presentedImageRect.midX,
                                y: controller.presentedImageRect.midY)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            try render(controller.root, name: "screenshot-editor-wand-error-minimum-\(appearance)")
            worker.failOperation = nil
            tool.selectItem(at: 6); _ = tool.sendAction(tool.action, to: tool.target)
            controller.drawOverlay.begin(at: point); controller.drawOverlay.end(at: point)
            try render(controller.root, name: "screenshot-editor-erase-minimum-\(appearance)")
            controller.drawOverlay.begin(at: NSPoint(x: point.x - 60, y: point.y - 30))
            controller.drawOverlay.drag(to: point)
            try render(controller.root, name: "screenshot-editor-erase-active-\(appearance)")
            worker.failOperation = "paint_image_background"
            worker.failureMessage = "The brush stroke could not be applied. The accepted pixels and undo history are unchanged."
            controller.drawOverlay.end(at: NSPoint(x: point.x + 30, y: point.y + 20))
            try render(controller.root, name: "screenshot-editor-erase-error-minimum-\(appearance)")
        }
    }

    func testRealDrawingPreviewPixelsAndHostCancellation() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open preview fixture")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in XCTAssertNotNil(try? result.get()); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        func request(_ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "preview fixture command")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { result in response = result; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        _ = try request(["operation": "resize_canvas", "width": 64, "height": 48])
        let saved = try request(["operation": "save_draft", "updated_at_ms": 1357])
        let drawing: [String: Any] = ["operation": "create_open_shape", "shape": "line",
            "start": ["x": 20, "y": 10], "end": ["x": 50, "y": 10],
            "style": ["color": "#123456", "strokeWidth": 4, "dropShadow": true,
                      "dropShadowStyle": ["color": "#f0c040", "opacity": 100, "blur": 0,
                                          "offsetX": -3, "offsetY": 9]]]
        let rendered = expectation(description: "uncommitted drawing frame")
        var frame: CGImage?
        worker.previewDrawing(drawing) { result in frame = try? result.get().image; rendered.fulfill() }
        wait(for: [rendered], timeout: 5)
        XCTAssertEqual(rgba(try XCTUnwrap(frame), x: 35, y: 10), [18, 52, 86, 255])
        XCTAssertEqual(rgba(try XCTUnwrap(frame), x: 32, y: 19), [240, 192, 64, 255])
        XCTAssertEqual(try request(["operation": "snapshot"]).snapshot, saved.snapshot)
        worker.close(); EditorWorker.flush()
        XCTAssertEqual(rgba(try XCTUnwrap(frame), x: 32, y: 19), [240, 192, 64, 255])

        for appearance in ["light", "dark"] {
            let hostWorker = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: hostWorker)
            defer { controller.window.orderOut(nil); hostWorker.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(withTitle: "Line"); _ = tool.sendAction(tool.action, to: tool.target)
            try swatchButton("Color: #111318", in: controller.root).performClick(nil)
            let shadow = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSButton }
                .first { $0.accessibilityLabel() == "New drawing drop shadow" })
            shadow.state = .on; _ = shadow.sendAction(shadow.action, to: shadow.target)
            let shadowColor = try swatchRow("New drawing shadow color", in: controller.root).customWell
            shadowColor.color = try XCTUnwrap(NSColor(hex: "#f0c040"))
            _ = shadowColor.sendAction(shadowColor.action, to: shadowColor.target)
            try slide("New drawing shadow opacity", to: 100, in: controller.root)
            try slide("New drawing shadow blur", to: 0, in: controller.root)
            try commit("-3", into: "New drawing shadow x offset", in: controller.root)
            try commit("9", into: "New drawing shadow y offset", in: controller.root)
            let before = controller.state.snapshot
            let image = controller.drawOverlay.presentedImageRect
            controller.drawOverlay.begin(at: NSPoint(x: image.minX + image.width * 0.3, y: image.minY + image.height * 0.3))
            controller.drawOverlay.drag(to: NSPoint(x: image.minX + image.width * 0.8, y: image.minY + image.height * 0.3))
            waitUntil { controller.drawOverlay.pixelPreviewVisible }
            // Drain the coalesced final geometry as well as the initial press.
            EditorWorker.flush()
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
            try render(controller.root, name: "screenshot-editor-live-drawing-shadow-\(appearance)")
            XCTAssertEqual(controller.state.snapshot, before)
            controller.drawOverlay.cancelGesture()
            XCTAssertFalse(controller.drawOverlay.pixelPreviewVisible)
            try render(controller.root, name: "screenshot-editor-live-drawing-cancelled-\(appearance)")
        }
    }

    func testRealBridgeOpenDrawingPixelsUndoAndDraftReopen() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open drawing fixture")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in XCTAssertNotNil(try? result.get()); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        func request(_ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "drawing request")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { result in response = result; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        _ = try request(["operation": "resize_canvas", "width": 640, "height": 360])
        let line = try request(["operation": "create_open_shape", "shape": "line",
                                "start": ["x": 450, "y": 120], "end": ["x": 50, "y": 120]])
        XCTAssertEqual(rgba(line.image, x: 300, y: 120), [255, 59, 92, 255])
        let arrow = try request(["operation": "create_open_shape", "shape": "arrow",
                                 "start": ["x": 70, "y": 300], "end": ["x": 550, "y": 300]])
        XCTAssertEqual(rgba(arrow.image, x: 400, y: 300), [255, 59, 92, 255])
        let pen = try request(["operation": "create_freehand_path", "points": [
            ["x": 80, "y": 80], ["x": 200, "y": 240], ["x": 400, "y": 80],
        ]])
        XCTAssertEqual(pen.snapshot.layers.first?.kind, .path)
        XCTAssertEqual(rgba(pen.image, x: 195, y: 180), [255, 59, 92, 255])
        let undone = try request(["operation": "undo"])
        XCTAssertEqual(rgba(undone.image, x: 195, y: 180), [247, 247, 245, 255])
        let redone = try request(["operation": "redo"])
        XCTAssertEqual(redone.snapshot.layers.first?.id, pen.snapshot.layers.first?.id)
        XCTAssertEqual(rgba(redone.image, x: 195, y: 180), [255, 59, 92, 255])
        _ = try request(["operation": "save_draft", "updated_at_ms": 2468])
        worker.close(); EditorWorker.flush()
        for appearance in ["light", "dark"] {
            let reopened = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: reopened)
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot?.hasDraft == true && !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.layers.first?.id, pen.snapshot.layers.first?.id)
            XCTAssertEqual(controller.state.snapshot?.layers.count, 4)
            try showDraw(in: controller.root)
            let tool = DrawToolChoice(controller)
            tool.selectItem(at: 4); _ = tool.sendAction(tool.action, to: tool.target)
            try render(controller.root, name: "screenshot-editor-drawing-committed-\(appearance)")
            controller.window.orderOut(nil); reopened.close(); EditorWorker.flush()
        }
    }

    func testRealBridgeFontFamiliesRenderAndReopenExactPixels() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open text fixture")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in XCTAssertNotNil(try? result.get()); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        func request(_ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "text request")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { response = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        _ = try request(["operation": "resize_canvas", "width": 640, "height": 360])
        let sans = try request(["operation": "create_text", "point": ["x": 50, "y": 80],
            "text": "Native Ωé", "fontFamily": "sans", "fontSize": 64, "color": "#111111"])
        XCTAssertEqual(sans.snapshot.fontFamilies,
            ["sans": "Liberation Sans", "serif": "Liberation Serif", "mono": "Liberation Mono",
             "rounded": "Nunito"])
        let id = try XCTUnwrap(sans.snapshot.layers.first?.id)
        let serif = try request(["operation": "edit_text", "id": id, "patch": ["fontFamily": "serif"]])
        let mono = try request(["operation": "edit_text", "id": id, "patch": ["fontFamily": "mono"]])
        func pixels(_ value: EditorPresentation) throws -> Data {
            try XCTUnwrap(value.image.dataProvider?.data) as Data
        }
        XCTAssertNotEqual(try pixels(sans), try pixels(serif))
        XCTAssertNotEqual(try pixels(serif), try pixels(mono))
        let undone = try request(["operation": "undo"])
        XCTAssertEqual(try pixels(undone), try pixels(serif))
        let redone = try request(["operation": "redo"])
        XCTAssertEqual(try pixels(redone), try pixels(mono))
        _ = try request(["operation": "save_draft", "updated_at_ms": 9753])
        worker.close(); EditorWorker.flush()
        let reopened = expectation(description: "reopen saved font bytes")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in
            do {
                let value = try result.get()
                XCTAssertEqual(value.snapshot.fontFamilies, mono.snapshot.fontFamilies)
                XCTAssertEqual(value.snapshot.layers.first?.textStyle?.fontFamily, "mono")
                XCTAssertEqual(try pixels(value), try pixels(mono))
            } catch { XCTFail("\(error)") }
            reopened.fulfill()
        }
        wait(for: [reopened], timeout: 5)
    }

    func testRealBridgeRoundedBoxUsesPinnedFontAndReopensExactPixels() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open rounded text fixture")
        var original: EditorPresentation?
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in original = try? result.get(); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let fonts = try XCTUnwrap(original).snapshot.fontFamilies
        XCTAssertEqual(fonts["rounded"], "Nunito")
        XCTAssertTrue(try XCTUnwrap(original).snapshot.textStylePresets.contains { $0.id == "rounded-box" })
        func request(_ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "rounded text request")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { response = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        _ = try request(["operation": "resize_canvas", "width": 640, "height": 360])
        let create: [String: Any] = ["operation": "create_text", "point": ["x": 190, "y": 110],
                                     "text": "Native Ωé", "fontSize": 48,
                                     "fontFamily": "sans", "color": "#ff3b5c"]
        let plain = try request(create)
        _ = try request(["operation": "undo"])
        var roundedCreate = create; roundedCreate["stylePreset"] = "rounded-box"
        let rounded = try request(roundedCreate)
        let style = try XCTUnwrap(rounded.snapshot.layers.first?.textStyle)
        XCTAssertEqual(style.fontFamily, "rounded")
        XCTAssertEqual(style.fontSize, 48)
        XCTAssertEqual(style.color, "#ffffff")
        XCTAssertEqual(style.background, "#ff3b5c")
        XCTAssertTrue(style.roundedBackground)
        XCTAssertTrue(style.bold); XCTAssertFalse(style.italic); XCTAssertFalse(style.outlined)
        XCTAssertEqual(style.align, "center")
        let pixels = try XCTUnwrap(rounded.image.dataProvider?.data) as Data
        XCTAssertNotEqual(pixels, try XCTUnwrap(plain.image.dataProvider?.data) as Data)
        _ = try request(["operation": "save_draft", "updated_at_ms": 9876])
        worker.close(); EditorWorker.flush()

        let verification = EditorWorker()
        let reopenedDraft = expectation(description: "reopen rounded text bytes")
        verification.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                          artifactID: fixture.id) { result in
            do {
                let value = try result.get()
                XCTAssertEqual(value.snapshot.layers.first?.textStyle, style)
                XCTAssertEqual(try XCTUnwrap(value.image.dataProvider?.data) as Data, pixels)
            } catch { XCTFail("\(error)") }
            reopenedDraft.fulfill()
        }
        wait(for: [reopenedDraft], timeout: 5)
        verification.close(); EditorWorker.flush()

        for appearance in ["light", "dark"] {
            let reopened = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: reopened)
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot?.hasDraft == true && !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.layers.first?.textStyle, style)
            XCTAssertEqual(try popup("New text style", in: controller.root).titleOfSelectedItem, "Rounded Box")
            try showDraw(in: controller.root)
            controller.window.setContentSize(NSSize(width: 1200, height: 820))
            try render(controller.root, name: "screenshot-editor-rounded-box-saved-normal-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            try render(controller.root, name: "screenshot-editor-rounded-box-saved-minimum-\(appearance)")
            controller.window.setContentSize(NSSize(width: 1200, height: 820))
            try showLayers(in: controller.root)
            let family = try popup("Text font", in: controller.root)
            family.scrollToVisible(family.bounds)
            controller.root.layoutSubtreeIfNeeded()
            XCTAssertTrue(family.visibleRect.contains(family.bounds), "the real worker’s font control must be visible")
            let point = family.convert(NSPoint(x: family.bounds.midX, y: family.bounds.midY), to: controller.root.superview)
            let hit = try XCTUnwrap(controller.root.hitTest(point))
            XCTAssertTrue(hit === family || hit.isDescendant(of: family))
            family.selectItem(withTitle: "Serif")
            _ = family.sendAction(family.action, to: family.target)
            waitUntil { !controller.state.busy && controller.state.snapshot?.layers.first?.textStyle?.fontFamily == "serif" }
            let serif = try XCTUnwrap(controller.state.snapshot?.layers.first?.textStyle)
            XCTAssertFalse(serif.roundedBackground)
            XCTAssertEqual(serif.text, style.text); XCTAssertEqual(serif.fontSize, style.fontSize)
            XCTAssertEqual(serif.color, style.color); XCTAssertEqual(serif.background, style.background)
            XCTAssertEqual(serif.align, style.align); XCTAssertEqual(serif.bold, style.bold)
            XCTAssertEqual(serif.italic, style.italic); XCTAssertEqual(serif.outlined, style.outlined)
            XCTAssertEqual(serif.dropShadow, style.dropShadow)
            try render(controller.root, name: "screenshot-editor-boxed-serif-\(appearance)")
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.layers.first?.textStyle == style }
            try press("Redo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.layers.first?.textStyle == serif }
            // History restores the style, not selection for the next inspector edit.
            try table("Screenshot layers", in: controller.root)
                .selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
            family.selectItem(withTitle: "Nunito")
            _ = family.sendAction(family.action, to: family.target)
            waitUntil { !controller.state.busy && controller.state.snapshot?.layers.first?.textStyle?.fontFamily == "rounded" }
            let roundFace = try XCTUnwrap(controller.state.snapshot?.layers.first?.textStyle)
            XCTAssertFalse(roundFace.roundedBackground, "manual Nunito does not reapply Rounded Box")
            XCTAssertEqual(roundFace.background, style.background)
            try render(controller.root, name: "screenshot-editor-manual-rounded-normal-\(appearance)")
            controller.window.setContentSize(NSSize(width: 860, height: 600))
            try render(controller.root, name: "screenshot-editor-manual-rounded-minimum-\(appearance)")
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.layers.first?.textStyle == serif }
            try press("Undo", in: controller.root)
            waitUntil { !controller.state.busy && controller.state.snapshot?.layers.first?.textStyle == style }
            controller.window.orderOut(nil); reopened.close(); EditorWorker.flush()
        }
    }

    func testRealBridgeSansOnlyDraftOffersAndPinsBundledFamiliesOnFirstUse() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        func send(_ worker: EditorWorker, _ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "sans-only draft request")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { response = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        func openDraft(_ worker: EditorWorker) throws -> EditorPresentation {
            let opened = expectation(description: "open sans-only draft")
            var response: Result<EditorPresentation, Error>?
            worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                        artifactID: fixture.id) { response = $0; opened.fulfill() }
            wait(for: [opened], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        let author = EditorWorker()
        _ = try openDraft(author)
        _ = try send(author, ["operation": "resize_canvas", "width": 480, "height": 240])
        let sans = try send(author, ["operation": "create_text", "point": ["x": 40, "y": 60],
                                    "text": "Native Ωé", "fontFamily": "sans", "fontSize": 48,
                                    "color": "#111111"])
        _ = try send(author, ["operation": "save_draft", "updated_at_ms": 9_801])
        author.close(); EditorWorker.flush()

        // Rewrite the saved draft as an older build's Sans-only font set.
        let draft = fixture.drafts.appendingPathComponent(fixture.id)
        let manifestURL = draft.appendingPathComponent("manifest.json")
        var manifest = try XCTUnwrap(JSONSerialization.jsonObject(
            with: Data(contentsOf: manifestURL)) as? [String: Any])
        var fonts = try XCTUnwrap(manifest["fonts"] as? [String: Any])
        let assets = try XCTUnwrap(fonts["assets"] as? [String])
        let sansAssets = assets.filter { $0.hasPrefix("liberation-sans-") }
        XCTAssertEqual(sansAssets.count, 4)
        for asset in assets where !sansAssets.contains(asset) {
            try FileManager.default.removeItem(at: draft.appendingPathComponent("fonts/\(asset).font"))
        }
        fonts["families"] = ["sans": "Liberation Sans"]
        fonts["assets"] = sansAssets
        manifest["fonts"] = fonts
        try JSONSerialization.data(withJSONObject: manifest).write(to: manifestURL)

        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let reopened = try openDraft(worker)
        // Shipping offers every family on every document.
        XCTAssertEqual(reopened.snapshot.fontFamilies,
            ["sans": "Liberation Sans", "serif": "Liberation Serif", "mono": "Liberation Mono",
             "rounded": "Nunito"])
        XCTAssertTrue(reopened.snapshot.textStylePresets.contains { $0.id == "rounded-box" })
        XCTAssertEqual(try XCTUnwrap(reopened.image.dataProvider?.data) as Data,
                       try XCTUnwrap(sans.image.dataProvider?.data) as Data)
        let id = try XCTUnwrap(reopened.snapshot.layers.first?.id)
        let rounded = try send(worker, ["operation": "edit_text", "id": id,
                                       "patch": ["fontFamily": "rounded"]])
        XCTAssertEqual(rounded.snapshot.layers.first?.textStyle?.fontFamily, "rounded")
        XCTAssertNotEqual(try XCTUnwrap(rounded.image.dataProvider?.data) as Data,
                          try XCTUnwrap(sans.image.dataProvider?.data) as Data)
        _ = try send(worker, ["operation": "save_draft", "updated_at_ms": 9_802])
        let saved = try XCTUnwrap(JSONSerialization.jsonObject(
            with: Data(contentsOf: manifestURL)) as? [String: Any])
        let savedFonts = try XCTUnwrap(saved["fonts"] as? [String: Any])
        XCTAssertEqual(savedFonts["families"] as? [String: String],
                       ["sans": "Liberation Sans", "rounded": "Nunito"])
        let savedAssets = try XCTUnwrap(savedFonts["assets"] as? [String])
        XCTAssertEqual(savedAssets.filter { $0.hasPrefix("nunito-rounded-") }.count, 4)
        XCTAssertFalse(savedAssets.contains { $0.hasPrefix("liberation-serif-") })
    }

    func testRealBridgeTextInputTransactionPreviewCancelBlankAndOneUndo() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open text input fixture")
        var original: EditorPresentation?
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in original = try? result.get(); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let originalLayerCount = try XCTUnwrap(original).snapshot.layers.count
        func result(_ object: [String: Any]) -> Result<EditorPresentation, Error> {
            let done = expectation(description: "text input request")
            var response: Result<EditorPresentation, Error>!
            worker.request(object) { response = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            return response
        }
        func request(_ object: [String: Any]) throws -> EditorPresentation { try result(object).get() }
        _ = try request(["operation": "resize_canvas", "width": 640, "height": 360])
        _ = try request(["operation": "undo"])
        let inputID = "appkit-new"
        let begun = try request(["operation": "begin_text_input", "input_id": inputID,
            "target": ["kind": "new", "create": ["point": ["x": 180, "y": 120],
                "text": "", "fontSize": 48, "fontFamily": "sans", "color": "#111111"]]])
        XCTAssertEqual(begun.snapshot.activeTextInput?.inputID, inputID)
        XCTAssertEqual(begun.snapshot.activeTextInput?.isNew, true)
        XCTAssertFalse(begun.snapshot.unsavedChanges)
        XCTAssertFalse(begun.snapshot.canUndo)
        let layerID = try XCTUnwrap(begun.snapshot.activeTextInput?.layerID)

        let preview = try request(["operation": "update_text_input", "input_id": inputID,
                                   "text": "Native Ωé\nПривет"])
        XCTAssertEqual(preview.snapshot.layers.first?.textStyle?.text, "Native Ωé\nПривет")
        XCTAssertFalse(preview.snapshot.unsavedChanges)
        XCTAssertFalse(preview.snapshot.canUndo)
        XCTAssertThrowsError(try worker.prepareForTermination(textInput: nil).get(),
                             "termination cannot drop an unresolved shared input")
        XCTAssertThrowsError(try result(["operation": "resize_canvas", "width": 10, "height": 10]).get())
        XCTAssertThrowsError(try result(["operation": "update_text_input", "input_id": "stale",
                                         "text": "must not win"]).get())
        let encoded = expectation(description: "active text blocks raw pixel encode")
        worker.encode(["format": "png"]) { value in
            if case .success = value { XCTFail("active text unexpectedly encoded raw preview pixels") }
            encoded.fulfill()
        }
        let saved = expectation(description: "active text blocks save new")
        worker.saveNew([:]) { value in
            if case .success = value { XCTFail("active text unexpectedly saved preview pixels") }
            saved.fulfill()
        }
        wait(for: [encoded, saved], timeout: 5)
        let committed = try request(["operation": "finish_text_input", "input_id": inputID, "commit": true])
        XCTAssertNil(committed.snapshot.activeTextInput)
        XCTAssertTrue(committed.snapshot.unsavedChanges)
        XCTAssertTrue(committed.snapshot.canUndo)
        XCTAssertEqual(committed.snapshot.layers.first?.id, layerID)

        let undone = try request(["operation": "undo"])
        XCTAssertEqual(undone.snapshot.layers.count, originalLayerCount,
                       "Begin and every replacement commit as one document undo step")
        let restored = try request(["operation": "redo"])
        XCTAssertEqual(restored.snapshot.layers.first?.textStyle?.text, "Native Ωé\nПривет")
        let existingID = "appkit-existing"
        _ = try request(["operation": "begin_text_input", "input_id": existingID,
                         "target": ["kind": "existing", "id": layerID]])
        _ = try request(["operation": "update_text_input", "input_id": existingID, "text": "preview only"])
        let cancelled = try request(["operation": "finish_text_input", "input_id": existingID, "commit": false])
        XCTAssertEqual(cancelled.snapshot.layers.first?.textStyle?.text, "Native Ωé\nПривет")
        XCTAssertEqual(cancelled.snapshot.canUndo, restored.snapshot.canUndo)

        let blankID = "appkit-blank-existing"
        _ = try request(["operation": "begin_text_input", "input_id": blankID,
                         "target": ["kind": "existing", "id": layerID]])
        _ = try request(["operation": "update_text_input", "input_id": blankID, "text": "\n  "])
        let removed = try request(["operation": "finish_text_input", "input_id": blankID, "commit": true])
        XCTAssertEqual(removed.snapshot.layers.count, originalLayerCount)
        let restoredBlank = try request(["operation": "undo"])
        XCTAssertEqual(restoredBlank.snapshot.layers.first?.textStyle?.text, "Native Ωé\nПривет")

        let blankNewID = "appkit-blank-new"
        _ = try request(["operation": "begin_text_input", "input_id": blankNewID,
            "target": ["kind": "new", "create": ["point": ["x": 80, "y": 70],
                "text": "", "fontSize": 32, "fontFamily": "sans", "color": "#111111"]]])
        let blankNew = try request(["operation": "finish_text_input", "input_id": blankNewID, "commit": true])
        XCTAssertEqual(blankNew.snapshot.layers.count, originalLayerCount + 1,
                       "blank new composition is discarded")
    }

    func testRealBridgeTerminationDrainsUpdateThenCancelsWithoutPersistingPreview() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open cancel-on-quit fixture")
        var original: EditorPresentation?
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in original = try? result.get(); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let originalLayerCount = try XCTUnwrap(original).snapshot.layers.count
        let inputID = "appkit-cancel-on-quit"
        let began = expectation(description: "begin cancel-on-quit input")
        worker.request(["operation": "begin_text_input", "input_id": inputID,
            "target": ["kind": "new", "create": ["point": ["x": 80, "y": 70],
                "text": "", "fontSize": 32, "fontFamily": "sans", "color": "#111111"]]]) {
            result in
            if case .failure(let error) = result { XCTFail("Begin failed: \(error)") }
            began.fulfill()
        }
        wait(for: [began], timeout: 5)

        let updated = expectation(description: "queued preview completes before cancellation")
        worker.request(["operation": "update_text_input", "input_id": inputID,
                        "text": "preview that must not persist"]) { result in
            if case .failure(let error) = result { XCTFail("Update failed: \(error)") }
            updated.fulfill()
        }
        XCTAssertNoThrow(try worker.prepareForTermination(textInput: EditorTerminationTextInput(
            inputID: inputID, text: "preview that must not persist", commit: false)).get())
        wait(for: [updated], timeout: 5)

        let reopenedWorker = EditorWorker(); defer { reopenedWorker.close(); EditorWorker.flush() }
        let reopened = expectation(description: "reopen after cancel-on-quit")
        var restored: EditorPresentation?
        reopenedWorker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                            artifactID: fixture.id) { result in
            restored = try? result.get(); reopened.fulfill()
        }
        wait(for: [reopened], timeout: 5)
        XCTAssertEqual(try XCTUnwrap(restored).snapshot.layers.count, originalLayerCount)
        XCTAssertNil(restored?.snapshot.activeTextInput)
        XCTAssertFalse(restored?.snapshot.unsavedChanges ?? true)
    }

    func testRealBridgeTerminationRetainsAcceptedFinishAcrossDraftPersistenceFailure() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open persistence failure fixture")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                    artifactID: fixture.id) { result in
            if case .failure(let error) = result { XCTFail("Open failed: \(error)") }
            opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        let inputID = "appkit-persistence-retry"
        let began = expectation(description: "begin persistence retry input")
        worker.request(["operation": "begin_text_input", "input_id": inputID,
            "target": ["kind": "new", "create": ["point": ["x": 3, "y": 1],
                "text": "", "fontSize": 32, "fontFamily": "sans", "color": "#111111"]]]) {
            result in
            if case .failure(let error) = result { XCTFail("Begin failed: \(error)") }
            began.fulfill()
        }
        wait(for: [began], timeout: 5)

        try? FileManager.default.removeItem(at: fixture.drafts)
        try Data("not a directory".utf8).write(to: fixture.drafts)
        let first = worker.prepareForTermination(textInput: EditorTerminationTextInput(
            inputID: inputID, text: "committed despite disk failure", commit: true))
        guard case .failure(let error) = first,
              let failure = error as? EditorTerminationFailure else {
            return XCTFail("expected structured draft persistence failure")
        }
        let accepted = try XCTUnwrap(failure.acceptedPresentation)
        XCTAssertNil(accepted.snapshot.activeTextInput,
                     "Finish succeeded before draft persistence failed")
        XCTAssertEqual(accepted.snapshot.layers.first?.textStyle?.text,
                       "committed despite disk failure")
        XCTAssertTrue(accepted.snapshot.unsavedChanges)

        try FileManager.default.removeItem(at: fixture.drafts)
        XCTAssertNoThrow(try worker.prepareForTermination(textInput: nil).get(),
                         "retry persists the accepted commit without replaying its consumed token")
        let reopenedWorker = EditorWorker(); defer { reopenedWorker.close(); EditorWorker.flush() }
        let reopened = expectation(description: "reopen recovered draft")
        var restored: EditorPresentation?
        reopenedWorker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path,
                            artifactID: fixture.id) { result in
            restored = try? result.get(); reopened.fulfill()
        }
        wait(for: [reopened], timeout: 5)
        XCTAssertEqual(restored?.snapshot.layers.first?.textStyle?.text,
                       "committed despite disk failure")
        XCTAssertTrue(restored?.snapshot.hasDraft ?? false)
    }

    func testRealBridgeWandEditsAsymmetricPixelAndUndoRedo() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open wand fixture")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in XCTAssertNotNil(try? result.get()); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        func request(_ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "wand request")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { response = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        let removed = try request(["operation": "remove_image_background",
                                   "point": ["x": 2.5, "y": 1.5],
                                   "tolerance": 0, "contiguous": true])
        XCTAssertEqual(rgba(removed.image, x: 2, y: 1)[3], 0)
        XCTAssertEqual(rgba(removed.image, x: 1, y: 1)[3], 255)
        let undone = try request(["operation": "undo"])
        XCTAssertEqual(rgba(undone.image, x: 2, y: 1)[3], 255)
        let redone = try request(["operation": "redo"])
        XCTAssertEqual(rgba(redone.image, x: 2, y: 1)[3], 0)
    }

    func testRealBridgeBrushEraseRestoreAndUndo() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker(); defer { worker.close(); EditorWorker.flush() }
        let opened = expectation(description: "open brush fixture")
        worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
            result in XCTAssertNotNil(try? result.get()); opened.fulfill()
        }
        wait(for: [opened], timeout: 5)
        func request(_ object: [String: Any]) throws -> EditorPresentation {
            let done = expectation(description: "brush request")
            var response: Result<EditorPresentation, Error>?
            worker.request(object) { response = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            return try XCTUnwrap(response).get()
        }
        let stroke: [String: Any] = ["operation": "paint_image_background",
                                     "points": [["x": 2.5, "y": 1.5]],
                                     "size": 4, "softness": 0]
        func preview(_ object: [String: Any], alpha: UInt8) throws {
            let before = try request(["operation": "snapshot"]).snapshot
            let done = expectation(description: "brush pixels before publication")
            var response: Result<EditorDrawingPreview, Error>?
            worker.previewDrawing(object) { response = $0; done.fulfill() }
            wait(for: [done], timeout: 5)
            XCTAssertEqual(rgba(try XCTUnwrap(response).get().image, x: 2, y: 1)[3], alpha)
            XCTAssertEqual(try request(["operation": "snapshot"]).snapshot, before)
        }
        var erase = stroke; erase["mode"] = "erase"
        try preview(erase, alpha: 0)
        let erased = try request(erase)
        XCTAssertEqual(rgba(erased.image, x: 2, y: 1)[3], 0)
        var restore = stroke; restore["mode"] = "restore"
        try preview(restore, alpha: 255)
        let restored = try request(restore)
        XCTAssertEqual(rgba(restored.image, x: 2, y: 1)[3], 255)
        let undone = try request(["operation": "undo"])
        XCTAssertEqual(rgba(undone.image, x: 2, y: 1)[3], 0,
                       "restore publishes one undo step back to erased pixels")
    }

    private func annotationStyle() -> [String: Any] {
        ["closed": true, "color": "#112233", "fill": "#E04090", "strokeWidth": 4.0,
         "strokeEnabled": true, "dropShadow": true,
         "dropShadowStyle": ["color": "#20C060", "opacity": 70.25, "blur": 2.5,
                             "offsetX": 6.0, "offsetY": -3.0]]
    }

    private func swatchButton(_ label: String, in view: NSView) throws -> ColorSwatchButton {
        let matches = descendants(in: view).compactMap { $0 as? ColorSwatchButton }
            .filter { $0.accessibilityLabel() == label }
        return try XCTUnwrap(matches.first { !$0.isHiddenOrHasHiddenAncestor } ?? matches.first)
    }

    private func swatchRow(_ label: String, in view: NSView) throws -> ColorSwatchRow {
        let matches = descendants(in: view).compactMap { $0 as? ColorSwatchRow }
            .filter { $0.fieldLabel == label }
        return try XCTUnwrap(matches.first { !$0.isHiddenOrHasHiddenAncestor } ?? matches.first)
    }

    /// A shipping `.screenshot-check-row` in the annotation style controls.
    private func annotationToggle(_ label: String, in view: NSView) throws -> NSButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSButton }
            .first { !($0 is CaptureButton) && $0.accessibilityLabel() == label })
    }

    func testExportFooterTabOrderFollowsTheShippingExportBar() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.window.setContentSize(NSSize(width: 1000, height: 600))
        let order = controller.keyViewOrder
        XCTAssertTrue(order.first === controller.selectionOverlay, "Select's canvas starts focused")
        var previous = -1
        for name in ["Output size", "Save quality", "Export settings", "Change save location", "Saved filename",
                     "Format", "Show in Folder", "Copy image", "Save as new file"] {
            let index = try XCTUnwrap(keyViewIndex(order, name, after: previous), "\(name) follows")
            previous = index
        }
        let save = try XCTUnwrap(keyViewIndex(order, "Save", after: previous), "Save ends the footer")
        XCTAssertTrue(order[(save + 1) % order.count] === KeyViewLoop.candidates(in: controller.root).first,
                      "After the footer, Tab wraps to the header")
    }

    private func snapshot(id: String, width: Double = 640, height: Double = 360,
                          background: String? = nil,
                          unsaved: Bool = false, draft: Bool = false,
                          canRedo: Bool = false,
                          originalExportPath: String? = nil,
                          initialTextSize: Double = 24,
                          layers: [[String: Any]] = [],
                          annotations: [String: [String: Any]] = [:],
                          textShadows: [String: [String: Any]]? = nil,
                          fonts: [String: String] = [:],
                          fontOptions: [[String: String]]? = nil,
                          includeStandardPreset: Bool = true,
                          includeRoundedBoxPreset: Bool = true,
                          canPaste: Bool = false,
                          mergeDownIDs: [String] = [],
                          canMergeVisible: Bool = false,
                          canFlatten: Bool = false,
                          activeTextInput: [String: Any]? = nil,
                          extra: [String: Any] = [:]) -> NativeEditorSnapshot {
        var value: [String: Any] = [
            "artifact_id": id, "document": ["width": width, "height": height,
                                                  "background": background.map { $0 as Any } ?? NSNull(),
                                                  "elements": layers],
            "initial_text_size": initialTextSize,
            "initial_annotation_style": ["color": "#ff3b5c", "fill": "#ff3b5c",
                                           "strokeWidth": 8.0, "strokeEnabled": false,
                                           "dropShadow": false],
            "font_families": fonts,
            "text_style_presets": ([
                ["id": "standard", "label": "Standard", "fontFamily": "sans", "background": NSNull(), "outlined": false, "roundedBackground": false],
                ["id": "rounded", "label": "Rounded", "fontFamily": "rounded", "background": NSNull(), "outlined": false, "roundedBackground": false],
                ["id": "outlined", "label": "Outlined", "fontFamily": "sans", "background": NSNull(), "outlined": true, "roundedBackground": false],
                ["id": "mono", "label": "Mono", "fontFamily": "mono", "background": NSNull(), "outlined": false, "roundedBackground": false],
                ["id": "box", "label": "Box", "fontFamily": "sans", "background": "#111318", "outlined": false, "roundedBackground": false],
                ["id": "mono-box", "label": "Mono Box", "fontFamily": "mono", "background": "#111318", "outlined": false, "roundedBackground": false],
                ["id": "rounded-box", "label": "Rounded Box", "fontFamily": "rounded", "background": "#111318", "outlined": false, "roundedBackground": true],
            ] as [[String: Any]]).filter {
                fonts[$0["fontFamily"] as! String] != nil
                    && (includeStandardPreset || $0["id"] as? String != "standard")
                    && (includeRoundedBoxPreset || $0["id"] as? String != "rounded-box")
            },
            "annotation_controls": annotations,
            "text_shadow_styles": textShadows ?? Dictionary(uniqueKeysWithValues: layers.compactMap { layer in
                guard layer["kind"] as? String == "text", let id = layer["id"] as? String else { return nil }
                return (id, ["color": "#000000", "opacity": 30.0, "blur": 5.984,
                             "offsetX": 0.0, "offsetY": 2.0] as [String: Any])
            }),
            "can_undo": unsaved, "can_redo": canRedo,
            "can_paste_layer": canPaste,
            "merge_down_ids": mergeDownIDs,
            "can_merge_visible": canMergeVisible,
            "can_flatten": canFlatten,
            "unsaved_changes": unsaved, "has_draft": draft,
            "active_text_input": activeTextInput ?? NSNull(),
        ]
        if let originalExportPath { value["original_export_path"] = originalExportPath }
        if let fontOptions { value["font_family_options"] = fontOptions }
        value.merge(extra) { _, new in new }
        return NativeEditorSnapshot(value)!
    }

    private func layer(id: String, name: String, x: Double, y: Double, visible: Bool,
                       locked: Bool, opacity: Double) -> [String: Any] {
        ["kind": "image", "id": id, "name": name, "x": x, "y": y,
         "visible": visible, "locked": locked, "opacity": opacity]
    }

    /// The opened capture's locked base layer, which carries its source capture.
    private func captureLayer(_ artifactID: String) -> [String: Any] {
        ["kind": "image", "id": "capture-background", "name": "Original screenshot", "x": 0.0, "y": 0.0,
         "visible": true, "locked": true, "opacity": 100.0, "blendMode": "source-over",
         "source": "background", "src": "draft-asset:original", "sourceArtifactId": artifactID,
         "width": 640.0, "height": 360.0, "naturalWidth": 640.0, "naturalHeight": 360.0]
    }

    private func shapeLayer(id: String, x: Double, y: Double) -> [String: Any] {
        ["kind": "shape", "id": id, "x": x, "y": y,
         "visible": true, "locked": false, "opacity": 100.0]
    }

    private func textLayer(id: String, text: String, family: String = "sans") -> [String: Any] {
        ["kind": "text", "id": id, "x": 20.0, "y": 24.0,
         "visible": true, "locked": false, "opacity": 100.0,
         "text": text, "fontSize": 32.0, "width": 256.0, "fontFamily": family,
         "bold": false, "italic": false, "align": "left", "color": "#111111",
         "background": NSNull(), "outlined": false, "roundedBackground": false]
    }

    private func artifact(id: String, mode: String = "region") -> CaptureArtifact {
        CaptureArtifact(["entry": [
            "id": id, "kind": "screenshot", "width": 640, "height": 360,
            "created_at": "2026-09-20T00:00:00Z", "mode": mode,
        ], "image_path": "/native/History/\(id)/capture.png",
            "preview_path": "/native/History/\(id)/preview.png"])!
    }

    /// A button by title, or by accessible name for icon-only header chrome.
    private func button(_ title: String, in view: NSView) throws -> CaptureButton {
        let matches = descendants(in: view).compactMap { $0 as? CaptureButton }
            .filter { $0.title == title || $0.accessibilityLabel() == title }
        return try XCTUnwrap(matches.first { !$0.isHiddenOrHasHiddenAncestor } ?? matches.first)
    }

    /// Sends an enabled button's action. Shipping hides Undo/Redo at or below
    /// 1040pt, so header actions are exercised independently of visibility.
    private func press(_ title: String, in view: NSView) throws {
        let control = try button(title, in: view)
        guard control.isEnabled else { return }
        _ = control.sendAction(control.action, to: control.target)
    }

    /// The header canvas fields commit one resize on Enter or leaving a field.
    private func commitCanvasSize(_ width: String, _ height: String, in view: NSView) throws {
        let widthField = try field("Canvas width", in: view)
        widthField.stringValue = width
        (try field("Canvas height", in: view)).stringValue = height
        _ = widthField.sendAction(widthField.action, to: widthField.target)
    }

    /// Opens the header's canvas background card.
    private func showBackgroundCard(in view: NSView) throws {
        let card = try XCTUnwrap(descendants(in: view).first {
            !($0 is CaptureButton) && $0.accessibilityLabel() == "Canvas background" })
        guard card.isHidden else { return }
        let trigger = try XCTUnwrap(descendants(in: view).compactMap { $0 as? CaptureButton }
            .first { $0.accessibilityLabel()?.hasPrefix("Background color") == true })
        trigger.performClick(nil)
        XCTAssertFalse(card.isHidden)
    }

    /// Types into a live field: sets its text and sends the change notification.
    /// A shipping `RangeSlider` with marks, by its slider's accessible name.
    private func rangeSlider(_ label: String, in view: NSView) throws -> EditorMarkedSlider {
        let matches = descendants(in: view).compactMap { $0 as? EditorMarkedSlider }
            .filter { $0.slider.accessibilityLabel() == label }
        return try XCTUnwrap(matches.first { !$0.isHiddenOrHasHiddenAncestor } ?? matches.first)
    }

    /// Move a shipping `RangeSlider` as a drag or arrow key does.
    private func slide(_ label: String, to value: Double, in view: NSView) throws {
        let control = try rangeSlider(label, in: view)
        control.slider.doubleValue = value
        _ = control.slider.sendAction(control.slider.action, to: control.slider.target)
    }

    /// Commit a shipping `NumberInput` entry, as Enter or leaving it does.
    private func commit(_ text: String, into label: String, in view: NSView) throws {
        let control = try field(label, in: view)
        control.stringValue = text
        _ = control.sendAction(control.action, to: control.target)
    }

    private func typeLive(_ text: String, into field: NSTextField, controller: ScreenshotEditorController) {
        field.stringValue = text
        controller.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
    }

    /// The selected Layers row's name, as its title label shows it.
    private func selectedLayerName(in controller: ScreenshotEditorController) throws -> String {
        let layers = try table("Screenshot layers", in: controller.root)
        let cell = try XCTUnwrap(layers.view(atColumn: 0, row: layers.selectedRow,
                                             makeIfNecessary: true) as? NSTableCellView)
        return cell.textField?.stringValue ?? ""
    }

    /// Row quick actions live in cells NSTableView creates lazily during
    /// display, so ask the table for every row's cell instead of relying on
    /// a display pass having inserted them.
    private func layerRowButton(_ label: String, in controller: ScreenshotEditorController) throws -> CaptureButton {
        let layers = try table("Screenshot layers", in: controller.root)
        let cells = (0..<layers.numberOfRows).compactMap {
            layers.view(atColumn: 0, row: $0, makeIfNecessary: true)
        }
        return try XCTUnwrap(cells.flatMap { descendants(in: $0) }.compactMap { $0 as? CaptureButton }
            .first { $0.accessibilityLabel() == label })
    }

    /// Stage a crop the way a canvas drag does: shipping has no crop fields.
    private func stageCrop(_ rect: NSRect, in controller: ScreenshotEditorController,
                           file: StaticString = #filePath, line: UInt = #line) throws {
        if !controller.cropOverlay.croppingEnabled {
            try button("Crop (C)", in: controller.root).performClick(nil)
        }
        XCTAssertTrue(controller.cropOverlay.croppingEnabled, file: file, line: line)
        controller.stageCropSelection(rect)
        XCTAssertEqual(controller.cropSelection, rect, file: file, line: line)
    }

    private func field(_ label: String, in view: NSView) throws -> NSTextField {
        // The quick format bar's size readout shares the inspector's "Text size" name.
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSTextField }
            .first { $0.accessibilityLabel() == label && !($0.superview is EditorTextQuickBar) })
    }

    /// Escape in the inline canvas editor: shipping commits (there is no Done).
    private func finishInlineText(in controller: ScreenshotEditorController) throws {
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.keyDown(with: try keyEvent(window: controller.window, keyCode: 53, characters: "\u{1b}"))
    }

    /// Types into the inline canvas editor the way AppKit reports it.
    private func typeInline(_ text: String, in controller: ScreenshotEditorController) throws {
        let editor = try textView("Edit text on canvas", in: controller.root)
        editor.string = text
        controller.textDidChange(Notification(name: NSText.didChangeNotification, object: editor))
    }

    private func textView(_ label: String, in view: NSView) throws -> NSTextView {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSTextView }
            .first { $0.accessibilityLabel() == label })
    }

    private func showLayers(in view: NSView) throws {
        try hideExportSettings(in: view)
        let sections = try segmented("Editor section", in: view)
        sections.selectedSegment = 1
        _ = sections.sendAction(sections.action, to: sections.target)
        // Inspector fixtures need a selected layer; opening the editor no
        // longer supplies one implicitly. Preserve any explicit selection.
        let layers = try table("Screenshot layers", in: view)
        if layers.selectedRow == -1 && layers.numberOfRows > 0 {
            layers.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        }
    }

    private func showGeometry(in view: NSView) throws {
        try hideExportSettings(in: view)
        let sections = try segmented("Editor section", in: view)
        sections.selectedSegment = 0
        _ = sections.sendAction(sections.action, to: sections.target)
    }

    private func exportSettingsPanel(in view: NSView) throws -> NSView {
        try XCTUnwrap(descendants(in: view).first {
            !($0 is CaptureButton) && $0.accessibilityLabel() == "Export settings" })
    }

    private func exportDisclosure(in view: NSView) throws -> CaptureButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? CaptureButton }
            .first { $0.accessibilityLabel() == "Export settings" })
    }

    /// Canvas tests keep their historical viewport: collapse the export settings.
    private func hideExportSettings(in view: NSView) throws {
        let panel = try exportSettingsPanel(in: view)
        if !panel.isHidden { try exportDisclosure(in: view).performClick(nil) }
    }

    private func copyButton(in view: NSView) throws -> CaptureButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? CaptureButton }
            .first { $0.title == "Copy image" || $0.title == "Copied" })
    }

    private func saveAsNewSwitch(in view: NSView) throws -> EditorMakeCopySwitch {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? EditorMakeCopySwitch }
            .first { $0.accessibilityLabel() == "Save as new file" })
    }

    private func temporaryFolder() throws -> URL {
        let folder = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        return folder
    }

    private func chooseZoomPreset(_ title: String, in view: NSView) throws {
        let control = try popup("Canvas zoom preset", in: view)
        XCTAssertNotNil(control.item(withTitle: title))
        control.selectItem(withTitle: title)
        _ = control.sendAction(control.action, to: control.target)
    }

    /// Compress with Export settings open: the automatic comparison encodes
    /// its After side once the refresh delay passes.
    private func showComparison(_ controller: ScreenshotEditorController, _ worker: FakeEditorWorker? = nil,
                                file: StaticString = #filePath, line: UInt = #line) throws {
        try showOutput(in: controller.root)
        let quality = try popup("Save quality", in: controller.root)
        if quality.indexOfSelectedItem != 1 {
            quality.selectItem(at: 1)
            _ = quality.sendAction(quality.action, to: quality.target)
        }
        waitUntil(timeout: 5) { !controller.comparisonPending && controller.compareView.afterImage != nil }
        XCTAssertTrue(controller.comparisonVisible, file: file, line: line)
        XCTAssertFalse(controller.compareView.isHidden, file: file, line: line)
    }

    /// Open the export bar's settings disclosure (idempotent).
    private func showOutput(in view: NSView) throws {
        let panel = try exportSettingsPanel(in: view)
        if panel.isHidden { try exportDisclosure(in: view).performClick(nil) }
    }

    private func showDraw(in view: NSView) throws {
        try hideExportSettings(in: view)
        let sections = try segmented("Editor section", in: view)
        sections.selectedSegment = 2
        _ = sections.sendAction(sections.action, to: sections.target)
    }

    /// Scrolls the selected layer's Properties to their end.
    private func scrollLayerPropertiesEnd(in view: NSView) throws {
        let control = try field("Shift rotation snap", in: view)
        let scroll = try XCTUnwrap(control.enclosingScrollView)
        let document = try XCTUnwrap(scroll.documentView)
        let bottom = max(0, document.bounds.height - scroll.contentView.bounds.height)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: bottom))
        scroll.reflectScrolledClipView(scroll.contentView)
        view.layoutSubtreeIfNeeded()
    }

    private func scrollLayersTop(in view: NSView) throws {
        let control = try field("Shift rotation snap", in: view)
        let scroll = try XCTUnwrap(control.enclosingScrollView)
        scroll.contentView.scroll(to: .zero)
        scroll.reflectScrolledClipView(scroll.contentView)
        view.layoutSubtreeIfNeeded()
    }

    private func popup(_ label: String, in view: NSView) throws -> NSPopUpButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSPopUpButton }
            .first { $0.accessibilityLabel() == label })
    }

    private func segmented(_ label: String, in view: NSView) throws -> NSSegmentedControl {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSSegmentedControl }
            .first { $0.accessibilityLabel() == label })
    }

    private func table(_ label: String, in view: NSView) throws -> NSTableView {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSTableView }
            .first { $0.accessibilityLabel() == label })
    }

    private func keyEvent(window: NSWindow, keyCode: UInt16, characters: String,
                          modifiers: NSEvent.ModifierFlags = []) throws -> NSEvent {
        try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers,
            timestamp: 0, windowNumber: window.windowNumber, context: nil,
            characters: characters, charactersIgnoringModifiers: characters,
            isARepeat: false, keyCode: keyCode))
    }

    private func labels(in view: NSView) -> [String] {
        descendants(in: view).compactMap { ($0 as? NSTextField)?.stringValue }
    }

    private func descendants(in view: NSView) -> [NSView] {
        view.subviews + view.subviews.flatMap { descendants(in: $0) }
    }

    private func canvasPreviewImage(in view: NSView) throws -> CGImage {
        let preview = try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSImageView }
            .first { $0.accessibilityLabel() == "Edited screenshot preview" })
        return try XCTUnwrap(preview.image?.cgImage(forProposedRect: nil, context: nil, hints: nil))
    }

    private func waitUntil(timeout: TimeInterval = 2, _ predicate: () -> Bool) {
        let deadline = Date().addingTimeInterval(timeout)
        while !predicate() && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.01))
        }
        XCTAssertTrue(predicate())
    }

    private func settle(_ window: NSWindow) {
        waitUntil { window.isVisible }
        RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        window.display()
    }

    private func render(_ view: NSView, name: String) throws {
        view.window?.display(); view.layoutSubtreeIfNeeded()
        guard let directory = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] else { return }
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let url = URL(fileURLWithPath: directory).appendingPathComponent("\(name).png")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(),
                                                withIntermediateDirectories: true)
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: url)
    }

    private func writeTiff(url: URL, width: Int, height: Int, bytes: [UInt8],
                           colorSpace: CGColorSpace, bitsPerPixel: Int,
                           alpha: CGImageAlphaInfo, orientation: Int? = nil) throws {
        let bytesPerRow = width * bitsPerPixel / 8
        let provider = try XCTUnwrap(CGDataProvider(data: Data(bytes) as CFData))
        let image = try XCTUnwrap(CGImage(width: width, height: height, bitsPerComponent: 8,
            bitsPerPixel: bitsPerPixel, bytesPerRow: bytesPerRow, space: colorSpace,
            bitmapInfo: CGBitmapInfo(rawValue: alpha.rawValue), provider: provider,
            decode: nil, shouldInterpolate: false, intent: .defaultIntent))
        let destination = try XCTUnwrap(CGImageDestinationCreateWithURL(
            url as CFURL, "public.tiff" as CFString, 1, nil))
        var properties: [CFString: Any] = [:]
        if let orientation { properties[kCGImagePropertyOrientation] = orientation }
        CGImageDestinationAddImage(destination, image, properties as CFDictionary)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
    }

    private func makeHistoryFixture(transparentOrigin: Bool = false) throws
        -> (root: URL, history: URL, drafts: URL, id: String) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let history = root.appendingPathComponent("History")
        let drafts = root.appendingPathComponent("editor-drafts")
        let id = UUID().uuidString.lowercased()
        let entry = history.appendingPathComponent(id)
        try FileManager.default.createDirectory(at: entry, withIntermediateDirectories: true)
        let image = CGImage.fixture(width: 7, height: 3, transparentOrigin: transparentOrigin)
        let encoded = NSMutableData()
        let destination = try XCTUnwrap(CGImageDestinationCreateWithData(
            encoded, "public.png" as CFString, 1, nil))
        CGImageDestinationAddImage(destination, image, nil)
        XCTAssertTrue(CGImageDestinationFinalize(destination))
        let png = encoded as Data
        try png.write(to: entry.appendingPathComponent("capture.png"))
        try png.write(to: entry.appendingPathComponent("preview.png"))
        let metadata: [String: Any] = [
            "id": id, "kind": "screenshot", "preview_url": "capture-history://\(id)/preview",
            "full_url": "capture-history://\(id)/full", "width": 7, "height": 3,
            "size_bytes": png.count, "created_at": "2026-09-20T00:00:00Z",
            "mode": "region", "saved_path": NSNull(),
        ]
        try JSONSerialization.data(withJSONObject: metadata, options: [.sortedKeys])
            .write(to: entry.appendingPathComponent("metadata.json"))
        return (root, history, drafts, id)
    }

    private func rgba(_ image: CGImage, x: Int, y: Int) -> [UInt8] {
        guard let data = image.dataProvider?.data,
              let pointer = CFDataGetBytePtr(data) else { return [] }
        let offset = y * image.bytesPerRow + x * 4
        return Array(UnsafeBufferPointer(start: pointer + offset, count: 4))
    }

    private func renderedAlphaRange(_ image: CGImage) -> ClosedRange<UInt8> {
        var grayAlpha = [UInt8](repeating: 0, count: image.width * image.height * 2)
        let rendered = grayAlpha.withUnsafeMutableBytes { storage -> Bool in
            guard let base = storage.baseAddress,
                  let context = CGContext(data: base, width: image.width, height: image.height,
                                          bitsPerComponent: 8, bytesPerRow: image.width * 2,
                                          space: CGColorSpaceCreateDeviceGray(),
                                          bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
            return true
        }
        guard rendered else { return 0...0 }
        let alpha = stride(from: 1, to: grayAlpha.count, by: 2).map { grayAlpha[$0] }
        return (alpha.min() ?? 0)...(alpha.max() ?? 0)
    }
}

/// Stand-in for the removed Draw tool popup: the rail with its Shapes flyout
/// and Eraser modes picks tools now (`selectDrawTool`); the calls keep the
/// popup's shape so tool-driven tests read the same.
private final class DrawToolChoice {
    private static let titles = ["Rectangle", "Ellipse", "Line", "Arrow", "Pen", "Wand",
                                 "Erase", "Restore", "Text", "Triangle", "Diamond", "Star"]
    private let controller: ScreenshotEditorController
    private var chosen: EditorDrawOverlay.Shape?
    let action: Selector? = nil
    let target: AnyObject? = nil

    init(_ controller: ScreenshotEditorController) { self.controller = controller }

    func selectItem(withTitle title: String) {
        chosen = Self.titles.firstIndex(of: title).map { EditorDrawOverlay.Shape.allCases[$0] }
    }

    func selectItem(at index: Int) { chosen = EditorDrawOverlay.Shape.allCases[index] }

    @discardableResult func sendAction(_ action: Selector?, to target: Any?) -> Bool {
        guard let chosen else { return false }
        controller.selectDrawTool(chosen)
        return true
    }
}

/// Script the cell's synchronous tracking loop without posting events to the
/// window server. The real TokenSlider.mouseDown still owns gesture identity.
private final class ScriptedCurveSliderCell: NSSliderCell {
    var values: [Double] = []

    override func trackMouse(with event: NSEvent, in cellFrame: NSRect,
                             of controlView: NSView, untilMouseUp flag: Bool) -> Bool {
        guard let slider = controlView as? NSSlider else { return false }
        for value in values {
            slider.doubleValue = value
            _ = slider.sendAction(slider.action, to: slider.target)
        }
        return true
    }
}

private final class FakeEditorWorker: EditorWorking {
    var copiedClipboards: [NativeEditorLayerClipboard] = []
    var pastedClipboards: [NativeEditorLayerClipboard] = []

    func copyLayer(_ object: [String: Any], completion: @escaping (Result<(EditorPresentation, NativeEditorLayerClipboard), Error>) -> Void) {
        let clipboard = NativeEditorLayerClipboard()
        request(object) { result in
            completion(result.map { presentation in
                self.copiedClipboards.append(clipboard)
                return (presentation, clipboard)
            })
        }
    }

    func pasteLayer(_ clipboard: NativeEditorLayerClipboard, request object: [String: Any],
                    completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        pastedClipboards.append(clipboard)
        var object = object
        object["operation"] = "paste_layer"
        request(object, completion: completion)
    }

    var snapshot: NativeEditorSnapshot
    var requests: [[String: Any]] = []
    /// Undo keys of live requests, in order (their inner requests are in `requests`).
    var liveKeys: [String] = []
    var drawingPreviews: [[String: Any]] = []
    var deferDrawingPreviews = false
    private var pendingDrawingPreview: ((Result<EditorDrawingPreview, Error>) -> Void)?
    var encodes: [[String: Any]] = []
    var saves: [[String: Any]] = []
    var originalSaves: [[String: Any]] = []
    var imports: [(image: EditorDecodedImage, selectedID: String?, point: CGPoint?)] = []
    var openArtifactIDs: [String] = []
    var closeCount = 0
    var draftsRoot: String?
    var failOperation: String?
    var failLayerAction: String?
    var failureMessage = "fixture save failed"
    var deferRequests = false
    var deferEncodes = false
    var failEncode = false
    var saveResult: Result<EditorSavePresentation, Error> = .success(.saved(path: "/output/edited.png"))
    var saveOriginalResult: Result<EditorSavePresentation, Error> = .success(.saved(path: "/exports/original.png"))
    var exportSaves: [[String: Any]] = []
    var deferExportSaves = false
    private var pendingExportSaveCompletion: ((Result<EditorExportSaved, Error>) -> Void)?
    var exportSaveResult: Result<EditorExportSaved, Error> = .success(EditorExportSaved(
        path: "/output/edited.png", artifactID: "saved-id", sizeBytes: 12_345, warning: nil,
        notice: "Saved /output/edited.png"))
    var estimates: [[String: Any]] = []
    var estimateResult: Result<EditorEstimate, Error> = .success(EditorEstimate(bytes: 12_345, baselineBytes: nil))
    var compares: [[String: Any]] = []
    var failCompare = false
    var deferCompares = false
    private var pendingCompareCompletion: ((Result<EditorOutputPresentation, Error>) -> Void)?
    var importLayerID = "imported-layer"
    var failImport = false
    var importedSnapshot: NativeEditorSnapshot?
    var response: (([String: Any]) -> NativeEditorSnapshot?)?
    var terminationResult: Result<Void, Error> = .success(())
    var terminationGate: DispatchSemaphore?
    var onTermination: () -> Void = {}
    /// Background autosaves; they never appear in `requests`.
    var autosaves = 0
    /// What an autosave returns; nil keeps `snapshot`.
    var autosavedSnapshot: NativeEditorSnapshot?
    var onAutosave: () -> Void = {}
    var onClose: () -> Void = {}
    var terminationTextInputs: [EditorTerminationTextInput?] = []
    private var pendingCompletion: ((Result<EditorPresentation, Error>) -> Void)?
    private var pendingEncodeCompletion: ((Result<Data, Error>) -> Void)?

    init(snapshot: NativeEditorSnapshot) { self.snapshot = snapshot }

    func open(historyRoot: String, draftsRoot: String, artifactID: String,
              completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        self.draftsRoot = draftsRoot
        openArtifactIDs.append(artifactID)
        completion(.success(EditorPresentation(snapshot: snapshot,
            image: CGImage.fixture(width: Int(snapshot.width), height: Int(snapshot.height)))))
    }

    func request(_ live: [String: Any],
                 completion: @escaping (Result<EditorPresentation, Error>) -> Void) {
        // Live inspector edits wrap a layer or text request with an undo key.
        var object = live
        if live["operation"] as? String == "live", let inner = live["request"] as? [String: Any] {
            object = inner
            liveKeys.append(live["key"] as? String ?? "")
        }
        requests.append(object)
        if object["operation"] as? String == failOperation {
            completion(.failure(AppBridgeError.backend(failureMessage))); return
        }
        if let edit = object["edit"] as? [String: Any],
           edit["action"] as? String == failLayerAction {
            completion(.failure(AppBridgeError.backend(failureMessage))); return
        }
        if deferRequests {
            pendingCompletion = completion
            return
        }
        if let returnedSnapshot = response?(object) { snapshot = returnedSnapshot }
        completion(.success(EditorPresentation(snapshot: snapshot,
            image: CGImage.fixture(width: Int(snapshot.width), height: Int(snapshot.height)))))
    }

    func previewDrawing(_ object: [String: Any], completion: @escaping (Result<EditorDrawingPreview, Error>) -> Void) {
        drawingPreviews.append(object)
        if deferDrawingPreviews { pendingDrawingPreview = completion }
        else { completion(.failure(AppBridgeError.backend("Fixture has no drawing pixel renderer."))) }
    }

    func completeDrawingPreview(geometry: [String: Any]? = nil) {
        let completion = pendingDrawingPreview; pendingDrawingPreview = nil
        completion?(Result {
            try EditorDrawingPreview(image: CGImage.fixture(width: Int(snapshot.width), height: Int(snapshot.height)),
                geometry: geometry ?? ["selection_outlines": snapshot.layers.reduce(into: [String: [[String: Double]]]()) { result, layer in
                    result[layer.id] = layer.selectionOutline?.map { ["x": Double($0.x), "y": Double($0.y)] }
                }, "guides": []])
        })
    }

    func completePending(with snapshot: NativeEditorSnapshot) {
        self.snapshot = snapshot
        let completion = pendingCompletion
        pendingCompletion = nil
        completion?(.success(EditorPresentation(snapshot: snapshot,
            image: CGImage.fixture(width: Int(snapshot.width), height: Int(snapshot.height)))))
    }

    func completePendingFailure(_ message: String = "fixture request failed") {
        let completion = pendingCompletion
        pendingCompletion = nil
        completion?(.failure(AppBridgeError.backend(message)))
    }

    func encode(_ options: [String: Any],
                completion: @escaping (Result<Data, Error>) -> Void) {
        encodes.append(options)
        if failEncode {
            completion(.failure(AppBridgeError.backend(failureMessage))); return
        }
        if deferEncodes {
            pendingEncodeCompletion = completion; return
        }
        completion(.success(output().data))
    }

    func completePendingEncode() {
        let completion = pendingEncodeCompletion
        pendingEncodeCompletion = nil
        completion?(failEncode ? .failure(AppBridgeError.backend(failureMessage)) : .success(output().data))
    }

    func saveNew(_ request: [String: Any],
                 completion: @escaping (Result<EditorSavePresentation, Error>) -> Void) {
        saves.append(request)
        completion(saveResult)
    }

    func saveOriginal(_ request: [String: Any],
                      completion: @escaping (Result<EditorSavePresentation, Error>) -> Void) {
        originalSaves.append(request)
        completion(saveOriginalResult)
    }

    func save(_ request: [String: Any],
              completion: @escaping (Result<EditorExportSaved, Error>) -> Void) {
        exportSaves.append(request)
        if deferExportSaves { pendingExportSaveCompletion = completion; return }
        completion(exportSaveResult)
    }

    func completePendingExportSave() {
        let completion = pendingExportSaveCompletion
        pendingExportSaveCompletion = nil
        completion?(exportSaveResult)
    }

    func estimate(_ request: [String: Any],
                  completion: @escaping (Result<EditorEstimate, Error>) -> Void) {
        estimates.append(request)
        completion(estimateResult)
    }

    func compare(_ options: [String: Any],
                 completion: @escaping (Result<EditorOutputPresentation, Error>) -> Void) {
        compares.append(options)
        if failCompare { completion(.failure(AppBridgeError.backend(failureMessage))); return }
        if deferCompares { pendingCompareCompletion = completion; return }
        completion(.success(output()))
    }

    func completePendingCompare() {
        let completion = pendingCompareCompletion
        pendingCompareCompletion = nil
        completion?(.success(output()))
    }

    func importImage(_ image: EditorDecodedImage, selectedID: String?, point: CGPoint?,
                     completion: @escaping (Result<EditorImportPresentation, Error>) -> Void) {
        importImages([image], selectedID: selectedID, point: point, completion: completion)
    }

    func importImages(_ images: [EditorDecodedImage], selectedID: String?, point: CGPoint?,
                      completion: @escaping (Result<EditorImportPresentation, Error>) -> Void) {
        imports.append(contentsOf: images.map { ($0, selectedID, point) })
        if failImport {
            completion(.failure(AppBridgeError.backend(failureMessage))); return
        }
        if let importedSnapshot { snapshot = importedSnapshot }
        completion(.success(EditorImportPresentation(layerID: importLayerID,
            presentation: EditorPresentation(snapshot: snapshot,
                image: CGImage.fixture(width: Int(snapshot.width), height: Int(snapshot.height))))))
    }

    private func output() -> EditorOutputPresentation {
        EditorOutputPresentation(data: Data(repeating: 0x5a, count: 12_345),
            image: CGImage.fixture(width: Int(snapshot.width), height: Int(snapshot.height)))
    }

    func autosaveDraft(completion: @escaping (Result<NativeEditorSnapshot, Error>) -> Void) {
        autosaves += 1
        onAutosave()
        if failOperation == "autosave_draft" {
            completion(.failure(AppBridgeError.backend(failureMessage))); return
        }
        if let autosavedSnapshot { snapshot = autosavedSnapshot }
        completion(.success(snapshot))
    }

    func close() { closeCount += 1; onClose() }
    func prepareForTermination(textInput: EditorTerminationTextInput? = nil) -> Result<Void, Error> {
        terminationTextInputs.append(textInput)
        onTermination()
        terminationGate?.wait()
        return terminationResult
    }
}

private extension CGImage {
    static func fixture(width: Int, height: Int, transparentOrigin: Bool = false) -> CGImage {
        let bytes = (0..<width * height).flatMap { index -> [UInt8] in
            let x = index % width, y = index / width
            return [UInt8(truncatingIfNeeded: x * 31), UInt8(truncatingIfNeeded: y * 71), 19,
                    transparentOrigin && index == 0 ? 0 : 255]
        }
        let provider = CGDataProvider(data: Data(bytes) as CFData)!
        return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
            bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue), provider: provider,
            decode: nil, shouldInterpolate: false, intent: .defaultIntent)!
    }
}

// MARK: - Canvas interactions: drop guides, Expand canvas and curve editing

extension ScreenshotEditorTests {
    private func curveHandlesValue(slider: Bool = true, bend: Double = 0,
                                   controls: [[String: Double]] = []) -> [String: Any] {
        ["start": ["x": 180.0, "y": 150.0], "end": ["x": 580.0, "y": 150.0], "controls": controls,
         "starters": controls.isEmpty ? [["x": 280.0, "y": 150.0], ["x": 380.0, "y": 150.0],
                                         ["x": 480.0, "y": 150.0]] : [],
         "bend_percent": bend, "slider": slider,
         "straighten_label": "Straighten line",
         "path": [["x": 180.0, "y": 150.0], ["x": 580.0, "y": 150.0]]]
    }

    private func expandValue() -> [String: Any] {
        ["edges": ["right"], "rect": ["x": 0.0, "y": 0.0, "width": 725.0, "height": 360.0],
         "gaps": [["x": 640.0, "y": 294.0, "width": 85.0, "height": 12.0]],
         "bounds": ["x": 515.0, "y": 294.0, "width": 210.0, "height": 12.0],
         "anchor": ["x": 640.0, "y": 300.0], "anchor_edge": "right"]
    }

    private func fittedController(_ worker: FakeEditorWorker,
                                  decoder: @escaping (URL) throws -> EditorDecodedImage = { _ in
                                      throw AppBridgeError.invalidResponse
                                  }) -> ScreenshotEditorController {
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker,
                                                    imageDecoder: decoder)
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        controller.window.setContentSize(NSSize(width: 1000, height: 600))
        controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
        return controller
    }

    func testCanvasSnapshotParsesCurveHandlesAndExpandPreviewsLeniently() throws {
        let parsed = snapshot(id: "shot", layers: [shapeLayer(id: "line", x: 180, y: 150)], extra: [
            "curve_handles": ["line": curveHandlesValue(), "broken": ["start": "nope"]],
            "canvas_expand": ["line": expandValue(), "broken": ["edges": ["sideways"]]],
        ])
        let handles = try XCTUnwrap(parsed.curveHandles["line"])
        XCTAssertEqual(handles.starters.count, 3)
        XCTAssertTrue(handles.slider)
        XCTAssertEqual(handles.straightenLabel, "Straighten line")
        XCTAssertNil(parsed.curveHandles["broken"])
        let expand = try XCTUnwrap(parsed.canvasExpand["line"])
        XCTAssertEqual(expand.edges, [.right])
        XCTAssertEqual(expand.anchor, CGPoint(x: 640, y: 300))
        XCTAssertEqual(expand.anchorEdge, .right)
        XCTAssertNil(parsed.canvasExpand["broken"])
        XCTAssertTrue(snapshot(id: "legacy").curveHandles.isEmpty, "older fixtures omit the fields")
    }

    func testRealCanvasQueriesReturnSharedDropGuidesAndCurveHits() throws {
        let document: [String: Any] = ["width": 640.0, "height": 360.0, "background": NSNull(), "elements": [[
            "kind": "shape", "id": "line", "x": 180.0, "y": 150.0, "locked": false, "visible": true,
            "opacity": 100.0, "blendMode": "source-over", "shape": "line", "endX": 580.0, "endY": 150.0,
            "controls": [], "style": ["color": "#ff3b5c", "fill": NSNull(), "strokeWidth": 8.0],
        ]]]
        let json = String(decoding: try JSONSerialization.data(withJSONObject: document, options: [.sortedKeys]),
                          as: UTF8.self)
        let guide = try NativeEditorCanvas.dropGuide(documentJSON: json, selectedID: nil,
                                                     point: CGPoint(x: 320, y: 4))
        XCTAssertEqual(guide.placement, "top")
        XCTAssertEqual(guide.label, "Place above")
        XCTAssertEqual(guide.target, CGRect(x: 0, y: 0, width: 640, height: 360))
        let fallback = try NativeEditorCanvas.dropGuide(documentJSON: json, selectedID: nil, point: nil)
        XCTAssertEqual(fallback.label, "Place below")
        let hit = try NativeEditorCanvas.curveHit(documentJSON: json, layerID: "line",
                                                  point: CGPoint(x: 380, y: 152), radius: 10)
        XCTAssertEqual(hit.handleKind, "starter_control")
        XCTAssertEqual(hit.handleIndex, 1)
        XCTAssertEqual(hit.hint, "Drag a dot to curve · Double-click the path to add points")
        let path = try NativeEditorCanvas.curveHit(documentJSON: json, layerID: "line",
                                                   point: CGPoint(x: 230, y: 151), radius: 10)
        XCTAssertNil(path.handle)
        XCTAssertTrue(path.onPath)
        XCTAssertEqual(path.hint, "Double-click to add a curve point")
        let moved = try NativeEditorCanvas.curvePreview(documentJSON: json, layerID: "line",
            handle: ["kind": "starter_control", "index": 1], point: CGPoint(x: 380, y: 230))
        XCTAssertEqual(moved.controls.count, 3)
        XCTAssertEqual(moved.controls[1], CGPoint(x: 380, y: 230))
        XCTAssertFalse(moved.slider)
        XCTAssertTrue(NativeEditorCanvas.isSupportedImage(URL(fileURLWithPath: "/tmp/a.PNG")))
        XCTAssertFalse(NativeEditorCanvas.isSupportedImage(URL(fileURLWithPath: "/tmp/notes.txt")))
    }

    func testRealHeldCanvasCurvePixelsCancelWithoutDraftChangesAtBothSizes() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fixture = try makeHistoryFixture()
            defer { try? FileManager.default.removeItem(at: fixture.root) }
            let worker = EditorWorker()
            let opened = expectation(description: "curve fixture")
            worker.open(historyRoot: fixture.history.path, draftsRoot: fixture.drafts.path, artifactID: fixture.id) {
                result in XCTAssertNotNil(try? result.get()); opened.fulfill()
            }
            wait(for: [opened], timeout: 5)
            func request(_ object: [String: Any]) throws -> EditorPresentation {
                let done = expectation(description: "curve request")
                var response: Result<EditorPresentation, Error>?
                worker.request(object) { result in response = result; done.fulfill() }
                wait(for: [done], timeout: 5)
                return try XCTUnwrap(response).get()
            }
            _ = try request(["operation": "resize_canvas", "width": 640, "height": 360])
            _ = try request(["operation": "create_open_shape", "shape": "line",
                "start": ["x": 180, "y": 150], "end": ["x": 580, "y": 150],
                "style": ["color": "#ff3b5c", "fill": NSNull(), "strokeWidth": 8]])
            _ = try request(["operation": "save_draft", "updated_at_ms": 6000])
            worker.close(); EditorWorker.flush()
            let manifest = fixture.drafts.appendingPathComponent(fixture.id).appendingPathComponent("manifest.json")
            let before = try Data(contentsOf: manifest)
            let live = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!, worker: live)
            defer { controller.window.orderOut(nil); live.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            try showLayers(in: controller.root)
            let accepted = controller.state.snapshot
            for (width, height, label) in [(1000, 646, "normal"), (860, 600, "minimum")] {
                controller.window.setContentSize(NSSize(width: CGFloat(width), height: CGFloat(height)))
                controller.windowDidResize(Notification(name: NSWindow.didResizeNotification))
                controller.root.layoutSubtreeIfNeeded()
                let overlay = controller.selectionOverlay
                let rect = overlay.presentedImageRect, scale = rect.width / 640
                let start = CGPoint(x: rect.minX + 380 * scale, y: rect.minY + 150 * scale)
                let end = CGPoint(x: start.x, y: rect.minY + 230 * scale)
                overlay.begin(at: start); overlay.drag(to: end)
                waitUntil { overlay.pixelPreviewVisible }
                // The midpoint between the first two controls is (330,190),
                // independently distinguishing a curved frame from the old straight line.
                let frame = try canvasPreviewImage(in: controller.root)
                XCTAssertEqual(rgba(frame, x: 330, y: 190), [255, 59, 92, 255])
                XCTAssertEqual(rgba(frame, x: 330, y: 150), [247, 247, 245, 255])
                XCTAssertEqual(controller.state.snapshot, accepted)
                XCTAssertEqual(try Data(contentsOf: manifest), before)
                try render(controller.root, name: "screenshot-editor-curve-active-\(label)-\(appearance)")
                overlay.cancelGesture()
                XCTAssertFalse(overlay.pixelPreviewVisible)
                let restored = try canvasPreviewImage(in: controller.root)
                XCTAssertEqual(rgba(restored, x: 330, y: 150), [255, 59, 92, 255])
                XCTAssertEqual(rgba(restored, x: 330, y: 190), [247, 247, 245, 255])
                XCTAssertEqual(controller.state.snapshot, accepted)
                XCTAssertEqual(try Data(contentsOf: manifest), before)
            }
        }
    }

    func testSelectionOverlayCurveDotsDragOnceOnReleaseAndClicksNeverEdit() throws {
        let overlay = EditorSelectionOverlay(frame: NSRect(x: 0, y: 0, width: 400, height: 200))
        overlay.canvasSize = NSSize(width: 400, height: 200)
        overlay.selectionEnabled = true
        overlay.selectedLayerID = "line"
        let handles = try XCTUnwrap(NativeCurveHandles(curveHandlesValue()))
        overlay.curveHandles = handles
        var queries: [(String, CGPoint)] = []
        overlay.curveHitTest = { id, point, _ in
            queries.append((id, point))
            return NativeCurveHit(handle: ["kind": "starter_control", "index": 1], hint: nil,
                                  onPath: true, closest: point)
        }
        var previews = 0
        overlay.curvePreviewer = { _, _, _ in previews += 1; return handles }
        var edits: [(String, [String: Any])] = []
        overlay.onCurve = { id, edit in edits.append((id, edit)) }
        overlay.begin(at: CGPoint(x: 200, y: 100))
        XCTAssertEqual(queries.first?.0, "line")
        XCTAssertEqual(overlay.curvePreview, handles)
        overlay.drag(to: CGPoint(x: 201, y: 101))
        XCTAssertEqual(previews, 0, "sub-threshold movement keeps the dots still")
        overlay.drag(to: CGPoint(x: 200, y: 140))
        XCTAssertEqual(previews, 1)
        XCTAssertTrue(edits.isEmpty, "dragging previews without committing")
        overlay.end(at: CGPoint(x: 200, y: 140))
        XCTAssertEqual(edits.count, 1)
        let edit = try XCTUnwrap(edits.first)
        XCTAssertEqual(edit.0, "line")
        XCTAssertEqual(edit.1["kind"] as? String, "move")
        XCTAssertEqual((edit.1["handle"] as? [String: Any])?["index"] as? Int, 1)
        XCTAssertEqual((edit.1["point"] as? [String: Double])?["y"], 140)
        XCTAssertNil(overlay.curvePreview)
        overlay.begin(at: CGPoint(x: 200, y: 100)); overlay.end(at: CGPoint(x: 201, y: 100))
        XCTAssertEqual(edits.count, 1, "a click on a dot never edits")
        overlay.begin(at: CGPoint(x: 200, y: 100)); overlay.cancelGesture()
        overlay.end(at: CGPoint(x: 200, y: 160))
        XCTAssertEqual(edits.count, 1, "Escape cancels the drag")
    }

    func testExpandCanvasActionSitsPastTheOverflowEdgeAndSubmitsOneEdit() throws {
        _ = NSApplication.shared
        let base = layer(id: "background", name: "Original", x: 0, y: 0, visible: true, locked: true, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(
            id: "shot", layers: [base, shapeLayer(id: "hanging", x: 520, y: 300)],
            extra: ["canvas_expand": ["hanging": expandValue()]]))
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        try showLayers(in: controller.root)
        let layerList = try table("Screenshot layers", in: controller.root)
        layerList.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        let action = try XCTUnwrap(controller.expandCanvasButton)
        let overlay = controller.selectionOverlay
        XCTAssertFalse(action.isHidden)
        XCTAssertEqual(action.title, "Expand canvas")
        XCTAssertTrue(overlay.bounds.insetBy(dx: 3, dy: 3).contains(action.frame))
        let image = overlay.presentedImageRect, scale = image.width / 640
        XCTAssertEqual(action.frame.midY, image.minY + 300 * scale, accuracy: 1)
        // Past the ghost's far side (725 document units), never over the layer.
        let expectedX = min(image.minX + 725 * scale + NativeEditorCanvas.expandGap + action.frame.width / 2,
                            overlay.bounds.maxX - 4 - action.frame.width / 2)
        XCTAssertEqual(action.frame.midX, expectedX, accuracy: 1)
        overlay.reducedMotion = { false }
        overlay.updateHover(at: CGPoint(x: action.frame.midX, y: action.frame.midY))
        XCTAssertTrue(overlay.expandArmed, "hovering the action shows the ghost")
        XCTAssertTrue(overlay.isExpandAnimating, "the armed ghost breathes with blooms and particles")
        overlay.display()
        overlay.updateHover(at: nil)
        XCTAssertFalse(overlay.expandArmed)
        XCTAssertFalse(overlay.isExpandAnimating)
        overlay.reducedMotion = { true }
        overlay.updateHover(at: CGPoint(x: action.frame.midX, y: action.frame.midY))
        XCTAssertTrue(overlay.expandArmed)
        XCTAssertFalse(overlay.isExpandAnimating, "reduced motion holds the ghost still")
        overlay.display()
        overlay.updateHover(at: nil)
        action.performClick(nil)
        waitUntil { worker.requests.count == 1 && !controller.state.busy }
        let request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "layer")
        XCTAssertEqual(request["id"] as? String, "hanging")
        XCTAssertEqual((request["edit"] as? [String: Any])?["action"] as? String, "expand_canvas")
        XCTAssertEqual(action.frame.size, NativeEditorCanvas.expandBaseSize)
        XCTAssertEqual(NativeEditorCanvas.expandActionScale(ghost: CGRect(x: 0, y: 0, width: 725, height: 360),
                                                            displayScale: 1.0), 1.0, accuracy: 0.001)
        let zoomedOutScale = NativeEditorCanvas.expandActionScale(ghost: CGRect(x: 0, y: 0, width: 725, height: 360),
                                                                  displayScale: 0.08)
        XCTAssertEqual(zoomedOutScale, 0.78, accuracy: 0.001,
                       "Expand canvas shrinks gently when zoomed way out without becoming tiny")
        layerList.selectRowIndexes(IndexSet(integer: 1), byExtendingSelection: false)
        XCTAssertTrue(action.isHidden, "fitting layers show no action")
    }

    func testCurveInspectorUsesContinuousBendAndStraightensMultiPointStrokes() throws {
        _ = NSApplication.shared
        let base = layer(id: "background", name: "Original", x: 0, y: 0, visible: true, locked: true, opacity: 100)
        let straight = snapshot(id: "shot", layers: [base, shapeLayer(id: "line", x: 180, y: 150)],
                                extra: ["curve_handles": ["line": curveHandlesValue()]])
        let worker = FakeEditorWorker(snapshot: straight)
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        try showLayers(in: controller.root)
        let layerList = try table("Screenshot layers", in: controller.root)
        layerList.selectRowIndexes(IndexSet(integer: 0), byExtendingSelection: false)
        let curve = try XCTUnwrap(controller.curveControls)
        XCTAssertFalse(curve.isHidden)
        XCTAssertFalse(curve.bendSlider.isHidden)
        XCTAssertTrue(curve.bendSlider.isContinuous)
        XCTAssertTrue(curve.straightenButton.isHidden)
        XCTAssertNotNil(controller.selectionOverlay.curveHandles)
        curve.bendSlider.doubleValue = 40
        _ = curve.bendSlider.sendAction(curve.bendSlider.action, to: curve.bendSlider.target)
        waitUntil { worker.requests.count == 1 && !controller.state.busy }
        var edit = try XCTUnwrap((worker.requests.last?["edit"] as? [String: Any])?["edit"] as? [String: Any])
        XCTAssertEqual(edit["kind"] as? String, "bend")
        XCTAssertEqual(edit["bend"] as? Double, 0.4)
        worker.response = { _ in
            self.snapshot(id: "shot", layers: [base, self.shapeLayer(id: "line", x: 180, y: 150)],
                          extra: ["curve_handles": ["line": self.curveHandlesValue(
                            slider: false, controls: [["x": 280, "y": 150], ["x": 380, "y": 230],
                                                      ["x": 480, "y": 150]])]])
        }
        curve.bendSlider.doubleValue = 40
        _ = curve.bendSlider.sendAction(curve.bendSlider.action, to: curve.bendSlider.target)
        waitUntil { worker.requests.count == 2 && !controller.state.busy }
        XCTAssertTrue(curve.bendSlider.isHidden)
        XCTAssertFalse(curve.straightenButton.isHidden)
        XCTAssertEqual(curve.straightenButton.title, "Straighten line")
        curve.straightenButton.performClick(nil)
        waitUntil { worker.requests.count == 3 && !controller.state.busy }
        edit = try XCTUnwrap((worker.requests.last?["edit"] as? [String: Any])?["edit"] as? [String: Any])
        XCTAssertEqual(edit["kind"] as? String, "straighten")
    }

    func testCurvePointerTrackingCoalescesLivePreviewWithoutMergingSeparateDrags() throws {
        _ = NSApplication.shared
        let line = shapeLayer(id: "line", x: 180, y: 150)
        let initial = snapshot(id: "shot", layers: [line], extra: ["curve_handles": ["line": curveHandlesValue()]])
        let worker = FakeEditorWorker(snapshot: initial)
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        try showLayers(in: controller.root)
        let curve = try XCTUnwrap(controller.curveControls)
        let slider = curve.bendSlider
        slider.scrollToVisible(slider.bounds)
        XCTAssertTrue(controller.window.makeFirstResponder(slider))
        // NSApp.postEvent does not guarantee that AppKit's slider tracking
        // consumes synthetic drags. Test our tracking/queue policy through the
        // cell seam; real pointer delivery remains a physical-host gate.
        let target = slider.target
        let action = slider.action
        let cell = ScriptedCurveSliderCell()
        cell.minValue = slider.minValue; cell.maxValue = slider.maxValue
        cell.doubleValue = slider.doubleValue; cell.isContinuous = slider.isContinuous
        slider.cell = cell
        slider.target = target; slider.action = action
        worker.deferRequests = true
        let apply = curve.apply
        defer { curve.apply = apply }
        curve.apply = { edit, gesture in
            XCTAssertTrue(slider.isPointerTracking, "continuous actions arrive before pointer release")
            XCTAssertNotNil(gesture)
            let input = slider.doubleValue
            curve.setHandles(curve.handles, layerID: "line")
            XCTAssertEqual(slider.doubleValue, input, "a receipt during tracking must retain pointer input")
            apply(edit, gesture)
        }
        func drag(_ values: [Double]) throws {
            cell.values = values
            let down = try XCTUnwrap(NSEvent.mouseEvent(with: .leftMouseDown,
                location: slider.convert(NSPoint(x: slider.bounds.midX, y: slider.bounds.midY), to: nil),
                modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: controller.window.windowNumber, context: nil,
                eventNumber: 0, clickCount: 1, pressure: 1))
            slider.mouseDown(with: down)
            XCTAssertFalse(slider.isPointerTracking)
        }
        func bend() throws -> Double {
            let edit = try XCTUnwrap((worker.requests.last?["edit"] as? [String: Any])?["edit"] as? [String: Any])
            return try XCTUnwrap(edit["bend"] as? Double) * 100
        }
        try drag([-50, 60, 20])
        XCTAssertEqual(worker.requests.count, 1, "only one job runs; later pointer values coalesce")
        let first = try XCTUnwrap(worker.liveKeys.last)
        XCTAssertTrue(first.hasPrefix("curve:line:pointer:"))
        let latest = slider.doubleValue.rounded()
        XCTAssertEqual(try bend(), -50, "the first sample is in flight")
        XCTAssertEqual(latest, 20, "tracking retains the latest sample")
        worker.completePending(with: snapshot(id: "shot", layers: [line],
            extra: ["curve_handles": ["line": curveHandlesValue(bend: try bend())]]))
        waitUntil { worker.requests.count == 2 && controller.state.busy }
        XCTAssertEqual(try bend(), latest)
        XCTAssertEqual(worker.liveKeys.last, first, "a held drag shares its undo key")
        XCTAssertEqual(slider.doubleValue.rounded(), latest, "older receipts cannot reset newer input")
        worker.completePending(with: snapshot(id: "shot", layers: [line],
            extra: ["curve_handles": ["line": curveHandlesValue(bend: latest)]]))
        waitUntil { !controller.state.busy }
        XCTAssertEqual(worker.requests.count, 2, "release did not enqueue a duplicate")
        XCTAssertTrue(controller.window.firstResponder === slider)
        try drag([-80, 80])
        XCTAssertEqual(worker.requests.count, 3)
        let second = try XCTUnwrap(worker.liveKeys.last)
        XCTAssertNotEqual(first, second, "a second drag owns a new undo step")
        worker.completePendingFailure()
        XCTAssertFalse(controller.state.busy)
        XCTAssertEqual(slider.doubleValue, latest, "failure restores the last accepted bend")
        XCTAssertEqual(worker.requests.count, 3, "failure drops the queued last sample")
    }

    func testLockedCurvesKeepPropertiesButNotCanvasDots() throws {
        _ = NSApplication.shared
        for visible in [false, true] {
            var line = shapeLayer(id: "line", x: 180, y: 150)
            line["locked"] = true; line["visible"] = visible
            let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [line],
                extra: ["curve_handles": ["line": curveHandlesValue()]]))
            let controller = fittedController(worker)
            defer { controller.window.orderOut(nil) }
            try showLayers(in: controller.root)
            let curve = try XCTUnwrap(controller.curveControls)
            XCTAssertFalse(curve.isHiddenOrHasHiddenAncestor)
            XCTAssertTrue(curve.bendSlider.isEnabled)
            XCTAssertNil(controller.selectionOverlay.curveHandles)
            XCTAssertFalse(controller.selectionOverlay.rotationEnabled)
            XCTAssertFalse(controller.selectionOverlay.resizeEnabled)
            XCTAssertTrue(worker.requests.isEmpty, "showing locked fields is not an edit")
            worker.response = { _ in
                self.snapshot(id: "shot", layers: [line], extra: ["curve_handles": ["line":
                    self.curveHandlesValue(slider: false,
                        controls: [["x": 280, "y": 210], ["x": 480, "y": 110]])]])
            }
            curve.bendSlider.doubleValue = -35
            _ = curve.bendSlider.sendAction(curve.bendSlider.action, to: curve.bendSlider.target)
            waitUntil { worker.requests.count == 1 && !controller.state.busy }
            let edit = try XCTUnwrap((worker.requests.last?["edit"] as? [String: Any])?["edit"] as? [String: Any])
            XCTAssertEqual(edit["kind"] as? String, "bend")
            XCTAssertEqual(edit["bend"] as? Double, -0.35)
            XCTAssertEqual(worker.requests.last?["id"] as? String, "line")
            XCTAssertFalse(curve.straightenButton.isHiddenOrHasHiddenAncestor)
            XCTAssertTrue(curve.straightenButton.isEnabled)
            XCTAssertNil(controller.selectionOverlay.curveHandles)
            curve.straightenButton.scrollToVisible(curve.straightenButton.bounds)
            try render(controller.root, name: "screenshot-editor-locked-curve-\(visible)")
            curve.straightenButton.performClick(nil)
            waitUntil { worker.requests.count == 2 && !controller.state.busy }
            XCTAssertEqual(((worker.requests.last?["edit"] as? [String: Any])?["edit"] as? [String: Any])?["kind"] as? String,
                           "straighten")
            XCTAssertNil(controller.selectionOverlay.curveHandles)
            XCTAssertTrue(controller.state.snapshot?.layers.first?.locked == true)
        }
    }

    func testCurvePropertiesQueueDiscreteEditsWithoutLosingFocusOrResettingNewerInput() throws {
        _ = NSApplication.shared
        let line = shapeLayer(id: "line", x: 180, y: 150)
        let initial = snapshot(id: "shot", layers: [line], extra: ["curve_handles": ["line": curveHandlesValue()]])
        let worker = FakeEditorWorker(snapshot: initial)
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        try showLayers(in: controller.root)
        let curve = try XCTUnwrap(controller.curveControls)
        curve.bendSlider.scrollToVisible(curve.bendSlider.bounds)
        XCTAssertTrue(controller.window.makeFirstResponder(curve.bendSlider))
        worker.deferRequests = true
        for value in [50.0, 0.0, -35.0] {
            curve.bendSlider.doubleValue = value
            _ = curve.bendSlider.sendAction(curve.bendSlider.action, to: curve.bendSlider.target)
            XCTAssertTrue(curve.bendSlider.isEnabled)
            XCTAssertTrue(controller.window.firstResponder === curve.bendSlider)
        }
        XCTAssertEqual(worker.requests.count, 1, "later values wait for the worker")
        XCTAssertEqual(curve.bendValue.stringValue, "-35%")
        for (index, value) in [50.0, 0.0, -35.0].enumerated() {
            let edit = try XCTUnwrap((worker.requests.last?["edit"] as? [String: Any])?["edit"] as? [String: Any])
            XCTAssertEqual(edit["bend"] as? Double, value / 100)
            worker.completePending(with: snapshot(id: "shot", layers: [line],
                extra: ["curve_handles": ["line": curveHandlesValue(bend: value)]]))
            if index < 2 {
                waitUntil { worker.requests.count == index + 2 && controller.state.busy }
                XCTAssertEqual(curve.bendValue.stringValue, "-35%", "old receipts cannot reset newer input")
            } else { waitUntil { !controller.state.busy } }
            XCTAssertTrue(controller.window.firstResponder === curve.bendSlider)
        }
        XCTAssertEqual(Set(worker.liveKeys).count, 3, "each discrete edit has its own undo key")
        for value in [100.0, 20.0] {
            curve.bendSlider.doubleValue = value
            _ = curve.bendSlider.sendAction(curve.bendSlider.action, to: curve.bendSlider.target)
        }
        XCTAssertEqual(worker.requests.count, 4)
        worker.completePendingFailure()
        XCTAssertFalse(controller.state.busy)
        XCTAssertEqual(curve.bendSlider.doubleValue, -35)
        XCTAssertEqual(curve.bendValue.stringValue, "-35%")
        curve.bendSlider.doubleValue = 100
        _ = curve.bendSlider.sendAction(curve.bendSlider.action, to: curve.bendSlider.target)
        XCTAssertEqual(worker.requests.count, 5, "the failed value can be retried; queued edits were dropped")
        worker.completePending(with: snapshot(id: "shot", layers: [line],
            extra: ["curve_handles": ["line": curveHandlesValue(bend: 100)]]))
    }

    func testFileDropShowsTheSharedGuideAndImportsAtThePointerSample() throws {
        _ = NSApplication.shared
        let background: [String: Any] = [
            "kind": "image", "id": "capture-background", "name": "Original screenshot",
            "x": 0.0, "y": 0.0, "visible": true, "locked": true, "opacity": 100.0,
            "blendMode": "source-over", "source": "background", "src": "draft-asset:original",
            "width": 640.0, "height": 360.0, "naturalWidth": 640.0, "naturalHeight": 360.0,
        ]
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [background]))
        var decoded: [URL] = []
        let controller = fittedController(worker) { url in
            decoded.append(url)
            return EditorDecodedImage(data: Data(repeating: 255, count: 16), width: 2, height: 2,
                                      bytesPerRow: 8, name: url.lastPathComponent)
        }
        defer { controller.window.orderOut(nil) }
        let image = controller.selectionOverlay.presentedImageRect
        let nearTop = NSPoint(x: image.midX, y: image.minY + 2)
        let png = URL(fileURLWithPath: "/tmp/dropped.png")
        XCTAssertTrue(controller.handleFileDrop(.hover, urls: [png], at: nearTop))
        XCTAssertTrue(controller.dropGuideView.active)
        XCTAssertFalse(controller.dropGuideView.isHidden)
        let guide = try XCTUnwrap(controller.dropGuideView.guide)
        XCTAssertEqual(guide.label, "Place above")
        XCTAssertEqual(controller.dropGuideView.toastLabel, "Place above")
        XCTAssertTrue(controller.handleFileDrop(.exit, urls: [], at: .zero))
        XCTAssertTrue(controller.dropGuideView.isHidden)

        XCTAssertFalse(controller.handleFileDrop(.drop, urls: [URL(fileURLWithPath: "/tmp/notes.txt")],
                                                 at: nearTop))
        XCTAssertTrue(worker.imports.isEmpty && decoded.isEmpty)
        XCTAssertTrue(labels(in: controller.root).contains(NativeEditorCanvas.dropUnsupported))

        XCTAssertTrue(controller.handleFileDrop(.hover, urls: [png], at: nearTop))
        XCTAssertTrue(controller.handleFileDrop(.drop, urls: [png, URL(fileURLWithPath: "/tmp/b.jpg")],
                                                at: nearTop))
        XCTAssertTrue(controller.dropGuideView.isHidden)
        waitUntil { worker.imports.count == 2 && !controller.state.busy }
        XCTAssertEqual(decoded.map(\.lastPathComponent), ["dropped.png", "b.jpg"])
        let first = try XCTUnwrap(worker.imports.first?.point)
        XCTAssertEqual(first.x, guide.point.x, accuracy: 0.001)
        XCTAssertEqual(first.y, guide.point.y, accuracy: 0.001)
    }
}

// MARK: - Add images multi-select and animated drop / Expand canvas edges

extension ScreenshotEditorTests {
    func testRealPickerBatchIsAtomicAndRetryable() throws {
        try checkRealFileBatch(drop: false)
    }

    func testDroppedPreviewKeepsItsCaptureInEditorWhileItsLayerExists() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let colorSpace = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        let dragged = fixture.root.appendingPathComponent("Captures_other.tiff")
        let fromDisk = fixture.root.appendingPathComponent("From disk.tiff")
        for url in [dragged, fromDisk] {
            try writeTiff(url: url, width: 2, height: 2, bytes: Array(repeating: 90, count: 16),
                          colorSpace: colorSpace, bitsPerPixel: 32, alpha: .last)
        }
        // A mini preview or History card prepared this file for its drag.
        PreparedDrags.record(path: dragged.path, artifactID: "other")
        let worker = EditorWorker()
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        var presence: [Set<String>] = []
        controller.presenceChanged = { presence.append($0) }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }
        XCTAssertEqual(presence.last, [fixture.id])
        XCTAssertTrue(controller.handleFileDrop(.drop, urls: [dragged, fromDisk], at: .zero))
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        XCTAssertEqual(presence.last, [fixture.id, "other"], "the dragged capture is in this editor too")
        // Its card's "Show in editor" reveals this editor; reopening on the
        // dragged capture alone would take the other card out of the editor.
        var revealed: Bool?
        controller.present(artifact: artifact(id: "other"), historyRoot: fixture.history.path, completion: { revealed = $0 })
        XCTAssertEqual(revealed, true)
        XCTAssertEqual(controller.state.artifactID, fixture.id)
        XCTAssertEqual(controller.state.snapshot?.layers.count, 3)
        XCTAssertEqual(presence.last, [fixture.id, "other"], "both cards stay in the editor")
        try press("Undo", in: controller.root)
        waitUntil { controller.state.snapshot?.layers.count == 1 && !controller.state.busy }
        XCTAssertEqual(presence.last, [fixture.id], "removing its layer releases the capture")
    }

    func testRealDropBatchIsAtomicAndRetryable() throws {
        try checkRealFileBatch(drop: true)
    }

    private func checkRealFileBatch(drop: Bool) throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let originalURL = fixture.history.appendingPathComponent(fixture.id).appendingPathComponent("capture.png")
        let original = try Data(contentsOf: originalURL)
        let first = fixture.root.appendingPathComponent("First é.tiff")
        let second = fixture.root.appendingPathComponent("Second #.tiff")
        let tall = fixture.root.appendingPathComponent("Tall.tiff")
        let corrupt = fixture.root.appendingPathComponent("Corrupt.png")
        let unsupported = fixture.root.appendingPathComponent("notes.txt")
        let colorSpace = try XCTUnwrap(CGColorSpace(name: CGColorSpace.sRGB))
        for (url, width, height, color) in [
            (first, 3, 2, [31, 70, 133, 255]),
            (second, 1, 4, [219, 19, 53, 255]),
            (tall, 1, 16_384, [53, 127, 19, 255]),
        ] {
            try writeTiff(url: url, width: width, height: height,
                bytes: Array(repeating: color.map { UInt8($0) }, count: width * height).flatMap { $0 },
                colorSpace: colorSpace, bitsPerPixel: 32, alpha: .last)
        }
        try Data("not an image".utf8).write(to: corrupt)
        let worker = EditorWorker()
        var pickerCompletion: (([URL]) -> Void)?
        let controller = ScreenshotEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, imagePicker: { _, completion in pickerCompletion = completion })
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }
        try showLayers(in: controller.root)
        func submit(_ urls: [URL]) throws {
            if drop {
                // Like shipping, a drop snaps to the image edge nearest the
                // pointer, even outside the image; just inside its bottom edge
                // gives the picker's default below placement.
                let image = controller.presentedImageRect
                let bottom = NSPoint(x: image.midX, y: image.maxY - image.height / 6)
                XCTAssertTrue(controller.handleFileDrop(.hover, urls: urls, at: bottom))
                XCTAssertEqual(controller.dropGuideView.guide?.label, "Place below")
                XCTAssertTrue(controller.handleFileDrop(.drop, urls: urls, at: bottom))
            } else {
                try button("Add image layer", in: controller.root).performClick(nil)
                try XCTUnwrap(pickerCompletion)(urls)
            }
        }
        func undo(redo: Bool = false) throws {
            XCTAssertTrue(controller.window.performKeyEquivalent(with: try keyEvent(
                window: controller.window, keyCode: 6, characters: "z",
                modifiers: redo ? [.command, .shift] : .command)))
        }
        try submit([first, unsupported, second])
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        let imported = try XCTUnwrap(controller.state.snapshot)
        XCTAssertEqual(imported.layers.prefix(2).map(\.name), ["Second #", "First é"])
        XCTAssertEqual(controller.selectionOverlay.selectedLayerID, imported.layers.first?.id)
        XCTAssertEqual(imported.width, 7); XCTAssertEqual(imported.height, 9)
        let frame = try canvasPreviewImage(in: controller.root)
        XCTAssertEqual(rgba(frame, x: 2, y: 3), [31, 70, 133, 255])
        XCTAssertEqual(rgba(frame, x: 3, y: 8), [219, 19, 53, 255])
        try undo()
        waitUntil { controller.state.snapshot?.layers.count == 1 && !controller.state.busy }
        let baseline = try XCTUnwrap(controller.state.snapshot)
        XCTAssertTrue(baseline.canRedo); XCTAssertFalse(baseline.canUndo)
        let selected = controller.selectionOverlay.selectedLayerID
        let baselineFrame = try canvasPreviewImage(in: controller.root)
        // The tall image decodes successfully but the combined canvas exceeds
        // the renderer's dimension limit after the valid first image is staged.
        for (bad, message) in [(corrupt, "could not be loaded"), (tall, "rendering is limited")] {
            try submit([first, bad])
            waitUntil { !controller.state.busy && labels(in: controller.root).contains { $0.contains(message) } }
            XCTAssertEqual(controller.state.snapshot, baseline)
            XCTAssertEqual(controller.selectionOverlay.selectedLayerID, selected)
            let unchanged = try canvasPreviewImage(in: controller.root)
            for y in 0..<Int(baseline.height) {
                for x in 0..<Int(baseline.width) {
                    XCTAssertEqual(rgba(unchanged, x: x, y: y), rgba(baselineFrame, x: x, y: y))
                }
            }
            try undo(redo: true)
            waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
            XCTAssertEqual(controller.state.snapshot?.layers, imported.layers)
            try undo()
            waitUntil { controller.state.snapshot?.layers.count == 1 && !controller.state.busy }
        }
        try submit([first, second])
        waitUntil { controller.state.snapshot?.layers.count == 3 && !controller.state.busy }
        XCTAssertEqual(controller.state.snapshot?.layers.prefix(2).map(\.name), ["Second #", "First é"])
        XCTAssertEqual(rgba(try canvasPreviewImage(in: controller.root), x: 3, y: 8), [219, 19, 53, 255])
        try undo()
        waitUntil { controller.state.snapshot?.layers.count == 1 && !controller.state.busy }
        XCTAssertFalse(controller.state.snapshot?.canUndo == true)
        XCTAssertEqual(try Data(contentsOf: originalURL), original)
    }

    func testAddImagesImportsEverySelectedImageLikeACanvasDrop() throws {
        _ = NSApplication.shared
        let background = layer(id: "background", name: "Original", x: 0, y: 0,
                               visible: true, locked: true, opacity: 100)
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot", layers: [background]))
        var pickerCompletion: (([URL]) -> Void)?
        var decoded: [URL] = []
        let controller = ScreenshotEditorController(
            tokens: Tokens.variants["dark-mustard"]!, worker: worker,
            imagePicker: { _, completion in pickerCompletion = completion },
            imageDecoder: { url in
                decoded.append(url)
                return EditorDecodedImage(data: Data(repeating: 200, count: 16), width: 2, height: 2,
                                          bytesPerRow: 8, name: url.lastPathComponent)
            })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: artifact(id: "shot"), historyRoot: "/native/History")
        try showLayers(in: controller.root)

        try button("Add image layer", in: controller.root).performClick(nil)
        pickerCompletion?([URL(fileURLWithPath: "/tmp/first.GIF"), URL(fileURLWithPath: "/tmp/notes.txt"),
                           URL(fileURLWithPath: "/tmp/second.BMP")])
        waitUntil { worker.imports.count == 2 && !controller.state.busy }
        XCTAssertEqual(decoded.map(\.lastPathComponent), ["first.GIF", "second.BMP"],
                       "unsupported files are skipped and the rest import in order")
        XCTAssertTrue(worker.imports.allSatisfy { $0.point == nil },
                      "the first takes the default placement and later ones stack below it")

        try button("Add image layer", in: controller.root).performClick(nil)
        pickerCompletion?([URL(fileURLWithPath: "/tmp/notes.txt")])
        waitUntil { labels(in: controller.root).contains(NativeEditorCanvas.dropUnsupported) }
        XCTAssertEqual(worker.imports.count, 2)
        XCTAssertEqual(decoded.count, 2)
    }

    func testDropAndExpandEdgesBreatheAndHoldStillUnderReducedMotion() throws {
        _ = NSApplication.shared
        let tokens = Tokens.variants["light-mustard"]!
        XCTAssertEqual(NativeEdgeEffects.loopOpacity("expand_ghost_breathe", at: 0, tokens: tokens, reduced: false),
                       0.88, accuracy: 0.01)
        XCTAssertEqual(NativeEdgeEffects.loopOpacity("expand_ghost_breathe", at: 0.85, tokens: tokens, reduced: false),
                       1, accuracy: 0.01)
        XCTAssertEqual(NativeEdgeEffects.loopOpacity("expand_ghost_breathe", at: 0, tokens: tokens, reduced: true), 1)
        XCTAssertFalse(NativeEdgeEffects.isDark(tokens))
        XCTAssertTrue(NativeEdgeEffects.isDark(Tokens.variants["dark-mustard"]!))

        // Horizon aura depth clamps to [horizon_min_depth, horizon_depth].
        XCTAssertEqual(NativeEdgeEffects.dropHorizonDepth(across: 0), 0, accuracy: 0.001)
        XCTAssertEqual(NativeEdgeEffects.dropHorizonDepth(across: 50), 44, accuracy: 0.001)
        XCTAssertEqual(NativeEdgeEffects.dropHorizonDepth(across: 150), 63, accuracy: 0.001)
        XCTAssertEqual(NativeEdgeEffects.dropHorizonDepth(across: 500), 92, accuracy: 0.001)

        let darkPal = NativeEdgeEffects.horizonPalette(NSColor(srgbRed: 0.7, green: 0.85, blue: 0.25, alpha: 1), dark: true)
        XCTAssertGreaterThan(darkPal.hot.0, darkPal.bright.0)
        XCTAssertGreaterThan(darkPal.bright.0, darkPal.mid.0)
        XCTAssertLessThan(darkPal.deep.0, darkPal.mid.0)
        let lightPal = NativeEdgeEffects.horizonPalette(NSColor(srgbRed: 1, green: 0.72, blue: 0, alpha: 1), dark: false)
        XCTAssertEqual(lightPal.deep.0, lightPal.mid.0, accuracy: 0.001)

        let activeParticles = (0..<34).compactMap {
            NativeEdgeEffects.particlePose(index: $0, elapsed: 1.35, edgeLength: 480, depth: 88, intensity: 1, dark: true)
        }
        XCTAssertFalse(activeParticles.isEmpty)
        XCTAssertTrue(activeParticles.allSatisfy { $0.outward > 0 && $0.radius >= 1.2 && $0.alpha > 0 })

        // Extension strips cover only the added canvas margins without overlapping.
        let canvas = CGRect(x: 0, y: 0, width: 100, height: 80)
        let grown = CGRect(x: -20, y: -30, width: 120, height: 110)
        XCTAssertEqual(NativeEdgeEffects.extensionStrips(grown: grown, canvas: canvas),
                       [CGRect(x: -20, y: -30, width: 120, height: 30),
                        CGRect(x: -20, y: 0, width: 20, height: 80)])

        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 240),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        defer { window.orderOut(nil) }
        let content = try XCTUnwrap(window.contentView)
        let view = EditorDropGuideView()
        view.frame = content.bounds
        content.addSubview(view)
        view.motionTokens = tokens
        view.canvasSize = NSSize(width: 640, height: 360)
        view.imageRect = { NSRect(x: 40, y: 40, width: 320, height: 180) }
        view.reducedMotion = { false }
        let top = try XCTUnwrap(NativeEditorDropGuide([
            "placement": "top", "label": "Place above",
            "target": ["x": 0.0, "y": 0.0, "width": 640.0, "height": 360.0],
            "point": ["x": 320.0, "y": 0.0], "focus": ["x": 0.0, "y": 0.0, "width": 640.0, "height": 360.0],
        ]))
        view.guide = top
        XCTAssertFalse(view.isAnimating, "no loop until a file drag is over the canvas")
        view.active = true
        XCTAssertEqual(view.glowingEdge, .top)
        XCTAssertTrue(view.isAnimating, "the edge bloom, pulse and particles run while dragging")
        view.display()
        let stack = try XCTUnwrap(NativeEditorDropGuide([
            "placement": "stack", "label": "Place on top",
            "target": ["x": 0.0, "y": 0.0, "width": 640.0, "height": 360.0],
            "point": ["x": 320.0, "y": 180.0], "focus": ["x": 200.0, "y": 120.0, "width": 240.0, "height": 120.0],
        ]))
        view.guide = stack
        XCTAssertNil(view.glowingEdge)
        XCTAssertTrue(view.isAnimating, "the stack landing frame animates its perimeter embers")
        XCTAssertEqual(view.stackFocusFrame, view.project(stack.focus))
        view.display()
        let draggedThumb = CGRect(x: 112, y: 76, width: 168, height: 102)
        view.dragPreviewFrame = draggedThumb
        XCTAssertEqual(view.stackFocusFrame, draggedThumb,
                       "Place on top hugs the live dragged preview frame instead of a separate fallback box")
        view.display()
        view.dragPreviewFrame = nil
        view.guide = nil
        XCTAssertFalse(view.isAnimating, "clearing the guide stops the animation loop")
        view.active = false
        view.reducedMotion = { true }
        view.guide = top
        view.active = true
        XCTAssertFalse(view.isAnimating, "reduced motion schedules no redraws")
        view.display()
        view.active = false; view.guide = nil
        XCTAssertTrue(view.isHidden)
    }
}

// MARK: - Trim edges preview, Wand loupe, DrawToolPreview and Apply crop pulse

extension ScreenshotEditorTests {
    private func trimPreviewValue() -> [String: Any] {
        ["keep": ["x": 0.0, "y": 0.0, "width": 640.0, "height": 360.0],
         "margins": ["top": 0.0, "right": 80.0, "bottom": 0.0, "left": 0.0],
         "edges": ["right"],
         "regions": [["right", ["x": 640.0, "y": 0.0, "width": 80.0, "height": 360.0]]]]
    }

    func testTrimSnapshotFieldsParseAndOlderFixturesKeepTrimEnabled() throws {
        let parsed = snapshot(id: "shot", width: 720, extra: ["can_trim": true, "trim_preview": trimPreviewValue()])
        XCTAssertTrue(parsed.canTrim)
        let preview = try XCTUnwrap(parsed.trimPreview)
        XCTAssertEqual(preview.edges, [.right])
        XCTAssertEqual(preview.keep, CGRect(x: 0, y: 0, width: 640, height: 360))
        XCTAssertEqual(preview.regions, [CGRect(x: 640, y: 0, width: 80, height: 360)])
        let tight = snapshot(id: "shot", extra: ["can_trim": false, "trim_preview": NSNull()])
        XCTAssertFalse(tight.canTrim)
        XCTAssertNil(tight.trimPreview)
        let legacy = snapshot(id: "legacy")
        XCTAssertTrue(legacy.canTrim, "older fixtures predate can_trim and keep Trim enabled")
        XCTAssertNil(legacy.trimPreview)
        XCTAssertNil(NativeTrimPreview(["keep": ["x": 0.0], "edges": ["right"], "regions": [] as [Any]]))
        XCTAssertNil(NativeTrimPreview(["keep": ["x": 0.0, "y": 0.0, "width": 1.0, "height": 1.0],
                                        "edges": ["sideways"], "regions": [] as [Any]]))
    }

    func testTrimEdgesDisablesWhenTightAndPreviewsTheCutOnHoverOrFocus() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let fixture = try makeHistoryFixture()
            defer { try? FileManager.default.removeItem(at: fixture.root) }
            let worker = EditorWorker()
            let controller = ScreenshotEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                                                        worker: worker)
            defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
            controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
            waitUntil { controller.state.snapshot != nil && !controller.state.busy }
            let trim = try button("Trim edges", in: controller.root)
            XCTAssertEqual(controller.state.snapshot?.canTrim, false, "the capture fills its canvas")
            XCTAssertFalse(trim.isEnabled, "shipping disables Trim edges when there is nothing to trim")
            trim.highlightChanged?(trim, true)
            XCTAssertNil(controller.trimPreviewView.trimPreview, "a disabled Trim edges previews nothing")
            XCTAssertTrue(controller.trimPreviewView.isHidden)
            trim.highlightChanged?(trim, false)

            try commitCanvasSize("12", "3", in: controller.root)
            waitUntil { controller.state.snapshot?.width == 12 && !controller.state.busy }
            XCTAssertTrue(trim.isEnabled)
            trim.highlightChanged?(trim, true)
            let preview = try XCTUnwrap(controller.trimPreviewView.trimPreview)
            XCTAssertEqual(preview.edges, [.right])
            XCTAssertEqual(preview.keep, CGRect(x: 0, y: 0, width: 7, height: 3))
            XCTAssertEqual(preview.regions, [CGRect(x: 7, y: 0, width: 5, height: 3)])
            XCTAssertFalse(controller.trimPreviewView.isHidden)
            XCTAssertEqual(controller.trimPreviewView.canvasSize, NSSize(width: 12, height: 3))
            try render(controller.root, name: "screenshot-editor-trim-hover-\(appearance)")
            trim.highlightChanged?(trim, false)
            XCTAssertNil(controller.trimPreviewView.trimPreview, "leaving Trim edges clears the preview")
            XCTAssertTrue(controller.trimPreviewView.isHidden)

            // Keyboard focus previews too; applying the trim ends the preview.
            trim.highlightChanged?(trim, true)
            XCTAssertNotNil(controller.trimPreviewView.trimPreview)
            trim.performClick(nil)
            waitUntil { !controller.state.busy && controller.state.snapshot?.width == 7 }
            XCTAssertFalse(trim.isEnabled)
            XCTAssertNil(controller.trimPreviewView.trimPreview)
            XCTAssertTrue(controller.trimPreviewView.isHidden)
        }
    }

    func testTrimPreviewBreathesAndRestsStaticWithoutParticlesUnderReducedMotion() throws {
        _ = NSApplication.shared
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 400, height: 240),
                              styleMask: [.borderless], backing: .buffered, defer: false)
        defer { window.orderOut(nil) }
        let content = try XCTUnwrap(window.contentView)
        let view = EditorTrimPreviewView(tokens: Tokens.variants["light-mustard"]!)
        view.frame = content.bounds
        content.addSubview(view)
        view.canvasSize = NSSize(width: 800, height: 400)
        view.imageRect = { NSRect(x: 0, y: 0, width: 400, height: 200) }
        view.reducedMotion = { false }
        view.trimPreview = NativeTrimPreview(trimPreviewValue())
        XCTAssertFalse(view.isHidden)
        XCTAssertTrue(view.isAnimating, "the hint breathes while shown")
        XCTAssertEqual(view.project(CGRect(x: 640, y: 0, width: 80, height: 360)),
                       CGRect(x: 320, y: 0, width: 40, height: 180))
        // `canvas-trim-*-breathe 1.7s` and `canvas-trim-edge-pulse 1.4s`.
        XCTAssertEqual(view.breathing(at: 0, reduced: false).region, 0.82, accuracy: 0.01)
        XCTAssertEqual(view.breathing(at: 0.85, reduced: false).region, 1, accuracy: 0.01)
        XCTAssertEqual(view.breathing(at: 0, reduced: false).keep, 0.88, accuracy: 0.01)
        XCTAssertEqual(view.breathing(at: 0.7, reduced: false).edge, 0.9, accuracy: 0.01)
        let rest = view.breathing(at: 0.3, reduced: true)
        XCTAssertEqual(rest.region, 1)
        XCTAssertEqual(rest.keep, 1)
        XCTAssertEqual(rest.edge, 1)
        view.display()

        view.trimPreview = nil
        XCTAssertTrue(view.isHidden)
        XCTAssertFalse(view.isAnimating)
        view.reducedMotion = { true }
        view.trimPreview = NativeTrimPreview(trimPreviewValue())
        XCTAssertFalse(view.isAnimating, "reduced motion schedules no redraws")
        view.display()
    }

    func testWandLoupeSamplesTheNaturalPixelUnderTheCrosshair() throws {
        _ = NSApplication.shared
        let fixture = try makeHistoryFixture()
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let worker = EditorWorker()
        let controller = ScreenshotEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil); worker.close(); EditorWorker.flush() }
        controller.present(artifact: artifact(id: fixture.id), historyRoot: fixture.history.path)
        waitUntil { controller.state.snapshot != nil && !controller.state.busy }

        // The session samples the image a wand click there would edit.
        var sampled: NativeWandLoupe?
        var answered = false
        worker.wandLoupe(at: CGPoint(x: 3.5, y: 1.5)) { result in sampled = result; answered = true }
        waitUntil { answered }
        let loupe = try XCTUnwrap(sampled)
        // Fixture pixel (3, 1) is (3 × 31, 1 × 71, 19).
        XCTAssertEqual(loupe.pixel, [3, 1])
        XCTAssertEqual(loupe.color, [93, 71, 19, 255])
        XCTAssertEqual(loupe.text, "#5d4713")
        XCTAssertEqual(loupe.accessibleLabel, "Sample color #5d4713")
        XCTAssertFalse(loupe.transparent)
        XCTAssertEqual(loupe.extent, 11)
        XCTAssertEqual(loupe.tiles.count, 121)
        XCTAssertNil(loupe.tiles[0], "outside the image the checkerboard shows through")
        XCTAssertEqual(loupe.tiles[60], [93, 71, 19, 255], "the centre tile is the keyed sample")
        var offImage: NativeWandLoupe? = loupe
        var missed = false
        worker.wandLoupe(at: CGPoint(x: 40, y: 1)) { result in offImage = result; missed = true }
        waitUntil { missed }
        XCTAssertNil(offImage, "no loupe off every image")

        controller.selectDrawTool(.wand)
        let overlay = controller.drawOverlay
        waitUntil { overlay.drawingEnabled }
        let image = overlay.presentedImageRect
        let hover = NSPoint(x: image.minX + image.width * 3.5 / 7, y: image.minY + image.height * 1.5 / 3)
        overlay.onHover?(hover)
        waitUntil { !controller.wandLoupeView.isHidden }
        XCTAssertEqual(controller.wandLoupeView.loupe?.text, "#5d4713")
        XCTAssertEqual(controller.wandLoupeView.accessibilityLabel(), "Sample color #5d4713")
        XCTAssertTrue(controller.wandLoupeView.superview === controller.root)
        try render(controller.root, name: "screenshot-editor-wand-loupe-dark")
        overlay.onHover?(nil)
        XCTAssertTrue(controller.wandLoupeView.isHidden, "leaving the canvas hides the loupe")
        overlay.onHover?(hover)
        waitUntil { !controller.wandLoupeView.isHidden }
        controller.selectDrawTool(.erase)
        XCTAssertTrue(controller.wandLoupeView.isHidden, "only the Wand shows a loupe")
    }

    func testOnlyEraseAndRestoreShowABrushPreview() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        let preview = controller.drawToolPreview
        // Shipping removed the drawing tools' sample artwork (#1076): the
        // controls start right under the shape picker.
        for shape in [EditorDrawOverlay.Shape.rectangle, .ellipse, .line, .triangle, .diamond, .star,
                      .arrow, .pen, .text, .wand] {
            controller.selectDrawTool(shape)
            XCTAssertTrue(preview.isHiddenOrHasHiddenAncestor, "\(shape) shows no sample")
        }
        controller.selectDrawTool(.arrow)
        try render(controller.root, name: "screenshot-editor-draw-arrow-no-sample")
        controller.selectDrawTool(.rectangle)
        let picker = try XCTUnwrap(controller.shapePicker)
        let opacity = try rangeSlider("New drawing opacity", in: controller.root)
        XCTAssertLessThan(opacity.frame.minY - picker.frame.maxY, EditorDrawToolPreviewView.height,
                          "no preview slot between the picker and the rows")
        try render(controller.root, name: "screenshot-editor-draw-rectangle-no-sample")

        controller.selectDrawTool(.erase)
        XCTAssertFalse(preview.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(preview.sample?.label, "Brush preview")
        XCTAssertEqual(preview.accessibilityLabel(), "Brush preview")
        XCTAssertEqual(Double(preview.sample?.brush.radius ?? 0), 8 + 24.0 / 116 * 22, accuracy: 0.001)
        let brushSize = try rangeSlider("Brush size", in: controller.root)
        brushSize.slider.doubleValue = 120
        _ = brushSize.slider.sendAction(brushSize.slider.action, to: brushSize.slider.target)
        let brushSoftness = try rangeSlider("Brush softness", in: controller.root)
        brushSoftness.slider.doubleValue = 0
        _ = brushSoftness.slider.sendAction(brushSoftness.slider.action, to: brushSoftness.slider.target)
        XCTAssertEqual(brushSize.readout.stringValue, "120 px")
        XCTAssertEqual(Double(preview.sample?.brush.radius ?? 0), 30, accuracy: 0.001)
        XCTAssertEqual(Double(preview.sample?.brush.hardStop ?? 0), 0.72, accuracy: 0.001)
        XCTAssertGreaterThanOrEqual(brushSize.frame.minY, preview.frame.maxY, "brush sliders sit below the dab")
        try render(controller.root, name: "screenshot-editor-draw-preview-brush")
        controller.selectDrawTool(.restore)
        XCTAssertFalse(preview.isHiddenOrHasHiddenAncestor)
    }

    func testGroupedShapePickerSwitchesShapesLikeShipping() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        controller.selectDrawTool(.ellipse)
        let picker = try XCTUnwrap(controller.shapePicker)
        XCTAssertFalse(picker.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(picker.accessibilityLabel(), "Shape")
        XCTAssertEqual(picker.buttons.map(\.key), ["rectangle", "ellipse", "line", "triangle", "diamond", "star"])
        XCTAssertEqual(picker.buttons.map { $0.button.toolTip ?? "" },
                       ["Rectangle (R)", "Ellipse (O)", "Line (L)", "Triangle", "Diamond (D)", "Star (S)"])
        XCTAssertEqual(picker.buttons.filter { $0.button.active }.map(\.key), ["ellipse"])
        // `.screenshot-shape-picker`: three columns of 40pt buttons, --s-2 apart.
        XCTAssertEqual(picker.frame.width, 256, "280pt initial inspector minus two 12pt insets")
        XCTAssertEqual(picker.frame.height, 2 * 40 + 4)
        XCTAssertEqual(picker.buttons[1].button.frame.minX - picker.buttons[0].button.frame.maxX, 4, accuracy: 0.01)
        XCTAssertEqual(picker.buttons[3].button.frame.minY - picker.buttons[0].button.frame.maxY, 4, accuracy: 0.01)
        picker.buttons[5].button.performClick(nil)
        XCTAssertEqual(controller.drawOverlay.shape, .star)
        XCTAssertEqual(picker.buttons.filter { $0.button.active }.map(\.key), ["star"])
        XCTAssertTrue(worker.requests.isEmpty, "choosing a shape is not a document command")
        try render(controller.root, name: "screenshot-editor-shape-picker")
        for shape in [EditorDrawOverlay.Shape.arrow, .pen, .text, .wand] {
            controller.selectDrawTool(shape)
            XCTAssertTrue(picker.isHiddenOrHasHiddenAncestor, "\(shape) is not a grouped shape")
        }
    }

    func testApplyCropPulsesOnlyWhileACropIsStaged() throws {
        _ = NSApplication.shared
        let worker = FakeEditorWorker(snapshot: snapshot(id: "shot"))
        let controller = fittedController(worker)
        defer { controller.window.orderOut(nil) }
        try showGeometry(in: controller.root)
        let apply = try button("Apply crop", in: controller.root)
        XCTAssertTrue(apply.primary, "shipping Apply crop is the primary action")
        let halo = controller.applyCropHalo
        XCTAssertTrue(halo.superview === apply.superview)
        XCTAssertFalse(halo.pulsing, "no halo before a crop is staged")
        try stageCrop(NSRect(x: 10, y: 10, width: 200, height: 120), in: controller)
        XCTAssertTrue(halo.pulsing)
        XCTAssertEqual(halo.frame, apply.frame.insetBy(dx: -EditorCtaHalo.outset, dy: -EditorCtaHalo.outset))
        // `screenshot-cta-pulse 2.4s`: nothing at the start, 5 pt at the middle.
        XCTAssertEqual(halo.halo(at: 0, reduced: false).spread, 0, accuracy: 0.01)
        XCTAssertEqual(halo.halo(at: 1.2, reduced: false).spread, EditorCtaHalo.spread, accuracy: 0.05)
        XCTAssertEqual(halo.halo(at: 1.2 + 2.4 * 2, reduced: false).opacity, 1, accuracy: 0.01)
        XCTAssertEqual(halo.halo(at: 1.2, reduced: true).spread, 0, "reduced motion rests without the halo")
        try render(controller.root, name: "screenshot-editor-apply-crop-pulse")
        try press("Clear", in: controller.root)
        XCTAssertFalse(halo.pulsing, "clearing the crop stops the pulse")
        XCTAssertFalse(halo.isAnimating)
    }
}

/// Pixels whose color differs between two renders of same-size views,
/// outside `excluding` (in `a`'s coordinates).
func differingPixels(_ a: NSView, _ b: NSView, excluding: NSRect = .null) throws -> Int {
    func bitmap(_ view: NSView) throws -> NSBitmapImageRep {
        view.window?.display(); view.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        return bitmap
    }
    let left = try bitmap(a), right = try bitmap(b)
    XCTAssertEqual(left.pixelsWide, right.pixelsWide); XCTAssertEqual(left.pixelsHigh, right.pixelsHigh)
    let scale = CGFloat(left.pixelsWide) / a.bounds.width
    let hole = excluding.isNull ? NSRect.null : NSRect(x: excluding.minX * scale,
        y: (a.isFlipped ? excluding.minY : a.bounds.height - excluding.maxY) * scale,
        width: excluding.width * scale, height: excluding.height * scale)
    XCTAssertEqual(left.bitsPerSample, 8); XCTAssertEqual(left.bitmapFormat, right.bitmapFormat)
    let leftBytes = try XCTUnwrap(left.bitmapData), rightBytes = try XCTUnwrap(right.bitmapData)
    var count = 0
    for y in 0..<min(left.pixelsHigh, right.pixelsHigh) {
        for x in 0..<min(left.pixelsWide, right.pixelsWide) where !hole.contains(NSPoint(x: x, y: y)) {
            let l = y * left.bytesPerRow + x * left.samplesPerPixel
            let r = y * right.bytesPerRow + x * right.samplesPerPixel
            if (0..<3).contains(where: { abs(Int(leftBytes[l + $0]) - Int(rightBytes[r + $0])) > 20 }) {
                count += 1
            }
        }
    }
    return count
}
