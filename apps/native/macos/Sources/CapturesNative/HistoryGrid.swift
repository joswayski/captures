import AppKit

/// Card commands from `captures_app::history_view::CardAction`.
enum HistoryCardAction: String, CaseIterable {
    case edit
    /// Shipping History Restore: bring a screenshot back as a floating preview.
    case restore
    case copy
    case saveImage = "save_image"
    case saveFile = "save_file"
    case showInFolder = "show_in_folder"
    /// A recording's Copy: the video or GIF file itself, as Finder copies it.
    case copyFile = "copy_file"
}

/// Capture History copy from `captures_app::history_view` (shared with the
/// wgpu host and identical to the shipping Tauri `CaptureHistory`).
struct HistoryCopy: Equatable {
    let backToPreferences, title, lede, loading, emptyTitle, emptyBody, filteredEmpty: String
    let filterGroupLabel, gridLabel, deleteAll, deleteAllConfirm, deleteAllBusy: String
    let deleteAllLabel, deleteAllConfirmLabel, cancel, cancelLabel, missing: String
    let recoveryTitle, recoveryHelp: String
    let actionLabels: [HistoryCardAction: String]
    let actionBusyLabels: [HistoryCardAction: String]
    /// Success labels ("Copied", "Restored") and button tooltips.
    let actionDoneLabels: [HistoryCardAction: String]
    let actionTooltips: [HistoryCardAction: String]
    let actionIconOnly: [HistoryCardAction: Bool]
    /// Two-step Delete / Delete all revert after this many seconds.
    let confirmTimeout: TimeInterval
    /// "✓ Copied" / "✓ Restored" shows for this many seconds.
    let feedbackDuration: TimeInterval

    static let current: HistoryCopy = {
        do { return try HistoryCopy(transport: SettingsBridge()) }
        catch { preconditionFailure("History copy is unavailable: \(error.localizedDescription)") }
    }()

    init(transport: SettingsTransport) throws {
        let response = try transport.request(["operation": "history_copy"])
        guard let copy = response["copy"] as? [String: Any],
              let actions = response["actions"] as? [String: Any],
              let timeout = response["confirm_timeout_ms"] as? NSNumber,
              let feedback = response["feedback_ms"] as? NSNumber
        else { throw SettingsStoreError.invalidResponse }
        func text(_ key: String) throws -> String {
            guard let value = copy[key] as? String else { throw SettingsStoreError.invalidResponse }
            return value
        }
        backToPreferences = try text("back_to_preferences"); title = try text("title"); lede = try text("lede")
        loading = try text("loading"); emptyTitle = try text("empty_title")
        emptyBody = try text("empty_body"); filteredEmpty = try text("filtered_empty")
        filterGroupLabel = try text("filter_group_label"); gridLabel = try text("grid_label")
        deleteAll = try text("delete_all"); deleteAllConfirm = try text("delete_all_confirm")
        deleteAllBusy = try text("delete_all_busy"); deleteAllLabel = try text("delete_all_label")
        deleteAllConfirmLabel = try text("delete_all_confirm_label")
        cancel = try text("cancel"); cancelLabel = try text("cancel_label")
        missing = try text("missing")
        recoveryTitle = try text("recovery_title"); recoveryHelp = try text("recovery_help")
        var labels: [HistoryCardAction: String] = [:]
        var busy: [HistoryCardAction: String] = [:]
        var done: [HistoryCardAction: String] = [:]
        var tooltips: [HistoryCardAction: String] = [:]
        var iconOnly: [HistoryCardAction: Bool] = [:]
        for action in HistoryCardAction.allCases {
            guard let value = actions[action.rawValue] as? [String: Any],
                  let label = value["label"] as? String,
                  let busyLabel = value["busy"] as? String
            else { throw SettingsStoreError.invalidResponse }
            labels[action] = label; busy[action] = busyLabel
            done[action] = value["done"] as? String; tooltips[action] = value["tooltip"] as? String
            iconOnly[action] = value["icon_only"] as? Bool ?? false
        }
        actionLabels = labels; actionBusyLabels = busy
        actionDoneLabels = done; actionTooltips = tooltips; actionIconOnly = iconOnly
        confirmTimeout = timeout.doubleValue / 1_000
        feedbackDuration = feedback.doubleValue / 1_000
    }

    func label(_ action: HistoryCardAction) -> String { actionLabels[action] ?? action.rawValue }
    func busyLabel(_ action: HistoryCardAction) -> String { actionBusyLabels[action] ?? label(action) }
    func doneLabel(_ action: HistoryCardAction) -> String? { actionDoneLabels[action] }
    func tooltip(_ action: HistoryCardAction) -> String? { actionTooltips[action] }
    func isIconOnly(_ action: HistoryCardAction) -> Bool { actionIconOnly[action] ?? false }
}

/// One card's shared presentation (`history_view::Card`).
struct HistoryCard: Equatable {
    let kindLabel, date, details: String
    let warning: String?
    let missing: Bool
    let imageLabel: String
    let openLabel: String?
    let deleteLabel, deleteConfirmLabel, deleteConfirmTitle: String
    let deleteRequiresConfirmation: Bool
    let actions: [HistoryCardAction]
    let menu: [HistoryCardAction]

    init?(_ value: Any?) {
        guard let value = value as? [String: Any],
              let kindLabel = value["kind_label"] as? String,
              let date = value["date"] as? String,
              let details = value["details"] as? String,
              let missing = value["missing"] as? Bool,
              let imageLabel = value["image_label"] as? String,
              let deleteLabel = value["delete_label"] as? String,
              let deleteConfirmLabel = value["delete_confirm_label"] as? String,
              let deleteConfirmTitle = value["delete_confirm_title"] as? String,
              let deleteRequiresConfirmation = value["delete_requires_confirmation"] as? Bool,
              let actions = value["actions"] as? [String],
              let menu = value["menu"] as? [String]
        else { return nil }
        self.kindLabel = kindLabel; self.date = date; self.details = details
        warning = value["warning"] as? String
        self.missing = missing; self.imageLabel = imageLabel
        openLabel = value["open_label"] as? String
        self.deleteLabel = deleteLabel; self.deleteConfirmLabel = deleteConfirmLabel
        self.deleteConfirmTitle = deleteConfirmTitle
        self.deleteRequiresConfirmation = deleteRequiresConfirmation
        self.actions = actions.compactMap(HistoryCardAction.init(rawValue:))
        self.menu = menu.compactMap(HistoryCardAction.init(rawValue:))
    }

    /// Presentation for raw History artifacts (`{entry, missing, ...}`), in
    /// order. I/O-free; a malformed entry yields nil for that card only.
    static func cards(for artifacts: [[String: Any]],
                      transport: SettingsTransport = SettingsBridge()) throws -> [HistoryCard?] {
        guard !artifacts.isEmpty else { return [] }
        let response = try transport.request(["operation": "history_cards", "cards": artifacts])
        guard let cards = response["cards"] as? [Any], cards.count == artifacts.count
        else { throw SettingsStoreError.invalidResponse }
        return cards.map { HistoryCard($0) }
    }
}

/// Auto-fill grid metrics for one content width (`history_view::grid`).
struct HistoryGridLayout: Equatable {
    let columns: Int
    let cardWidth: CGFloat
    let cardHeight: CGFloat
    let gap: CGFloat

    /// `compact`: the window is at or below the shipping 720 pt breakpoint,
    /// where the grid is one full-width column.
    static func make(width: CGFloat, compact: Bool = false,
                     transport: SettingsTransport = SettingsBridge()) -> HistoryGridLayout? {
        guard let grid = try? transport.request(["operation": "history_grid", "width": Double(width),
                                                 "compact": compact])["grid"]
                as? [String: Any],
              let columns = grid["columns"] as? NSNumber, columns.intValue > 0,
              let cardWidth = grid["card_width"] as? NSNumber,
              let cardHeight = grid["card_height"] as? NSNumber,
              let gap = grid["gap"] as? NSNumber
        else { return nil }
        return HistoryGridLayout(columns: columns.intValue, cardWidth: CGFloat(cardWidth.doubleValue),
                                 cardHeight: CGFloat(cardHeight.doubleValue), gap: CGFloat(gap.doubleValue))
    }

