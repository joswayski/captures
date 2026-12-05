import AppKit
import CCapturesSettings

enum FeedbackBridge {
    private static let queue = DispatchQueue(label: "es.captures.native.feedback", qos: .utility)

    /// One synchronous round trip through `captures_feedback_request_v1`.
    static func call(_ object: [String: Any]) throws -> [String: Any] {
        let data = try JSONSerialization.data(withJSONObject: object)
        let pointer = String(decoding: data, as: UTF8.self).withCString { captures_feedback_request_v1($0) }
        guard let pointer else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(pointer) }
        let responseData = Data(bytes: pointer, count: strlen(pointer))
        guard let response = try JSONSerialization.jsonObject(with: responseData) as? [String: Any],
              let ok = response["ok"] as? Bool else { throw AppBridgeError.invalidResponse }
        guard ok else { throw AppBridgeError.backend(response.string("error", "Feedback could not be sent.")) }
        guard let value = response["result"] as? [String: Any] else { throw AppBridgeError.invalidResponse }
        return value
    }

    static func request(_ object: [String: Any], completion: @escaping (Result<[String: Any], Error>) -> Void) {
        queue.async {
            let result = Result { try call(object) }
            DispatchQueue.main.async { completion(result) }
        }
    }

    static func flush() { queue.sync {} }
}

/// Shipping `Feedback.tsx` copy, placeholders and limits, shared with the wgpu
/// host through `captures_app::feedback` (the bridge's local `copy` operation).
enum FeedbackCopy {
    struct Category {
        let id: String
        let label: String
        let detail: String
        let placeholder: String
    }

    static let values: [String: Any] = {
        do { return try FeedbackBridge.call(["operation": "copy"]) } catch {
            preconditionFailure("Feedback copy is unavailable: \(error)")
        }
    }()

    static func text(_ key: String) -> String { values.string(key) }
    static func number(_ key: String) -> CGFloat { CGFloat((values[key] as? NSNumber)?.doubleValue ?? 0) }
    static func limit(_ key: String) -> Int { (values[key] as? NSNumber)?.intValue ?? 0 }

    static let categories: [Category] = ((values["categories"] as? [[String: Any]]) ?? []).map {
        Category(id: $0.string("id"), label: $0.string("label"), detail: $0.string("description"),
                 placeholder: $0.string("placeholder"))
    }
}

/// A label that never takes clicks, e.g. the message placeholder drawn over
/// the text view.
final class FeedbackPassthroughLabel: NSTextField {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// Shipping `.ui-input` text: horizontal padding and vertical centering for the
/// borderless Contact field, while drawing and while editing.
final class FeedbackFieldCell: NSTextFieldCell {
    var horizontalInset: CGFloat = 12
    private var editingOrSelecting = false

    override func drawingRect(forBounds rect: NSRect) -> NSRect {
        var frame = super.drawingRect(forBounds: rect)
        guard !editingOrSelecting else { return frame }
        frame = frame.insetBy(dx: horizontalInset, dy: 0)
        let lineHeight = ceil((font?.ascender ?? 10) - (font?.descender ?? -3) + (font?.leading ?? 0))
        if lineHeight < frame.height {
            frame.origin.y += (frame.height - lineHeight) / 2
            frame.size.height = lineHeight
        }
        return frame
    }

    override func select(withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText,
                         delegate: Any?, start selStart: Int, length selLength: Int) {
        let frame = drawingRect(forBounds: rect)
        editingOrSelecting = true
        super.select(withFrame: frame, in: controlView, editor: textObj, delegate: delegate,
                     start: selStart, length: selLength)
        editingOrSelecting = false
    }

    override func edit(withFrame rect: NSRect, in controlView: NSView, editor textObj: NSText,
                       delegate: Any?, event: NSEvent?) {
        let frame = drawingRect(forBounds: rect)
        editingOrSelecting = true
        super.edit(withFrame: frame, in: controlView, editor: textObj, delegate: delegate, event: event)
        editingOrSelecting = false
    }
}

/// One shipping `.feedback-category` radio card: a label over a description.
final class FeedbackCategoryButton: PreferenceHoverButton {
    var tokens: Tokens { didSet { needsDisplay = true } }
    let optionTitle: String
    let optionDetail: String
    var active = false { didSet { setAccessibilityValue(active); needsDisplay = true } }

    init(_ category: FeedbackCopy.Category, tokens: Tokens, onPress: @escaping () -> Void) {
        self.tokens = tokens; optionTitle = category.label; optionDetail = category.detail
        super.init(frame: .zero)
        title = category.label; actionBlock = onPress
        configure(label: category.label, role: .radioButton)
        setAccessibilityHelp(category.detail)
        setAccessibilityValue(false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    private var padding: CGFloat { tokens.number("s-4") }
    private var titleFont: NSFont { .capturesUI(ofSize: tokens.number("text-md"), weight: .medium) }
    private var detailFont: NSFont { .capturesUI(ofSize: tokens.number("text-xs")) }

    /// The card height for `width`, at least shipping's 62 pt.
    func fittingHeight(width: CGFloat) -> CGFloat {
        let textWidth = max(1, width - padding * 2)
        return max(62, padding * 2 + FeedbackController.textHeight(optionTitle, font: titleFont, width: textWidth)
            + 3 + FeedbackController.textHeight(optionDetail, font: detailFont, width: textWidth))
    }

    override func draw(_ dirtyRect: NSRect) {
        let alpha: CGFloat = isEnabled ? 1 : 0.55
        let radius = tokens.number("r-md")
        let hover = isEnabled && hovered && !active
        let fill = active ? "surface-selected" : hover ? "surface-hover" : "surface-canvas"
        let border = active ? "theme-accent" : hover ? "border-strong" : "border"
        // Shipping's 1 pt border plus a 1 pt inset accent shadow when active.
        let width: CGFloat = active ? 2 : 1
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: width / 2, dy: width / 2),
                                xRadius: radius, yRadius: radius)
        tokens.color(fill).faded(alpha).setFill(); path.fill()
        tokens.color(border).faded(alpha).setStroke(); path.lineWidth = width; path.stroke()
        let textWidth = max(1, bounds.width - padding * 2)
        let titleHeight = FeedbackController.textHeight(optionTitle, font: titleFont, width: textWidth)
        (optionTitle as NSString).draw(with: NSRect(x: padding, y: padding, width: textWidth, height: titleHeight),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: titleFont, .foregroundColor: tokens.color("text").faded(alpha)])
        let detailTop = padding + titleHeight + 3
        (optionDetail as NSString).draw(with: NSRect(x: padding, y: detailTop, width: textWidth,
                                                     height: max(0, bounds.height - detailTop)),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: detailFont, .foregroundColor: tokens.color("text-subtle").faded(alpha)])
        if isFocused { drawFocusRing(tokens, in: bounds, radius: radius) }
    }
}

