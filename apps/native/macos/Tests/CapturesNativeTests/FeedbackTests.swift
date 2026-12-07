import AppKit
import XCTest
@testable import CapturesNative

final class FeedbackTests: XCTestCase {
    private final class Transport {
        var context: Result<[String: Any], Error> = .success([
            "app_version": "0.1.0-native", "os": "macos", "os_version": "26.0", "arch": "aarch64",
            "system_label": "macos · 26.0 · aarch64"])
        var holdContext = false
        var finishContext: (() -> Void)?
        var drafts: [[String: Any]] = []
        var finish: ((Result<[String: Any], Error>) -> Void)?
        func request(_ object: [String: Any], completion: @escaping (Result<[String: Any], Error>) -> Void) {
            if object.string("operation") == "context" {
                let context = self.context
                if holdContext { finishContext = { completion(context) } } else { completion(context) }
                return
            }
            drafts.append(object["draft"] as! [String: Any]); finish = completion
        }
    }

    /// Keep every test window within a 600 pt tall screen.
    private func makeForm(_ tokens: Tokens, live: Bool, transport: Transport) -> FeedbackController {
        let form = FeedbackController(tokens: tokens, live: live, request: transport.request)
        form.window.setContentSize(NSSize(width: 640, height: 560))
        form.layoutForm()
        return form
    }

    func testExplicitSendBusyFailureRetryAndRetainedDraft() throws {
        _ = NSApplication.shared
        let transport = Transport()
        let form = makeForm(try XCTUnwrap(Tokens.variants["dark-mustard"]), live: true, transport: transport)
        defer { form.dismiss() }
        XCTAssertTrue(transport.drafts.isEmpty)
        XCTAssertFalse(form.sendButton.isEnabled)
        form.message.string = "  selector overlaps the toolbar  "
        form.contact.stringValue = "   "; form.categoryButtons[1].performClick(nil)
        XCTAssertEqual(form.selectedCategory, 1)
        form.submit(); form.submit()
        XCTAssertEqual(transport.drafts.count, 1)
        XCTAssertEqual(transport.drafts[0]["message"] as? String, "selector overlaps the toolbar")
        XCTAssertEqual(transport.drafts[0]["category"] as? String, "idea")
        XCTAssertTrue(transport.drafts[0]["contact"] is NSNull)
        XCTAssertEqual(transport.drafts[0].count, 3)
        XCTAssertFalse(form.message.isEditable)
        XCTAssertFalse(form.categoryButtons.contains { $0.isEnabled })
        XCTAssertFalse(form.contact.isEnabled); XCTAssertFalse(form.sendButton.isEnabled)
        XCTAssertEqual(form.sendButton.title, "Sending…")
        form.dismiss()
        transport.finish?(.failure(AppBridgeError.backend("Offline — try again")))
        XCTAssertEqual(form.message.string, "  selector overlaps the toolbar  ")
        XCTAssertEqual(form.status.stringValue, "Offline — try again")
        XCTAssertFalse(form.statusBox.isHidden)
        XCTAssertTrue(form.sendButton.isEnabled)
        form.contact.stringValue = " @example "; form.submit()
        XCTAssertEqual(transport.drafts[1]["contact"] as? String, "@example")
        transport.finish?(.success([:]))
        XCTAssertEqual(form.message.string, "")
        XCTAssertEqual(form.contact.stringValue, " @example ")
        XCTAssertEqual(form.status.stringValue, "Thanks — feedback sent.")
        XCTAssertFalse(form.sendButton.isEnabled)
        XCTAssertFalse(form.messagePlaceholder.isHidden, "an emptied message shows its placeholder again")
    }