    var rowStride: CGFloat { cardHeight + gap }
    func rows(_ count: Int) -> Int { (count + columns - 1) / columns }
    func contentHeight(_ count: Int) -> CGFloat {
        let rows = rows(count)
        return rows == 0 ? 0 : CGFloat(rows) * cardHeight + CGFloat(rows - 1) * gap
    }
    func frame(_ index: Int) -> NSRect {
        NSRect(x: CGFloat(index % columns) * (cardWidth + gap), y: CGFloat(index / columns) * rowStride,
               width: cardWidth, height: cardHeight)
    }
    /// Item indices whose rows intersect `rect` (grid coordinates).
    func visibleItems(_ count: Int, in rect: NSRect) -> Range<Int> {
        let rows = rows(count)
        guard rows > 0, rect.height > 0 else { return 0..<0 }
        let first = min(rows, max(0, Int(floor(rect.minY / rowStride))))
        let last = min(rows, max(first, Int(floor(rect.maxY / rowStride)) + 1))
        return min(count, first * columns)..<min(count, last * columns)
    }

    // A `.history-card-error` grows its row: `extras` maps a row to the extra
    // height of its tallest card (`history_view::RowExtras`), and every card
    // in the row stretches, as shipping's CSS grid rows do.
    func rowTop(_ row: Int, extras: [Int: CGFloat]) -> CGFloat {
        CGFloat(row) * rowStride + extras.reduce(0) { $1.key < row ? $0 + $1.value : $0 }
    }
    func contentHeight(_ count: Int, extras: [Int: CGFloat]) -> CGFloat {
        let rows = rows(count)
        return contentHeight(count) + extras.reduce(0) { $1.key < rows ? $0 + $1.value : $0 }
    }
    func frame(_ index: Int, extras: [Int: CGFloat]) -> NSRect {
        let row = index / columns
        return NSRect(x: CGFloat(index % columns) * (cardWidth + gap), y: rowTop(row, extras: extras),
                      width: cardWidth, height: cardHeight + (extras[row] ?? 0))
    }
    func visibleItems(_ count: Int, in rect: NSRect, extras: [Int: CGFloat]) -> Range<Int> {
        guard !extras.isEmpty else { return visibleItems(count, in: rect) }
        let rows = rows(count)
        guard rows > 0, rect.height > 0 else { return 0..<0 }
        // The last row starting at or above `y`; row tops only increase.
        func row(at y: CGFloat) -> Int {
            var low = 0, high = rows
            while high - low > 1 {
                let middle = (low + high) / 2
                if rowTop(middle, extras: extras) <= y { low = middle } else { high = middle }
            }
            return low
        }
        let first = row(at: max(0, rect.minY))
        let last = min(rows, row(at: max(0, rect.maxY)) + 1)
        return min(count, first * columns)..<min(count, last * columns)
    }
    /// Keyboard navigation target, clamped to the collection.
    func step(_ index: Int, count: Int, columns deltaColumns: Int, rows deltaRows: Int) -> Int {
        guard count > 0 else { return 0 }
        return min(count - 1, max(0, index + deltaColumns + deltaRows * columns))
    }
}

/// Token-styled History control. Keeps NSButton keyboard, target/action and
/// accessibility behavior; only the drawing is custom.
final class HistoryButton: NSButton {
    enum Style { case primary, secondary, danger, confirm, ghost, overlay, confirmOverlay }
    enum Glyph { case edit, copy, save, trash, restore, check, back }

    var tokens: Tokens { didSet { refreshElevation(); needsDisplay = true } }
    var style: Style { didSet { refreshElevation(); needsDisplay = true } }
    var glyph: Glyph? { didSet { needsDisplay = true } }
    var actionBlock: () -> Void
    private var hovered = false
    private var pressed = false
    private var tracking: NSTrackingArea?

    override var isEnabled: Bool {
        didSet {
            refreshElevation()
            window?.invalidateCursorRects(for: self)
            needsDisplay = true
        }
    }

    init(_ title: String, frame: NSRect, tokens: Tokens, style: Style, glyph: Glyph? = nil,
         action: @escaping () -> Void) {
        self.tokens = tokens; self.style = style; self.glyph = glyph; actionBlock = action
        super.init(frame: frame)
        self.title = title
        isBordered = false
        setButtonType(.momentaryPushIn)
        target = self
        self.action = #selector(activate)
        setAccessibilityLabel(title)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    @objc private func activate() { actionBlock() }

    private var isRaisedStyle: Bool {
        switch style {
        case .primary, .secondary, .confirm, .overlay, .confirmOverlay: return true
        case .danger, .ghost: return false
        }
    }

    private func refreshElevation() {
        applyTactileElevation(on: self, tokens: tokens, radius: tokens.number("r-md"),
                              raised: isRaisedStyle, primary: style == .primary,
                              hovered: hovered, pressed: pressed, enabled: isEnabled,
                              inset: 0.5)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        refreshElevation()
    }

    override func setFrameSize(_ newSize: NSSize) {
        let changed = newSize != frame.size
        super.setFrameSize(newSize)
        if changed { refreshElevation() }
    }

    override func resetCursorRects() {
        if isEnabled { addCursorRect(bounds, cursor: .pointingHand) }
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area); tracking = area
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; refreshElevation(); needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; refreshElevation(); needsDisplay = true }
    override func mouseDown(with event: NSEvent) {
        guard isEnabled else { return }
        pressed = true; refreshElevation(); needsDisplay = true
        super.mouseDown(with: event)
        pressed = false; refreshElevation(); needsDisplay = true
    }
    override func becomeFirstResponder() -> Bool {
        needsDisplay = true
        guard super.becomeFirstResponder() else { return false }
        // A card control reached with Tab scrolls into view, like a focused DOM button.
        if let card = superview as? HistoryCardView, let grid = card.superview as? HistoryGridView {
            grid.scrollCardToVisible(card)
        } else {
            scrollToVisible(bounds)
        }
        return true
    }
    override func resignFirstResponder() -> Bool { needsDisplay = true; return super.resignFirstResponder() }

    override func draw(_ dirtyRect: NSRect) {
        let activePress = pressed || cell?.isHighlighted == true
        let active = isEnabled && (hovered || activePress)
        let fill: NSColor?, border: NSColor?, text: NSColor
        switch (style, active) {
        case (.primary, false):
            fill = tokens.color("solid")
            border = NSColor.black.withAlphaComponent(0.1)
            text = tokens.color("solid-ink")
        case (.primary, true):
            fill = tokens.color("solid-hover")
            border = NSColor.black.withAlphaComponent(0.12)
            text = tokens.color("solid-ink")
        case (.secondary, false): fill = tokens.color("control"); border = tokens.color("control-border"); text = tokens.color("text")
        case (.secondary, true): fill = tokens.color("control-hover"); border = tokens.color("border-strong"); text = tokens.color("text")
        case (.danger, false): fill = nil; border = nil; text = tokens.color("text-subtle")
        case (.danger, true): fill = tokens.color("danger-surface"); border = tokens.color("danger-border"); text = tokens.color("danger-text")
        case (.confirm, false), (.confirmOverlay, false):
            fill = tokens.color("theme-signal-strong")
            border = NSColor.black.withAlphaComponent(0.14)
            text = tokens.color("theme-signal-ink")
        case (.confirm, true), (.confirmOverlay, true):
            fill = tokens.color("theme-signal-deep")
            border = NSColor.black.withAlphaComponent(0.14)
            text = tokens.color("theme-signal-ink")
        case (.ghost, false): fill = nil; border = nil; text = tokens.color("text-muted")
        case (.ghost, true): fill = tokens.color("surface-hover"); border = tokens.color("border-subtle"); text = tokens.color("text")
        // Aperture `.history-image-wrap > .history-delete`: circular smoked-glass pill
        // over any thumbnail, shifting to signal red on hover.
        case (.overlay, false):
            fill = tokens.color("glass-strong")
            border = tokens.color("glass-border"); text = tokens.color("glass-text")
        case (.overlay, true):
            fill = tokens.color("theme-signal")
            border = NSColor.black.withAlphaComponent(0.14)
            text = .white
        }
        let alpha: CGFloat = isEnabled ? 1 : 0.45
        let radius = (style == .overlay || style == .confirmOverlay) ? bounds.height / 2 : tokens.number("r-md")
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        if let fill {
            fill.withAlphaComponent(fill.alphaComponent * alpha).setFill(); path.fill()
            if isRaisedStyle && isEnabled {
                let strongTone = style == .confirm || style == .confirmOverlay
                    || (style == .overlay && active)
                drawTactileSurface(in: path, radius: radius, tokens: tokens,
                                   primary: strongTone, hovered: hovered, pressed: activePress,
                                   isFlipped: isFlipped, alpha: alpha)
            }
        }
        if let border { border.withAlphaComponent(border.alphaComponent * alpha).setStroke(); path.lineWidth = 1; path.stroke() }
        let foreground = text.faded(alpha)
        let font = NSFont.capturesUI(ofSize: tokens.number("text-sm"),
                                     weight: style == .primary ? .semibold : .medium)
        let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: foreground]
        let size = title.isEmpty ? .zero : (title as NSString).size(withAttributes: attributes)
        let iconSide: CGFloat = style == .overlay || style == .confirmOverlay ? 16 : 15
        let gap = title.isEmpty ? 0 : tokens.number("s-3")
        let content = size.width + (glyph == nil ? 0 : iconSide + gap)
        var x = max(4, (bounds.width - content) / 2)
        if let glyph {
            HistoryGlyph.draw(glyph, in: NSRect(x: x, y: (bounds.height - iconSide) / 2, width: iconSide, height: iconSide),
                              color: foreground, flipped: isFlipped)
            x += iconSide + gap
        }
        if !title.isEmpty {
            (title as NSString).draw(with: NSRect(x: x, y: (bounds.height - size.height) / 2,
                                                  width: max(0, bounds.width - x - 4), height: size.height),
                                     options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine],
                                     attributes: attributes)
        }
        if window?.firstResponder === self {
            tokens.color("theme-accent").setStroke()
            let ring = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: radius, yRadius: radius)
            ring.lineWidth = 2; ring.stroke()
        }
    }
}