/// Shipping `.feedback-submit`: the one accent action, dimmed while disabled.
final class FeedbackSendButton: PreferenceHoverButton {
    var tokens: Tokens { didSet { needsDisplay = true } }

    init(tokens: Tokens, onPress: @escaping () -> Void) {
        self.tokens = tokens
        super.init(frame: .zero)
        title = FeedbackCopy.text("send"); actionBlock = onPress
        configure(label: title, role: .button)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    var labelFont: NSFont { .capturesUI(ofSize: tokens.number("text-md"), weight: .semibold) }

    func fittingWidth() -> CGFloat {
        ceil((title as NSString).size(withAttributes: [.font: labelFont]).width) + tokens.number("s-6") * 2
    }

    override func draw(_ dirtyRect: NSRect) {
        let alpha: CGFloat = isEnabled ? 1 : 0.45
        let radius = tokens.number("r-md")
        let path = NSBezierPath(roundedRect: bounds, xRadius: radius, yRadius: radius)
        tokens.color(isEnabled && (hovered || cell?.isHighlighted == true) ? "theme-accent-hover" : "theme-accent")
            .faded(alpha).setFill()
        path.fill()
        let attributes: [NSAttributedString.Key: Any] = [
            .font: labelFont, .foregroundColor: tokens.color("theme-accent-ink").faded(alpha),
        ]
        let size = (title as NSString).size(withAttributes: attributes)
        (title as NSString).draw(at: NSPoint(x: (bounds.width - size.width) / 2, y: (bounds.height - size.height) / 2),
                                 withAttributes: attributes)
        if isFocused { drawFocusRing(tokens, in: bounds.insetBy(dx: -2, dy: -2), radius: radius + 2) }
    }
}

/// The message field; reports focus so its border can follow `:focus`.
final class FeedbackTextView: NSTextView {
    var focusChanged: ((Bool) -> Void)?
    /// Like shipping's <textarea>, Tab and Shift-Tab move focus instead of
    /// inserting a tab character.
    override func insertTab(_ sender: Any?) { window?.selectKeyView(following: self) }
    override func insertBacktab(_ sender: Any?) { window?.selectKeyView(preceding: self) }
    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { focusChanged?(true) }
        return accepted
    }
    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        if accepted { focusChanged?(false) }
        return accepted
    }
}

/// Reports every size change so the form can reflow, like shipping's window.
final class FeedbackScrollView: NSScrollView {
    var onResize: (() -> Void)?
    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        onResize?()
    }
}

/// Shipping's `resize: vertical` message grip, as Win32 draws it: Chromium's
/// two diagonal strokes in the box's bottom-right corner, darker on hover or
/// drag, with a vertical resize cursor. Dragging reports the new box height.
final class FeedbackResizeGrip: NSView {
    static let side: CGFloat = 14
    var tokens: Tokens { didSet { needsDisplay = true } }
    var isEnabled = true { didSet { window?.invalidateCursorRects(for: self); needsDisplay = true } }
    /// The box's height when a drag begins.
    var currentHeight: () -> CGFloat = { FeedbackController.messageMinHeight }
    private let resize: (CGFloat) -> Void
    private var drag: (startY: CGFloat, height: CGFloat)?
    private var hovered = false
    private var tracking: NSTrackingArea?

    init(tokens: Tokens, resize: @escaping (CGFloat) -> Void) {
        self.tokens = tokens; self.resize = resize
        super.init(frame: NSRect(x: 0, y: 0, width: Self.side, height: Self.side))
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var isFlipped: Bool { true }
    var lit: Bool { isEnabled && (hovered || drag != nil) }

    override func resetCursorRects() {
        if isEnabled { addCursorRect(bounds, cursor: .resizeUpDown) }
    }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area); tracking = area
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }
    override func hitTest(_ point: NSPoint) -> NSView? { isEnabled ? super.hitTest(point) : nil }

    override func mouseDown(with event: NSEvent) {
        guard isEnabled else { return }
        drag = (event.locationInWindow.y, currentHeight()); needsDisplay = true
    }
    override func mouseDragged(with event: NSEvent) {
        guard let drag else { return }
        // Window coordinates grow upward: dragging down makes the box taller.
        resize(drag.height + drag.startY - event.locationInWindow.y)
    }
    override func mouseUp(with event: NSEvent) { drag = nil; needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        tokens.color(lit ? "text-muted" : "text-faint").setStroke()
        for inset in [3.5, 7.5] as [CGFloat] {
            let stroke = NSBezierPath()
            stroke.move(to: NSPoint(x: bounds.maxX - 3, y: bounds.minY + inset))
            stroke.line(to: NSPoint(x: bounds.minX + inset, y: bounds.maxY - 3))
            stroke.lineWidth = 1; stroke.lineCapStyle = .round
            stroke.stroke()
        }
    }
}