    func testFixtureInvalidLimitsAndMissingContextNeverSend() throws {
        _ = NSApplication.shared
        let tokens = try XCTUnwrap(Tokens.variants["light-mustard"])
        for live in [false, true] {
            let transport = Transport()
            let form = makeForm(tokens, live: live, transport: transport)
            defer { form.dismiss() }
            form.message.string = String(repeating: "🦀", count: 8000)
            form.contact.stringValue = String(repeating: "é", count: 200)
            form.updateControls(); XCTAssertEqual(form.sendButton.isEnabled, live)
            XCTAssertEqual(form.status.stringValue, live ? "" : "Fixture mode — sending feedback is disabled.")
            form.message.string += "x"; form.submit()
            XCTAssertTrue(transport.drafts.isEmpty)
            form.message.string = "Valid message"; form.contact.stringValue += "x"; form.submit()
            XCTAssertTrue(transport.drafts.isEmpty)
            if !live {
                form.contact.stringValue = ""; form.submit()
                XCTAssertTrue(transport.drafts.isEmpty)
            }
        }
        let transport = Transport()
        transport.context = .failure(AppBridgeError.backend("Unavailable"))
        let form = makeForm(tokens, live: true, transport: transport)
        defer { form.dismiss() }
        form.message.string = "A valid draft"; form.submit()
        XCTAssertTrue(transport.drafts.isEmpty)
        XCTAssertEqual(form.sendButton.title, "Retry details")
        XCTAssertEqual(form.status.stringValue, "Unavailable")
    }

    func testDiagnosticsAppendPreservesDraftAndContactAndNeverSendsImplicitly() throws {
        _ = NSApplication.shared
        let transport = Transport()
        let form = makeForm(try XCTUnwrap(Tokens.variants["dark-mustard"]), live: true, transport: transport)
        defer { form.dismiss() }
        form.message.string = "Existing draft"
        form.contact.stringValue = "person@example.test"
        XCTAssertTrue(form.appendToMessage("Visible diagnostics"))
        XCTAssertEqual(form.message.string, "Existing draft\n\nVisible diagnostics")
        XCTAssertEqual(form.contact.stringValue, "person@example.test")
        XCTAssertTrue(transport.drafts.isEmpty, "review and copy are local until explicit Send")

        let original = String(repeating: "🦀", count: 7_997)
        form.message.string = original
        // 7,997 + two newlines + two scalars is 8,001, even though the
        // combining sequence is one grapheme. Rejection must preserve the draft.
        XCTAssertFalse(form.appendToMessage("e\u{301}"))
        XCTAssertEqual(form.message.string, original)
        // One precomposed scalar instead fits exactly at the 8,000-scalar limit.
        XCTAssertTrue(form.appendToMessage("é"))
        XCTAssertEqual(form.message.string, original + "\n\né")
        XCTAssertEqual(form.message.string.unicodeScalars.count, 8_000)
        XCTAssertFalse(form.appendToMessage("x"))
        XCTAssertEqual(form.message.string, original + "\n\né")
        XCTAssertTrue(transport.drafts.isEmpty)

        form.message.string = "Sending draft"; form.updateControls(); form.submit()
        XCTAssertTrue(form.sending)
        XCTAssertFalse(form.appendToMessage("must wait"))
        XCTAssertEqual(form.message.string, "Sending draft")
    }