/// All History glyphs use the same shipping path data as the wgpu host.
enum HistoryGlyph {
    static func draw(_ glyph: HistoryButton.Glyph, in rect: NSRect, color: NSColor, flipped: Bool) {
        let name: String
        switch glyph {
        case .trash: name = "trash"
        case .edit: name = "edit"
        case .copy: name = "copy"
        case .save: name = "save"
        case .restore: name = "restore"
        case .check: name = "check"
        case .back: name = "chevron-left"
        }
        color.setStroke()
        ShippingIcons.stroke(name, in: rect, width: 1.7, flipped: flipped)
    }

    static func drawHistory(in rect: NSRect, color: NSColor, flipped: Bool) {
        color.setStroke()
        ShippingIcons.stroke("history", in: rect, width: 1.6, flipped: flipped)
    }
}

/// Data for one rendered card.
struct HistoryGridItem {
    let id: String
    let card: HistoryCard?
    var image: NSImage?
    let confirmingDelete: Bool
    let busy: HistoryCardAction?
    /// An action showing its shipping success label ("✓ Restored").
    var done: HistoryCardAction? = nil
    /// Shipping `.history-card-error` under the actions (a failed Restore).
    var error: String? = nil
}

/// The thumbnail: `object-fit: contain` inside the card's sunken image area,
/// clipped to the card's top corners. Clicking opens the capture's editor.
final class HistoryThumbnailView: NSView, NSDraggingSource {
    override var isFlipped: Bool { true }
    var tokens: Tokens
    var image: NSImage? { didSet { if image !== oldValue { needsDisplay = true } } }
    var missing = false { didSet { if missing != oldValue { needsDisplay = true } } }
    /// How far the card inset this view inside its border; the top corners
    /// follow the card's inner radius.
    var borderInset: CGFloat = 0 { didSet { if borderInset != oldValue { needsDisplay = true } } }
    var openable = false
    var draggable = false
    var onOpen: () -> Void = {}
    var onPrepareDrag: (@escaping (Result<String, Error>) -> Void) -> Void = { _ in }
    var onDragError: (Error) -> Void = { _ in }
    private var hovered = false
    private var tracking: NSTrackingArea?
    private var press: (point: NSPoint, artifactID: String, generation: UInt64)?
    private var preparedDragPath: String?
    private var dragEvent: NSEvent?
    private var dragIntent = false
    private var dragStarted = false
    private var generation: UInt64 = 0
    private(set) var artifactID = ""

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        setAccessibilityElement(true)
        setAccessibilityRole(.button)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    private var drawnPhase = CGPoint(x: -1, y: -1)
    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() { drawnPhase = drawIntoLayerContents() }
    override func viewDidChangeBackingProperties() { super.viewDidChangeBackingProperties(); needsDisplay = true }
    /// Redraw when a move put this view on a different pixel phase.
    func redrawIfPixelPhaseChanged() { if window != nil, pixelPhase != drawnPhase { needsDisplay = true } }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area); tracking = area
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }

    /// Shipping `.history-image-open` is a button: a Tab stop while it can open.
    override var acceptsFirstResponder: Bool { openable }
    override func becomeFirstResponder() -> Bool {
        guard super.becomeFirstResponder() else { return false }
        needsDisplay = true
        if let card = superview as? HistoryCardView, let grid = card.superview as? HistoryGridView {
            grid.scrollCardToVisible(card)
        } else {
            scrollToVisible(bounds)
        }
        return true
    }
    override func resignFirstResponder() -> Bool { needsDisplay = true; return super.resignFirstResponder() }
    override func keyDown(with event: NSEvent) {
        if [36, 49, 76].contains(event.keyCode), openable { onOpen() } else { super.keyDown(with: event) }
    }

    func configureInteraction(artifactID: String, openable: Bool, draggable: Bool) {
        if self.artifactID != artifactID || self.openable != openable || self.draggable != draggable {
            cancelPress()
        }
        self.artifactID = artifactID
        self.openable = openable
        self.draggable = draggable
    }

    override func mouseDown(with event: NSEvent) {
        if let card = superview as? HistoryCardView { card.requestSelection() }
        generation &+= 1
        let current = generation
        press = (event.locationInWindow, artifactID, current)
        preparedDragPath = nil; dragIntent = false; dragStarted = false
        dragEvent = nil
        guard draggable else { return }
        onPrepareDrag { [weak self] result in
            guard let self, let press = self.press, press.generation == current,
                  press.artifactID == self.artifactID, self.draggable else { return }
            switch result {
            case .success(let path):
                self.preparedDragPath = path
                self.startPreparedDrag()
            case .failure(let error): self.onDragError(error)
            }
        }
    }

    override func mouseDragged(with event: NSEvent) {
        guard let press else { return }
        if hypot(event.locationInWindow.x - press.point.x, event.locationInWindow.y - press.point.y) >= 4 {
            dragIntent = true
        }
        dragEvent = event
        startPreparedDrag()
    }

    private func startPreparedDrag() {
        guard press != nil, dragIntent, !dragStarted, draggable, window != nil,
              NSEvent.pressedMouseButtons & 1 != 0,
              !isHiddenOrHasHiddenAncestor, let event = dragEvent, let path = preparedDragPath, let image,
              image.size.width > 0, image.size.height > 0 else { return }
        dragStarted = true
        let item = Self.draggingItem(path: path, image: image, frame: bounds)
        HotKeysDuringDrags.began(beginDraggingSession(with: [item], event: event, source: self))
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { cancelPress() }
    }

    override func mouseUp(with event: NSEvent) {
        let shouldOpen = press != nil && !dragIntent && !dragStarted && openable
        cancelPress()
        if shouldOpen { onOpen() }
    }

    func draggingSession(_ session: NSDraggingSession,
                         sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        sourceOperationMask(for: context)
    }

    func sourceOperationMask(for context: NSDraggingContext) -> NSDragOperation { .copy }

    func draggingSession(_ session: NSDraggingSession, endedAt screenPoint: NSPoint,
                         operation: NSDragOperation) {
        HotKeysDuringDrags.ended(session)
        cancelPress()
    }

    static func draggingItem(path: String, image: NSImage, frame: NSRect) -> NSDraggingItem {
        let item = NSDraggingItem(pasteboardWriter: NSURL(fileURLWithPath: path))
        item.setDraggingFrame(frame, contents: image)
        return item
    }

    private func cancelPress() {
        generation &+= 1
        press = nil; preparedDragPath = nil; dragIntent = false; dragStarted = false
        dragEvent = nil
    }
    override func accessibilityPerformPress() -> Bool {
        guard openable else { return false }
        onOpen(); return true
    }
    override func menu(for event: NSEvent) -> NSMenu? { superview?.menu(for: event) }

    static func contain(_ size: NSSize, in area: NSRect) -> NSRect {
        guard size.width > 0, size.height > 0 else { return NSRect(x: area.midX, y: area.midY, width: 0, height: 0) }
        let scale = min(area.width / size.width, area.height / size.height)
        let fitted = NSSize(width: size.width * scale, height: size.height * scale)
        return NSRect(x: area.midX - fitted.width / 2, y: area.midY - fitted.height / 2,
                      width: fitted.width, height: fitted.height)
    }

    override func draw(_ dirtyRect: NSRect) {
        let radius = max(0, tokens.number("r-xl") - borderInset)
        let clip = NSBezierPath()
        // Rounded top corners only, in flipped coordinates.
        clip.move(to: NSPoint(x: 0, y: bounds.maxY))
        clip.line(to: NSPoint(x: 0, y: radius))
        clip.appendArc(withCenter: NSPoint(x: radius, y: radius), radius: radius, startAngle: 180, endAngle: 270)
        clip.line(to: NSPoint(x: bounds.maxX - radius, y: 0))
        clip.appendArc(withCenter: NSPoint(x: bounds.maxX - radius, y: radius), radius: radius,
                       startAngle: 270, endAngle: 360)
        clip.line(to: NSPoint(x: bounds.maxX, y: bounds.maxY))
        clip.close()
        NSGraphicsContext.saveGraphicsState()
        clip.addClip()
        tokens.color("surface-sunken").setFill(); bounds.fill()
        if openable && hovered {
            tokens.color("theme-accent").withAlphaComponent(0.12).setFill(); bounds.fill(using: .sourceOver)
        }
        if let image {
            image.draw(in: Self.contain(image.size, in: bounds), from: .zero, operation: .sourceOver,
                       fraction: missing ? 0.3 : 1, respectFlipped: true, hints: nil)
        }
        if window?.firstResponder === self {
            tokens.color("theme-accent").setStroke()
            clip.lineWidth = 4; clip.stroke()
        }
        NSGraphicsContext.restoreGraphicsState()
    }
}