/// Shipping `Feedback.tsx` in its own window. Retained by the workbench, so
/// closing/reopening preserves the draft and any in-flight request. No network
/// call happens until explicit Send.
final class FeedbackController: NSObject, NSTextViewDelegate, NSTextFieldDelegate, NSWindowDelegate {
    typealias Request = ([String: Any], @escaping (Result<[String: Any], Error>) -> Void) -> Void
    let window: NSWindow
    let scrollView = FeedbackScrollView()
    let document = Surface()
    let message = FeedbackTextView()
    let contact = NSTextField(string: "")
    private(set) var categoryButtons: [FeedbackCategoryButton] = []
    private(set) var selectedCategory = 0
    private(set) var sendButton: FeedbackSendButton!
    private(set) var sending = false
    let status = NSTextField(wrappingLabelWithString: "")
    let statusBox = Surface()
    let messagePlaceholder = FeedbackPassthroughLabel(labelWithString: "")
    let versionValue = NSTextField(wrappingLabelWithString: FeedbackCopy.text("loading"))
    let systemValue = NSTextField(wrappingLabelWithString: FeedbackCopy.text("loading"))
    private let eyebrow = NSTextField(labelWithString: FeedbackCopy.text("eyebrow").uppercased())
    private let heading = NSTextField(labelWithString: FeedbackCopy.text("title"))
    private let intro = NSTextField(wrappingLabelWithString: FeedbackCopy.text("intro"))
    private let formCard = Surface()
    private let metaCard = Surface()
    private let categoryLabel = NSTextField(labelWithString: FeedbackCopy.text("category_label"))
    private let categoryGroup = Surface()
    private let messageLabel = NSTextField(labelWithString: FeedbackCopy.text("message_label"))
    private let messageScroll = NSScrollView()
    /// Carries the message field's border, radius and fill: an
    /// `NSScrollView`'s own layer styling does not draw reliably.
    private let messageBox = Surface()
    private let contactLabel = NSTextField(labelWithString: FeedbackCopy.text("contact_label"))
    private let optionalBadge = NSTextField(labelWithString: FeedbackCopy.text("optional_badge").uppercased())
    private let contactHelp = NSTextField(wrappingLabelWithString: FeedbackCopy.text("contact_help"))
    private let metaTitle = NSTextField(labelWithString: FeedbackCopy.text("meta_title"))
    private let versionLabel = NSTextField(labelWithString: FeedbackCopy.text("app_version_label"))
    private let systemLabel = NSTextField(labelWithString: FeedbackCopy.text("system_label"))
    private var rules: [Surface] = []
    private let request: Request
    private let live: Bool
    private var contextReady = false
    private var contextError = false
    private var sent = false
    private var failure: String?
    private var messageFocused = false
    private var tokens: Tokens
    private var laidOutWidth: CGFloat = -1
    private let messageLimit = FeedbackCopy.limit("message_limit")
    private let contactLimit = FeedbackCopy.limit("contact_limit")
    /// `.feedback-message { min-height: 148px }`; its resize grip drags it taller.
    static let messageMinHeight: CGFloat = 148
    private(set) var messageHeight = FeedbackController.messageMinHeight
    private(set) var messageGrip: FeedbackResizeGrip!

    /// The native hosts' previous-session review (not in Tauri), as GTK's and
    /// Win32's `.feedback-review`: shown while the last session did not close
    /// normally, until dismissed. Nothing reaches the message unless asked.
    private(set) var review: CrashPreview?
    private var dismissReview: () throws -> Void = {}
    let reviewCard = Surface()
    private let reviewTitle = NSTextField(wrappingLabelWithString: "")
    private let reviewExplanation = NSTextField(wrappingLabelWithString: "")
    private let reviewSummaryScroll = NSScrollView()
    let reviewSummary = NSTextView()
    private(set) var reviewButtons: [CaptureButton] = []
    let reviewError = NSTextField(wrappingLabelWithString: "")
    let reviewErrorBox = Surface()
    var pasteboard = NSPasteboard.general
    /// Parallel actions, each with its leading shipping icon.
    static let reviewActions = [("copy", "Copy summary"), ("plus", "Add to message"),
                                ("close", "Dismiss diagnostics")]
    /// GTK's and Win32's refusal when the summary cannot be added.
    static let reviewAddError = "Wait for the current send to finish, or shorten the message below 8,000 characters."
    /// The summary scroller's maximum height, as GTK's `max_content_height`.
    private static let reviewSummaryMax: CGFloat = 128
    /// `.ui-btn svg`: 15 pt leading icons.
    private static let reviewIconSide: CGFloat = 15