    func testShippingCopyPlaceholdersAndLoadingDetails() throws {
        _ = NSApplication.shared
        let transport = Transport()
        transport.holdContext = true
        let form = makeForm(try XCTUnwrap(Tokens.variants["dark-mustard"]), live: true, transport: transport)
        defer { form.dismiss() }
        XCTAssertEqual(form.window.title, "Send Feedback")
        XCTAssertNil(form.window.sheetParent)
        XCTAssertTrue(form.window.styleMask.contains(.resizable))
        XCTAssertEqual(form.window.contentMinSize, NSSize(width: 460, height: 460))
        XCTAssertTrue(FeedbackCopy.text("intro").hasSuffix(
            "Captures sends what you type here plus the app and system details listed below."))
        XCTAssertEqual(FeedbackCopy.text("contact_help"),
                       "Optional — we may use this if we need to ask a follow-up question.")
        XCTAssertEqual(form.categoryButtons.map(\.optionTitle), ["Bug", "Idea", "Other"])
        XCTAssertEqual(form.categoryButtons[0].optionDetail, "Something is broken or unexpected")
        XCTAssertEqual(form.categoryButtons[0].accessibilityRole(), .radioButton)
        XCTAssertEqual(form.messagePlaceholder.stringValue, "What happened? What did you expect?")
        form.categoryButtons[1].performClick(nil)
        XCTAssertEqual(form.messagePlaceholder.stringValue, "What's the idea? What problem would it solve?")
        form.categoryButtons[2].performClick(nil)
        XCTAssertEqual(form.messagePlaceholder.stringValue, "What would you like us to know?")
        XCTAssertTrue(form.categoryButtons[2].active); XCTAssertFalse(form.categoryButtons[0].active)
        // Shipping shows "…" for each detail until the local context arrives.
        XCTAssertEqual(form.versionValue.stringValue, "…")
        XCTAssertEqual(form.systemValue.stringValue, "…")
        let deadline = Date().addingTimeInterval(2)
        while transport.finishContext == nil, Date() < deadline {
            RunLoop.current.run(until: Date().addingTimeInterval(0.01))
        }
        try XCTUnwrap(transport.finishContext)()
        XCTAssertEqual(form.versionValue.stringValue, "0.1.0-native")
        XCTAssertEqual(form.systemValue.stringValue, "macos · 26.0 · aarch64")
        form.message.string = "Something"; form.updateControls()
        XCTAssertTrue(form.messagePlaceholder.isHidden)
    }

    func testFeedbackStatesUseLiveComponentsAndFitInBothAppearances() throws {
        _ = NSApplication.shared
        for appearance in ["dark", "light"] {
            let transport = Transport()
            let form = makeForm(try XCTUnwrap(Tokens.variants["\(appearance)-mustard"]), live: true, transport: transport)
            defer { form.dismiss() }
            XCTAssertLessThanOrEqual(form.window.frame.height, 600)
            let document = form.document
            for child in document.subviews where !child.isHidden {
                XCTAssertTrue(document.bounds.contains(child.frame), "\(child)")
            }
            // Shipping's ≤720 px grid: Bug and Idea share a row and Other wraps
            // below Bug; right-aligned footer with the status to its left.
            let cards = form.categoryButtons.map { $0.convert($0.bounds, to: document) }
            let details = try XCTUnwrap(document.subviews.first { view in
                view.subviews.contains { ($0 as? NSTextField)?.stringValue == FeedbackCopy.text("meta_title") }
            })
            let intro = try XCTUnwrap(document.subviews.compactMap { $0 as? NSTextField }.first {
                $0.stringValue == FeedbackCopy.text("intro")
            })
            XCTAssertGreaterThan(details.frame.minY, intro.frame.maxY)
            XCTAssertLessThan(details.frame.maxY, cards[0].minY, "included details precede Category")
            XCTAssertEqual(cards[0].minY, cards[1].minY)
            XCTAssertLessThan(cards[0].maxX, cards[1].minX)
            XCTAssertEqual(cards[2].minX, cards[0].minX); XCTAssertGreaterThan(cards[2].minY, cards[0].maxY)
            XCTAssertGreaterThanOrEqual(cards[0].height, 62)
            let send = form.sendButton.frame
            XCTAssertEqual(send.maxX, document.bounds.width - 24, accuracy: 1)
            XCTAssertEqual(form.message.accessibilityLabel(), "Feedback message")
            XCTAssertEqual(form.contact.accessibilityLabel(), "Contact (optional)")
            XCTAssertFalse(form.window.isReleasedWhenClosed)
            try capture(document, "\(appearance)-empty")
            form.message.string = "The recording selector overlaps the toolbar on my second display."
            form.submit()
            try capture(document, "\(appearance)-sending")
            transport.finish?(.failure(AppBridgeError.backend("Could not reach the feedback service. Check your connection and try again.")))
            XCTAssertLessThan(form.statusBox.frame.maxX, form.sendButton.frame.minX)
            XCTAssertGreaterThan(form.statusBox.frame.height, 0)
            try capture(document, "\(appearance)-error")
            form.submit(); transport.finish?(.success([:]))
            try capture(document, "\(appearance)-sent")
        }
    }