/// One `.history-card`: thumbnail, trash control, date, details, optional
/// dropped-frame warning and two actions. Secondary click lists every command.
final class HistoryCardView: NSView {
    override var isFlipped: Bool { true }
    let tokens: Tokens
    private(set) var artifactID = ""
    private(set) var card: HistoryCard?
    let thumbnail: HistoryThumbnailView
    let dateLabel = NSTextField(labelWithString: "")
    let detailsLabel = NSTextField(labelWithString: "")
    let warningLabel = NSTextField(labelWithString: "")
    let missingLabel = NSTextField(labelWithString: "")
    /// Shipping `.history-card-error`: danger text on a danger surface.
    let errorBox = NSView()
    let errorLabel = NSTextField(wrappingLabelWithString: "")
    /// The unstretched card height; actions stay at its bottom in a grown row.
    var baseHeight: CGFloat = 273 { didSet { if baseHeight != oldValue { needsLayout = true } } }
    private(set) var actionButtons: [HistoryButton] = []
    private var actionIconOnly: [Bool] = []
    private(set) var deleteButton: HistoryButton!
    var selected = false {
        didSet {
            if selected != oldValue {
                setAccessibilitySelected(selected)
                needsDisplay = true
                needsLayout = true
            }
        }
    }
    var enabled = true
    var onSelect: () -> Void = {}
    var onOpen: () -> Void = {}
    var onPrepareDrag: (@escaping (Result<String, Error>) -> Void) -> Void = { _ in }
    var onDragError: (Error) -> Void = { _ in }
    var onAction: (HistoryCardAction) -> Void = { _ in }
    var onDelete: () -> Void = {}
    private var hovered = false
    private var tracking: NSTrackingArea?
    /// `--shadow-sm` at rest and `--shadow-md` on hover, cross-faded.
    private var restShadows: [CALayer] = []
    private var hoverShadows: [CALayer] = []
    private var shadowBounds: CGRect = .null

