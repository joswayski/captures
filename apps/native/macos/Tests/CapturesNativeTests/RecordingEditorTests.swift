import AppKit
import ImageIO
import XCTest
@testable import CapturesNative

final class RecordingEditorTests: XCTestCase {
    func testPersistedGifDefaultsApplyToExportsAndRenderCustomValues() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                sourceWidth: 1600, sourceHeight: 900, originalSavePath: "/Exports/Clip.mp4"))
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            let preferences = try RecordingPreferences(["video_format": "gif", "video_fps": 60,
                "gif_fps": 27, "gif_max_width": 704, "gif_max_colors": 96])
            controller.present(artifact: recordingArtifact(savedPath: "/Exports/Clip.mp4"),
                historyRoot: "/History", outputDirectory: "/Elsewhere",
                recordingPreferences: preferences)
            XCTAssertEqual(try popup("Recording export format", in: controller.root).titleOfSelectedItem, ".gif")
            XCTAssertEqual(try popup("GIF frame rate", in: controller.root).titleOfSelectedItem, "27 FPS")
            XCTAssertEqual(try popup("GIF maximum width", in: controller.root).titleOfSelectedItem, "704 px")
            XCTAssertEqual(try field("Saved filename", in: controller.root).stringValue, "Clip-edited")
            XCTAssertTrue(controller.savingCopy)
            XCTAssertFalse(controller.dirty, "loaded defaults are not user edits")
            XCTAssertTrue(controller.canApplyEdits, "clean defaults still need preview acceptance")
            worker.requestResult = .success(try presentation(revision: 1,
                sourceWidth: 1600, sourceHeight: 900,
                output: NativeRecordingDimensions(width: 704, height: 396),
                exportFormat: "gif", exportQuality: "highest", framesPerSecond: 27))
            controller.applyPendingEdits()
            let request = try XCTUnwrap(worker.requests.last)
            let export = try XCTUnwrap(request["export"] as? [String: Any])
            let edit = try XCTUnwrap(request["edit"] as? [String: Any])
            XCTAssertEqual(export["format"] as? String, "gif")
            XCTAssertEqual((export["frames_per_second"] as? NSNumber)?.intValue, 27)
            XCTAssertEqual((export["gif_max_colors"] as? NSNumber)?.intValue, 256,
                "shipping derives palette size from quality, not capture defaults")
            XCTAssertEqual((edit["output_width"] as? NSNumber)?.intValue, 704)
            XCTAssertEqual((edit["output_height"] as? NSNumber)?.intValue, 396)
            XCTAssertFalse(controller.dirty, "accepting defaults must not make them dirty")
            XCTAssertEqual(try popup("GIF frame rate", in: controller.root).titleOfSelectedItem, "27 FPS")
            XCTAssertFalse(controller.canApplyEdits, "the accepted custom cadence must not restage 15 FPS")
            try render(controller.root, name: "recording-editor-preferred-gif-\(appearance)")
            controller.window.setContentSize(NSSize(width: 760, height: 540))
            try render(controller.root, name: "recording-editor-preferred-gif-minimum-\(appearance)")

            choose(try popup("GIF frame rate", in: controller.root), "12 FPS")
            choose(try popup("GIF maximum width", in: controller.root), "480 px")
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                outputDirectory: "/Exports", recordingPreferences: preferences)
            XCTAssertEqual(worker.openCount, 1, "refocus does not reopen or overwrite edits")
            XCTAssertEqual(try popup("GIF frame rate", in: controller.root).titleOfSelectedItem, "12 FPS")
            XCTAssertEqual(try popup("GIF maximum width", in: controller.root).titleOfSelectedItem, "480 px")
            XCTAssertTrue(controller.dirty, "refocus cannot discard later user changes")
            worker.requestResult = .success(try presentation(revision: 2,
                sourceWidth: 1600, sourceHeight: 900,
                output: NativeRecordingDimensions(width: 480, height: 270),
                exportFormat: "gif", exportQuality: "highest", framesPerSecond: 12))
            controller.applyPendingEdits()
            XCTAssertTrue(controller.dirty, "preview acceptance is not a save")
            worker.saveResult = .success(.saved(path: "/Exports/Clip-edited.gif"))
            try button("Save new copy", in: controller.root).performClick(nil)
            XCTAssertFalse(controller.dirty, "successful save rebases the clean state")
            choose(try popup("GIF frame rate", in: controller.root), "27 FPS")
            XCTAssertTrue(controller.dirty, "opening defaults differ from the later saved state")
        }
    }

    func testAcceptedCustomGifCadenceSurvivesOpenSeekAndCleanClose() throws {
        _ = NSApplication.shared
        for fps in [UInt16(9), 27, 29] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                sourceMime: "image/gif", exportFormat: "gif", framesPerSecond: fps))
            var discardCalls = 0
            let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                worker: worker, confirmDiscard: { discardCalls += 1; return false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                outputDirectory: "/Exports")
            let cadence = try popup("GIF frame rate", in: controller.root)
            XCTAssertEqual(cadence.titleOfSelectedItem, "\(fps) FPS")
            XCTAssertFalse(controller.dirty)
            XCTAssertFalse(controller.canApplyEdits)
            worker.requestResult = .success(try presentation(position: 733, revision: 1,
                sourceMime: "image/gif", exportFormat: "gif", framesPerSecond: fps))
            let seek = try playhead(in: controller.root)
            XCTAssertTrue(seek.isEnabled)
            seek.scrub(to: 733)
            XCTAssertEqual(worker.requests.last?["operation"] as? String, "seek")
            XCTAssertEqual(cadence.titleOfSelectedItem, "\(fps) FPS")
            XCTAssertEqual(cadence.itemTitles.filter { $0 == "\(fps) FPS" }.count, 1)
            XCTAssertFalse(controller.dirty, "seek must preserve the clean custom cadence")
            XCTAssertFalse(controller.canApplyEdits)
            XCTAssertTrue(controller.windowShouldClose(controller.window))
            XCTAssertEqual(discardCalls, 0)
            XCTAssertEqual(worker.closeCount, 1)
        }
    }

    func testLoadedDefaultsCloseWithoutDiscardBeforePreviewAcceptance() throws {
        _ = NSApplication.shared
        for (mime, preferred) in [("video/mp4", "gif"), ("image/gif", "mp4"),
                                  ("video/mp4", "webm"), ("video/webm", "mp4")] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                sourceMime: mime, sourceWidth: 1600, sourceHeight: 900,
                exportFormat: mime == "image/gif" ? "gif" : "mp4"))
            var discardCalls = 0
            let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                worker: worker, confirmDiscard: { discardCalls += 1; return false })
            defer { controller.window.orderOut(nil) }
            let preferences = try RecordingPreferences(["video_format": preferred,
                                                        "gif_fps": 27, "gif_max_width": 704])
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                outputDirectory: "/Exports", recordingPreferences: preferences)
            XCTAssertFalse(controller.dirty, "\(mime) / \(preferred)")
            XCTAssertTrue(controller.windowShouldClose(controller.window))
            XCTAssertEqual(discardCalls, 0, "defaults do not require discarding edits")
            XCTAssertEqual(worker.closeCount, 1)
        }
    }

    func testPreferredWebMPreservesGifSourcesAndReportsUnavailableForVideo() throws {
        _ = NSApplication.shared
        for (mime, path, expected) in [("video/mp4", "/Exports/Clip.mp4", ".webm"),
                                       ("video/webm", "/Exports/Clip.webm", ".webm"),
                                       ("image/gif", "/Exports/Clip.gif", ".gif")] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                sourceMime: mime, originalSavePath: path))
            let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            let preferences = try RecordingPreferences(["video_format": "webm", "gif_fps": 12,
                                                        "gif_max_width": 480])
            controller.present(artifact: recordingArtifact(savedPath: path), historyRoot: "/History",
                outputDirectory: "/Exports", recordingPreferences: preferences)
            XCTAssertEqual(try popup("Recording export format", in: controller.root).titleOfSelectedItem, expected)
            if expected == ".webm" {
                XCTAssertTrue(controller.savingCopy)
                XCTAssertFalse(controller.dirty, "WebM retains the accepted MP4 preview")
                try button("Save new copy", in: controller.root).performClick(nil)
                XCTAssertTrue(worker.saves.isEmpty)
                XCTAssertTrue(labels(in: controller.root).contains(RecordingEditorCopy.liveTiming.webmExportError))
            } else {
                XCTAssertFalse(controller.savingCopy, "same-format GIF can replace its original after acceptance")
                XCTAssertFalse(controller.dirty, "loaded GIF defaults are clean")
                XCTAssertEqual(try popup("GIF frame rate", in: controller.root).titleOfSelectedItem, "12 FPS")
                XCTAssertEqual(try popup("GIF maximum width", in: controller.root).titleOfSelectedItem, "480 px")
            }
        }
        XCTAssertEqual(RecordingEditorCopy.initialOutputFormat(mimeType: "video/webm",
            preferredFormat: "mp4"), "webm")
        let recording = try RecordingPreferences(["video_format": "gif", "gif_fps": 27])
        XCTAssertEqual(recording.framesPerSecond, 60, "capture remains a video master")
        for bad in [["video_format": "avi"], ["gif_fps": 7], ["gif_fps": 31]] as [[String: Any]] {
            XCTAssertThrowsError(try RecordingPreferences(bad))
        }
    }

    func testOpenEditorTakesANewThemeInPlace() throws {
        _ = NSApplication.shared
        // Shipping re-themes every open window on `settings-changed`: the
        // restyled editor's whole page draws like one opened in the new theme.
        func open(_ theme: String) throws -> RecordingEditorController {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(originalSavePath: "/Exports/a.mp4"))
            let controller = RecordingEditorController(tokens: Tokens.variants[theme]!, worker: worker)
            controller.present(artifact: recordingArtifact(savedPath: "/Exports/a.mp4"), historyRoot: "/History",
                               outputDirectory: "/Exports")
            controller.window.setContentSize(NSSize(width: 960, height: 760))
            RunLoop.current.run(until: Date().addingTimeInterval(0.4))
            return controller
        }
        func page(_ controller: RecordingEditorController) throws -> NSView {
            try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSScrollView }
                .first { $0.accessibilityLabel() == "Recording editor page" }?.documentView)
        }
        let restyled = try open("dark-rose")
        defer { restyled.window.orderOut(nil) }
        restyled.restyle(Tokens.variants["light-mint"]!)
        let fresh = try open("light-mint")
        defer { fresh.window.orderOut(nil) }
        XCTAssertEqual(try differingPixels(restyled.root, fresh.root), 0)
        XCTAssertEqual(try differingPixels(page(restyled), page(fresh)), 0)
        try render(page(restyled), name: "recording-editor-restyled-light-mint")
    }

    func testReplaceOriginalSavesWithoutConfirmationCancelFailureAndRebase() throws {
        _ = NSApplication.shared
        let path = "/Exports/original.mp4"
        let destination = "/Exports/stale.mp4"
        let initial = try presentation(position: 400, revision: 1, originalSavePath: path)
        let rebased = try presentation(position: 0, revision: 2)
        let worker = FakeRecordingEditorWorker(presentation: initial)
        var refreshed: [String] = []
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, didReplaceOriginal: { refreshed.append($0) })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(savedPath: destination), historyRoot: "/History",
                           outputDirectory: "/Exports")
        // Save keeps the History identity at the chosen filename, which may
        // differ from the worker's validated original source path.
        let replace = try button("Replace original", in: controller.root)
        XCTAssertTrue(replace.isEnabled)
        replace.performClick(nil)
        XCTAssertEqual(worker.replaceCalls, 1, "Save replaces without a confirmation")
        XCTAssertEqual(worker.replaceDestinations, [destination])
        XCTAssertFalse(controller.dirty)
        XCTAssertTrue(replace.isEnabled, "ordinary failure preserves accepted edits")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("replace unavailable") })

        worker.deferReplace = true
        XCTAssertTrue(controller.window.makeFirstResponder(replace))
        replace.performClick(nil)
        XCTAssertEqual(worker.replaceCalls, 2)
        XCTAssertFalse(replace.isEnabled)
        XCTAssertEqual((controller.window.firstResponder as? NSButton)?.title, "Cancel replacement",
                       "a disabled Save hands focus to the footer's Cancel, not around the loop to Fit")
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        let cancel = try button("Cancel replacement", in: controller.root)
        cancel.performClick(nil)
        XCTAssertTrue(try XCTUnwrap(worker.observedReplaceCancel).isCancelled)
        let thumbnailCount = worker.thumbnailCalls
        XCTAssertEqual(worker.replaceDestinations, [destination, destination])
        worker.completeReplace(.success(RecordingReplaceResult(path: destination, presentation: rebased)))
        XCTAssertEqual(refreshed, ["recording-id"],
                       "success after cancellation can be committed and must be shown")
        XCTAssertEqual(worker.thumbnailCalls, thumbnailCount + 1)
        XCTAssertFalse(controller.dirty)
        XCTAssertEqual(try playhead(in: controller.root).doubleValue, 0)
        XCTAssertTrue(labels(in: controller.root).contains { $0 == "Video saved — 1.0 KB." },
                      "shipping's save toast outlasts the refreshed thumbnails")
        XCTAssertFalse(replace.isEnabled, "Save stays disabled until anything changes, as in shipping")
        XCTAssertFalse(try button("Show in Folder", in: controller.root).isHidden)
        XCTAssertEqual((controller.window.firstResponder as? NSButton)?.title, "Show in Folder",
                       "focus stays in the save footer after the save")
    }

    func testRenamedSameIdentitySaveAdoptsItsNameAndChecksInvalidNames() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(originalSavePath: "/Exports/Clip.mp4"))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(savedPath: "/Exports/Clip.mp4"),
                           historyRoot: "/History", outputDirectory: "/Elsewhere")
        let filename = try field("Saved filename", in: controller.root)
        let save = try button("Replace original", in: controller.root)
        filename.stringValue = "bad/name"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification, object: filename))
        save.performClick(nil)
        XCTAssertTrue(worker.replaceDestinations.isEmpty, "invalid names never reach replacement")
        filename.stringValue = "Renamed µ"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification, object: filename))
        worker.replaceResult = .success(RecordingReplaceResult(path: "/Exports/Renamed µ.mp4",
            presentation: try presentation(revision: 1)))
        save.performClick(nil)
        XCTAssertEqual(worker.replaceDestinations, ["/Exports/Renamed µ.mp4"])
        XCTAssertFalse(controller.savingCopy)
        XCTAssertFalse(save.isEnabled, "successful save is the clean baseline")
        let copy = try saveAsNewSwitch(in: controller.root)
        copy.performClick(nil)
        XCTAssertEqual(filename.stringValue, "Renamed µ-edited", "new-copy suggestion follows the adopted name")
        copy.performClick(nil)
        XCTAssertEqual(filename.stringValue, "Renamed µ")
        worker.replaceResult = .success(RecordingReplaceResult(path: "/Exports/Renamed µ.mp4",
            presentation: try presentation(revision: 2)))
        save.performClick(nil)
        XCTAssertEqual(worker.replaceDestinations, ["/Exports/Renamed µ.mp4", "/Exports/Renamed µ.mp4"])
        XCTAssertFalse(controller.dirty)
    }

    func testShippingSaveNamesReplaceByDefaultAndWebMReportsTheShippingError() throws {
        _ = NSApplication.shared
        let path = "/Exports/Clip.mp4"
        let worker = FakeRecordingEditorWorker(presentation: try presentation(originalSavePath: path))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(savedPath: path), historyRoot: "/History",
                           outputDirectory: "/Elsewhere")
        // Shipping's footer starts on the original's folder and name.
        let filename = try field("Saved filename", in: controller.root)
        XCTAssertEqual(filename.stringValue, "Clip")
        XCTAssertEqual(try field("Recording destination", in: controller.root).stringValue, "/Exports")
        XCTAssertFalse(controller.savingCopy)
        let saveAsNew = try saveAsNewSwitch(in: controller.root)
        saveAsNew.performClick(nil)
        XCTAssertTrue(controller.savingCopy)
        XCTAssertEqual(filename.stringValue, "Clip-edited")
        saveAsNew.performClick(nil)
        XCTAssertFalse(controller.savingCopy)
        XCTAssertEqual(filename.stringValue, "Clip")

        let format = try popup("Recording export format", in: controller.root)
        XCTAssertEqual(format.itemTitles, [".mp4", ".gif", ".webm"])
        choose(format, ".webm")
        XCTAssertTrue(controller.savingCopy, "another format always saves a new file")
        XCTAssertFalse(saveAsNew.isEnabled)
        XCTAssertEqual(filename.stringValue, "Clip-edited")
        XCTAssertFalse(controller.dirty, "WebM keeps the accepted MP4 preview settings")
        XCTAssertEqual(try field("Recording size estimate", in: controller.root).stringValue, "—")
        XCTAssertFalse(controller.canEstimate)
        try button("Save new copy", in: controller.root).performClick(nil)
        XCTAssertTrue(worker.saves.isEmpty)
        XCTAssertTrue(labels(in: controller.root).contains {
            $0 == "media processing failed: WebM export is not available in the bundled media tools"
        }, "shipping's bundled FFmpeg cannot encode WebM")
        choose(format, ".mp4")
        XCTAssertTrue(controller.savingCopy, "shipping keeps Save as new file on after a format change")
        XCTAssertEqual(filename.stringValue, "Clip-edited")
    }

    func testLiveEditsApplyAfterSettlingAndSupersedeTheBackgroundEstimate() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        worker.deferEstimate = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        XCTAssertFalse(descendants(in: controller.root).contains {
            ["Apply edits", "Estimate size"].contains(($0 as? CaptureButton)?.title ?? "")
        }, "shipping has no Apply edits or Estimate size button")
        let label = try field("Recording size estimate", in: controller.root)
        XCTAssertEqual(label.stringValue, "—")
        // Shipping's debounced background estimate starts on its own.
        pump { label.stringValue == "Estimating…" }
        let format = try popup("Recording export format", in: controller.root)
        XCTAssertTrue(format.isEnabled, "a background estimate never holds edits")
        worker.requestResult = .success(try presentation(revision: 1,
            output: NativeRecordingDimensions(width: 320, height: 180),
            exportFormat: "gif", exportQuality: "highest", framesPerSecond: 15,
            gifMaxColors: 256))
        choose(format, ".gif")
        XCTAssertTrue(worker.requests.isEmpty, "the edit waits for the superseded estimate")
        worker.completeEstimate(.failure(AppBridgeError.backend("operation cancelled")))
        XCTAssertEqual(label.stringValue, "—", "a superseded estimate is silent")
        XCTAssertFalse(labels(in: controller.root).contains { $0.contains("operation cancelled") })
        pump { worker.requests.count == 1 }
        let export = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertEqual(export["format"] as? String, "gif")
        XCTAssertTrue(controller.dirty)
        XCTAssertFalse(controller.canApplyEdits)
        // The new accepted settings estimate again after the debounce.
        worker.deferEstimate = false
        worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 4_567, exact: true))
        pump { label.stringValue == "4.6 KB" }
        XCTAssertEqual(worker.requests.count, 1, "an applied edit is not applied again")
    }

    func testReplaceOriginalEligibilityTerminalFailureAndNewSession() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
            worker: worker)
        defer { controller.window.orderOut(nil) }
        let save = try button("Save", in: controller.root)
        let saveAsNew = try saveAsNewSwitch(in: controller.root)
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        // Without a replaceable original, Save always writes a new copy and
        // "Save as new file" stays checked and locked.
        XCTAssertTrue(controller.savingCopy, "recovery-only is not offered as a saved original")
        XCTAssertEqual(save.accessibilityLabel(), "Save new copy")
        XCTAssertEqual(saveAsNew.state, .on); XCTAssertFalse(saveAsNew.isEnabled)
        worker.initial = try presentation(artifactID: "next",
                                          originalSavePath: "/Exports/old.gif")
        controller.present(artifact: recordingArtifact(id: "next", savedPath: "/Exports/old.gif"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertTrue(controller.savingCopy, "accepted path extension must match accepted MP4 format")
        XCTAssertFalse(saveAsNew.isEnabled)
        worker.initial = try presentation(artifactID: "third",
                                          originalSavePath: "/Exports/old.mp4")
        controller.present(artifact: recordingArtifact(id: "third", savedPath: "/Exports/old.mp4"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        // Shipping's default for a same-format original: Save replaces it.
        XCTAssertFalse(controller.savingCopy)
        XCTAssertEqual(save.accessibilityLabel(), "Replace original")
        XCTAssertEqual(saveAsNew.state, .off); XCTAssertTrue(saveAsNew.isEnabled)
        XCTAssertTrue(save.isEnabled)
        worker.replaceResult = .failure(RecordingReplaceError(message: "compensation failed",
                                                              requiresReopen: true))
        save.performClick(nil)
        XCTAssertFalse(save.isEnabled)
        XCTAssertFalse(try button("Play", in: controller.root).isEnabled)
        XCTAssertTrue(controller.savingCopy, "an uncertain replacement never offers another")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("Close and reopen") })
        XCTAssertTrue(controller.windowShouldClose(controller.window))
        worker.initial = try presentation(originalSavePath: "/Exports/old.mp4")
        controller.present(artifact: recordingArtifact(savedPath: "/Exports/old.mp4"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertTrue(save.isEnabled)
        XCTAssertFalse(controller.savingCopy)
    }

    func testReplaceOriginalMinimumLightDarkWithMaximumWarning() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                saveMaximumBytes: 100_000, originalSavePath: "/Exports/original.mp4"))
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(savedPath: "/Exports/original.mp4"),
                               historyRoot: "/History", outputDirectory: "/Exports")
            XCTAssertTrue(try button("Replace original", in: controller.root).isEnabled)
            try render(controller.root, name: "recording-editor-replace-\(appearance)")
            controller.window.setContentSize(NSSize(width: 760, height: 540))
            try render(controller.root, name: "recording-editor-replace-minimum-\(appearance)")
        }
    }

    func testGifReplacementPreservesNullDefaultsAndUncappedSourceWidth() throws {
        _ = NSApplication.shared
        let path = "/Exports/original.gif"
        let initial = try presentation(revision: 1, sourceWidth: 1_600, sourceHeight: 900,
            output: NativeRecordingDimensions(width: 800, height: 450),
            exportFormat: "gif", exportQuality: "tiny", framesPerSecond: 24, gifMaxColors: 64,
            originalSavePath: path)
        let rebased = try presentation(revision: 2, sourceWidth: 1_600, sourceHeight: 900,
            previewWidth: 1_600, previewHeight: 900,
            exportFormat: "gif", gifDefaultsAbsent: true)
        let worker = FakeRecordingEditorWorker(presentation: initial)
        worker.replaceResult = .success(RecordingReplaceResult(path: path, presentation: rebased))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(savedPath: path), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let replace = try button("Replace original", in: controller.root)
        XCTAssertTrue(replace.isEnabled, "the initial accepted GIF must be clean")
        replace.performClick(nil)
        XCTAssertEqual(worker.replaceCalls, 1)
        XCTAssertFalse(controller.dirty, "no implicit 800px, 15fps or 256-color Apply")
        XCTAssertEqual(try popup("GIF maximum width", in: controller.root).titleOfSelectedItem,
                       "Original")
        XCTAssertEqual(try popup("GIF frame rate", in: controller.root).titleOfSelectedItem,
                       "15 FPS")
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
        // The rebased original is replaceable again; "Save as new file" makes a copy.
        XCTAssertFalse(controller.savingCopy)
        try saveAsNewSwitch(in: controller.root).performClick(nil)
        XCTAssertTrue(controller.savingCopy)
        XCTAssertTrue(try button("Save new copy", in: controller.root).isEnabled)
        worker.requestResult = .success(rebased)
        let seek = try playhead(in: controller.root)
        seek.scrub(to: 400)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "seek")
        try button("Save new copy", in: controller.root).performClick(nil)
        let savedExport = try XCTUnwrap(worker.saves.last?.export)
        XCTAssertTrue(savedExport["frames_per_second"] is NSNull)
        XCTAssertTrue(savedExport["gif_max_colors"] is NSNull)
        XCTAssertFalse(controller.dirty)

        let outputMode = try popup("Recording output size", in: controller.root)
        outputMode.selectItem(withTitle: "Custom")
        _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
        let outputWidth = try field("Recording output width", in: controller.root)
        let outputHeight = try field("Recording output height", in: controller.root)
        outputWidth.stringValue = "1000"; outputHeight.stringValue = "300"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: outputWidth))
        worker.requestResult = .failure(AppBridgeError.backend("keep staged geometry"))
        controller.applyPendingEdits()
        var edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 1_000)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 300,
                       "Original must not impose a hidden 800px cap on custom size")

        let width = try popup("GIF maximum width", in: controller.root)
        width.selectItem(withTitle: "320 px")
        _ = width.sendAction(width.action, to: width.target)
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 320)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 96)
        width.selectItem(withTitle: "Original")
        _ = width.sendAction(width.action, to: width.target)
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 1_000)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 300)

        outputMode.selectItem(withTitle: "720p maximum")
        _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 1_280)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 720,
                       "Original width leaves the explicit resolution preset intact")
    }

    func testRealReplaceOriginalRebasesSameSessionAndPreservesHistoryIdentity() throws {
        guard let tools = try? NativeMediaTools.locate() else {
            throw XCTSkip("ffmpeg and ffprobe are required")
        }
        let fixture = try makeRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let permanent = fixture.root.appendingPathComponent("original.mp4")
        try FileManager.default.copyItem(at: fixture.source, to: permanent)
        let metadataPath = fixture.history.appendingPathComponent(fixture.id)
            .appendingPathComponent("metadata.json")
        var metadata = try XCTUnwrap(JSONSerialization.jsonObject(
            with: Data(contentsOf: metadataPath)) as? [String: Any])
        metadata["saved_path"] = permanent.path
        try JSONSerialization.data(withJSONObject: metadata, options: [.sortedKeys])
            .write(to: metadataPath)
        let original = try Data(contentsOf: permanent)
        let (session, opened) = try NativeRecordingEditorSession.open(
            historyRoot: fixture.history.path, artifactID: fixture.id, tools: tools)
        XCTAssertEqual(opened.originalSavePath, permanent.path,
                       "confirmation path comes from the opened session metadata")
        var edit = opened.snapshot.edit
        edit["trim_start_ms"] = 200; edit["trim_end_ms"] = 1_400
        let accepted = try session.request(["operation": "update_preview", "edit": edit,
                                            "export": opened.snapshot.export])
        let replaced = try session.replaceOriginal(
            cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertEqual(replaced.path, permanent.path)
        XCTAssertEqual(replaced.presentation.snapshot.artifactID, fixture.id)
        XCTAssertGreaterThan(replaced.presentation.snapshot.revision, accepted.snapshot.revision)
        XCTAssertEqual(replaced.presentation.snapshot.positionMilliseconds, 0)
        XCTAssertEqual(replaced.presentation.snapshot.saveExport["format"] as? String, "mp4")
        XCTAssertEqual(replaced.presentation.snapshot.saveExport["quality"] as? String, "preserve")
        XCTAssertNotEqual(try Data(contentsOf: permanent), original)
        XCTAssertEqual(try Data(contentsOf: permanent), try Data(contentsOf: fixture.source))
        let afterSeek = try session.request(["operation": "seek", "position_ms": 400])
        XCTAssertEqual(afterSeek.snapshot.positionMilliseconds, 400)
        XCTAssertNotNil(try session.thumbnails(
            cancel: try XCTUnwrap(NativeRecordingEditorCancel())).image().dataProvider?.data)
        let folder = fixture.root.appendingPathComponent("New folder")
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: false)
        let destination = folder.appendingPathComponent("Renamed µ.mp4")
        let oldPermanent = try Data(contentsOf: permanent)
        let renamed = try session.replaceOriginal(destination: destination.path,
            cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertEqual(renamed.path, destination.path)
        XCTAssertEqual(renamed.presentation.snapshot.artifactID, fixture.id)
        XCTAssertEqual(try Data(contentsOf: permanent), oldPermanent)
        XCTAssertEqual(try Data(contentsOf: destination), try Data(contentsOf: fixture.source))
        let savedMetadata = try XCTUnwrap(JSONSerialization.jsonObject(
            with: Data(contentsOf: metadataPath)) as? [String: Any])
        XCTAssertEqual(savedMetadata["saved_path"] as? String, destination.path)
    }

    func testAutomaticComparisonFollowsTheAcceptedStillAndRejectsStaleDelivery() throws {
        _ = NSApplication.shared
        let initial = try presentation(position: 400, exportQuality: "tiny")
        let worker = FakeRecordingEditorWorker(presentation: initial)
        worker.deferComparison = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        XCTAssertNil(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
            .first { $0.title == "Compare" }, "there is no manual Compare button")
        let compare = controller.compareView
        let start = try field("Trim start milliseconds", in: controller.root)
        let play = try button("Play", in: controller.root)
        XCTAssertTrue(controller.comparisonApplies)
        XCTAssertEqual(worker.comparisonCalls, 0, "the sample waits for the 350 ms refresh")
        pump { worker.comparisonCalls == 1 }
        XCTAssertFalse(compare.isHidden); XCTAssertTrue(compare.processing)
        XCTAssertEqual(compare.badges.before, "Before · 1.0 KB")
        XCTAssertEqual(compare.badges.after, "After · Processing…")
        XCTAssertFalse(controller.dirty)

        let cancelled = try XCTUnwrap(worker.observedComparisonCancel)
        try button("Cancel comparison", in: controller.root).performClick(nil)
        XCTAssertTrue(cancelled.isCancelled)
        worker.completeComparison(.success(try comparison(for: initial)))
        XCTAssertNil(compare.afterImage, "cancelled completion cannot publish split pixels")
        XCTAssertEqual(compare.failureMessage, "Comparison cancelled.")
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        XCTAssertEqual(worker.comparisonCalls, 1, "a cancelled sample is not retried on its own")

        // Hide, then Show before / after encodes again.
        func retry() throws {
            let calls = worker.comparisonCalls
            compare.onDismiss?()
            XCTAssertTrue(controller.comparisonDismissed); XCTAssertTrue(compare.isHidden)
            let show = try button("Show before / after", in: controller.root)
            XCTAssertFalse(show.isHidden)
            show.performClick(nil)
            pump { worker.comparisonCalls == calls + 1 }
        }
        try retry()
        worker.completeComparison(.failure(AppBridgeError.backend("encode failed")))
        XCTAssertEqual(compare.failureMessage, "encode failed")
        XCTAssertFalse(labels(in: controller.root).contains { $0.contains("encode failed") },
                       "failures stay in the comparison frame")
        try retry()
        worker.completeComparison(.success(try comparison(for: initial, position: 401)))
        XCTAssertNil(compare.afterImage, "wrong source-relative position is rejected")
        try retry()
        let original = try comparison(for: initial)
        let wrongRevision = RecordingEditorComparison(revision: initial.snapshot.revision + 1,
            positionMilliseconds: original.positionMilliseconds,
            export: original.export, after: original.after)
        worker.completeComparison(.success(wrongRevision))
        XCTAssertNil(compare.afterImage, "wrong accepted revision is rejected")
        try retry()
        var changedExport = original.export; changedExport["quality"] = "high"
        let wrongExport = RecordingEditorComparison(revision: original.revision,
            positionMilliseconds: original.positionMilliseconds,
            export: changedExport, after: original.after)
        worker.completeComparison(.success(wrongExport))
        XCTAssertNil(compare.afterImage, "wrong accepted preview export is rejected")
        try retry()
        worker.completeComparison(.success(original))
        XCTAssertNotNil(compare.afterImage); XCTAssertNil(compare.failureMessage)
        XCTAssertTrue(try field("Recording playhead time", in: controller.root).stringValue
            .hasPrefix("0:00.400 / "), "the comparison caption shows its accepted time")
        compare.split = 0.5
        compare.stepSplit(0.23)
        XCTAssertEqual(compare.split, 0.73, accuracy: 0.001)
        // Shipping's range keys, shared with the screenshot editor.
        XCTAssertTrue(compare.pressSplitKey(.pageDown))
        XCTAssertEqual(compare.split, 0.642, accuracy: 1e-6)
        XCTAssertTrue(compare.pressSplitKey(.increase))
        XCTAssertEqual(compare.split, 0.643, accuracy: 1e-6)
        XCTAssertTrue(compare.pressSplitKey(.end))
        XCTAssertEqual(compare.split, 0.94, accuracy: 1e-6)
        XCTAssertFalse(controller.dirty)

        // Staged edits hide it; undoing them encodes the same identity again.
        let calls = worker.comparisonCalls
        start.stringValue = "200"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        XCTAssertTrue(compare.isHidden)
        start.stringValue = "0"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        pump { worker.comparisonCalls == calls + 1 }
        worker.completeComparison(.success(original))
        XCTAssertFalse(compare.isHidden)

        // Playback hides it, and a paused transient frame is not the accepted still.
        worker.deferPlayback = true
        play.performClick(nil)
        XCTAssertTrue(compare.isHidden, "playback hides comparison without changing edits")
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 650,
            image: try solidImage(red: 2, green: 3, blue: 4)))
        play.performClick(nil); worker.completePlayback(.success(.cancelled))
        XCTAssertTrue(compare.isHidden)
        XCTAssertFalse(controller.dirty)
        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 2)
        XCTAssertFalse(controller.comparisonDismissed)
    }

    func testAutomaticComparisonLightDarkNormalMinimumAndMaximumBadges() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let initial = try presentation(saveMaximumBytes: 100_000)
            let worker = FakeRecordingEditorWorker(presentation: initial)
            worker.comparisonResult = .success(try comparison(for: initial))
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            pump { controller.compareView.afterImage != nil }
            let compare = controller.compareView
            XCTAssertEqual(compare.badges.before, "Before · 1.0 KB")
            XCTAssertEqual(compare.badges.after, "After · 100 KB", "Maximum shows its cap")
            XCTAssertTrue(compare.visibleRect.contains(compare.dismissRect))
            XCTAssertTrue(compare.visibleRect.contains(compare.handleRect))
            try render(controller.root, name: "recording-editor-comparison-\(appearance)")
            controller.window.setContentSize(NSSize(width: 760, height: 540))
            try render(controller.root, name: "recording-editor-comparison-minimum-\(appearance)")
        }
    }

    func testComparisonDrawsTheEncodedSideUprightInFlippedView() throws {
        _ = NSApplication.shared
        let after = try bandedImage(top: [30, 40, 220], bottom: [230, 210, 20])
        let overlay = CompressionCompareView(tokens: Tokens.variants["light-mustard"]!)
        overlay.frame = NSRect(x: 0, y: 0, width: 240, height: 240)
        overlay.mediaRect = overlay.bounds
        overlay.afterImage = after
        let bitmap = try XCTUnwrap(overlay.bitmapImageRepForCachingDisplay(in: overlay.bounds))
        overlay.cacheDisplay(in: overlay.bounds, to: bitmap)
        func rgb(_ x: Int, _ y: Int) throws -> NSColor {
            try XCTUnwrap(bitmap.colorAt(x: x * bitmap.pixelsWide / 240,
                                         y: y * bitmap.pixelsHigh / 240)?.usingColorSpace(.deviceRGB))
        }
        // Right of the centred divider, clear of the handle, Hide and the bottom badges.
        for (x, y, expected) in [(170, 90, [30, 40, 220]), (170, 160, [230, 210, 20])] {
            let color = try rgb(x, y)
            for (actual, channel) in zip([color.redComponent, color.greenComponent,
                                          color.blueComponent], expected) {
                XCTAssertEqual(actual, CGFloat(channel) / 255, accuracy: 0.06)
            }
        }
        XCTAssertEqual(try rgb(60, 90).alphaComponent, 0, accuracy: 0.01, "Before is the editor's own media")
        try render(overlay, name: "recording-editor-comparison-upright-corners")
    }

    func testComparisonWaitsForTheAcceptedStillAtActualSize() throws {
        _ = NSApplication.shared
        let initial = try presentation(position: 400, previewWidth: 640, previewHeight: 360,
                                       exportQuality: "tiny")
        let worker = FakeRecordingEditorWorker(presentation: initial)
        worker.deferPlayback = true; worker.deferComparison = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        try button("100%", in: controller.root).performClick(nil)
        let preview = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        XCTAssertEqual(preview.frame.width, 640)
        try button("Play", in: controller.root).performClick(nil)
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 650,
            image: try solidImage(width: 320, height: 180, red: 30, green: 40, blue: 50)))
        try button("Pause", in: controller.root).performClick(nil)
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(preview.frame.width, 320)
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        XCTAssertEqual(worker.comparisonCalls, 0, "a paused transient frame is not compared")
        XCTAssertTrue(controller.compareView.isHidden)
        XCTAssertEqual(try playhead(in: controller.root).doubleValue, 650,
                       "pausing keeps the paused position until the worker accepts a still")
    }

    func testRealEncodedComparisonIsReadOnlyAndFramesOutliveOwner() throws {
        guard let tools = try? NativeMediaTools.locate() else {
            throw XCTSkip("ffmpeg and ffprobe are required")
        }
        let fixture = try makeRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let original = try Data(contentsOf: fixture.source)
        let (session, opened) = try NativeRecordingEditorSession.open(
            historyRoot: fixture.history.path, artifactID: fixture.id, tools: tools)
        let beforeRevision = opened.snapshot.revision
        let beforePosition = opened.snapshot.positionMilliseconds
        let acceptedExport = try JSONSerialization.data(withJSONObject: opened.snapshot.export,
                                                         options: [.sortedKeys])
        let result = try session.comparison(cancel: try XCTUnwrap(NativeRecordingEditorCancel()))
        XCTAssertEqual(result.revision, beforeRevision)
        XCTAssertEqual(result.positionMilliseconds, beforePosition)
        XCTAssertEqual(try JSONSerialization.data(withJSONObject: result.export,
                                                   options: [.sortedKeys]), acceptedExport)
        XCTAssertGreaterThan(result.after.width, 0)
        XCTAssertGreaterThan(result.after.height, 0)
        XCTAssertNotNil(result.after.dataProvider?.data)
        XCTAssertEqual(try Data(contentsOf: fixture.source), original)
        XCTAssertTrue(FileManager.default.fileExists(atPath: fixture.source.path))
    }

    private func comparison(for presentation: RecordingEditorPresentation,
                            position: UInt64? = nil) throws -> RecordingEditorComparison {
        RecordingEditorComparison(revision: presentation.snapshot.revision,
            positionMilliseconds: position ?? presentation.snapshot.positionMilliseconds,
            export: presentation.snapshot.export,
            after: try solidImage(red: 30, green: 60, blue: 215))
    }

    func testPlaybackMailboxCoalescesNaturalEOFAndRejectsCancelledPendingFrame() throws {
        var cancelled = false
        var positions: [UInt64] = []
        var outcomes: [RecordingPlaybackCompletion] = []
        let natural = expectation(description: "natural EOF drains latest frame first")
        let delivery = RecordingPlaybackDelivery(shouldDiscardFrames: { cancelled },
            frame: { positions.append($0.positionMilliseconds) }, completion: { result in
                if case .success(let outcome) = result { outcomes.append(outcome) }
                natural.fulfill()
            })
        delivery.offer(RecordingPlaybackImage(positionMilliseconds: 100,
                                              image: try solidImage(red: 1, green: 2, blue: 3)))
        delivery.offer(RecordingPlaybackImage(positionMilliseconds: 200,
                                              image: try solidImage(red: 4, green: 5, blue: 6)))
        delivery.finish(.success(.eof))
        wait(for: [natural], timeout: 1)
        XCTAssertEqual(positions, [200], "one-slot delivery replaces a stale pending frame")
        XCTAssertEqual(outcomes, [.eof])

        let paused = expectation(description: "cancel rejects pending frame")
        let cancelledDelivery = RecordingPlaybackDelivery(shouldDiscardFrames: { cancelled },
            frame: { positions.append($0.positionMilliseconds) }, completion: { _ in paused.fulfill() })
        cancelledDelivery.offer(RecordingPlaybackImage(positionMilliseconds: 300,
            image: try solidImage(red: 7, green: 8, blue: 9)))
        cancelled = true
        cancelledDelivery.finish(.failure(AppBridgeError.backend("operation cancelled")))
        wait(for: [paused], timeout: 1)
        XCTAssertEqual(positions, [200], "Pause never presents a frame pending at cancellation")
    }

    func testSilentPlaybackPauseResumeEOFAndAcceptedStateGates() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            start: 200, end: 1_800, position: 400))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let play = try button("Play", in: controller.root)
        let seek = try playhead(in: controller.root)
        let save = try button("Save new copy", in: controller.root)
        let trimStart = try field("Trim start milliseconds", in: controller.root)

        play.performClick(nil)
        XCTAssertEqual(worker.playbackStarts, [400])
        XCTAssertEqual(play.title, "Pause")
        XCTAssertTrue(seek.isEnabled, "the timeline scrubs during playback")
        XCTAssertFalse(save.isEnabled)
        XCTAssertFalse(controller.canEstimate); XCTAssertFalse(trimStart.isEnabled)
        XCTAssertFalse(controller.dirty)
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 650,
                                                         image: try solidImage(red: 20, green: 210, blue: 30)))
        XCTAssertEqual(seek.doubleValue, 650)
        XCTAssertTrue(worker.requests.isEmpty); XCTAssertTrue(worker.saves.isEmpty)
        XCTAssertFalse(controller.dirty, "motion frames never mutate accepted editor identity")

        play.performClick(nil)
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled)
        XCTAssertEqual(play.title, "Pausing…")
        XCTAssertFalse(play.isEnabled, "controls stay gated until decoder teardown finishes")
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(play.title, "Play"); XCTAssertTrue(play.isEnabled)
        XCTAssertEqual(seek.doubleValue, 650, "Pause retains the last transient playhead")

        play.performClick(nil)
        XCTAssertEqual(worker.playbackStarts, [400, 650], "Play resumes the last presented source time")
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 1_700,
                                                         image: try solidImage(red: 30, green: 40, blue: 220)))
        worker.completePlayback(.success(.eof))
        XCTAssertEqual(seek.doubleValue, 1_700)
        play.performClick(nil)
        XCTAssertEqual(worker.playbackStarts, [400, 650, 200],
                       "Play after EOF restarts at accepted trim start")
    }

    func testLoopToggleWrapDisableAndPauseCancellationStayOnePlaybackOperation() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            start: 211, end: 1_611, position: 537))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let play = try button("Play", in: controller.root)
        let loop = try checkbox("Loop recording preview", in: controller.root)
        let seek = try playhead(in: controller.root)

        XCTAssertEqual(loop.state, .off)
        loop.performClick(nil)
        XCTAssertFalse(controller.dirty)
        play.performClick(nil)
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackLoop).isEnabled)
        XCTAssertEqual(worker.playbackStarts, [537])

        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 1_403,
            image: try solidImage(red: 10, green: 190, blue: 30)))
        worker.completePlayback(.success(.eof))
        XCTAssertEqual(worker.playbackStarts, [537, 211])
        XCTAssertEqual(play.title, "Pause", "looping never exposes an idle export gate")
        XCTAssertTrue(seek.isEnabled, "the timeline scrubs during playback")

        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 389,
            image: try solidImage(red: 30, green: 40, blue: 210)))
        loop.performClick(nil)
        XCTAssertEqual(loop.state, .off)
        worker.completePlayback(.success(.eof))
        XCTAssertEqual(worker.playbackStarts, [537, 211],
                       "turning Loop off finishes the current lap without another decoder")
        XCTAssertEqual(play.title, "Play")
        XCTAssertEqual(seek.doubleValue, 389)

        loop.performClick(nil); play.performClick(nil)
        XCTAssertEqual(worker.playbackStarts.last, 211,
                       "Play after completed EOF restarts at the accepted trim start")
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 1_500,
            image: try solidImage(red: 200, green: 30, blue: 40)))
        worker.completePlayback(.success(.eof))
        XCTAssertEqual(Array(worker.playbackStarts.suffix(2)), [211, 211],
                       "the next nonempty lap reopens at the same accepted trim start")
        play.performClick(nil)
        XCTAssertEqual(play.title, "Pausing…")
        XCTAssertFalse(loop.isEnabled, "Loop cannot change while decoder cancellation is pending")
        worker.completePlayback(.success(.eof))
        XCTAssertEqual(play.title, "Play")
        XCTAssertEqual(Array(worker.playbackStarts.suffix(2)), [211, 211],
                       "Pause at a wrap never restarts playback")
        XCTAssertEqual(loop.state, .on, "Pause retains the item-local Loop preference")
    }

    func testLoopEmptyErrorApplySeekAndNewItemLifecycle() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            start: 200, end: 1_800, position: 400))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let loop = try checkbox("Loop recording preview", in: controller.root)
        let play = try button("Play", in: controller.root)
        let save = try button("Save new copy", in: controller.root)
        loop.performClick(nil)
        XCTAssertFalse(controller.dirty); XCTAssertTrue(controller.canEstimate); XCTAssertTrue(save.isEnabled)

        play.performClick(nil)
        worker.completePlayback(.success(.empty))
        XCTAssertEqual(worker.playbackStarts, [400], "zero-frame EOF cannot spin")
        XCTAssertEqual(play.title, "Play"); XCTAssertEqual(loop.state, .on)

        play.performClick(nil)
        worker.completePlayback(.failure(AppBridgeError.backend("loop decoder failed")))
        XCTAssertEqual(worker.playbackStarts, [400, 200])
        XCTAssertEqual(loop.state, .on, "playback errors retain the item-local preference")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("loop decoder failed") })

        let trimEnd = try field("Trim end milliseconds", in: controller.root)
        trimEnd.stringValue = "1600"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: trimEnd))
        worker.requestResult = .success(try presentation(start: 200, end: 1_600,
                                                         position: 400, revision: 1))
        controller.applyPendingEdits()
        XCTAssertEqual(loop.state, .on)
        let acceptedDirty = controller.dirty
        let requestCount = worker.requests.count
        worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 1_500_000,
                                                                  exact: false))
        controller.estimateSizeNow()
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("≈") && $0.contains("MB") })
        loop.performClick(nil); loop.performClick(nil)
        XCTAssertEqual(controller.dirty, acceptedDirty,
                       "Loop never changes accepted or saved editor identity")
        XCTAssertEqual(worker.requests.count, requestCount,
                       "Loop is host-only and never enters the session snapshot")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("≈") && $0.contains("MB") },
                      "Loop leaves the accepted-settings estimate intact")
        XCTAssertTrue(worker.saves.isEmpty); XCTAssertEqual(worker.openCount, 1)
        XCTAssertTrue(controller.canEstimate); XCTAssertTrue(save.isEnabled)

        let seek = try playhead(in: controller.root)
        worker.requestResult = .success(try presentation(start: 200, end: 1_600,
                                                         position: 733, revision: 2))
        seek.scrub(to: 733)
        XCTAssertEqual(loop.state, .on, "Apply and Seek retain Loop for the current item")

        let cleanWorker = FakeRecordingEditorWorker(presentation: try presentation())
        let cleanController = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                        worker: cleanWorker, confirmDiscard: { false })
        defer { cleanController.window.orderOut(nil) }
        cleanController.present(artifact: recordingArtifact(), historyRoot: "/History",
                                outputDirectory: "/Exports")
        let cleanLoop = try checkbox("Loop recording preview", in: cleanController.root)
        cleanLoop.performClick(nil)
        cleanController.present(artifact: recordingArtifact(id: "next-recording"),
                                historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(cleanLoop.state, .off, "each History item defaults Loop off")
        XCTAssertFalse(cleanController.dirty)
    }

    func testSilentPlaybackErrorRestoresAcceptedFrameAndAllowsRetry() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            start: 100, end: 1_500, position: 300))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let play = try button("Play", in: controller.root)
        let seek = try playhead(in: controller.root)
        play.performClick(nil)
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 700,
                                                         image: try solidImage(red: 1, green: 240, blue: 2)))
        XCTAssertEqual(seek.doubleValue, 700)
        worker.completePlayback(.failure(AppBridgeError.backend("decoder stopped")))
        XCTAssertEqual(seek.doubleValue, 300)
        XCTAssertEqual(play.title, "Play"); XCTAssertTrue(play.isEnabled)
        XCTAssertFalse(controller.dirty)
        XCTAssertTrue(labels(in: controller.root).contains {
            $0.contains("accepted preview was restored")
        })
        play.performClick(nil)
        XCTAssertEqual(worker.playbackStarts, [300, 300], "an error retries from accepted position")
    }

    func testSpeakerMutesPreviewPlaybackOnlyAndAppliesWhilePlaying() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            start: 200, end: 1_800, position: 400,
            hasSystemAudio: true, hasMicrophoneAudio: true))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let speaker = try self.speaker(in: controller.root)
        let play = try button("Play", in: controller.root)
        XCTAssertFalse(speaker.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(speaker.accessibilityLabel(), "Mute preview",
                       "each item starts with sound, like the shipping <video>")
        XCTAssertEqual(play.accessibilityLabel(), "Play recording preview")
        let initialRequests = worker.requests.count
        speaker.performClick(nil)
        XCTAssertEqual(speaker.accessibilityLabel(), "Unmute preview"); XCTAssertFalse(controller.dirty)
        speaker.performClick(nil)
        XCTAssertEqual(speaker.accessibilityLabel(), "Mute preview"); XCTAssertFalse(controller.dirty)
        XCTAssertEqual(worker.requests.count, initialRequests)
        XCTAssertTrue(worker.saves.isEmpty, "the speaker never enters editor or export identity")

        play.performClick(nil)
        XCTAssertEqual(worker.playbackSoundSelections, [true])
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 650,
            image: try solidImage(red: 20, green: 210, blue: 30)))
        XCTAssertTrue(speaker.isEnabled, "the speaker works during playback")
        speaker.performClick(nil)
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled,
                      "the audio stream opens with playback, so muting restarts it")
        XCTAssertFalse(speaker.isEnabled, "no second change while the device tears down")
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(worker.playbackSoundSelections, [true, false])
        XCTAssertEqual(Array(worker.playbackStarts.suffix(1)), [650], "playback resumes at the same frame")
        XCTAssertEqual(play.title, "Pause")
        play.performClick(nil)
        worker.completePlayback(.success(.cancelled))

        play.performClick(nil)
        worker.completePlayback(.failure(AppBridgeError.backend("default output device unavailable")))
        XCTAssertEqual(speaker.accessibilityLabel(), "Unmute preview",
                       "device errors retain the explicit speaker choice")
        XCTAssertTrue(labels(in: controller.root).contains {
            $0.contains("playback failed") && $0.contains("default output device unavailable")
        })

        let cleanWorker = FakeRecordingEditorWorker(presentation: try presentation(hasSystemAudio: true))
        let cleanController = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                        worker: cleanWorker, confirmDiscard: { false })
        defer { cleanController.window.orderOut(nil) }
        cleanController.present(artifact: recordingArtifact(id: "clean-recording"),
                                historyRoot: "/History", outputDirectory: "/Exports")
        let cleanSpeaker = try self.speaker(in: cleanController.root)
        cleanSpeaker.performClick(nil)
        XCTAssertEqual(cleanSpeaker.accessibilityLabel(), "Unmute preview")
        cleanController.present(artifact: recordingArtifact(id: "clean-next-recording"),
                                historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(cleanWorker.openCount, 2)
        XCTAssertEqual(cleanSpeaker.accessibilityLabel(), "Mute preview", "a new item starts with sound")
    }

    func testSpeakerHidesWithoutPlayableAudio() throws {
        _ = NSApplication.shared
        for (name, value) in [
            ("no-track", try presentation()),
            ("gif", try presentation(output: NativeRecordingDimensions(width: 320, height: 180),
                                     exportFormat: "gif", hasSystemAudio: true)),
        ] {
            let worker = FakeRecordingEditorWorker(presentation: value)
            let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                       worker: worker, confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(id: name), historyRoot: "/History",
                               outputDirectory: "/Exports")
            XCTAssertTrue(try speaker(in: controller.root).isHiddenOrHasHiddenAncestor, name)
        }
    }

    func testEditorKeysSaveToggleSeekAndTrimLikeShipping() throws {
        _ = NSApplication.shared
        let path = "/Exports/original.mp4"
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 100,
            originalSavePath: path))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(savedPath: path), historyRoot: "/History",
                           outputDirectory: "/Exports")
        func key(_ characters: String, _ code: UInt16, _ modifiers: NSEvent.ModifierFlags = [],
                 repeating: Bool = false) throws -> NSEvent {
            try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero, modifierFlags: modifiers,
                timestamp: 0, windowNumber: controller.window.windowNumber, context: nil,
                characters: characters, charactersIgnoringModifiers: characters,
                isARepeat: repeating, keyCode: code))
        }
        func lastSeek() -> UInt64? { (worker.requests.last?["position_ms"] as? NSNumber)?.uint64Value }
        let timeline = try playhead(in: controller.root)
        controller.window.makeFirstResponder(nil)

        // ⌘S presses Save, even from a field.
        XCTAssertTrue(controller.window.makeFirstResponder(try field("Trim start milliseconds", in: controller.root)))
        XCTAssertTrue(controller.window.performKeyEquivalent(with: try key("s", 1, .command)))
        XCTAssertEqual(worker.replaceCalls, 1)
        controller.window.makeFirstResponder(nil)

        // Space plays through the Play button, and a held key does not toggle again.
        controller.window.makeFirstResponder(nil)
        controller.window.sendEvent(try key(" ", 49))
        XCTAssertEqual(worker.playbackStarts.count, 1)
        controller.window.sendEvent(try key(" ", 49, repeating: true))
        XCTAssertEqual(try button("Pause", in: controller.root).toolTip, "Pause (Space)")
        try button("Pause", in: controller.root).performClick(nil)
        worker.completePlayback(.success(.cancelled))

        // Shift+→ steps 1 s, ← one 33 ms frame (asymmetric so each is distinct).
        worker.requestResult = .success(try presentation(position: 1_100, revision: 1))
        controller.window.sendEvent(try key("\u{f703}", 124, .shift))
        XCTAssertEqual(lastSeek(), 1_100)
        worker.requestResult = .success(try presentation(position: 1_067, revision: 2))
        controller.window.sendEvent(try key("\u{f702}", 123))
        XCTAssertEqual(lastSeek(), 1_067)

        // I and O move the trim edges to the playhead; Home/End seek to them.
        worker.requestResult = .success(try presentation(end: 1_067, position: 1_067, revision: 3))
        controller.window.sendEvent(try key("o", 31))
        XCTAssertEqual(timeline.endMilliseconds, 1_067)
        XCTAssertEqual(try field("Trim end milliseconds", in: controller.root).stringValue, "1067")
        worker.requestResult = .success(try presentation(end: 1_067, position: 400, revision: 4))
        timeline.scrub(to: 400)
        worker.requestResult = .success(try presentation(start: 400, end: 1_067, position: 400, revision: 5))
        controller.window.sendEvent(try key("i", 34))
        XCTAssertEqual(timeline.startMilliseconds, 400)
        XCTAssertEqual(timeline.endMilliseconds, 1_067)
        worker.requestResult = .success(try presentation(start: 400, end: 1_067, position: 1_066, revision: 6))
        controller.window.sendEvent(try key("\u{f72b}", 119))
        XCTAssertEqual(lastSeek(), 1_066, "End seeks to the last included frame before the trim end, not the clip end")

        // A focused field keeps its own keys; only ⌘S still applies there.
        let requests = worker.requests.count
        let trimStart = try field("Trim start milliseconds", in: controller.root)
        XCTAssertTrue(controller.window.makeFirstResponder(trimStart))
        controller.window.sendEvent(try key("\u{f702}", 123))
        controller.window.sendEvent(try key("o", 31))
        XCTAssertEqual(worker.requests.count, requests)
        XCTAssertEqual(timeline.endMilliseconds, 1_067)

    }

    func testSeekPreservesRequestedTargetAtIdleAndAfterTransientPlayback() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 100))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let seek = try playhead(in: controller.root)

        worker.requestResult = .success(try presentation(position: 777, revision: 1))
        seek.scrub(to: 777)
        XCTAssertEqual((worker.requests.last?["position_ms"] as? NSNumber)?.uint64Value, 777,
                       "ordinary seek keeps the newly requested asymmetric target")

        let play = try button("Play", in: controller.root)
        play.performClick(nil)
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 913,
            image: try solidImage(red: 10, green: 20, blue: 30)))
        play.performClick(nil); worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(seek.doubleValue, 913)
        worker.requestResult = .success(try presentation(position: 1_237, revision: 2))
        seek.scrub(to: 1_237)
        XCTAssertEqual((worker.requests.last?["position_ms"] as? NSNumber)?.uint64Value, 1_237,
                       "restoring the accepted still cannot replace a post-playback seek target")
        XCTAssertEqual(seek.doubleValue, 1_237)
        let preview = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSImageView }.first)
        let acceptedPixels = try pixels(try XCTUnwrap(preview.image?.cgImage(
            forProposedRect: nil, context: nil, hints: nil)))
        play.performClick(nil)
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 1_703,
            image: try solidImage(red: 140, green: 25, blue: 60)))
        play.performClick(nil); worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(seek.doubleValue, 1_703)
        seek.scrub(to: 1_237)
        XCTAssertEqual(worker.requests.count, 2, "the accepted frame is already decoded")
        XCTAssertEqual(seek.doubleValue, 1_237)
        XCTAssertEqual(try pixels(try XCTUnwrap(preview.image?.cgImage(
            forProposedRect: nil, context: nil, hints: nil))), acceptedPixels,
            "the duplicate-seek shortcut still restores the accepted pixels after playback")
    }

    func testPlayingTrackSeekCoalescesThroughTeardownAndResumesTheLatestFrame() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 400))
        worker.deferPlayback = true; worker.deferRequest = true
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
        let play = try button("Play", in: controller.root)
        let loop = try checkbox("Loop recording preview", in: controller.root)
        loop.performClick(nil); play.performClick(nil)
        XCTAssertTrue(timeline.seekEnabled && timeline.editingEnabled)
        func pointer(_ type: NSEvent.EventType, _ fraction: CGFloat) throws -> NSEvent {
            let point = timeline.convert(NSPoint(x: 10 + (timeline.bounds.width - 20) * fraction,
                y: timeline.bounds.midY), to: nil)
            return try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: controller.window.windowNumber,
                context: nil, eventNumber: 1, clickCount: 1, pressure: 1))
        }
        timeline.mouseDown(with: try pointer(.leftMouseDown, 0.425))
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled)
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.7))
        XCTAssertTrue(worker.requests.isEmpty, "seek waits for the playing decoder to stop")
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(worker.requests.map { $0["position_ms"] as? UInt64 }, [1400])
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.4))
        worker.completeRequest(.success(try presentation(position: 1400, revision: 1)))
        XCTAssertEqual(worker.requests.map { $0["position_ms"] as? UInt64 }, [1400, 800])
        XCTAssertEqual(worker.playbackStarts, [400], "an obsolete completion does not resume")
        worker.completeRequest(.success(try presentation(position: 800, revision: 2)))
        XCTAssertEqual(worker.playbackStarts, [400, 800], "the latest accepted position resumes, even while held")
        XCTAssertEqual(worker.playbackSoundSelections, [true, true])
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackLoop).isEnabled)
        XCTAssertEqual(play.title, "Pause")
        XCTAssertTrue(timeline.scrubbing && timeline.seekEnabled)
        timeline.mouseUp(with: try pointer(.leftMouseUp, 0.4))
        XCTAssertFalse(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled,
                       "release does not interrupt resumed playback")
        XCTAssertEqual(worker.requests.count, 2)
        XCTAssertFalse(controller.dirty)
    }

    func testPlayingSeekDoesNotResumeAfterFocusLossCloseQuitOrFailure() throws {
        _ = NSApplication.shared
        for stop in ["focus", "close", "quit", "playback-error", "seek-error", "focus-seeking", "quit-seeking"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 400))
            worker.deferPlayback = true; worker.deferRequest = true
            var errors: [String] = []
            let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                worker: worker, reportError: { errors.append($0) }, requestTermination: {})
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
            let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
            try button("Play", in: controller.root).performClick(nil)
            timeline.onSeek?(1400)
            switch stop {
            case "focus": controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
            case "close": XCTAssertFalse(controller.windowShouldClose(controller.window))
            case "quit": XCTAssertFalse(controller.prepareForTermination())
            default: break
            }
            if stop == "playback-error" {
                worker.completePlayback(.failure(AppBridgeError.backend("source removed")))
            } else {
                worker.completePlayback(.success(.cancelled))
            }
            if stop == "seek-error" {
                XCTAssertEqual(worker.requests.count, 1)
                worker.completeRequest(.failure(AppBridgeError.backend("decode failed")))
            } else if stop.hasSuffix("-seeking") {
                XCTAssertEqual(worker.requests.count, 1)
                if stop == "focus-seeking" {
                    controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
                } else { XCTAssertFalse(controller.prepareForTermination()) }
                worker.completeRequest(.success(try presentation(position: 1400, revision: 1)))
            } else { XCTAssertTrue(worker.requests.isEmpty, "\(stop) cancels the queued seek") }
            XCTAssertEqual(worker.playbackStarts, [400], "\(stop) cannot restart playback")
            let expectedErrors: [String]
            switch stop {
            case "quit": expectedErrors = ["Pausing recording playback before quitting…"]
            case "quit-seeking": expectedErrors = ["Cancel or wait for the recording operation before quitting."]
            case "playback-error":
                expectedErrors = ["Sound playback failed: source removed. The accepted preview was restored."]
            case "seek-error": expectedErrors = ["Recording preview failed: decode failed"]
            default: expectedErrors = []
            }
            XCTAssertEqual(errors, expectedErrors,
                           "\(stop) reports its exact failure or Quit veto, never a masked cancellation")
            XCTAssertFalse(controller.dirty)
        }
    }

    func testPauseBeforeDelayedPlaybackStartRetainsAcceptedDisplayedPosition() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            start: 200, end: 1_800, position: 1_937))
        worker.deferPlayback = true
        worker.deferPlaybackStarted = true
        worker.playbackMetadata = RecordingPlaybackMetadata(startPositionMilliseconds: 200,
                                                             width: 640, height: 360,
                                                             framesPerSecond: 24,
                                                             audioEnabled: true)
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let play = try button("Play", in: controller.root)
        let seek = try playhead(in: controller.root)
        let preview = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        let acceptedFrame = preview.image

        play.performClick(nil)
        XCTAssertEqual(worker.playbackStarts, [1_937])
        play.performClick(nil)
        XCTAssertEqual(play.title, "Pausing…")
        XCTAssertEqual(seek.doubleValue, 1_937)

        worker.completePlaybackStarted()
        XCTAssertEqual(play.title, "Pausing…", "late metadata cannot replace the Pausing state")
        XCTAssertEqual(seek.doubleValue, 1_937,
                       "zero-frame Pause retains the accepted still that was actually displayed")
        XCTAssertTrue(preview.image === acceptedFrame)
        worker.completePlayback(.success(.cancelled))

        play.performClick(nil)
        XCTAssertEqual(worker.playbackStarts, [1_937, 1_937],
                       "the next Play resumes the accepted displayed source position")
    }

    func testPlaybackControlsDoNotOverlapAtSupportedWidths() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            position: 0, hasSystemAudio: true))
        let tokens = Tokens.variants["light-mustard"]!
        let controller = RecordingEditorController(tokens: tokens,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let play = try button("Play", in: controller.root)
        let fit = try button("Fit", in: controller.root)
        let seek = try playhead(in: controller.root)
        let loop = try checkbox("Loop recording preview", in: controller.root)
        let sound = try speaker(in: controller.root)
        let viewport = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSScrollView }
            .first { $0.accessibilityLabel() == "Recording preview viewport" })
        let caption = try field("Recording playhead time", in: controller.root)
        func frame(_ view: NSView) -> NSRect { view.convert(view.bounds, to: controller.root) }

        XCTAssertEqual(seek.doubleValue, 0, "layout coverage keeps the playhead at source start")
        XCTAssertTrue(play.circular && play.iconOnly, "Play is the shipping overlay circle")
        // Shipping `.recording-preview-loop`: quiet pill toggles, not checkboxes.
        XCTAssertEqual((loop as? RecordingPreviewToggle)?.leadingIcon, "loop")
        XCTAssertFalse(ShippingIcons.polylines("loop").isEmpty)
        XCTAssertTrue(sound.iconOnly, "the speaker is an icon, not a labelled pill")
        XCTAssertFalse(ShippingIcons.polylines("volume").isEmpty)
        XCTAssertFalse(ShippingIcons.polylines("volume-muted").isEmpty)
        XCTAssertEqual(loop.state, .off, "Loop preview starts off")
        loop.performClick(nil)
        XCTAssertEqual(loop.state, .on, "the pill keeps NSButton on/off state")
        loop.performClick(nil)
        XCTAssertEqual(loop.state, .off)
        for size in [NSSize(width: 760, height: 540), NSSize(width: 960, height: 600)] {
            controller.window.setContentSize(size)
            for view in [play, fit, seek, loop, sound, caption] as [NSView] {
                XCTAssertFalse(view.isHiddenOrHasHiddenAncestor)
            }
            XCTAssertGreaterThan(seek.frame.width, 0)
            XCTAssertTrue(caption.stringValue.hasPrefix("0:00.000 / "))
            XCTAssertFalse(caption.stringValue.contains("Source"),
                           "the caption is only the time, not source or export details")
            let gap = tokens.number("s-2")
            // Toolbar order: the speaker, Loop preview, then Fit | 100%. The
            // comparison is automatic, so there is no Compare toggle.
            XCTAssertNil(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
                .first { $0.title == "Compare" })
            XCTAssertLessThanOrEqual(frame(sound).maxX + gap, frame(loop).minX,
                                     "the speaker must not overlap Loop at width \(size.width)")
            let speed = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? TokenSlider }
                .first { $0.accessibilityLabel() == "Playback speed" })
            XCTAssertLessThanOrEqual(frame(speed).maxX + gap, frame(sound).minX,
                                     "the speed slider and its percent must not overlap the speaker")
            XCTAssertLessThanOrEqual(frame(loop).maxX + gap, frame(fit).minX,
                                     "Loop must not overlap Fit at width \(size.width)")
            XCTAssertTrue(frame(viewport).insetBy(dx: -1, dy: -1).contains(frame(play)),
                          "Play overlays the preview media at width \(size.width)")
            XCTAssertLessThan(frame(play).maxX, frame(viewport).midX,
                              "Play sits in the media's corner, clear of the middle")
        }
    }

    func testPreviewFitActualSizeLifecycleIsDisplayOnlyAndItemLocal() throws {
        _ = NSApplication.shared
        let accepted = try presentation(position: 417, sourceWidth: 1_600, sourceHeight: 900,
                                        previewWidth: 1_200, previewHeight: 800)
        let worker = FakeRecordingEditorWorker(presentation: accepted)
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        controller.window.setContentSize(NSSize(width: 760, height: 540))
        let fit = try button("Fit", in: controller.root)
        let actual = try button("100%", in: controller.root)
        let image = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        let scroll = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSScrollView }
            .first { $0.accessibilityLabel() == "Recording preview viewport" })
        XCTAssertTrue(fit.selected); XCTAssertFalse(actual.selected)
        XCTAssertLessThan(image.frame.width, 1_200)

        worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 4_567, exact: true))
        controller.estimateSizeNow()
        let estimateLabel = try field("Recording size estimate", in: controller.root)
        let estimateText = estimateLabel.stringValue
        XCTAssertEqual(estimateText, "4.6 KB")
        let dirty = controller.dirty
        let requests = worker.requests.count
        let pixelWidth = { image.image?.cgImage(forProposedRect: nil, context: nil, hints: nil)?.width }
        XCTAssertLessThan(try XCTUnwrap(pixelWidth()), 1_200,
                          "Fit holds the frame at the size it is displayed")
        actual.performClick(nil)
        XCTAssertFalse(fit.selected); XCTAssertTrue(actual.selected)
        XCTAssertEqual(image.frame.size, NSSize(width: 1_200, height: 800),
                       "100% is one decoded image pixel per logical point")
        XCTAssertTrue(scroll.hasHorizontalScroller); XCTAssertTrue(scroll.hasVerticalScroller)
        XCTAssertEqual(pixelWidth(), 1_200, "100% shows the full decoded frame")
        XCTAssertEqual(controller.dirty, dirty); XCTAssertEqual(worker.requests.count, requests)
        XCTAssertEqual(estimateLabel.stringValue, estimateText,
                       "display scale leaves the accepted estimate intact")

        let play = try button("Play", in: controller.root)
        play.performClick(nil)
        XCTAssertTrue(actual.isEnabled, "display scale remains available during playback")
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 733,
            image: try fixtureImage(width: 640, height: 360)))
        XCTAssertTrue(actual.selected)
        XCTAssertEqual(image.frame.size, NSSize(width: 640, height: 360),
                       "100% follows the current decoded motion-frame dimensions")
        fit.performClick(nil); actual.performClick(nil)
        XCTAssertEqual(worker.playbackStarts, [417])
        XCTAssertEqual(worker.requests.count, requests,
                       "scale changes never acquire a worker operation")
        play.performClick(nil); worker.completePlayback(.success(.cancelled))
        XCTAssertTrue(actual.selected, "Pause retains the item-local display preference")

        let trimEnd = try field("Trim end milliseconds", in: controller.root)
        trimEnd.stringValue = "1700"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: trimEnd))
        worker.requestResult = .success(try presentation(end: 1_700, position: 417, revision: 1,
            sourceWidth: 1_600, sourceHeight: 900, previewWidth: 480, previewHeight: 270))
        controller.applyPendingEdits()
        XCTAssertTrue(actual.selected, "Apply preserves 100%")

        worker.requestResult = .success(try presentation(end: 1_700, position: 811, revision: 2,
            sourceWidth: 1_600, sourceHeight: 900, previewWidth: 320, previewHeight: 120))
        let seek = try playhead(in: controller.root)
        seek.scrub(to: 811)
        XCTAssertTrue(actual.selected, "Seek preserves 100%")
        XCTAssertEqual(image.frame.size, NSSize(width: 320, height: 120))
        XCTAssertEqual(image.frame.midX, scroll.documentView!.bounds.midX, accuracy: 0.5)
        XCTAssertEqual(image.frame.midY, scroll.documentView!.bounds.midY, accuracy: 0.5,
                       "smaller decoded images remain centered")

        let cleanWorker = FakeRecordingEditorWorker(presentation: accepted)
        let cleanController = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                        worker: cleanWorker,
                                                        confirmDiscard: { false })
        defer { cleanController.window.orderOut(nil) }
        cleanController.present(artifact: recordingArtifact(), historyRoot: "/History",
                                outputDirectory: "/Exports")
        try button("100%", in: cleanController.root).performClick(nil)
        cleanController.present(artifact: recordingArtifact(id: "next-recording"),
                                historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertTrue(try button("Fit", in: cleanController.root).selected)
        XCTAssertFalse(try button("100%", in: cleanController.root).selected,
                       "each History item defaults to Fit")
    }

    func testActualSizeCropUsesScrolledImageRectAndEndsGestureOnViewportChanges() throws {
        _ = NSApplication.shared
        let crop = NativeRecordingCropRect(x: 140, y: 90, width: 500, height: 300)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            position: 433, sourceWidth: 1_200, sourceHeight: 800,
            previewWidth: 600, previewHeight: 400, crop: crop))
        worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 433,
            image: try fixtureImage(width: 1_200, height: 800)))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        controller.window.setContentSize(NSSize(width: 760, height: 540))
        try button("100%", in: controller.root).performClick(nil)
        try button("Adjust crop", in: controller.root).performClick(nil)
        let overlay = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingCropOverlay }.first)
        let image = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        let scroll = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSScrollView }
            .first { $0.accessibilityLabel() == "Recording preview viewport" })
        XCTAssertEqual(overlay.fittedImageRect, image.frame)
        XCTAssertEqual(image.frame.size, NSSize(width: 1_200, height: 800))

        scroll.contentView.scroll(to: NSPoint(x: 113, y: 71))
        scroll.reflectScrolledClipView(scroll.contentView)
        let beforeX = try field("Recording crop X", in: controller.root).stringValue
        let start = NSPoint(x: overlay.displayedCropRect.midX,
                            y: overlay.displayedCropRect.midY)
        overlay.beginDrag(.move, at: start)
        scroll.contentView.scroll(to: NSPoint(x: 151, y: 109))
        scroll.reflectScrolledClipView(scroll.contentView)
        overlay.continueDrag(at: NSPoint(x: start.x + 23, y: start.y + 17))
        XCTAssertEqual(try field("Recording crop X", in: controller.root).stringValue, beforeX,
                       "scrolling ends an active crop gesture")
        let visibleCrop = overlay.displayedCropRect.intersection(overlay.visibleRect)
        XCTAssertFalse(visibleCrop.isEmpty, "the staged crop intersects the scrolled viewport")
        let dispatchStart = NSPoint(x: visibleCrop.midX, y: visibleCrop.midY)
        XCTAssertTrue(overlay.visibleRect.contains(dispatchStart),
                      "the root-dispatched drag starts inside the scrolled viewport")

        try dispatchCropOverlayMouse(.leftMouseDown, at: dispatchStart, to: overlay, in: controller)
        try dispatchCropOverlayMouse(.leftMouseDragged, at: dispatchStart, to: overlay,
                                     in: controller, deltaX: 13, deltaY: -7)
        try dispatchCropOverlayMouse(.leftMouseUp, at: dispatchStart, to: overlay,
                                     in: controller, deltaX: 13, deltaY: -7)
        XCTAssertEqual(try field("Recording crop X", in: controller.root).stringValue, "153")
        XCTAssertEqual(try field("Recording crop Y", in: controller.root).stringValue, "97",
                       "a negative window-space Y delta is positive in the flipped crop overlay")
        XCTAssertTrue(worker.requests.isEmpty)

        overlay.beginDrag(.move, at: NSPoint(x: overlay.displayedCropRect.midX,
                                             y: overlay.displayedCropRect.midY))
        try button("Fit", in: controller.root).performClick(nil)
        let staged = try field("Recording crop X", in: controller.root).stringValue
        overlay.continueDrag(at: NSPoint(x: overlay.displayedCropRect.midX + 30,
                                         y: overlay.displayedCropRect.midY + 20))
        XCTAssertEqual(try field("Recording crop X", in: controller.root).stringValue, staged,
                       "scale changes end active crop gestures")
        XCTAssertTrue(controller.dirty, "the staged crop remains pending without publishing")
        XCTAssertTrue(worker.requests.isEmpty)
    }

    func testPlaybackPauseCompletesBeforeSessionSwitchAndTerminationRetry() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 250))
        worker.deferPlayback = true
        var terminationRequests = 0
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, confirmDiscard: { false },
            requestTermination: { terminationRequests += 1 })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        try button("Play", in: controller.root).performClick(nil)
        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled)
        XCTAssertEqual(worker.openCount, 1, "new session waits for decoder teardown")
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(worker.openCount, 2)

        try button("Play", in: controller.root).performClick(nil)
        XCTAssertFalse(controller.prepareForTermination())
        XCTAssertEqual(terminationRequests, 0)
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(terminationRequests, 1,
                       "quit retries only after playback process teardown completes")
    }

    func testPlaybackFocusLossAndMiniaturizePauseWithoutPostStopFrames() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 100))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let play = try button("Play", in: controller.root)
        let seek = try playhead(in: controller.root)
        play.performClick(nil)
        controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification,
                                                   object: controller.window))
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled)
        worker.completePlayback(.success(.cancelled))
        let stoppedPosition = seek.doubleValue
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 900,
                                                         image: try solidImage(red: 2, green: 3, blue: 4)))
        XCTAssertEqual(seek.doubleValue, stoppedPosition,
                       "completed playback drops queued or stale frame delivery")

        play.performClick(nil)
        controller.windowDidMiniaturize(Notification(name: NSWindow.didMiniaturizeNotification,
                                                     object: controller.window))
        XCTAssertEqual(play.title, "Pausing…")
    }

    func testPlaybackCloseWaitsForDecoderTeardownBeforeClosingSession() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 100))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { true })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        XCTAssertFalse(controller.window.isReleasedWhenClosed,
                       "ARC retains the controller's window across close and reopen")
        try button("Play", in: controller.root).performClick(nil)
        controller.window.performClose(nil)
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled)
        XCTAssertEqual(worker.closeCount, 0)
        worker.completePlayback(.success(.cancelled))
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        XCTAssertEqual(worker.closeCount, 1,
                       "session close is queued only after playback Drop finishes")
        XCTAssertFalse(controller.window.isVisible,
                       "the completed close is not reentrant with playback teardown")

        controller.present(artifact: recordingArtifact(id: "reopened-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        XCTAssertTrue(controller.window.isVisible)
        XCTAssertEqual(worker.openCount, 2,
                       "the retained controller and window reopen after actual close")
    }

    func testMenuCloseWindowRunsTheRecordingEditorCloseTrigger() throws {
        _ = NSApplication.shared
        let placeholder = Selector(("menuPlaceholder:"))
        let menu = AppMainMenu(appName: "Captures", quitTitle: "Quit Captures",
            actions: AppMainMenuActions(target: NSObject(), quit: placeholder, find: placeholder,
                                        findNext: placeholder, findPrevious: placeholder))
        let close = try XCTUnwrap(menu.windowsMenu.items.first { $0.title == "Close Window" })
        let action = try XCTUnwrap(close.action)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 100))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { true })
        var closed: [String] = []
        controller.didClose = { closed.append($0) }
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")

        // Playback vetoes ⌘W until its teardown finishes, as the close button does.
        try button("Play", in: controller.root).performClick(nil)
        controller.window.perform(action, with: close)
        XCTAssertTrue(controller.window.isVisible)
        XCTAssertEqual(closed, [])
        worker.completePlayback(.success(.cancelled))
        let deadline = Date().addingTimeInterval(5)
        while closed.isEmpty && Date() < deadline {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        }
        XCTAssertEqual(closed, ["recording-id"], "⌘W fires the editor close trigger")
        XCTAssertEqual(worker.closeCount, 1)
        XCTAssertFalse(controller.window.isVisible)

        // An idle editor closes straight away.
        worker.initial = try presentation(artifactID: "second-recording")
        controller.present(artifact: recordingArtifact(id: "second-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        XCTAssertTrue(controller.window.isVisible)
        controller.window.perform(action, with: close)
        XCTAssertEqual(closed, ["recording-id", "second-recording"])
        XCTAssertEqual(worker.closeCount, 2)
        XCTAssertFalse(controller.window.isVisible)
    }

    func testSoundPlaybackRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                start: 200, end: 1_800, position: 400,
                hasSystemAudio: true, hasMicrophoneAudio: true))
            worker.deferPlayback = true
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            let play = try button("Play", in: controller.root)
            let loop = try checkbox("Loop recording preview", in: controller.root)
            worker.playbackMetadata = RecordingPlaybackMetadata(startPositionMilliseconds: 400,
                width: 640, height: 360, framesPerSecond: 24, audioEnabled: true)
            loop.state = .on; _ = loop.sendAction(loop.action, to: loop.target)
            play.performClick(nil)
            worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 700,
                image: try solidImage(red: 20, green: 210, blue: 30)))
            try render(controller.root, name: "recording-editor-sound-looping-\(appearance)")

            play.performClick(nil); worker.completePlayback(.success(.cancelled))
            try render(controller.root, name: "recording-editor-sound-paused-\(appearance)")

            controller.window.setContentSize(NSSize(width: 760, height: 540))
            play.performClick(nil)
            worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 1_100,
                image: try solidImage(red: 30, green: 40, blue: 220)))
            try render(controller.root, name: "recording-editor-sound-looping-minimum-\(appearance)")
            play.performClick(nil); worker.completePlayback(.success(.cancelled))
            try render(controller.root, name: "recording-editor-sound-paused-minimum-\(appearance)")
            play.performClick(nil)
            worker.completePlayback(.failure(AppBridgeError.backend("decoder stopped")))
            try render(controller.root, name: "recording-editor-sound-error-minimum-\(appearance)")
        }
    }

    func testGifFrameRateRenderedNormalMinimumAndControlSeparation() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                output: NativeRecordingDimensions(width: 320, height: 180),
                exportFormat: "gif", framesPerSecond: 24,
                hasSystemAudio: true, hasMicrophoneAudio: true))
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            let fps = try popup("GIF frame rate", in: controller.root)
            let maximumWidth = try popup("GIF maximum width", in: controller.root)
            let destination = try field("Recording destination", in: controller.root)
            let change = try button("Change…", in: controller.root)
            XCTAssertEqual(fps.titleOfSelectedItem, "24 FPS")
            XCTAssertEqual(maximumWidth.titleOfSelectedItem, "800 px")
            XCTAssertFalse(fps.isHiddenOrHasHiddenAncestor)
            XCTAssertFalse(maximumWidth.isHiddenOrHasHiddenAncestor)
            XCTAssertEqual(try field("Recording editor title", in: controller.root).stringValue,
                           "Edit recording", "a video source keeps its title while saving a GIF")
            XCTAssertEqual(try popup("Recording export format", in: controller.root).titleOfSelectedItem,
                           ".gif")
            try render(controller.root, name: "recording-editor-gif-24-fps-\(appearance)")

            controller.window.setContentSize(NSSize(width: 760, height: 540))
            // `.editor-output-card`: Frame rate beside Maximum width.
            XCTAssertLessThanOrEqual(fps.frame.maxX + 8, maximumWidth.frame.minX)
            XCTAssertTrue(fps.superview === maximumWidth.superview)
            XCTAssertTrue(fps.superview!.bounds.contains(maximumWidth.frame))
            XCTAssertLessThanOrEqual(destination.frame.maxX + 4, change.frame.minX,
                                     "the save folder never runs under Change…")
            // `.recording-destination output` shows up to 190px of the path.
            XCTAssertGreaterThanOrEqual(destination.frame.width,
                min(150, ceil((destination.stringValue as NSString).size(withAttributes: [
                    .font: destination.font as Any]).width)),
                "the save folder is not squeezed to a few characters")
            XCTAssertLessThanOrEqual(destination.frame.width, 190)
            // GIFs replace the audio rows with the shipping note.
            let gifNote = try XCTUnwrap(descendants(in: controller.root)
                .compactMap { $0 as? NSTextField }
                .first { $0.stringValue == "GIFs do not include recorded audio." })
            XCTAssertFalse(gifNote.isHiddenOrHasHiddenAncestor)
            XCTAssertTrue(gifNote.superview!.bounds.contains(gifNote.frame))
            XCTAssertTrue(try checkbox("Mono audio output", in: controller.root).isHidden)
            try render(controller.root,
                       name: "recording-editor-gif-24-fps-minimum-\(appearance)")

            fps.selectItem(withTitle: "8 FPS"); _ = fps.sendAction(fps.action, to: fps.target)
            maximumWidth.selectItem(withTitle: "320 px")
            _ = maximumWidth.sendAction(maximumWidth.action, to: maximumWidth.target)
            XCTAssertTrue(controller.dirty)
            try render(controller.root,
                       name: "recording-editor-gif-8-fps-320-width-staged-minimum-\(appearance)")
        }
    }

    func testMaximumSizeRenderedNormalMinimumAndInvalidStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let uncappedWorker = FakeRecordingEditorWorker(presentation: try presentation())
            uncappedWorker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 1_500_000,
                                                                              exact: true))
            let uncapped = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: uncappedWorker,
                confirmDiscard: { false })
            defer { uncapped.window.orderOut(nil) }
            uncapped.present(artifact: recordingArtifact(), historyRoot: "/History",
                             outputDirectory: "/Exports")
            let uncappedLabel = try field("Recording size estimate", in: uncapped.root)
            XCTAssertEqual(uncappedLabel.stringValue, "—")
            XCTAssertFalse(descendants(in: uncapped.root).contains {
                ($0 as? CaptureButton)?.title == "Estimate size" }, "shipping has no Estimate size button")
            // Shipping estimates on its own, debounced after the settings settle.
            pump(until: { uncappedLabel.stringValue == "1.5 MB" })
            for (suffix, size) in [("normal", NSSize(width: 960, height: 600)),
                                   ("minimum", NSSize(width: 760, height: 540))] {
                uncapped.window.setContentSize(size)
                XCTAssertTrue(try XCTUnwrap(uncappedLabel.superview).bounds.contains(uncappedLabel.frame),
                              "\(appearance) \(suffix) estimate label stays in its card")
                try render(uncapped.root,
                           name: "recording-editor-estimate-\(appearance)-\(suffix)")
            }
            let mode = try popup("Save quality", in: uncapped.root)
            let uncappedQuality = try popup("Recording export quality", in: uncapped.root)
            XCTAssertEqual(mode.titleOfSelectedItem, "Preserve quality")
            XCTAssertTrue(uncappedQuality.isHidden, "Preserve quality has no Compress preset")
            choose(mode, "Compress")
            XCTAssertFalse(uncappedQuality.isHidden)
            XCTAssertEqual(uncappedQuality.titleOfSelectedItem, "Highest",
                           "Compress starts from the shipping Highest preset")
            choose(uncappedQuality, "Tiny")
            choose(mode, "Maximum file size")
            XCTAssertTrue(uncappedQuality.isHidden)
            XCTAssertEqual(uncappedQuality.titleOfSelectedItem, "Tiny",
                           "Maximum keeps the remembered Compress preset")
            try render(uncapped.root,
                       name: "recording-editor-maximum-from-tiny-minimum-\(appearance)")

            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                saveMaximumBytes: 100_019))
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            let maximum = try popup("Save quality", in: controller.root)
            let value = try field("Maximum recording file size value", in: controller.root)
            let unit = try popup("Maximum recording file size unit", in: controller.root)
            let warning = try field("Maximum recording file size preview warning",
                                    in: controller.root)
            XCTAssertEqual(maximum.titleOfSelectedItem, "Maximum file size")
            XCTAssertEqual(value.stringValue, "0.100019")
            XCTAssertEqual(unit.titleOfSelectedItem, "MB")
            XCTAssertFalse(warning.isHiddenOrHasHiddenAncestor)
            XCTAssertFalse(controller.canEstimate, "a hard limit shows its cap, not an estimate")
            try render(controller.root, name: "recording-editor-maximum-size-\(appearance)")

            controller.window.setContentSize(NSSize(width: 760, height: 540))
            let card = try XCTUnwrap(warning.superview)
            XCTAssertTrue(card.bounds.contains(warning.frame),
                          "minimum layout keeps the complete budget-free warning in its card")
            XCTAssertTrue(card.bounds.contains(unit.frame))
            XCTAssertLessThanOrEqual(value.frame.maxX + 8, unit.frame.minX)
            let capLabel = try field("Recording size estimate", in: controller.root)
            XCTAssertEqual(capLabel.stringValue, "≤ 100 KB")
            XCTAssertTrue(card.bounds.contains(capLabel.frame))
            try render(controller.root,
                       name: "recording-editor-maximum-size-minimum-\(appearance)")

            value.stringValue = ".099999"
            controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                         object: value))
            // Shipping shows "—" for an invalid limit; the field explains why.
            XCTAssertEqual(capLabel.stringValue, "—")
            XCTAssertTrue(descendants(in: controller.root).contains {
                ($0 as? NSTextField)?.stringValue == "Enter at least 100 KB (decimal units)."
                    && !$0.isHiddenOrHasHiddenAncestor })
            XCTAssertFalse(controller.canApplyEdits)
            try render(controller.root,
                       name: "recording-editor-maximum-size-invalid-minimum-\(appearance)")
        }
    }

    func testPreviewScaleRenderedFitActualPausedAndSourceStates() throws {
        _ = NSApplication.shared
        let crop = NativeRecordingCropRect(x: 140, y: 90, width: 500, height: 300)
        for appearance in ["light", "dark"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                position: 433, sourceWidth: 1_200, sourceHeight: 800,
                previewWidth: 1_200, previewHeight: 800, crop: crop))
            worker.deferPlayback = true
            worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 433,
                image: try fixtureImage(width: 1_200, height: 800)))
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            for (suffix, size) in [("normal", NSSize(width: 960, height: 760)),
                                   ("minimum", NSSize(width: 760, height: 540))] {
                controller.window.setContentSize(size)
                try render(controller.root,
                           name: "recording-editor-preview-fit-\(appearance)-\(suffix)")
                try button("100%", in: controller.root).performClick(nil)
                try render(controller.root,
                           name: "recording-editor-preview-actual-\(appearance)-\(suffix)")
                try button("Fit", in: controller.root).performClick(nil)
            }

            controller.window.setContentSize(NSSize(width: 760, height: 540))
            try button("100%", in: controller.root).performClick(nil)
            let play = try button("Play", in: controller.root)
            play.performClick(nil)
            worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 733,
                image: try fixtureImage(width: 640, height: 360)))
            play.performClick(nil); worker.completePlayback(.success(.cancelled))
            try render(controller.root,
                       name: "recording-editor-preview-actual-paused-\(appearance)-minimum")

            try button("Adjust crop", in: controller.root).performClick(nil)
            try render(controller.root,
                       name: "recording-editor-preview-actual-source-\(appearance)-minimum")
        }
    }

    func testSourceThumbnailsLoadOnceWithoutMutatingEditorState() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingTrimTimeline }.first)
        XCTAssertEqual(worker.thumbnailCalls, 1)
        XCTAssertEqual(timeline.thumbnailStateDescription,
                       "12 source-relative timeline thumbnails")
        XCTAssertFalse(controller.dirty)
        XCTAssertTrue(worker.requests.isEmpty)
        XCTAssertTrue(worker.saves.isEmpty)

        let seek = try playhead(in: controller.root)
        seek.scrub(to: 500)
        let start = try field("Trim start milliseconds", in: controller.root)
        start.stringValue = "100"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        worker.requestResult = .success(try presentation(start: 100, position: 500, revision: 2))
        controller.applyPendingEdits()
        XCTAssertEqual(worker.thumbnailCalls, 1,
                       "seek and accepted edits never regenerate immutable source thumbnails")
    }

    func testThumbnailFailureCancelRetryAndNewSessionClearPriorStrip() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        worker.thumbnailResult = .failure(AppBridgeError.backend("sprite unavailable"))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { true })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingTrimTimeline }.first)
        let retry = try button("Retry", in: controller.root)
        let loop = try checkbox("Loop recording preview", in: controller.root)
        XCTAssertEqual(timeline.thumbnailStateDescription, "Timeline unavailable")
        XCTAssertFalse(retry.isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(loop.isEnabled)
        XCTAssertTrue(try playhead(in: controller.root).isEnabled,
                      "thumbnail failure leaves the rest of editing available")
        XCTAssertFalse(controller.dirty)

        worker.deferThumbnails = true
        retry.performClick(nil)
        XCTAssertEqual(timeline.thumbnailStateDescription, "Loading timeline…")
        // Like shipping, thumbnails grey nothing: Loop only changes local
        // playback, and staged edits apply once the worker is free.
        XCTAssertTrue(loop.isEnabled)
        XCTAssertTrue(try field("Trim start milliseconds", in: controller.root).isEnabled)
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
        let seeksBefore = worker.requests.filter { $0["operation"] as? String == "seek" }.count
        timeline.onSeek?(700)
        XCTAssertEqual(worker.requests.filter { $0["operation"] as? String == "seek" }.count, seeksBefore,
                       "a seek waits for the worker")
        XCTAssertFalse(controller.windowShouldClose(controller.window),
                       "accepted thumbnail generation uses the existing busy close gate")
        let cancel = try button("Cancel thumbnails", in: controller.root)
        cancel.performClick(nil)
        XCTAssertTrue(try XCTUnwrap(worker.observedThumbnailCancel).isCancelled)
        XCTAssertEqual(timeline.thumbnailStateDescription, "Cancelling…")
        worker.completeThumbnails(.failure(AppBridgeError.backend("operation cancelled")))
        pump(until: { worker.requests.last?["operation"] as? String == "seek" })
        XCTAssertEqual(worker.requests.last?["position_ms"] as? UInt64, 700,
                       "the seek made during thumbnails runs once they finish")
        XCTAssertEqual(timeline.thumbnailStateDescription, "Timeline loading cancelled")
        XCTAssertFalse(retry.isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(loop.isEnabled)
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)

        worker.deferThumbnails = false
        worker.thumbnailResult = .success(fakeTimelineImage())
        retry.performClick(nil)
        XCTAssertEqual(worker.thumbnailCalls, 3)
        XCTAssertEqual(timeline.thumbnailStateDescription,
                       "12 source-relative timeline thumbnails")
        worker.deferThumbnails = true
        controller.present(artifact: recordingArtifact(id: "another-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.thumbnailCalls, 4)
        XCTAssertEqual(timeline.thumbnailStateDescription, "Loading timeline…",
                       "a new item clears the prior recording's retained strip")
        worker.completeThumbnails(.success(fakeTimelineImage()))
        XCTAssertEqual(timeline.thumbnailStateDescription,
                       "12 source-relative timeline thumbnails")
    }

    func testCropAndResolutionGeometryBridgeUsesSharedBoundsAndPresets() throws {
        let source = NativeRecordingDimensions(width: 320, height: 180)
        let crop = NativeRecordingCropRect(x: 10, y: 60, width: 160, height: 90)
        XCTAssertEqual(NativeRecordingGeometry.resizeLocked(crop, source: source,
            axis: .width, value: 300),
            NativeRecordingCropRect(x: 10, y: 60, width: 213, height: 120))
        XCTAssertEqual(NativeRecordingGeometry.resizeLocked(crop, source: source,
            axis: .height, value: 0),
            NativeRecordingCropRect(x: 10, y: 60, width: 4, height: 2))

        XCTAssertEqual(NativeRecordingGeometry.constrain(
            NativeRecordingDimensions(width: 4_001, height: 2_003), preset: .p1080),
            NativeRecordingDimensions(width: 2_156, height: 1_080))
        XCTAssertEqual(NativeRecordingGeometry.constrain(
            NativeRecordingDimensions(width: 1_283, height: 721), preset: .p720),
            NativeRecordingDimensions(width: 1_280, height: 720))
        XCTAssertEqual(NativeRecordingGeometry.constrain(
            NativeRecordingDimensions(width: 1_001, height: 501), preset: .original),
            NativeRecordingDimensions(width: 1_000, height: 500))
    }

    func testGraphicalCropMapsFlippedLetterboxCoordinatesThroughSharedGeometry() throws {
        _ = NSApplication.shared
        let overlay = RecordingCropOverlay(tokens: Tokens.variants["light-mustard"]!)
        overlay.frame = NSRect(x: 0, y: 0, width: 424, height: 224)
        overlay.sourceSize = NativeRecordingDimensions(width: 400, height: 200)
        overlay.crop = NativeRecordingCropRect(x: 40, y: 20, width: 200, height: 100)
        overlay.isHidden = false; overlay.lockAspect = false; overlay.setEditingEnabled(true)
        XCTAssertTrue(overlay.isFlipped)
        XCTAssertEqual(overlay.fittedImageRect, NSRect(x: 12, y: 12, width: 400, height: 200))
        XCTAssertEqual(overlay.displayedCropRect, NSRect(x: 52, y: 32, width: 200, height: 100))
        XCTAssertEqual(overlay.displayedSizeLabel, "200 × 100", "shipping's crop size badge")

        var staged: [NativeRecordingCropRect] = []
        overlay.onStage = { staged.append($0) }
        let southEast = NSPoint(x: overlay.displayedCropRect.maxX,
                                y: overlay.displayedCropRect.maxY)
        overlay.beginDrag(.southEast, at: southEast)
        overlay.continueDrag(at: NSPoint(x: southEast.x + 40, y: southEast.y + 20))
        overlay.endDrag()
        XCTAssertEqual(staged.last,
                       NativeRecordingCropRect(x: 40, y: 20, width: 240, height: 120))

        let movedFrom = NSPoint(x: overlay.displayedCropRect.midX,
                                y: overlay.displayedCropRect.midY)
        overlay.beginDrag(.move, at: movedFrom)
        overlay.continueDrag(at: NSPoint(x: movedFrom.x - 20, y: movedFrom.y + 20))
        overlay.endDrag()
        XCTAssertEqual(staged.last,
                       NativeRecordingCropRect(x: 20, y: 40, width: 240, height: 120),
                       "positive flipped-view Y maps to positive top-down source Y")

        overlay.lockAspect = true
        overlay.nudge(.northWest, deltaX: -10, deltaY: -10)
        XCTAssertEqual(staged.last,
                       NativeRecordingCropRect(x: 0, y: 30, width: 260, height: 130))
    }

    func testGraphicalCropSourceModeCachesStagesAndRestoresPriorDisplay() throws {
        _ = NSApplication.shared
        let initialCrop = NativeRecordingCropRect(x: 40, y: 20, width: 160, height: 90)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            position: 400, crop: initialCrop))
        let source = try solidImage(width: 320, height: 180, red: 18, green: 90, blue: 170)
        worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 400,
                                                             image: source))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let image = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        let acceptedImage = image.image
        worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 1_234_567,
                                                                 exact: false))
        controller.estimateSizeNow()
        let acceptedEstimate = try XCTUnwrap(labels(in: controller.root).first {
            $0.contains("≈") && $0.contains("MB")
        })
        var adjust = try button("Adjust crop", in: controller.root)
        let play = try button("Play", in: controller.root)
        let overlay = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingCropOverlay }.first)

        adjust.performClick(nil)
        XCTAssertEqual(worker.sourceCalls, 1)
        XCTAssertEqual(adjust.title, "Done cropping")
        XCTAssertFalse(overlay.isHidden); XCTAssertTrue(overlay.editingEnabled)
        XCTAssertFalse(play.isEnabled)
        XCTAssertEqual(image.image?.size, NSSize(width: 320, height: 180))
        XCTAssertFalse(controller.dirty, "source display mode is transient host state")
        XCTAssertTrue(labels(in: controller.root).contains(acceptedEstimate),
                      "source display mode retains the accepted estimate")
        XCTAssertTrue(worker.requests.isEmpty)

        overlay.lockAspect = false
        overlay.nudge(.east, deltaX: 11, deltaY: 0)
        XCTAssertTrue(controller.dirty)
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue, "171")
        XCTAssertEqual(try field("Recording output width", in: controller.root).stringValue, "171",
                       "Original reflects the staged crop without explicit output rounding")
        let outputMode = try popup("Recording output size", in: controller.root)
        outputMode.selectItem(withTitle: "Custom")
        _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
        let outputWidth = try field("Recording output width", in: controller.root)
        let outputHeight = try field("Recording output height", in: controller.root)
        outputWidth.stringValue = "122"; outputHeight.stringValue = "78"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: outputWidth))
        overlay.nudge(.east, deltaX: 5, deltaY: 0)
        XCTAssertEqual(outputWidth.stringValue, "122")
        XCTAssertEqual(outputHeight.stringValue, "78",
                       "graphical crop preserves independent Custom output values")

        adjust = try button("Done cropping", in: controller.root)
        adjust.performClick(nil)
        XCTAssertTrue(overlay.isHidden)
        XCTAssertTrue(image.image === acceptedImage,
                      "Done restores the exact accepted display object without publishing")
        XCTAssertEqual(worker.requests.count, 0)

        try button("Adjust crop", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.sourceCalls, 1, "same-item accepted-position source frame is cached")
    }

    func testGraphicalCropPendingInputLiveEditFailureSuccessAndMotionRestore() throws {
        _ = NSApplication.shared
        let initialCrop = NativeRecordingCropRect(x: 40, y: 20, width: 160, height: 90)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            position: 400, crop: initialCrop))
        worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 400,
            image: try solidImage(width: 320, height: 180, red: 180, green: 70, blue: 25)))
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let width = try field("Recording crop width", in: controller.root)
        let adjust = try button("Adjust crop", in: controller.root)
        width.stringValue = "-"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: width))
        XCTAssertFalse(adjust.isEnabled)
        adjust.performClick(nil)
        XCTAssertEqual(worker.sourceCalls, 0)
        XCTAssertEqual(width.stringValue, "-", "graphical input cannot discard partial text")
        width.stringValue = "160"; _ = width.sendAction(width.action, to: width.target)

        let play = try button("Play", in: controller.root)
        let image = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        play.performClick(nil)
        worker.sendPlaybackFrame(RecordingPlaybackImage(positionMilliseconds: 733,
            image: try solidImage(red: 10, green: 200, blue: 30)))
        let motionImage = image.image
        play.performClick(nil); worker.completePlayback(.success(.cancelled))
        adjust.performClick(nil)
        XCTAssertTrue(try field("Recording playhead time", in: controller.root).stringValue
            .hasPrefix("0:00.400 / "),
            "crop mode labels the accepted source time, not the paused motion time")
        XCTAssertEqual(try playhead(in: controller.root).doubleValue, 733,
                       "crop mode does not change the transient playback resume position")
        try button("Done cropping", in: controller.root).performClick(nil)
        XCTAssertTrue(image.image === motionImage,
                      "Done restores the exact previously presented motion frame")

        adjust.performClick(nil)
        let overlay = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingCropOverlay }.first)
        let lock = try checkbox("Lock recording crop aspect ratio", in: controller.root)
        lock.state = .off; _ = lock.sendAction(lock.action, to: lock.target)
        overlay.nudge(.east, deltaX: 20, deltaY: 0)
        let sourceImage = image.image
        worker.requestResult = .failure(AppBridgeError.backend("crop preview unavailable"))
        controller.applyPendingEdits()
        XCTAssertFalse(overlay.isHidden)
        XCTAssertTrue(image.image === sourceImage,
                      "failed Apply preserves the full-source display and pending crop")
        XCTAssertEqual(width.stringValue, "180")

        worker.requestResult = .success(try presentation(position: 400, revision: 1,
            crop: NativeRecordingCropRect(x: 40, y: 20, width: 180, height: 90)))
        controller.applyPendingEdits()
        XCTAssertFalse(overlay.isHidden, "a live crop edit keeps Adjust crop open")
        XCTAssertTrue(image.image === sourceImage, "the source frame stays while adjusting")
        XCTAssertEqual(width.stringValue, "180")
        try button("Done cropping", in: controller.root).performClick(nil)
        XCTAssertTrue(overlay.isHidden)
        XCTAssertFalse(image.image === sourceImage, "Done shows the newly accepted preview")
        XCTAssertFalse(image.image === motionImage)
    }

    func testGraphicalCropLoadCancelErrorRetryAndSeekInvalidation() throws {
        _ = NSApplication.shared
        let crop = NativeRecordingCropRect(x: 20, y: 10, width: 200, height: 120)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            position: 400, crop: crop))
        worker.deferSource = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let preview = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        let acceptedImage = preview.image
        let acceptedWidth = try field("Recording crop width", in: controller.root).stringValue
        try button("Adjust crop", in: controller.root).performClick(nil)
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        XCTAssertFalse(controller.prepareForTermination())
        let cancel = try button("Cancel source preview", in: controller.root)
        cancel.performClick(nil)
        XCTAssertTrue(try XCTUnwrap(worker.observedSourceCancel).isCancelled)
        worker.completeSource(.success(RecordingSourceImage(positionMilliseconds: 400,
            image: try solidImage(width: 320, height: 180, red: 220, green: 30, blue: 20))))
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("cancelled") })
        XCTAssertTrue(try button("Adjust crop", in: controller.root).isEnabled)
        XCTAssertTrue(preview.image === acceptedImage,
                      "a late success after cancellation cannot replace the accepted image")
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue,
                       acceptedWidth)
        XCTAssertTrue(descendants(in: controller.root)
            .compactMap { $0 as? RecordingCropOverlay }.first?.isHidden == true)

        try button("Adjust crop", in: controller.root).performClick(nil)
        worker.completeSource(.failure(AppBridgeError.backend("decoder unavailable")))
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("decoder unavailable") })
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)

        try button("Adjust crop", in: controller.root).performClick(nil)
        worker.completeSource(.success(RecordingSourceImage(positionMilliseconds: 400,
            image: try solidImage(width: 320, height: 180, red: 40, green: 80, blue: 160))))
        worker.requestResult = .success(try presentation(position: 400, revision: 1, crop: crop))
        let samePosition = try playhead(in: controller.root)
        samePosition.scrub(to: 400)
        XCTAssertEqual(worker.requests.count, 1, "same-position seek still finishes the source-crop view")
        XCTAssertTrue(descendants(in: controller.root)
            .compactMap { $0 as? RecordingCropOverlay }.first?.isHidden == true)
        XCTAssertEqual(worker.sourceCalls, 3)

        let seek = try playhead(in: controller.root)
        worker.requestResult = .success(try presentation(position: 913, revision: 2, crop: crop))
        seek.scrub(to: 913)
        worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 913,
            image: try solidImage(width: 320, height: 180, red: 70, green: 120, blue: 30)))
        worker.deferSource = false
        try button("Adjust crop", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.sourceCalls, 4,
                       "accepted seek position changes invalidate the full-source cache")

        try button("Done cropping", in: controller.root).performClick(nil)
        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(try button("Adjust crop", in: controller.root).title, "Adjust crop")
        worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 400,
            image: try solidImage(width: 320, height: 180, red: 120, green: 30, blue: 80)))
        try button("Adjust crop", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.sourceCalls, 5, "a new History item cannot reuse the prior source cache")
    }

    func testGraphicalCropWindowDispatchHitsEveryHandleAtSupportedSizes() throws {
        _ = NSApplication.shared
        let crop = NativeRecordingCropRect(x: 0, y: 0, width: 320, height: 180)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 400,
                                                                              crop: crop))
        worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 400,
            image: try solidImage(width: 320, height: 180, red: 80, green: 100, blue: 150)))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        try button("Adjust crop", in: controller.root).performClick(nil)
        let overlay = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingCropOverlay }.first)
        let handles = descendants(in: overlay).compactMap { $0 as? RecordingCropHandle }
        XCTAssertEqual(handles.count, 8)

        for size in [NSSize(width: 960, height: 760), NSSize(width: 760, height: 540)] {
            controller.window.setContentSize(size)
            for handle in handles {
                XCTAssertTrue(try windowHit(handle, in: controller) === handle,
                              "root dispatch reaches \(handle.kind) at \(size.width)px")
            }
        }
        let widthField = try field("Recording crop width", in: controller.root)
        widthField.selectText(nil)
        let editor = try XCTUnwrap(controller.window.fieldEditor(false, for: widthField)
            as? NSTextView)
        editor.insertText("300", replacementRange: NSRange(
            location: 0, length: editor.string.utf16.count))
        XCTAssertTrue(overlay.interceptsPendingInput)
        let pendingPoint = NSPoint(x: overlay.displayedCropRect.midX,
                                   y: overlay.displayedCropRect.midY)
        try dispatchCropOverlayMouse(.leftMouseDown, at: pendingPoint, to: overlay,
                                     in: controller)
        try dispatchCropOverlayMouse(.leftMouseDragged, at: pendingPoint, to: overlay,
                                     in: controller, deltaX: 12, deltaY: 6)
        try dispatchCropOverlayMouse(.leftMouseUp, at: pendingPoint, to: overlay,
                                     in: controller, deltaX: 12, deltaY: 6)
        XCTAssertEqual(widthField.stringValue, "300")
        XCTAssertEqual(try field("Recording crop X", in: controller.root).stringValue, "0",
                       "the first overlay click commits text without beginning a drag")
        XCTAssertTrue(overlay.editingEnabled)
        let movePoint = NSPoint(x: overlay.displayedCropRect.midX,
                                y: overlay.displayedCropRect.midY)
        try dispatchCropOverlayMouse(.leftMouseDown, at: movePoint, to: overlay, in: controller)
        try dispatchCropOverlayMouse(.leftMouseDragged, at: movePoint, to: overlay,
                                     in: controller, deltaX: 6, deltaY: 4)
        try dispatchCropOverlayMouse(.leftMouseUp, at: movePoint, to: overlay,
                                     in: controller, deltaX: 6, deltaY: 4)
        let movedX = try XCTUnwrap(UInt32(try field("Recording crop X",
                                                   in: controller.root).stringValue))
        XCTAssertNotEqual(movedX, 0,
                          "the next overlay gesture moves the committed crop")
        XCTAssertTrue(controller.window.firstResponder === overlay)
        try dispatchCropKey(124, to: overlay, in: controller)
        XCTAssertEqual(try XCTUnwrap(UInt32(try field("Recording crop X",
                                                     in: controller.root).stringValue)), movedX + 1)
        try dispatchCropKey(123, to: overlay, in: controller, modifiers: [.shift])
        let clampedX = UInt32(max(0, Int(movedX) - 9))
        XCTAssertEqual(try XCTUnwrap(UInt32(try field("Recording crop X",
                                                     in: controller.root).stringValue)),
                       clampedX,
                       "focused interior movement clamps a ten-pixel Shift nudge")
        try dispatchCropKey(124, to: overlay, in: controller, modifiers: [.shift])
        XCTAssertEqual(try XCTUnwrap(UInt32(try field("Recording crop X",
                                                     in: controller.root).stringValue)), clampedX + 10,
                       "the opposite in-bounds Shift nudge moves ten source pixels")

        let southEast = try XCTUnwrap(handles.first { $0.kind == .southEast })
        let before = try field("Recording crop width", in: controller.root).stringValue
        try dispatchCropMouse(.leftMouseDown, to: southEast, in: controller)
        try dispatchCropMouse(.leftMouseDragged, to: southEast, in: controller,
                              deltaX: -12, deltaY: -6)
        try dispatchCropMouse(.leftMouseUp, to: southEast, in: controller,
                              deltaX: -12, deltaY: -6)
        XCTAssertNotEqual(try field("Recording crop width", in: controller.root).stringValue, before)
        XCTAssertTrue(worker.requests.isEmpty, "crop pointer dispatch only stages numeric geometry")
        let releasedWidth = try field("Recording crop width", in: controller.root).stringValue
        try dispatchCropMouse(.leftMouseDragged, to: southEast, in: controller,
                              deltaX: -40, deltaY: -20)
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue,
                       releasedWidth, "pointer release ends the crop gesture")

        // The locked southeast resize above leaves the crop against the source's top edge.
        // Move it down before expanding the east edge so the coupled height has room to grow.
        XCTAssertTrue(controller.window.makeFirstResponder(overlay))
        try dispatchCropKey(125, to: overlay, in: controller, modifiers: [.shift])
        let east = try XCTUnwrap(handles.first { $0.kind == .east })
        XCTAssertTrue(controller.window.makeFirstResponder(east))
        let keyboardWidth = try XCTUnwrap(UInt32(try field("Recording crop width",
                                                          in: controller.root).stringValue))
        try dispatchCropKey(124, to: east, in: controller)
        XCTAssertEqual(try XCTUnwrap(UInt32(try field("Recording crop width",
                                                     in: controller.root).stringValue)),
                       keyboardWidth + 1)
        try dispatchCropKey(124, to: east, in: controller, modifiers: [.shift])
        XCTAssertEqual(try XCTUnwrap(UInt32(try field("Recording crop width",
                                                     in: controller.root).stringValue)),
                       keyboardWidth + 11,
                       "focused handles use one source pixel, or ten with Shift")

        let staged = try field("Recording crop width", in: controller.root).stringValue
        overlay.beginDrag(.east, at: NSPoint(x: overlay.displayedCropRect.maxX,
                                             y: overlay.displayedCropRect.midY))
        controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification,
                                                   object: controller.window))
        overlay.continueDrag(at: NSPoint(x: overlay.displayedCropRect.maxX + 30,
                                         y: overlay.displayedCropRect.midY))
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue, staged,
                       "focus loss ends the gesture while retaining its last staged value")
        overlay.beginDrag(.east, at: NSPoint(x: overlay.displayedCropRect.maxX,
                                             y: overlay.displayedCropRect.midY))
        try dispatchCropKey(53, to: east, in: controller)
        overlay.continueDrag(at: NSPoint(x: overlay.displayedCropRect.maxX + 30,
                                         y: overlay.displayedCropRect.midY))
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue, staged,
                       "Escape ends the gesture without rolling back the staged value")
        overlay.beginDrag(.east, at: NSPoint(x: overlay.displayedCropRect.maxX,
                                             y: overlay.displayedCropRect.midY))
        controller.window.setContentSize(NSSize(width: 960, height: 760))
        overlay.continueDrag(at: NSPoint(x: overlay.displayedCropRect.maxX + 30,
                                         y: overlay.displayedCropRect.midY))
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue, staged,
                       "layout changes end the gesture while retaining staged geometry")
    }

    func testCropAccessibilityReportsReachableSourceEdgesAndStagesThroughEditorControls() throws {
        _ = NSApplication.shared
        let initial = NativeRecordingCropRect(x: 40, y: 20, width: 160, height: 80)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 400, crop: initial))
        worker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 400,
            image: try solidImage(width: 320, height: 180, red: 18, green: 90, blue: 170)))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        try button("Adjust crop", in: controller.root).performClick(nil)
        let overlay = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingCropOverlay }.first)
        let handles = descendants(in: overlay).compactMap { $0 as? RecordingCropHandle }
        let east = try XCTUnwrap(handles.first { $0.kind == .east })
        let lock = try checkbox("Lock recording crop aspect ratio", in: controller.root)
        let ranges: [(NativeRecordingCropDragHandle, Double, Double, Double, Double)] = [
            (.northWest, 40, 0, 198, 198), (.northEast, 200, 42, 240, 320),
            (.southEast, 200, 42, 320, 320), (.southWest, 40, 0, 198, 198),
            (.north, 20, 0, 98, 98), (.east, 200, 42, 280, 320),
            (.south, 100, 22, 140, 180), (.west, 40, 0, 198, 198),
        ]
        for unlocked in [false, true] {
            lock.state = unlocked ? .off : .on
            _ = lock.sendAction(lock.action, to: lock.target)
            for (kind, value, minimum, lockedMaximum, freeMaximum) in ranges {
                let handle = try XCTUnwrap(handles.first { $0.kind == kind })
                XCTAssertEqual(handle.accessibilityRole(), .slider)
                XCTAssertEqual((handle.accessibilityValue() as? NSNumber)?.doubleValue, value)
                XCTAssertEqual((handle.accessibilityMinValue() as? NSNumber)?.doubleValue, minimum)
                XCTAssertEqual((handle.accessibilityMaxValue() as? NSNumber)?.doubleValue,
                               unlocked ? freeMaximum : lockedMaximum)
                XCTAssertTrue(handle.accessibilityValueDescription()?.contains(
                    "source pixels; X 40, Y 20, width 160, height 80") == true)
            }
        }
        let south = try XCTUnwrap(handles.first { $0.kind == .south })
        XCTAssertTrue(south.accessibilityPerformIncrement())
        XCTAssertEqual(try field("Recording crop height", in: controller.root).stringValue, "81")
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue, "160")
        XCTAssertTrue(south.accessibilityPerformDecrement())
        lock.state = .on; _ = lock.sendAction(lock.action, to: lock.target)
        let northEast = try XCTUnwrap(handles.first { $0.kind == .northEast })
        XCTAssertTrue(northEast.accessibilityPerformIncrement())
        XCTAssertEqual(try field("Recording crop Y", in: controller.root).stringValue, "19")
        XCTAssertEqual(try field("Recording crop height", in: controller.root).stringValue, "81")
        XCTAssertTrue(northEast.accessibilityPerformDecrement())
        XCTAssertFalse(controller.dirty)
        let decoded = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSImageView }
            .first { $0.accessibilityLabel() == "Decoded recording frame" })
        let sourceImage = decoded.image
        XCTAssertTrue(east.accessibilityPerformIncrement())
        XCTAssertTrue(controller.window.makeFirstResponder(east))
        try dispatchCropKey(124, to: east, in: controller)
        XCTAssertTrue(east.accessibilityPerformDecrement())
        XCTAssertEqual(try field("Recording crop width", in: controller.root).stringValue, "161")
        XCTAssertEqual(try field("Recording crop height", in: controller.root).stringValue, "81")
        XCTAssertEqual(try field("Recording crop Y", in: controller.root).stringValue, "21")
        XCTAssertEqual((east.accessibilityValue() as? NSNumber)?.intValue, 201)
        XCTAssertTrue(controller.dirty)
        XCTAssertTrue(decoded.image === sourceImage)
        XCTAssertTrue(worker.requests.isEmpty, "assistive edits stage, rather than publish, the crop")

        let width = try field("Recording crop width", in: controller.root)
        width.selectText(nil)
        let editor = try XCTUnwrap(controller.window.fieldEditor(false, for: width) as? NSTextView)
        editor.insertText("170", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        XCTAssertTrue(overlay.interceptsPendingInput)
        XCTAssertFalse(east.accessibilityPerformIncrement(), "pending text must not nudge stale geometry")
        XCTAssertEqual(editor.string, "170")
        controller.window.makeFirstResponder(nil)
        _ = width.sendAction(width.action, to: width.target)

        // A locked edge centered near the source's top is limited by height,
        // not by the remaining horizontal source extent.
        lock.state = .off; _ = lock.sendAction(lock.action, to: lock.target)
        for (label, value) in [("Recording crop Y", "0"), ("Recording crop width", "240"),
                               ("Recording crop height", "120")] {
            let input = try field(label, in: controller.root)
            input.stringValue = value; _ = input.sendAction(input.action, to: input.target)
        }
        lock.state = .on; _ = lock.sendAction(lock.action, to: lock.target)
        XCTAssertEqual((east.accessibilityMaxValue() as? NSNumber)?.intValue, 280)
        XCTAssertFalse(east.accessibilityPerformIncrement())
        XCTAssertTrue(east.accessibilityPerformDecrement())
        XCTAssertEqual(width.stringValue, "239")
        XCTAssertEqual(try field("Recording crop height", in: controller.root).stringValue, "120")
        for origin in [NSPoint(x: -2_000, y: 0), NSPoint(x: 2_000, y: 0),
                       NSPoint(x: 0, y: -2_000), NSPoint(x: 0, y: 2_000)] {
            overlay.presentedImageRect = NSRect(origin: origin,
                                               size: NSSize(width: 320, height: 180))
            XCTAssertFalse(east.accessibilityPerformDecrement(), "clipped handles cannot act")
            XCTAssertEqual(width.stringValue, "239", "clipping must retain the staged crop")
        }
        overlay.presentedImageRect = nil
        worker.deferRequest = true
        controller.applyPendingEdits()
        let edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        let sentCrop = try XCTUnwrap(edit["crop"] as? [String: Any])
        XCTAssertEqual((sentCrop["width"] as? NSNumber)?.intValue, 239)
        pump(until: { !width.isEnabled }) // A decode greys controls only past its grace.
        XCTAssertFalse(east.accessibilityPerformDecrement(), "pending decode controls cannot act")
        XCTAssertEqual(width.stringValue, "239")
        worker.completeRequest(.failure(AppBridgeError.backend("injected crop apply failure")))
        XCTAssertTrue(controller.dirty)
        XCTAssertEqual(width.stringValue, "239", "failed preview retains assistive corrections")
        XCTAssertTrue(decoded.image === sourceImage)
        try button("Done cropping", in: controller.root).performClick(nil)
        XCTAssertFalse(east.accessibilityPerformDecrement(), "retained hidden handles cannot act")
        XCTAssertTrue(controller.dirty, "Done keeps staged edits unsaved")
    }

    func testTimelineBridgeThresholdWildSampleRecoveryAndFractionalTime() throws {
        XCTAssertEqual(try XCTUnwrap(NativeRecordingTimeline.ratio(milliseconds: 4_375,
            durationMilliseconds: 8_750)), 0.5, accuracy: 0.000_001)
        XCTAssertEqual(try XCTUnwrap(NativeRecordingTimeline.time(atX: 500, trackLeft: 0,
            trackWidth: 1_000, durationMilliseconds: 8_750)), 4_375, accuracy: 0.000_001)
        XCTAssertNil(NativeRecordingTimeline.ratio(milliseconds: .nan,
                                                    durationMilliseconds: 8_750))

        var drag = try XCTUnwrap(NativeRecordingTimelineDrag.begin(edge: .start,
            pointerX: 228.571_428_571_428_58, startMilliseconds: 2_000,
            endMilliseconds: 6_750, durationMilliseconds: 8_750))
        XCTAssertEqual(try XCTUnwrap(drag.update(pointerX: 231.570_428_571_428_58,
            trackLeft: 0, trackWidth: 1_000)), 2_000, accuracy: 0.000_001,
            "movement below the shared 3-point threshold does not stage")
        XCTAssertEqual(try XCTUnwrap(drag.update(pointerX: 9_000, trackLeft: 0,
            trackWidth: 1_000)), 2_000, accuracy: 0.000_001,
            "a wild sample is ignored without losing recoverability")
        XCTAssertEqual(try XCTUnwrap(drag.update(pointerX: 278.571_428_571_428_56,
            trackLeft: 0, trackWidth: 1_000)), 2_437.5, accuracy: 0.000_001)
    }

    func testTimelineDragPreviewsBeforeReleaseAndRetainsFractionalTime() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingTrimTimeline }.first)
        let start = try field("Trim start milliseconds", in: controller.root)
        let trackLeft: CGFloat = 10
        let trackWidth = timeline.bounds.width - 20

        XCTAssertTrue(timeline.beginDrag(edge: .start, at: trackLeft))
        timeline.continueDrag(at: trackLeft + 2.999)
        XCTAssertEqual(start.stringValue, "0")
        timeline.continueDrag(at: trackLeft + trackWidth * 0.125)
        XCTAssertEqual(start.stringValue, "250", "fractional shared time rounds only when staged")
        XCTAssertEqual(worker.requests.count, 2, "press and thresholded movement preview their edge")
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "update_preview_at")
        XCTAssertEqual(worker.requests.last?["position_ms"] as? UInt64, 250)
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
        XCTAssertFalse(controller.canEstimate, "background work waits for the held gesture")
        XCTAssertTrue(try button("Save new copy", in: controller.root).isEnabled)
        timeline.endDrag()
        XCTAssertTrue(controller.canEstimate)
        timeline.continueDrag(at: trackLeft + trackWidth * 0.25)
        XCTAssertEqual(start.stringValue, "250", "lost capture retains the staged value and ends the gesture")

        controller.applyPendingEdits()
        XCTAssertEqual(worker.requests.count, 2, "accepted trim is not applied a second time on release")
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
    }

    func testHeldTrimDefersEstimateAndComparisonUntilRelease() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(exportQuality: "tiny"))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
        XCTAssertTrue(timeline.beginDrag(edge: .start, at: 10))
        XCTAssertFalse(controller.canEstimate)
        XCTAssertFalse(controller.comparisonApplies)
        RunLoop.current.run(until: Date().addingTimeInterval(0.8))
        XCTAssertTrue(timeline.trimming && timeline.editingEnabled,
            "settled trim must survive the estimate/comparison debounce")
        XCTAssertEqual(worker.requests.count, 1)
        timeline.continueDrag(at: 10 + (timeline.bounds.width - 20) * 0.25)
        XCTAssertEqual(worker.requests.count, 2)
        timeline.endDrag()
        XCTAssertTrue(controller.canEstimate)
        XCTAssertTrue(controller.comparisonApplies)
    }

    func testPlayingTrimCoalescesThroughTeardownAndResumesWithFocusedHandle() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 400))
        worker.deferPlayback = true; worker.deferRequest = true
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
        let handle = try XCTUnwrap(descendants(in: timeline).compactMap { $0 as? RecordingTrimHandle }
            .first { $0.edge == .start })
        let play = try button("Play", in: controller.root)
        try checkbox("Loop recording preview", in: controller.root).performClick(nil)
        play.performClick(nil)
        try dispatchMouse(.leftMouseDown, to: handle, in: controller)
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled)
        let width = timeline.bounds.width - 20
        timeline.continueDrag(at: 10 + width * 0.4)
        XCTAssertTrue(worker.requests.isEmpty, "trim waits for the old decoder to stop")
        XCTAssertTrue(timeline.trimming && timeline.editingEnabled)
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(worker.requests.map { $0["position_ms"] as? UInt64 }, [800])
        timeline.continueDrag(at: 10 + width * 0.25)
        worker.completeRequest(.success(try presentation(start: 800, position: 800, revision: 1)))
        XCTAssertEqual(worker.requests.map { $0["position_ms"] as? UInt64 }, [800, 500])
        XCTAssertEqual(worker.playbackStarts, [400], "obsolete preview cannot resume")
        XCTAssertEqual(try field("Trim start milliseconds", in: controller.root).stringValue, "500")
        XCTAssertEqual(try playhead(in: controller.root).doubleValue, 500)
        worker.completeRequest(.success(try presentation(start: 500, position: 500, revision: 2)))
        XCTAssertEqual(worker.playbackStarts, [400, 500])
        XCTAssertEqual(worker.playbackSoundSelections, [true, true])
        XCTAssertTrue(try XCTUnwrap(worker.observedPlaybackLoop).isEnabled)
        XCTAssertTrue(timeline.trimming && controller.window.firstResponder === handle,
                      "automatic resume cannot resign the held handle")
        timeline.endDrag()
        XCTAssertFalse(try XCTUnwrap(worker.observedPlaybackCancel).isCancelled)
        timeline.nudge(edge: .start, direction: 1, page: true)
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(worker.requests.last?["position_ms"] as? UInt64, 1500)
        worker.completeRequest(.success(try presentation(start: 1500, position: 1500, revision: 3)))
        XCTAssertEqual(worker.playbackStarts, [400, 500, 1500])
        XCTAssertTrue(controller.window.firstResponder === handle,
                      "keyboard nudges retain focus across resume")
        XCTAssertTrue(controller.dirty)
    }

    func testPlayingTrimEndPausesWithoutLoopAndWrapsWithLoop() throws {
        _ = NSApplication.shared
        for looping in [false, true] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(start: 250, position: 400))
            worker.deferPlayback = true; worker.deferRequest = true
            let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
            let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
            if looping { try checkbox("Loop recording preview", in: controller.root).performClick(nil) }
            try button("Play", in: controller.root).performClick(nil)
            XCTAssertTrue(timeline.beginDrag(edge: .end, at: timeline.bounds.width - 10))
            worker.completePlayback(.success(.cancelled))
            let position: UInt64 = looping ? 250 : 1999
            XCTAssertEqual(worker.requests.last?["position_ms"] as? UInt64, position)
            XCTAssertEqual(timeline.endMilliseconds, 2000)
            worker.completeRequest(.success(try presentation(start: 250, position: position, revision: 1)))
            XCTAssertEqual(worker.playbackStarts, looping ? [400, 250] : [400])
            XCTAssertTrue(timeline.trimming && timeline.editingEnabled)
            timeline.endDrag()
        }
    }

    func testPlayingTrimExplicitPauseAndFailuresRetireResumeButRetainInput() throws {
        _ = NSApplication.shared
        for stop in ["pause-pending", "pause-decoding", "focus", "close", "quit", "playback-error", "trim-error"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 400))
            worker.deferPlayback = true; worker.deferRequest = true
            var errors: [String] = []
            let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                worker: worker, reportError: { errors.append($0) }, requestTermination: {})
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
            let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
            let play = try button("Play", in: controller.root)
            play.performClick(nil)
            XCTAssertTrue(timeline.beginDrag(edge: .start, at: 10))
            timeline.continueDrag(at: 10 + (timeline.bounds.width - 20) * 0.375)
            switch stop {
            case "pause-pending":
                XCTAssertEqual(play.title, "Pause"); XCTAssertTrue(play.isEnabled)
                play.performClick(nil)
            case "focus": controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification))
            case "close": XCTAssertFalse(controller.windowShouldClose(controller.window))
            case "quit": XCTAssertFalse(controller.prepareForTermination())
            default: break
            }
            if stop == "playback-error" {
                worker.completePlayback(.failure(AppBridgeError.backend("source removed")))
                XCTAssertTrue(worker.requests.isEmpty)
            } else {
                worker.completePlayback(.success(.cancelled))
                XCTAssertEqual(worker.requests.count, 1, "staged trim survives \(stop)")
                if stop == "pause-decoding" {
                    XCTAssertEqual(play.title, "Pause"); XCTAssertTrue(play.isEnabled)
                    play.performClick(nil)
                }
                worker.completeRequest(stop == "trim-error"
                    ? .failure(AppBridgeError.backend("decode failed"))
                    : .success(try presentation(start: 750, position: 750, revision: 1)))
            }
            XCTAssertEqual(worker.playbackStarts, [400], "\(stop) cannot resume playback")
            XCTAssertEqual(try field("Trim start milliseconds", in: controller.root).stringValue, "750")
            XCTAssertTrue(controller.dirty)
            if stop.hasSuffix("error") {
                XCTAssertEqual(errors, [stop == "trim-error"
                    ? "Recording preview failed: decode failed"
                    : "Sound playback failed: source removed. The accepted preview was restored."])
                XCTAssertFalse(timeline.trimming)
                XCTAssertEqual(try playhead(in: controller.root).doubleValue, 400)
                RunLoop.current.run(until: Date().addingTimeInterval(0.5))
                XCTAssertEqual(worker.requests.count, stop == "trim-error" ? 1 : 0,
                               "failure requires fresh input, not a debounce retry")
            }
        }
    }

    func testPausedTrimPreviewCoalescesWithoutRewindingRangeOrEndingDrag() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 400))
        worker.deferRequest = true
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
        let start = try field("Trim start milliseconds", in: controller.root)
        let position = try playhead(in: controller.root)
        let width = timeline.bounds.width - 20
        let save = try button("Save new copy", in: controller.root)
        let saveLook = save.isEnabled
        XCTAssertTrue(timeline.beginDrag(edge: .start, at: 10))
        XCTAssertEqual(worker.requests.first?["position_ms"] as? UInt64, 0, "press seeks without trim mutation")
        timeline.continueDrag(at: 12.999)
        XCTAssertEqual(start.stringValue, "0")
        timeline.continueDrag(at: 10 + width * 0.25)
        timeline.continueDrag(at: 10 + width * 0.4)
        XCTAssertEqual(worker.requests.count, 1, "only one decode owns the session")
        XCTAssertEqual(start.stringValue, "800")
        XCTAssertTrue(timeline.editingEnabled && timeline.trimming)
        // A quick decode keeps the fields as they are instead of flashing the editor grey.
        XCTAssertTrue(start.isEnabled)
        pump(until: { !start.isEnabled })
        XCTAssertFalse(start.isEnabled || position.isEnabled)
        // Save keeps its look for the whole drag, but refuses until the frame lands.
        XCTAssertEqual(save.isEnabled, saveLook)
        save.performClick(nil)
        XCTAssertTrue(worker.saves.isEmpty)
        worker.completeRequest(.success(try presentation(position: 0, revision: 1)))
        XCTAssertEqual(worker.requests.count, 2)
        XCTAssertEqual(worker.requests.last?["position_ms"] as? UInt64, 800)
        XCTAssertEqual(start.stringValue, "800", "older reply cannot overwrite newer intent")
        XCTAssertEqual(position.doubleValue, 800)
        XCTAssertTrue(timeline.trimming)
        worker.completeRequest(.success(try presentation(start: 800, position: 800, revision: 2)))
        let preview = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSImageView }.first)
        let accepted = preview.image
        timeline.continueDrag(at: 10 + width * 0.3)
        timeline.continueDrag(at: 10 + width * 0.2)
        XCTAssertEqual(worker.requests.count, 3, "the same held gesture continues after publication")
        worker.completeRequest(.failure(AppBridgeError.backend("injected trim failure")))
        XCTAssertEqual(start.stringValue, "400", "failed and queued staged input is retained")
        XCTAssertEqual(position.doubleValue, 800, "failure restores the accepted playhead")
        XCTAssertTrue(preview.image === accepted)
        XCTAssertFalse(timeline.trimming)
        RunLoop.current.run(until: Date().addingTimeInterval(0.5))
        XCTAssertEqual(worker.requests.count, 3, "failure drops queued work and suppresses automatic retry")
        XCTAssertTrue(timeline.beginDrag(edge: .start, at: 10 + width * 0.2))
        XCTAssertEqual(worker.requests.count, 4, "fresh handle press retries the retained input")
        worker.completeRequest(.success(try presentation(start: 400, position: 400, revision: 3)))
        timeline.endDrag()
        XCTAssertTrue(controller.dirty)
    }

    func testTrimEndPreviewIsTrimBoundedAndLatestIntentSurvivesEstimateAndQuitVeto() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(end: 1_400))
        worker.deferRequest = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
        XCTAssertTrue(timeline.beginDrag(edge: .end, at: 10 + (timeline.bounds.width - 20) * 0.7))
        XCTAssertEqual(worker.requests.first?["position_ms"] as? UInt64, 1399)
        XCTAssertEqual(timeline.endMilliseconds, 1400, "preview does not shorten the selected trim")
        let edit = try XCTUnwrap(worker.requests.first?["edit"] as? [String: Any])
        XCTAssertEqual((edit["trim_end_ms"] as? NSNumber)?.uint64Value, 1400)
        timeline.nudge(edge: .end, direction: -1, page: true)
        timeline.nudge(edge: .end, direction: 1, page: true)
        worker.completeRequest(.success(try presentation(end: 1400, position: 1399, revision: 1)))
        XCTAssertEqual(worker.requests.count, 1, "returning to active identity drops an older queued trim")
        XCTAssertFalse(controller.dirty, "edge press/return alone does not dirty the editor")
        timeline.endDrag()
        worker.deferEstimate = true
        controller.estimateSizeNow()
        XCTAssertTrue(timeline.beginDrag(edge: .start, at: 10))
        timeline.continueDrag(at: 10 + (timeline.bounds.width - 20) * 0.2)
        timeline.continueDrag(at: 10 + (timeline.bounds.width - 20) * 0.45)
        XCTAssertEqual(worker.requests.count, 1, "trim waits for cancelled estimate ownership")
        XCTAssertFalse(controller.prepareForTermination(), "pending trim still vetoes normal Quit")
        XCTAssertFalse(timeline.trimming)
        worker.completeEstimate(.failure(AppBridgeError.backend("operation cancelled")))
        XCTAssertEqual(worker.requests.count, 2)
        XCTAssertEqual(worker.requests.last?["position_ms"] as? UInt64, 900)
        worker.completeRequest(.success(try presentation(start: 900, end: 1400, position: 900, revision: 2)))
        XCTAssertEqual(timeline.startMilliseconds, 900)
        XCTAssertFalse(timeline.trimming, "completion never resurrects a gesture ended by Quit")
    }

    func testHeldTrackScrubDecodesAndCoalescesLatestThenPreservesFrameOnFailure() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(exportQuality: "standard"))
        worker.deferRequest = true
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History", outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? RecordingTrimTimeline }.first)
        func pointer(_ type: NSEvent.EventType, _ fraction: CGFloat) throws -> NSEvent {
            let point = timeline.convert(NSPoint(x: 10 + (timeline.bounds.width - 20) * fraction,
                y: timeline.bounds.midY), to: nil)
            return try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point, modifierFlags: [],
                timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: controller.window.windowNumber,
                context: nil, eventNumber: 1, clickCount: 1, pressure: 1))
        }
        let save = try button("Save new copy", in: controller.root)
        let saveLook = save.isEnabled
        timeline.mouseDown(with: try pointer(.leftMouseDown, 0.2))
        XCTAssertEqual(worker.requests.map { $0["position_ms"] as? UInt64 }, [400])
        XCTAssertTrue(timeline.seekEnabled, "track stays live while decoding")
        pump(until: { !timeline.editingEnabled }) // A decode greys controls only past its grace.
        XCTAssertTrue(timeline.seekEnabled)
        XCTAssertFalse(timeline.editingEnabled, "trim edits wait for decoding")
        // Save keeps its look for the whole scrub, but refuses until the frame lands.
        XCTAssertEqual(save.isEnabled, saveLook)
        save.performClick(nil)
        XCTAssertTrue(worker.saves.isEmpty)
        XCTAssertFalse(controller.comparisonApplies, "a comparison cannot interrupt the held scrub")
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.75))
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.2))
        XCTAssertEqual(worker.requests.count, 1, "no decode backlog")
        worker.completeRequest(.success(try presentation(position: 400, revision: 1, exportQuality: "standard")))
        XCTAssertEqual(worker.requests.count, 1, "returning to the active target drops the older queued seek")
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.45))
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.75))
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.6))
        XCTAssertEqual(worker.requests.count, 2)
        worker.completeRequest(.success(try presentation(position: 900, revision: 2, exportQuality: "standard")))
        XCTAssertEqual(worker.requests.map { $0["position_ms"] as? UInt64 }, [400, 900, 1200])
        worker.completeRequest(.success(try presentation(position: 1200, revision: 3, exportQuality: "standard")))
        XCTAssertFalse(controller.comparisonApplies, "even a settled decode must wait for release")
        timeline.mouseUp(with: try pointer(.leftMouseUp, 0.6))
        XCTAssertEqual(worker.requests.count, 3, "release does not decode twice")
        XCTAssertTrue(controller.comparisonApplies, "release restores the accepted comparison")
        XCTAssertFalse(controller.dirty)
        let preview = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSImageView }.first)
        let acceptedFrame = preview.image
        timeline.mouseDown(with: try pointer(.leftMouseDown, 0.55))
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.85))
        worker.completeRequest(.failure(AppBridgeError.backend("injected seek failure")))
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.7))
        XCTAssertEqual(worker.requests.count, 4, "failure ends scrubbing and drops queued targets")
        XCTAssertEqual(try playhead(in: controller.root).doubleValue, 1200)
        XCTAssertTrue(preview.image === acceptedFrame)
        XCTAssertFalse(controller.dirty)
        worker.deferEstimate = true
        controller.estimateSizeNow()
        timeline.mouseDown(with: try pointer(.leftMouseDown, 0.4))
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.65))
        timeline.mouseDragged(with: try pointer(.leftMouseDragged, 0.1))
        XCTAssertEqual(worker.requests.count, 4, "seek waits for the superseded estimate")
        worker.completeEstimate(.failure(AppBridgeError.backend("operation cancelled")))
        XCTAssertEqual(worker.requests.map { $0["position_ms"] as? UInt64 }, [400, 900, 1200, 1100, 200])
        worker.completeRequest(.success(try presentation(position: 200, revision: 4, exportQuality: "standard")))
        timeline.mouseUp(with: try pointer(.leftMouseUp, 0.1))
        XCTAssertEqual(worker.requests.count, 5, "only the latest target follows the estimate")
    }

    func testTimelineWindowHitTestingPointerDispatchAndResignKey() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(start: 200, end: 1_800))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingTrimTimeline }.first)
        let startHandle = try XCTUnwrap(descendants(in: timeline)
            .compactMap { $0 as? RecordingTrimHandle }
            .first { $0.edge == .start })
        let endHandle = try XCTUnwrap(descendants(in: timeline)
            .compactMap { $0 as? RecordingTrimHandle }
            .first { $0.edge == .end })
        let start = try field("Trim start milliseconds", in: controller.root)
        let end = try field("Trim end milliseconds", in: controller.root)

        for size in [NSSize(width: 960, height: 760), NSSize(width: 760, height: 540)] {
            controller.window.setContentSize(size)
            XCTAssertTrue(try windowHit(startHandle, in: controller) === startHandle)
            XCTAssertTrue(try windowHit(endHandle, in: controller) === endHandle)
            // The End field holds the full 2000 ms duration after Reset trim;
            // its text area (inside the steppers) must fit it plus the cell's
            // 2 pt line-fragment padding on each side.
            for trimField in [start, end] {
                let digits = NSAttributedString(string: "2000", attributes: [.font: try XCTUnwrap(trimField.font)])
                let textArea = try XCTUnwrap(trimField.cell).drawingRect(forBounds: trimField.bounds)
                XCTAssertGreaterThanOrEqual(textArea.width, ceil(digits.size().width) + 4,
                                            "\(trimField.accessibilityLabel() ?? "") clips at \(size)")
            }
        }

        start.stringValue = "1000"; end.stringValue = "1002"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        XCTAssertTrue(try windowHit(startHandle, in: controller) === startHandle,
                      "near-overlapping grips still select start at its displayed position")
        XCTAssertTrue(try windowHit(endHandle, in: controller) === endHandle,
                      "near-overlapping grips still select end at its displayed position")

        start.stringValue = "200"; end.stringValue = "1800"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        let originalStart = start.stringValue
        try dispatchMouse(.leftMouseDown, to: startHandle, in: controller)
        try dispatchMouse(.leftMouseDragged, to: startHandle, in: controller, deltaX: 30)
        try dispatchMouse(.leftMouseUp, to: startHandle, in: controller, deltaX: 30)
        XCTAssertNotEqual(start.stringValue, originalStart)
        XCTAssertTrue(worker.requests.allSatisfy { $0["operation"] as? String == "update_preview_at" })
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["trim_start_ms"] as? UInt64,
                       UInt64(start.stringValue), "real pointer dispatch previews its staged start")

        let originalEnd = end.stringValue
        try dispatchMouse(.leftMouseDown, to: endHandle, in: controller)
        try dispatchMouse(.leftMouseDragged, to: endHandle, in: controller, deltaX: -30)
        let stagedEnd = end.stringValue
        XCTAssertNotEqual(stagedEnd, originalEnd)
        controller.windowDidResignKey(Notification(name: NSWindow.didResignKeyNotification,
                                                   object: controller.window))
        try dispatchMouse(.leftMouseDragged, to: endHandle, in: controller, deltaX: -60)
        XCTAssertEqual(end.stringValue, stagedEnd,
                       "window deactivation drops capture without reverting the last stage")
        try dispatchMouse(.leftMouseUp, to: endHandle, in: controller, deltaX: -60)
        XCTAssertEqual((worker.requests.last?["edit"] as? [String: Any])?["trim_end_ms"] as? UInt64,
                       UInt64(stagedEnd), "deactivation never resurrects the old drag")
    }

    func testTimelineFailureRetryDoesNotCoverRealHandleDispatchAtEitherSize() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(start: 200, end: 1_800))
        worker.thumbnailResult = .failure(AppBridgeError.backend("sprite unavailable"))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingTrimTimeline }.first)
        let startHandle = try XCTUnwrap(descendants(in: timeline)
            .compactMap { $0 as? RecordingTrimHandle }.first { $0.edge == .start })
        let endHandle = try XCTUnwrap(descendants(in: timeline)
            .compactMap { $0 as? RecordingTrimHandle }.first { $0.edge == .end })
        let start = try field("Trim start milliseconds", in: controller.root)
        let end = try field("Trim end milliseconds", in: controller.root)
        let retry = try button("Retry", in: controller.root)
        let failure = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSTextField }
            .first { $0.stringValue == "Timeline unavailable." })

        for size in [NSSize(width: 960, height: 600), NSSize(width: 760, height: 540)] {
            controller.window.setContentSize(size)
            XCTAssertFalse(retry.isHiddenOrHasHiddenAncestor)
            XCTAssertFalse(failure.isHiddenOrHasHiddenAncestor)
            XCTAssertLessThanOrEqual(failure.frame.maxX, retry.frame.minX,
                                     "the thumbnail failure note stays before Retry")
            XCTAssertLessThanOrEqual(retry.frame.maxX, timeline.frame.maxX,
                                     "Retry stays inside the summary row")
            XCTAssertLessThanOrEqual(retry.frame.maxY, timeline.frame.minY,
                                     "Retry sits in the summary row, above the track")
            start.stringValue = "200"; end.stringValue = "1800"
            controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                         object: start))
            XCTAssertTrue(try windowHit(startHandle, in: controller) === startHandle)
            XCTAssertTrue(try windowHit(endHandle, in: controller) === endHandle,
                          "Retry stays outside the end-handle hit region")
            try dispatchMouse(.leftMouseDown, to: startHandle, in: controller)
            try dispatchMouse(.leftMouseDragged, to: startHandle, in: controller, deltaX: 8)
            try dispatchMouse(.leftMouseUp, to: startHandle, in: controller, deltaX: 8)
            XCTAssertNotEqual(start.stringValue, "200")

            start.stringValue = "200"; end.stringValue = "1800"
            controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                         object: start))
            try dispatchMouse(.leftMouseDown, to: endHandle, in: controller)
            try dispatchMouse(.leftMouseDragged, to: endHandle, in: controller, deltaX: -8)
            try dispatchMouse(.leftMouseUp, to: endHandle, in: controller, deltaX: -8)
            XCTAssertNotEqual(end.stringValue, "1800")
        }
        XCTAssertFalse(worker.requests.isEmpty, "thumbnail failure does not block trim preview")
        XCTAssertTrue(worker.requests.allSatisfy { $0["operation"] as? String == "update_preview_at" })
    }

    func testTimelineKeyboardStepsBoundsAndNumericSynchronization() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let timeline = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? RecordingTrimTimeline }.first)
        let start = try field("Trim start milliseconds", in: controller.root)
        let end = try field("Trim end milliseconds", in: controller.root)
        timeline.nudge(edge: .start, direction: 1, page: false)
        XCTAssertEqual(start.stringValue, "1", "short recordings use one-millisecond arrows")
        timeline.nudge(edge: .start, direction: 1, page: true)
        XCTAssertEqual(start.stringValue, "1001", "Page Up stages one second")
        timeline.nudge(edge: .end, direction: -1, page: true)
        XCTAssertEqual(end.stringValue, "1002", "handles retain the shared one-millisecond span")

        start.stringValue = "200"; end.stringValue = "1500"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        XCTAssertEqual(timeline.startMilliseconds, 200)
        XCTAssertEqual(timeline.endMilliseconds, 1500)
        start.stringValue = "invalid"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        XCTAssertFalse(timeline.editingEnabled)
        XCTAssertEqual(timeline.startMilliseconds, 200,
                       "partial numeric input does not corrupt the last drawable range")

        let longTimeline = RecordingTrimTimeline(tokens: Tokens.variants["light-mustard"]!)
        longTimeline.frame = NSRect(x: 0, y: 0, width: 500, height: 28)
        longTimeline.setValues(start: 20, end: 70_000, duration: 70_000)
        longTimeline.setEditingEnabled(true)
        var staged: UInt64?
        longTimeline.onStage = { _, value in staged = value }
        longTimeline.nudge(edge: .start, direction: 1, page: false)
        XCTAssertEqual(staged, 30, "recordings at or above 60 seconds use ten-millisecond arrows")
    }

    func testStagedTrimFormatFailureRetainsAcceptedFrameAndValues() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let start = try field("Trim start milliseconds", in: controller.root)
        let end = try field("Trim end milliseconds", in: controller.root)
        start.stringValue = "250"; end.stringValue = "1250"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        let format = try popup("Recording export format", in: controller.root)
        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertFalse(try playhead(in: controller.root).isEnabled)
        XCTAssertFalse(try button("Save new copy", in: controller.root).isEnabled)
        worker.requestResult = .failure(AppBridgeError.backend("preview unavailable"))
        controller.applyPendingEdits()
        let request = try XCTUnwrap(worker.requests.last)
        XCTAssertEqual(request["operation"] as? String, "update_preview")
        let edit = try XCTUnwrap(request["edit"] as? [String: Any])
        XCTAssertEqual((edit["trim_start_ms"] as? NSNumber)?.uint64Value, 250)
        XCTAssertEqual((edit["trim_end_ms"] as? NSNumber)?.uint64Value, 1250)
        XCTAssertNotNil(edit["audio"], "the host preserves shared edit fields it does not own")
        let export = try XCTUnwrap(request["export"] as? [String: Any])
        XCTAssertEqual(export["format"] as? String, "gif")
        XCTAssertTrue(export["max_size_bytes"] is NSNull,
                      "the host preserves the accepted uncapped Save export")
        XCTAssertEqual(start.stringValue, "250"); XCTAssertEqual(end.stringValue, "1250")
        XCTAssertEqual(format.titleOfSelectedItem, ".gif")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("preview unavailable") })
        XCTAssertFalse(controller.prepareForTermination(), "staged recording edits have no draft")
    }

    func testCropTypedCommitLockAndRelockUseCurrentRatioWithoutEarlyStaging() throws {
        _ = NSApplication.shared
        let initialCrop = NativeRecordingCropRect(x: 10, y: 60, width: 160, height: 90)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(crop: initialCrop))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let width = try field("Recording crop width", in: controller.root)
        let height = try field("Recording crop height", in: controller.root)
        let lock = try checkbox("Lock recording crop aspect ratio", in: controller.root)
        XCTAssertEqual(lock.state, .on)
        XCTAssertFalse(controller.dirty, "the default lock is UI-only")

        width.stringValue = "300"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: width))
        XCTAssertTrue(controller.dirty, "pending text participates in lifecycle gates")
        XCTAssertEqual(height.stringValue, "90", "typing alone does not change the coupled ratio")
        _ = width.sendAction(width.action, to: width.target)
        XCTAssertEqual(width.stringValue, "213")
        XCTAssertEqual(height.stringValue, "120",
                       "locked dimensions use the shared ratio and remaining origin bounds")
        XCTAssertTrue(controller.dirty)

        lock.state = .off; _ = lock.sendAction(lock.action, to: lock.target)
        width.stringValue = "111"; _ = width.sendAction(width.action, to: width.target)
        XCTAssertEqual(width.stringValue, "111"); XCTAssertEqual(height.stringValue, "120")
        lock.state = .on; _ = lock.sendAction(lock.action, to: lock.target)
        XCTAssertTrue(controller.dirty, "relocking does not itself publish or discard geometry")
        height.stringValue = "60"; _ = height.sendAction(height.action, to: height.target)
        XCTAssertEqual(width.stringValue, "56")
        XCTAssertEqual(height.stringValue, "60", "relock uses the adjusted 111:120 ratio")
    }

    func testPendingCropFieldEditorBuffersGateLifecycleAndApplyCommitsOnce() throws {
        _ = NSApplication.shared
        let initialCrop = NativeRecordingCropRect(x: 10, y: 60, width: 160, height: 90)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(crop: initialCrop))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let width = try field("Recording crop width", in: controller.root)
        let height = try field("Recording crop height", in: controller.root)
        let seek = try playhead(in: controller.root)
        let outputMode = try popup("Recording output size", in: controller.root)
        let save = try button("Save new copy", in: controller.root)
        let play = try button("Play", in: controller.root)

        width.selectText(nil)
        let editor = try XCTUnwrap(controller.window.fieldEditor(false, for: width) as? NSTextView)
        XCTAssertTrue(controller.window.firstResponder === editor,
                      "the real AppKit field editor, not the NSTextField, owns the pending buffer")
        editor.insertText("300", replacementRange: NSRange(location: 0, length: editor.string.utf16.count))
        XCTAssertEqual(width.stringValue, "300")
        XCTAssertEqual(height.stringValue, "90", "ratio math remains deferred until commit")
        XCTAssertTrue(controller.dirty)
        XCTAssertTrue(controller.canApplyEdits, "valid pending text can be applied")
        XCTAssertFalse(seek.isEnabled)
        XCTAssertFalse(controller.canEstimate)
        XCTAssertFalse(save.isEnabled)
        XCTAssertFalse(play.isEnabled)
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        XCTAssertFalse(controller.prepareForTermination())

        worker.requestResult = .success(try presentation(revision: 1,
            crop: NativeRecordingCropRect(x: 10, y: 60, width: 213, height: 120)))
        controller.applyPendingEdits()
        XCTAssertEqual(worker.requests.count, 1,
                       "Apply commits the active field editor and sends one atomic update")
        let edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        let crop = try XCTUnwrap(edit["crop"] as? [String: Any])
        XCTAssertEqual((crop["width"] as? NSNumber)?.uint32Value, 213)
        XCTAssertEqual((crop["height"] as? NSNumber)?.uint32Value, 120)
        XCTAssertEqual(width.stringValue, "213"); XCTAssertEqual(height.stringValue, "120")
        XCTAssertFalse(controller.canApplyEdits)
        XCTAssertTrue(play.isEnabled)

        width.selectText(nil)
        let invalidEditor = try XCTUnwrap(controller.window.fieldEditor(false, for: width)
            as? NSTextView)
        invalidEditor.insertText("-", replacementRange: NSRange(
            location: 0, length: invalidEditor.string.utf16.count))
        XCTAssertTrue(controller.dirty)
        XCTAssertFalse(controller.canApplyEdits, "partial input cannot publish stale crop geometry")
        XCTAssertFalse(seek.isEnabled); XCTAssertFalse(controller.canEstimate)
        let requestCount = worker.requests.count
        seek.scrub(to: seek.doubleValue)
        XCTAssertEqual(worker.requests.count, requestCount)
        XCTAssertEqual(width.stringValue, "-", "blocked seek cannot replace the pending buffer")
        XCTAssertFalse(controller.windowShouldClose(controller.window))
        XCTAssertFalse(controller.prepareForTermination())
        controller.window.makeFirstResponder(nil)
        XCTAssertEqual(width.stringValue, "-", "invalid end editing remains available for correction")
        XCTAssertTrue(controller.dirty)
        outputMode.selectItem(withTitle: "720p maximum")
        _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
        XCTAssertEqual(width.stringValue, "-",
                       "an unrelated output preset cannot discard ended invalid crop input")
        XCTAssertFalse(controller.canApplyEdits); XCTAssertFalse(seek.isEnabled)
        XCTAssertFalse(controller.canEstimate); XCTAssertFalse(save.isEnabled)
        XCTAssertFalse(play.isEnabled)

        width.selectText(nil)
        let validEditor = try XCTUnwrap(controller.window.fieldEditor(false, for: width)
            as? NSTextView)
        validEditor.insertText("100", replacementRange: NSRange(
            location: 0, length: validEditor.string.utf16.count))
        outputMode.selectItem(withTitle: "1080p maximum")
        _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
        XCTAssertTrue(controller.window.firstResponder === validEditor,
                      "selecting a popup item does not guarantee field-editor resignation")
        XCTAssertEqual(width.stringValue, "100",
                       "a preset change retains valid active crop text until explicit commit")
        XCTAssertTrue(controller.canApplyEdits); XCTAssertFalse(seek.isEnabled)
        XCTAssertFalse(controller.canEstimate); XCTAssertFalse(save.isEnabled)
    }

    func testCropPresetCustomOriginalAndFailureRetentionShareAtomicGates() throws {
        _ = NSApplication.shared
        let crop = NativeRecordingCropRect(x: 20, y: 30, width: 1_001, height: 1_501)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            sourceWidth: 4_001, sourceHeight: 2_003, crop: crop))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let mode = try popup("Recording output size", in: controller.root)
        let outputWidth = try field("Recording output width", in: controller.root)
        let outputHeight = try field("Recording output height", in: controller.root)
        let cropHeight = try field("Recording crop height", in: controller.root)
        let lock = try checkbox("Lock recording crop aspect ratio", in: controller.root)
        let preview = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first)
        let acceptedFrame = preview.image

        mode.selectItem(withTitle: "720p maximum")
        _ = mode.sendAction(mode.action, to: mode.target)
        XCTAssertEqual(outputWidth.stringValue, "480")
        XCTAssertEqual(outputHeight.stringValue, "720")
        XCTAssertFalse(outputWidth.isEnabled); XCTAssertFalse(outputHeight.isEnabled)
        XCTAssertFalse(try playhead(in: controller.root).isEnabled)
        XCTAssertFalse(controller.canEstimate)
        XCTAssertFalse(try button("Save new copy", in: controller.root).isEnabled)

        worker.requestResult = .failure(AppBridgeError.backend("crop preview unavailable"))
        controller.applyPendingEdits()
        let failed = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        let failedCrop = try XCTUnwrap(failed["crop"] as? [String: Any])
        XCTAssertEqual((failedCrop["x"] as? NSNumber)?.uint32Value, 20)
        XCTAssertEqual((failedCrop["y"] as? NSNumber)?.uint32Value, 30)
        XCTAssertEqual((failed["output_width"] as? NSNumber)?.uint32Value, 480)
        XCTAssertEqual((failed["output_height"] as? NSNumber)?.uint32Value, 720)
        XCTAssertTrue(preview.image === acceptedFrame)
        XCTAssertEqual(mode.titleOfSelectedItem, "720p maximum")

        worker.requestResult = .success(try presentation(revision: 1,
            sourceWidth: 4_001, sourceHeight: 2_003, crop: crop,
            output: NativeRecordingDimensions(width: 480, height: 720)))
        controller.applyPendingEdits()
        XCTAssertEqual(mode.titleOfSelectedItem, "720p maximum",
                       "acceptance retains the preset rather than inferring Custom")
        XCTAssertFalse(controller.canApplyEdits)
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
        XCTAssertTrue(controller.canEstimate)
        XCTAssertTrue(try button("Save new copy", in: controller.root).isEnabled)

        let seek = try playhead(in: controller.root)
        worker.requestResult = .success(try presentation(position: 500, revision: 2,
            sourceWidth: 4_001, sourceHeight: 2_003, crop: crop,
            output: NativeRecordingDimensions(width: 480, height: 720)))
        seek.scrub(to: 500)
        XCTAssertEqual(mode.titleOfSelectedItem, "720p maximum",
                       "source-relative seek retains the host preset")
        XCTAssertFalse(controller.canApplyEdits)

        lock.state = .off; _ = lock.sendAction(lock.action, to: lock.target)
        cropHeight.stringValue = "501"
        _ = cropHeight.sendAction(cropHeight.action, to: cropHeight.target)
        XCTAssertEqual(outputWidth.stringValue, "1000")
        XCTAssertEqual(outputHeight.stringValue, "500",
                       "the selected preset recomputes from the staged crop")

        mode.selectItem(withTitle: "Custom"); _ = mode.sendAction(mode.action, to: mode.target)
        XCTAssertTrue(outputWidth.isEnabled); XCTAssertTrue(outputHeight.isEnabled)
        XCTAssertEqual(outputWidth.stringValue, "1000"); XCTAssertEqual(outputHeight.stringValue, "500")
        outputWidth.stringValue = "81"; outputHeight.stringValue = "61"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: outputWidth))
        worker.requestResult = .success(try presentation(position: 500, revision: 3,
            sourceWidth: 4_001, sourceHeight: 2_003,
            crop: NativeRecordingCropRect(x: 20, y: 30, width: 1_001, height: 501),
            output: NativeRecordingDimensions(width: 81, height: 61)))
        controller.applyPendingEdits()
        XCTAssertEqual(mode.titleOfSelectedItem, "Custom")
        XCTAssertEqual(outputWidth.stringValue, "81"); XCTAssertEqual(outputHeight.stringValue, "61")

        XCTAssertEqual(mode.itemTitles.first, "Original — 1000 × 500",
                       "Original names the staged crop base like shipping")
        mode.selectItem(at: 0); _ = mode.sendAction(mode.action, to: mode.target)
        worker.requestResult = .success(try presentation(position: 500, revision: 4,
            sourceWidth: 4_001, sourceHeight: 2_003,
            crop: NativeRecordingCropRect(x: 20, y: 30, width: 1_001, height: 501)))
        controller.applyPendingEdits()
        let original = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertTrue(original["output_width"] is NSNull)
        XCTAssertTrue(original["output_height"] is NSNull,
                      "Original omits explicit dimensions instead of publishing helper normalization")
    }

    func testAudioStagesAsymmetricTracksAndApplyPublishesTrustedIdentity() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            hasSystemAudio: true, hasMicrophoneAudio: true,
            systemVolume: 0.8, microphoneVolume: 1.2))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let system = try field("System audio volume percent", in: controller.root)
        let microphone = try field("Microphone volume percent", in: controller.root)
        XCTAssertEqual(system.stringValue, "80%")
        XCTAssertEqual(microphone.stringValue, "120%")
        system.stringValue = "25"; microphone.stringValue = "175"
        let includeMicrophone = try checkbox("Microphone", in: controller.root)
        let monoOutput = try checkbox("Mono audio output", in: controller.root)
        XCTAssertEqual(includeMicrophone.state, .on, "checked tracks are included, like shipping")
        XCTAssertEqual(monoOutput.title, "Convert to mono")
        includeMicrophone.state = .off; monoOutput.state = .on
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: system))
        XCTAssertFalse(try playhead(in: controller.root).isEnabled)
        XCTAssertFalse(controller.canEstimate)
        XCTAssertFalse(try button("Save new copy", in: controller.root).isEnabled)
        XCTAssertTrue(controller.dirty, "audio-only staging participates in dirty lifecycle")

        worker.requestResult = .success(try presentation(revision: 1,
            hasSystemAudio: true, hasMicrophoneAudio: true,
            systemVolume: 0.25, microphoneVolume: 1.75,
            muteMicrophone: true, monoOutput: true))
        controller.applyPendingEdits()
        let request = try XCTUnwrap(worker.requests.last)
        let edit = try XCTUnwrap(request["edit"] as? [String: Any])
        let audio = try XCTUnwrap(edit["audio"] as? [String: Any])
        XCTAssertEqual((audio["system_volume"] as? NSNumber)?.doubleValue, 0.25)
        XCTAssertEqual((audio["microphone_volume"] as? NSNumber)?.doubleValue, 1.75)
        XCTAssertEqual(audio["mute_system_audio"] as? Bool, false)
        XCTAssertEqual(audio["mute_microphone"] as? Bool, true)
        XCTAssertEqual(audio["mono_output"] as? Bool, true)
        XCTAssertEqual(audio["source_has_system_audio"] as? Bool, true)
        XCTAssertEqual(audio["source_has_microphone_audio"] as? Bool, true)
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
    }

    func testAudioPercentagePresentationUsesPlainExactValues() throws {
        _ = NSApplication.shared
        for percent in [0.0, 25, 80, 100, 120, 175, 200] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                hasSystemAudio: true, systemVolume: Double(Float(percent / 100))))
            let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                       worker: worker, confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            let expected = percent.rounded() == percent ? String(Int(percent)) : String(percent)
            XCTAssertEqual(try field("System audio volume percent", in: controller.root).stringValue,
                           "\(expected)%")
        }
    }

    func testAudioPercentagesRoundTripAtF32BoundaryWithoutRegating() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            hasSystemAudio: true, hasMicrophoneAudio: true))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let system = try field("System audio volume percent", in: controller.root)
        let microphone = try field("Microphone volume percent", in: controller.root)
        system.stringValue = "12.34%"; microphone.stringValue = "33.3%"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: system))
        worker.requestResult = .success(try presentation(revision: 1,
            hasSystemAudio: true, hasMicrophoneAudio: true,
            systemVolume: Double(Float(0.1234)), microphoneVolume: Double(Float(0.333))))
        controller.applyPendingEdits()
        XCTAssertEqual(system.stringValue, "12.34%")
        XCTAssertEqual(microphone.stringValue, "33.3%")
        XCTAssertFalse(controller.canApplyEdits)
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
        XCTAssertTrue(controller.canEstimate)
        XCTAssertTrue(try button("Save new copy", in: controller.root).isEnabled)

        let seek = try playhead(in: controller.root)
        worker.requestResult = .success(try presentation(position: 500, revision: 2,
            hasSystemAudio: true, hasMicrophoneAudio: true,
            systemVolume: Double(Float(0.1234)), microphoneVolume: Double(Float(0.333))))
        seek.scrub(to: 500)
        XCTAssertEqual(system.stringValue, "12.34%")
        XCTAssertEqual(microphone.stringValue, "33.3%")
        XCTAssertFalse(controller.canApplyEdits)
        XCTAssertTrue(try button("Save new copy", in: controller.root).isEnabled)

        microphone.stringValue = "29%"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: microphone))
        worker.requestResult = .success(try presentation(position: 500, revision: 3,
            hasSystemAudio: true, hasMicrophoneAudio: true,
            systemVolume: Double(Float(0.1234)), microphoneVolume: Double(Float(0.29))))
        controller.applyPendingEdits()
        XCTAssertEqual(system.stringValue, "12.34%")
        XCTAssertEqual(microphone.stringValue, "29%")
        XCTAssertFalse(controller.canApplyEdits)
        XCTAssertTrue(controller.canEstimate)

        let start = try field("Trim start milliseconds", in: controller.root)
        start.stringValue = "100"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        let format = try popup("Recording export format", in: controller.root)
        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        let includeSystem = try checkbox("System audio", in: controller.root)
        format.selectItem(withTitle: ".mp4"); _ = format.sendAction(format.action, to: format.target)
        includeSystem.state = .off
        _ = includeSystem.sendAction(includeSystem.action, to: includeSystem.target)
        worker.requestResult = .success(try presentation(start: 100, position: 500, revision: 4,
            hasSystemAudio: true, hasMicrophoneAudio: true,
            systemVolume: Double(Float(0.1234)), microphoneVolume: Double(Float(0.29)),
            muteSystem: true))
        controller.applyPendingEdits()
        let request = try XCTUnwrap(worker.requests.last)
        let edit = try XCTUnwrap(request["edit"] as? [String: Any])
        let audio = try XCTUnwrap(edit["audio"] as? [String: Any])
        XCTAssertEqual((audio["system_volume"] as? NSNumber)?.floatValue, Float(0.1234))
        XCTAssertEqual((audio["microphone_volume"] as? NSNumber)?.floatValue, Float(0.29))
        XCTAssertFalse(controller.canApplyEdits)
        XCTAssertTrue(try button("Save new copy", in: controller.root).isEnabled)
    }

    func testAudioFailureGifRetentionAndUnavailableTracks() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            hasSystemAudio: true, hasMicrophoneAudio: true))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let system = try field("System audio volume percent", in: controller.root)
        let microphone = try field("Microphone volume percent", in: controller.root)
        let preview = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSImageView }.first)
        let acceptedFrame = preview.image
        system.stringValue = "30"; microphone.stringValue = "160"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: system))
        worker.requestResult = .failure(AppBridgeError.backend("audio preview unavailable"))
        controller.applyPendingEdits()
        XCTAssertEqual(system.stringValue, "30"); XCTAssertEqual(microphone.stringValue, "160")
        XCTAssertTrue(preview.image === acceptedFrame, "failed Apply retains the accepted frame")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("audio preview unavailable") })
        XCTAssertFalse(try button("Save new copy", in: controller.root).isEnabled)

        let format = try popup("Recording export format", in: controller.root)
        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertFalse(system.isEnabled); XCTAssertFalse(microphone.isEnabled)
        XCTAssertFalse(try checkbox("System audio", in: controller.root).isEnabled)
        XCTAssertFalse(try checkbox("Mono audio output", in: controller.root).isEnabled)
        XCTAssertEqual(system.stringValue, "30"); XCTAssertEqual(microphone.stringValue, "160")
        XCTAssertFalse(try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSTextField }
            .first { $0.stringValue == "GIFs do not include recorded audio." }).isHiddenOrHasHiddenAncestor,
            "GIF output shows the shipping audio note while MP4 settings are kept")
        format.selectItem(withTitle: ".mp4"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertTrue(system.isEnabled); XCTAssertTrue(microphone.isEnabled)
        XCTAssertEqual(system.stringValue, "30"); XCTAssertEqual(microphone.stringValue, "160")

        let silentWorker = FakeRecordingEditorWorker(presentation: try presentation())
        let silent = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                               worker: silentWorker, confirmDiscard: { false })
        defer { silent.window.orderOut(nil) }
        silent.present(artifact: recordingArtifact(), historyRoot: "/History",
                       outputDirectory: "/Exports")
        XCTAssertTrue(try speaker(in: silent.root).isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(try checkbox("Mono audio output", in: silent.root).isHiddenOrHasHiddenAncestor,
                      "a recording without audio shows no Audio card")
        XCTAssertTrue(try field("System audio volume percent", in: silent.root).isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(try field("Microphone volume percent", in: silent.root).isHiddenOrHasHiddenAncestor)

        let systemOnlyWorker = FakeRecordingEditorWorker(presentation: try presentation(hasSystemAudio: true))
        let systemOnly = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: systemOnlyWorker, confirmDiscard: { false })
        defer { systemOnly.window.orderOut(nil) }
        systemOnly.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        XCTAssertFalse(try field("System audio volume percent", in: systemOnly.root).isHiddenOrHasHiddenAncestor)
        XCTAssertTrue(try field("Microphone volume percent", in: systemOnly.root).isHiddenOrHasHiddenAncestor)
    }

    func testGifFrameRateApplyFailureMp4RoundTripSaveSeekAndNewItemReset() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let format = try popup("Recording export format", in: controller.root)
        let fps = try popup("GIF frame rate", in: controller.root)
        let play = try button("Play", in: controller.root)
        let save = try button("Save new copy", in: controller.root)
        XCTAssertTrue(fps.isHiddenOrHasHiddenAncestor)

        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertFalse(fps.isHiddenOrHasHiddenAncestor)
        XCTAssertEqual(fps.itemTitles, ["8 FPS", "10 FPS", "12 FPS", "15 FPS",
                                        "20 FPS", "24 FPS", "30 FPS"])
        XCTAssertEqual(fps.titleOfSelectedItem, "15 FPS", "each item defaults GIF cadence to 15 FPS")
        XCTAssertTrue(controller.dirty); XCTAssertFalse(play.isEnabled)
        XCTAssertFalse(controller.canEstimate); XCTAssertFalse(save.isEnabled)
        XCTAssertTrue(worker.requests.isEmpty, "GIF cadence is staged without worker work")

        fps.selectItem(withTitle: "8 FPS"); _ = fps.sendAction(fps.action, to: fps.target)
        worker.requestResult = .success(try presentation(revision: 1,
            output: NativeRecordingDimensions(width: 320, height: 180),
            exportFormat: "gif", framesPerSecond: 8))
        controller.applyPendingEdits()
        let gifExport = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertEqual(gifExport["format"] as? String, "gif")
        XCTAssertEqual((gifExport["frames_per_second"] as? NSNumber)?.uint16Value, 8)
        XCTAssertEqual(fps.titleOfSelectedItem, "8 FPS")
        XCTAssertTrue(controller.dirty); XCTAssertTrue(save.isEnabled)

        worker.saveResult = .success(.saved(path: "/Exports/eight-fps.gif"))
        save.performClick(nil)
        XCTAssertEqual((worker.saves.last?.export["frames_per_second"] as? NSNumber)?.uint16Value, 8)
        XCTAssertFalse(controller.dirty, "saving accepted cadence resolves dirty identity")
        let acceptedImage = try XCTUnwrap(try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first).image)

        fps.selectItem(withTitle: "24 FPS"); _ = fps.sendAction(fps.action, to: fps.target)
        worker.requestResult = .failure(AppBridgeError.backend("GIF preview unavailable"))
        controller.applyPendingEdits()
        XCTAssertEqual(fps.titleOfSelectedItem, "24 FPS",
                       "failed Apply retains the staged cadence correction")
        XCTAssertTrue(try XCTUnwrap(try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first).image) === acceptedImage)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("GIF preview unavailable") })

        fps.selectItem(withTitle: "8 FPS"); _ = fps.sendAction(fps.action, to: fps.target)
        format.selectItem(withTitle: ".mp4"); _ = format.sendAction(format.action, to: format.target)
        worker.requestResult = .success(try presentation(revision: 2, exportFormat: "mp4"))
        controller.applyPendingEdits()
        let mp4Export = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertTrue(mp4Export["frames_per_second"] is NSNull,
                      "GIF cadence never changes MP4 export cadence")
        XCTAssertTrue(fps.isHiddenOrHasHiddenAncestor)

        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(fps.titleOfSelectedItem, "8 FPS", "MP4 roundtrip remembers the GIF choice")
        worker.requestResult = .success(try presentation(revision: 3,
            output: NativeRecordingDimensions(width: 320, height: 180),
            exportFormat: "gif", framesPerSecond: 8))
        controller.applyPendingEdits()
        let seek = try playhead(in: controller.root)
        worker.requestResult = .success(try presentation(position: 733, revision: 4,
            output: NativeRecordingDimensions(width: 320, height: 180),
            exportFormat: "gif", framesPerSecond: 8))
        seek.scrub(to: 733)
        XCTAssertEqual(fps.titleOfSelectedItem, "8 FPS", "Seek retains accepted GIF cadence")
        XCTAssertFalse(controller.dirty, "Seek retains the saved accepted export identity")

        fps.selectItem(withTitle: "24 FPS"); _ = fps.sendAction(fps.action, to: fps.target)
        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 1, "dirty staged cadence rejects an item switch")
        XCTAssertEqual(fps.titleOfSelectedItem, "24 FPS")

        fps.selectItem(withTitle: "8 FPS"); _ = fps.sendAction(fps.action, to: fps.target)
        XCTAssertFalse(controller.dirty, "restoring the saved cadence makes the item clean")
        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 2, "a clean item switch opens the new History item")
        XCTAssertTrue(fps.isHiddenOrHasHiddenAncestor)
        let requestCount = worker.requests.count
        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(fps.titleOfSelectedItem, "15 FPS",
                       "a successful new-item open resets remembered GIF cadence")
        XCTAssertEqual(worker.requests.count, requestCount,
                       "format staging should not acquire the worker")
    }

    func testGifMaximumWidthDerivesFromBaseAcrossApplyFailureMp4SaveAndReset() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            sourceWidth: 2_001, sourceHeight: 3_001))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let format = try popup("Recording export format", in: controller.root)
        let maximumWidth = try popup("GIF maximum width", in: controller.root)
        let outputMode = try popup("Recording output size", in: controller.root)
        let outputWidth = try field("Recording output width", in: controller.root)
        let outputHeight = try field("Recording output height", in: controller.root)
        let save = try button("Save new copy", in: controller.root)
        XCTAssertTrue(maximumWidth.isHiddenOrHasHiddenAncestor)

        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(maximumWidth.itemTitles, ["320 px", "480 px", "640 px", "800 px", "1200 px"])
        XCTAssertEqual(maximumWidth.titleOfSelectedItem, "800 px")
        XCTAssertFalse(maximumWidth.isHiddenOrHasHiddenAncestor)

        outputMode.selectItem(withTitle: "Custom")
        _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
        outputWidth.stringValue = "1601"; outputHeight.stringValue = "901"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: outputWidth))
        worker.requestResult = .success(try presentation(
            revision: 1, sourceWidth: 2_001, sourceHeight: 3_001,
            output: NativeRecordingDimensions(width: 800, height: 450),
            exportFormat: "gif", framesPerSecond: 15))
        controller.applyPendingEdits()
        var edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 800)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 450)
        XCTAssertEqual(outputWidth.stringValue, "1601")
        XCTAssertEqual(outputHeight.stringValue, "901",
                       "accepted GIF dimensions do not replace the uncapped custom base")

        maximumWidth.selectItem(withTitle: "1200 px")
        _ = maximumWidth.sendAction(maximumWidth.action, to: maximumWidth.target)
        worker.requestResult = .failure(AppBridgeError.backend("wide GIF preview unavailable"))
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 1200)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 674,
                       "1200 derives from the normalized 1600 × 900 base, not accepted 800 × 450")
        XCTAssertEqual(maximumWidth.titleOfSelectedItem, "1200 px")

        worker.requestResult = .success(try presentation(
            revision: 2, sourceWidth: 2_001, sourceHeight: 3_001,
            output: NativeRecordingDimensions(width: 1200, height: 674),
            exportFormat: "gif", framesPerSecond: 15))
        controller.applyPendingEdits()
        let seek = try playhead(in: controller.root)
        worker.requestResult = .success(try presentation(
            position: 733, revision: 3, sourceWidth: 2_001, sourceHeight: 3_001,
            output: NativeRecordingDimensions(width: 1200, height: 674),
            exportFormat: "gif", framesPerSecond: 15))
        seek.scrub(to: 733)
        XCTAssertEqual(maximumWidth.titleOfSelectedItem, "1200 px")
        XCTAssertEqual(outputWidth.stringValue, "1601")
        XCTAssertEqual(outputHeight.stringValue, "901",
                       "seek retains both the GIF choice and its independent custom base")

        format.selectItem(withTitle: ".mp4"); _ = format.sendAction(format.action, to: format.target)
        worker.requestResult = .success(try presentation(
            position: 733, revision: 4, sourceWidth: 2_001, sourceHeight: 3_001,
            output: NativeRecordingDimensions(width: 1601, height: 901)))
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 1601)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 901,
                       "MP4 restores the independent custom base dimensions")
        XCTAssertTrue(maximumWidth.isHiddenOrHasHiddenAncestor)

        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(maximumWidth.titleOfSelectedItem, "1200 px")
        maximumWidth.selectItem(withTitle: "320 px")
        _ = maximumWidth.sendAction(maximumWidth.action, to: maximumWidth.target)
        worker.requestResult = .success(try presentation(
            position: 733, revision: 5, sourceWidth: 2_001, sourceHeight: 3_001,
            output: NativeRecordingDimensions(width: 320, height: 180),
            exportFormat: "gif", framesPerSecond: 15))
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 320)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 180,
                       "repeated width changes continue deriving from the custom base")

        outputWidth.stringValue = "9984"; outputHeight.stringValue = "234"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: outputWidth))
        worker.requestResult = .success(try presentation(
            position: 733, revision: 6, sourceWidth: 2_001, sourceHeight: 3_001,
            output: NativeRecordingDimensions(width: 320, height: 6),
            exportFormat: "gif", framesPerSecond: 15))
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 320)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 6,
                       "9984 × 234 uses shipping scale-first floating-point rounding")
        worker.saveResult = .success(.saved(path: "/Exports/maximum-width.gif"))
        save.performClick(nil)
        XCTAssertFalse(controller.dirty)

        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 2)
        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(maximumWidth.titleOfSelectedItem, "800 px",
                       "a successful new-item open resets the item-local maximum width")
    }

    func testGifMaximumWidthUsesCropPresetAndNeverUpscales() throws {
        _ = NSApplication.shared
        let crop = NativeRecordingCropRect(x: 37, y: 53, width: 501, height: 1_001)
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            sourceWidth: 2_001, sourceHeight: 3_001, crop: crop))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let format = try popup("Recording export format", in: controller.root)
        let maximumWidth = try popup("GIF maximum width", in: controller.root)
        let outputMode = try popup("Recording output size", in: controller.root)
        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        maximumWidth.selectItem(withTitle: "1200 px")
        _ = maximumWidth.sendAction(maximumWidth.action, to: maximumWidth.target)
        worker.requestResult = .success(try presentation(
            revision: 1, sourceWidth: 2_001, sourceHeight: 3_001, crop: crop,
            output: NativeRecordingDimensions(width: 500, height: 1000),
            exportFormat: "gif", framesPerSecond: 15))
        controller.applyPendingEdits()
        var edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 500)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 1000,
                       "portrait crop is normalized to even dimensions but never upscaled")

        outputMode.selectItem(withTitle: "720p maximum")
        _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
        maximumWidth.selectItem(withTitle: "320 px")
        _ = maximumWidth.sendAction(maximumWidth.action, to: maximumWidth.target)
        worker.requestResult = .success(try presentation(
            revision: 2, sourceWidth: 2_001, sourceHeight: 3_001, crop: crop,
            output: NativeRecordingDimensions(width: 320, height: 640),
            exportFormat: "gif", framesPerSecond: 15))
        controller.applyPendingEdits()
        edit = try XCTUnwrap(worker.requests.last?["edit"] as? [String: Any])
        XCTAssertEqual((edit["output_width"] as? NSNumber)?.uint32Value, 320)
        XCTAssertEqual((edit["output_height"] as? NSNumber)?.uint32Value, 640,
                       "the GIF width cap follows crop and preset geometry")
    }

    func testRecordingFileSizeDeltaMatchesShippingRoundingAndHiddenCases() {
        XCTAssertEqual(formatRecordingFileSizeDelta(estimatedBytes: 400_000,
                                                     originalBytes: 1_000_000), "−60%")
        XCTAssertEqual(formatRecordingFileSizeDelta(estimatedBytes: 1_250_000,
                                                     originalBytes: 1_000_000), "+25%")
        XCTAssertEqual(formatRecordingFileSizeDelta(estimatedBytes: 9, originalBytes: 8),
                       "+13%", "positive half ties round up like Math.round")
        XCTAssertEqual(formatRecordingFileSizeDelta(estimatedBytes: 7, originalBytes: 8),
                       "−12%", "negative half ties round toward positive infinity like Math.round")
        XCTAssertEqual(formatRecordingFileSizeDelta(estimatedBytes: 3, originalBytes: 8),
                       "−62%")
        XCTAssertNil(formatRecordingFileSizeDelta(estimatedBytes: nil, originalBytes: 1_000_000))
        XCTAssertNil(formatRecordingFileSizeDelta(estimatedBytes: 1_004_000,
                                                  originalBytes: 1_000_000))
        XCTAssertNil(formatRecordingFileSizeDelta(estimatedBytes: 250_000, originalBytes: 0))
    }

    func testAutomaticEstimateDeltaLifecycleKeepsPendingValueAndHidesErrorMaximumAndReset() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(
            sourceSizeBytes: 1_000_000))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let label = try field("Recording size estimate", in: controller.root)
        let delta = try field("Recording size estimate change", in: controller.root)
        let start = try field("Trim start milliseconds", in: controller.root)
        let mode = try popup("Save quality", in: controller.root)
        XCTAssertEqual(label.stringValue, "—")

        worker.deferEstimate = true
        controller.estimateSizeNow()
        XCTAssertEqual(label.stringValue, "Estimating…")
        XCTAssertTrue(delta.isHidden, "pending estimate has no delta")
        XCTAssertTrue(try button("Cancel", in: controller.root).isHidden,
                      "shipping estimates in the background without a Cancel")
        worker.completeEstimate(.success(RecordingEditorEstimate(sizeBytes: 400_000, exact: true)))
        XCTAssertEqual(label.stringValue, "400 KB")
        XCTAssertFalse(delta.isHidden); XCTAssertEqual(delta.stringValue, "−60%")
        XCTAssertEqual(label.toolTip, "Estimated saved file size for the current edits and settings")
        XCTAssertEqual(label.accessibilityHelp(), label.toolTip)
        XCTAssertEqual(delta.toolTip, "Change versus the original recording file")

        let seek = try playhead(in: controller.root)
        worker.requestResult = .failure(AppBridgeError.backend("seek unavailable"))
        seek.scrub(to: 500)
        XCTAssertEqual(delta.stringValue, "−60%",
                       "a failed Seek does not invalidate the accepted estimate")
        XCTAssertFalse(delta.isHidden)
        worker.requestResult = .success(try presentation(position: 733, revision: 1,
                                                          sourceSizeBytes: 1_000_000))
        seek.scrub(to: 733)
        XCTAssertEqual(label.stringValue, "400 KB",
                       "seek retains an estimate for unchanged accepted settings")
        XCTAssertFalse(delta.isHidden)

        start.stringValue = "100"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        XCTAssertEqual(label.stringValue, "400 KB",
                       "shipping keeps the previous estimate until a newer one arrives")
        XCTAssertFalse(delta.isHidden)
        XCTAssertFalse(controller.canEstimate, "staged edits apply before estimating")
        start.stringValue = "0"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        XCTAssertEqual(label.stringValue, "400 KB")

        worker.deferEstimate = false
        worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 1_250_000,
                                                                 exact: false))
        controller.estimateSizeNow()
        XCTAssertEqual(label.stringValue, "≈ 1.3 MB", "shipping toFixed rounds 1.25 up")
        XCTAssertEqual(delta.stringValue, "+25%"); XCTAssertFalse(delta.isHidden)
        worker.deferEstimate = true
        controller.estimateSizeNow()
        XCTAssertEqual(label.stringValue, "≈ 1.3 MB", "a pending estimate keeps the previous value")
        XCTAssertTrue(delta.isHidden, "pending estimate has no delta")
        worker.completeEstimate(.success(RecordingEditorEstimate(sizeBytes: 1_250_000,
                                                                 exact: false)))
        worker.deferEstimate = false

        choose(mode, "Maximum file size")
        XCTAssertTrue(delta.isHidden, "Maximum shows only its cap")
        controller.compareView.split = 0.3
        choose(mode, "Preserve quality")
        XCTAssertEqual(controller.compareView.split, 0.5, "Preserve recentres the comparison split")
        worker.estimateResult = .failure(AppBridgeError.backend("estimate failed"))
        controller.estimateSizeNow()
        XCTAssertEqual(label.stringValue, "—", "shipping shows a placeholder for a failed estimate")
        XCTAssertTrue(delta.isHidden, "estimate errors publish no delta")
        XCTAssertFalse(labels(in: controller.root).contains { $0.contains("estimate failed") })

        worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 1_004_000,
                                                                 exact: true))
        controller.estimateSizeNow()
        XCTAssertEqual(label.stringValue, "1.0 MB")
        XCTAssertTrue(delta.isHidden, "a delta rounded to zero stays hidden")
        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 2)
        XCTAssertEqual(label.stringValue, "—")
    }

    func testEstimateDeltaRenderedExactApproximateNormalAndMinimum() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                sourceSizeBytes: 1_000_000))
            let controller = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: worker,
                confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            let label = try field("Recording size estimate", in: controller.root)
            let delta = try field("Recording size estimate change", in: controller.root)

            worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 400_000,
                                                                     exact: true))
            controller.estimateSizeNow()
            XCTAssertEqual(label.stringValue, "400 KB")
            XCTAssertEqual(delta.stringValue, "−60%")
            XCTAssertLessThanOrEqual(label.frame.maxX, delta.frame.minX)
            XCTAssertTrue(try XCTUnwrap(delta.superview).bounds.contains(delta.frame),
                          "the delta pill stays inside the Save quality card")
            try render(controller.root,
                       name: "recording-editor-estimate-delta-exact-\(appearance)")

            controller.window.setContentSize(NSSize(width: 760, height: 540))
            XCTAssertGreaterThanOrEqual(label.frame.width, label.intrinsicContentSize.width)
            XCTAssertGreaterThanOrEqual(delta.frame.width, delta.intrinsicContentSize.width)
            try render(controller.root,
                       name: "recording-editor-estimate-delta-exact-minimum-\(appearance)")

            worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 1_250_000,
                                                                     exact: false))
            controller.estimateSizeNow()
            XCTAssertTrue(label.stringValue.hasPrefix("≈ "))
            XCTAssertEqual(delta.stringValue, "+25%")
            XCTAssertGreaterThanOrEqual(label.frame.width, label.intrinsicContentSize.width)
            XCTAssertGreaterThanOrEqual(delta.frame.width, delta.intrinsicContentSize.width)
            try render(controller.root,
                       name: "recording-editor-estimate-delta-approximate-minimum-\(appearance)")
        }
    }

    func testGifPaletteFollowsRememberedQualityThroughMaximumFailureAndSave() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let format = try popup("Recording export format", in: controller.root)
        let quality = try popup("Recording export quality", in: controller.root)
        let mode = try popup("Save quality", in: controller.root)
        let maximumValue = try field("Maximum recording file size value", in: controller.root)
        let save = try button("Save new copy", in: controller.root)

        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        XCTAssertEqual(mode.titleOfSelectedItem, "Compress",
                       "shipping moves a Preserve GIF to Compress")
        XCTAssertEqual(quality.titleOfSelectedItem, "Highest")
        XCTAssertEqual(mode.item(withTitle: "Preserve quality")?.isHidden, true,
                       "Preserve quality is offered only for MP4")
        let palettes = [("Highest", "highest", 256), ("High", "high", 256),
                        ("Balanced", "standard", 128), ("Smaller", "small", 96), ("Tiny", "tiny", 64)]
        for (index, palette) in palettes.enumerated() {
            choose(quality, palette.0)
            worker.requestResult = .success(try presentation(
                revision: UInt64(index + 1),
                output: NativeRecordingDimensions(width: 320, height: 180),
                exportFormat: "gif",
                exportQuality: palette.1, framesPerSecond: 15,
                gifMaxColors: palette.2))
            controller.applyPendingEdits()
            let request = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
            XCTAssertEqual(request["quality"] as? String, palette.1, palette.0)
            XCTAssertEqual((request["gif_max_colors"] as? NSNumber)?.intValue, palette.2,
                           palette.0)
        }

        format.selectItem(withTitle: ".mp4"); _ = format.sendAction(format.action, to: format.target)
        worker.requestResult = .success(try presentation(revision: 7, exportQuality: "tiny"))
        controller.applyPendingEdits()
        let mp4 = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertTrue(mp4["gif_max_colors"] is NSNull,
                      "GIF palette never changes an MP4 request")
        XCTAssertEqual(quality.titleOfSelectedItem, "Tiny")

        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        choose(mode, "Maximum file size")
        XCTAssertTrue(quality.isHidden)
        worker.requestResult = .success(try presentation(
            revision: 8, output: NativeRecordingDimensions(width: 320, height: 180),
            exportFormat: "gif", exportQuality: "preserve",
            saveMaximumBytes: 10_000_000, framesPerSecond: 15, gifMaxColors: 64))
        controller.applyPendingEdits()
        let capped = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertEqual(capped["quality"] as? String, "preserve")
        XCTAssertEqual((capped["gif_max_colors"] as? NSNumber)?.intValue, 64,
                       "Maximum keeps Tiny's compression palette behind Preserve")
        let acceptedImage = try XCTUnwrap(try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first).image)

        maximumValue.stringValue = "11"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: maximumValue))
        worker.requestResult = .failure(AppBridgeError.backend("GIF palette preview unavailable"))
        controller.applyPendingEdits()
        XCTAssertEqual(mode.titleOfSelectedItem, "Maximum file size")
        let failedRequest = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertEqual((failedRequest["gif_max_colors"] as? NSNumber)?.intValue, 64)
        XCTAssertTrue(try XCTUnwrap(try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSImageView }.first).image) === acceptedImage,
                      "failed Apply retains the accepted palette preview")

        maximumValue.stringValue = "10"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: maximumValue))
        worker.saveResult = .success(.saved(path: "/Exports/tiny-capped.gif"))
        save.performClick(nil)
        let saved = try XCTUnwrap(worker.saves.last?.export)
        XCTAssertEqual(saved["quality"] as? String, "preserve")
        XCTAssertEqual((saved["gif_max_colors"] as? NSNumber)?.intValue, 64,
                       "Save uses the accepted palette while Maximum displays Preserve")
        XCTAssertFalse(controller.dirty)
    }

    func testDecimalMaximumSizeUnitsFloorBytesWithoutRoundingOrOverflow() {
        XCTAssertEqual(RecordingFileSizeUnit.kilobytes.bytes("100.0199"), 100_019)
        XCTAssertEqual(RecordingFileSizeUnit.megabytes.bytes(".1000199"), 100_019)
        XCTAssertEqual(RecordingFileSizeUnit.gigabytes.bytes("0.0001000199"), 100_019)
        XCTAssertEqual(RecordingFileSizeUnit.megabytes.bytes("0.099999999"), 99_999)
        XCTAssertEqual(RecordingFileSizeUnit.megabytes.bytes(".1"), 100_000)
        XCTAssertEqual(RecordingFileSizeUnit.kilobytes.bytes("18446744073709551.615"), UInt64.max)
        for invalid in ["", ".", "-1", "NaN", "inf", "1.2.3", "1x", "０.1",
                        "18446744073709551.616"] {
            XCTAssertNil(RecordingFileSizeUnit.kilobytes.bytes(invalid), invalid)
        }
        for unit in RecordingFileSizeUnit.allCases {
            for bytes: UInt64 in [99_999, 100_000, 100_019, 10_123_456, .max] {
                XCTAssertEqual(unit.bytes(unit.value(bytes)), bytes)
            }
        }
    }

    func testMaximumSizeAcceptedSaveIdentityFailureSeekSaveAndNewItemReset() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let quality = try popup("Recording export quality", in: controller.root)
        let maximum = try popup("Save quality", in: controller.root)
        let value = try field("Maximum recording file size value", in: controller.root)
        let unit = try popup("Maximum recording file size unit", in: controller.root)
        let save = try button("Save new copy", in: controller.root)
        let play = try button("Play", in: controller.root)
        let seek = try playhead(in: controller.root)

        choose(maximum, "Compress"); choose(quality, "Tiny")
        choose(maximum, "Maximum file size")
        XCTAssertTrue(quality.isHidden, "Maximum saves at Preserve quality")
        value.stringValue = ".1000199"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: value))
        XCTAssertFalse(quality.isEnabled)
        XCTAssertFalse(controller.canEstimate, "Maximum shows its cap instead of estimating")
        XCTAssertTrue(controller.canApplyEdits); XCTAssertFalse(play.isEnabled)
        worker.requestResult = .success(try presentation(revision: 1,
                                                         saveMaximumBytes: 100_019))
        controller.applyPendingEdits()
        XCTAssertEqual(maximum.titleOfSelectedItem, "Maximum file size")
        let acceptedRequest = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertEqual((acceptedRequest["max_size_bytes"] as? NSNumber)?.uint64Value, 100_019)
        XCTAssertEqual(acceptedRequest["quality"] as? String, "preserve")
        XCTAssertTrue(controller.dirty)
        XCTAssertEqual(try field("Recording size estimate", in: controller.root).stringValue,
                       "≤ 100 KB")

        unit.selectItem(withTitle: "KB"); _ = unit.sendAction(unit.action, to: unit.target)
        XCTAssertEqual(value.stringValue, "100.019")
        XCTAssertFalse(controller.canApplyEdits, "an exact unit switch does not stage a change")

        worker.saveResult = .failure(AppBridgeError.backend("maximum file size cannot be reached"))
        save.performClick(nil)
        XCTAssertTrue(controller.dirty)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("cannot be reached") })
        XCTAssertEqual((worker.saves.last?.export["max_size_bytes"] as? NSNumber)?.uint64Value,
                       100_019)
        worker.saveResult = .success(.saved(path: "/Exports/capped.mp4"))
        save.performClick(nil)
        XCTAssertFalse(controller.dirty)

        value.stringValue = "200"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: value))
        worker.requestResult = .failure(AppBridgeError.backend("planner rejected"))
        controller.applyPendingEdits()
        XCTAssertEqual(value.stringValue, "200", "failed Apply retains the staged cap")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("planner rejected") })
        value.stringValue = "100.019"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: value))
        XCTAssertFalse(controller.dirty)
        worker.requestResult = .success(try presentation(position: 733, revision: 2,
                                                         saveMaximumBytes: 100_019))
        seek.scrub(to: 733)
        XCTAssertEqual(value.stringValue, "100.019")
        XCTAssertEqual(maximum.titleOfSelectedItem, "Maximum file size")
        XCTAssertFalse(controller.dirty)

        let format = try popup("Recording export format", in: controller.root)
        format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
        worker.requestResult = .success(try presentation(position: 733, revision: 3,
            output: NativeRecordingDimensions(width: 320, height: 180),
            exportFormat: "gif", saveMaximumBytes: 100_019, framesPerSecond: 15))
        controller.applyPendingEdits()
        let gifRequest = try XCTUnwrap(worker.requests.last?["export"] as? [String: Any])
        XCTAssertEqual(gifRequest["format"] as? String, "gif")
        XCTAssertEqual((gifRequest["max_size_bytes"] as? NSNumber)?.uint64Value, 100_019)
        format.selectItem(withTitle: ".mp4"); _ = format.sendAction(format.action, to: format.target)
        worker.requestResult = .success(try presentation(position: 733, revision: 4,
                                                          saveMaximumBytes: 100_019))
        controller.applyPendingEdits()
        XCTAssertFalse(controller.dirty)

        for invalid in ["", ".", "99.999", "-10", "NaN"] {
            value.stringValue = invalid
            controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                         object: value))
            XCTAssertFalse(controller.canApplyEdits, invalid)
            XCTAssertFalse(play.isEnabled, invalid)
            XCTAssertFalse(seek.isEnabled, invalid)
            XCTAssertFalse(save.isEnabled, invalid)
        }
        value.stringValue = "100.019"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: value))
        choose(maximum, "Compress")
        XCTAssertTrue(quality.isEnabled)
        XCTAssertEqual(quality.titleOfSelectedItem, "Tiny",
                       "leaving maximum restores the prior quality preference")
        worker.requestResult = .success(try presentation(position: 733, revision: 5,
                                                          exportQuality: "tiny"))
        controller.applyPendingEdits()
        worker.saveResult = .success(.saved(path: "/Exports/uncapped.mp4"))
        save.performClick(nil)
        XCTAssertFalse(controller.dirty)

        controller.present(artifact: recordingArtifact(id: "next-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 2)
        XCTAssertEqual(maximum.titleOfSelectedItem, "Preserve quality")
        XCTAssertEqual(value.stringValue, "10")
        XCTAssertEqual(unit.titleOfSelectedItem, "MB")
        XCTAssertFalse(controller.dirty)
    }

    func testAcceptedSeekEstimateSaveWarningAndDirtyLifecycle() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        var historyReloads = 0
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
            worker: worker, didSaveCopy: { historyReloads += 1 }, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let start = try field("Trim start milliseconds", in: controller.root)
        start.stringValue = "100"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        let accepted = try presentation(start: 100, end: nil, position: 0, revision: 1)
        worker.requestResult = .success(accepted)
        controller.applyPendingEdits()
        XCTAssertTrue(try playhead(in: controller.root).isEnabled)
        XCTAssertFalse(controller.prepareForTermination(), "accepted edits remain dirty until save")

        let seek = try playhead(in: controller.root)
        worker.requestResult = .success(try presentation(start: 100, end: nil, position: 700, revision: 2))
        seek.scrub(to: 700)
        XCTAssertEqual(worker.requests.last?["operation"] as? String, "seek")
        XCTAssertEqual((worker.requests.last?["position_ms"] as? NSNumber)?.uint64Value, 700)

        worker.estimateResult = .success(RecordingEditorEstimate(sizeBytes: 1_500_000, exact: false))
        controller.estimateSizeNow()
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("≈") && $0.contains("MB") })
        worker.saveResult = .success(.savedWithoutHistory(path: "/Exports/edited.mp4",
                                                          warning: "History disk unavailable"))
        let filename = try field("Saved filename", in: controller.root)
        XCTAssertTrue(filename.stringValue.hasPrefix("Captures_2026-09-2")
                        && filename.stringValue.hasSuffix("-edited"),
                      "shipping names a History-only recording by its capture time")
        XCTAssertEqual(try field("Recording destination", in: controller.root).stringValue, "/Exports")
        filename.stringValue = "bad/name"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: filename))
        try button("Save new copy", in: controller.root).performClick(nil)
        XCTAssertTrue(worker.saves.isEmpty, "invalid filenames never reach the worker")
        XCTAssertTrue(labels(in: controller.root).contains {
            $0 == "Enter a filename without folders or reserved characters." })
        filename.stringValue = "edited"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: filename))
        XCTAssertFalse(labels(in: controller.root).contains {
            $0 == "Enter a filename without folders or reserved characters." },
            "editing the filename clears its error")
        try button("Save new copy", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.saves.first?.destination, "/Exports/edited.mp4")
        XCTAssertEqual(historyReloads, 0, "post-publication warning must not claim a History update")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("edited.mp4") })
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("History disk unavailable") })
        XCTAssertTrue(controller.prepareForTermination(), "the published path resolves dirty state")
        XCTAssertEqual(worker.closeCount, 1)
    }

    func testSameArtifactReentryPreservesEditsAndInFlightSave() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        var historyReloads = 0
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
            worker: worker, didSaveCopy: { historyReloads += 1 }, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        let artifact = recordingArtifact()
        controller.present(artifact: artifact, historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 1)

        let start = try field("Trim start milliseconds", in: controller.root)
        start.stringValue = "100"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: start))
        controller.present(artifact: artifact, historyRoot: "/History", outputDirectory: "/Elsewhere")
        XCTAssertEqual(worker.openCount, 1)
        XCTAssertEqual(start.stringValue, "100", "same-item focus retains staged values")

        worker.requestResult = .success(try presentation(start: 100, revision: 1))
        controller.applyPendingEdits()
        XCTAssertTrue(controller.dirty)
        controller.present(artifact: artifact, historyRoot: "/History", outputDirectory: "/Elsewhere")
        XCTAssertEqual(worker.openCount, 1)
        XCTAssertEqual(start.stringValue, "100", "same-item focus retains accepted dirty edits")

        worker.deferSave = true
        try button("Save new copy", in: controller.root).performClick(nil)
        XCTAssertNotNil(worker.observedSaveCancel)
        controller.present(artifact: artifact, historyRoot: "/History", outputDirectory: "/Elsewhere")
        controller.present(artifact: recordingArtifact(id: "another-recording"),
                           historyRoot: "/History", outputDirectory: "/Elsewhere")
        XCTAssertEqual(worker.openCount, 1, "busy same/different-item requests cannot reopen the session")
        XCTAssertNotNil(worker.observedSaveCancel, "same-item focus retains the independent cancel token")
        XCTAssertFalse(try button("Cancel export", in: controller.root).isHiddenOrHasHiddenAncestor)
        worker.completeSave(.success(.saved(path: "/Exports/recording-edit-recordin.mp4")))
        XCTAssertEqual(historyReloads, 1, "accepted save completion still publishes to History")
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("recording-edit-recordin.mp4") })
        XCTAssertFalse(controller.dirty)
    }

    func testDroppedFramesShowTheShippingHeaderWarningPerItem() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(droppedFrames: 1_234))
        let controller = RecordingEditorController(tokens: Tokens.variants["dark-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let warning = try field("Dropped frames warning", in: controller.root)
        XCTAssertEqual(warning.stringValue,
            "This source dropped 1,234 frames during capture. The original timing is preserved.")
        XCTAssertFalse(warning.isHiddenOrHasHiddenAncestor)
        let title = try field("Recording editor title", in: controller.root)
        let viewport = try XCTUnwrap(descendants(in: controller.root)
            .compactMap { $0 as? NSScrollView }
            .first { $0.accessibilityLabel() == "Recording preview viewport" })
        let warningFrame = warning.convert(warning.bounds, to: controller.root)
        XCTAssertGreaterThanOrEqual(warningFrame.minY, title.convert(title.bounds, to: controller.root).maxY)
        XCTAssertLessThanOrEqual(warningFrame.maxY, viewport.convert(viewport.bounds, to: controller.root).minY,
                                 "the warning sits between the header and the preview, like shipping")
        try render(controller.root, name: "recording-editor-dropped-frames-dark")

        worker.initial = try presentation(artifactID: "clean")
        controller.present(artifact: recordingArtifact(id: "clean"), historyRoot: "/History",
                           outputDirectory: "/Exports")
        XCTAssertEqual(worker.openCount, 2)
        XCTAssertTrue(warning.isHiddenOrHasHiddenAncestor, "a clean source shows no warning")
    }

    func testShowInFolderRevealsOnlyTheLastSuccessfulCopy() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        var revealed: [URL] = []
        controller.revealFiles = { revealed.append(contentsOf: $0) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let show = try button("Show in Folder", in: controller.root)
        XCTAssertTrue(show.isHidden, "shipping hides Show in Folder until a save succeeds")
        let filename = try field("Saved filename", in: controller.root)
        filename.stringValue = "clip"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: filename))
        worker.deferSave = true
        try button("Save new copy", in: controller.root).performClick(nil)
        XCTAssertEqual(worker.saves.last?.destination, "/Exports/clip.mp4")
        XCTAssertTrue(show.isHidden, "a running save hides the previous copy's action")
        XCTAssertFalse(try button("Cancel export", in: controller.root).isHidden)
        worker.completeSave(.success(.saved(path: "/Exports/clip.mp4")))
        XCTAssertFalse(show.isHidden)
        let format = try popup("Recording export format", in: controller.root)
        let saveAction = try button("Save new copy", in: controller.root)
        for size in [NSSize(width: 960, height: 600), NSSize(width: 760, height: 540)] {
            controller.window.setContentSize(size)
            XCTAssertLessThanOrEqual(show.frame.maxX, saveAction.frame.minX,
                                     "Show in Folder sits left of the save actions at \(size.width)")
            XCTAssertTrue(show.frame.minX >= format.frame.maxX || show.frame.minY >= format.frame.maxY,
                          "footer actions never cover the filename field at \(size.width)")
            XCTAssertTrue(show.superview!.bounds.contains(show.frame))
        }
        show.performClick(nil)
        XCTAssertEqual(revealed, [URL(fileURLWithPath: "/Exports/clip.mp4")])

        worker.saveResult = .failure(AppBridgeError.backend("disk full"))
        worker.deferSave = false
        filename.stringValue = "second"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                     object: filename))
        try button("Save new copy", in: controller.root).performClick(nil)
        XCTAssertTrue(show.isHidden, "a failed save never offers the stale copy")
    }

    func testExternalOpenCompletionWaitsForRecordingThumbnailsAndRefusesDirtySwitch() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        worker.deferOpen = true; worker.deferThumbnails = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker)
        defer { controller.window.orderOut(nil) }
        var results: [Bool] = []
        let original = recordingArtifact()
        controller.present(artifact: original, historyRoot: "/History", outputDirectory: "/Exports", completion: {
            results.append($0)
        })
        XCTAssertTrue(results.isEmpty)
        worker.completeOpen(.success(try presentation()))
        XCTAssertTrue(results.isEmpty, "next queued file cannot overtake thumbnail generation")
        worker.completeThumbnails(.success(fakeTimelineImage()))
        XCTAssertEqual(results, [true])

        let start = try field("Trim start milliseconds", in: controller.root)
        start.stringValue = "100"
        controller.controlTextDidChange(Notification(name: NSText.didChangeNotification, object: start))
        controller.present(artifact: original, historyRoot: "/History", outputDirectory: "/Elsewhere", completion: {
            results.append($0)
        })
        controller.present(artifact: recordingArtifact(id: "different"),
                           historyRoot: "/History", outputDirectory: "/Elsewhere", completion: {
            results.append($0)
        })
        XCTAssertEqual(results, [true, true, false])
        XCTAssertEqual(worker.openCount, 1)
        XCTAssertEqual(start.stringValue, "100", "refused switch must preserve staged recording input")
        XCTAssertEqual(controller.activeArtifactID, original.id)
    }

    func testNewOpenClearsPreviousFrameBeforeFailure() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation())
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { true })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        let image = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? NSImageView }.first)
        XCTAssertNotNil(image.image)

        worker.deferOpen = true
        controller.present(artifact: recordingArtifact(id: "another-recording"),
                           historyRoot: "/History", outputDirectory: "/Exports")
        XCTAssertNil(image.image, "a genuinely new open cannot display the previous recording frame")
        worker.completeOpen(.failure(AppBridgeError.backend("source missing")))
        XCTAssertNil(image.image)
        XCTAssertTrue(labels(in: controller.root).contains { $0.contains("source missing") })
    }

    func testBusyCloseQuitCancellationAndRenderedStates() throws {
        _ = NSApplication.shared
        for appearance in ["light", "dark"] {
            let worker = FakeRecordingEditorWorker(presentation: try presentation(
                hasSystemAudio: true, hasMicrophoneAudio: true))
            let controller = RecordingEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                                                       worker: worker, confirmDiscard: { false })
            defer { controller.window.orderOut(nil) }
            controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                               outputDirectory: "/Exports")
            try render(controller.root, name: "recording-editor-normal-\(appearance)")
            let systemVolume = try field("System audio volume percent", in: controller.root)
            let microphoneVolume = try field("Microphone volume percent", in: controller.root)
            systemVolume.stringValue = "25%"; microphoneVolume.stringValue = "175%"
            controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                         object: systemVolume))
            try render(controller.root, name: "recording-editor-audio-staged-\(appearance)")
            systemVolume.stringValue = "100"; microphoneVolume.stringValue = "100"
            controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                         object: systemVolume))
            let timeline = try XCTUnwrap(descendants(in: controller.root)
                .compactMap { $0 as? RecordingTrimTimeline }.first)
            timeline.nudge(edge: .start, direction: 1, page: true)
            let startHandle = try XCTUnwrap(descendants(in: timeline)
                .first { $0.accessibilityLabel() == "Recording trim start handle" })
            XCTAssertTrue(controller.window.makeFirstResponder(startHandle))
            try render(controller.root, name: "recording-editor-trim-staged-\(appearance)")
            timeline.nudge(edge: .start, direction: -1, page: true)
            let format = try popup("Recording export format", in: controller.root)
            format.selectItem(withTitle: ".gif"); _ = format.sendAction(format.action, to: format.target)
            try render(controller.root, name: "recording-editor-gif-audio-disabled-\(appearance)")
            format.selectItem(withTitle: ".mp4"); _ = format.sendAction(format.action, to: format.target)
            // As in shipping, GIF moved Preserve to Compress and MP4 keeps that
            // choice; restore Preserve so nothing remains staged before saving.
            let qualityMode = try popup("Save quality", in: controller.root)
            XCTAssertEqual(qualityMode.titleOfSelectedItem, "Compress")
            choose(qualityMode, "Preserve quality")
            let cropEnabled = try checkbox("Crop recording", in: controller.root)
            cropEnabled.state = .on; _ = cropEnabled.sendAction(cropEnabled.action,
                                                                 to: cropEnabled.target)
            let cropWidth = try field("Recording crop width", in: controller.root)
            let cropX = try field("Recording crop X", in: controller.root)
            let cropY = try field("Recording crop Y", in: controller.root)
            cropWidth.stringValue = "160"; _ = cropWidth.sendAction(cropWidth.action,
                                                                    to: cropWidth.target)
            cropX.stringValue = "20"; _ = cropX.sendAction(cropX.action, to: cropX.target)
            cropY.stringValue = "20"; _ = cropY.sendAction(cropY.action, to: cropY.target)
            let outputMode = try popup("Recording output size", in: controller.root)
            outputMode.selectItem(withTitle: "720p maximum")
            _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
            try render(controller.root, name: "recording-editor-crop-output-staged-\(appearance)")
            cropEnabled.state = .off; _ = cropEnabled.sendAction(cropEnabled.action,
                                                                  to: cropEnabled.target)
            outputMode.selectItem(at: 0)
            _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
            controller.window.setContentSize(NSSize(width: 760, height: 540))
            XCTAssertTrue(controller.root.subviews.allSatisfy {
                $0.isHidden || controller.root.bounds.intersects($0.frame)
            })
            try render(controller.root, name: "recording-editor-minimum-\(appearance)")
            outputMode.selectItem(withTitle: "Custom")
            _ = outputMode.sendAction(outputMode.action, to: outputMode.target)
            let outputWidth = try field("Recording output width", in: controller.root)
            let outputHeight = try field("Recording output height", in: controller.root)
            outputWidth.stringValue = "641"; outputHeight.stringValue = "359"
            controller.controlTextDidChange(Notification(name: NSText.didChangeNotification,
                                                         object: outputWidth))
            try render(controller.root, name: "recording-editor-custom-output-minimum-\(appearance)")
            outputMode.selectItem(at: 0)
            _ = outputMode.sendAction(outputMode.action, to: outputMode.target)

            worker.deferSave = true
            try button("Save new copy", in: controller.root).performClick(nil)
            // Like shipping, an export greys only its export row.
            XCTAssertTrue(systemVolume.isEnabled)
            XCTAssertTrue(try checkbox("System audio", in: controller.root).isEnabled)
            XCTAssertFalse(try field("Saved filename", in: controller.root).isEnabled)
            XCTAssertFalse(try button("Change…", in: controller.root).isEnabled)
            XCTAssertFalse(controller.windowShouldClose(controller.window))
            XCTAssertFalse(controller.prepareForTermination())
            let cancel = try button("Cancel export", in: controller.root)
            XCTAssertFalse(cancel.isHiddenOrHasHiddenAncestor); cancel.performClick(nil)
            worker.completeSave(.failure(AppBridgeError.backend("Export cancelled")))
            XCTAssertTrue(systemVolume.isEnabled)
            XCTAssertTrue(labels(in: controller.root).contains { $0.contains("Export cancelled") })
            try render(controller.root, name: "recording-editor-error-\(appearance)")

            let loadingWorker = FakeRecordingEditorWorker(presentation: try presentation(
                hasSystemAudio: true, hasMicrophoneAudio: true))
            loadingWorker.deferThumbnails = true
            let loadingController = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: loadingWorker,
                confirmDiscard: { false })
            defer { loadingController.window.orderOut(nil) }
            loadingController.present(artifact: recordingArtifact(), historyRoot: "/History",
                                      outputDirectory: "/Exports")
            try render(loadingController.root,
                       name: "recording-editor-thumbnails-loading-\(appearance)")

            let failedWorker = FakeRecordingEditorWorker(presentation: try presentation(
                hasSystemAudio: true, hasMicrophoneAudio: true))
            failedWorker.thumbnailResult = .failure(AppBridgeError.backend("sprite unavailable"))
            let failedController = RecordingEditorController(
                tokens: Tokens.variants["\(appearance)-mustard"]!, worker: failedWorker,
                confirmDiscard: { false })
            defer { failedController.window.orderOut(nil) }
            failedController.present(artifact: recordingArtifact(), historyRoot: "/History",
                                     outputDirectory: "/Exports")
            failedController.window.setContentSize(NSSize(width: 760, height: 540))
            try render(failedController.root,
                       name: "recording-editor-thumbnails-error-minimum-\(appearance)")
        }
    }

    func testGraphicalCropRenderedSourceLoadingErrorAndAcceptedStates() throws {
        _ = NSApplication.shared
        let crop = NativeRecordingCropRect(x: 40, y: 20, width: 160, height: 90)
        func renderSizes(_ controller: RecordingEditorController, _ name: String) throws {
            for (suffix, size) in [("normal", NSSize(width: 960, height: 760)),
                                   ("minimum", NSSize(width: 760, height: 540))] {
                controller.window.setContentSize(size)
                try render(controller.root, name: "recording-editor-crop-\(name)-\(suffix)")
            }
        }
        for appearance in ["light", "dark"] {
            let activeWorker = FakeRecordingEditorWorker(presentation: try presentation(
                position: 400, crop: crop))
            activeWorker.sourceResult = .success(RecordingSourceImage(positionMilliseconds: 400,
                image: try solidImage(width: 320, height: 180,
                                      red: 48, green: 92, blue: 164)))
            let active = RecordingEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                                                   worker: activeWorker, confirmDiscard: { false })
            defer { active.window.orderOut(nil) }
            active.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
            try button("Adjust crop", in: active.root).performClick(nil)
            try renderSizes(active, "source-\(appearance)")

            let loadingWorker = FakeRecordingEditorWorker(presentation: try presentation(
                position: 400, crop: crop)); loadingWorker.deferSource = true
            let loading = RecordingEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: loadingWorker, confirmDiscard: { false })
            defer { loading.window.orderOut(nil) }
            loading.present(artifact: recordingArtifact(), historyRoot: "/History",
                            outputDirectory: "/Exports")
            try button("Adjust crop", in: loading.root).performClick(nil)
            try renderSizes(loading, "loading-\(appearance)")

            let errorWorker = FakeRecordingEditorWorker(presentation: try presentation(
                position: 400, crop: crop))
            errorWorker.sourceResult = .failure(AppBridgeError.backend("Full-source frame unavailable"))
            let failed = RecordingEditorController(tokens: Tokens.variants["\(appearance)-mustard"]!,
                worker: errorWorker, confirmDiscard: { false })
            defer { failed.window.orderOut(nil) }
            failed.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
            try button("Adjust crop", in: failed.root).performClick(nil)
            try renderSizes(failed, "error-\(appearance)")

            let overlay = try XCTUnwrap(descendants(in: active.root)
                .compactMap { $0 as? RecordingCropOverlay }.first)
            let lock = try checkbox("Lock recording crop aspect ratio", in: active.root)
            lock.state = .off; _ = lock.sendAction(lock.action, to: lock.target)
            overlay.nudge(.east, deltaX: 20, deltaY: 0)
            activeWorker.requestResult = .success(try presentation(position: 400, revision: 1,
                crop: NativeRecordingCropRect(x: 40, y: 20, width: 180, height: 90)))
            active.applyPendingEdits()
            try renderSizes(active, "accepted-\(appearance)")
        }
    }

    func testRealBridgeSeekTrimMp4GifCollisionAndImmutableOriginal() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let sourceBefore = try Data(contentsOf: fixture.source)
        let opened = try NativeRecordingEditorSession.open(historyRoot: fixture.history.path,
                                                            artifactID: fixture.id, tools: tools)
        let session = opened.0
        XCTAssertEqual(opened.1.snapshot.positionMilliseconds, 0)
        let sought = try session.request(["operation": "seek", "position_ms": 700])
        XCTAssertEqual(sought.snapshot.positionMilliseconds, 700)
        var edit = sought.snapshot.edit
        edit["trim_start_ms"] = 200; edit["trim_end_ms"] = 1_200
        var mp4 = sought.snapshot.export; mp4["format"] = "mp4"; mp4["quality"] = "standard"
        mp4["max_size_bytes"] = NSNull()
        let accepted = try session.request(["operation": "update_preview", "edit": edit,
                                            "export": mp4])
        XCTAssertEqual((accepted.snapshot.edit["trim_start_ms"] as? NSNumber)?.uint64Value, 200)
        let mp4Path = fixture.root.appendingPathComponent("trimmed.mp4").path
        let mp4Cancel = try XCTUnwrap(NativeRecordingEditorCancel())
        XCTAssertEqual(try session.save(destination: mp4Path, export: mp4,
                                        cancel: mp4Cancel, progress: { _ in }),
                       .saved(path: mp4Path))
        XCTAssertThrowsError(try session.save(destination: mp4Path, export: mp4,
                                               cancel: try XCTUnwrap(NativeRecordingEditorCancel()),
                                               progress: { _ in }))
        var gif = mp4; gif["format"] = "gif"
        _ = try session.request(["operation": "update_preview", "edit": edit, "export": gif])
        let gifPath = fixture.root.appendingPathComponent("trimmed.gif").path
        _ = try session.save(destination: gifPath, export: gif,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertTrue(FileManager.default.fileExists(atPath: gifPath))
        XCTAssertEqual(try Data(contentsOf: fixture.source), sourceBefore,
                       "every edit/export keeps the original byte-identical")
    }

    func testRealBridgeGifFrameRateExportsDistinctCadenceAndImmutableSource() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let sourceBefore = try Data(contentsOf: fixture.source)
        let opened = try NativeRecordingEditorSession.open(historyRoot: fixture.history.path,
                                                            artifactID: fixture.id, tools: tools)
        let session = opened.0
        var edit = opened.1.snapshot.edit
        // The 12 FPS fixture's third and twenty-first frame boundaries give a
        // nonzero 1.5-second trim with deterministic output cadence.
        edit["trim_start_ms"] = 250; edit["trim_end_ms"] = 1_750
        var export = opened.1.snapshot.export
        export["format"] = "gif"; export["quality"] = "preserve"
        export["max_size_bytes"] = NSNull(); export["frames_per_second"] = 8
        let eightAccepted = try session.request(["operation": "update_preview", "edit": edit,
                                                 "export": export])
        XCTAssertEqual((eightAccepted.snapshot.export["frames_per_second"] as? NSNumber)?.uint16Value, 8)
        let eightPath = fixture.root.appendingPathComponent("eight-fps.gif")
        _ = try session.save(destination: eightPath.path, export: export,
            cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })

        export["frames_per_second"] = 24
        let twentyFourAccepted = try session.request([
            "operation": "update_preview", "edit": edit, "export": export,
        ])
        XCTAssertEqual((twentyFourAccepted.snapshot.export["frames_per_second"] as? NSNumber)?.uint16Value,
                       24)
        let twentyFourPath = fixture.root.appendingPathComponent("twenty-four-fps.gif")
        _ = try session.save(destination: twentyFourPath.path, export: export,
            cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })

        XCTAssertEqual(try videoFrameCount(eightPath, tools: tools), 12,
                       "1.5 seconds at 8 FPS exports twelve frames")
        XCTAssertEqual(try videoFrameCount(twentyFourPath, tools: tools), 36,
                       "the same accepted trim at 24 FPS exports thirty-six frames")
        XCTAssertEqual(try videoDimensions(eightPath, tools: tools),
                       try videoDimensions(twentyFourPath, tools: tools))

        export["frames_per_second"] = 15; export["gif_max_colors"] = 64
        let tinyAccepted = try session.request([
            "operation": "update_preview", "edit": edit, "export": export,
        ])
        XCTAssertEqual((tinyAccepted.snapshot.export["gif_max_colors"] as? NSNumber)?.intValue, 64)
        let tinyPath = fixture.root.appendingPathComponent("tiny-palette.gif")
        _ = try session.save(destination: tinyPath.path, export: export,
            cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })

        export["gif_max_colors"] = 256
        let highAccepted = try session.request([
            "operation": "update_preview", "edit": edit, "export": export,
        ])
        XCTAssertEqual((highAccepted.snapshot.export["gif_max_colors"] as? NSNumber)?.intValue,
                       256)
        let highPath = fixture.root.appendingPathComponent("high-palette.gif")
        _ = try session.save(destination: highPath.path, export: export,
            cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })

        let tinyPreviewColors = try uniqueColorCount(tinyAccepted.image)
        let highPreviewColors = try uniqueColorCount(highAccepted.image)
        XCTAssertGreaterThan(tinyPreviewColors, 256,
                             "the retained edit preview uses a genuinely high-color frame")
        XCTAssertEqual(highPreviewColors, tinyPreviewColors)
        XCTAssertEqual(try pixels(tinyAccepted.image), try pixels(highAccepted.image),
                       "palette changes accepted export identity, not edit-preview pixels")
        let tinyOutputColors = try uniqueRGBColorCount(tinyPath, tools: tools,
                                                       width: 160, height: 90)
        let highOutputColors = try uniqueRGBColorCount(highPath, tools: tools,
                                                       width: 160, height: 90)
        XCTAssertLessThanOrEqual(tinyOutputColors, 64)
        XCTAssertGreaterThan(highOutputColors, tinyOutputColors,
                             "saved high-color GIF retains more colors than Tiny")
        XCTAssertEqual(try Data(contentsOf: fixture.source), sourceBefore,
                       "cadence and palette previews/exports keep the source byte-identical")
    }

    func testRealBridgeMaximumSizeRetryCancellationAndUnattainableDoNotMutatePreview() throws {
        let tools = try NativeMediaTools.locate()
        let retryFixture = try makeBudgetRecordingFixture(tools: tools, duration: "0.8")
        defer { try? FileManager.default.removeItem(at: retryFixture.root) }
        let sourceBefore = try Data(contentsOf: retryFixture.source)
        let opened = try NativeRecordingEditorSession.open(historyRoot: retryFixture.history.path,
                                                            artifactID: retryFixture.id, tools: tools)
        let session = opened.0
        var export = opened.1.snapshot.saveExport
        export["quality"] = "preserve"; export["max_size_bytes"] = 100_000
        let mp4Accepted = try session.request(["operation": "update_preview",
                                               "edit": opened.1.snapshot.edit,
                                               "export": export])
        let mp4Path = retryFixture.root.appendingPathComponent("capped.mp4")
        _ = try session.save(destination: mp4Path.path, export: mp4Accepted.snapshot.saveExport,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertLessThanOrEqual(try Data(contentsOf: mp4Path).count, 100_000)
        XCTAssertEqual(mp4Accepted.image.width, 640)
        XCTAssertEqual(mp4Accepted.image.height, 360)

        var widthEdit = opened.1.snapshot.edit
        widthEdit["output_width"] = 320; widthEdit["output_height"] = 180
        var widthExport = opened.1.snapshot.saveExport
        widthExport["format"] = "gif"; widthExport["quality"] = "preserve"
        widthExport["max_size_bytes"] = NSNull(); widthExport["frames_per_second"] = 15
        let widthAccepted = try session.request(["operation": "update_preview", "edit": widthEdit,
                                                 "export": widthExport])
        XCTAssertEqual(widthAccepted.image.width, 320)
        XCTAssertEqual(widthAccepted.image.height, 180)
        let widthPath = retryFixture.root.appendingPathComponent("maximum-width.gif")
        _ = try session.save(destination: widthPath.path, export: widthAccepted.snapshot.saveExport,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertEqual(try videoDimensions(widthPath, tools: tools),
                       NativeRecordingDimensions(width: 320, height: 180),
                       "accepted GIF maximum-width dimensions reach the encoded output")

        export["format"] = "gif"; export["frames_per_second"] = 30
        let accepted = try session.request(["operation": "update_preview",
                                            "edit": opened.1.snapshot.edit,
                                            "export": export])
        XCTAssertEqual((accepted.snapshot.saveExport["max_size_bytes"] as? NSNumber)?.uint64Value,
                       100_000)
        XCTAssertTrue(accepted.snapshot.export["max_size_bytes"] is NSNull)
        XCTAssertEqual(accepted.image.width, 640)
        XCTAssertEqual(accepted.image.height, 360)
        let acceptedPixels = try pixels(accepted.image)

        let destination = retryFixture.root.appendingPathComponent("retry.gif")
        _ = try session.save(destination: destination.path, export: accepted.snapshot.saveExport,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertLessThanOrEqual(try Data(contentsOf: destination).count, 100_000)
        XCTAssertEqual(try videoDimensions(destination, tools: tools),
                       NativeRecordingDimensions(width: 320, height: 180),
                       "the deterministic GIF budget uses a smaller retry")
        let afterSave = try session.request(["operation": "snapshot"])
        XCTAssertEqual(afterSave.image.width, 640)
        XCTAssertEqual(afterSave.image.height, 360)
        XCTAssertEqual(try pixels(afterSave.image), acceptedPixels,
                       "Save retries never replace the accepted budget-free preview")
        XCTAssertEqual(try Data(contentsOf: retryFixture.source), sourceBefore)

        let failureFixture = try makeBudgetRecordingFixture(tools: tools, duration: "4")
        defer { try? FileManager.default.removeItem(at: failureFixture.root) }
        let failureOpened = try NativeRecordingEditorSession.open(
            historyRoot: failureFixture.history.path, artifactID: failureFixture.id, tools: tools)
        let failureSession = failureOpened.0
        var failureExport = failureOpened.1.snapshot.saveExport
        failureExport["format"] = "gif"; failureExport["quality"] = "preserve"
        failureExport["max_size_bytes"] = 100_000; failureExport["frames_per_second"] = 30
        let failureAccepted = try failureSession.request([
            "operation": "update_preview", "edit": failureOpened.1.snapshot.edit,
            "export": failureExport,
        ])
        let failurePixels = try pixels(failureAccepted.image)
        let historyCount = try FileManager.default.contentsOfDirectory(
            at: failureFixture.history, includingPropertiesForKeys: nil).count

        let cancelledPath = failureFixture.root.appendingPathComponent("cancelled.gif")
        let cancelled = try XCTUnwrap(NativeRecordingEditorCancel())
        let encodingStarted = expectation(description: "capped export started")
        encodingStarted.assertForOverFulfill = false
        let cancellationFinished = expectation(description: "capped export cancelled")
        let cancellationError = RecordingTestErrorBox()
        DispatchQueue.global(qos: .userInitiated).async {
            do {
                _ = try failureSession.save(destination: cancelledPath.path,
                    export: failureAccepted.snapshot.saveExport, cancel: cancelled,
                    progress: { progress in
                        if progress.completedPerMille > 0 { encodingStarted.fulfill() }
                    })
            } catch {
                cancellationError.set(error)
            }
            cancellationFinished.fulfill()
        }
        wait(for: [encodingStarted], timeout: 5)
        cancelled.cancel()
        wait(for: [cancellationFinished], timeout: 10)
        XCTAssertTrue(try XCTUnwrap(cancellationError.value).localizedDescription
            .localizedCaseInsensitiveContains("cancel"))
        XCTAssertFalse(FileManager.default.fileExists(atPath: cancelledPath.path))

        let unattainablePath = failureFixture.root.appendingPathComponent("unattainable.gif")
        XCTAssertThrowsError(try failureSession.save(destination: unattainablePath.path,
            export: failureAccepted.snapshot.saveExport,
            cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })) { error in
            XCTAssertTrue(error.localizedDescription.contains("maximum file size cannot be reached"))
        }
        XCTAssertFalse(FileManager.default.fileExists(atPath: unattainablePath.path))
        XCTAssertEqual(try FileManager.default.contentsOfDirectory(
            at: failureFixture.history, includingPropertiesForKeys: nil).count, historyCount)
        let afterFailures = try failureSession.request(["operation": "snapshot"])
        XCTAssertEqual(try pixels(afterFailures.image), failurePixels)
        XCTAssertEqual(afterFailures.snapshot.revision, failureAccepted.snapshot.revision)
    }

    func testRealBridgeSourceFrameIsFullSourceAtAcceptedPositionAndImmutable() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeCropRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let sourceBefore = try Data(contentsOf: fixture.source)
        var retainedImage: CGImage?
        do {
            let opened = try NativeRecordingEditorSession.open(historyRoot: fixture.history.path,
                                                                artifactID: fixture.id, tools: tools)
            let session = opened.0
            let sought = try session.request(["operation": "seek", "position_ms": 733])
            var edit = sought.snapshot.edit
            edit["trim_start_ms"] = 211; edit["trim_end_ms"] = 1_289
            edit["crop"] = ["x": 60, "y": 24, "width": 80, "height": 48]
            edit["output_width"] = 40; edit["output_height"] = 24
            var export = sought.snapshot.export
            export["format"] = "gif"; export["quality"] = "standard"
            let accepted = try session.request(["operation": "update_preview", "edit": edit,
                                                "export": export])
            XCTAssertEqual(accepted.image.width, 40); XCTAssertEqual(accepted.image.height, 24)
            let before = try session.request(["operation": "snapshot"]).snapshot
            let source = try session.sourceFrame(cancel: try XCTUnwrap(NativeRecordingEditorCancel()))
            XCTAssertEqual(source.positionMilliseconds, 733)
            XCTAssertEqual(source.image.width, 160); XCTAssertEqual(source.image.height, 96)
            XCTAssertEqual(try pixels(source.image).count, 160 * 96 * 4)
            retainedImage = source.image

            let cancelled = try XCTUnwrap(NativeRecordingEditorCancel()); cancelled.cancel()
            XCTAssertThrowsError(try session.sourceFrame(cancel: cancelled))
            let after = try session.request(["operation": "snapshot"]).snapshot
            XCTAssertEqual(after.revision, before.revision)
            XCTAssertEqual(after.positionMilliseconds, before.positionMilliseconds)
            XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.edit, options: [.sortedKeys]),
                           try JSONSerialization.data(withJSONObject: before.edit, options: [.sortedKeys]))
            XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.export, options: [.sortedKeys]),
                           try JSONSerialization.data(withJSONObject: before.export, options: [.sortedKeys]))
        }
        let retained = try XCTUnwrap(retainedImage)
        XCTAssertEqual(try pixels(retained).count, 160 * 96 * 4,
                       "source-frame pixels outlive their frame owner and editor session")
        XCTAssertEqual(try Data(contentsOf: fixture.source), sourceBefore,
                       "source preview leaves the recording byte-identical")
    }

    func testRealBridgeThumbnailOwnerOutlivesSessionWithoutSnapshotMutation() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        var retainedImage: CGImage?
        do {
            let opened = try NativeRecordingEditorSession.open(historyRoot: fixture.history.path,
                                                                artifactID: fixture.id, tools: tools)
            let session = opened.0
            let before = try session.request(["operation": "snapshot"]).snapshot
            let owner = try session.thumbnails(cancel: try XCTUnwrap(NativeRecordingEditorCancel()))
            XCTAssertEqual(owner.frameCount, 12)
            XCTAssertEqual(owner.frameWidth, 160); XCTAssertEqual(owner.frameHeight, 90)
            XCTAssertEqual(owner.spriteWidth, 1_920); XCTAssertEqual(owner.spriteHeight, 90)
            retainedImage = try owner.image()
            let after = try session.request(["operation": "snapshot"]).snapshot
            XCTAssertEqual(after.revision, before.revision)
            XCTAssertEqual(after.positionMilliseconds, before.positionMilliseconds)
            XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.edit, options: [.sortedKeys]),
                           try JSONSerialization.data(withJSONObject: before.edit, options: [.sortedKeys]))
            XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.export, options: [.sortedKeys]),
                           try JSONSerialization.data(withJSONObject: before.export, options: [.sortedKeys]))
        }
        let image = try XCTUnwrap(retainedImage)
        XCTAssertEqual(image.width, 1_920); XCTAssertEqual(image.height, 90)
        XCTAssertEqual(CFDataGetLength(try XCTUnwrap(image.dataProvider?.data)), 1_920 * 90 * 4,
                       "the retained pixel provider remains readable after session and owner release")
    }

    func testRealBridgeSilentPlaybackMotionCancellationAndImmutableAcceptedState() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let sourceBefore = try Data(contentsOf: fixture.source)
        var retainedImage: CGImage?
        do {
            let opened = try NativeRecordingEditorSession.open(historyRoot: fixture.history.path,
                                                                artifactID: fixture.id, tools: tools)
            let session = opened.0
            var edit = opened.1.snapshot.edit
            edit["trim_start_ms"] = 200; edit["trim_end_ms"] = 800
            edit["crop"] = ["x": 20, "y": 10, "width": 120, "height": 60]
            edit["output_width"] = 80; edit["output_height"] = 40
            var export = opened.1.snapshot.export
            export["format"] = "gif"
            let accepted = try session.request(["operation": "update_preview", "edit": edit,
                                                "export": export])
            let before = try session.request(["operation": "snapshot"]).snapshot
            let cancel = try XCTUnwrap(NativeRecordingEditorCancel())
            let playback = try session.playback(positionMilliseconds: 800, soundEnabled: false,
                                                cancel: cancel)
            XCTAssertEqual(playback.metadata.startPositionMilliseconds, 200,
                           "trim end normalizes to accepted trim start")
            XCTAssertEqual(playback.metadata.width, 80); XCTAssertEqual(playback.metadata.height, 40)
            XCTAssertLessThanOrEqual(playback.metadata.framesPerSecond, 30)
            let first = try XCTUnwrap(playback.nextFrame())
            var later = try XCTUnwrap(playback.nextFrame())
            while later.positionMilliseconds == first.positionMilliseconds {
                later = try XCTUnwrap(playback.nextFrame())
            }
            XCTAssertNotEqual(try pixels(first.image), try pixels(later.image),
                              "persistent playback presents temporal motion frames")
            retainedImage = later.image
            while try playback.nextFrame() != nil {}
            XCTAssertNil(try playback.nextFrame(), "EOF remains deterministic")
            XCTAssertFalse(cancel.isCancelled, "natural EOF does not cancel the caller token")

            let after = try session.request(["operation": "snapshot"]).snapshot
            XCTAssertEqual(after.revision, before.revision)
            XCTAssertEqual(after.positionMilliseconds, before.positionMilliseconds)
            XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.edit, options: [.sortedKeys]),
                           try JSONSerialization.data(withJSONObject: before.edit, options: [.sortedKeys]))
            XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.export, options: [.sortedKeys]),
                           try JSONSerialization.data(withJSONObject: before.export, options: [.sortedKeys]))
            XCTAssertEqual(accepted.snapshot.revision, before.revision)

            let soundCancel = try XCTUnwrap(NativeRecordingEditorCancel())
            let soundPlayback = try session.playback(positionMilliseconds: 200,
                                                      soundEnabled: true, cancel: soundCancel)
            XCTAssertFalse(soundPlayback.metadata.audioEnabled,
                           "Sound-selected media without a track does not open an audio device")
            XCTAssertNotNil(try soundPlayback.nextFrame())
            while try soundPlayback.nextFrame() != nil {}

            let cancelled = try XCTUnwrap(NativeRecordingEditorCancel())
            let cancelledPlayback = try session.playback(positionMilliseconds: 200,
                                                          soundEnabled: false, cancel: cancelled)
            cancelled.cancel()
            XCTAssertThrowsError(try cancelledPlayback.nextFrame())
        }
        XCTAssertEqual(try XCTUnwrap(retainedImage).width, 80)
        XCTAssertEqual(try pixels(try XCTUnwrap(retainedImage)).count, 80 * 40 * 4,
                       "retained playback frame remains readable after stream/session release")
        XCTAssertEqual(try Data(contentsOf: fixture.source), sourceBefore,
                       "playback keeps the original recording byte-identical")
    }

    func testRealWorkerLoopsAsymmetricTrimThenDisablesAndCancelsWithoutMutation() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let sourceBefore = try Data(contentsOf: fixture.source)
        let worker = RecordingEditorWorker()
        defer { worker.close(); RecordingEditorWorker.flush() }

        let openedExpectation = expectation(description: "open recording worker")
        var openedResult: Result<RecordingEditorPresentation, Error>?
        worker.open(historyRoot: fixture.history.path, artifactID: fixture.id) {
            openedResult = $0; openedExpectation.fulfill()
        }
        wait(for: [openedExpectation], timeout: 10)
        let opened = try XCTUnwrap(openedResult).get()
        var edit = opened.snapshot.edit
        edit["trim_start_ms"] = 233; edit["trim_end_ms"] = 977
        let acceptedExpectation = expectation(description: "accept asymmetric trim")
        var acceptedResult: Result<RecordingEditorPresentation, Error>?
        worker.request(["operation": "update_preview", "edit": edit,
                        "export": opened.snapshot.export]) {
            acceptedResult = $0; acceptedExpectation.fulfill()
        }
        wait(for: [acceptedExpectation], timeout: 10)
        let accepted = try XCTUnwrap(acceptedResult).get()

        let finishLoop = expectation(description: "loop finishes after disable")
        let loop = RecordingPlaybackLoopControl(enabled: true)
        let loopCancel = try XCTUnwrap(NativeRecordingEditorCancel())
        var firstPositions: [UInt64] = []
        var firstStartedCount = 0
        var firstAudioEnabled: Bool?
        var firstResult: Result<RecordingPlaybackCompletion, Error>?
        worker.playback(positionMilliseconds: 701, loopStartMilliseconds: 233,
            soundEnabled: true, loop: loop, cancel: loopCancel,
            started: { metadata in
                firstStartedCount += 1; firstAudioEnabled = metadata.audioEnabled
            }, frame: { value in
                if let previous = firstPositions.last, value.positionMilliseconds < previous {
                    loop.isEnabled = false
                }
                firstPositions.append(value.positionMilliseconds)
            }, completion: {
                firstResult = $0; finishLoop.fulfill()
            })
        wait(for: [finishLoop], timeout: 10)
        XCTAssertEqual(try XCTUnwrap(firstResult).get(), .eof)
        XCTAssertEqual(firstStartedCount, 1,
                       "loop laps share one playback stream without queued metadata callbacks")
        XCTAssertEqual(firstAudioEnabled, false,
                       "a Sound-selected no-track loop plays without a device")
        XCTAssertTrue(firstPositions.allSatisfy { (233..<977).contains($0) },
                      "all presented positions remain inside the accepted half-open trim")
        XCTAssertTrue(zip(firstPositions, firstPositions.dropFirst()).contains { pair in
            pair.0 > pair.1
        },
                      "the gapless loop wraps to the asymmetric source-relative trim start")
        XCTAssertFalse(loopCancel.isCancelled)

        let cancelLoop = expectation(description: "loop cancellation finishes")
        let secondLoop = RecordingPlaybackLoopControl(enabled: true)
        let secondCancel = try XCTUnwrap(NativeRecordingEditorCancel())
        var secondPositions: [UInt64] = []
        var secondResult: Result<RecordingPlaybackCompletion, Error>?
        worker.playback(positionMilliseconds: 701, loopStartMilliseconds: 233,
            soundEnabled: false, loop: secondLoop, cancel: secondCancel,
            started: { _ in }, frame: { value in
                if let previous = secondPositions.last, value.positionMilliseconds < previous {
                    secondCancel.cancel()
                }
                secondPositions.append(value.positionMilliseconds)
            }, completion: {
                secondResult = $0; cancelLoop.fulfill()
            })
        wait(for: [cancelLoop], timeout: 10)
        XCTAssertEqual(try XCTUnwrap(secondResult).get(), .cancelled)
        XCTAssertTrue(secondPositions.allSatisfy { (233..<977).contains($0) })
        XCTAssertTrue(zip(secondPositions, secondPositions.dropFirst()).contains { pair in
            pair.0 > pair.1
        })

        let snapshotExpectation = expectation(description: "read immutable snapshot")
        var snapshotResult: Result<RecordingEditorPresentation, Error>?
        worker.request(["operation": "snapshot"]) {
            snapshotResult = $0; snapshotExpectation.fulfill()
        }
        wait(for: [snapshotExpectation], timeout: 10)
        let after = try XCTUnwrap(snapshotResult).get().snapshot
        XCTAssertEqual(after.revision, accepted.snapshot.revision)
        XCTAssertEqual(after.positionMilliseconds, accepted.snapshot.positionMilliseconds)
        XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.edit, options: [.sortedKeys]),
                       try JSONSerialization.data(withJSONObject: accepted.snapshot.edit,
                                                  options: [.sortedKeys]))
        XCTAssertEqual(try JSONSerialization.data(withJSONObject: after.export, options: [.sortedKeys]),
                       try JSONSerialization.data(withJSONObject: accepted.snapshot.export,
                                                  options: [.sortedKeys]))
        XCTAssertEqual(try Data(contentsOf: fixture.source), sourceBefore,
                       "looped playback keeps the source byte-identical")
    }

    func testRealBridgeCropOutputDimensionsContentAndImmutableOriginal() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeCropRecordingFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let sourceBefore = try Data(contentsOf: fixture.source)
        let opened = try NativeRecordingEditorSession.open(historyRoot: fixture.history.path,
                                                            artifactID: fixture.id, tools: tools)
        let session = opened.0
        var edit = opened.1.snapshot.edit
        edit["crop"] = ["x": 60, "y": 24, "width": 80, "height": 48]
        edit["output_width"] = 40; edit["output_height"] = 24
        var export = opened.1.snapshot.export
        export["quality"] = "standard"; export["max_size_bytes"] = NSNull()
        let accepted = try session.request(["operation": "update_preview", "edit": edit,
                                            "export": export])
        let acceptedCrop = try XCTUnwrap(accepted.snapshot.edit["crop"] as? [String: Any])
        XCTAssertEqual((acceptedCrop["x"] as? NSNumber)?.uint32Value, 60)
        XCTAssertEqual((acceptedCrop["y"] as? NSNumber)?.uint32Value, 24)
        XCTAssertEqual((accepted.snapshot.edit["output_width"] as? NSNumber)?.uint32Value, 40)
        XCTAssertEqual((accepted.snapshot.edit["output_height"] as? NSNumber)?.uint32Value, 24)

        let path = fixture.root.appendingPathComponent("cropped.mp4")
        _ = try session.save(destination: path.path, export: export,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertEqual(try videoDimensions(path, tools: tools),
                       NativeRecordingDimensions(width: 40, height: 24))
        XCTAssertEqual(try historyDimensions(for: path.path, history: fixture.history),
                       NativeRecordingDimensions(width: 40, height: 24))
        let pixels = try decodedRGB(path, tools: tools, width: 40, height: 24)
        let green = rgb(pixels, width: 40, x: 3, y: 3)
        XCTAssertGreaterThan(green.1, green.0 + 30)
        XCTAssertGreaterThan(green.1, green.2 + 30,
                             "the nonzero crop origin keeps the green crop corner")
        let blue = rgb(pixels, width: 40, x: 25, y: 14)
        XCTAssertGreaterThan(blue.2, blue.0 + 30)
        XCTAssertGreaterThan(blue.2, blue.1 + 30,
                             "the scaled export retains the crop's blue interior marker")
        XCTAssertEqual(try Data(contentsOf: fixture.source), sourceBefore,
                       "crop and output-size export keeps the original byte-identical")
    }

    func testRealBridgeIndependentAudioGainMuteMonoHistoryAndImmutableOriginal() throws {
        let tools = try NativeMediaTools.locate()
        let fixture = try makeIndependentAudioFixture(tools: tools)
        defer { try? FileManager.default.removeItem(at: fixture.root) }
        let sourceBefore = try Data(contentsOf: fixture.source)
        let opened = try NativeRecordingEditorSession.open(historyRoot: fixture.history.path,
                                                            artifactID: fixture.id, tools: tools)
        let session = opened.0
        XCTAssertTrue(opened.1.snapshot.hasSystemAudio)
        XCTAssertTrue(opened.1.snapshot.hasMicrophoneAudio)
        var export = opened.1.snapshot.export
        export["quality"] = "standard"; export["max_size_bytes"] = NSNull()

        var gainEdit = opened.1.snapshot.edit
        gainEdit["trim_start_ms"] = 100; gainEdit["trim_end_ms"] = 1_900
        var gainAudio = try XCTUnwrap(gainEdit["audio"] as? [String: Any])
        gainAudio["system_volume"] = Float(0.1234); gainAudio["microphone_volume"] = Float(0.333)
        gainEdit["audio"] = gainAudio
        let gain = try session.request(["operation": "update_preview", "edit": gainEdit,
                                        "export": export])
        XCTAssertTrue(gain.snapshot.hasSystemAudio); XCTAssertTrue(gain.snapshot.hasMicrophoneAudio)
        let acceptedGain = try XCTUnwrap(gain.snapshot.edit["audio"] as? [String: Any])
        XCTAssertEqual((acceptedGain["system_volume"] as? NSNumber)?.floatValue, Float(0.1234))
        XCTAssertEqual((acceptedGain["microphone_volume"] as? NSNumber)?.floatValue, Float(0.333))
        let gainPath = fixture.root.appendingPathComponent("gain.mp4")
        _ = try session.save(destination: gainPath.path, export: export,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertEqual(try audioChannelCount(gainPath, tools: tools), 2)
        try assertTones(gainPath, tools: tools, channels: 2,
                        expected: [[0.01234, 0.02664], [0.00617, 0.02664]])

        var systemEdit = gain.snapshot.edit
        var systemAudio = try XCTUnwrap(systemEdit["audio"] as? [String: Any])
        systemAudio["system_volume"] = Float(0.29)
        systemAudio["mute_microphone"] = true; systemEdit["audio"] = systemAudio
        let system = try session.request(["operation": "update_preview", "edit": systemEdit,
                                          "export": export])
        let acceptedSystem = try XCTUnwrap(system.snapshot.edit["audio"] as? [String: Any])
        XCTAssertEqual((acceptedSystem["system_volume"] as? NSNumber)?.floatValue, Float(0.29))
        let systemPath = fixture.root.appendingPathComponent("system-only.mp4")
        _ = try session.save(destination: systemPath.path, export: export,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertEqual(try audioChannelCount(systemPath, tools: tools), 2)
        try assertTones(systemPath, tools: tools, channels: 2,
                        expected: [[0.029, 0], [0.0145, 0]])

        var microphoneEdit = system.snapshot.edit
        var microphoneAudio = try XCTUnwrap(microphoneEdit["audio"] as? [String: Any])
        microphoneAudio["mute_system_audio"] = true
        microphoneAudio["mute_microphone"] = false
        microphoneAudio["mono_output"] = true
        microphoneEdit["audio"] = microphoneAudio
        _ = try session.request(["operation": "update_preview", "edit": microphoneEdit,
                                 "export": export])
        let microphonePath = fixture.root.appendingPathComponent("microphone-mono.mp4")
        _ = try session.save(destination: microphonePath.path, export: export,
                             cancel: try XCTUnwrap(NativeRecordingEditorCancel()), progress: { _ in })
        XCTAssertEqual(try audioChannelCount(microphonePath, tools: tools), 1)
        try assertTones(microphonePath, tools: tools, channels: 1,
                        expected: [[0, 0.02664 * sqrt(2.0)]])

        XCTAssertEqual(try historyAudioIdentity(for: systemPath.path, history: fixture.history),
                       AudioIdentity(system: true, microphone: false))
        XCTAssertEqual(try historyAudioIdentity(for: microphonePath.path, history: fixture.history),
                       AudioIdentity(system: false, microphone: true))
        XCTAssertEqual(try Data(contentsOf: fixture.source), sourceBefore,
                       "audio exports keep the original byte-identical")
    }

    func testKeyViewLoopFollowsTheShippingEditorOrder() throws {
        _ = NSApplication.shared
        let worker = FakeRecordingEditorWorker(presentation: try presentation(position: 0, revision: 1))
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!, worker: worker)
        defer { controller.window.orderOut(nil) }
        controller.window.setContentSize(NSSize(width: 960, height: 560))
        let initial = try XCTUnwrap(controller.window.initialFirstResponder)
        XCTAssertEqual(initial.accessibilityLabel(), "Play recording preview", "Play starts focused")
        let fit = try XCTUnwrap(KeyViewLoop.order(from: initial).first { ($0 as? NSButton)?.title == "Fit" })
        let order = KeyViewLoop.order(from: fit)
        var previous = 0
        for name in ["100%",
                     "Play recording preview", "Recording crop canvas",
                     "Loop recording preview", "Mute preview", "Recording trim start handle",
                     "Trim start milliseconds", "GIF frame rate", "Crop recording",
                     "Adjust recording crop graphically", "Recording crop X", "Recording crop height",
                     "Lock recording crop aspect ratio", "Recording output size", "Save quality",
                     "System audio", "System audio volume", "Microphone", "Mono audio output",
                     "Change save location", "Saved filename", "Recording export format"] {
            let index = try XCTUnwrap(keyViewIndex(order, name, after: previous), "\(name) follows")
            previous = index
        }
        XCTAssertEqual((order.last as? NSButton)?.title, "Save", "The footer closes the loop")
        XCTAssertTrue(order.last?.nextKeyView === fit)
    }

    func testTimelineZoomFrameStepAndPlaybackSpeed() throws {
        _ = NSApplication.shared
        let speeds = RecordingEditorCopy.playbackSpeeds
        XCTAssertEqual(speeds.minPercent, 5)
        XCTAssertEqual(speeds.maxPercent, 200)
        XCTAssertEqual(speeds.defaultPercent, 100)
        XCTAssertEqual(speeds.snapped(37), 35)
        XCTAssertEqual(speeds.label(250), "200%")
        XCTAssertEqual(RecordingEditorCopy.preciseTime(90_234), "1:30.234")
        XCTAssertEqual(NativeRecordingTimeline.frameStepMilliseconds(sourceFramesPerSecond: 60), 16)
        XCTAssertEqual(NativeRecordingTimeline.frameStepMilliseconds(sourceFramesPerSecond: nil), 33)

        var vp = NativeRecordingTimelineViewport.full(durationMilliseconds: 10_000)
        XCTAssertFalse(vp.isZoomed)
        vp = vp.zoomAt(factor: 2.0, anchorRatio: 0.5)
        XCTAssertTrue(vp.isZoomed)
        XCTAssertEqual(vp.spanMilliseconds, 5_000, accuracy: 1)
        XCTAssertEqual(vp.startMilliseconds, 2_500, accuracy: 1)
        let ruler = RecordingEditorCopy.timelineTicks(viewport: vp, trackWidth: 600)
        XCTAssertFalse(ruler.ticks.isEmpty)
        XCTAssertEqual(ruler.zoomLabel, "2×")

        let initial = try presentation(position: 1_000, durationMilliseconds: 90_000,
                                       sourceFramesPerSecond: 60)
        let worker = FakeRecordingEditorWorker(presentation: initial)
        worker.deferPlayback = true
        let controller = RecordingEditorController(tokens: Tokens.variants["light-mustard"]!,
                                                   worker: worker, confirmDiscard: { false })
        defer { controller.window.orderOut(nil) }
        controller.present(artifact: recordingArtifact(), historyRoot: "/History",
                           outputDirectory: "/Exports")
        controller.window.setContentSize(NSSize(width: 960, height: 640))

        let timeline = try playhead(in: controller.root)
        let caption = try field("Recording playhead time", in: controller.root)
        XCTAssertEqual(caption.stringValue, "0:01 / 1:30")

        let zoomIn = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
            .first { $0.accessibilityLabel() == "Zoom timeline in" })
        let zoomReset = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
            .first { $0.accessibilityLabel() == "Reset timeline zoom" })
        let stepForward = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? CaptureButton }
            .first { $0.accessibilityLabel() == "Step forward one frame" })
        let speedSlider = try XCTUnwrap(descendants(in: controller.root).compactMap { $0 as? TokenSlider }
            .first { $0.accessibilityLabel() == "Playback speed" })

        zoomIn.performClick(nil)
        XCTAssertTrue(timeline.viewport.isZoomed)
        XCTAssertEqual(zoomReset.title, "2×")
        XCTAssertEqual(caption.stringValue, "0:01.000 / 1:30.000")
        XCTAssertFalse(controller.dirty)

        worker.requestResult = .success(try presentation(position: 1_016, revision: 1,
                                                         durationMilliseconds: 90_000,
                                                         sourceFramesPerSecond: 60))
        stepForward.performClick(nil)
        XCTAssertEqual((worker.requests.last?["position_ms"] as? NSNumber)?.uint64Value, 1_016)

        // Slide to 5%; preview-only, never marks editor dirty.
        speedSlider.doubleValue = 3
        _ = speedSlider.sendAction(speedSlider.action, to: speedSlider.target)
        XCTAssertEqual(speedSlider.doubleValue, 5)
        XCTAssertEqual(speedSlider.accessibilityValueDescription(), "5%")
        XCTAssertFalse(controller.dirty)
        let play = try button("Play", in: controller.root)
        play.performClick(nil)
        XCTAssertEqual(worker.playbackRates.last ?? 0, 0.05, accuracy: 0.0001)

        // Stepping speed while playing restarts playback at the new rate.
        let keyEvent = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
            modifierFlags: [], timestamp: 0, windowNumber: controller.window.windowNumber,
            context: nil, characters: "]", charactersIgnoringModifiers: "]",
            isARepeat: false, keyCode: 30))
        controller.window.makeFirstResponder(nil)
        controller.window.sendEvent(keyEvent)
        worker.completePlayback(.success(.cancelled))
        XCTAssertEqual(worker.playbackRates.last ?? 0, 0.1, accuracy: 0.0001)
        XCTAssertEqual(speedSlider.doubleValue, 10)
        play.performClick(nil)
        worker.completePlayback(.success(.cancelled))

        zoomReset.performClick(nil)
        XCTAssertFalse(timeline.viewport.isZoomed)
        XCTAssertEqual(zoomReset.title, "1×")
        XCTAssertEqual(caption.stringValue, "0:01 / 1:30")
    }

    private func presentation(artifactID: String = "recording-id",
                              start: UInt64 = 0, end: UInt64? = nil,
                              position: UInt64 = 0, revision: UInt64 = 0,
                              durationMilliseconds: UInt64 = 2_000,
                              sourceFramesPerSecond: UInt16? = nil,
                              sourceMime: String = "video/mp4",
                              sourceWidth: Int = 320, sourceHeight: Int = 180,
                              sourceSizeBytes: UInt64 = 1_024,
                              previewWidth: Int = 16, previewHeight: Int = 9,
                              crop: NativeRecordingCropRect? = nil,
                              output: NativeRecordingDimensions? = nil,
                              exportFormat: String = "mp4",
                              exportQuality: String = "preserve",
                              saveMaximumBytes: UInt64? = nil,
                              framesPerSecond: UInt16? = nil,
                              gifMaxColors: Int? = nil,
                              gifDefaultsAbsent: Bool = false,
                              originalSavePath: String? = nil,
                              hasSystemAudio: Bool = false, hasMicrophoneAudio: Bool = false,
                              systemVolume: Double = 1, microphoneVolume: Double = 1,
                              muteSystem: Bool = false, muteMicrophone: Bool = false,
                              monoOutput: Bool = false, droppedFrames: UInt64 = 0) throws
        -> RecordingEditorPresentation {
        let endValue: Any = end.map { NSNumber(value: $0) } ?? NSNull()
        let cropValue: Any = crop == nil ? NSNull() : crop!.dictionary
        let outputWidth: Any = output.map { NSNumber(value: $0.width) } ?? NSNull()
        let outputHeight: Any = output.map { NSNumber(value: $0.height) } ?? NSNull()
        let fpsValue: Any = gifDefaultsAbsent ? NSNull()
            : framesPerSecond.map { NSNumber(value: $0) } ?? NSNull()
        let maximumValue: Any = saveMaximumBytes.map { NSNumber(value: $0) } ?? NSNull()
        let defaultGifColors: Int
        switch exportQuality {
        case "tiny": defaultGifColors = 64
        case "small": defaultGifColors = 96
        case "standard": defaultGifColors = 128
        default: defaultGifColors = 256
        }
        let colorsValue: Any = gifDefaultsAbsent ? NSNull() : exportFormat == "gif"
            ? NSNumber(value: gifMaxColors ?? defaultGifColors) : NSNull()
        let snapshot = try XCTUnwrap(NativeRecordingEditorSnapshot([
            "artifact_id": artifactID, "source": ["kind": "video", "mime_type": sourceMime,
                "width": sourceWidth, "height": sourceHeight,
                "duration_ms": durationMilliseconds, "size_bytes": sourceSizeBytes],
            "edit": ["trim_start_ms": start, "trim_end_ms": endValue,
                "crop": cropValue, "output_width": outputWidth, "output_height": outputHeight,
                "audio": ["system_volume": systemVolume, "microphone_volume": microphoneVolume,
                          "mute_system_audio": muteSystem, "mute_microphone": muteMicrophone,
                          "mono_output": monoOutput, "source_has_system_audio": hasSystemAudio,
                          "source_has_microphone_audio": hasMicrophoneAudio]],
            "preview_export": ["format": exportFormat, "quality": exportQuality,
                "max_size_bytes": NSNull(),
                "frames_per_second": fpsValue,
                "gif_max_colors": colorsValue],
            "save_export": ["format": exportFormat, "quality": exportQuality,
                "max_size_bytes": maximumValue,
                "frames_per_second": fpsValue,
                "gif_max_colors": colorsValue],
            "position_ms": position, "revision": revision,
            "has_system_audio": hasSystemAudio,
            "has_microphone_audio": hasMicrophoneAudio,
            "dropped_frames": droppedFrames,
            "source_frames_per_second": sourceFramesPerSecond.map { NSNumber(value: $0) } ?? NSNull(),
        ]))
        return RecordingEditorPresentation(snapshot: snapshot,
                                           image: try fixtureImage(width: previewWidth,
                                                                   height: previewHeight),
                                           originalSavePath: originalSavePath)
    }

    private func recordingArtifact(id: String = "recording-id",
                                   savedPath: String? = nil) -> CaptureArtifact {
        CaptureArtifact(["entry": ["id": id, "kind": "video", "width": 320,
            "height": 180, "created_at": "2026-09-22T00:00:00Z",
            "saved_path": savedPath.map { $0 as Any } ?? NSNull()],
            "preview_path": "/History/\(id)/preview.png",
            "media_path": "/History/\(id)/media.mp4"])!
    }

    private func makeRecordingFixture(tools: NativeMediaTools) throws
        -> (root: URL, history: URL, source: URL, id: String) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let history = root.appendingPathComponent("History")
        let id = UUID().uuidString.lowercased()
        let directory = history.appendingPathComponent(id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("media.mp4")
        let process = Process(); process.executableURL = URL(fileURLWithPath: tools.ffmpeg)
        process.arguments = ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
                             "testsrc2=size=160x90:rate=12:duration=2", "-pix_fmt", "yuv420p",
                             "-y", source.path]
        try process.run(); process.waitUntilExit()
        XCTAssertEqual(process.terminationStatus, 0)
        let sourceSize = (try FileManager.default.attributesOfItem(atPath: source.path)[.size]
                          as? NSNumber)?.intValue ?? 0
        let metadata: [String: Any] = ["id": id, "kind": "video",
            "preview_url": "capture-history://\(id)/preview",
            "full_url": "capture-history://\(id)/full", "width": 160, "height": 90,
            "size_bytes": sourceSize,
            "created_at": "2026-09-22T00:00:00Z", "mode": "display",
            "mime_type": "video/mp4", "duration_ms": 2_000,
            "target": ["type": "display", "display_id": "fixture"]]
        try JSONSerialization.data(withJSONObject: metadata, options: [.sortedKeys])
            .write(to: directory.appendingPathComponent("metadata.json"))
        return (root, history, source, id)
    }

    private func makeBudgetRecordingFixture(tools: NativeMediaTools, duration: String) throws
        -> (root: URL, history: URL, source: URL, id: String) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let history = root.appendingPathComponent("History")
        let id = UUID().uuidString.lowercased()
        let directory = history.appendingPathComponent(id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("media.mp4")
        try run(tools.ffmpeg, ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
            "testsrc2=size=640x360:rate=30:duration=\(duration)", "-c:v", "mpeg4",
            "-q:v", "2", "-an", "-y", source.path])
        let sourceSize = (try FileManager.default.attributesOfItem(atPath: source.path)[.size]
                          as? NSNumber)?.intValue ?? 0
        let durationMilliseconds = UInt64((Double(duration) ?? 0) * 1_000)
        let metadata: [String: Any] = ["id": id, "kind": "video",
            "preview_url": "capture-history://\(id)/preview",
            "full_url": "capture-history://\(id)/full", "width": 640, "height": 360,
            "size_bytes": sourceSize, "created_at": "2026-09-22T00:00:00Z",
            "mode": "display", "mime_type": "video/mp4", "duration_ms": durationMilliseconds,
            "target": ["type": "display", "display_id": "fixture"]]
        try JSONSerialization.data(withJSONObject: metadata, options: [.sortedKeys])
            .write(to: directory.appendingPathComponent("metadata.json"))
        return (root, history, source, id)
    }

    private func makeIndependentAudioFixture(tools: NativeMediaTools) throws
        -> (root: URL, history: URL, source: URL, id: String) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let history = root.appendingPathComponent("History")
        let id = UUID().uuidString.lowercased()
        let directory = history.appendingPathComponent(id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("media.mp4")
        try run(tools.ffmpeg, ["-hide_banner", "-loglevel", "error",
            "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=12:duration=2",
            "-f", "lavfi", "-i", "aevalsrc=0.1*sin(2*PI*440*t)|0.05*sin(2*PI*440*t):s=48000:d=2",
            "-f", "lavfi", "-i", "aevalsrc=0.04*sin(2*PI*880*t)|0.12*sin(2*PI*880*t):s=48000:d=2",
            "-filter_complex", "[1:a]asplit=2[system][s];[2:a]asplit=2[mic][m];[s][m]amix=inputs=2:normalize=0[mixed]",
            "-map", "0:v", "-map", "[mixed]", "-map", "[system]", "-map", "[mic]",
            "-c:v", "mpeg4", "-q:v", "2", "-pix_fmt", "yuv420p",
            "-c:a", "aac", "-b:a", "256k", "-y", source.path])
        let sourceSize = (try FileManager.default.attributesOfItem(atPath: source.path)[.size]
                          as? NSNumber)?.intValue ?? 0
        let metadata: [String: Any] = ["id": id, "kind": "video",
            "preview_url": "capture-history://\(id)/preview",
            "full_url": "capture-history://\(id)/full", "width": 160, "height": 90,
            "size_bytes": sourceSize, "created_at": "2026-09-22T00:00:00Z",
            "mode": "display", "mime_type": "video/mp4", "duration_ms": 2_000,
            "target": ["type": "display", "display_id": "fixture"],
            "has_system_audio": true, "has_microphone_audio": true, "dropped_frames": 0]
        try JSONSerialization.data(withJSONObject: metadata, options: [.sortedKeys])
            .write(to: directory.appendingPathComponent("metadata.json"))
        return (root, history, source, id)
    }

    private func makeCropRecordingFixture(tools: NativeMediaTools) throws
        -> (root: URL, history: URL, source: URL, id: String) {
        let root = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        let history = root.appendingPathComponent("History")
        let id = UUID().uuidString.lowercased()
        let directory = history.appendingPathComponent(id)
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let source = directory.appendingPathComponent("media.mp4")
        try run(tools.ffmpeg, ["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i",
            "color=c=red:size=160x96:rate=12:duration=2,drawbox=x=60:y=24:w=80:h=48:color=green:t=fill,drawbox=x=100:y=42:w=20:h=20:color=blue:t=fill",
            "-c:v", "mpeg4", "-q:v", "2", "-pix_fmt", "yuv420p", "-y", source.path])
        let sourceSize = (try FileManager.default.attributesOfItem(atPath: source.path)[.size]
                          as? NSNumber)?.intValue ?? 0
        let metadata: [String: Any] = ["id": id, "kind": "video",
            "preview_url": "capture-history://\(id)/preview",
            "full_url": "capture-history://\(id)/full", "width": 160, "height": 96,
            "size_bytes": sourceSize, "created_at": "2026-09-22T00:00:00Z",
            "mode": "display", "mime_type": "video/mp4", "duration_ms": 2_000,
            "target": ["type": "display", "display_id": "fixture"]]
        try JSONSerialization.data(withJSONObject: metadata, options: [.sortedKeys])
            .write(to: directory.appendingPathComponent("metadata.json"))
        return (root, history, source, id)
    }

    private struct AudioIdentity: Equatable {
        let system: Bool
        let microphone: Bool
    }

    private func historyAudioIdentity(for path: String, history: URL) throws -> AudioIdentity {
        for directory in try FileManager.default.contentsOfDirectory(at: history,
            includingPropertiesForKeys: nil) {
            let metadata = directory.appendingPathComponent("metadata.json")
            guard let data = try? Data(contentsOf: metadata),
                  let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  value["saved_path"] as? String == path else { continue }
            return AudioIdentity(system: value["has_system_audio"] as? Bool ?? false,
                                 microphone: value["has_microphone_audio"] as? Bool ?? false)
        }
        throw AppBridgeError.invalidResponse
    }

    private func historyDimensions(for path: String, history: URL) throws
        -> NativeRecordingDimensions {
        for directory in try FileManager.default.contentsOfDirectory(at: history,
            includingPropertiesForKeys: nil) {
            let metadata = directory.appendingPathComponent("metadata.json")
            guard let data = try? Data(contentsOf: metadata),
                  let value = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
                  value["saved_path"] as? String == path,
                  let width = (value["width"] as? NSNumber)?.uint32Value,
                  let height = (value["height"] as? NSNumber)?.uint32Value else { continue }
            return NativeRecordingDimensions(width: width, height: height)
        }
        throw AppBridgeError.invalidResponse
    }

    private func videoDimensions(_ path: URL, tools: NativeMediaTools) throws
        -> NativeRecordingDimensions {
        let data = try run(tools.ffprobe, ["-v", "error", "-select_streams", "v:0",
            "-show_entries", "stream=width,height", "-of", "json", path.path])
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let streams = try XCTUnwrap(value["streams"] as? [[String: Any]])
        let stream = try XCTUnwrap(streams.first)
        return NativeRecordingDimensions(
            width: try XCTUnwrap((stream["width"] as? NSNumber)?.uint32Value),
            height: try XCTUnwrap((stream["height"] as? NSNumber)?.uint32Value))
    }

    private func videoFrameCount(_ path: URL, tools: NativeMediaTools) throws -> Int {
        let data = try run(tools.ffprobe, ["-v", "error", "-count_frames",
            "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames",
            "-of", "default=noprint_wrappers=1:nokey=1", path.path])
        return try XCTUnwrap(Int(String(decoding: data, as: UTF8.self)
            .trimmingCharacters(in: .whitespacesAndNewlines)))
    }

    private func decodedRGB(_ path: URL, tools: NativeMediaTools, width: Int, height: Int) throws
        -> [UInt8] {
        let data = try run(tools.ffmpeg, ["-v", "error", "-i", path.path,
            "-frames:v", "1", "-pix_fmt", "rgb24", "-f", "rawvideo", "-"])
        XCTAssertEqual(data.count, width * height * 3)
        return Array(data)
    }

    private func uniqueRGBColorCount(_ path: URL, tools: NativeMediaTools,
                                     width: Int, height: Int) throws -> Int {
        let data = try decodedRGB(path, tools: tools, width: width, height: height)
        var colors = Set<UInt32>()
        for offset in stride(from: 0, to: data.count, by: 3) {
            let red = UInt32(data[offset]) << 16
            let green = UInt32(data[offset + 1]) << 8
            let blue = UInt32(data[offset + 2])
            colors.insert(red | green | blue)
        }
        return colors.count
    }

    private func uniqueColorCount(_ image: CGImage) throws -> Int {
        let data = try pixels(image)
        let bytesPerPixel = image.bitsPerPixel / 8
        XCTAssertGreaterThanOrEqual(bytesPerPixel, 3)
        var colors = Set<UInt32>()
        for y in 0..<image.height {
            for x in 0..<image.width {
                let offset = y * image.bytesPerRow + x * bytesPerPixel
                let first = UInt32(data[offset]) << 16
                let second = UInt32(data[offset + 1]) << 8
                let third = UInt32(data[offset + 2])
                colors.insert(first | second | third)
            }
        }
        return colors.count
    }

    private func rgb(_ pixels: [UInt8], width: Int, x: Int, y: Int)
        -> (Int, Int, Int) {
        let offset = (y * width + x) * 3
        return (Int(pixels[offset]), Int(pixels[offset + 1]), Int(pixels[offset + 2]))
    }

    private func audioChannelCount(_ path: URL, tools: NativeMediaTools) throws -> Int {
        let data = try run(tools.ffprobe, ["-v", "error", "-select_streams", "a:0",
            "-show_entries", "stream=channels", "-of", "json", path.path])
        let value = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        let streams = try XCTUnwrap(value["streams"] as? [[String: Any]])
        return try XCTUnwrap((streams.first?["channels"] as? NSNumber)?.intValue)
    }

    private func assertTones(_ path: URL, tools: NativeMediaTools, channels: Int,
                             expected: [[Double]], file: StaticString = #filePath,
                             line: UInt = #line) throws {
        let data = try run(tools.ffmpeg, ["-v", "error", "-ss", "0.3", "-i", path.path,
            "-map", "0:a:0", "-t", "0.2", "-ar", "48000", "-f", "f32le", "-"])
        let samples = data.withUnsafeBytes { Array($0.bindMemory(to: Float.self)) }
        XCTAssertEqual(samples.count, 9_600 * channels, file: file, line: line)
        guard samples.count == 9_600 * channels else { return }
        for channel in 0..<channels {
            for (index, frequency) in [440.0, 880.0].enumerated() {
                var real = 0.0, imaginary = 0.0
                for sample in 0..<9_600 {
                    let value = Double(samples[sample * channels + channel])
                    let phase = 2 * Double.pi * frequency * Double(sample) / 48_000
                    real += value * cos(phase); imaginary += value * sin(phase)
                }
                let measured = 2 * hypot(real, imaginary) / 9_600
                let target = expected[channel][index]
                XCTAssertEqual(measured, target, accuracy: max(0.001, target * 0.15),
                               "channel \(channel), \(Int(frequency)) Hz", file: file, line: line)
            }
        }
    }

    @discardableResult private func run(_ executable: String, _ arguments: [String]) throws -> Data {
        let process = Process(); let output = Pipe(); let errors = Pipe()
        process.executableURL = URL(fileURLWithPath: executable); process.arguments = arguments
        process.standardOutput = output; process.standardError = errors
        try process.run()
        let data = output.fileHandleForReading.readDataToEndOfFile()
        let error = errors.fileHandleForReading.readDataToEndOfFile()
        process.waitUntilExit()
        guard process.terminationStatus == 0 else {
            throw AppBridgeError.backend(String(decoding: error, as: UTF8.self))
        }
        return data
    }

    private func fixtureImage(width: Int = 16, height: Int = 9) throws -> CGImage {
        let bytes = [UInt8](repeating: 80, count: width * height * 4)
        let provider = try XCTUnwrap(CGDataProvider(data: Data(bytes) as CFData))
        return try XCTUnwrap(CGImage(width: width, height: height,
                       bitsPerComponent: 8, bitsPerPixel: 32,
                       bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                       bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                       provider: provider, decode: nil, shouldInterpolate: false,
                       intent: .defaultIntent))
    }

    private func solidImage(red: UInt8, green: UInt8, blue: UInt8) throws -> CGImage {
        let bytes = [red, green, blue, 255, red, green, blue, 255]
        let provider = try XCTUnwrap(CGDataProvider(data: Data(bytes) as CFData))
        return try XCTUnwrap(CGImage(width: 2, height: 1, bitsPerComponent: 8, bitsPerPixel: 32,
            bytesPerRow: 8, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false,
            intent: .defaultIntent))
    }

    private func solidImage(width: Int, height: Int, red: UInt8, green: UInt8,
                            blue: UInt8) throws -> CGImage {
        let pixel = [red, green, blue, 255]
        let provider = try XCTUnwrap(CGDataProvider(
            data: Data(Array(repeating: pixel, count: width * height).flatMap { $0 }) as CFData))
        return try XCTUnwrap(CGImage(width: width, height: height, bitsPerComponent: 8,
            bitsPerPixel: 32, bytesPerRow: width * 4,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false,
            intent: .defaultIntent))
    }

    private func bandedImage(top: [UInt8], bottom: [UInt8]) throws -> CGImage {
        let bytes: [UInt8] = (0..<8).flatMap { row in
            Array(repeating: (row < 4 ? top : bottom) + [UInt8(255)], count: 8).flatMap { $0 }
        }
        let provider = try XCTUnwrap(CGDataProvider(data: Data(bytes) as CFData))
        return try XCTUnwrap(CGImage(width: 8, height: 8, bitsPerComponent: 8,
            bitsPerPixel: 32, bytesPerRow: 32,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false,
            intent: .defaultIntent))
    }

    private func pixels(_ image: CGImage) throws -> Data {
        try XCTUnwrap(image.dataProvider?.data) as Data
    }

    private func descendants(in view: NSView) -> [NSView] {
        view.subviews + view.subviews.flatMap { descendants(in: $0) }
    }
    private func field(_ label: String, in view: NSView) throws -> NSTextField {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSTextField }
            .first { $0.accessibilityLabel() == label })
    }
    private func popup(_ label: String, in view: NSView) throws -> NSPopUpButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSPopUpButton }
            .first { $0.accessibilityLabel() == label })
    }
    private func speaker(in view: NSView) throws -> CaptureButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? CaptureButton }
            .first { ["Mute preview", "Unmute preview"].contains($0.accessibilityLabel()) })
    }
    /// The timeline playhead: the editor's only position control.
    private func playhead(in view: NSView) throws -> RecordingTrimTimeline {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? RecordingTrimTimeline }.first)
    }
    private func slider(_ label: String, in view: NSView) throws -> NSSlider {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSSlider }
            .first { $0.accessibilityLabel() == label })
    }
    private func checkbox(_ label: String, in view: NSView) throws -> NSButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSButton }
            .first { $0.accessibilityLabel() == label })
    }
    /// Runs the main loop until `predicate` holds (deadline loop).
    private func pump(timeout: TimeInterval = 3, file: StaticString = #filePath, line: UInt = #line,
                      until predicate: () -> Bool) {
        let deadline = Date().addingTimeInterval(timeout)
        while !predicate() && Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.01))
        }
        XCTAssertTrue(predicate(), file: file, line: line)
    }
    /// A button by title, or by accessible name: Save is named for what it
    /// does now ("Save new copy" or "Replace original").
    private func button(_ title: String, in view: NSView) throws -> CaptureButton {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? CaptureButton }
            .first { $0.title == title || $0.accessibilityLabel() == title })
    }
    private func saveAsNewSwitch(in view: NSView) throws -> NSSwitch {
        try XCTUnwrap(descendants(in: view).compactMap { $0 as? NSSwitch }
            .first { $0.accessibilityLabel() == "Save as new file" })
    }
    /// Picks a popup item by title and sends its action, as a user choice does.
    private func choose(_ popup: NSPopUpButton, _ title: String,
                        file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertNotNil(popup.item(withTitle: title), "\(title) is offered", file: file, line: line)
        popup.selectItem(withTitle: title)
        _ = popup.sendAction(popup.action, to: popup.target)
    }
    private func windowHit(_ handle: RecordingTrimHandle,
                           in controller: RecordingEditorController) throws -> NSView {
        // The editor page scrolls; bring the control into view like a user would.
        _ = handle.scrollToVisible(handle.bounds)
        let point = handle.convert(NSPoint(x: handle.bounds.midX, y: handle.bounds.midY), to: nil)
        return try XCTUnwrap(controller.window.contentView?.hitTest(point))
    }
    private func windowHit(_ handle: RecordingCropHandle,
                           in controller: RecordingEditorController) throws -> NSView {
        _ = handle.scrollToVisible(handle.bounds)
        let point = handle.convert(NSPoint(x: handle.bounds.midX, y: handle.bounds.midY), to: nil)
        return try XCTUnwrap(controller.window.contentView?.hitTest(point))
    }
    private func dispatchMouse(_ type: NSEvent.EventType, to handle: RecordingTrimHandle,
                               in controller: RecordingEditorController,
                               deltaX: CGFloat = 0) throws {
        _ = handle.scrollToVisible(handle.bounds)
        var point = handle.convert(NSPoint(x: handle.bounds.midX, y: handle.bounds.midY), to: nil)
        point.x += deltaX
        let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point,
            modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.window.windowNumber, context: nil,
            eventNumber: 1, clickCount: 1, pressure: 1))
        switch type {
        case .leftMouseDown: try XCTUnwrap(controller.window.contentView?.hitTest(point)).mouseDown(with: event)
        case .leftMouseDragged: handle.mouseDragged(with: event)
        case .leftMouseUp: handle.mouseUp(with: event)
        default: XCTFail("Unsupported pointer event")
        }
    }
    private func dispatchCropMouse(_ type: NSEvent.EventType, to handle: RecordingCropHandle,
                                   in controller: RecordingEditorController,
                                   deltaX: CGFloat = 0, deltaY: CGFloat = 0) throws {
        _ = handle.scrollToVisible(handle.bounds)
        var point = handle.convert(NSPoint(x: handle.bounds.midX, y: handle.bounds.midY), to: nil)
        point.x += deltaX; point.y += deltaY
        let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point,
            modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.window.windowNumber, context: nil,
            eventNumber: 1, clickCount: 1, pressure: 1))
        switch type {
        case .leftMouseDown:
            try XCTUnwrap(controller.window.contentView?.hitTest(point)).mouseDown(with: event)
        case .leftMouseDragged: handle.mouseDragged(with: event)
        case .leftMouseUp: handle.mouseUp(with: event)
        default: XCTFail("Unsupported pointer event")
        }
    }
    private func dispatchCropOverlayMouse(_ type: NSEvent.EventType, at localPoint: NSPoint,
                                          to overlay: RecordingCropOverlay,
                                          in controller: RecordingEditorController,
                                          deltaX: CGFloat = 0, deltaY: CGFloat = 0) throws {
        var point = overlay.convert(localPoint, to: nil)
        point.x += deltaX; point.y += deltaY
        let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point,
            modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.window.windowNumber, context: nil,
            eventNumber: 1, clickCount: 1, pressure: 1))
        switch type {
        case .leftMouseDown:
            let content = try XCTUnwrap(controller.window.contentView)
            let contentSuperview = try XCTUnwrap(content.superview)
            let target = try XCTUnwrap(content.hitTest(contentSuperview.convert(point, from: nil)))
            XCTAssertTrue(target === overlay, "the root hit test reaches the crop interior")
            target.mouseDown(with: event)
        case .leftMouseDragged: overlay.mouseDragged(with: event)
        case .leftMouseUp: overlay.mouseUp(with: event)
        default: XCTFail("Unsupported pointer event")
        }
    }
    private func dispatchCropKey(_ keyCode: UInt16, to handle: RecordingCropHandle,
                                 in controller: RecordingEditorController,
                                 modifiers: NSEvent.ModifierFlags = []) throws {
        let event = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
            modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.window.windowNumber, context: nil,
            characters: "", charactersIgnoringModifiers: "", isARepeat: false,
            keyCode: keyCode))
        XCTAssertTrue(controller.window.firstResponder === handle)
        controller.window.sendEvent(event)
    }
    private func dispatchCropKey(_ keyCode: UInt16, to overlay: RecordingCropOverlay,
                                 in controller: RecordingEditorController,
                                 modifiers: NSEvent.ModifierFlags = []) throws {
        let event = try XCTUnwrap(NSEvent.keyEvent(with: .keyDown, location: .zero,
            modifierFlags: modifiers, timestamp: ProcessInfo.processInfo.systemUptime,
            windowNumber: controller.window.windowNumber, context: nil,
            characters: "", charactersIgnoringModifiers: "", isARepeat: false,
            keyCode: keyCode))
        XCTAssertTrue(controller.window.firstResponder === overlay)
        controller.window.sendEvent(event)
    }
    private func dispatchButtonClick(_ button: CaptureButton,
                                     in controller: RecordingEditorController) throws {
        _ = button.scrollToVisible(button.bounds)
        let point = button.convert(NSPoint(x: button.bounds.midX, y: button.bounds.midY), to: nil)
        let content = try XCTUnwrap(controller.window.contentView)
        let contentSuperview = try XCTUnwrap(content.superview)
        XCTAssertTrue(content.hitTest(contentSuperview.convert(point, from: nil)) === button,
                      "root hit testing reaches \(button.title)")
        for type in [NSEvent.EventType.leftMouseDown, .leftMouseUp] {
            let event = try XCTUnwrap(NSEvent.mouseEvent(with: type, location: point,
                modifierFlags: [], timestamp: ProcessInfo.processInfo.systemUptime,
                windowNumber: controller.window.windowNumber, context: nil,
                eventNumber: 1, clickCount: 1, pressure: 1))
            controller.window.sendEvent(event)
        }
    }
    private func labels(in view: NSView) -> [String] {
        descendants(in: view).compactMap { ($0 as? NSTextField)?.stringValue }
    }
    private func render(_ view: NSView, name: String) throws {
        guard let directory = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] else { return }
        view.displayIfNeeded()
        let rep = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: rep)
        let data = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try data.write(to: URL(fileURLWithPath: directory).appendingPathComponent("\(name).png"))
    }
}