    func testCrashReviewCardCopiesAddsAndDismissesLocally() throws {
        _ = NSApplication.shared
        let preview = try XCTUnwrap(CrashPreview([
            "title": "Captures didn’t close normally last time",
            "explanation": "A forced stop or power loss is not proof of a crash. Nothing has been sent.",
            "summary": (1...14).map { "line \($0): Captures 0.1.0 · macos 26.0 · aarch64 · unclean exit" }
                .joined(separator: "\n"),
            "unclean_exit": true, "has_exception_evidence": false,
        ]))
        for appearance in ["dark", "light"] {
            let transport = Transport()
            let form = makeForm(try XCTUnwrap(Tokens.variants["\(appearance)-mustard"]), live: true, transport: transport)
            defer { form.dismiss() }
            form.pasteboard = NSPasteboard(name: NSPasteboard.Name("feedback-review-\(appearance)"))
            XCTAssertTrue(form.reviewCard.isHidden, "no review without retained evidence")
            var dismissals = 0
            var dismissError: Error?
            form.setReview(preview) {
                dismissals += 1
                if let dismissError { throw dismissError }
            }
            let document = form.document
            XCTAssertFalse(form.reviewCard.isHidden)
            let details = try XCTUnwrap(document.subviews.first { view in
                view.subviews.contains { ($0 as? NSTextField)?.stringValue == FeedbackCopy.text("meta_title") }
            })
            let category = form.categoryButtons[0].convert(form.categoryButtons[0].bounds, to: document)
            XCTAssertGreaterThan(form.reviewCard.frame.minY, details.frame.maxY, "review follows the included details")
            XCTAssertLessThan(form.reviewCard.frame.maxY, category.minY, "review precedes the form")
            let texts = form.reviewCard.subviews.compactMap { ($0 as? NSTextField)?.stringValue }
            XCTAssertTrue(texts.contains(preview.title)); XCTAssertTrue(texts.contains(preview.explanation))
            XCTAssertEqual(form.reviewSummary.string, preview.summary)
            XCTAssertFalse(form.reviewSummary.isEditable)
            let summaryScroll = try XCTUnwrap(form.reviewSummary.enclosingScrollView)
            XCTAssertEqual(summaryScroll.frame.height, 128, accuracy: 0.5, "a long summary scrolls within 128 pt")
            XCTAssertEqual(form.reviewButtons.map(\.title), ["Copy summary", "Add to message", "Dismiss diagnostics"])
            for (button, icon) in zip(form.reviewButtons, ["copy", "plus", "close"]) {
                guard case .shipping(let name)? = button.icon else { return XCTFail("\(button.title) has no icon") }
                XCTAssertEqual(name, icon)
                XCTAssertGreaterThanOrEqual(form.reviewCard.bounds.width - 16, button.frame.maxX, "the row wraps inside the card")
            }
            try capture(document, "\(appearance)-review")

            form.message.string = "Existing draft"
            form.reviewButtons[0].performClick(nil)
            XCTAssertEqual(form.pasteboard.string(forType: .string), preview.summary)
            XCTAssertEqual(form.message.string, "Existing draft", "copying leaves the draft alone")
            form.reviewButtons[1].performClick(nil)
            XCTAssertEqual(form.message.string, "Existing draft\n\n" + preview.summary)
            XCTAssertTrue(form.reviewErrorBox.isHidden)
            // A draft at the limit refuses the summary and keeps itself.
            let full = String(repeating: "x", count: 8_000)
            form.message.string = full
            form.reviewButtons[1].performClick(nil)
            XCTAssertEqual(form.message.string, full)
            XCTAssertFalse(form.reviewErrorBox.isHidden)
            XCTAssertEqual(form.reviewError.stringValue, FeedbackController.reviewAddError)
            XCTAssertLessThan(form.reviewErrorBox.convert(form.reviewErrorBox.bounds, to: document).maxY, category.minY)
            dismissError = AppBridgeError.backend("The previous-session evidence was retained.")
            form.reviewButtons[2].performClick(nil)
            XCTAssertEqual(dismissals, 1)
            XCTAssertFalse(form.reviewCard.isHidden, "a failed dismissal keeps the card")
            XCTAssertEqual(form.reviewError.stringValue, "The previous-session evidence was retained.")
            try capture(document, "\(appearance)-review-error")
            dismissError = nil
            form.reviewButtons[2].performClick(nil)
            XCTAssertEqual(dismissals, 2)
            XCTAssertTrue(form.reviewCard.isHidden); XCTAssertNil(form.review)
            XCTAssertLessThan(details.frame.maxY, category.minY)
            let formTop = form.categoryButtons[0].convert(form.categoryButtons[0].bounds, to: document).minY
            XCTAssertLessThan(formTop, category.minY, "the form moves up into the dismissed card's place")
            XCTAssertTrue(transport.drafts.isEmpty, "the review never sends")
        }
    }