    init(tokens: Tokens) {
        self.tokens = tokens
        thumbnail = HistoryThumbnailView(tokens: tokens)
        super.init(frame: .zero)
        wantsLayer = true
        addSubview(thumbnail)
        thumbnail.onOpen = { [weak self] in self?.onOpen() }
        thumbnail.onPrepareDrag = { [weak self] completion in self?.onPrepareDrag(completion) }
        thumbnail.onDragError = { [weak self] error in self?.onDragError(error) }
        for (label, size, color) in [(dateLabel, "text-md", "text"), (detailsLabel, "text-sm", "text-subtle"),
                                     (warningLabel, "text-sm", "caution-text")] {
            label.font = .capturesUI(ofSize: tokens.number(size), weight: label === dateLabel ? .medium : .regular)
            label.textColor = tokens.color(color)
            label.lineBreakMode = .byTruncatingTail
            label.maximumNumberOfLines = 1
            addSubview(label)
        }
        missingLabel.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
        missingLabel.textColor = tokens.color("text-muted")
        missingLabel.alignment = .center
        missingLabel.wantsLayer = true
        missingLabel.drawsBackground = true
        missingLabel.backgroundColor = tokens.color("surface-raised")
        missingLabel.layer?.cornerRadius = tokens.number("r-md")
        missingLabel.layer?.masksToBounds = true
        missingLabel.layer?.borderWidth = 1
        missingLabel.layer?.borderColor = tokens.color("border").cgColor
        missingLabel.isHidden = true
        thumbnail.addSubview(missingLabel)
        errorBox.wantsLayer = true
        errorBox.layer?.backgroundColor = tokens.color("danger-surface").cgColor
        errorBox.layer?.cornerRadius = tokens.number("r-sm")
        errorBox.isHidden = true
        errorBox.setAccessibilityElement(false)
        errorLabel.font = Self.errorFont(tokens)
        errorLabel.textColor = tokens.color("danger-text")
        errorLabel.setAccessibilityRole(.staticText)
        errorBox.addSubview(errorLabel)
        addSubview(errorBox)
        for slot in 0..<3 {
            let button = HistoryButton("", frame: .zero, tokens: tokens, style: .secondary) { [weak self] in
                guard let self, let card = self.card, card.actions.indices.contains(slot) else { return }
                self.requestSelection(); self.onAction(card.actions[slot])
            }
            actionButtons.append(button); addSubview(button)
        }
        deleteButton = HistoryButton("", frame: .zero, tokens: tokens, style: .overlay, glyph: .trash) { [weak self] in
            self?.requestSelection(); self?.onDelete()
        }
        addSubview(deleteButton)
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    private var drawnPhase = CGPoint(x: -1, y: -1)
    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() { drawnPhase = drawIntoLayerContents() }
    override func viewDidChangeBackingProperties() { super.viewDidChangeBackingProperties(); needsDisplay = true }
    override func setFrameOrigin(_ newOrigin: NSPoint) {
        super.setFrameOrigin(newOrigin)
        if window != nil, pixelPhase != drawnPhase { needsDisplay = true }
        thumbnail.redrawIfPixelPhaseChanged()
    }

    func configure(_ item: HistoryGridItem, selected: Bool, enabled: Bool, copy: HistoryCopy) {
        artifactID = item.id; card = item.card; self.selected = selected; self.enabled = enabled
        let idle = enabled && item.busy == nil
        thumbnail.image = item.image
        thumbnail.missing = item.card?.missing == true
        thumbnail.configureInteraction(artifactID: item.id,
                                       openable: idle && item.card?.openLabel != nil,
                                       draggable: idle && item.card?.missing != true && item.image != nil)
        thumbnail.setAccessibilityLabel(item.card?.openLabel ?? item.card?.imageLabel)
        thumbnail.toolTip = thumbnail.draggable ? "Drag this capture into an editor or another app" : nil
        thumbnail.setAccessibilityEnabled(thumbnail.openable)
        missingLabel.stringValue = copy.missing
        missingLabel.isHidden = item.card?.missing != true
        dateLabel.stringValue = item.card?.date ?? ""
        detailsLabel.stringValue = item.card?.details ?? ""
        warningLabel.stringValue = item.card?.warning ?? ""
        warningLabel.isHidden = item.card?.warning == nil
        let actions = item.card?.actions ?? []
        actionIconOnly = actions.map { copy.isIconOnly($0) }
        for (slot, button) in actionButtons.enumerated() {
            button.isHidden = !actions.indices.contains(slot)
            guard actions.indices.contains(slot) else { continue }
            let action = actions[slot]
            let done = item.done == action ? copy.doneLabel(action) : nil
            let label = done ?? (item.busy == action ? copy.busyLabel(action) : copy.label(action))
            button.title = actionIconOnly[slot] ? "" : label
            button.setAccessibilityLabel(label)
            button.toolTip = copy.tooltip(action)
            button.style = action == .edit ? .primary : .secondary
            switch action {
            case .edit: button.glyph = HistoryButton.Glyph.edit
            case .copy, .copyFile: button.glyph = done == nil ? HistoryButton.Glyph.copy : HistoryButton.Glyph.check
            case .restore: button.glyph = done == nil ? HistoryButton.Glyph.restore : HistoryButton.Glyph.check
            case .saveImage, .saveFile: button.glyph = HistoryButton.Glyph.save
            case .showInFolder: button.glyph = nil
            }
            button.isEnabled = idle
        }
        errorLabel.stringValue = item.error ?? ""
        errorBox.isHidden = item.error == nil
        errorLabel.setAccessibilityLabel(item.error)
        let deleteLabel = item.confirmingDelete ? item.card?.deleteConfirmLabel : item.card?.deleteLabel
        deleteButton.style = item.confirmingDelete ? .confirmOverlay : .overlay
        deleteButton.setAccessibilityLabel(deleteLabel)
        deleteButton.toolTip = item.confirmingDelete ? item.card?.deleteConfirmTitle : item.card?.deleteLabel
        deleteButton.isEnabled = idle
        setAccessibilityLabel([item.card?.kindLabel, item.card?.date, item.card?.details]
            .compactMap { $0 }.joined(separator: " · "))
        setAccessibilitySelected(selected)
        needsLayout = true; needsDisplay = true
    }

    /// Update only the thumbnail image and drag affordance once async decode
    /// finishes, avoiding a full card reconfigure/relayout during grid scroll.
    func updateThumbnail(_ image: NSImage, item: HistoryGridItem, enabled: Bool) {
        let idle = enabled && item.busy == nil
        thumbnail.image = image
        thumbnail.configureInteraction(artifactID: item.id,
                                       openable: idle && item.card?.openLabel != nil,
                                       draggable: idle && item.card?.missing != true)
        thumbnail.toolTip = thumbnail.draggable ? "Drag this capture into an editor or another app" : nil
    }

    /// Selection stays available while card actions are busy.
    func requestSelection() { onSelect() }

    /// Labels are not interactive: clicks on them select the card.
    override func hitTest(_ point: NSPoint) -> NSView? {
        let hit = super.hitTest(point)
        return hit is NSTextField ? self : hit
    }

    override func layout() {
        super.layout()
        installShadows()
        let imageHeight: CGFloat = 168
        // Shipping's image sits inside the card's 1 pt border (and here inside
        // the 2 pt selection ring); edge to edge, it painted over both.
        let inset: CGFloat = selected || window?.firstResponder === self ? 2 : 1
        thumbnail.frame = NSRect(x: inset, y: inset, width: bounds.width - 2 * inset, height: imageHeight - inset)
        thumbnail.borderInset = inset
        let chipWidth = ceil(missingLabel.intrinsicContentSize.width) + 2 * tokens.number("s-4")
        let chipHeight = tokens.number("text-sm") + 2 * tokens.number("s-3") + 2
        missingLabel.frame = NSRect(x: (thumbnail.bounds.width - chipWidth) / 2,
                                    y: (thumbnail.bounds.height - chipHeight) / 2,
                                    width: chipWidth, height: chipHeight)
        let pad = tokens.number("s-5"), inner = bounds.width - 2 * pad
        var y = imageHeight + 1 + pad
        // `.history-card-body`: a 20 pt date (1 pt padding-block), 14 pt lines, `gap: var(--s-2)`.
        dateLabel.frame = NSRect(x: pad, y: y + 1, width: inner, height: 18)
        y += Self.dateHeight + tokens.number("s-2")
        detailsLabel.frame = NSRect(x: pad, y: y, width: inner, height: Self.lineHeight + 2)
        y += Self.lineHeight + tokens.number("s-2")
        warningLabel.frame = NSRect(x: pad, y: y, width: inner, height: Self.lineHeight + 2)
        let gap = tokens.number("s-3"), height = tokens.number("h-md")
        // `align-content: start`: only a card with a warning moves its actions down.
        let actionsTop = min(bounds.height, baseHeight) - pad - height
            + (warningLabel.isHidden ? 0 : Self.warningExtra)
        let visibleCount = min(actionButtons.count, actionIconOnly.count)
        let iconCount = actionIconOnly.prefix(visibleCount).filter { $0 }.count
        let textCount = visibleCount - iconCount
        let totalGaps = gap * CGFloat(max(0, visibleCount - 1))
        let textWidth = textCount > 0
            ? max(0, (inner - totalGaps - CGFloat(iconCount) * height) / CGFloat(textCount))
            : 0
        var x = pad
        for (slot, button) in actionButtons.enumerated() {
            guard slot < visibleCount else {
                button.frame = .zero
                continue
            }
            let buttonWidth = actionIconOnly[slot] ? height : textWidth
            button.frame = NSRect(x: x, y: actionsTop, width: buttonWidth, height: height)
            x += buttonWidth + gap
        }
        deleteButton.frame = NSRect(x: bounds.width - gap - height, y: gap, width: height, height: height)
        if !errorBox.isHidden {
            let textHeight = Self.errorTextHeight(errorLabel.stringValue, cardWidth: bounds.width,
                                                  tokens: tokens)
            let inset = NSSize(width: tokens.number("s-4"), height: tokens.number("s-3"))
            errorBox.frame = NSRect(x: pad, y: actionsTop + height + tokens.number("s-3"),
                                    width: inner, height: textHeight + 2 * inset.height)
            errorLabel.frame = NSRect(x: inset.width, y: inset.height,
                                      width: inner - 2 * inset.width, height: textHeight)
        }
    }

    static let dateHeight: CGFloat = 20, lineHeight: CGFloat = 14
    /// A dropped-frame warning line (`history_view::CARD_WARNING_EXTRA`).
    static let warningExtra: CGFloat = 4 + lineHeight

    static func errorFont(_ tokens: Tokens) -> NSFont {
        .capturesUI(ofSize: tokens.number("text-xs"))
    }

    /// Wrapped height of `.history-card-error` text in a card `cardWidth` wide.
    static func errorTextHeight(_ text: String, cardWidth: CGFloat, tokens: Tokens) -> CGFloat {
        let width = max(1, cardWidth - 2 * (tokens.number("s-5") + tokens.number("s-4")))
        let bounds = (text as NSString).boundingRect(
            with: NSSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: [.font: errorFont(tokens)])
        return ceil(bounds.height)
    }

    /// Height a card error adds to its row (`history_view::card_error_extra`).
    static func errorExtra(_ text: String, cardWidth: CGFloat, tokens: Tokens) -> CGFloat {
        tokens.number("s-3") * 3 + errorTextHeight(text, cardWidth: cardWidth, tokens: tokens)
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let tracking { removeTrackingArea(tracking) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area); tracking = area
    }
    override func mouseEntered(with event: NSEvent) { setHovered(true) }
    override func mouseExited(with event: NSEvent) { setHovered(false) }
    override func mouseDown(with event: NSEvent) { requestSelection() }

    /// `.history-card { box-shadow: var(--shadow-sm) }`, becoming
    /// `var(--shadow-md)` on hover. Both token shadows stay installed and
    /// cross-fade with the lift.
    private func installShadows() {
        guard let layer, bounds.size != shadowBounds.size else { return }
        shadowBounds = bounds
        let rest = tokens.shadow("shadow-sm"), hover = tokens.shadow("shadow-md")
        let lifted = hovered && enabled
        // `install` inserts the last shadow lowest: the hover layers come first.
        // The card's opaque `surface-raised` background covers the interior, so
        // no per-shadow cutout mask (which forces offscreen Metal passes) is needed.
        let layers = BoxShadowLayers.install(rest + hover, on: layer, bounds: bounds,
                                             radius: tokens.number("r-xl"), maskInterior: false)
        hoverShadows = Array(layers.prefix(hover.count))
        restShadows = Array(layers.dropFirst(hover.count))
        CATransaction.begin(); CATransaction.setDisableActions(true)
        hoverShadows.forEach { $0.opacity = lifted ? 1 : 0 }
        restShadows.forEach { $0.opacity = lifted ? 0 : 1 }
        CATransaction.commit()
    }

    /// Hover shadow opacity (0 at rest, 1 lifted), for tests.
    var hoverShadowOpacity: Float { hoverShadows.first?.opacity ?? 0 }

    /// Shipping `.history-card:hover`: the card lifts 2 pt and its shadow
    /// deepens over `--dur-3` `--ease-standard` (instantly under Reduce
    /// Motion) as its border strengthens.
    private func setHovered(_ value: Bool) {
        hovered = value
        needsDisplay = true
        wantsLayer = true
        guard let layer else { return }
        let lifted: Float = value && enabled ? 1 : 0
        let tween = NativeMotion.transition("history_card_hover", tokens: tokens)
        let live = tween.duration > 0 && window?.isVisible == true
        for (shadow, target) in hoverShadows.map({ ($0, lifted) }) + restShadows.map({ ($0, 1 - lifted) }) {
            let from = (shadow.presentation() ?? shadow).opacity
            CATransaction.begin(); CATransaction.setDisableActions(true)
            shadow.opacity = target
            CATransaction.commit()
            guard live, from != target else { continue }
            let fade = CABasicAnimation(keyPath: "opacity")
            fade.fromValue = from; fade.toValue = target
            fade.duration = tween.duration; fade.timingFunction = tween.timing
            shadow.add(fade, forKey: "history-card-shadow")
        }
        let down: CGFloat = (layer.superlayer?.contentsAreFlipped() ?? superview?.isFlipped ?? true) ? 1 : -1
        let target = value && enabled ? CATransform3DMakeTranslation(0, -2 * down, 0) : CATransform3DIdentity
        let from = layer.presentation()?.transform ?? layer.transform
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        layer.transform = target
        CATransaction.commit()
        guard live else { return }
        let animation = CABasicAnimation(keyPath: "transform")
        animation.fromValue = NSValue(caTransform3D: from)
        animation.toValue = NSValue(caTransform3D: target)
        animation.duration = tween.duration
        animation.timingFunction = tween.timing
        layer.add(animation, forKey: "history-card-hover")
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        guard enabled, let card else { return nil }
        requestSelection()
        let menu = NSMenu()
        let copy = HistoryCopy.current
        for action in card.menu {
            let item = ClosureMenuItem(title: copy.label(action)) { [weak self] in self?.onAction(action) }
            menu.addItem(item)
        }
        if !card.menu.isEmpty { menu.addItem(.separator()) }
        menu.addItem(ClosureMenuItem(title: card.deleteLabel) { [weak self] in self?.onDelete() })
        return menu
    }

    override func draw(_ dirtyRect: NSRect) {
        let radius = tokens.number("r-xl")
        let shape = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        tokens.color("surface-raised").setFill(); shape.fill()
        tokens.color("border-subtle").setFill()
        NSRect(x: 0, y: 168, width: bounds.width, height: 1).fill()
        let ring = selected || window?.firstResponder === self
        (ring ? tokens.color("theme-accent") : hovered && enabled ? tokens.color("border-strong")
            : tokens.color("border-subtle")).setStroke()
        let outline = NSBezierPath(roundedRect: bounds.insetBy(dx: ring ? 1 : 0.5, dy: ring ? 1 : 0.5),
                                   xRadius: radius, yRadius: radius)
        outline.lineWidth = ring ? 2 : 1
        outline.stroke()
    }
}

/// Menu item that runs a closure; retains nothing beyond the closure.
final class ClosureMenuItem: NSMenuItem {
    private let run: () -> Void
    init(title: String, run: @escaping () -> Void) {
        self.run = run
        super.init(title: title, action: #selector(runAction), keyEquivalent: "")
        target = self
    }
    required init(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    @objc private func runAction() { run() }
}

/// `.history-grid` document view: virtualized auto-fill cards with an explicit
/// selection. Exposes table-like accessors (`numberOfRows`, `selectedRow`,
/// `selectRowIndexes`) so the controller and tests address cards by position.
final class HistoryGridView: NSView {
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    let tokens: Tokens
    private(set) var items: [HistoryGridItem] = []
    private(set) var selectedRow = -1
    var enabled = true { didSet { if oldValue != enabled { tile(force: true) } } }
    /// Programmatic and user selection changes, like NSTableView's delegate.
    var onSelectionChange: () -> Void = {}
    var onOpen: (Int) -> Void = { _ in }
    var onAction: (Int, HistoryCardAction) -> Void = { _, _ in }
    var onDelete: (Int) -> Void = { _ in }
    var onNeedsThumbnail: (Int) -> Void = { _ in }
    var onPrepareDrag: (Int, @escaping (Result<String, Error>) -> Void) -> Void = { _, _ in }
    var onDragError: (Int, Error) -> Void = { _, _ in }
    /// Escape: back out of an armed Delete / Delete all.
    var onCancel: () -> Void = {}
    /// The tiled cards changed, so the window's Tab loop needs relinking.
    var onKeyViewsChanged: () -> Void = {}
    private var layoutCache: (width: CGFloat, layout: HistoryGridLayout)?
    private var itemsRevision: UInt64 = 0
    private var rowExtrasCache: (revision: UInt64, cardWidth: CGFloat, columns: Int, extras: [Int: CGFloat])?
    /// One card column in a compact window (shipping `@media (max-width: 720px)`).
    var compact = false {
        didSet { if oldValue != compact { layoutCache = nil; tile(force: true) } }
    }
    /// Padding around the card grid inside the document view, so the top row's
    /// `-2 pt` hover lift and outer card shadows stay inside the scroll clip view.
    var gridInsets = NSEdgeInsets(top: 0, left: 0, bottom: 0, right: 0) {
        didSet {
            if oldValue.top != gridInsets.top || oldValue.left != gridInsets.left
                || oldValue.bottom != gridInsets.bottom || oldValue.right != gridInsets.right {
                layoutCache = nil
                tile(force: true)
            }
        }
    }
    private var cards: [String: HistoryCardView] = [:]
    private var rowByID: [String: Int] = [:]
    private var observing = false
    /// While the window is closed, keep no card views (or their layers); the
    /// next show tiles again from `items`.
    var suspended = false {
        didSet {
            guard oldValue != suspended else { return }
            if suspended {
                for view in cards.values { view.removeFromSuperview() }
                cards = [:]
                onKeyViewsChanged()
            } else {
                tile(force: true)
            }
        }
    }

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        setAccessibilityElement(true)
        setAccessibilityRole(.list)
        setAccessibilityLabel(HistoryCopy.current.gridLabel)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    deinit { NotificationCenter.default.removeObserver(self) }

    var numberOfRows: Int { items.count }
    var visibleCards: [HistoryCardView] {
        cards.values.filter { !$0.isHidden }.sorted { ($0.frame.minY, $0.frame.minX) < ($1.frame.minY, $1.frame.minX) }
    }
    func card(at row: Int) -> HistoryCardView? {
        guard items.indices.contains(row) else { return nil }
        return cards[items[row].id]
    }

    func selectRowIndexes(_ indexes: IndexSet, byExtendingSelection extend: Bool) {
        setSelectedRow(indexes.first.flatMap { items.indices.contains($0) ? $0 : nil } ?? -1, notify: true)
    }

    /// Selection without a change callback, for controller-driven reloads.
    func setSelectedRow(_ row: Int, notify: Bool) {
        let row = items.indices.contains(row) ? row : -1
        guard row != selectedRow else { return }
        let previous = selectedRow
        selectedRow = row
        if previous >= 0, previous < items.count, let card = cards[items[previous].id] {
            card.selected = false
        }
        if row >= 0, let card = cards[items[row].id] {
            card.selected = true
        }
        if row >= 0 { scrollRowToVisible(row) }
        if notify { onSelectionChange() }
    }

    func reload(_ items: [HistoryGridItem]) {
        self.items = items
        var indexByID: [String: Int] = [:]
        indexByID.reserveCapacity(items.count)
        for (index, item) in items.enumerated() {
            indexByID[item.id] = index
        }
        rowByID = indexByID
        itemsRevision &+= 1
        rowExtrasCache = nil
        if selectedRow >= items.count { selectedRow = -1 }
        tile(force: true)
    }

    /// Update one card's decoded thumbnail in place without rebuilding the grid.
    func setThumbnail(_ image: NSImage, for id: String) {
        guard let row = row(for: id) else {
            cards[id]?.thumbnail.image = image
            return
        }
        items[row].image = image
        cards[id]?.updateThumbnail(image, item: items[row], enabled: enabled)
    }

    /// Release an evicted off-screen thumbnail from the grid's backing items.
    func clearThumbnail(for id: String) {
        if let row = row(for: id) {
            items[row].image = nil
        }
        cards[id]?.thumbnail.image = nil
    }

    private func itemFrame(_ index: Int, layout: HistoryGridLayout, extras: [Int: CGFloat]) -> NSRect {
        layout.frame(index, extras: extras).offsetBy(dx: gridInsets.left, dy: gridInsets.top)
    }

    private func layoutRect(for rect: NSRect) -> NSRect {
        rect.offsetBy(dx: -gridInsets.left, dy: -gridInsets.top)
    }

    func scrollCardToVisible(_ card: HistoryCardView) {
        scrollToVisible(card.frame.insetBy(dx: 0, dy: -gridInsets.top))
    }

    func scrollRowToVisible(_ row: Int) {
        guard let layout = currentLayout(), items.indices.contains(row) else { return }
        let target = itemFrame(row, layout: layout, extras: rowExtras(layout))
        scrollToVisible(target.insetBy(dx: 0, dy: -gridInsets.top))
    }

    /// Rows grown by a card error or dropped-frame warning, keeping each row's tallest card.
    func rowExtras(_ layout: HistoryGridLayout) -> [Int: CGFloat] {
        if let cached = rowExtrasCache,
           cached.revision == itemsRevision,
           cached.cardWidth == layout.cardWidth,
           cached.columns == layout.columns {
            return cached.extras
        }
        var extras: [Int: CGFloat] = [:]
        for (index, item) in items.enumerated() {
            let warning = item.card?.warning == nil ? 0 : HistoryCardView.warningExtra
            let error = item.error.map {
                HistoryCardView.errorExtra($0, cardWidth: layout.cardWidth, tokens: tokens)
            } ?? 0
            guard warning + error > 0 else { continue }
            extras[index / layout.columns] = max(extras[index / layout.columns] ?? 0, warning + error)
        }
        rowExtrasCache = (itemsRevision, layout.cardWidth, layout.columns, extras)
        return extras
    }

    private func currentLayout() -> HistoryGridLayout? {
        let width = max(0, (enclosingScrollView?.contentSize.width ?? bounds.width)
            - gridInsets.left - gridInsets.right)
        if let cache = layoutCache, cache.width == width { return cache.layout }
        guard let layout = HistoryGridLayout.make(width: width, compact: compact,
                                                  transport: SettingsBridge()) else { return nil }
        layoutCache = (width, layout)
        return layout
    }

    override func viewDidMoveToSuperview() {
        super.viewDidMoveToSuperview()
        guard !observing, let clip = enclosingScrollView?.contentView else { return }
        observing = true
        clip.postsBoundsChangedNotifications = true
        clip.postsFrameChangedNotifications = true
        NotificationCenter.default.addObserver(self, selector: #selector(clipChanged),
                                               name: NSView.boundsDidChangeNotification, object: clip)
        NotificationCenter.default.addObserver(self, selector: #selector(clipChanged),
                                               name: NSView.frameDidChangeNotification, object: clip)
    }
    @objc private func clipChanged(_ notification: Notification) { tile(force: false) }

    /// Artifact IDs intersecting the current (or initial) viewport without the
    /// offscreen ±1 keyboard-focus prefetch rows.
    var firstScreenArtifactIDs: Set<String> {
        guard let scroll = enclosingScrollView, let layout = currentLayout() else { return [] }
        let shown = visibleRect.isEmpty ? NSRect(origin: .zero, size: scroll.contentSize) : visibleRect
        let extras = rowExtras(layout)
        return Set(layout.visibleItems(items.count, in: layoutRect(for: shown), extras: extras).map { items[$0].id })
    }

    /// Size the document to its rows and lay out only the visible cards.
    func tile(force: Bool) {
        guard let scroll = enclosingScrollView, let layout = currentLayout() else { return }
        let extras = rowExtras(layout)
        if suspended {
            // Hidden: no card views, but the first screen's thumbnails decode
            // now, so the next show draws its cards complete on the first frame.
            let shown = visibleRect.isEmpty ? NSRect(origin: .zero, size: scroll.contentSize) : visibleRect
            for index in layout.visibleItems(items.count, in: layoutRect(for: shown), extras: extras) where items[index].image == nil {
                onNeedsThumbnail(index)
            }
            return
        }
        let contentHeight = layout.contentHeight(items.count, extras: extras)
        let documentHeight = contentHeight > 0 ? gridInsets.top + contentHeight + gridInsets.bottom : 0
        let size = NSSize(width: scroll.contentSize.width,
                          height: max(scroll.contentSize.height, documentHeight))
        if frame.size != size { setFrameSize(size) }
        // One extra row each way, so Tab can reach the next card before it scrolls in.
        let visible = layout.visibleItems(items.count,
                                          in: layoutRect(for: visibleRect.insetBy(dx: 0, dy: -layout.cardHeight)),
                                          extras: extras)
        var membershipChanged = false
        var retained = Set<String>(minimumCapacity: visible.count)
        let copy = HistoryCopy.current
        for index in visible {
            let item = items[index]
            retained.insert(item.id)
            let view: HistoryCardView
            let created: Bool
            if let existing = cards[item.id] { view = existing; created = false }
            else {
                view = HistoryCardView(tokens: tokens)
                cards[item.id] = view; addSubview(view)
                if item.image == nil { onNeedsThumbnail(index) }
                created = true
                membershipChanged = true
            }
            if view.isHidden { view.isHidden = false }
            if view.baseHeight != layout.cardHeight { view.baseHeight = layout.cardHeight }
            let cardFrame = itemFrame(index, layout: layout, extras: extras)
            let resized = view.frame.size != cardFrame.size
            if view.frame != cardFrame { view.frame = cardFrame }
            // A scroll only moves cards; every item, selection or enabled
            // change tiles with `force`. Reconfiguring redraws each visible
            // card, which made every scroll frame re-render them all.
            guard force || created || resized else { continue }
            view.configure(item, selected: index == selectedRow, enabled: enabled, copy: copy)
            let id = item.id
            view.onSelect = { [weak self] in self?.userSelect(id) }
            view.onOpen = { [weak self] in
                guard let self, let row = self.row(for: id) else { return }
                self.onOpen(row)
            }
            view.onPrepareDrag = { [weak self] completion in
                guard let self, let row = self.row(for: id) else { return }
                self.onPrepareDrag(row, completion)
            }
            view.onDragError = { [weak self] error in
                guard let self, let row = self.row(for: id) else { return }
                self.onDragError(row, error)
            }
            view.onAction = { [weak self] action in
                guard let self, let row = self.row(for: id) else { return }
                self.onAction(row, action)
            }
            view.onDelete = { [weak self] in
                guard let self, let row = self.row(for: id) else { return }
                self.onDelete(row)
            }
            if force, item.image == nil, view.thumbnail.image == nil { onNeedsThumbnail(index) }
        }
        for (id, view) in cards where !retained.contains(id) {
            view.removeFromSuperview(); cards[id] = nil
            membershipChanged = true
        }
        if membershipChanged { onKeyViewsChanged() }
    }

    private func row(for id: String) -> Int? { rowByID[id] }

    private func userSelect(_ id: String) {
        guard let row = row(for: id) else { return }
        // A card control pressed from the keyboard keeps its focus.
        if !((window?.firstResponder as? NSView)?.isDescendant(of: self) ?? false) {
            window?.makeFirstResponder(self)
        }
        setSelectedRow(row, notify: true)
    }

    override func mouseDown(with event: NSEvent) { window?.makeFirstResponder(self) }

    private var copyTargetRow: Int? {
        if let responder = window?.firstResponder as? NSView,
           let card = sequence(first: responder, next: \.superview).compactMap({ $0 as? HistoryCardView }).first,
           let row = row(for: card.artifactID) {
            return row
        }
        return items.indices.contains(selectedRow) ? selectedRow : nil
    }

    /// Cmd+C copies a screenshot's image or a recording's file.
    private var copyAction: (row: Int, action: HistoryCardAction)? {
        guard enabled, let row = copyTargetRow, items[row].busy == nil,
              let menu = items[row].card?.menu,
              let action = [HistoryCardAction.copy, .copyFile].first(where: menu.contains) else { return nil }
        return (row, action)
    }

    private var canCopySelected: Bool { copyAction != nil }

    @objc func copy(_ sender: Any?) {
        guard let (row, action) = copyAction else { NSSound.beep(); return }
        onAction(row, action)
    }

    override func keyDown(with event: NSEvent) {
        // Arrows select even while actions are busy; Return opens only when idle.
        guard !items.isEmpty, let layout = currentLayout() else { super.keyDown(with: event); return }
        let delta: (Int, Int)?
        switch event.keyCode {
        case 123: delta = (-1, 0)
        case 124: delta = (1, 0)
        case 125: delta = (0, 1)
        case 126: delta = (0, -1)
        default: delta = nil
        }
        if let delta {
            let next = selectedRow < 0 ? 0 : layout.step(selectedRow, count: items.count, columns: delta.0, rows: delta.1)
            setSelectedRow(next, notify: true)
        } else if (event.keyCode == 36 || event.keyCode == 76), selectedRow >= 0, enabled {
            onOpen(selectedRow)
        } else if event.keyCode == 53 {
            onCancel()
        } else {
            super.keyDown(with: event)
        }
    }
}

extension HistoryGridView: NSMenuItemValidation {
    func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        if menuItem.action == #selector(NSText.copy(_:)) { return canCopySelected }
        return true
    }
}

/// `.history-filters` pill: a label and a faint count. `title` stays
/// "Label count" so the control is addressable; VoiceOver hears "Label, n captures".
final class HistoryFilterPill: NSButton {
    var tokens: Tokens
    let label: String
    var count = 0 { didSet { update() } }
    var active = false { didSet { state = active ? .on : .off; needsDisplay = true } }
    var actionBlock: () -> Void
    private var hovered = false
    private var tracking: NSTrackingArea?