private final class RecordingTestErrorBox: @unchecked Sendable {
    private let lock = NSLock()
    private var stored: Error?

    var value: Error? { lock.withLock { stored } }
    func set(_ error: Error) { lock.withLock { stored = error } }
}

private final class FakeRecordingEditorWorker: RecordingEditorWorking {
    var initial: RecordingEditorPresentation
    var openCount = 0
    var deferOpen = false
    var requests: [[String: Any]] = []
    var deferRequest = false
    var requestResult: Result<RecordingEditorPresentation, Error>?
    var estimateResult: Result<RecordingEditorEstimate, Error> = .failure(AppBridgeError.backend("estimate unavailable"))
    var deferEstimate = false
    var comparisonResult: Result<RecordingEditorComparison, Error> =
        .failure(AppBridgeError.backend("comparison unavailable"))
    var deferComparison = false
    var comparisonCalls = 0
    var playbackMetadata = RecordingPlaybackMetadata(startPositionMilliseconds: 0,
                                                      width: 2, height: 1,
                                                      framesPerSecond: 10,
                                                      audioEnabled: false)
    var playbackStarts: [UInt64] = []
    var playbackSoundSelections: [Bool] = []
    var playbackRates: [Double] = []
    var playbackFrames: [RecordingPlaybackImage] = []
    var playbackResult: Result<RecordingPlaybackCompletion, Error> = .success(.eof)
    var deferPlayback = false
    var deferPlaybackStarted = false
    var sourceResult: Result<RecordingSourceImage, Error> =
        .failure(AppBridgeError.backend("source frame unavailable"))
    var sourceCalls = 0
    var deferSource = false
    var thumbnailResult: Result<CGImage, Error> = .success(fakeTimelineImage())
    var thumbnailCalls = 0
    var deferThumbnails = false
    var thumbnailRangeRequests: [(start: UInt64, span: UInt64)] = []
    var deferThumbnailRange = false
    var thumbnailRangeResult: Result<RecordingTimelineRangeImage, Error>?
    weak var observedThumbnailRangeCancel: NativeRecordingEditorCancel?
    private var pendingThumbnailRange: ((Result<RecordingTimelineRangeImage, Error>) -> Void)?
    var saveResult: Result<RecordingEditorSaveResult, Error> = .failure(AppBridgeError.backend("save unavailable"))
    var saves: [(destination: String, export: [String: Any])] = []
    var deferSave = false
    var replaceResult: Result<RecordingReplaceResult, Error> =
        .failure(RecordingReplaceError(message: "replace unavailable", requiresReopen: false))
    var replaceCalls = 0
    var replaceDestinations: [String] = []
    var deferReplace = false
    var closeCount = 0
    weak var observedSaveCancel: NativeRecordingEditorCancel?
    weak var observedReplaceCancel: NativeRecordingEditorCancel?
    weak var observedComparisonCancel: NativeRecordingEditorCancel?
    weak var observedThumbnailCancel: NativeRecordingEditorCancel?
    weak var observedSourceCancel: NativeRecordingEditorCancel?
    weak var observedPlaybackCancel: NativeRecordingEditorCancel?
    weak var observedPlaybackLoop: RecordingPlaybackLoopControl?
    private var pendingOpen: ((Result<RecordingEditorPresentation, Error>) -> Void)?
    private var pendingRequest: ((Result<RecordingEditorPresentation, Error>) -> Void)?
    private var pendingEstimate: ((Result<RecordingEditorEstimate, Error>) -> Void)?
    private var pendingComparison: ((Result<RecordingEditorComparison, Error>) -> Void)?
    private var pendingSave: ((Result<RecordingEditorSaveResult, Error>) -> Void)?
    private var pendingReplace: ((Result<RecordingReplaceResult, Error>) -> Void)?
    private var pendingThumbnails: ((Result<CGImage, Error>) -> Void)?
    private var pendingSource: ((Result<RecordingSourceImage, Error>) -> Void)?
    private var pendingPlaybackStarted: ((RecordingPlaybackMetadata) -> Void)?
    private var pendingPlaybackFrame: ((RecordingPlaybackImage) -> Void)?
    private var pendingPlaybackCompletion: ((Result<RecordingPlaybackCompletion, Error>) -> Void)?
    private var pendingPlaybackLoopStart: UInt64?
    private var playbackLapFrameCount = 0