    func testMessageGripResizesTheBoxNeverBelowItsMinimum() throws {
        _ = NSApplication.shared
        let transport = Transport()
        let form = makeForm(try XCTUnwrap(Tokens.variants["dark-mustard"]), live: true, transport: transport)
        defer { form.dismiss() }
        let grip = try XCTUnwrap(form.messageGrip)
        let box = try XCTUnwrap(grip.superview)
        XCTAssertEqual(box.frame.height, 148)
        XCTAssertEqual(grip.frame.maxX, box.bounds.maxX); XCTAssertEqual(grip.frame.maxY, box.bounds.maxY)
        let contact = form.contact.frame.minY
        func drag(_ phase: NSEvent.EventType, y: CGFloat) -> NSEvent {
            NSEvent.mouseEvent(with: phase, location: NSPoint(x: 10, y: y), modifierFlags: [], timestamp: 0,
                               windowNumber: form.window.windowNumber, context: nil, eventNumber: 0,
                               clickCount: 1, pressure: 1)!
        }
        grip.mouseDown(with: drag(.leftMouseDown, y: 300))
        XCTAssertTrue(grip.lit)
        // Window y grows upward: 60 pt down is 60 pt taller.
        grip.mouseDragged(with: drag(.leftMouseDragged, y: 240))
        XCTAssertEqual(form.messageHeight, 208)
        XCTAssertEqual(box.frame.height, 208)
        XCTAssertEqual(form.contact.frame.minY, contact + 60, accuracy: 0.5, "the fields below move down")
        XCTAssertEqual(grip.frame.maxY, box.bounds.maxY)
        try capture(form.document, "dark-message-resized")
        grip.mouseDragged(with: drag(.leftMouseDragged, y: 500))
        XCTAssertEqual(form.messageHeight, 148, "never shorter than shipping's minimum")
        grip.mouseUp(with: drag(.leftMouseUp, y: 500))
        XCTAssertFalse(grip.lit)
        form.message.string = "Sending"; form.updateControls(); form.submit()
        XCTAssertFalse(grip.isEnabled)
        XCTAssertNil(grip.hitTest(NSPoint(x: grip.frame.midX, y: grip.frame.midY)), "no resizing while sending")
    }

    private func capture(_ view: NSView, _ state: String) throws {
        guard let directory = ProcessInfo.processInfo.environment["CAPTURES_TEST_ARTIFACTS"] else { return }
        let bitmap = try XCTUnwrap(view.bitmapImageRepForCachingDisplay(in: view.bounds))
        view.cacheDisplay(in: view.bounds, to: bitmap)
        let url = URL(fileURLWithPath: directory).appendingPathComponent("feedback-\(state).png")
        try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try XCTUnwrap(bitmap.representation(using: .png, properties: [:])).write(to: url)
    }
}