    init(label: String, tokens: Tokens, action: @escaping () -> Void) {
        self.tokens = tokens; self.label = label; actionBlock = action
        super.init(frame: .zero)
        isBordered = false
        setButtonType(.pushOnPushOff)
        target = self
        self.action = #selector(activate)
        update()
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    @objc private func activate() { actionBlock(); state = active ? .on : .off }

    private func update() {
        title = "\(label) \(count)"
        setAccessibilityLabel("\(label), \(count) captures")
        needsDisplay = true
    }

    private var pillFont: NSFont { .capturesUI(ofSize: tokens.number("text-sm"), weight: .medium) }
    var preferredWidth: CGFloat {
        let label = (self.label as NSString).size(withAttributes: [.font: pillFont]).width
        let count = ("\(self.count)" as NSString).size(withAttributes: [.font: pillFont]).width
        return ceil(label + tokens.number("s-3") + count + 2 * tokens.number("s-4"))
    }

    override var isEnabled: Bool {
        didSet { window?.invalidateCursorRects(for: self); needsDisplay = true }
    }

    override func resetCursorRects() {
        if isEnabled { addCursorRect(bounds, cursor: .pointingHand) }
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
    override func becomeFirstResponder() -> Bool { needsDisplay = true; return super.becomeFirstResponder() }
    override func resignFirstResponder() -> Bool { needsDisplay = true; return super.resignFirstResponder() }

    override func draw(_ dirtyRect: NSRect) {
        let alpha: CGFloat = isEnabled ? 1 : 0.4
        let radius = bounds.height / 2
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        let hover = isEnabled && hovered && !active
        if active {
            tokens.color("surface-raised").faded(alpha).setFill(); path.fill()
            drawTactileSurface(in: path, radius: radius, tokens: tokens,
                               primary: false, hovered: hovered, pressed: cell?.isHighlighted == true,
                               isFlipped: isFlipped, alpha: alpha)
            tokens.color(hovered ? "border-strong" : "border").faded(alpha).setStroke()
            path.lineWidth = 1; path.stroke()
        } else if hover {
            tokens.color("surface-hover").setFill(); path.fill()
            tokens.color("border-subtle").setStroke(); path.lineWidth = 1; path.stroke()
        }
        let text = tokens.color(active || hover ? "text" : "text-subtle").faded(alpha)
        let labelAttributes: [NSAttributedString.Key: Any] = [.font: pillFont, .foregroundColor: text]
        let countAttributes: [NSAttributedString.Key: Any] = [
            .font: pillFont, .foregroundColor: tokens.color("text-faint").faded(alpha),
        ]
        let labelSize = (label as NSString).size(withAttributes: labelAttributes)
        let x = tokens.number("s-4"), y = (bounds.height - labelSize.height) / 2
        (label as NSString).draw(at: NSPoint(x: x, y: y), withAttributes: labelAttributes)
        ("\(count)" as NSString).draw(at: NSPoint(x: x + labelSize.width + tokens.number("s-3"), y: y),
                                      withAttributes: countAttributes)
        if window?.firstResponder === self {
            tokens.color("theme-accent").setStroke()
            let ring = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: radius - 1, yRadius: radius - 1)
            ring.lineWidth = 2; ring.stroke()
        }
    }
}

/// `.history-empty`: icon tile, title and body, centered in the grid area.
final class HistoryEmptyView: NSView {
    override var isFlipped: Bool { true }
    let tokens: Tokens
    let titleLabel = NSTextField(labelWithString: "")
    let bodyLabel = NSTextField(labelWithString: "")

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        titleLabel.font = .capturesUI(ofSize: tokens.number("text-lg"), weight: .semibold)
        titleLabel.textColor = tokens.color("text"); titleLabel.alignment = .center
        bodyLabel.font = .capturesUI(ofSize: tokens.number("text-md"))
        bodyLabel.textColor = tokens.color("text-subtle"); bodyLabel.alignment = .center
        addSubview(titleLabel); addSubview(bodyLabel)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func show(title: String, body: String?) {
        titleLabel.stringValue = title
        bodyLabel.stringValue = body ?? ""
        bodyLabel.isHidden = body == nil
        setAccessibilityLabel([title, body].compactMap { $0 }.joined(separator: ". "))
        needsLayout = true; needsDisplay = true
    }