    init(tokens: Tokens, live: Bool, request: @escaping Request = FeedbackBridge.request) {
        self.tokens = tokens; self.live = live; self.request = request
        let size = NSSize(width: FeedbackCopy.number("window_width"), height: FeedbackCopy.number("window_height"))
        window = NSWindow(contentRect: NSRect(origin: .zero, size: size),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable],
                          backing: .buffered, defer: false)
        super.init()
        window.isReleasedWhenClosed = false
        window.title = FeedbackCopy.text("window_title"); window.delegate = self
        window.contentMinSize = NSSize(width: FeedbackCopy.number("window_min_width"),
                                       height: FeedbackCopy.number("window_min_height"))
        scrollView.hasVerticalScroller = true; scrollView.autohidesScrollers = true
        scrollView.useTokenScrollers(tokens)
        scrollView.borderType = .noBorder; scrollView.drawsBackground = true
        scrollView.documentView = document
        window.contentView = scrollView
        build()
        restyle(tokens)
        scrollView.onResize = { [weak self] in self?.layoutForm() }
        layoutForm()
        loadContext()
    }

    // MARK: Structure

    private func build() {
        for view in [eyebrow, heading, intro, metaCard, reviewCard, formCard, statusBox] as [NSView] { document.addSubview(view) }
        buildReview()
        formCard.addSubview(categoryLabel)
        categoryGroup.setAccessibilityElement(true)
        categoryGroup.setAccessibilityRole(.radioGroup)
        categoryGroup.setAccessibilityLabel(FeedbackCopy.text("category_label"))
        formCard.addSubview(categoryGroup)
        for (index, category) in FeedbackCopy.categories.enumerated() {
            let button = FeedbackCategoryButton(category, tokens: tokens) { [weak self] in self?.selectCategory(index) }
            button.active = index == selectedCategory
            categoryGroup.addSubview(button); categoryButtons.append(button)
        }
        messageLabel.identifier = NSUserInterfaceItemIdentifier("feedback-message-label")
        formCard.addSubview(messageLabel)
        messageScroll.hasVerticalScroller = true; messageScroll.autohidesScrollers = true
        messageScroll.useTokenScrollers(tokens)
        messageScroll.borderType = .noBorder; messageScroll.drawsBackground = false
        messageScroll.wantsLayer = true
        message.isRichText = false; message.isVerticallyResizable = true
        message.isHorizontallyResizable = false; message.allowsUndo = true
        message.textContainer?.widthTracksTextView = true
        message.textContainerInset = NSSize(width: tokens.number("s-5") - 5, height: tokens.number("s-4"))
        message.drawsBackground = false
        message.delegate = self; message.setAccessibilityLabel("Feedback message")
        message.focusChanged = { [weak self] focused in
            self?.messageFocused = focused; self?.updateFieldBorders()
        }
        messagePlaceholder.isBordered = false; messagePlaceholder.drawsBackground = false
        messagePlaceholder.setAccessibilityElement(false)
        message.addSubview(messagePlaceholder)
        messageScroll.documentView = message
        messageBox.wantsLayer = true
        messageBox.addSubview(messageScroll)
        // Shipping's `resize: vertical` textarea grip, above the text.
        messageGrip = FeedbackResizeGrip(tokens: tokens) { [weak self] height in
            self?.resizeMessage(to: height)
        }
        messageGrip.currentHeight = { [weak self] in self?.messageHeight ?? FeedbackController.messageMinHeight }
        messageBox.addSubview(messageGrip)
        formCard.addSubview(messageBox)
        formCard.addSubview(contactLabel)
        optionalBadge.alignment = .center; optionalBadge.wantsLayer = true
        optionalBadge.setAccessibilityElement(false)
        formCard.addSubview(optionalBadge)
        let cell = FeedbackFieldCell(textCell: "")
        cell.isEditable = true; cell.isSelectable = true; cell.isScrollable = true
        cell.usesSingleLineMode = true; cell.wraps = false
        contact.cell = cell
        contact.isBordered = false; contact.drawsBackground = false; contact.focusRingType = .none
        contact.wantsLayer = true
        contact.placeholderString = FeedbackCopy.text("contact_placeholder")
        contact.delegate = self; contact.setAccessibilityLabel("Contact (optional)")
        formCard.addSubview(contact)
        formCard.addSubview(contactHelp)
        for view in [metaTitle, versionLabel, versionValue, systemLabel, systemValue] { metaCard.addSubview(view) }
        for _ in 0..<3 {
            let rule = Surface(); rule.wantsLayer = true; rules.append(rule)
        }
        formCard.addSubview(rules[0]); formCard.addSubview(rules[1]); metaCard.addSubview(rules[2])
        status.maximumNumberOfLines = 0
        statusBox.wantsLayer = true; statusBox.addSubview(status)
        sendButton = FeedbackSendButton(tokens: tokens) { [weak self] in
            guard let self else { return }
            if self.contextError { self.loadContext() } else { self.submit() }
        }
        document.addSubview(sendButton)
        for card in [formCard, metaCard, reviewCard] { card.wantsLayer = true }
        updatePlaceholder()
    }

    private func buildReview() {
        reviewCard.isHidden = true
        reviewCard.identifier = NSUserInterfaceItemIdentifier("feedback-review")
        for label in [reviewTitle, reviewExplanation, reviewError] { label.maximumNumberOfLines = 0 }
        // Mouse-selectable for copying a part; Copy summary and Add to
        // message carry the same text for keyboard users.
        reviewSummary.isEditable = false; reviewSummary.isSelectable = true
        reviewSummary.isRichText = false; reviewSummary.drawsBackground = false
        reviewSummary.textContainerInset = .zero
        reviewSummary.textContainer?.lineFragmentPadding = 2
        reviewSummary.textContainer?.widthTracksTextView = true
        reviewSummary.isVerticallyResizable = true; reviewSummary.isHorizontallyResizable = false
        reviewSummary.setAccessibilityLabel("Diagnostic summary")
        reviewSummaryScroll.hasVerticalScroller = true; reviewSummaryScroll.autohidesScrollers = true
        reviewSummaryScroll.useTokenScrollers(tokens)
        reviewSummaryScroll.borderType = .noBorder; reviewSummaryScroll.drawsBackground = false
        reviewSummaryScroll.documentView = reviewSummary
        reviewErrorBox.wantsLayer = true; reviewErrorBox.isHidden = true
        reviewErrorBox.addSubview(reviewError)
        reviewButtons = Self.reviewActions.enumerated().map { index, action in
            let button = CaptureButton(action.1, frame: .zero, tokens: tokens) { [weak self] in
                self?.reviewAction(index)
            }
            button.icon = .shipping(action.0)
            button.iconSide = Self.reviewIconSide; button.iconStrokeWidth = 1.7
            return button
        }
        for view in [reviewTitle, reviewExplanation, reviewSummaryScroll] as [NSView] + reviewButtons + [reviewErrorBox] {
            reviewCard.addSubview(view)
        }
    }

    /// Show `preview`'s review card, or hide it for nil. `dismiss` discards
    /// the retained evidence when the user dismisses the card.
    func setReview(_ preview: CrashPreview?, dismiss: @escaping () throws -> Void) {
        if preview != review { setReviewError(nil) }
        review = preview; dismissReview = dismiss
        reviewTitle.stringValue = preview?.title ?? ""
        reviewExplanation.stringValue = preview?.explanation ?? ""
        reviewSummary.string = preview?.summary ?? ""
        reviewCard.isHidden = preview == nil
        if laidOutWidth >= 0 { layoutForm() }
    }

    /// Copy summary, Add to message or Dismiss diagnostics.
    func reviewAction(_ index: Int) {
        guard let review else { return }
        switch index {
        case 0:
            pasteboard.clearContents(); pasteboard.setString(review.summary, forType: .string)
        case 1:
            setReviewError(appendToMessage(review.summary) ? nil : Self.reviewAddError)
        default:
            do {
                try dismissReview()
                if let responder = window.firstResponder as? CaptureButton, reviewButtons.contains(responder) {
                    window.makeFirstResponder(nil)
                }
                self.review = nil; reviewCard.isHidden = true; setReviewError(nil)
            } catch { setReviewError(error.localizedDescription) }
        }
        layoutForm()
    }

    private func setReviewError(_ text: String?) {
        reviewError.stringValue = text ?? ""
        reviewErrorBox.isHidden = text == nil
    }

    /// The grip's drag: the box grows (never under its minimum) and the page
    /// grows with it.
    private func resizeMessage(to height: CGFloat) {
        let clamped = max(Self.messageMinHeight, height.rounded())
        guard clamped != messageHeight else { return }
        messageHeight = clamped
        layoutForm()
    }

    // MARK: Presentation

    /// Shipping `show_feedback`: reuse and focus the one window.
    func present() {
        if !window.isVisible { window.center() }
        window.makeKeyAndOrderFront(nil)
        if window.firstResponder == nil || window.firstResponder === window { window.makeFirstResponder(message) }
        NSApp.activate(ignoringOtherApps: true)
    }

    /// Closed with nothing to lose (no draft, no send in flight): the owner
    /// may release the window, as it does Preferences.
    var didClose: () -> Void = {}

    func dismiss() {
        window.orderOut(nil)
        // A typed draft stays for the next open; otherwise free the window
        // once AppKit finishes hiding it.
        DispatchQueue.main.async { [weak self] in
            guard let self, !self.window.isVisible, !self.sending,
                  self.message.string.isEmpty, self.contact.stringValue.isEmpty else { return }
            self.didClose()
        }
    }

    /// Adds only visible text to the editable draft. Diagnostics are never a
    /// hidden submit field.
    @discardableResult func appendToMessage(_ text: String) -> Bool {
        guard !sending else { return false }
        let separator = message.string.isEmpty ? "" : "\n\n"
        let combined = message.string + separator + text
        guard combined.unicodeScalars.count <= messageLimit else { return false }
        message.string = combined
        failure = nil; sent = false; updateControls()
        return true
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool { dismiss(); return false }

    func restyle(_ tokens: Tokens) {
        self.tokens = tokens
        let dark = tokens.color("text").brightnessComponent > 0.5
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        scrollView.backgroundColor = tokens.color("surface-canvas")
        restyleTokenScrollers(in: scrollView, tokens)
        document.wantsLayer = true; document.layer?.backgroundColor = tokens.color("surface-canvas").cgColor
        func style(_ label: NSTextField, size: String, color: String, weight: NSFont.Weight = .regular) {
            label.font = .capturesUI(ofSize: tokens.number(size), weight: weight)
            label.textColor = tokens.color(color)
        }
        style(eyebrow, size: "text-2xs", color: "text-subtle", weight: .semibold)
        eyebrow.attributedStringValue = NSAttributedString(string: FeedbackCopy.text("eyebrow").uppercased(), attributes: [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold),
            .foregroundColor: tokens.color("text-subtle"), .kern: tokens.number("text-2xs") * 0.04,
        ])
        style(heading, size: "text-2xl", color: "text", weight: .semibold)
        style(intro, size: "text-sm", color: "text-subtle")
        for label in [categoryLabel, messageLabel, contactLabel] { style(label, size: "text-sm", color: "text-muted", weight: .medium) }
        style(optionalBadge, size: "text-2xs", color: "text-subtle", weight: .medium)
        let centred = NSMutableParagraphStyle(); centred.alignment = .center
        optionalBadge.attributedStringValue = NSAttributedString(string: FeedbackCopy.text("optional_badge").uppercased(), attributes: [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-2xs"), weight: .medium), .paragraphStyle: centred,
            .foregroundColor: tokens.color("text-subtle"), .kern: tokens.number("text-2xs") * 0.04,
        ])
        optionalBadge.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
        style(contactHelp, size: "text-sm", color: "text-subtle")
        style(metaTitle, size: "text-md", color: "text", weight: .medium)
        for label in [versionLabel, systemLabel] { style(label, size: "text-sm", color: "text-subtle") }
        for value in [versionValue, systemValue] {
            value.font = .capturesMono(ofSize: tokens.number("text-sm"), weight: .regular)
            value.textColor = tokens.color("text")
        }
        style(reviewTitle, size: "text-md", color: "text", weight: .medium)
        style(reviewExplanation, size: "text-sm", color: "text-subtle")
        reviewSummary.font = .capturesMono(ofSize: tokens.number("text-sm"), weight: .regular)
        reviewSummary.textColor = tokens.color("text")
        restyleTokenScrollers(in: reviewSummaryScroll, tokens)
        style(reviewError, size: "text-sm", color: "danger-text")
        reviewErrorBox.layer?.cornerRadius = tokens.number("r-md")
        reviewErrorBox.layer?.backgroundColor = tokens.color("danger-surface").cgColor
        for button in reviewButtons { button.tokens = tokens }
        messageGrip.tokens = tokens
        for card in [formCard, metaCard, reviewCard] {
            card.layer?.cornerRadius = tokens.number("r-xl")
            card.layer?.backgroundColor = tokens.color("surface-raised").cgColor
            card.layer?.borderWidth = 1; card.layer?.borderColor = tokens.color("border-subtle").cgColor
            card.layer?.shadowColor = NSColor.black.cgColor
            card.layer?.shadowOpacity = dark ? 0.32 : 0.08
            card.layer?.shadowRadius = dark ? 3 : 1.5
            card.layer?.shadowOffset = NSSize(width: 0, height: dark ? -2 : -1)
        }
        for rule in rules { rule.layer?.backgroundColor = tokens.color("border-subtle").cgColor }
        message.textColor = tokens.color("text")
        message.insertionPointColor = tokens.color("text")
        message.font = .capturesUI(ofSize: tokens.number("text-md"))
        messagePlaceholder.font = .capturesUI(ofSize: tokens.number("text-md"))
        messagePlaceholder.textColor = tokens.color("text-faint")
        contact.font = .capturesUI(ofSize: tokens.number("text-md"))
        contact.textColor = tokens.color("text")
        (contact.cell as? FeedbackFieldCell)?.horizontalInset = tokens.number("s-5")
        contact.placeholderAttributedString = NSAttributedString(string: FeedbackCopy.text("contact_placeholder"), attributes: [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-md")), .foregroundColor: tokens.color("text-faint"),
        ])
        for field in [messageBox as NSView, contact] {
            field.layer?.cornerRadius = tokens.number("r-md")
            field.layer?.backgroundColor = tokens.color("surface-field").cgColor
            field.layer?.borderWidth = 1
        }
        status.font = .capturesUI(ofSize: tokens.number("text-sm"))
        statusBox.layer?.cornerRadius = tokens.number("r-md")
        for button in categoryButtons { button.tokens = tokens }
        sendButton.tokens = tokens
        updateFieldBorders()
        updateStatus()
        laidOutWidth = -1
        layoutForm()
    }

    // MARK: Layout

    static func textHeight(_ text: String, font: NSFont, width: CGFloat) -> CGFloat {
        guard !text.isEmpty else { return 0 }
        let bounds = (text as NSString).boundingRect(
            with: NSSize(width: max(1, width - 4), height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading], attributes: [.font: font])
        return ceil(bounds.height) + 2
    }

    private func height(_ label: NSTextField, width: CGFloat) -> CGFloat {
        Self.textHeight(label.stringValue, font: label.font ?? .capturesUI(ofSize: 12), width: width)
    }

    /// Shipping `.feedback` / `.feedback-shell`: a centered 640 pt column with
    /// `--s-9`/`--s-8`/`--s-11` padding, two settings cards and the footer.
    func layoutForm() {
        let width = scrollView.contentSize.width
        guard width > 0 else { return }
        let s = { (name: String) in self.tokens.number(name) }
        let shell = min(width - s("s-8") * 2, FeedbackCopy.number("shell_max_width"))
        let x = (width - shell) / 2
        var y = s("s-9")
        eyebrow.frame = NSRect(x: x, y: y, width: shell, height: height(eyebrow, width: shell))
        y = eyebrow.frame.maxY + s("s-2")
        heading.frame = NSRect(x: x, y: y, width: shell, height: height(heading, width: shell))
        y = heading.frame.maxY + s("s-4")
        let zero = ("0" as NSString).size(withAttributes: [.font: intro.font ?? NSFont.capturesUI(ofSize: s("text-sm"))]).width
        let introWidth = min(shell, ceil(56 * zero))
        intro.frame = NSRect(x: x, y: y, width: introWidth, height: height(intro, width: introWidth))
        y = intro.frame.maxY + s("s-6")

        let pad = s("s-6"), inner = shell - pad * 2
        // "Included automatically" comes before every editable field.
        var my = pad
        metaTitle.frame = NSRect(x: pad, y: my, width: inner, height: height(metaTitle, width: inner))
        my = metaTitle.frame.maxY + s("s-4")
        rules[2].frame = NSRect(x: pad, y: my, width: inner, height: 1)
        my += 1 + s("s-5")
        let valueX = pad + 112 + s("s-4"), valueWidth = max(1, shell - pad - valueX)
        for (label, value) in [(versionLabel, versionValue), (systemLabel, systemValue)] {
            let rowHeight = max(height(label, width: 112), height(value, width: valueWidth))
            label.frame = NSRect(x: pad, y: my, width: 112, height: rowHeight)
            value.frame = NSRect(x: valueX, y: my, width: valueWidth, height: rowHeight)
            my += rowHeight + s("s-3")
        }
        metaCard.frame = NSRect(x: x, y: y, width: shell, height: my - s("s-3") + pad)
        y = metaCard.frame.maxY + s("s-6")
        if !reviewCard.isHidden {
            reviewCard.frame = NSRect(x: x, y: y, width: shell, height: layoutReview(pad: pad, inner: inner))
            y = reviewCard.frame.maxY + s("s-6")
        }

        // Form card: Category, Message, Contact separated by subtle rules.
        var cy = pad
        categoryLabel.frame = NSRect(x: pad, y: cy, width: inner, height: height(categoryLabel, width: inner))
        cy = categoryLabel.frame.maxY + s("s-3")
        let gap = s("s-3")
        // Shipping `@media (max-width: 720px)`: two columns, Other wraps.
        let columns = width <= 720 ? 2 : 3
        let cardWidth = floor((inner - gap * CGFloat(columns - 1)) / CGFloat(columns))
        let cardHeight = categoryButtons.map { $0.fittingHeight(width: cardWidth) }.max() ?? 62
        let rows = (categoryButtons.count + columns - 1) / columns
        categoryGroup.frame = NSRect(x: pad, y: cy, width: inner,
                                     height: CGFloat(rows) * cardHeight + CGFloat(rows - 1) * gap)
        for (index, button) in categoryButtons.enumerated() {
            let column = index % columns, row = index / columns
            let left = CGFloat(column) * (cardWidth + gap)
            let lastInRow = column == columns - 1
            button.frame = NSRect(x: left, y: CGFloat(row) * (cardHeight + gap),
                                  width: lastInRow ? inner - left : cardWidth, height: cardHeight)
        }
        cy = categoryGroup.frame.maxY + s("s-5")
        rules[0].frame = NSRect(x: pad, y: cy, width: inner, height: 1)
        cy += 1 + s("s-5")
        messageLabel.frame = NSRect(x: pad, y: cy, width: inner, height: height(messageLabel, width: inner))
        cy = messageLabel.frame.maxY + s("s-3")
        messageBox.frame = NSRect(x: pad, y: cy, width: inner, height: messageHeight)
        messageBox.layer?.masksToBounds = true
        messageScroll.frame = messageBox.bounds.insetBy(dx: 1, dy: 1)
        let grip = FeedbackResizeGrip.side
        messageGrip.frame = NSRect(x: inner - grip, y: messageHeight - grip, width: grip, height: grip)
        let messageWidth = messageScroll.contentSize.width
        if message.frame.width != messageWidth || message.frame.height < messageScroll.contentSize.height {
            message.frame = NSRect(x: 0, y: 0, width: messageWidth,
                                   height: max(message.frame.height, messageScroll.contentSize.height))
        }
        message.minSize = NSSize(width: 0, height: messageScroll.contentSize.height)
        message.maxSize = NSSize(width: messageWidth, height: .greatestFiniteMagnitude)
        let padding = message.textContainer?.lineFragmentPadding ?? 5
        let placeholderX = message.textContainerInset.width + padding
        let placeholderWidth = max(1, messageWidth - placeholderX * 2)
        messagePlaceholder.frame = NSRect(x: placeholderX, y: message.textContainerInset.height,
            width: placeholderWidth, height: height(messagePlaceholder, width: placeholderWidth))
        cy = messageBox.frame.maxY + s("s-5")
        rules[1].frame = NSRect(x: pad, y: cy, width: inner, height: 1)
        cy += 1 + s("s-5")
        contactLabel.frame = NSRect(x: pad, y: cy, width: inner, height: height(contactLabel, width: inner))
        // A label draws its text 2 pt in from its frame.
        let labelText = ceil(contactLabel.attributedStringValue.size().width) + 2
        let badgeSize = optionalBadge.attributedStringValue.size()
        // Shipping `.feedback-optional`: 1 px × `--s-3` padding, `--s-2` after the label.
        let badgeHeight = ceil(badgeSize.height) + 2
        optionalBadge.frame = NSRect(x: pad + labelText + s("s-2"),
            y: contactLabel.frame.midY - badgeHeight / 2,
            width: ceil(badgeSize.width) + s("s-3") * 2, height: badgeHeight)
        optionalBadge.layer?.cornerRadius = badgeHeight / 2
        cy = contactLabel.frame.maxY + s("s-3")
        contact.frame = NSRect(x: pad, y: cy, width: inner, height: s("h-lg"))
        cy = contact.frame.maxY + s("s-3")
        contactHelp.frame = NSRect(x: pad, y: cy, width: inner, height: height(contactHelp, width: inner))
        cy = contactHelp.frame.maxY + pad
        formCard.frame = NSRect(x: x, y: y, width: shell, height: cy)
        y = formCard.frame.maxY + s("s-6")

        // `.feedback-actions`: Send on the right, the status filling the rest.
        let buttonWidth = sendButton.fittingWidth(), buttonHeight = s("h-lg")
        let statusWidth = max(1, shell - buttonWidth - s("s-5"))
        let statusTextWidth = max(1, statusWidth - s("s-4") * 2)
        let statusHeight = statusBox.isHidden ? 0 : height(status, width: statusTextWidth) + s("s-3") * 2
        let rowHeight = max(buttonHeight, statusHeight)
        sendButton.frame = NSRect(x: x + shell - buttonWidth, y: y + (rowHeight - buttonHeight) / 2,
                                  width: buttonWidth, height: buttonHeight)
        statusBox.frame = NSRect(x: x, y: y + (rowHeight - statusHeight) / 2, width: statusWidth, height: statusHeight)
        status.frame = NSRect(x: s("s-4"), y: s("s-3"), width: statusTextWidth, height: max(0, statusHeight - s("s-3") * 2))
        y += rowHeight + s("s-11")
        document.frame = NSRect(x: 0, y: 0, width: width, height: max(y, scrollView.contentSize.height))
        laidOutWidth = width
    }

    /// GTK's and Win32's `.feedback-review`: title, `.help-text`, the capped
    /// summary scroller, a wrapping row of `.ui-btn`s and any refusal, `--s-4`
    /// apart. Returns the card's height.
    private func layoutReview(pad: CGFloat, inner: CGFloat) -> CGFloat {
        let s = { (name: String) in self.tokens.number(name) }
        var y = pad
        reviewTitle.frame = NSRect(x: pad, y: y, width: inner, height: height(reviewTitle, width: inner))
        y = reviewTitle.frame.maxY + s("s-3")
        reviewExplanation.frame = NSRect(x: pad, y: y, width: inner, height: height(reviewExplanation, width: inner))
        y = reviewExplanation.frame.maxY + s("s-4")
        reviewSummaryScroll.frame = NSRect(x: pad, y: y, width: inner, height: Self.reviewSummaryMax)
        reviewSummaryScroll.tile()
        let contentWidth = reviewSummaryScroll.contentSize.width
        let summaryWidth = contentWidth > 1 ? contentWidth : inner
        reviewSummary.frame = NSRect(x: 0, y: 0, width: summaryWidth, height: reviewSummary.frame.height)
        var summaryHeight: CGFloat = 0
        if let manager = reviewSummary.layoutManager, let container = reviewSummary.textContainer {
            container.containerSize = NSSize(width: summaryWidth, height: .greatestFiniteMagnitude)
            manager.ensureLayout(for: container)
            summaryHeight = ceil(manager.usedRect(for: container).height)
        }
        if summaryHeight <= 0, !reviewSummary.string.isEmpty {
            let summaryFont = reviewSummary.font ?? .capturesMono(ofSize: s("text-sm"), weight: .regular)
            let measureWidth = max(1, summaryWidth - 4)
            let rect = (reviewSummary.string as NSString).boundingRect(
                with: NSSize(width: measureWidth, height: .greatestFiniteMagnitude),
                options: [.usesLineFragmentOrigin, .usesFontLeading],
                attributes: [.font: summaryFont])
            summaryHeight = ceil(rect.height)
        }
        let shown = min(summaryHeight, Self.reviewSummaryMax)
        reviewSummaryScroll.frame.size.height = shown
        reviewSummary.frame.size.height = max(summaryHeight, shown)
        reviewSummary.minSize = NSSize(width: 0, height: shown)
        reviewSummary.maxSize = NSSize(width: summaryWidth, height: .greatestFiniteMagnitude)
        y = reviewSummaryScroll.frame.maxY + s("s-4")
        let font = NSFont.capturesUI(ofSize: s("text-md"), weight: .medium)
        let buttonHeight = s("h-md")
        var x = pad
        for button in reviewButtons {
            let label = ceil((button.title as NSString).size(withAttributes: [.font: font]).width)
            let width = label + Self.reviewIconSide + 6 + s("s-5") * 2 + 2
            if x > pad, x + width > pad + inner { x = pad; y += buttonHeight + s("s-3") }
            button.frame = NSRect(x: x, y: y, width: width, height: buttonHeight)
            x += width + s("s-3")
        }
        y += buttonHeight
        if !reviewErrorBox.isHidden {
            y += s("s-4")
            let textWidth = max(1, inner - s("s-4") * 2)
            let textHeight = height(reviewError, width: textWidth)
            reviewErrorBox.frame = NSRect(x: pad, y: y, width: inner, height: textHeight + s("s-3") * 2)
            reviewError.frame = NSRect(x: s("s-4"), y: s("s-3"), width: textWidth, height: textHeight)
            y = reviewErrorBox.frame.maxY
        }
        return y + pad
    }

    // MARK: State

    func selectCategory(_ index: Int) {
        guard index >= 0, index < categoryButtons.count, !sending else { return }
        selectedCategory = index
        for (other, button) in categoryButtons.enumerated() { button.active = other == index }
        updatePlaceholder()
    }

    private func updatePlaceholder() {
        let categories = FeedbackCopy.categories
        messagePlaceholder.stringValue = selectedCategory < categories.count ? categories[selectedCategory].placeholder : ""
        messagePlaceholder.isHidden = !message.string.isEmpty
    }

    private func updateFieldBorders() {
        messageBox.layer?.borderColor = tokens.color(messageFocused ? "theme-accent" : "control-border").cgColor
        let contactFocused = contact.currentEditor() != nil
        contact.layer?.borderColor = tokens.color(contactFocused ? "theme-accent" : "control-border").cgColor
    }

    /// Shipping's footer note: the error or sent message, or why a fixture
    /// cannot send.
    private func updateStatus() {
        let kind: String
        if let failure {
            status.stringValue = failure; kind = "error"
        } else if sent {
            status.stringValue = FeedbackCopy.text("sent"); kind = "sent"
        } else if !live {
            status.stringValue = FeedbackCopy.text("fixture_disabled"); kind = "note"
        } else {
            status.stringValue = ""; kind = "note"
        }
        status.textColor = tokens.color(kind == "error" ? "danger-text" : kind == "sent" ? "positive-text" : "text-muted")
        statusBox.layer?.backgroundColor = tokens.color(kind == "error" ? "danger-surface"
            : kind == "sent" ? "positive-surface" : "surface-sunken").cgColor
        let hidden = status.stringValue.isEmpty
        if statusBox.isHidden != hidden || !hidden {
            statusBox.isHidden = hidden
            if laidOutWidth >= 0 { layoutForm() }
        }
    }

    private func loadContext() {
        contextError = false; failure = nil
        versionValue.stringValue = FeedbackCopy.text("loading"); systemValue.stringValue = FeedbackCopy.text("loading")
        updateControls()
        request(["operation": "context"]) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let value):
                guard let version = value["app_version"] as? String,
                      let system = value["system_label"] as? String else {
                    contextFailed(AppBridgeError.invalidResponse); return
                }
                versionValue.stringValue = version
                systemValue.stringValue = system
                contextReady = true
            case .failure(let error): contextFailed(error); return
            }
            updateControls()
            layoutForm()
        }
    }

    private func contextFailed(_ error: Error) {
        contextError = true; contextReady = false
        versionValue.stringValue = FeedbackCopy.text("context_error"); systemValue.stringValue = ""
        failure = error.localizedDescription
        updateControls()
        layoutForm()
    }

    func updateControls() {
        let valid = copyCanSubmit()
        message.isEditable = !sending; contact.isEnabled = !sending; messageGrip.isEnabled = !sending
        for button in categoryButtons { button.isEnabled = !sending }
        sendButton.title = contextError ? FeedbackCopy.text("retry_context")
            : sending ? FeedbackCopy.text("sending") : FeedbackCopy.text("send")
        sendButton.setAccessibilityLabel(sendButton.title)
        sendButton.isEnabled = contextError || (live && contextReady && valid)
        sendButton.needsDisplay = true
        updatePlaceholder()
        updateStatus()
        if laidOutWidth >= 0, abs(sendButton.frame.width - sendButton.fittingWidth()) > 0.5 { layoutForm() }
    }

    /// `captures_app::feedback::can_submit`, with limits from the shared copy.
    private func copyCanSubmit() -> Bool {
        !sending && !message.string.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && message.string.unicodeScalars.count <= messageLimit
            && contact.stringValue.unicodeScalars.count <= contactLimit
    }

    /// Shipping `maxLength`: typing or pasting past the limit is truncated.
    private static func clamp(_ text: String, to limit: Int) -> String? {
        guard text.unicodeScalars.count > limit else { return nil }
        var scalars = String.UnicodeScalarView()
        scalars.append(contentsOf: text.unicodeScalars.prefix(limit))
        return String(scalars)
    }

    func textDidChange(_ notification: Notification) {
        if let clamped = Self.clamp(message.string, to: messageLimit) { message.string = clamped }
        // Shipping clears a sent/error note as soon as the message changes.
        failure = nil; sent = false
        updateControls()
    }

    func controlTextDidBeginEditing(_ obj: Notification) { updateFieldBorders() }
    func controlTextDidEndEditing(_ obj: Notification) { updateFieldBorders() }

    func controlTextDidChange(_ notification: Notification) {
        if let clamped = Self.clamp(contact.stringValue, to: contactLimit) { contact.stringValue = clamped }
        updateControls()
    }

    func submit() {
        updateControls()
        guard live, contextReady, !sending, sendButton.isEnabled else { return }
        let contactText = contact.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let categories = FeedbackCopy.categories
        let draft: [String: Any] = ["message": message.string.trimmingCharacters(in: .whitespacesAndNewlines),
            "contact": contactText.isEmpty ? NSNull() : contactText as Any,
            "category": selectedCategory < categories.count ? categories[selectedCategory].id : "other"]
        sending = true; sent = false; failure = nil; updateControls()
        request(["operation": "submit", "draft": draft]) { [weak self] result in
            guard let self else { return }
            sending = false
            switch result {
            case .success:
                sent = true
                message.string = ""
            case .failure(let error):
                failure = error.localizedDescription
            }
            updateControls()
        }
    }
}