    init(presentation: RecordingEditorPresentation) { initial = presentation }
    func open(historyRoot: String, artifactID: String,
              completion: @escaping (Result<RecordingEditorPresentation, Error>) -> Void) {
        openCount += 1
        if deferOpen { pendingOpen = completion }
        else { completion(.success(initial)) }
    }
    func completeOpen(_ result: Result<RecordingEditorPresentation, Error>) {
        let completion = pendingOpen; pendingOpen = nil; completion?(result)
    }
    func request(_ object: [String: Any],
                 completion: @escaping (Result<RecordingEditorPresentation, Error>) -> Void) {
        requests.append(object)
        if deferRequest { pendingRequest = completion }
        else if let requestResult { completion(requestResult) }
        else if object["operation"] as? String == "update_preview_at",
                let edit = object["edit"] as? [String: Any],
                let export = object["export"] as? [String: Any],
                let position = object["position_ms"] as? NSNumber {
            var previewExport = export; previewExport["max_size_bytes"] = NSNull()
            let snapshot = initial.snapshot
            let accepted = NativeRecordingEditorSnapshot([
                "artifact_id": snapshot.artifactID, "source": snapshot.source,
                "edit": edit, "preview_export": previewExport, "save_export": export,
                "position_ms": position, "revision": snapshot.revision + 1,
                "has_system_audio": snapshot.hasSystemAudio,
                "has_microphone_audio": snapshot.hasMicrophoneAudio,
                "dropped_frames": snapshot.droppedFrames,
            ])!
            completion(.success(RecordingEditorPresentation(snapshot: accepted, image: initial.image,
                                                            originalSavePath: initial.originalSavePath)))
        } else { completion(.success(initial)) }
    }
    func completeRequest(_ result: Result<RecordingEditorPresentation, Error>) {
        let completion = pendingRequest; pendingRequest = nil; completion?(result)
    }
    func estimate(cancel: NativeRecordingEditorCancel,
                  completion: @escaping (Result<RecordingEditorEstimate, Error>) -> Void) {
        if deferEstimate { pendingEstimate = completion }
        else { completion(estimateResult) }
    }
    func completeEstimate(_ result: Result<RecordingEditorEstimate, Error>) {
        let completion = pendingEstimate; pendingEstimate = nil; completion?(result)
    }
    func comparison(cancel: NativeRecordingEditorCancel,
                    completion: @escaping (Result<RecordingEditorComparison, Error>) -> Void) {
        comparisonCalls += 1; observedComparisonCancel = cancel
        if deferComparison { pendingComparison = completion }
        else { completion(comparisonResult) }
    }
    func completeComparison(_ result: Result<RecordingEditorComparison, Error>) {
        let completion = pendingComparison; pendingComparison = nil; completion?(result)
    }
    func playback(positionMilliseconds: UInt64, loopStartMilliseconds: UInt64,
                  soundEnabled: Bool, playbackRate: Double,
                  loop: RecordingPlaybackLoopControl, cancel: NativeRecordingEditorCancel,
                  started: @escaping (RecordingPlaybackMetadata) -> Void,
                  frame: @escaping (RecordingPlaybackImage) -> Void,
                  completion: @escaping (Result<RecordingPlaybackCompletion, Error>) -> Void) {
        playbackStarts.append(positionMilliseconds); playbackSoundSelections.append(soundEnabled)
        playbackRates.append(playbackRate)
        observedPlaybackCancel = cancel
        observedPlaybackLoop = loop; pendingPlaybackLoopStart = loopStartMilliseconds
        playbackLapFrameCount = 0
        if deferPlaybackStarted { pendingPlaybackStarted = started }
        else { started(playbackMetadata) }
        if deferPlayback {
            pendingPlaybackFrame = frame; pendingPlaybackCompletion = completion
        } else {
            playbackFrames.forEach(frame); completion(playbackResult)
        }
    }
    func completePlaybackStarted() {
        let started = pendingPlaybackStarted; pendingPlaybackStarted = nil
        started?(playbackMetadata)
    }
    func sendPlaybackFrame(_ value: RecordingPlaybackImage) {
        playbackLapFrameCount += 1; pendingPlaybackFrame?(value)
    }
    func completePlayback(_ result: Result<RecordingPlaybackCompletion, Error>) {
        if case .success(.eof) = result,
           observedPlaybackCancel?.isCancelled == false,
           playbackLapFrameCount > 0,
           observedPlaybackLoop?.isEnabled == true,
           let loopStart = pendingPlaybackLoopStart {
            playbackStarts.append(loopStart); playbackLapFrameCount = 0
            if !deferPlaybackStarted { pendingPlaybackStarted?(playbackMetadata) }
            return
        }
        let completion = pendingPlaybackCompletion
        pendingPlaybackStarted = nil; pendingPlaybackFrame = nil; pendingPlaybackCompletion = nil
        pendingPlaybackLoopStart = nil; playbackLapFrameCount = 0
        if case .success = result, observedPlaybackCancel?.isCancelled == true {
            completion?(.success(.cancelled))
        } else {
            // A requested stop can race a decoder failure. Do not turn an
            // explicitly injected failure into a successful cancellation.
            completion?(result)
        }
    }
    func sourceFrame(cancel: NativeRecordingEditorCancel,
                     completion: @escaping (Result<RecordingSourceImage, Error>) -> Void) {
        sourceCalls += 1; observedSourceCancel = cancel
        if deferSource { pendingSource = completion }
        else { completion(sourceResult) }
    }
    func completeSource(_ result: Result<RecordingSourceImage, Error>) {
        let completion = pendingSource; pendingSource = nil; completion?(result)
    }
    func thumbnails(cancel: NativeRecordingEditorCancel,
                    completion: @escaping (Result<CGImage, Error>) -> Void) {
        thumbnailCalls += 1; observedThumbnailCancel = cancel
        if deferThumbnails { pendingThumbnails = completion }
        else { completion(thumbnailResult) }
    }
    func completeThumbnails(_ result: Result<CGImage, Error>) {
        let completion = pendingThumbnails; pendingThumbnails = nil; completion?(result)
    }
    func thumbnailsRange(startMilliseconds: UInt64, spanMilliseconds: UInt64,
                         cancel: NativeRecordingEditorCancel,
                         completion: @escaping (Result<RecordingTimelineRangeImage, Error>) -> Void) {
        thumbnailRangeRequests.append((start: startMilliseconds, span: spanMilliseconds))
        observedThumbnailRangeCancel = cancel
        if deferThumbnailRange {
            pendingThumbnailRange = completion
        } else if let thumbnailRangeResult {
            completion(thumbnailRangeResult)
        } else {
            completion(.success(RecordingTimelineRangeImage(startMilliseconds: startMilliseconds,
                                                            spanMilliseconds: spanMilliseconds,
                                                            image: fakeTimelineImage())))
        }
    }
    func completeThumbnailRange(_ result: Result<RecordingTimelineRangeImage, Error>) {
        let completion = pendingThumbnailRange; pendingThumbnailRange = nil; completion?(result)
    }
    func save(destination: String, export: [String: Any], cancel: NativeRecordingEditorCancel,
              progress: @escaping (RecordingEditorProgress) -> Void,
              completion: @escaping (Result<RecordingEditorSaveResult, Error>) -> Void) {
        saves.append((destination, export))
        observedSaveCancel = cancel
        if deferSave { pendingSave = completion }
        else { completion(saveResult) }
    }
    func completeSave(_ result: Result<RecordingEditorSaveResult, Error>) {
        let completion = pendingSave; pendingSave = nil; completion?(result)
    }
    func replaceOriginal(destination: String, cancel: NativeRecordingEditorCancel,
                         progress: @escaping (RecordingEditorProgress) -> Void,
                         completion: @escaping (Result<RecordingReplaceResult, Error>) -> Void) {
        replaceCalls += 1; observedReplaceCancel = cancel
        replaceDestinations.append(destination)
        if deferReplace { pendingReplace = completion }
        else { completion(replaceResult) }
    }
    func completeReplace(_ result: Result<RecordingReplaceResult, Error>) {
        let completion = pendingReplace; pendingReplace = nil; completion?(result)
    }
    func close() { closeCount += 1 }
}

private func fakeTimelineImage() -> CGImage {
    let width = 1_920, height = 90
    var bytes = [UInt8](repeating: 255, count: width * height * 4)
    for y in 0..<height {
        for x in 0..<width {
            let frame = x / 160
            let offset = (y * width + x) * 4
            bytes[offset] = UInt8(28 + frame * 17)
            bytes[offset + 1] = UInt8(190 - frame * 9)
            bytes[offset + 2] = UInt8(52 + frame * 11)
        }
    }
    let provider = CGDataProvider(data: Data(bytes) as CFData)!
    return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 32,
                   bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                   bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.last.rawValue),
                   provider: provider, decode: nil, shouldInterpolate: false,
                   intent: .defaultIntent)!
}

/// Tests seek through the timeline as a click or drag would.
private extension RecordingTrimTimeline {
    var isEnabled: Bool { seekEnabled }
    var doubleValue: Double { Double(playheadMilliseconds ?? 0) }
    func scrub(to milliseconds: Double) { onSeek?(UInt64(milliseconds)) }
}