    private var tile: NSRect {
        NSRect(x: (bounds.width - 52) / 2, y: max(0, (bounds.height - 140) / 2), width: 52, height: 52)
    }

    override func layout() {
        super.layout()
        let top = tile.maxY + tokens.number("s-5")
        titleLabel.frame = NSRect(x: 0, y: top, width: bounds.width, height: 22)
        bodyLabel.frame = NSRect(x: 0, y: top + 22 + tokens.number("s-3"), width: bounds.width, height: 20)
    }

    override func draw(_ dirtyRect: NSRect) {
        let radius = tokens.number("r-xl")
        let path = NSBezierPath(roundedRect: tile.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        tokens.color("surface-raised").setFill(); path.fill()
        tokens.color("border").setStroke(); path.lineWidth = 1; path.stroke()
        HistoryGlyph.drawHistory(in: tile.insetBy(dx: 13, dy: 13), color: tokens.color("text-subtle"), flipped: true)
    }
}

/// The grid moves its selection with the arrow keys. Like shipping, Tab then
/// visits every tiled card's controls in DOM order: open, Delete, actions.
extension HistoryGridView: KeyViewParticipant {
    var keyViewLeaf: Bool { true }
    var keyViewChildren: [NSView] {
        items.compactMap { cards[$0.id] }.flatMap { card -> [NSView] in
            [card.thumbnail, card.deleteButton] + card.actionButtons
        }
    }
}
extension HistoryThumbnailView: KeyViewParticipant {}

/// History cards lift on hover. Redrawing a drawn backing store inside the
/// lifted card made every hover hold about 100 MB of graphics memory until
/// Core Animation went idle (like the mini preview media), so the card and
/// its thumbnail hand the layer a bitmap of the same `draw(_:)` instead, in
/// the window's colour space at 8 bits per channel. Like AppKit's backing
/// store, the bitmap is drawn on the window's pixel grid: a card at a
/// fractional pixel position is offset by that fraction and cropped back.
private extension NSView {
    /// The fraction of a device pixel by which the bottom-left corner sits
    /// off the window's pixel grid.
    var pixelPhase: CGPoint {
        let scale = window?.backingScaleFactor ?? layer?.contentsScale ?? 2
        let corner = convert(NSPoint(x: bounds.minX, y: isFlipped ? bounds.maxY : bounds.minY), to: nil)
        let x = corner.x * scale, y = corner.y * scale
        return CGPoint(x: x - x.rounded(.down), y: y - y.rounded(.down))
    }

    /// Returns the pixel phase it drew at.
    @discardableResult func drawIntoLayerContents() -> CGPoint {
        guard let layer else { return .zero }
        let scale = window?.backingScaleFactor ?? layer.contentsScale
        let phase = pixelPhase
        let pixels = CGSize(width: bounds.width * scale, height: bounds.height * scale)
        let width = Int((pixels.width + phase.x).rounded(.up)), height = Int((pixels.height + phase.y).rounded(.up))
        guard pixels.width > 0, pixels.height > 0,
              let space = window?.colorSpace?.cgColorSpace ?? CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: space, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue
                                          | CGBitmapInfo.byteOrder32Little.rawValue)
        else { layer.contents = nil; return phase }
        context.translateBy(x: phase.x, y: phase.y)
        context.scaleBy(x: scale, y: scale)
        if isFlipped { context.translateBy(x: 0, y: bounds.height); context.scaleBy(x: 1, y: -1) }
        // AppKit clips draw(_:) to the bounds, which trims strokes that straddle the edge.
        context.clip(to: bounds)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: isFlipped)
        draw(bounds)
        NSGraphicsContext.restoreGraphicsState()
        layer.contentsScale = scale
        layer.contentsGravity = .resize
        // contentsRect is in unit coordinates from the top-left of the image.
        layer.contentsRect = CGRect(x: phase.x / CGFloat(width),
                                    y: (CGFloat(height) - phase.y - pixels.height) / CGFloat(height),
                                    width: pixels.width / CGFloat(width), height: pixels.height / CGFloat(height))
        layer.contents = context.makeImage()
        return phase
    }
}
