import AppKit
import UniformTypeIdentifiers

/// Keep NSSlider's native drawing and logarithmic 0–1 track, but expose the
/// shipping 5–800% zoom contract to keyboard and accessibility clients.
private final class EditorZoomSlider: NSSlider {
    override class var cellClass: AnyClass? {
        get { TokenSliderCell.self }
        set { super.cellClass = newValue }
    }
    override func accessibilityValue() -> Any? {
        NativeEditorViewport.sliderZoom(position: doubleValue).map { NSNumber(value: $0) }
    }
    override func accessibilityMinValue() -> Any? { NSNumber(value: 5) }
    override func accessibilityMaxValue() -> Any? { NSNumber(value: 800) }
    override func setAccessibilityValue(_ value: Any?) {
        guard let percent = (value as? NSNumber)?.doubleValue,
              let position = NativeEditorViewport.sliderPosition(percent: percent) else { return }
        _ = choosePosition(position)
    }
    override func accessibilityPerformIncrement() -> Bool {
        guard doubleValue < 1 else { return false }
        return choosePosition(doubleValue + 0.01)
    }
    override func accessibilityPerformDecrement() -> Bool {
        guard doubleValue > 0 else { return false }
        return choosePosition(doubleValue - 0.01)
    }
    override func isAccessibilitySelectorAllowed(_ selector: Selector) -> Bool {
        switch selector {
        case #selector(setAccessibilityValue(_:)): return isEnabled
        case #selector(accessibilityPerformIncrement): return isEnabled && doubleValue < 1
        case #selector(accessibilityPerformDecrement): return isEnabled && doubleValue > 0
        default: return super.isAccessibilitySelectorAllowed(selector)
        }
    }
    override func keyDown(with event: NSEvent) {
        guard event.modifierFlags.intersection([.command, .control, .option]).isEmpty else {
            super.keyDown(with: event); return
        }
        let position: Double
        switch event.keyCode {
        case 123, 125: position = doubleValue - 0.01
        case 124, 126: position = doubleValue + 0.01
        case 116: position = doubleValue + 0.1
        case 121: position = doubleValue - 0.1
        case 115: position = 0
        case 119: position = 1
        default: super.keyDown(with: event); return
        }
        _ = choosePosition(position)
    }
    private func choosePosition(_ position: Double) -> Bool {
        guard isEnabled else { return false }
        doubleValue = min(1, max(0, position))
        let accepted = sendAction(action, to: target)
        if accepted { NSAccessibility.post(element: self, notification: .valueChanged) }
        return accepted
    }
}

/// Keyboard-focusable, but pointer resizing never commits the active field editor.
private final class EditorInspectorDivider: NSView {
    var resize: (CGFloat?) -> Void = { _ in }
    var borderColor: NSColor = .clear { didSet { needsDisplay = true } }
    private var inspectorWidth: CGFloat = 280
    private var maximumWidth: CGFloat = 480
    private var lastX: CGFloat = 0
    private var dragging = false
    override var acceptsFirstResponder: Bool { true }
    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        toolTip = "Drag to resize · Double-click to reset"
    }
    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        needsDisplay = true; return accepted
    }
    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        needsDisplay = true; return accepted
    }
    override func drawFocusRingMask() { bounds.fill() }
    override var focusRingMaskBounds: NSRect { bounds }

    /// The window calls this before its canvas/document shortcuts. Consume
    /// every key except Tab, just like the shipping separator's stopPropagation.
    func handleShortcut(_ event: NSEvent) -> Bool {
        let step: CGFloat = event.modifierFlags.contains(.shift) ? 40 : 10
        switch event.keyCode {
        case 48: return false
        case 123: resize(min(step, maximumWidth - inspectorWidth))
        case 124: resize(max(-step, 280 - inspectorWidth))
        case 115: resize(280 - inspectorWidth)
        case 119: resize(maximumWidth - inspectorWidth)
        case 36, 76: resize(nil)
        default: break
        }
        return true
    }
    override func keyDown(with event: NSEvent) {
        guard !handleShortcut(event) else { return }
        if event.modifierFlags.contains(.shift) { window?.selectPreviousKeyView(self) }
        else { window?.selectNextKeyView(self) }
    }

    func updateWidth(_ width: CGFloat, maximum: CGFloat) {
        let changed = inspectorWidth != width
        inspectorWidth = width; maximumWidth = maximum
        setAccessibilityOrientation(.vertical)
        setAccessibilityMinValue(NSNumber(value: 280))
        setAccessibilityMaxValue(NSNumber(value: Double(maximum)))
        setAccessibilityValue(NSNumber(value: Double(width)))
        let description = width == width.rounded() ? String(Int(width)) : String(Double(width))
        setAccessibilityValueDescription("\(description) pixels wide")
        if changed { NSAccessibility.post(element: self, notification: .valueChanged) }
    }

    /// Route the gesture before NSWindow transfers focus to this key-view.
    /// Restoring the old responder afterwards would already commit its text.
    func handlePointer(_ event: NSEvent) -> Bool {
        switch event.type {
        case .leftMouseDown:
            guard let parent = superview, !isHiddenOrHasHiddenAncestor,
                  frame.contains(parent.convert(event.locationInWindow, from: nil)) else { return false }
            dragging = true
            mouseDown(with: event)
        case .leftMouseDragged:
            guard dragging else { return false }
            mouseDragged(with: event)
        case .leftMouseUp:
            guard dragging else { return false }
            dragging = false
        default: return false
        }
        return true
    }

    override func resetCursorRects() { addCursorRect(bounds, cursor: .resizeLeftRight) }
    override func mouseDown(with event: NSEvent) {
        lastX = event.locationInWindow.x
        if event.clickCount == 2 { resize(nil) }
    }
    override func mouseDragged(with event: NSEvent) {
        let x = event.locationInWindow.x
        resize(lastX - x)
        lastX = x
    }
    override func isAccessibilityElement() -> Bool { true }
    override func accessibilityRole() -> NSAccessibility.Role? { .splitter }
    override func accessibilityLabel() -> String? { "Resize properties panel" }
    override func accessibilityPerformIncrement() -> Bool {
        resize(min(10, maximumWidth - inspectorWidth)); return true
    }
    override func accessibilityPerformDecrement() -> Bool {
        resize(max(-10, 280 - inspectorWidth)); return true
    }
    override func draw(_ dirtyRect: NSRect) {
        borderColor.setFill()
        NSRect(x: bounds.midX, y: 0, width: 1, height: bounds.height).fill()
    }
}

struct ScreenshotEditorState: Equatable {
    private(set) var generation = 0
    private(set) var artifactID: String?
    private(set) var snapshot: NativeEditorSnapshot?
    private(set) var busy = false

    mutating func beginOpen(artifactID: String) -> Int {
        generation += 1; self.artifactID = artifactID; snapshot = nil; busy = true
        return generation
    }

    mutating func beginCommand() -> Int? {
        guard artifactID != nil, snapshot != nil, !busy else { return nil }
        busy = true; return generation
    }

    mutating func complete(_ value: NativeEditorSnapshot, generation: Int) -> Bool {
        guard self.generation == generation, artifactID == value.artifactID else { return false }
        snapshot = value; busy = false; return true
    }

    /// A background autosave's snapshot: same document, now in the draft.
    /// Ignored once a command is running or the session changed.
    mutating func autosaved(_ value: NativeEditorSnapshot, generation: Int) -> Bool {
        guard self.generation == generation, !busy, artifactID == value.artifactID,
              snapshot != nil else { return false }
        snapshot = value; return true
    }

    mutating func completeOutput(generation: Int, artifactID: String) -> Bool {
        guard self.generation == generation, self.artifactID == artifactID,
              snapshot != nil else { return false }
        busy = false; return true
    }

    mutating func fail(generation: Int) -> Bool {
        guard self.generation == generation else { return false }
        busy = false; return true
    }

    mutating func close() { generation += 1; artifactID = nil; snapshot = nil; busy = false }
}

/// Shipping `.screenshot-layer-list li`: a grip, a live preview over the
/// transparency checkerboard, the layer name over its muted kind, and eye,
/// lock and ⋯ quick actions. Hidden layers fade; locked rows dim the grip.
/// The selected row takes the selected surface with an accent border.
private final class EditorLayerCell: NSTableCellView {
    let titleLabel: NSTextField
    let detailLabel: NSTextField
    /// Shipping `.screenshot-layer-copy input`, shown while renaming.
    let renameField: NSTextField
    let iconName: String
    let thumbnail: NSImage?
    let coversPreview: Bool
    let layerLocked: Bool
    let layerVisible: Bool
    var rowSelected = false { didSet { needsDisplay = true } }
    let visibilityButton: CaptureButton
    let lockButton: CaptureButton
    let menuButton: CaptureButton
    private var tokens: Tokens { didSet { needsDisplay = true } }

    init(title: NSTextField, detail: NSTextField, rename: NSTextField, iconName: String,
         thumbnail: NSImage?, coversPreview: Bool, locked: Bool, visible: Bool, tokens: Tokens,
         visibility: CaptureButton, lock: CaptureButton, menu: CaptureButton) {
        titleLabel = title; detailLabel = detail; renameField = rename
        self.iconName = iconName; self.thumbnail = thumbnail; self.coversPreview = coversPreview
        layerLocked = locked; layerVisible = visible; self.tokens = tokens
        visibilityButton = visibility; lockButton = lock; menuButton = menu
        super.init(frame: .zero)
        let views: [NSView] = [title, detail, rename, visibility, lock, menu]
        views.forEach { addSubview($0) }
        textField = title
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var isFlipped: Bool { true }

    /// `.screenshot-layer-preview`: 44×32 after the 12pt grip column.
    var previewRect: NSRect {
        NSRect(x: 6 + 12 + 8, y: floor((bounds.height - 32) / 2), width: 44, height: 32)
    }

    override func layout() {
        super.layout()
        let trailingEdge = min(bounds.maxX, visibleRect.maxX) - 6
        let action = NSSize(width: 25, height: 28)
        let top = floor((bounds.height - action.height) / 2)
        menuButton.frame = NSRect(x: trailingEdge - action.width, y: top,
                                  width: action.width, height: action.height)
        lockButton.frame = menuButton.frame.offsetBy(dx: -(action.width + 2), dy: 0)
        visibilityButton.frame = lockButton.frame.offsetBy(dx: -(action.width + 2), dy: 0)
        let copyLeft = previewRect.maxX + 8
        let copyWidth = max(0, visibilityButton.frame.minX - 4 - copyLeft)
        titleLabel.frame = NSRect(x: copyLeft, y: bounds.midY - 18, width: copyWidth, height: 17)
        renameField.frame = NSRect(x: copyLeft, y: bounds.midY - 21, width: copyWidth, height: 22)
        detailLabel.frame = NSRect(x: copyLeft, y: bounds.midY + 2, width: copyWidth, height: 15)
    }

    override func draw(_ dirtyRect: NSRect) {
        let radius = tokens.number("r-lg")
        let row = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        if rowSelected {
            tokens.color("surface-selected").setFill(); row.fill()
            tokens.color("theme-accent").withAlphaComponent(0.4).setStroke(); row.lineWidth = 1; row.stroke()
        }
        super.draw(dirtyRect)
        tokens.color("text-subtle").withAlphaComponent(layerLocked ? 0.35 : 0.5).setStroke()
        ShippingIcons.stroke("grip", in: NSRect(x: 3, y: floor((bounds.height - 18) / 2), width: 18, height: 18))
        let preview = previewRect
        let fade: CGFloat = layerVisible ? 1 : 0.42
        NSGraphicsContext.saveGraphicsState()
        let frame = NSBezierPath(roundedRect: preview, xRadius: tokens.number("r-sm"), yRadius: tokens.number("r-sm"))
        frame.addClip()
        tokens.color("canvas-checker-b").setFill(); preview.fill()
        tokens.color("canvas-checker-a").setFill()
        let tile: CGFloat = 5
        var tileY = preview.minY
        var rowIndex = 0
        while tileY < preview.maxY {
            var tileX = preview.minX + (rowIndex % 2 == 0 ? 0 : tile)
            while tileX < preview.maxX {
                NSRect(x: tileX, y: tileY, width: tile, height: tile).fill()
                tileX += 2 * tile
            }
            tileY += tile; rowIndex += 1
        }
        if let thumbnail, thumbnail.size.width > 0, thumbnail.size.height > 0 {
            let widthScale = preview.width / thumbnail.size.width
            let heightScale = preview.height / thumbnail.size.height
            let scale = max(widthScale, heightScale)
            // Annotation thumbnails are complete, padded canvases. CSS fills
            // the well with that canvas; only image layers use object-fit: cover.
            let size = coversPreview
                ? NSSize(width: thumbnail.size.width * scale, height: thumbnail.size.height * scale)
                : preview.size
            let target = NSRect(x: preview.midX - size.width / 2, y: preview.midY - size.height / 2,
                                width: size.width, height: size.height)
            thumbnail.draw(in: target, from: .zero, operation: .sourceOver, fraction: fade,
                           respectFlipped: true, hints: nil)
        } else {
            tokens.color("text-muted").withAlphaComponent(fade).setStroke()
            ShippingIcons.stroke(iconName, in: NSRect(x: preview.midX - 9, y: preview.midY - 9, width: 18, height: 18))
        }
        NSGraphicsContext.restoreGraphicsState()
        tokens.color("border").setStroke()
        frame.lineWidth = 1; frame.stroke()
    }
}

/// Decoded shared-session row previews, keyed by their data URL so an
/// unchanged layer reuses its image across snapshots.
enum EditorLayerThumbnails {
    private static var cache: [String: NSImage] = [:]

    static func image(_ dataURL: String?) -> NSImage? {
        guard let dataURL else { return nil }
        if let cached = cache[dataURL] { return cached }
        let prefix = "data:image/png;base64,"
        guard dataURL.hasPrefix(prefix),
              let data = Data(base64Encoded: String(dataURL.dropFirst(prefix.count))),
              let image = NSImage(data: data) else { return nil }
        if cache.count > 256 { cache.removeAll() }
        cache[dataURL] = image
        return image
    }

    static func clear() {
        cache.removeAll()
    }
}

class EditorViewportGestureView: NSView {
    var onViewportZoom: ((Double, NSPoint) -> Void)?
    var onViewportPan: ((NSPoint) -> Void)?
    var onViewportPanBegan: (() -> Void)?
    private var viewportPanPoint: NSPoint?
    var isViewportPanning: Bool { viewportPanPoint != nil }
    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? {
        let target = super.hitTest(point)
        return target is NSImageView ? self : target
    }

    func claimsViewportPan(_ event: NSEvent) -> Bool {
        (event.type == .otherMouseDown && event.buttonNumber == 2)
            || (event.type == .leftMouseDown && !event.modifierFlags.intersection([.command, .control]).isEmpty)
    }
    func beginViewportPan(_ event: NSEvent) -> Bool {
        guard claimsViewportPan(event) else { return false }
        window?.makeFirstResponder(self)
        onViewportPanBegan?()
        viewportPanPoint = convert(event.locationInWindow, from: nil); return true
    }
    func continueViewportPan(_ event: NSEvent) -> Bool {
        guard let previous = viewportPanPoint else { return false }
        let next = convert(event.locationInWindow, from: nil)
        viewportPanPoint = next
        onViewportPan?(NSPoint(x: next.x - previous.x, y: next.y - previous.y)); return true
    }
    func endViewportPan() { viewportPanPoint = nil }
    override func mouseDown(with event: NSEvent) { if !beginViewportPan(event) { super.mouseDown(with: event) } }
    override func mouseDragged(with event: NSEvent) { if !continueViewportPan(event) { super.mouseDragged(with: event) } }
    override func mouseUp(with event: NSEvent) { _ = continueViewportPan(event); endViewportPan() }
    override func otherMouseDown(with event: NSEvent) { _ = beginViewportPan(event) }
    override func otherMouseDragged(with event: NSEvent) { _ = continueViewportPan(event) }
    override func otherMouseUp(with event: NSEvent) { _ = continueViewportPan(event); endViewportPan() }
    override func scrollWheel(with event: NSEvent) {
        guard !event.modifierFlags.intersection([.command, .control]).isEmpty
        else { super.scrollWheel(with: event); return }
        let pixels = event.hasPreciseScrollingDeltas ? -event.scrollingDeltaY : -event.scrollingDeltaY * 10
        guard let factor = NativeEditorViewport.wheelFactor(deltaPixels: pixels) else { return }
        onViewportZoom?(factor, convert(event.locationInWindow, from: nil))
    }
    override func magnify(with event: NSEvent) {
        let factor = 1 + Double(event.magnification)
        guard factor.isFinite, factor > 0 else { return }
        onViewportZoom?(factor, convert(event.locationInWindow, from: nil))
    }
    func cancelViewportPan() { viewportPanPoint = nil }
    override func setFrameSize(_ newSize: NSSize) {
        if newSize != frame.size { cancelViewportPan() }
        super.setFrameSize(newSize)
    }

    /// Image file drops onto the canvas. Every visible canvas gesture view
    /// forwards to one controller handler with points and optional live drag
    /// preview frames in its own coordinates.
    enum FileDropPhase { case hover, exit, drop }
    var fileDropHandler: ((FileDropPhase, [URL], NSPoint, CGRect?) -> Bool)? {
        didSet { if fileDropHandler != nil { registerForDraggedTypes([.fileURL]) } else { unregisterDraggedTypes() } }
    }
    private func draggedFileURLs(_ sender: NSDraggingInfo) -> [URL] {
        sender.draggingPasteboard.readObjects(forClasses: [NSURL.self],
            options: [.urlReadingFileURLsOnly: true]) as? [URL] ?? []
    }
    private func draggedPreviewFrame(_ sender: NSDraggingInfo) -> CGRect? {
        var combined = CGRect.null
        sender.enumerateDraggingItems(
            options: [],
            for: self,
            classes: [NSURL.self],
            searchOptions: [.urlReadingFileURLsOnly: true]
        ) { item, _, _ in
            let base = item.draggingFrame
            guard base.width > 1, base.height > 1 else { return }
            let resolved: CGRect
            if let components = item.imageComponents, !components.isEmpty {
                let iconComponents = components.filter { $0.key == .icon }
                let chosen = iconComponents.isEmpty ? components : iconComponents
                var local = CGRect.null
                for component in chosen {
                    let f = component.frame
                    if f.width > 1, f.height > 1 { local = local.union(f) }
                }
                if !local.isNull {
                    // `component.frame` is in `item.draggingFrame`'s unflipped local
                    // coordinate system (origin at bottom-left of `base`).
                    let y = self.isFlipped ? (base.maxY - local.maxY) : (base.minY + local.minY)
                    resolved = CGRect(x: base.minX + local.minX, y: y,
                                      width: local.width, height: local.height)
                } else {
                    resolved = base
                }
            } else {
                resolved = base
            }
            combined = combined.union(resolved)
        }
        return combined.isNull ? nil : combined
    }
    private func fileDrag(_ sender: NSDraggingInfo) -> NSDragOperation {
        let urls = draggedFileURLs(sender)
        guard !urls.isEmpty, let fileDropHandler,
              fileDropHandler(.hover, urls, convert(sender.draggingLocation, from: nil),
                              draggedPreviewFrame(sender)) else { return [] }
        return .copy
    }
    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { fileDrag(sender) }
    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { fileDrag(sender) }
    override func draggingExited(_ sender: NSDraggingInfo?) { _ = fileDropHandler?(.exit, [], .zero, nil) }
    override func prepareForDragOperation(_ sender: NSDraggingInfo) -> Bool { fileDropHandler != nil }
    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        let urls = draggedFileURLs(sender)
        guard !urls.isEmpty, let fileDropHandler else { return false }
        return fileDropHandler(.drop, urls, convert(sender.draggingLocation, from: nil), nil)
    }
    override func concludeDragOperation(_ sender: NSDraggingInfo?) { _ = fileDropHandler?(.exit, [], .zero, nil) }

    override var acceptsFirstResponder: Bool { true }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { cancelViewportPan() }
        else { super.keyDown(with: event) }
    }
    override func resignFirstResponder() -> Bool {
        cancelViewportPan(); return super.resignFirstResponder()
    }
}

final class EditorCropOverlay: EditorViewportGestureView {
    var tokens: Tokens? { didSet { needsDisplay = true } }
    var canvasSize = NSSize.zero { didSet { if canvasSize != oldValue { cancelGesture() } } }
    var imageRect: (() -> NSRect)?
    var selection: NSRect? { didSet { needsDisplay = true } }
    var aspect = 0.0 { didSet { updateModifier(shift: shiftHeld) } }
    var croppingEnabled = false {
        didSet {
            isHidden = !croppingEnabled
            if !croppingEnabled { cancelGesture() }
            window?.invalidateCursorRects(for: self)
        }
    }
    var onChange: ((NSRect) -> Void)?
    var onCancel: (() -> Void)?
    private var cropDrag: NativeEditorCropDrag?
    private var startPoint: NSPoint?
    private var currentPoint: NSPoint?
    private var shiftHeld = false
    private var moved = false

    private func canvasPoint(_ point: NSPoint) -> NSPoint {
        let image = imageRect?() ?? .zero
        return NSPoint(x: (point.x - image.minX) * canvasSize.width / image.width,
                       y: (point.y - image.minY) * canvasSize.height / image.height)
    }

    func begin(at point: NSPoint, shift: Bool = false) {
        guard croppingEnabled, bounds.contains(point),
              let image = imageRect?(), image.width > 0, image.height > 0 else { return }
        cancelGesture()
        cropDrag = NativeEditorCropDrag(origin: canvasPoint(point), canvas: canvasSize,
                                         aspect: aspect, shift: shift)
        startPoint = point; currentPoint = point; shiftHeld = shift
    }

    func drag(to point: NSPoint, shift: Bool = false) {
        guard let startPoint else { return }
        currentPoint = point; shiftHeld = shift
        moved = moved || hypot(point.x - startPoint.x, point.y - startPoint.y) >= 3
        guard moved, let rect = cropDrag?.update(current: canvasPoint(point), aspect: aspect, shift: shift)
        else { return }
        selection = rect; onChange?(rect)
    }

    func updateModifier(shift: Bool) {
        shiftHeld = shift
        if let currentPoint { drag(to: currentPoint, shift: shift) }
    }

    func end(at point: NSPoint, shift: Bool = false) {
        drag(to: point, shift: shift)
        cancelGesture() // Keep the candidate; only Apply crop changes the document.
    }

    func cancelGesture() {
        cropDrag = nil; startPoint = nil; currentPoint = nil; moved = false
    }

    override func mouseDown(with event: NSEvent) {
        if beginViewportPan(event) { cancelGesture(); return }
        guard event.buttonNumber == 0 else { return }
        window?.makeFirstResponder(self)
        begin(at: convert(event.locationInWindow, from: nil), shift: event.modifierFlags.contains(.shift))
    }
    override func mouseDragged(with event: NSEvent) {
        if continueViewportPan(event) { return }
        drag(to: convert(event.locationInWindow, from: nil), shift: event.modifierFlags.contains(.shift))
    }
    override func mouseUp(with event: NSEvent) {
        if isViewportPanning { _ = continueViewportPan(event); endViewportPan(); return }
        end(at: convert(event.locationInWindow, from: nil), shift: event.modifierFlags.contains(.shift))
    }
    override func flagsChanged(with event: NSEvent) { updateModifier(shift: event.modifierFlags.contains(.shift)) }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { cancelGesture(); cancelViewportPan(); onCancel?() }
        else { super.keyDown(with: event) }
    }
    override func resignFirstResponder() -> Bool { cancelGesture(); return super.resignFirstResponder() }
    override func setFrameSize(_ newSize: NSSize) {
        if newSize != frame.size { cancelGesture() }
        super.setFrameSize(newSize)
    }
    override func resetCursorRects() {
        if croppingEnabled { addCursorRect(bounds, cursor: .crosshair) }
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard let tokens, let selection, selection.width > 0, selection.height > 0,
              canvasSize.width > 0, canvasSize.height > 0, let image = imageRect?(),
              image.width > 0, image.height > 0 else { return }
        let scale = image.width / canvasSize.width
        let rect = NSRect(x: image.minX + selection.minX * scale,
                          y: image.minY + selection.minY * scale,
                          width: selection.width * scale, height: selection.height * scale).intersection(image)
        let visible = image.intersection(bounds)
        guard !rect.isNull, !visible.isNull else { return }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSBezierPath(rect: bounds.intersection(image)).addClip()
        tokens.color("glass-veil-heavy").setFill()
        for area in [NSRect(x: image.minX, y: image.minY, width: image.width, height: rect.minY - image.minY),
                     NSRect(x: image.minX, y: rect.maxY, width: image.width, height: image.maxY - rect.maxY),
                     NSRect(x: image.minX, y: rect.minY, width: rect.minX - image.minX, height: rect.height),
                     NSRect(x: rect.maxX, y: rect.minY, width: image.maxX - rect.maxX, height: rect.height)] {
            NSBezierPath(rect: area).fill()
        }
        let border = NSBezierPath(rect: rect)
        border.lineWidth = tokens.number("s-1")
        border.setLineDash([tokens.number("s-3"), tokens.number("s-2")], count: 2, phase: 0)
        tokens.color("glass-text").setStroke(); border.stroke()
        let label = NSAttributedString(string: String(format: "%.0f × %.0f", Double(selection.width), Double(selection.height)),
            attributes: [.font: NSFont.capturesUI(ofSize: tokens.number("text-sm")),
                         .foregroundColor: tokens.color("glass-text")])
        let padding = tokens.number("s-2")
        let size = label.size()
        let origin = NSPoint(x: min(max(rect.midX - size.width / 2, visible.minX + padding),
                                    max(visible.minX + padding, visible.maxX - size.width - padding)),
                             y: min(max(rect.minY + padding, visible.minY + padding),
                                    max(visible.minY + padding, visible.maxY - size.height - padding)))
        tokens.color("glass-strong").setFill()
        NSBezierPath(roundedRect: NSRect(origin: origin, size: size).insetBy(dx: -padding, dy: -padding),
                     xRadius: tokens.number("r-sm"), yRadius: tokens.number("r-sm")).fill()
        label.draw(at: origin)
    }
}

final class EditorDrawOverlay: EditorViewportGestureView {
    enum Shape: String, CaseIterable {
        case rectangle, ellipse, line, arrow, pen, wand, erase, restore, text
        case triangle, diamond, star

        var isBackgroundBrush: Bool { self == .erase || self == .restore }

        var polygonGeometryKind: UInt32? {
            switch self {
            case .triangle: return 2
            case .diamond: return 3
            case .star: return 4
            default: return nil
            }
        }
    }

    var shape: Shape = .rectangle {
        didSet {
            if shape != oldValue {
                cancelGesture()
                if !shape.isBackgroundBrush { updateBrushHover(nil) }
                window?.invalidateCursorRects(for: self)
            }
        }
    }
    var canvasSize = NSSize.zero {
        didSet { if canvasSize != oldValue { cancelGesture() }; needsDisplay = true }
    }
    /// Live keyboard modifiers (⌘ pans); tests pin them.
    var currentModifiers: () -> NSEvent.ModifierFlags = { NSEvent.modifierFlags }
    var drawingEnabled = false {
        didSet {
            isHidden = !drawingEnabled
            if !drawingEnabled { cancelGesture() }
            window?.invalidateCursorRects(for: self)
        }
    }
    var onBegin: (() -> Void)?
    var onComplete: ((Shape, NSPoint, NSPoint, [NSPoint]) -> Void)?
    var onPreview: ((Shape, NSPoint, NSPoint, [NSPoint]) -> Void)?
    var onPreviewCancel: (() -> Void)?
    var pixelPreviewVisible = false { didSet { needsDisplay = true } }
    var onWand: ((NSPoint) -> Void)?
    /// Pointer hover in view coordinates, nil on exit (the Wand loupe).
    var onHover: ((NSPoint?) -> Void)?
    private var hoverTracking: NSTrackingArea?
    var onBackgroundBrush: ((Shape, [NSPoint]) -> Void)?
    var brushDiameter: CGFloat = 28 { didSet { needsDisplay = true } }
    var brushOutlineColor = NSColor.labelColor
    /// Restore ring fill (`rgba(var(--theme-accent-rgb), 0.08)`).
    var brushAccentColor = NSColor.controlAccentColor
    /// Whether a document point lies on a visible image (shipping
    /// `hitTestImageElement`); the brush ring shows only there until a stroke starts.
    var brushOverImage: ((NSPoint) -> Bool)?
    /// The pointer while Erase/Restore hovers the canvas; nil after exit.
    private(set) var brushHoverPoint: NSPoint?
    var fillColor = NSColor.controlAccentColor.withAlphaComponent(0.22)
    var strokeColor = NSColor.controlAccentColor
    var annotationOpacity: CGFloat = 1 { didSet { needsDisplay = true } }
    var annotationStrokeWidth: CGFloat = 8 { didSet { needsDisplay = true } }
    var annotationStrokeEnabled = false { didSet { needsDisplay = true } }
    var annotationFillEnabled = true { didSet { needsDisplay = true } }
    var imageRect: (() -> NSRect)?
    private(set) var startPoint: NSPoint?
    private(set) var currentPoint: NSPoint?
    private(set) var penPoints: [NSPoint] = []
    private(set) var brushPoints: [NSPoint] = []
    private var previousMouseCoalescing: Bool?

    deinit {
        if let previousMouseCoalescing { NSEvent.isMouseCoalescingEnabled = previousMouseCoalescing }
    }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func setFrameSize(_ newSize: NSSize) {
        if newSize != frame.size { cancelGesture() }
        super.setFrameSize(newSize)
    }

    var presentedImageRect: NSRect {
        if let imageRect { return imageRect() }
        guard canvasSize.width > 0, canvasSize.height > 0,
              bounds.width > 0, bounds.height > 0 else { return .zero }
        let scale = min(bounds.width / canvasSize.width, bounds.height / canvasSize.height)
        let size = NSSize(width: canvasSize.width * scale, height: canvasSize.height * scale)
        return NSRect(x: (bounds.width - size.width) / 2,
                      y: (bounds.height - size.height) / 2,
                      width: size.width, height: size.height)
    }

    func canvasPoint(for point: NSPoint) -> NSPoint {
        let image = presentedImageRect
        guard image.width > 0, image.height > 0 else { return .zero }
        return NSPoint(x: (point.x - image.minX) * canvasSize.width / image.width,
                       y: (point.y - image.minY) * canvasSize.height / image.height)
    }

    func begin(at point: NSPoint) {
        guard drawingEnabled, presentedImageRect.width > 0 else { return }
        if shape == .text && !bounds.contains(point) { return }
        if (shape == .wand || shape.isBackgroundBrush)
            && (!bounds.contains(point) || !presentedImageRect.contains(point)) { return }
        cancelGesture()
        onBegin?()
        startPoint = point; currentPoint = point; needsDisplay = true
        if shape == .pen {
            penPoints = [canvasPoint(for: point)]
            previousMouseCoalescing = NSEvent.isMouseCoalescingEnabled
            NSEvent.isMouseCoalescingEnabled = false
        } else if shape.isBackgroundBrush {
            brushPoints = [canvasPoint(for: point)]
        }
        notifyPreview()
    }

    func drag(to point: NSPoint) {
        guard startPoint != nil else { return }
        currentPoint = point
        if !pixelPreviewVisible { needsDisplay = true }
        if shape == .pen, let last = penPoints.last {
            let next = canvasPoint(for: point)
            let minimum = 1.5 * canvasSize.width / presentedImageRect.width
            if hypot(next.x - last.x, next.y - last.y) >= minimum { penPoints.append(next) }
        } else if shape.isBackgroundBrush {
            brushPoints.append(canvasPoint(for: point))
        }
        notifyPreview()
    }

    private func notifyPreview() {
        guard shape != .wand, shape != .text,
              let startPoint, let currentPoint else { return }
        onPreview?(shape, canvasPoint(for: startPoint), canvasPoint(for: currentPoint),
                   shape.isBackgroundBrush ? brushPoints : penPoints)
    }

    func end(at point: NSPoint) {
        guard let startPoint else { return }
        currentPoint = point
        let start = canvasPoint(for: startPoint)
        let end = canvasPoint(for: point)
        let points = penPoints
        var backgroundPoints = brushPoints
        let arrowLength = hypot(point.x - startPoint.x, point.y - startPoint.y)
        // End after the commit so its preview frame stays until the render lands.
        defer { cancelGesture() }
        if shape == .wand {
            guard arrowLength < 3, bounds.contains(point), presentedImageRect.contains(point) else { return }
            onWand?(start)
            return
        }
        if shape == .text {
            guard arrowLength < 3, bounds.contains(point) else { return }
            onComplete?(shape, start, start, [])
            return
        }
        if shape.isBackgroundBrush {
            // Shipping stamps the release even at the last natural pixel: soft
            // edges accumulate, so deduplicating samples would change alpha.
            backgroundPoints.append(end)
            onBackgroundBrush?(shape, backgroundPoints)
            return
        }
        switch shape {
        case .rectangle, .ellipse, .triangle, .diamond, .star:
            guard start.x != end.x, start.y != end.y else { return }
        case .arrow:
            guard arrowLength >= 3,
                  let geometry = NativeEditorDrawGeometry(arrow: true, samples: [start, end]),
                  !geometry.points.isEmpty else { return }
        case .line, .pen: break
        case .text: preconditionFailure("handled above")
        case .wand: preconditionFailure("handled above")
        case .erase, .restore: preconditionFailure("handled above")
        }
        // Like shipping, Pen accepts movement samples, not the release location.
        onComplete?(shape, start, end, points)
    }

    /// The ring at the pointer (or the stroke's latest point), unclipped by
    /// the image like shipping's fixed-position ring.
    private func drawBrushRing() {
        guard let center = startPoint != nil ? currentPoint : brushHoverPoint,
              brushHover(at: center) == .ring, canvasSize.width > 0 else { return }
        let scale = presentedImageRect.width / canvasSize.width
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NativeBrushRing.draw(center: center, diameter: NativeBrushRing.diameter(size: brushDiameter, scale: scale),
                             restore: shape == .restore, accent: brushAccentColor)
    }

    func cancelGesture() {
        let active = startPoint != nil || pixelPreviewVisible
        startPoint = nil; currentPoint = nil; needsDisplay = true
        penPoints.removeAll(keepingCapacity: true)
        brushPoints.removeAll(keepingCapacity: true)
        if let previousMouseCoalescing {
            NSEvent.isMouseCoalescingEnabled = previousMouseCoalescing
            self.previousMouseCoalescing = nil
        }
        if active { onPreviewCancel?() }
    }

    override func mouseDown(with event: NSEvent) {
        if beginViewportPan(event) { cancelGesture(); return }
        guard event.buttonNumber == 0, !event.modifierFlags.contains(.command) else { return }
        window?.makeFirstResponder(self)
        begin(at: convert(event.locationInWindow, from: nil))
    }

    override func mouseDragged(with event: NSEvent) {
        if continueViewportPan(event) { return }
        let point = convert(event.locationInWindow, from: nil)
        drag(to: point)
        if shape.isBackgroundBrush { updateBrushHover(point) }
    }

    override func mouseUp(with event: NSEvent) {
        if isViewportPanning { _ = continueViewportPan(event); endViewportPan(); return }
        let point = convert(event.locationInWindow, from: nil)
        end(at: point)
        // Stay on the ring after a stroke ends, as shipping does.
        if shape.isBackgroundBrush { updateBrushHover(point) }
    }

    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { cancelGesture(); cancelViewportPan() }
        else { super.keyDown(with: event) }
    }

    override func resignFirstResponder() -> Bool {
        cancelGesture()
        return super.resignFirstResponder()
    }

    override func resetCursorRects() {
        // Erase/Restore set their cursor per pointer position instead.
        if drawingEnabled && !shape.isBackgroundBrush { addCursorRect(bounds, cursor: .crosshair) }
    }

    /// Shipping `syncRemoveBgHoverCursor` for Erase/Restore at `point`.
    func brushHover(at point: NSPoint?) -> NativeBrushRing.Hover? {
        guard drawingEnabled, shape.isBackgroundBrush, let point else { return nil }
        let stroking = startPoint != nil
        let panning = isViewportPanning || currentModifiers().contains(.command)
        let overImage = presentedImageRect.contains(point)
            && (brushOverImage?(canvasPoint(for: point)) ?? true)
        return NativeBrushRing.hover(overImage: overImage, stroking: stroking, panning: panning)
    }

    private func brushRingDirtyRect(at point: NSPoint?) -> NSRect? {
        guard let point, canvasSize.width > 0 else { return nil }
        let scale = presentedImageRect.width / canvasSize.width
        let radius = NativeBrushRing.diameter(size: brushDiameter, scale: scale) / 2 + 4
        return NSRect(x: point.x - radius, y: point.y - radius,
                      width: radius * 2, height: radius * 2).integral
    }

    private func invalidateBrushRing(from oldPoint: NSPoint?, to newPoint: NSPoint?) {
        if let oldRect = brushRingDirtyRect(at: oldPoint) { setNeedsDisplay(oldRect) }
        if let newRect = brushRingDirtyRect(at: newPoint) { setNeedsDisplay(newRect) }
    }

    private var appliedBrushCursor = false

    private func updateBrushHover(_ point: NSPoint?) {
        guard shape.isBackgroundBrush else {
            if let old = brushHoverPoint {
                brushHoverPoint = nil
                invalidateBrushRing(from: old, to: nil)
            }
            if appliedBrushCursor {
                appliedBrushCursor = false
                NSCursor.arrow.set()
            }
            return
        }
        let previous = brushHoverPoint
        if previous != point {
            brushHoverPoint = point
            invalidateBrushRing(from: previous, to: point)
        }
        switch brushHover(at: point) {
        case .ring?:
            appliedBrushCursor = true
            NativeBrushRing.blankCursor.set()
        case .notAllowed?:
            appliedBrushCursor = true
            NSCursor.operationNotAllowed.set()
        case .pan?, nil:
            if appliedBrushCursor || point != nil {
                appliedBrushCursor = false
                NSCursor.arrow.set()
            }
        }
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverTracking { removeTrackingArea(hoverTracking) }
        let tracking = NSTrackingArea(rect: .zero,
            options: [.mouseMoved, .mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect],
            owner: self, userInfo: nil)
        addTrackingArea(tracking); hoverTracking = tracking
    }

    override func mouseMoved(with event: NSEvent) {
        super.mouseMoved(with: event)
        let point = convert(event.locationInWindow, from: nil)
        updateBrushHover(point)
        onHover?(point)
    }

    override func mouseEntered(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        updateBrushHover(point)
        onHover?(point)
    }

    override func mouseExited(with event: NSEvent) {
        // Leaving the canvas hides the ring unless a stroke is under way.
        updateBrushHover(startPoint != nil ? currentPoint : nil)
        onHover?(nil)
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        defer { drawBrushRing() }
        guard let startPoint, let currentPoint else { return }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSBezierPath(rect: bounds).addClip()
        if shape == .wand || shape == .text || pixelPreviewVisible { return }
        if shape.isBackgroundBrush {
            let image = presentedImageRect
            let scale = image.width / canvasSize.width
            NSBezierPath(rect: bounds.intersection(image)).addClip()
            let displayPoints = brushPoints.map {
                NSPoint(x: image.minX + $0.x * scale, y: image.minY + $0.y * scale)
            }
            guard let first = displayPoints.first else { return }
            let path = NSBezierPath(); path.move(to: first)
            displayPoints.dropFirst().forEach { path.line(to: $0) }
            brushOutlineColor.setStroke()
            path.lineWidth = 1.5; path.lineCapStyle = .round
            path.lineJoinStyle = .round
            path.stroke()
            return
        }
        // Composite the annotation once, including overlapping fill and stroke.
        // Erase/Restore guides above do not use annotation opacity.
        let context = NSGraphicsContext.current?.cgContext
        let needsLayer = annotationOpacity < 0.999
        if needsLayer {
            context?.setAlpha(annotationOpacity)
            context?.beginTransparencyLayer(auxiliaryInfo: nil)
        }
        defer { if needsLayer { context?.endTransparencyLayer() } }
        if shape == .line || shape == .arrow || shape == .pen || shape.polygonGeometryKind != nil {
            let samples = shape == .pen ? penPoints : [canvasPoint(for: startPoint), canvasPoint(for: currentPoint)]
            let kind = shape.polygonGeometryKind ?? (shape == .arrow ? 0 : 1)
            guard let geometry = NativeEditorDrawGeometry(kind: kind, samples: samples,
                                                         strokeWidth: Double(annotationStrokeWidth)),
                  let first = geometry.points.first else { return }
            let image = presentedImageRect
            let scale = image.width / canvasSize.width
            let position: (NSPoint) -> NSPoint = {
                NSPoint(x: image.minX + $0.x * scale, y: image.minY + $0.y * scale)
            }
            let path = NSBezierPath(); path.move(to: position(first))
            geometry.points.dropFirst().forEach { path.line(to: position($0)) }
            strokeColor.setFill(); strokeColor.setStroke()
            if shape.polygonGeometryKind != nil {
                path.close()
                if annotationFillEnabled { fillColor.setFill(); path.fill() }
                if annotationStrokeEnabled { path.lineWidth = annotationStrokeWidth * scale; path.stroke() }
            } else if shape == .arrow { path.close(); path.fill() }
            else if geometry.points.allSatisfy({ $0 == first }) {
                let radius = annotationStrokeWidth * scale / 2
                let center = position(first)
                NSBezierPath(ovalIn: NSRect(x: center.x - radius, y: center.y - radius,
                                           width: radius * 2, height: radius * 2)).fill()
            } else {
                path.lineWidth = annotationStrokeWidth * scale
                path.lineCapStyle = .round; path.lineJoinStyle = .round; path.stroke()
            }
            return
        }
        let rect = NSRect(x: min(startPoint.x, currentPoint.x),
                          y: min(startPoint.y, currentPoint.y),
                          width: abs(currentPoint.x - startPoint.x),
                          height: abs(currentPoint.y - startPoint.y))
        let path = shape == .rectangle ? NSBezierPath(rect: rect)
            : NSBezierPath(ovalIn: rect)
        if annotationFillEnabled { fillColor.setFill(); path.fill() }
        if annotationStrokeEnabled {
            strokeColor.setStroke()
            path.lineWidth = annotationStrokeWidth * presentedImageRect.width / canvasSize.width
            path.stroke()
        }
    }
}

final class EditorSelectionOverlay: EditorViewportGestureView {
    var canvasSize = NSSize.zero { didSet { cancelGesture(); needsDisplay = true } }
    var selectionEnabled = false {
        didSet { if !selectionEnabled { cancelGesture() }; isHidden = !selectionEnabled; layoutExpandButton() }
    }
    /// Shape tools leave empty canvas to the drawing overlay underneath.
    var selectedOnly = false {
        didSet { if selectedOnly != oldValue { cancelGesture(); layoutExpandButton() } }
    }
    var selectedOutline: [CGPoint]? { didSet { releaseHeldOutline() } }
    /// A released transform's outline and angle, shown until the committed
    /// selection replaces them so the frame doesn't snap back while it renders.
    private(set) var heldOutline: [CGPoint]?
    private var heldRotation: Double?
    var selectedLayerID: String? { didSet { if selectedLayerID != oldValue { cancelGesture() }; needsDisplay = true } }
    var documentJSON: String? { didSet { if documentJSON != oldValue { cancelGesture() } } }
    var textBoundsJSON: String? { didSet { if textBoundsJSON != oldValue { cancelGesture() } } }
    var selectedIsText = false
    var selectedRotation = 0.0 { didSet { needsDisplay = true } }
    var rotationSnapDegrees = 15.0 {
        didSet { if rotationSnapDegrees != oldValue { cancelGesture() } }
    }
    var rotationEnabled = false { didSet { if !rotationEnabled { cancelGesture() }; needsDisplay = true } }
    var resizeEnabled = false { didSet { if !resizeEnabled { cancelGesture() }; needsDisplay = true } }
    var strokeColor = NSColor.controlAccentColor { didSet { needsDisplay = true } }
    var dotFill = NSColor.windowBackgroundColor { didSet { needsDisplay = true } }
    var hintFill = NSColor(white: 0.08, alpha: 0.9) { didSet { needsDisplay = true } }
    var hintText = NSColor.white { didSet { needsDisplay = true } }
    var imageRect: (() -> NSRect)?
    var hitTestLayer: ((CGPoint, Double) throws -> String?)?
    var outlineForLayer: ((String) -> [CGPoint]?)?
    var isTextLayer: ((String) -> Bool)?
    var onSelect: ((String?) -> Void)?
    var onMove: ((String, CGFloat, CGFloat, Double) -> Void)?
    var onRotate: ((String, Double) -> Void)?
    var onResize: ((String, String, CGPoint, Double, Bool) -> Void)?
    var onPreview: ((String, [String: Any]) -> Void)?
    var onPreviewCancel: (() -> Void)?
    var pixelPreviewVisible = false { didSet { needsDisplay = true } }
    var workerPreview: EditorDrawingPreview? { didSet { needsDisplay = true } }
    var onDoubleClick: ((CGPoint, Double) -> Bool)?
    var onError: ((Error) -> Void)?
    /// Curve dots for the selected visible, unlocked line/arrow.
    var curveHandles: NativeCurveHandles? { didSet { needsDisplay = true } }
    var curveHitTest: ((String, CGPoint, Double) -> NativeCurveHit?)?
    var curvePreviewer: ((String, [String: AnyHashable], CGPoint) -> NativeCurveHandles?)?
    var onCurve: ((String, [String: Any]) -> Void)?
    var hoverHintProvider: ((CGPoint, Double) -> String?)?
    /// The selected layer's overflow preview and its Expand canvas action.
    var expandPreview: NativeCanvasExpand? { didSet { layoutExpandButton(); needsDisplay = true } }
    var expandButton: CaptureButton? {
        didSet {
            oldValue?.removeFromSuperview()
            if let expandButton { addSubview(expandButton) }
            layoutExpandButton()
        }
    }
    private(set) var expandArmed = false { didSet { updateExpandClock() } }
    /// Resolves the armed ghost's breathing and edge loops; nil holds them still.
    var motionTokens: Tokens?
    var reducedMotion: () -> Bool = { NativeMotion.reduceMotion } {
        didSet { expandClock.reducedMotion = reducedMotion }
    }
    private lazy var expandClock: NativeEdgeEffectClock = {
        let clock = NativeEdgeEffectClock(view: self)
        clock.dirtyRect = { [weak self] in self?.activeExpandDirtyRect }
        return clock
    }()
    /// True while an armed or live Expand canvas edge effect schedules redraws.
    var isExpandAnimating: Bool { expandClock.isAnimating }
    var expandElapsed: Double { expandClock.elapsed }
    private var isLiveExpanding: Bool { startPoint != nil && curveLayerID == nil && liveExpand() != nil }
    private func updateExpandClock() { expandClock.update(running: expandArmed || isLiveExpanding) }
    private var activeExpandDirtyRect: CGRect? {
        guard canvasSize.width > 0, canvasSize.height > 0 else { return nil }
        let image = presentedImageRect, scale = image.width / canvasSize.width
        guard scale > 0 else { return nil }
        let mapRect: (CGRect) -> CGRect = {
            CGRect(x: image.minX + $0.minX * scale, y: image.minY + $0.minY * scale,
                   width: $0.width * scale, height: $0.height * scale)
        }
        let edges: [NativeCanvasExpand.Edge]
        let ghost: CGRect
        if startPoint != nil, curveLayerID == nil, let live = liveExpand() {
            edges = live.edges; ghost = mapRect(live.ghost)
        } else if expandArmed, let expandPreview, expandButton?.isHidden == false {
            edges = expandPreview.edges; ghost = mapRect(expandPreview.rect)
        } else {
            return nil
        }
        let depth = NativeEditorPreviewPaint.expand("horizon_depth", 68)
        var dirty = CGRect.null
        for edge in edges {
            dirty = dirty.union(NativeEdgeEffects.horizonDirtyRect(target: ghost, edge: edge, depth: depth))
        }
        return dirty.isNull ? nil : dirty
    }
    private(set) var hoverHint: String?
    private var hoverPoint: CGPoint?
    private var curveLayerID: String?
    private var curveHandle: [String: AnyHashable]?
    private(set) var curvePreview: NativeCurveHandles?
    private var hoverTracking: NSTrackingArea?
    private(set) var startPoint: CGPoint?
    private(set) var currentPoint: CGPoint?
    private var hitLayerID: String?
    private var transientOutline: [CGPoint]?
    private var rotationStartOutline: [CGPoint]?
    private var rotationStartRadians = 0.0
    private(set) var rotationPreview: NativeEditorRotationPreview?
    private var rotatingLayerID: String?
    private var snapRotation = false
    private var resizeDrag: NativeEditorResizeDrag?
    private var resizeHandle: Int?
    private(set) var resizePreview: NativeEditorResizePreview?
    private var lockResizeAspect = false
    private var moveDrag: NativeEditorMoveDrag?
    private(set) var movePreview: NativeEditorResizePreview?

    static let resizeHandleNames = ["nw", "n", "ne", "e", "se", "s", "sw", "w"]

    private var activeTextLayerID: String? {
        guard startPoint != nil else { return nil }
        if let id = rotatingLayerID ?? (resizeDrag != nil ? selectedLayerID : nil), selectedIsText { return id }
        if let id = hitLayerID, isTextLayer?(id) == true { return id }
        return nil
    }

    var displayedOutline: [CGPoint]? {
        if let id = activeTextLayerID {
            if let workerPreview { return workerPreview.selectionOutlines[id] }
            return outlineForLayer?(id) ?? selectedOutline
        }
        return resizePreview?.outline ?? movePreview?.outline ?? rotationPreview?.outline
            ?? (startPoint == nil ? heldOutline ?? selectedOutline : transientOutline)
    }

    /// Keep the active transform's outline after release; the editor calls
    /// this when it accepts the commit.
    func holdOutline() {
        guard startPoint != nil else { return }
        heldOutline = displayedOutline; heldRotation = rotationPreview?.radians
    }
    func releaseHeldOutline() { heldOutline = nil; heldRotation = nil; needsDisplay = true }

    var resizeHandlePoints: [CGPoint] {
        guard resizeEnabled, let outline = displayedOutline, outline.count == 4 else { return [] }
        return [outline[0], midpoint(outline[0], outline[1]), outline[1],
                midpoint(outline[1], outline[2]), outline[2], midpoint(outline[2], outline[3]),
                outline[3], midpoint(outline[3], outline[0])]
    }

    private func midpoint(_ a: CGPoint, _ b: CGPoint) -> CGPoint {
        CGPoint(x: (a.x + b.x) / 2, y: (a.y + b.y) / 2)
    }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let target = super.hitTest(point) else { return nil }
        guard selectedOnly, target === self else { return target }
        let local = convert(point, from: superview)
        // AppKit keeps the original mouse-down responder through mouse-up.
        // Never hand an owned transform to the drawing view mid-gesture.
        return startPoint != nil || isViewportPanning || ownsSelectedPoint(local) ? self : nil
    }
    private static func pointsContain(_ points: [CGPoint], point: CGPoint, margin: CGFloat) -> Bool {
        guard let first = points.first else { return true }
        var minX = first.x, maxX = first.x, minY = first.y, maxY = first.y
        for p in points.dropFirst() {
            if p.x < minX { minX = p.x }
            if p.x > maxX { maxX = p.x }
            if p.y < minY { minY = p.y }
            if p.y > maxY { maxY = p.y }
        }
        return point.x >= minX - margin && point.x <= maxX + margin
            && point.y >= minY - margin && point.y <= maxY + margin
    }

    private static func pointNearSegment(_ p: CGPoint, _ a: CGPoint, _ b: CGPoint, margin: CGFloat) -> Bool {
        let dx = b.x - a.x, dy = b.y - a.y
        let lengthSq = dx * dx + dy * dy
        let t: CGFloat = lengthSq <= 1e-12
            ? 0
            : max(0, min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / lengthSq))
        let distX = p.x - (a.x + t * dx)
        let distY = p.y - (a.y + t * dy)
        return distX * distX + distY * distY <= margin * margin
    }

    private func nearSelectedOutline(_ point: CGPoint, margin: CGFloat) -> Bool {
        guard let outline = displayedOutline, !outline.isEmpty else { return true }
        guard outline.count >= 2 else {
            return Self.pointsContain(outline, point: point, margin: margin)
        }
        // Resize grips lie on the polygon corners and edge midpoints; skip FFI
        // when the pointer is well inside the interior or outside the frame.
        for index in outline.indices {
            let next = (index + 1) % outline.count
            if Self.pointNearSegment(point, outline[index], outline[next], margin: margin) {
                return true
            }
        }
        return false
    }

    private func nearCurveHandles(_ point: CGPoint, margin: CGFloat) -> Bool {
        guard let handles = curveHandles else { return false }
        let m2 = margin * margin
        let near: (CGPoint) -> Bool = { p in
            let dx = point.x - p.x; let dy = point.y - p.y
            return dx * dx + dy * dy <= m2
        }
        if near(handles.start) || near(handles.end) { return true }
        return handles.controls.contains(where: near)
            || handles.starters.contains(where: near)
            || handles.path.contains(where: near)
    }

    func ownsSelectedPoint(_ point: CGPoint) -> Bool {
        // Grips and layers hanging past the canvas edge stay interactive.
        guard selectionEnabled, canvasSize.width > 0, presentedImageRect.width > 0 else { return false }
        let documentPoint = canvasPoint(for: point)
        let scale = presentedImageRect.width / canvasSize.width
        if let geometry = rotationHandle(),
           hypot(documentPoint.x - geometry.handle.x, documentPoint.y - geometry.handle.y) <= geometry.hitRadius {
            return true
        }
        // Rust's grip squares are at least 4 document px (5.7 to a corner),
        // which outgrows 24 pt above about 4x zoom.
        let gripMargin = CGFloat(max(24 / scale, 6))
        if resizeEnabled, let id = selectedLayerID, let documentJSON,
           nearSelectedOutline(documentPoint, margin: gripMargin),
           let result = try? NativeEditorResizeDrag.begin(documentJSON: documentJSON, textBoundsJSON: textBoundsJSON, layerID: id,
                point: documentPoint, displayScale: scale), result.1 != nil { return true }
        if curveHandles != nil, let id = selectedLayerID,
           nearCurveHandles(documentPoint, margin: gripMargin),
           curveHitTest?(id, documentPoint, 10 / scale)?.handle != nil { return true }
        return (try? hitTestLayer?(documentPoint, 8 / scale)) != nil
    }
    override func setFrameSize(_ newSize: NSSize) {
        if newSize != frame.size { cancelGesture() }
        super.setFrameSize(newSize)
        layoutExpandButton()
    }
    override func updateTrackingAreas() {
        if let hoverTracking { removeTrackingArea(hoverTracking) }
        let area = NSTrackingArea(rect: .zero, options: [.mouseMoved, .mouseEnteredAndExited,
                                                         .activeInKeyWindow, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(area); hoverTracking = area
        super.updateTrackingAreas()
    }
    override func mouseMoved(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        updateHover(at: point)
        applyCursor(at: point)
    }
    override func mouseExited(with event: NSEvent) { updateHover(at: nil); applyCursor(at: nil) }
    /// The cursor this overlay last set; nil leaves the views' cursor rects alone.
    private var appliedCursor: NSCursor?
    /// Shipping's canvas cursors: grab over rotation grips, curve dots and
    /// layers (grabbing while dragging), a pointer on a curve path and an
    /// orientation-aware resize cursor on each border grip.
    func cursor(at point: CGPoint?) -> NSCursor? {
        if startPoint != nil {
            if let handle = resizeHandle { return Self.resizeCursor(handle: handle, radians: selectedRotation) }
            return hitLayerID != nil || rotatingLayerID != nil || curveLayerID != nil ? .closedHand : nil
        }
        guard let point, selectionEnabled, canvasSize.width > 0, presentedImageRect.width > 0,
              expandButton?.isHidden != false || expandButton?.frame.contains(point) != true else { return nil }
        let documentPoint = canvasPoint(for: point)
        let scale = presentedImageRect.width / canvasSize.width
        if let geometry = rotationHandle(),
           hypot(documentPoint.x - geometry.handle.x, documentPoint.y - geometry.handle.y) <= geometry.hitRadius {
            return .openHand
        }
        // Rust's grip squares are at least 4 document px (5.7 to a corner),
        // which outgrows 24 pt above about 4x zoom.
        let gripMargin = CGFloat(max(24 / scale, 6))
        var handle: Int?
        if resizeEnabled, let id = selectedLayerID, let documentJSON,
           nearSelectedOutline(documentPoint, margin: gripMargin) {
            handle = (try? NativeEditorResizeDrag.begin(documentJSON: documentJSON, textBoundsJSON: textBoundsJSON,
                layerID: id, point: documentPoint, displayScale: scale))?.1
        }
        let corner = handle?.isMultiple(of: 2) ?? false
        if !corner, curveHandles != nil, let id = selectedLayerID,
           nearCurveHandles(documentPoint, margin: gripMargin),
           curveHitTest?(id, documentPoint, 10 / scale)?.handle != nil { return .openHand }
        if let handle { return Self.resizeCursor(handle: handle, radians: selectedRotation) }
        if hoverHint != nil { return .pointingHand }
        return (try? hitTestLayer?(documentPoint, 8 / scale)) != nil ? .openHand : nil
    }
    private func applyCursor(at point: CGPoint?) {
        if let cursor = cursor(at: point) {
            // Set every time: the draw overlay's cursor rect can re-apply the
            // crosshair underneath without the pointer leaving this target.
            appliedCursor = cursor; cursor.set()
        } else if appliedCursor != nil {
            appliedCursor = nil
            // Hand back to the tool's own cursor: crosshair for shape tools.
            (selectedOnly && point != nil ? NSCursor.crosshair : NSCursor.arrow).set()
        }
    }
    /// The resize cursor for grip `handle` (`resizeHandleNames` order) on a
    /// layer turned `radians`, snapped to the nearest of eight directions.
    static func resizeCursor(handle: Int, radians: Double) -> NSCursor {
        // nw is -135° (y down); each grip turns 45° clockwise.
        let degrees = -135 + 45 * Double(handle) + radians * 180 / .pi
        let octant = ((Int((degrees / 45).rounded()) % 8) + 8) % 8 // 0 = e, 2 = s
        if #available(macOS 15.0, *) {
            let positions: [NSCursor.FrameResizePosition] = [.right, .bottomRight, .bottom, .bottomLeft,
                                                              .left, .topLeft, .top, .topRight]
            return NSCursor.frameResize(position: positions[octant], directions: .all)
        }
        switch octant {
        case 0, 4: return .resizeLeftRight
        case 2, 6: return .resizeUpDown
        default:
            // macOS 13–14 have no public diagonal cursor; use the window ones when present.
            let name = octant == 1 || octant == 5 ? "_windowResizeNorthWestSouthEastCursor"
                : "_windowResizeNorthEastSouthWestCursor"
            let selector = NSSelectorFromString(name)
            let cursorClass: AnyObject = NSCursor.self
            if cursorClass.responds(to: selector),
               let cursor = cursorClass.perform(selector)?.takeUnretainedValue() as? NSCursor { return cursor }
            return .crosshair
        }
    }
    /// Curve hints near the pointer and the armed Expand canvas ghost.
    func updateHover(at point: CGPoint?) {
        let armed = point.map { expandButton?.isHidden == false && expandButton?.frame.contains($0) == true } ?? false
        var hint: String?
        if let point, startPoint == nil, !armed, canvasSize.width > 0, presentedImageRect.width > 0 {
            let scale = presentedImageRect.width / canvasSize.width
            hint = hoverHintProvider?(canvasPoint(for: point), 10 / scale)
        }
        if armed != expandArmed || hint != hoverHint || (hint != nil && point != hoverPoint) {
            expandArmed = armed; hoverHint = hint; hoverPoint = point; needsDisplay = true
        }
    }
    /// Place the action just past the overflowing layer's far side, beside the
    /// largest overflow gap, so it never covers the layer or its grips. It
    /// stays inside the view.
    func layoutExpandButton() {
        guard let expandButton else { return }
        guard let expandPreview, selectionEnabled, !selectedOnly, startPoint == nil, canvasSize.width > 0 else {
            expandButton.isHidden = true; expandArmed = false; return
        }
        let image = presentedImageRect, scale = image.width / canvasSize.width
        let ghost = expandPreview.rect
        let uiScale = NativeEditorCanvas.expandActionScale(ghost: ghost, displayScale: scale)
        let baseSize = NativeEditorCanvas.expandBaseSize
        let size: NSSize
        if uiScale >= 0.999 {
            size = baseSize
            if expandButton.textSize != nil { expandButton.textSize = nil }
            if expandButton.cornerRadius != nil { expandButton.cornerRadius = nil }
        } else {
            size = NSSize(width: (baseSize.width * uiScale).rounded(),
                          height: (baseSize.height * uiScale).rounded())
            let scaledFont = (expandButton.tokens.number("text-md") * uiScale * 2).rounded() / 2
            let scaledRadius = (expandButton.tokens.number("r-md") * uiScale).rounded()
            if expandButton.textSize != scaledFont { expandButton.textSize = scaledFont }
            if expandButton.cornerRadius != scaledRadius { expandButton.cornerRadius = scaledRadius }
        }
        if expandButton.frame.size != size { expandButton.frame.size = size }
        let gap = NativeEditorCanvas.expandGap
        var center = CGPoint(x: image.minX + expandPreview.anchor.x * scale,
                             y: image.minY + expandPreview.anchor.y * scale)
        switch expandPreview.anchorEdge {
        case .right: center.x = image.minX + ghost.maxX * scale + gap + size.width / 2
        case .left: center.x = image.minX + ghost.minX * scale - gap - size.width / 2
        case .bottom: center.y = image.minY + ghost.maxY * scale + gap + size.height / 2
        case .top: center.y = image.minY + ghost.minY * scale - gap - size.height / 2
        }
        let inner = bounds.insetBy(dx: 4, dy: 4)
        guard inner.width >= size.width, inner.height >= size.height else {
            expandButton.isHidden = true; expandArmed = false; return
        }
        expandButton.frame.origin = CGPoint(
            x: min(max(center.x - size.width / 2, inner.minX), inner.maxX - size.width),
            y: min(max(center.y - size.height / 2, inner.minY), inner.maxY - size.height))
        expandButton.isHidden = false
        // A moved action is only armed while the pointer is still over it.
        if expandArmed, let window {
            expandArmed = expandButton.frame.contains(convert(window.mouseLocationOutsideOfEventStream, from: nil))
        }
    }
    var presentedImageRect: NSRect {
        if let imageRect { return imageRect() }
        guard canvasSize.width > 0, canvasSize.height > 0, bounds.width > 0, bounds.height > 0 else { return .zero }
        let scale = min(bounds.width / canvasSize.width, bounds.height / canvasSize.height)
        let size = NSSize(width: canvasSize.width * scale, height: canvasSize.height * scale)
        return NSRect(x: (bounds.width - size.width) / 2, y: (bounds.height - size.height) / 2,
                      width: size.width, height: size.height)
    }
    func canvasPoint(for point: CGPoint) -> CGPoint {
        let image = presentedImageRect
        return CGPoint(x: (point.x - image.minX) * canvasSize.width / image.width,
                       y: (point.y - image.minY) * canvasSize.height / image.height)
    }
    private func rotationHandle() -> NativeEditorRotationHandle? {
        guard rotationEnabled, let outline = selectedOutline else { return nil }
        return NativeEditorRotationHandle(outline: outline, radians: selectedRotation,
            displayScale: presentedImageRect.width / canvasSize.width, canvas: canvasSize)
    }
    func begin(at point: CGPoint, snap: Bool = false) {
        cancelGesture()
        defer { if startPoint != nil { layoutExpandButton() } } // Out of the way while dragging.
        guard selectionEnabled, canvasSize.width > 0, presentedImageRect.width > 0 else { return }
        let documentPoint = canvasPoint(for: point)
        if let geometry = rotationHandle(), let id = selectedLayerID, let outline = selectedOutline,
           hypot(documentPoint.x - geometry.handle.x, documentPoint.y - geometry.handle.y) <= geometry.hitRadius {
            rotationStartOutline = outline
            rotationStartRadians = NativeEditorRotationPreview(outline: outline, radians: selectedRotation,
                start: documentPoint, current: documentPoint, snap: false)?.radians ?? selectedRotation
            rotatingLayerID = id; startPoint = point; currentPoint = point; snapRotation = snap
            rotationPreview = NativeEditorRotationPreview(outline: outline, radians: rotationStartRadians,
                start: documentPoint, current: documentPoint, snap: snap, snapDegrees: rotationSnapDegrees)
            needsDisplay = true; return
        }
        do {
            let scale = presentedImageRect.width / canvasSize.width
            var result: (NativeEditorResizeDrag?, Int?) = (nil, nil)
            if resizeEnabled, let id = selectedLayerID, let documentJSON {
                result = try NativeEditorResizeDrag.begin(documentJSON: documentJSON, textBoundsJSON: textBoundsJSON, layerID: id,
                    point: documentPoint, displayScale: scale)
            }
            // Shipping priority: corner resize, then curve dots, then edge resize.
            let corner = result.1?.isMultiple(of: 2) ?? false
            if !corner, curveHandles != nil, let id = selectedLayerID,
               let hit = curveHitTest?(id, documentPoint, 10 / scale), let handle = hit.handle {
                curveLayerID = id; curveHandle = handle; curvePreview = curveHandles
                startPoint = point; currentPoint = point; hoverHint = nil
                expandButton?.isHidden = true; needsDisplay = true; return
            }
            if let drag = result.0, let handle = result.1 {
                resizeDrag = drag; resizeHandle = handle
                startPoint = point; currentPoint = point
                lockResizeAspect = !snap && handle.isMultiple(of: 2)
                if !selectedIsText { resizePreview = drag.preview(current: documentPoint, lockAspect: lockResizeAspect) }
                needsDisplay = true; return
            }
            hitLayerID = try hitTestLayer?(documentPoint, 8 / scale)
            if selectedOnly && hitLayerID == nil { return }
            if let id = hitLayerID {
                guard let documentJSON else { throw AppBridgeError.invalidResponse }
                moveDrag = try NativeEditorMoveDrag.begin(documentJSON: documentJSON,
                    textBoundsJSON: textBoundsJSON, layerID: id, displayScale: scale)
            }
            transientOutline = hitLayerID.flatMap { outlineForLayer?($0) }
            startPoint = point; currentPoint = point; needsDisplay = true
        } catch { cancelGesture(); onError?(error) }
    }
    func drag(to point: CGPoint, snap: Bool? = nil, previewPixels: Bool = true) {
        guard let startPoint else { return }; currentPoint = point
        if let id = curveLayerID, let handle = curveHandle {
            if hypot(point.x - startPoint.x, point.y - startPoint.y) >= 3 {
                curvePreview = curvePreviewer?(id, handle, canvasPoint(for: point)) ?? curvePreview
            }
        } else if rotatingLayerID != nil, let outline = rotationStartOutline {
            if let snap { snapRotation = snap }
            rotationPreview = NativeEditorRotationPreview(outline: outline, radians: rotationStartRadians,
                start: canvasPoint(for: startPoint), current: canvasPoint(for: point), snap: snapRotation,
                snapDegrees: rotationSnapDegrees)
        } else if let resizeDrag, let handle = resizeHandle {
            if let snap { lockResizeAspect = !snap && handle.isMultiple(of: 2) }
            // A text resize reflows the candidate. Only the worker can measure it.
            if !selectedIsText { resizePreview = resizeDrag.preview(current: canvasPoint(for: point), lockAspect: lockResizeAspect) }
        } else if let moveDrag {
            guard hypot(point.x - startPoint.x, point.y - startPoint.y) >= 3 else {
                movePreview = nil; needsDisplay = true; onPreviewCancel?(); return
            }
            let scale = presentedImageRect.width / canvasSize.width
            movePreview = moveDrag.preview(delta: CGPoint(
                x: (point.x - startPoint.x) / scale, y: (point.y - startPoint.y) / scale))
            if movePreview == nil {
                cancelGesture()
                onError?(AppBridgeError.invalidResponse)
                return
            }
        }
        updateExpandClock()
        needsDisplay = true
        guard previewPixels else { return } // Release commits; do not render another uncommitted frame.
        let current = canvasPoint(for: point)
        let scale = presentedImageRect.width / canvasSize.width
        let moved = hypot(point.x - startPoint.x, point.y - startPoint.y) >= 3
        if let id = curveLayerID, let handle = curveHandle, moved {
            onPreview?(id, ["action": "curve", "edit": ["kind": "move", "handle": handle as [String: Any],
                "point": ["x": Double(current.x), "y": Double(current.y)]]])
        } else if let id = rotatingLayerID, let angle = rotationPreview?.radians, angle != rotationStartRadians {
            onPreview?(id, ["action": "rotate", "radians": angle])
        } else if let id = selectedLayerID, let handle = resizeHandle, moved {
            onPreview?(id, ["action": "resize", "handle": Self.resizeHandleNames[handle],
                "current": ["x": current.x, "y": current.y], "display_scale": scale,
                "lock_aspect": lockResizeAspect])
        } else if let id = hitLayerID, moved {
            onPreview?(id, ["action": "drag_move", "delta_x": (point.x - startPoint.x) / scale,
                "delta_y": (point.y - startPoint.y) / scale, "display_scale": scale])
        } else {
            onPreviewCancel?()
        }
    }
    /// Commits run before the gesture ends: the editor keeps the last preview
    /// frame and outline on screen until the committed render replaces them.
    /// Ending first restored the old pixels, so a released shape snapped back
    /// to its previous size or place for a moment.
    func end(at point: CGPoint, snap: Bool? = nil) {
        guard let start = startPoint else { return }
        if let id = curveLayerID, let handle = curveHandle {
            let distance = hypot(point.x - start.x, point.y - start.y)
            let current = canvasPoint(for: point)
            defer { cancelGesture() }
            if distance >= 3 {
                onCurve?(id, ["kind": "move", "handle": handle as [String: Any],
                              "point": ["x": Double(current.x), "y": Double(current.y)]])
            }
            return
        }
        if let id = rotatingLayerID {
            drag(to: point, snap: snap, previewPixels: false)
            let angle = rotationPreview?.radians
            defer { cancelGesture() }
            if let angle, angle != rotationStartRadians { onRotate?(id, angle) }
            return
        }
        if let id = selectedLayerID, let handle = resizeHandle {
            drag(to: point, snap: snap, previewPixels: false)
            let distance = hypot(point.x - start.x, point.y - start.y)
            let current = canvasPoint(for: point)
            let scale = presentedImageRect.width / canvasSize.width
            let lockAspect = lockResizeAspect
            defer { cancelGesture() }
            if distance >= 3 {
                onResize?(id, Self.resizeHandleNames[handle], current, scale, lockAspect)
            }
            return
        }
        let hit = hitLayerID
        let distance = hypot(point.x - start.x, point.y - start.y)
        let scale = presentedImageRect.width / canvasSize.width
        if distance >= 3, let hit {
            defer { cancelGesture() }
            onMove?(hit, (point.x - start.x) / scale, (point.y - start.y) / scale, scale)
        } else {
            cancelGesture()
            onSelect?(hit)
        }
    }
    func cancelGesture() {
        let active = startPoint != nil
        startPoint = nil; currentPoint = nil; hitLayerID = nil; transientOutline = nil
        rotationStartOutline = nil; rotatingLayerID = nil; rotationPreview = nil; needsDisplay = true
        resizeDrag = nil; resizeHandle = nil; resizePreview = nil; lockResizeAspect = false
        moveDrag = nil; movePreview = nil
        workerPreview = nil
        curveLayerID = nil; curveHandle = nil; curvePreview = nil
        updateExpandClock()
        if active { onPreviewCancel?() }
        layoutExpandButton()
    }
    override func mouseDown(with event: NSEvent) {
        if beginViewportPan(event) { cancelGesture(); return }
        let point = convert(event.locationInWindow, from: nil)
        if event.clickCount >= 2, canvasSize.width > 0, presentedImageRect.width > 0 {
            let scale = presentedImageRect.width / canvasSize.width
            if onDoubleClick?(canvasPoint(for: point), 8 / scale) == true { return }
        }
        window?.makeFirstResponder(self)
        begin(at: point, snap: event.modifierFlags.contains(.shift))
        applyCursor(at: point)
    }
    override func mouseDragged(with event: NSEvent) {
        if continueViewportPan(event) { return }
        let point = convert(event.locationInWindow, from: nil)
        drag(to: point, snap: event.modifierFlags.contains(.shift))
        applyCursor(at: point)
    }
    override func mouseUp(with event: NSEvent) {
        if isViewportPanning { _ = continueViewportPan(event); endViewportPan(); return }
        let point = convert(event.locationInWindow, from: nil)
        end(at: point, snap: event.modifierFlags.contains(.shift))
        applyCursor(at: point)
    }
    override func keyDown(with event: NSEvent) { if event.keyCode == 53 { cancelGesture(); cancelViewportPan() } else { super.keyDown(with: event) } }
    override func flagsChanged(with event: NSEvent) {
        if rotatingLayerID != nil || resizeDrag != nil, let currentPoint {
            drag(to: currentPoint, snap: event.modifierFlags.contains(.shift))
        }
        else { super.flagsChanged(with: event) }
    }
    override func resignFirstResponder() -> Bool { cancelGesture(); return super.resignFirstResponder() }
    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        drawSelection()
        drawCanvasInteractions()
    }
    private func drawSelection() {
        guard canvasSize.width > 0, canvasSize.height > 0,
              let outline = displayedOutline,
              outline.count == 4 else { return }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSBezierPath(rect: bounds).addClip()
        let image = presentedImageRect, scale = image.width / canvasSize.width
        let path = NSBezierPath()
        for (index, point) in outline.enumerated() {
            let mapped = CGPoint(x: image.minX + point.x * scale,
                                 y: image.minY + point.y * scale)
            index == 0 ? path.move(to: mapped) : path.line(to: mapped)
        }
        path.close(); strokeColor.setStroke(); path.lineWidth = 2; path.stroke()
        let activeGuides = activeTextLayerID != nil ? (workerPreview?.guides ?? []) : (resizePreview ?? movePreview)?.guides ?? []
        if !activeGuides.isEmpty {
            let guides = NSBezierPath()
            for guide in activeGuides {
                if guide.orientation == .vertical {
                    let x = image.minX + guide.position * scale
                    guides.move(to: CGPoint(x: x, y: image.minY)); guides.line(to: CGPoint(x: x, y: image.maxY))
                } else {
                    let y = image.minY + guide.position * scale
                    guides.move(to: CGPoint(x: image.minX, y: y)); guides.line(to: CGPoint(x: image.maxX, y: y))
                }
            }
            guides.lineWidth = 1; guides.setLineDash([4, 3], count: 2, phase: 0); guides.stroke()
        }
        if resizeEnabled, startPoint == nil || resizeDrag != nil {
            strokeColor.setFill()
            // Lines/arrows keep corner grips only so curve dots stay easy to grab.
            for (index, point) in resizeHandlePoints.enumerated() where curveHandles == nil || index.isMultiple(of: 2) {
                let center = CGPoint(x: image.minX + point.x * scale, y: image.minY + point.y * scale)
                NSBezierPath(rect: NSRect(x: center.x - 4, y: center.y - 4, width: 8, height: 8)).fill()
            }
        }
        if rotationEnabled, startPoint == nil || rotatingLayerID != nil,
           let geometry = NativeEditorRotationHandle(outline: outline,
               radians: activeTextLayerID != nil ? atan2(outline[1].y - outline[0].y, outline[1].x - outline[0].x)
                   : rotationPreview?.radians ?? heldRotation ?? selectedRotation, displayScale: scale, canvas: canvasSize) {
            let map: (CGPoint) -> CGPoint = { CGPoint(x: image.minX + $0.x * scale, y: image.minY + $0.y * scale) }
            let connector = NSBezierPath(); connector.move(to: map(geometry.anchor)); connector.line(to: map(geometry.handle))
            connector.lineWidth = 2; connector.stroke()
            let center = map(geometry.handle), radius: CGFloat = 5
            strokeColor.setFill(); NSBezierPath(ovalIn: NSRect(x: center.x-radius, y: center.y-radius,
                                                               width: radius*2, height: radius*2)).fill()
        }
    }
    /// Overflow tint and armed ghost, curve dots (live while dragging) and the
    /// floating curve hint.
    private func drawCanvasInteractions() {
        guard canvasSize.width > 0, canvasSize.height > 0 else { return }
        NSGraphicsContext.saveGraphicsState()
        defer { NSGraphicsContext.restoreGraphicsState() }
        NSBezierPath(rect: bounds).addClip()
        let image = presentedImageRect, scale = image.width / canvasSize.width
        let map: (CGPoint) -> CGPoint = { CGPoint(x: image.minX + $0.x * scale, y: image.minY + $0.y * scale) }
        let mapRect: (CGRect) -> CGRect = {
            CGRect(x: image.minX + $0.minX * scale, y: image.minY + $0.minY * scale,
                   width: $0.width * scale, height: $0.height * scale)
        }
        if startPoint != nil, curveLayerID == nil {
            // Live while moving, resizing or rotating past the canvas edge.
            if let live = liveExpand() {
                drawExpandHint(edges: live.edges, ghost: mapRect(live.ghost), canvas: image,
                               gaps: live.gaps.map(mapRect), armed: false)
            }
        } else if let expandPreview, expandButton?.isHidden == false {
            drawExpandHint(edges: expandPreview.edges, ghost: expandArmed ? mapRect(expandPreview.rect) : nil,
                           canvas: image, gaps: expandPreview.gaps.map(mapRect), armed: expandArmed)
        }
        if let handles = curvePreview ?? (startPoint == nil ? curveHandles : nil) {
            if curvePreview != nil, !pixelPreviewVisible, handles.path.count >= 2 {
                let path = NSBezierPath()
                for (index, point) in handles.path.enumerated() {
                    if index == 0 { path.move(to: map(point)) } else { path.line(to: map(point)) }
                }
                strokeColor.withAlphaComponent(0.85).setStroke(); path.lineWidth = 1.5; path.stroke()
            }
            func dot(_ point: CGPoint, radius: CGFloat, filled: Bool) {
                let center = map(point)
                let oval = NSBezierPath(ovalIn: NSRect(x: center.x - radius, y: center.y - radius,
                                                       width: radius * 2, height: radius * 2))
                (filled ? strokeColor : dotFill).setFill(); oval.fill()
                strokeColor.setStroke(); oval.lineWidth = filled ? 2 : 1.5; oval.stroke()
            }
            handles.starters.forEach { dot($0, radius: 4.5, filled: false) }
            handles.controls.forEach { dot($0, radius: 5, filled: true) }
            [handles.start, handles.end].forEach { dot($0, radius: 4.5, filled: false) }
        }
        if let hoverHint, let hoverPoint, startPoint == nil {
            let font = NSFont.capturesUI(ofSize: 11)
            let text = hoverHint as NSString
            let size = text.size(withAttributes: [.font: font])
            let bubble = CGRect(x: hoverPoint.x + 14, y: hoverPoint.y + 18,
                                width: ceil(size.width) + 16, height: ceil(size.height) + 8)
            let plate = NSBezierPath(roundedRect: bubble, xRadius: 6, yRadius: 6)
            hintFill.setFill(); plate.fill()
            text.draw(at: CGPoint(x: bubble.minX + 8, y: bubble.minY + 4),
                      withAttributes: [.font: font, .foregroundColor: hintText])
        }
    }
}

extension EditorSelectionOverlay {
    /// The active transform's overflow in document units: crossed canvas
    /// sides, the grown canvas and each off-canvas gap (`canvas_expand`'s
    /// geometry, from the live outline instead of the committed layer).
    func liveExpand() -> (edges: [NativeCanvasExpand.Edge], ghost: CGRect, gaps: [CGRect])? {
        guard let outline = displayedOutline, outline.count == 4, canvasSize.width > 0 else { return nil }
        let xs = outline.map(\.x), ys = outline.map(\.y)
        guard let minX = xs.min(), let maxX = xs.max(), let minY = ys.min(), let maxY = ys.max() else { return nil }
        let b = CGRect(x: minX, y: minY, width: maxX - minX, height: maxY - minY)
        let width = canvasSize.width, height = canvasSize.height, epsilon: CGFloat = 0.5
        var edges: [NativeCanvasExpand.Edge] = [], gaps: [CGRect] = []
        if b.minX < -epsilon {
            edges.append(.left); gaps.append(CGRect(x: b.minX, y: b.minY, width: min(b.width, -b.minX), height: b.height))
        }
        if b.minY < -epsilon {
            edges.append(.top); gaps.append(CGRect(x: b.minX, y: b.minY, width: b.width, height: min(b.height, -b.minY)))
        }
        if b.maxX > width + epsilon {
            let x = max(b.minX, width)
            edges.append(.right); gaps.append(CGRect(x: x, y: b.minY, width: b.maxX - x, height: b.height))
        }
        if b.maxY > height + epsilon {
            let y = max(b.minY, height)
            edges.append(.bottom); gaps.append(CGRect(x: b.minX, y: y, width: b.width, height: b.maxY - y))
        }
        guard !edges.isEmpty else { return nil }
        return (edges, CGRect(x: 0, y: 0, width: width, height: height).union(b), gaps)
    }

    /// Overflow wash, then (live or armed) the newly added canvas strips,
    /// dashed perimeter connectors, and photon-horizon edge light. View coordinates.
    func drawExpandHint(edges: [NativeCanvasExpand.Edge], ghost: CGRect?, canvas: CGRect,
                        gaps: [CGRect], armed: Bool) {
        let paint = NativeEditorPreviewPaint.self
        let gapAlpha = paint.expand("gap_alpha", 0.07)
        for rect in gaps {
            strokeColor.withAlphaComponent(gapAlpha).setFill()
            NSBezierPath(rect: rect).fill()
        }
        guard let ghost else { return }
        let reduced = reducedMotion()
        let elapsed = expandElapsed
        let breathe = armed ? NativeEdgeEffects.loopOpacity("expand_ghost_breathe", at: expandElapsed,
                                                            tokens: motionTokens, reduced: reduced) : 0.92
        let stripAlpha = (armed ? paint.expand("extension_armed_alpha", 0.075)
            : paint.expand("extension_alpha", 0.04)) * breathe
        strokeColor.withAlphaComponent(stripAlpha).setFill()
        for strip in NativeEdgeEffects.extensionStrips(grown: ghost, canvas: canvas) {
            NSBezierPath(rect: strip).fill()
        }
        let dashAlpha = (armed ? paint.expand("dash_armed_alpha", 0.54) : paint.expand("dash_alpha", 0.36)) * breathe
        let dashWidth = paint.expand("dash_width", 1.25)
        let sides: [(NativeCanvasExpand.Edge, CGPoint, CGPoint)] = [
            (.top, CGPoint(x: ghost.minX, y: ghost.minY), CGPoint(x: ghost.maxX, y: ghost.minY)),
            (.right, CGPoint(x: ghost.maxX, y: ghost.minY), CGPoint(x: ghost.maxX, y: ghost.maxY)),
            (.bottom, CGPoint(x: ghost.maxX, y: ghost.maxY), CGPoint(x: ghost.minX, y: ghost.maxY)),
            (.left, CGPoint(x: ghost.minX, y: ghost.maxY), CGPoint(x: ghost.minX, y: ghost.minY)),
        ]
        for (edge, from, to) in sides where !edges.contains(edge) {
            let side = NSBezierPath(); side.move(to: from); side.line(to: to)
            side.lineWidth = dashWidth; side.lineCapStyle = .round
            side.setLineDash([5, 4], count: 2, phase: 0)
            strokeColor.withAlphaComponent(dashAlpha).setStroke(); side.stroke()
        }
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        for edge in edges {
            NativeEdgeEffects.drawExpandEdge(context, target: ghost, edge: edge, accent: strokeColor,
                                             tokens: motionTokens, intensity: breathe, elapsed: elapsed,
                                             reduced: reduced, particles: true)
        }
    }
}

/// Holds the viewport overlays; a press that misses all of them reaches the
/// views below, as it did before they shared this host.
private final class EditorOverlayHost: NSView {
    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? {
        let target = super.hitTest(point)
        return target === self ? nil : target
    }
}

/// Label drawn inside a button; clicks fall through to the button.
private final class EditorPassthroughLabel: NSTextField {
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

/// Decorative disclosure arrow; the containing button owns input and accessibility.
final class EditorExportChevron: NSView {
    override var isFlipped: Bool { true }
    var expanded = false { didSet { needsDisplay = true } }
    var ink = NSColor.labelColor { didSet { needsDisplay = true } }
    var glyph: String { expanded ? "editor-chevron-up" : "editor-chevron-down" }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func draw(_ dirtyRect: NSRect) {
        ink.setStroke()
        ShippingIcons.stroke(glyph,
            in: NSRect(x: (bounds.width - 15) / 2, y: (bounds.height - 15) / 2, width: 15, height: 15))
    }
}

/// Shipping `.screenshot-make-copy`: a 28×16 token switch, its 11 pt label
/// and the divider before Save. The button's `state` is the setting.
final class EditorMakeCopySwitch: NSButton {
    var tokens: Tokens! {
        didSet {
            slideTransition = nil
            needsDisplay = true
        }
    }
    static let label = "Save as new file"
    private var slideTransition: NativeBoolTransition?
    private var hovered = false
    private var hoverTracking: NSTrackingArea?
    var isAnimatingSlide: Bool { slideTransition?.isRunning ?? false }

    override var isFlipped: Bool { true }
    override var state: NSControl.StateValue {
        didSet {
            setAccessibilityValue(state == .on ? 1 : 0)
            if oldValue != state {
                transition(seed: oldValue == .on)?.set(state == .on, animated: window?.isVisible == true)
            }
            needsDisplay = true
        }
    }

    override init(frame: NSRect) {
        super.init(frame: frame)
        title = ""; isBordered = false; setButtonType(.toggle)
        setAccessibilityRole(.checkBox); setAccessibilityLabel(Self.label)
        setAccessibilityValue(0)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    private func transition(seed initial: Bool) -> NativeBoolTransition? {
        if let slideTransition { return slideTransition }
        guard let tokens else { return nil }
        let t = NativeBoolTransition("segment_label", tokens: tokens, view: self)
        t.seed(initial)
        slideTransition = t
        return t
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window?.isVisible == true {
            slideTransition?.attachToWindow()
        } else {
            slideTransition?.seed(state == .on)
        }
    }

    private var labelAttributes: [NSAttributedString.Key: Any] {
        [.font: NSFont.capturesUI(ofSize: tokens.number("text-xs"), weight: .medium),
         .foregroundColor: tokens.color("text-muted")]
    }

    /// Track, gap, label, then the divider's padding and 1 pt rule.
    var preferredWidth: CGFloat {
        28 + tokens.number("s-3") + ceil((Self.label as NSString).size(withAttributes: labelAttributes).width)
            + tokens.number("s-5") + 1
    }

    override func resetCursorRects() {
        if isEnabled { addCursorRect(bounds, cursor: .pointingHand) }
    }
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverTracking { removeTrackingArea(hoverTracking) }
        let tracking = NSTrackingArea(rect: .zero,
            options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self, userInfo: nil)
        addTrackingArea(tracking); hoverTracking = tracking
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }

    override func draw(_ dirtyRect: NSRect) {
        guard let tokens else { return }
        let alpha: CGFloat = isEnabled ? 1 : 0.55
        let on = state == .on
        let track = NSRect(x: 0, y: ((bounds.height - 16) / 2).rounded(), width: 28, height: 16)
        let progress: CGFloat = window?.isVisible == true
            ? CGFloat(transition(seed: on)?.progress(toward: on) ?? (on ? 1 : 0))
            : (on ? 1 : 0)
        drawAnimatedSwitch(track: track, knobDiameter: 10, progress: progress, tokens: tokens,
                           hovered: hovered, pressed: cell?.isHighlighted == true,
                           enabled: isEnabled, glass: false,
                           offFillToken: "surface-field", offHoverBorderToken: "text-faint",
                           isFlipped: isFlipped)
        if window?.firstResponder === self { drawFocusRing(tokens, in: track.insetBy(dx: -2, dy: -2), radius: 10) }
        var attributes = labelAttributes
        attributes[.foregroundColor] = tokens.color(isEnabled && hovered ? "text" : "text-muted").faded(alpha)
        let size = (Self.label as NSString).size(withAttributes: attributes)
        (Self.label as NSString).draw(at: NSPoint(x: track.maxX + tokens.number("s-3"),
            y: (bounds.height - size.height) / 2), withAttributes: attributes)
        tokens.color("border-subtle").setFill()
        NSRect(x: bounds.width - 1, y: 0, width: 1, height: bounds.height).fill(using: .sourceOver)
    }
}

/// Shipping `.recording-filename-input`: one field-coloured box holding the
/// borderless filename and the inline format select, with the accent border
/// and tight ring while the filename is being edited.
final class EditorFilenameBox: NSView {
    var tokens: Tokens! { didSet { needsDisplay = true } }
    weak var field: NSTextField?
    override var isFlipped: Bool { true }

    var editing: Bool {
        guard let field, let editor = field.currentEditor() else { return false }
        return window?.firstResponder === editor
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let tokens else { return }
        let radius = tokens.number("r-md")
        let outline = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        tokens.color("surface-field").setFill(); outline.fill()
        tokens.color(editing ? "theme-accent" : "control-border").setStroke()
        outline.lineWidth = 1; outline.stroke()
        if editing { drawFocusRing(tokens, in: bounds, radius: radius) }
    }
}

private final class EditorInlineTextView: NSTextView {
    var onEscape: (() -> Void)?
    var onBlur: (() -> Void)?

    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53, !hasMarkedText() {
            onEscape?()
        } else {
            // Return, marked text, selection, clipboard and undo stay with the
            // native field editor instead of becoming canvas shortcuts.
            super.keyDown(with: event)
        }
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned { DispatchQueue.main.async { [weak self] in self?.onBlur?() } }
        return resigned
    }
}

private final class ScreenshotEditorWindow: NSWindow {
    var editorEvent: ((NSEvent) -> Bool)?

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if attachedSheet == nil, editorEvent?(event) == true { return true }
        return super.performKeyEquivalent(with: event)
    }

    override func sendEvent(_ event: NSEvent) {
        // Divider gestures must not blur fields; control shortcuts also reach this path.
        if attachedSheet == nil, editorEvent?(event) == true { return }
        super.sendEvent(event)
    }
}

final class EditorLayerTable: NSTableView {
    var contextMenu: ((Int) -> NSMenu?)?

    override func rightMouseDown(with event: NSEvent) {
        guard let menu = menu(for: event) else { return }
        NSMenu.popUpContextMenu(menu, with: event, for: self)
    }

    override func menu(for event: NSEvent) -> NSMenu? {
        contextMenu?(row(at: convert(event.locationInWindow, from: nil)))
    }
}

/// The editor canvas, reporting every new image it shows: committed renders
/// and in-progress drawing previews alike.
final class EditorCanvasImageView: NSImageView {
    var imageChanged: (NSImage?) -> Void = { _ in }
    override var image: NSImage? {
        didSet { if image !== oldValue { imageChanged(image) } }
    }
}

final class ScreenshotEditorController: NSObject, NSWindowDelegate, NSTableViewDataSource,
                                        NSTableViewDelegate, NSTextFieldDelegate, NSTextViewDelegate {
    let window: NSWindow
    let root: Surface
    private(set) var state = ScreenshotEditorState()
    private let worker: EditorWorking
    private let reportError: (String) -> Void
    private let editorNumberFormatter: NumberFormatter
    private let outputIntegerFormatter: NumberFormatter
    private var tokens: Tokens
    private let preview = EditorCanvasImageView()
    /// `.screenshot-canvas-surface`: a 1px `--border` ring and `--shadow-lg`.
    private let canvasSurface = NSView()
    private struct LayerRowKey: Equatable {
        let id: String
        let rowName: String
        let rowKind: String
        let name: String
        let kind: NativeEditorLayer.Kind
        let rowIcon: String
        let visible: Bool
        let locked: Bool
        let thumbnail: String?
        let renaming: Bool
        let menuOpen: Bool
        let controlsEnabled: Bool
    }

    private var canvasSurfaceShadowSize = NSSize.zero
    private var canvasSurfaceShadowMasked = true
    private var lastLayerRowKeys: [LayerRowKey] = []
    private var lastZoomPresetState: (Double, Double)?
    private let viewportInput = EditorViewportGestureView()
    private(set) var viewport = NativeEditorViewport()
    private var viewportCanvasSize = NSSize.zero
    private var viewportBounds = NSRect.zero
    private let zoomPreset = NSPopUpButton()
    private let zoomSlider = EditorZoomSlider(value: 0, minValue: 0, maxValue: 1, target: nil, action: nil)
    /// Shipping's read-only crop Width/Height (`readOnly` inputs).
    private let cropWidth = NSTextField()
    private let cropHeight = NSTextField()
    private let canvasWidth = TokenNumberField()
    private let canvasHeight = TokenNumberField()
    private var backgroundSolid: NSButton!
    private var backgroundSwatches: ColorSwatchRow!
    /// Shipping `lastSolid`: restored when Solid background is turned back on.
    private var lastSolidBackground = EditorColors.defaultCanvasBackground
    /// A live background change made while other work runs; only the latest
    /// is applied once the editor is free (one undo step).
    private var queuedBackground: String??
    /// Editor failures share the export footer, like shipping and wgpu;
    /// progress and autosave copy must not reserve sidebar space.
    private var editorError: String? { didSet { publishExportBar() } }
    private let geometryPanel = Surface()
    private let geometryContent = Surface()
    private let layersPanel = Surface()
    private let layerContent = Surface()
    private let layerCount = NSTextField(labelWithString: "0")
    /// Shipping's `.screenshot-layers-heading span` pill. A label draws its
    /// text at the top of its frame, so the count is centered inside this view.
    private let layerCountPill = NSView()
    private let layerHeadingRule = Surface()
    private var addLayerButton: CaptureButton!
    private var drawHeading: NSTextField?
    private var annotationControls: EditorAnnotationControls!
    private(set) var curveControls: EditorCurveControls!
    private var annotationControlsHeight: CGFloat = 0
    let dropGuideView = EditorDropGuideView()
    /// Shipping Trim edges hover/focus preview over the canvas.
    lazy var trimPreviewView = EditorTrimPreviewView(tokens: tokens)
    /// Trim edges is hovered or keyboard-focused.
    private(set) var trimHighlighted = false
    /// Shipping Wand colour loupe beside the crosshair.
    lazy var wandLoupeView = EditorWandLoupeView(tokens: tokens)
    /// One loupe sample in flight; the latest hover point waits behind it.
    private var wandLoupeInFlight = false
    private var wandLoupeQueued: (canvas: CGPoint, cursor: CGPoint)?
    private var wandLoupeGeneration = 0
    /// Shipping `BrushPreview` above the Erase/Restore brush sliders.
    lazy var drawToolPreview = EditorDrawToolPreviewView(tokens: tokens)
    /// Base y of each draw control below the preview slot, before the preview
    /// pushes them down.
    private var drawControlBaseY: [ObjectIdentifier: CGFloat] = [:]
    /// Shipping `cta-pulse` halo behind Apply crop while a crop is staged.
    lazy var applyCropHalo = EditorCtaHalo(tokens: tokens)
    private(set) var expandCanvasButton: CaptureButton!
    /// Local sources decoded together before a single atomic import.
    private enum ImportSource {
        case file(URL)
        case bytes(Data)
    }
    /// Shipping `NumberInput`s: Shift rotation snap (1–180), New text size and
    /// the selected text's Size (8–512), with steppers and arrow keys.
    private let rotationSnap = TokenNumberField()
    private var rotationSnapLabel: NSTextField!
    /// Shipping's rotation snap hint, with the current increment.
    private var rotationSnapHint: NSTextField!
    /// The rule under the rotation snap section (`.screenshot-property-section`).
    private let layerSectionRule = Surface()
    private let drawPanel = Surface()
    private let exportBar = Surface()
    private let exportSettingsPanel = Surface()
    let drawOverlay = EditorDrawOverlay()
    let selectionOverlay = EditorSelectionOverlay()
    let cropOverlay = EditorCropOverlay()
    private let overlayHost = EditorOverlayHost()
    /// Shipping `.screenshot-inline-text-frame`: the canvas text box, in the
    /// layer's own face, colour, plate and rotation (`updateInlineTextFrame`).
    private var inlineTextFrame: EditorInlineTextFrame!
    private let inlineTextEditor = EditorInlineTextView()
    /// Shipping image Width/Height/X/Y: live number fields.
    private let layerWidth = TokenNumberField()
    private let layerHeight = TokenNumberField()
    private let layerX = TokenNumberField()
    private let layerY = TokenNumberField()
    private var layerGeometryLabels: [NSTextField] = []
    private var layerGeometryHint: NSTextField!
    /// Properties for the selected layer, below the always-visible Layers list.
    private let layerPropertiesPanel = Surface()
    private let layerPropertiesHeading = NSTextField(labelWithString: "")
    private let layerPropertiesRule = Surface()
    private var layerListScroll: NSScrollView!
    /// Shipping `.screenshot-layer-menu-panel`, opened from a row's ⋯ button.
    private let layerMenuCard = Surface()
    private(set) var layerMenuID: String?
    private var layerMenuMonitor: Any?
    private var backgroundCardMonitor: Any?
    private let layerBlendMode = ClosurePopUpButton(frame: .zero, pullsDown: false)
    private let layerOpacity = TokenSlider(value: 100, minValue: 0, maxValue: 100, target: nil, action: nil)
    private let layerOpacityValue = NSTextField(labelWithString: "100%")
    private var layerMenuSections: [(title: NSTextField, views: [NSView])] = []
    private var layerMenuRules: [Surface] = []
    private let layerMenuFooter = Surface()
    private var bringFrontButton: CaptureButton!
    private var sendBackButton: CaptureButton!
    private var mergeDownButton: CaptureButton!
    private var mergeVisibleButton: CaptureButton!
    private var flattenButton: CaptureButton!
    /// The image layer whose name is being edited inline in its row.
    private(set) var renamingLayerID: String?
    /// Live inspector edits (typing, steppers, sliders, toggles) apply at once
    /// like shipping. Edits sharing a key fold into one undo step in the
    /// session; while another command runs, the newest per key waits here.
    private var liveQueue: [(key: String, request: [String: Any])] = []
    private var liveSerial = 0
    /// Maximum file size as a decimal value in `outputMaximumUnit` (KB/MB/GB).
    private let outputMaximumSize = TokenNumberField()
    /// GB steps need five decimals (shipping's 0.00001 GB = 10 KB floor).
    private let outputMaximumFormatter = NumberFormatter()
    private let outputMaximumUnit = ClosurePopUpButton()
    private var maximumUnit = RecordingFileSizeUnit.megabytes
    private var lastQualityIndex = 0
    private let outputCompressionPreset = ClosurePopUpButton()
    private let outputWidth = TokenNumberField()
    private let outputHeight = TokenNumberField()
    private let outputAspectLock = NSButton(checkboxWithTitle: "Lock aspect ratio", target: nil, action: nil)
    private let outputDimensions = NSTextField(labelWithString: "")
    private let outputFilename = NSTextField()
    private let outputLocation = NSTextField(labelWithString: "")
    private let exportDisclosureTitle = EditorPassthroughLabel(labelWithString: "Export settings")
    private let exportSummary = EditorPassthroughLabel(labelWithString: "")
    private let exportChevron = EditorExportChevron()
    private let exportFilenameCaption = NSTextField(labelWithString: "Filename")
    private let exportSavingToCaption = NSTextField(labelWithString: "Saving to")
    /// Shipping `.screenshot-export-notice`: the save/copy result or failure,
    /// above the always-visible `.screenshot-export-hint`.
    private let exportStatus = NSTextField(wrappingLabelWithString: "")
    private let exportHint = NSTextField(wrappingLabelWithString: "")
    private let exportFilenameBox = EditorFilenameBox()
    private let exportEstimateValue = NSTextField(labelWithString: "—")
    private let exportEstimateDelta = NSTextField(labelWithString: "")
    private let saveAsNewSwitch = EditorMakeCopySwitch()
    /// Settings groups behind the disclosure: caption, controls with their
    /// x offsets/widths inside the group, and the group width.
    private var exportGroups: [String: (caption: NSTextField, views: [(NSView, CGFloat, CGFloat)], width: CGFloat)] = [:]
    private var sectionControl: NSSegmentedControl!
    /// The drawing tool the rail (and its Shapes flyout or Eraser mode) chose.
    private var drawShape: EditorDrawOverlay.Shape = .rectangle
    /// Shipping `Eraser mode`: Wand, Erase or Restore under the Eraser tool.
    private var eraserMode: NSSegmentedControl!
    private var lastBackgroundTool: EditorDrawOverlay.Shape = .wand
    private var lastGroupedShape: EditorDrawOverlay.Shape = .rectangle
    private var toolRailButtons: [(key: String, button: CaptureButton)] = []
    // Shipping header chrome (`captures_app::editor_chrome`).
    private let headerBar = Surface()
    private let headerRule = Surface()
    private let canvasToolbar = Surface()
    private let canvasSplit = Surface()
    private var canvasToolbarLabels: [NSTextField] = []
    private var backgroundButton: CaptureButton!
    private let backgroundCard = Surface()
    private let zoomGroup = Surface()
    private var zoomDividers: [Surface] = []
    private var fitButton: CaptureButton!
    private var zoomOutButton: CaptureButton!
    private var zoomInButton: CaptureButton!
    private var addImagesButton: CaptureButton!
    private var recenterButton: CaptureButton!
    private let railPanel = Surface()
    private let railRule = Surface()
    private let railTip = EditorPassthroughLabel(labelWithString: "")
    private let draftBanner = Surface()
    private let draftBannerLabel = NSTextField(labelWithString: EditorChrome.text("header", "draft_restored"))
    private var draftDismissButton: CaptureButton!
    /// Shipping's "Restored unsaved edits" notice for a draft found at open.
    private(set) var draftRestored = false
    /// Shipping Eraser `RangeSlider`s: Wand Tolerance (the wand's own 0–255
    /// channel distance, stopped at 120), brush Size and Softness.
    private var wandTolerance: EditorMarkedSlider!
    private let wandContiguous = NSButton(checkboxWithTitle: EditorInspectorCopy.eraser("contiguous"),
                                          target: nil, action: nil)
    private var brushSize: EditorMarkedSlider!
    private var brushSoftness: EditorMarkedSlider!
    private var drawHelper: NSTextField!
    private var drawIntro: NSTextField!
    private let createTextPreset = ClosurePopUpButton(frame: .zero, pullsDown: false)
    private let createTextSize = TokenNumberField()
    private var createTextControls: [NSView] = []
    private var createTextDefaultsPublished = false
    private let drawingStroke = NSButton(checkboxWithTitle: "Stroke", target: nil, action: nil)
    private let drawingFill = NSButton(checkboxWithTitle: "Filled shape", target: nil, action: nil)
    private var drawingStrokeColor: ColorSwatchRow!
    private var drawingFillColor: ColorSwatchRow!
    private var drawingStrokeColorLabel: NSTextField!
    private var drawingFillColorLabel: NSTextField!
    /// Shipping's drawing Size (stroke width, 2–40 px) and Opacity sliders.
    private var drawingStrokeWidth: EditorMarkedSlider!
    private var drawingNonArrowStrokeWidth: Double = 8
    private var drawingArrowStrokeWidth: Double = 14
    private var currentDrawingStrokeWidth: Double {
        drawShape == .arrow ? drawingArrowStrokeWidth : drawingNonArrowStrokeWidth
    }
    private var drawingOpacity: EditorMarkedSlider!
    /// Shipping `.screenshot-shape-picker` for the grouped shape tools.
    private(set) var shapePicker: EditorShapePicker!
    /// Shipping `.screenshot-tool-flyout` beside the rail's Shapes button.
    private(set) var shapeFlyout: EditorShapePicker!
    private var shapeFlyoutMonitor: Any?
    private var drawingDefaultsArtifactID: String?
    private let drawingDropShadow = NSButton(checkboxWithTitle: "Drop shadow", target: nil, action: nil)
    /// The drawing defaults' `DropShadowFields`, shared with new text.
    private var drawingShadowSettings: EditorDropShadowFields!
    private var drawingShadowCustomized = false
    private let textEditor = NSTextView()
    private let textSize = TokenNumberField()
    private var textColor: ColorSwatchRow!
    private let textFamily = ClosurePopUpButton(frame: .zero, pullsDown: false)
    private var textFormat: EditorTextFormatButtons!
    /// Shipping "Text background": a `#111318` plate that clears outline and rounding.
    private let textBackground = NSButton(checkboxWithTitle: "Text background", target: nil, action: nil)
    private var textPlateColor: ColorSwatchRow!
    private var textPlateColorLabel: NSTextField!
    /// Text property rows laid out top to bottom by `layoutTextControls`.
    private var textFamilyLabel: NSTextField!
    private var textPresetLabel: NSTextField!
    private var textContentLabel: NSTextField!
    private var textContentScroll: NSScrollView!
    private var textSizeLabel: NSTextField!
    private var textColorLabel: NSTextField!
    private let textShadow = NSButton(checkboxWithTitle: "Drop shadow", target: nil, action: nil)
    /// Staged outline from a style choice; like shipping, there is no Outline
    /// control (the Outlined style sets it), so this button is never shown.
    private let textOutline = NSButton(checkboxWithTitle: "Outline", target: nil, action: nil)
    /// Shipping `TextStylePicker` for the selected text: its current treatment.
    private let textPreset = ClosurePopUpButton(frame: .zero, pullsDown: false)
    private var textPresetRounded: Bool?
    /// The selected text's `DropShadowFields` settings.
    private var textShadowSettings: EditorDropShadowFields!
    private var textControls: [NSView] = []
    private var textFieldsID: String?
    private var acceptedTextStyle: NativeTextStyle?
    private var textApplyPending = false
    private struct InlineTextInput {
        var inputID: String
        var layerID: String?
        let isNew: Bool
        let anchor: NSPoint
        let fontSize: Double
        var beginTarget: [String: Any]?
        var acceptedText: String
        var bufferedText: String
        var requestInFlight = false
        var finishRequested: Bool?
        var finishInFlight = false
        var nextTool: (section: Int, shape: EditorDrawOverlay.Shape?)?
    }
    private var inlineTextInput: InlineTextInput?
    /// The format bar over a selected text layer under Select.
    private var textQuickBar: EditorTextQuickBar!
    private(set) var layerQuickBar: EditorLayerQuickBar!
    /// The style last applied to the inline editor's text storage.
    private var inlineTextStyleKey: String?
    private var closeAfterTextInput = false
    private var saveAfterTextInput = false
    private var outputFormat: ClosurePopUpButton!
    private var outputQuality: ClosurePopUpButton!
    private var outputSizeMode: ClosurePopUpButton!
    private var layerTable: EditorLayerTable!
    private var duplicateButton: CaptureButton!
    private var deleteButton: CaptureButton!
    private var rotateLeftButton: CaptureButton!
    private var rotateRightButton: CaptureButton!
    private var flipHorizontalButton: CaptureButton!
    private var flipVerticalButton: CaptureButton!
    private var undoButton: CaptureButton!
    private var redoButton: CaptureButton!
    private var applyCropButton: CaptureButton!
    private var clearCropButton: CaptureButton!
    private let cropAspect = ClosurePopUpButton(frame: .zero, pullsDown: false)
    private var cropHint: NSTextField!
    /// Shipping's drag hint, shown until a crop is dragged.
    private var cropDragHint: NSTextField!
    private var cropSizeLabels: [NSTextField] = []
    /// The Crop tool is active: the canvas takes a crop drag.
    private var cropActive = false
    /// The dragged crop in document pixels, until Apply crop, Clear or Escape.
    private(set) var cropSelection: NSRect?
    private var trimButton: CaptureButton!
    private var exportDisclosure: CaptureButton!
    private var showComparisonButton: CaptureButton!
    private var copyImageButton: CaptureButton!
    private var changeOutputDirectoryButton: CaptureButton!
    private var showInFolderButton: CaptureButton!
    private var exportSaveButton: CaptureButton!
    /// Shared export-bar state: the opaque Rust target and its latest presentation.
    private var exportTarget: [String: Any]?
    private(set) var exportBarState: NativeExportBar?
    private(set) var exportSettingsOpen = false
    private var exportOptionsError: String?
    private var exportError: String?
    private var exportNotice: String?
    private var exportNoticeToken = 0
    private var copyConfirmed = false
    private var copyConfirmToken = 0
    private var saveInFlight = false
    private var copyInFlight = false
    /// Shipping coalesces Save clicks while Copy owns the worker.
    private var pendingSaveAfterCopy = false
    private var closeRequested = false
    private var closeWork: DispatchWorkItem?
    private var pendingPresentation: (open: () -> Void, cancel: () -> Void)?
    private var terminationCompletion: ((Bool) -> Void)?
    private var terminationInFlight = false
    private var draining: Bool { closeRequested || terminationCompletion != nil }
    /// Document edits that finish within this keep the controls and canvas
    /// overlays as they were. Like shipping, a quick edit (placing an arrow)
    /// doesn't grey the editor; disabling everything for one render flashed
    /// the whole window.
    static let busyControlsDelay: TimeInterval = 0.3
    private var commandGrace = false
    private var commandGraceWork: DispatchWorkItem?
    /// `state.busy` as the editing controls and canvas overlays show it. Like
    /// shipping, Copy never greys them, and a quick Save greys only the export
    /// bar. `state.beginCommand` still refuses anything started meanwhile.
    private var controlsBusy: Bool { state.busy && !commandGrace && !copyInFlight }
    static let closeDelay: TimeInterval = 0.4
    private let exportBarRule = Surface()
    private(set) var lastSavedPath: String?
    private var estimate: EditorEstimate?
    private var estimatePending = false
    private var estimateGeneration = 0
    private var estimateWork: DispatchWorkItem?
    /// An estimate is encoding; the newest settled one waits for it here
    /// instead of queueing behind every stale one.
    private var estimateRunning = false
    private var estimateQueued: Int?
    private var originalBytes: UInt64?
    private var fields: [NSTextField] = []
    /// Shipping's 700 ms draft autosave (`EditorChrome.metric("draft_autosave_ms")`).
    private var autosaveWork: DispatchWorkItem?
    /// Bumps with every published edit; a stale autosave result is ignored.
    private var autosaveSerial = 0
    static var autosaveDelay: TimeInterval {
        let milliseconds = EditorChrome.metric("draft_autosave_ms")
        return TimeInterval(milliseconds > 0 ? milliseconds : 700) / 1_000
    }
    private var selectedLayerID: String?
    private var selectedLayerIndex = 0
    private var preferredLayerID: String?
    private var reconcilingLayerSelection = false
    private var editedImage: NSImage?
    private var drawingPreviewEpoch = 0
    private var drawingPreviewInFlight = false
    private var drawingPreviewPending: [String: Any]?
    /// The automatic before/after comparison: the encoded After side for the
    /// current pixels and options, its pending encode and whether it is hidden.
    private var comparisonOutput: EditorOutputPresentation?
    private(set) var comparisonPending = false
    private var comparisonGeneration = 0
    private var comparisonWork: DispatchWorkItem?
    /// Like `estimateRunning` and `estimateQueued`, for the comparison.
    private var comparisonRunning = false
    private var comparisonQueued: Int?
    private var comparisonFailure: String?
    private(set) var comparisonDismissed = false
    private var cachedCompareBadgesKey: (UInt64?, UInt64?, Bool)?
    private(set) var compareView: CompressionCompareView!
    private var historyRoot = ""
    private var captureMode = "region"
    private var outputDirectory = ""
    private let directoryPicker: ((NSWindow, URL?, @escaping (URL?) -> Void) -> Void)?
    private let didSaveCopy: () -> Void
    private let didReplaceOriginal: (String) -> Void
    private let revealFiles: ([URL]) -> Void
    /// Finder reveal for editors created without their own `revealFiles`.
    /// Save uses it after every save, so tests swap it for a recorder.
    static var defaultRevealFiles: ([URL]) -> Void = { NSWorkspace.shared.activateFileViewerSelecting($0) }
    /// Shipping debounce before Est. size re-encodes, and confirmation duration.
    static let estimateDelay: TimeInterval = 0.22
    static let exportConfirmationDuration: TimeInterval = 4
    /// Copy image flips back to its idle label sooner than a saved notice clears.
    static let copyConfirmationDuration: TimeInterval = 1.5
    private let writeClipboard: (Data) -> Bool
    /// Test seam for the Add images panel: reports every chosen file, or none.
    private let imagePicker: ((NSWindow, @escaping ([URL]) -> Void) -> Void)?
    private let imageDecoder: (URL) throws -> EditorDecodedImage
    private let layerPasteboard: NSPasteboard
    private static let layerClipboardType = NSPasteboard.PasteboardType("es.captur.editor-clipboard-layer")
    private var layerClipboardToken: String?
    private var layerClipboard: NativeEditorLayerClipboard?
    private var pendingLayerPastes: [(clipboard: NativeEditorLayerClipboard, request: [String: Any], id: String)] = []
    private static let imageDecodeQueue = DispatchQueue(label: "es.captures.native.editor-image-decode",
                                                        qos: .userInitiated)
    private var importToken = 0
    private var importLoading = false
    private var pendingImport: (images: [EditorDecodedImage], generation: Int, artifactID: String, point: CGPoint?)?
    private var importQueue: [(sources: [ImportSource], point: CGPoint?)] = []

    private enum Section {
        static let geometry = 0
        static let layers = 1
        static let draw = 2
    }

    init(tokens: Tokens, worker: EditorWorking = EditorWorker(), numberLocale: Locale = .current,
         reportError: @escaping (String) -> Void = { _ in },
         directoryPicker: ((NSWindow, URL?, @escaping (URL?) -> Void) -> Void)? = nil,
         didSaveCopy: @escaping () -> Void = {},
         didReplaceOriginal: @escaping (String) -> Void = { _ in },
         revealFiles: (([URL]) -> Void)? = nil,
         imagePicker: ((NSWindow, @escaping ([URL]) -> Void) -> Void)? = nil,
         imageDecoder: @escaping (URL) throws -> EditorDecodedImage = EditorImageDecoder.decode,
         layerPasteboard: NSPasteboard = .general,
         writeClipboard: @escaping (Data) -> Bool = { png in
             let pasteboard = NSPasteboard.general
             pasteboard.clearContents()
             return pasteboard.setData(png, forType: .png)
         }) {
        self.tokens = tokens; self.worker = worker; self.reportError = reportError
        self.directoryPicker = directoryPicker; self.didSaveCopy = didSaveCopy
        self.didReplaceOriginal = didReplaceOriginal
        self.revealFiles = revealFiles ?? ScreenshotEditorController.defaultRevealFiles
        self.imagePicker = imagePicker; self.imageDecoder = imageDecoder
        self.layerPasteboard = layerPasteboard
        self.writeClipboard = writeClipboard
        editorNumberFormatter = NumberFormatter()
        outputIntegerFormatter = NumberFormatter()
        editorNumberFormatter.locale = numberLocale
        editorNumberFormatter.numberStyle = .decimal
        editorNumberFormatter.usesGroupingSeparator = false
        editorNumberFormatter.maximumFractionDigits = 3
        editorNumberFormatter.minimum = -1_000_000
        editorNumberFormatter.maximum = 1_000_000
        outputMaximumFormatter.locale = numberLocale
        outputMaximumFormatter.numberStyle = .decimal
        outputMaximumFormatter.usesGroupingSeparator = false
        outputMaximumFormatter.maximumFractionDigits = 5
        outputMaximumFormatter.minimum = 0
        outputIntegerFormatter.locale = numberLocale
        outputIntegerFormatter.numberStyle = .decimal
        outputIntegerFormatter.usesGroupingSeparator = false
        outputIntegerFormatter.maximumFractionDigits = 0
        outputIntegerFormatter.minimum = 0
        // The full-width export bar adds 80pt below the historical 1000×700 layout.
        let bounds = NSRect(x: 0, y: 0, width: 1000, height: 780)
        root = Surface(frame: bounds)
        let editorWindow = ScreenshotEditorWindow(contentRect: bounds,
            styleMask: [.titled, .closable, .miniaturizable, .resizable], backing: .buffered, defer: false)
        window = editorWindow
        super.init()
        editorWindow.editorEvent = { [weak self] in self?.handleEditorEvent($0) ?? false }
        window.isReleasedWhenClosed = false
        window.colorSpace = .sRGB
        window.title = EditorWindowTitle.screenshot
        // Shipping `min_inner_size(860, 600)` (screenshot_editor.rs).
        window.contentMinSize = NSSize(width: 860, height: 600)
        window.delegate = self
        window.contentView = root
        build(); restyle(tokens); updateControls()
    }

    deinit {
        // Released after a close (`didClose`): local event monitors outlive
        // their weak owner unless removed.
        [layerMenuMonitor, shapeFlyoutMonitor, backgroundCardMonitor].compactMap { $0 }.forEach(NSEvent.removeMonitor)
    }

    func present(artifact: CaptureArtifact, historyRoot: String, outputDirectory: String? = nil,
                 sourceArtifactID: String? = nil, reveal: ((NSWindow) -> Void)? = nil,
                 completion: ((Bool) -> Void)? = nil) {
        guard terminationCompletion == nil else { completion?(false); return }
        if closeRequested {
            pendingPresentation?.cancel()
            pendingPresentation = (open: { [weak self] in
                self?.present(artifact: artifact, historyRoot: historyRoot,
                              outputDirectory: outputDirectory, sourceArtifactID: sourceArtifactID,
                              reveal: reveal, completion: completion)
            }, cancel: { completion?(false) })
            return
        }
        guard !state.busy else {
            showError("Wait for the current editor action to finish before opening another screenshot.")
            window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
            completion?(false)
            return
        }
        guard !artifact.isRecording else {
            showError("Recording editing is not available in this native editor.")
            completion?(false)
            return
        }
        // A capture this window already shows, opened or dragged in as a
        // layer, is "In editor": "Show in editor" reveals the window instead
        // of reopening the editor on that capture alone.
        if state.snapshot != nil,
           state.artifactID == artifact.id || presentArtifactIDs.contains(artifact.id) {
            // "Show in editor" also brings back a minimized editor.
            if window.isMiniaturized { window.deminiaturize(nil) }
            window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
            publishPresence()
            completion?(true)
            return
        }
        if state.artifactID != artifact.id, !liveQueue.isEmpty || inlineTextInput != nil {
            showError("Finish text input before opening another capture.")
            window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
            completion?(false)
            return
        }
        // Edits in the capture being replaced autosave first, as on close.
        if state.artifactID != artifact.id { flushDraft() }
        cancelPendingImport()
        closeBackgroundCard()
        inlineTextInput = nil; hideInlineTextEditor(); closeAfterTextInput = false; saveAfterTextInput = false
        let generation = state.beginOpen(artifactID: artifact.id)
        lastSolidBackground = EditorColors.defaultCanvasBackground; queuedBackground = nil
        self.historyRoot = historyRoot
        captureMode = artifact.mode
        self.outputDirectory = outputDirectory ?? URL(fileURLWithPath: historyRoot)
            .deletingLastPathComponent().path
        outputSizeMode?.selectItem(at: 0)
        outputWidth.stringValue = ""; outputHeight.stringValue = ""
        resetExportState(originalBytes: artifact.sizeBytes)
        selectedLayerID = nil; selectedLayerIndex = 0; preferredLayerID = nil
        editedImage = nil; invalidateOutput(); preview.image = nil; window.title = EditorWindowTitle.screenshot
        editorError = nil; updateControls()
        fitWindowToScreen()
        window.center()
        // An update restart puts the editor back where it sat instead.
        if let reveal { reveal(window) } else { window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true) }
        publishPresence()
        let draftsRoot = URL(fileURLWithPath: historyRoot).deletingLastPathComponent()
            .appendingPathComponent("editor-drafts", isDirectory: true).path
        worker.open(historyRoot: historyRoot, draftsRoot: draftsRoot, artifactID: artifact.id,
                    sourceArtifactID: sourceArtifactID) {
            [weak self] result in
            guard let self else { completion?(false); return }
            let accepted: Bool
            switch result {
            case .success(let presentation):
                guard self.state.complete(presentation.snapshot, generation: generation) else {
                    completion?(false); return
                }
                accepted = true
                self.draftRestored = presentation.snapshot.hasDraft
                self.layoutEditor()
                self.createTextSize.stringValue = self.format(presentation.snapshot.initialTextSize)
                self.publishInitialDrawingDefaults(presentation.snapshot)
                self.publish(presentation, resetCrop: true)
                self.startExportTarget(presentation.snapshot)
                self.editorError = nil
            case .failure(let error):
                guard self.state.fail(generation: generation) else {
                    completion?(false); return
                }
                accepted = false
                self.showError("Couldn’t open screenshot: \(error.localizedDescription)")
            }
            self.updateControls()
            // The canvas was disabled when the window first became key. Once
            // opened, it—not the always-focusable divider—owns document keys.
            if accepted { self.focusActiveCanvas() }
            self.submitPendingImportIfReady()
            completion?(accepted)
        }
    }

    var activeArtifactID: String? { window.isVisible ? state.artifactID : nil }
    /// Export target survives an accepted termination drain, unlike session state.
    var restartSourceArtifactID: String? {
        (exportTarget?["source"] as? [String: Any])?["artifact_id"] as? String
    }

    /// Capture this editor window shows while open (visible or minimized), for
    /// the mini-preview "In editor" presence.
    var presentArtifactID: String? {
        window.isVisible || window.isMiniaturized ? state.artifactID : nil
    }
    /// Every capture this open window shows (shipping
    /// `collectEditorSourceArtifactIds`): the opened capture while its image
    /// layer remains, plus captures dragged in as layers.
    var presentArtifactIDs: Set<String> {
        guard window.isVisible || window.isMiniaturized, let artifactID = state.artifactID else { return [] }
        guard let layers = state.snapshot?.layers else { return [artifactID] }
        return Set(layers.compactMap(\.sourceArtifactID))
    }
    /// Called on the main thread whenever `presentArtifactIDs` changes.
    var presenceChanged: (Set<String>) -> Void = { _ in }
    /// Whether a mini-preview card currently needs live canvas thumbnails for
    /// this capture; defaults to true so tests and standalone callers still
    /// receive `canvasChanged`.
    var needsCanvasThumbnail: (String) -> Bool = { _ in true }
    /// Called on the main thread with the canvas as shown, including drawing
    /// previews, at mini preview size, so the capture's card follows the edit
    /// live.
    var canvasChanged: (String, NSImage) -> Void = { _, _ in }
    /// Called on the main thread after a draft write for this capture, so its
    /// mini preview drag exports the saved edits.
    var draftSaved: (String) -> Void = { _ in }
    private var pendingCanvas: (artifactID: String, image: NSImage)?
    private var canvasMiniaturized = false
    private var canvasOccluded = false
    private var swappingCanvasImage = false
    private var canvasScaling = false

    /// Scale each shown frame for the card off the main thread, one at a
    /// time; frames shown meanwhile collapse into the newest.
    private func canvasShown(_ image: NSImage?) {
        guard !swappingCanvasImage, let image, let artifactID = state.artifactID,
              needsCanvasThumbnail(artifactID) else { return }
        pendingCanvas = (artifactID, image)
        publishCanvas()
    }

    private func publishCanvas() {
        guard !canvasScaling, let canvas = pendingCanvas else { return }
        pendingCanvas = nil
        guard let source = canvas.image.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return }
        canvasScaling = true
        DispatchQueue.global(qos: .userInteractive).async { [weak self] in
            let thumbnail = Self.cardThumbnail(source)
            DispatchQueue.main.async {
                guard let self else { return }
                self.canvasScaling = false
                if let thumbnail {
                    self.canvasChanged(canvas.artifactID, NSImage(cgImage: thumbnail,
                        size: NSSize(width: thumbnail.width, height: thumbnail.height)))
                }
                self.publishCanvas()
            }
        }
    }

    /// The frame cover-cropped to at most 568 × 320 pixels, matching mini
    /// previews so tall and wide captures stay sharp while editing without
    /// redrawing a full-size screenshot.
    private static func cardThumbnail(_ image: CGImage) -> CGImage? {
        MiniPreviewController.coverThumbnail(image)
    }
    /// Called on the main thread after a close finishes with nothing queued
    /// to reopen; the owner releases this controller and builds a new one on
    /// the next open.
    var didClose: () -> Void = {}
    private var reportedPresence: Set<String> = []

    private func publishPresence() {
        let current = presentArtifactIDs
        guard current != reportedPresence else { return }
        reportedPresence = current
        presenceChanged(current)
    }

    /// Permission restart/style rebuild require an immediate answer. Refuse
    /// UI-side pending work rather than freeing a session ahead of its callbacks.
    func prepareForTermination() -> Bool {
        guard !draining, !state.busy, liveQueue.isEmpty, queuedBackground == nil,
              inlineTextInput?.requestInFlight != true else {
            showError("Wait for the current editor action to finish before restarting.")
            return false
        }
        cancelDrawing()
        cancelPendingImport()
        let input = terminationTextInput
        return completeTermination(worker.prepareForTermination(textInput: input), input: input)
    }

    /// Normal Quit leaves AppKit's main queue running so Copy can dispatch a
    /// queued Save and accepted inspector/text completions retain their ordering.
    func prepareForTermination(completion: @escaping (Bool) -> Void) {
        guard terminationCompletion == nil else { completion(false); return }
        cancelClose()
        cancelDrawing()
        cancelPendingImport()
        autosaveWork?.cancel(); autosaveWork = nil; autosaveSerial += 1
        terminationCompletion = completion
        updateControls()
    }

    private var terminationTextInput: EditorTerminationTextInput? {
        inlineTextInput.flatMap {
            $0.finishInFlight ? nil
                : EditorTerminationTextInput(inputID: $0.inputID, text: inlineTextEditor.string,
                                             commit: $0.finishRequested ?? true)
        }
    }

    private func driveTermination() {
        guard terminationCompletion != nil, !terminationInFlight, !state.busy else { return }
        flushQueuedBackground()
        flushLiveQueue()
        guard !state.busy, liveQueue.isEmpty, queuedBackground == nil,
              inlineTextInput?.requestInFlight != true else { return }
        terminationInFlight = true
        autosaveWork?.cancel(); autosaveWork = nil; autosaveSerial += 1
        let input = terminationTextInput, worker = worker
        _ = state.beginCommand() // No late focus/input command may pass the final barrier.
        // The existing failure-aware worker barrier is safe off-main. No session
        // object leaves its own queue, and all AppKit state stays on the main queue.
        DispatchQueue.global(qos: .userInitiated).async {
            let result = worker.prepareForTermination(textInput: input)
            DispatchQueue.main.async { [weak self] in
                guard let self, let completion = self.terminationCompletion else { return }
                let accepted = self.completeTermination(result, input: input)
                self.terminationInFlight = false
                self.terminationCompletion = nil
                self.updateControls()
                completion(accepted)
            }
        }
    }

    private func completeTermination(_ result: Result<Void, Error>,
                                     input: EditorTerminationTextInput?) -> Bool {
        switch result {
        case .success:
            inlineTextInput = nil; hideInlineTextEditor()
            backgroundSwatches?.deactivate(); queuedBackground = nil
            copyInFlight = false; pendingSaveAfterCopy = false; saveInFlight = false
            state.close(); editedImage = nil; invalidateOutput(); preview.image = nil
            EditorLayerThumbnails.clear()
            EditorTextFaces.clear()
            estimateWork?.cancel(); estimateWork = nil; estimateGeneration += 1
            comparisonWork?.cancel(); comparisonWork = nil; comparisonGeneration += 1
            window.orderOut(nil); publishPresence(); return true
        case .failure(let error):
            if let failure = error as? EditorTerminationFailure,
               let presentation = failure.acceptedPresentation,
               state.complete(presentation.snapshot, generation: state.generation) {
                publish(presentation, resetCrop: false)
                if presentation.snapshot.activeTextInput == nil {
                    if input?.commit == true { invalidateOutput() }
                    inlineTextInput = nil; hideInlineTextEditor()
                }
            } else {
                _ = state.fail(generation: state.generation)
            }
            showError("Couldn’t save screenshot draft before quitting: \(error.localizedDescription)")
            if inlineTextInput != nil { showInlineTextEditor() }
            window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
            publishPresence()
            return false
        }
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard terminationCompletion == nil else { return false }
        cancelCrop()
        cancelDrawing()
        cancelPendingImport()
        autosaveWork?.cancel(); autosaveWork = nil; autosaveSerial += 1
        closeRequested = true
        if closeWork == nil {
            let work = DispatchWorkItem { [weak self] in
                guard let self, self.closeRequested else { return }
                self.window.orderOut(nil); self.publishPresence()
            }
            closeWork = work
            DispatchQueue.main.asyncAfter(deadline: .now() + Self.closeDelay, execute: work)
        }
        if inlineTextInput != nil {
            closeAfterTextInput = true
            finishInlineTextInput(commit: true)
        }
        driveClose()
        updateControls()
        return false
    }

    private func driveClose() {
        guard closeRequested, terminationCompletion == nil, !state.busy else { return }
        flushQueuedBackground()
        flushLiveQueue()
        guard !state.busy, liveQueue.isEmpty, queuedBackground == nil,
              inlineTextInput == nil else { return }
        // The final best-effort autosave and close share the worker queue; a
        // subsequent open is ordered behind them without blocking the main queue.
        closeNow()
    }

    private func cancelClose() {
        closeRequested = false
        closeWork?.cancel(); closeWork = nil
        closeAfterTextInput = false
        let pending = pendingPresentation
        pendingPresentation = nil
        pending?.cancel()
    }

    func windowDidResignKey(_ notification: Notification) {
        cropOverlay.cancelGesture()
        cancelDrawing()
        cancelViewportPan()
        if !terminationInFlight { finishInlineTextInput(commit: true) }
    }

    func windowDidResize(_ notification: Notification) { layoutEditor() }

    /// While miniaturized or occluded (covered, hidden, or on another Space),
    /// the canvas shows the frame scaled to the pixels it covers, so Core
    /// Animation and the window server let go of their full-size copies (33 MB
    /// each for a 4K canvas) and the Dock tile looks the same. The comparison's
    /// After image goes too. Restoring shows the committed frame again; the
    /// document itself never changes.
    func windowDidMiniaturize(_ notification: Notification) {
        canvasMiniaturized = true
        showMiniaturizedCanvas()
    }

    func windowDidDeminiaturize(_ notification: Notification) {
        canvasMiniaturized = false
        if !canvasOccluded { restoreFullCanvas() }
    }

    func windowDidChangeOcclusionState(_ notification: Notification) {
        let occluded = !window.occlusionState.contains(.visible)
        guard occluded != canvasOccluded else { return }
        canvasOccluded = occluded
        if occluded {
            showMiniaturizedCanvas()
        } else if !canvasMiniaturized {
            restoreFullCanvas()
        }
    }

    private func restoreFullCanvas() {
        if let editedImage, preview.image !== editedImage,
           !drawOverlay.pixelPreviewVisible, !selectionOverlay.pixelPreviewVisible {
            swapCanvasImage(editedImage)
        }
        if comparisonVisible, comparisonOutput == nil, !comparisonPending {
            scheduleComparison()
        }
        publishComparison()
    }

    private func showMiniaturizedCanvas() {
        compareView?.afterImage = nil
        // Drop the full-resolution decoded comparison CGImage (33-59 MB at 4K/5K)
        // while minimized; restoring re-encodes it if still visible. A merely
        // covered window keeps it, so uncovering never re-encodes or blanks
        // the After size.
        if canvasMiniaturized { comparisonOutput = nil }
        guard let editedImage, preview.image === editedImage,
              let image = editedImage.cgImage(forProposedRect: nil, context: nil, hints: nil) else { return }
        let shown = presentedImageRect, scale = window.backingScaleFactor
        let pixels = CGSize(width: (shown.width * scale).rounded(), height: (shown.height * scale).rounded())
        guard pixels.width >= 1, pixels.height >= 1,
              pixels.width < CGFloat(image.width), pixels.height < CGFloat(image.height) else { return }
        let opaque = image.alphaInfo == .noneSkipLast || image.alphaInfo == .noneSkipFirst
            || image.alphaInfo == .none
        guard let context = CGContext(data: nil, width: Int(pixels.width), height: Int(pixels.height),
                                      bitsPerComponent: 8, bytesPerRow: 0,
                                      space: image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: (opaque ? CGImageAlphaInfo.noneSkipLast
                                                          : CGImageAlphaInfo.premultipliedLast).rawValue)
        else { return }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(origin: .zero, size: pixels))
        guard let scaled = context.makeImage() else { return }
        swapCanvasImage(NSImage(cgImage: scaled, size: editedImage.size))
    }

    /// Show `image` without treating it as a new frame for the mini preview
    /// card: it is the committed frame at another size.
    private func swapCanvasImage(_ image: NSImage) {
        swappingCanvasImage = true
        preview.image = image
        swappingCanvasImage = false
    }

    /// The default 1000×780 content is taller than some displays' visible
    /// frames. Shrink to the screen up front (never below the minimum size) so
    /// the frame-based layout keeps the export bar pinned inside the window
    /// instead of depending on AppKit constraining the frame after ordering in.
    private func fitWindowToScreen() {
        guard let visible = (window.screen ?? NSScreen.main)?.visibleFrame,
              visible.width > 0, visible.height > 0 else { return }
        let available = window.contentRect(forFrameRect: visible).size
        let current = root.bounds.size
        let fitted = NSSize(width: max(window.contentMinSize.width, min(current.width, available.width)),
                            height: max(window.contentMinSize.height, min(current.height, available.height)))
        guard fitted != current else { return }
        window.setContentSize(fitted)
    }

    /// Shipping `.screenshot-export-bar`: a 1 pt rule, 8 pt padding, the open
    /// settings card, then the save row (and, at 1040 pt or narrower, the
    /// status row below it). The footer stays pinned; it only grows for the
    /// settings card's visible rows or a hint that needs more lines.
    var exportBarHeight: CGFloat {
        let padding = tokens.number("s-4")
        let row = exportRowMetrics()
        return 1 + padding + (exportSettingsOpen ? exportSettingsHeight + padding : 0) + row.height + padding
    }

    private var exportSettingsHeight: CGFloat {
        2 * tokens.number("s-4") + 46 + (exportSettingsLayout().last?.row ?? 0) * 52
    }

    /// Frame-based layout: the full-width export bar is pinned to the bottom;
    /// the viewport, zoom row and inspector sit above it.
    private var inspectorWidth: CGFloat = 320
    /// Shipping's `preferredSidebarWidth`: nil follows the window's default
    /// (280 at or below 1040pt, else 320) until the user resizes.
    private var preferredInspectorWidth: CGFloat?
    private var inspectorInitialized = false
    private let inspectorDivider = EditorInspectorDivider()
    private var inspectorFrames: [(NSView, NSRect)] = []
    private var inspectorContentWidth: CGFloat { inspectorWidth - 2 * Self.panelInset }
    private var inspectorPairX: CGFloat { (inspectorContentWidth - 8) / 2 + 8 }

    /// Capture only the host's frame-based rows. Composite controls own their
    /// internal layout; AppKit owns scroll clips, scrollers and field editors.
    private func rememberInspectorFrames(_ view: NSView) {
        for child in view.subviews {
            if let scroll = child as? NSScrollView {
                if let document = scroll.documentView {
                    inspectorFrames.append((document, document.frame))
                    if !(document is NSTextView) { rememberInspectorFrames(document) }
                }
            } else if child is Surface {
                rememberInspectorFrames(child)
            }
            // Width is set from the baseline below; leave vertical autoresizing
            // intact, but do not apply the panel's width delta a second time.
            child.autoresizingMask.remove([.width, .minXMargin, .maxXMargin])
            inspectorFrames.append((child, child.frame))
        }
    }

    private func layoutEditor() {
        guard let previewPanel = viewportInput.superview else { return }
        if !inspectorInitialized {
            inspectorInitialized = true
            for panel in [layersPanel, geometryPanel, layerPropertiesPanel, drawPanel] {
                rememberInspectorFrames(panel)
            }
            root.addSubview(inspectorDivider)
            inspectorDivider.focusRingType = .exterior
            inspectorDivider.resize = { [weak self] delta in
                guard let self else { return }
                self.preferredInspectorWidth = delta.map { min(480, max(280, self.inspectorWidth + $0)) }
                self.layoutEditor()
            }
        }
        // Shipping `sidebarMaxWidth`: min(480, editorWidth - 56 - 360), never below 280.
        let maximumWidth = min(480, max(280, root.bounds.width - 56 - 360))
        inspectorWidth = min(preferredInspectorWidth ?? (root.bounds.width <= 1040 ? 280 : 320), maximumWidth)
        inspectorDivider.updateWidth(inspectorWidth, maximum: maximumWidth)
        let previousWidth = layersPanel.frame.width + Self.panelInset
        if previousWidth != inspectorWidth {
            let delta = inspectorWidth - Self.sidebarWidth
            for (view, baseline) in inspectorFrames {
                var frame = view.frame
                if baseline.width >= Self.contentWidth - 18 || view is EditorDropShadowFields {
                    frame.size.width = baseline.width + delta
                } else if abs(baseline.width - Self.pairWidth) < 1
                            || view === clearCropButton || view === applyCropButton {
                    frame.size.width = baseline.width + delta / 2
                }
                if abs(baseline.minX - Self.pairX) < 1 || view === applyCropButton {
                    frame.origin.x = baseline.minX + delta / 2
                } else if baseline.minX >= Self.contentWidth - 40 {
                    frame.origin.x = baseline.minX + delta
                }
                view.frame = frame
                if let swatches = view as? ColorSwatchRow {
                    swatches.frame.size.height = ColorSwatchRow.height(
                        width: frame.width, compact: false, tokens: tokens)
                } else if let shadow = view as? EditorDropShadowFields {
                    shadow.frame.size.height = EditorDropShadowFields.height(width: frame.width, tokens: tokens)
                } else if let picker = view as? EditorShapePicker {
                    picker.frame.size = picker.pickerSize(width: frame.width)
                }
            }
            // Crop actions use s-3 rather than the number pairs' s-4 gap.
            // Reattach the halo after both action frames have been resized.
            if let applyCropButton { applyCropHalo.surround(applyCropButton) }
            layerTable.tableColumns.first?.width = inspectorContentWidth
            // NSTableView grows with its column but never shrinks back, so a
            // narrower inspector would leave the table wider than its clip.
            layerTable.setFrameSize(NSSize(width: inspectorContentWidth, height: layerTable.frame.height))
            layoutLayerInspectorTail()
            publishDrawToolControls()
        }
        let bar = exportBarHeight
        layoutHeader()
        let top = chromeTop
        let gap = tokens.number("s-5")
        let railWidth = EditorChrome.metric("rail_width")
        railPanel.frame = NSRect(x: 0, y: top, width: railWidth,
                                 height: max(0, root.bounds.height - bar - top))
        railRule.frame = NSRect(x: railWidth - 1, y: 0, width: 1, height: railPanel.frame.height)
        let side = EditorChrome.metric("rail_button")
        for (index, entry) in toolRailButtons.enumerated() {
            entry.button.frame = NSRect(x: (railWidth - side) / 2,
                y: top + tokens.number("s-4") + CGFloat(index) * (side + tokens.number("s-1")),
                width: side, height: side)
        }
        // The resizable sidebar column; the canvas takes the rest,
        // `--s-6` short of the column. Panels start `--s-5` inside it.
        let sidebarX = root.bounds.width - inspectorWidth
        inspectorDivider.frame = NSRect(x: sidebarX - 3, y: top, width: 6,
                                        height: max(0, root.bounds.height - bar - top))
        let inspectorX = sidebarX + Self.panelInset
        // Shipping's `.screenshot-canvas-viewport` fills its grid cell, from
        // the rail to the sidebar and from the header to the export bar.
        previewPanel.frame = NSRect(x: railWidth, y: top,
                                    width: max(0, sidebarX - railWidth),
                                    height: max(0, root.bounds.height - bar - top))
        if let recenterButton {
            recenterButton.frame.origin = NSPoint(
                x: (previewPanel.bounds.width - recenterButton.frame.width) / 2, y: gap)
        }
        sectionControl?.frame.origin.x = inspectorX
        // Shipping `.screenshot-sidebar` rows: minmax(188px, 40%) for Layers,
        // the rest for the tool's Properties, all the way to the export bar.
        let column = max(0, root.bounds.height - bar - top - gap)
        let layersHeight = min(column, max(188, (column * 0.4).rounded()))
        layersPanel.frame = NSRect(x: inspectorX, y: top + gap, width: inspectorWidth - Self.panelInset, height: layersHeight)
        for panel in [geometryPanel, layerPropertiesPanel, drawPanel] {
            panel.frame = NSRect(x: inspectorX, y: layersPanel.frame.maxY, width: inspectorWidth - Self.panelInset,
                                 height: max(0, column - layersHeight))
        }
        if layerMenuID != nil { closeLayerMenu() }
        layoutExportBar()
        guard viewportBounds.size != viewportInput.bounds.size else { return }
        // A gesture cannot retain its old screen-to-document mapping while
        // the viewport changes. Resizing itself never submits a document edit.
        cropOverlay.cancelGesture()
        cancelDrawing()
        cancelViewportPan()
        viewportBounds = viewportInput.bounds
        updateViewportGeometry()
    }

    /// The bottom of the header, below the restored-draft banner when it shows.
    private var chromeTop: CGFloat { headerBar.frame.maxY }

    /// The 52pt shipping header: the Canvas toolbar on the left; Undo/Redo (only
    /// above 1040pt), the zoom group and Add images on the right. Drafts autosave.
    /// Controls are placed first; the Canvas toolbar takes what remains.
    private func layoutHeader() {
        guard let addImagesButton, let fitButton else { return }
        let width = root.bounds.width
        let pad = tokens.number("s-5")
        let small = NSFont.capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
        func titleWidth(_ text: String) -> CGFloat {
            ceil((text as NSString).size(withAttributes: [.font: small]).width)
        }
        // Shipping `.screenshot-editor-draft-banner`: padding 6pt 12pt, h-sm actions.
        draftBanner.isHidden = !draftRestored
        let bannerHeight = draftRestored ? tokens.number("h-sm") + 2 * tokens.number("s-3") : 0
        draftBanner.frame = NSRect(x: 0, y: 0, width: width, height: bannerHeight)
        let bannerButtonY = tokens.number("s-3")
        let dismissWidth = titleWidth(draftDismissButton.title) + 2 * tokens.number("s-4")
        draftDismissButton.frame = NSRect(x: width - pad - dismissWidth, y: bannerButtonY,
                                          width: dismissWidth, height: tokens.number("h-sm"))
        draftBannerLabel.frame = NSRect(x: pad, y: (bannerHeight - 17) / 2,
                                        width: max(0, draftDismissButton.frame.minX - 2 * pad), height: 17)

        let height = EditorChrome.metric("header_height")
        headerBar.frame = NSRect(x: 0, y: bannerHeight, width: width, height: height)
        headerRule.frame = NSRect(x: 0, y: height - 1, width: width, height: 1)
        let layout = EditorChrome.headerLayout(width: width)
        let control = EditorChrome.metric("header_control")
        let y = (height - control) / 2
        let spacing = tokens.number("s-2")
        // Shipping `.screenshot-editor-header-main` is a flex row, 12 pt padded
        // with a 12 pt gap: the Canvas toolbar, then the history actions 4 pt
        // apart (Undo and Redo above 1040 pt, the zoom group and Add images,
        // each 4 pt margined). When the row overflows, flexbox shrinks both
        // sides in proportion to their natural widths. Add images keeps its
        // width, so the zoom group gives up the history side's share through
        // its buttons and slider; the Canvas toolbar gives up its share through
        // the Background picker, then clips.
        // Explicit CGFloat types keep Xcode 26.6's type checker from timing
        // out on this arithmetic (and then resolving `-` to `Duration`).
        let addLabel: CGFloat = titleWidth(addImagesButton.title)
        let addWidth: CGFloat = 2 + 2 * pad + 16 + tokens.number("s-3") + addLabel
        let zoomButton: CGFloat = EditorChrome.metric("zoom_button")
        let sliderPad: CGFloat = tokens.number(layout.showHistory ? "s-4" : "s-3")
        let zoomNatural: CGFloat = 2 + 3 * zoomButton + layout.sliderWidth + layout.presetWidth
        let historyButtons: CGFloat = layout.showHistory ? 2 * (control + spacing) : 0
        let historyNatural: CGFloat = historyButtons + 3 * spacing + zoomNatural + addWidth
        let canvasNatural: CGFloat = canvasToolbarWidths().reduce(0, +) + 2 * 4 + 6 * 2
        let available: CGFloat = width - 3 * pad
        let overflow: CGFloat = max(0, canvasNatural + historyNatural - available)
        // Inside the zoom group, shrink is weighted by content boxes: a 30 pt
        // button less its 1 pt divider, the slider less its padding and divider.
        let sliderContent: CGFloat = layout.sliderWidth - 2 * sliderPad - 1
        let zoomShrinkable: CGFloat = 3 * (zoomButton - 1) + sliderContent
        let historyShare: CGFloat = overflow * historyNatural / (canvasNatural + historyNatural)
        let historyShrink: CGFloat = min(historyShare, zoomShrinkable)
        let buttonWidth: CGFloat = zoomButton - historyShrink * (zoomButton - 1) / zoomShrinkable
        let sliderWidth: CGFloat = layout.sliderWidth - historyShrink * sliderContent / zoomShrinkable
        let zoomWidth: CGFloat = zoomNatural - historyShrink
        addImagesButton.frame = NSRect(x: width - pad - addWidth, y: y,
                                       width: addWidth, height: control)
        zoomGroup.frame = NSRect(x: addImagesButton.frame.minX - 2 * spacing - zoomWidth, y: y,
                                 width: zoomWidth, height: control)
        var x: CGFloat = 1
        let inner = control - 2
        let zoomViews: [(NSView, CGFloat)] = [
            (fitButton as NSView, buttonWidth), (zoomOutButton! as NSView, buttonWidth),
            (zoomSlider as NSView, sliderWidth), (zoomInButton! as NSView, buttonWidth),
            (zoomPreset as NSView, layout.presetWidth),
        ]
        for (index, entry) in zoomViews.enumerated() {
            let (view, viewWidth) = entry
            // Every cell but the preset ends in its 1 pt `border-right` divider.
            let divided = index < zoomDividers.count
            let content = viewWidth - (divided ? 1 : 0)
            if view === zoomSlider {
                view.frame = NSRect(x: x + sliderPad, y: 1, width: content - 2 * sliderPad, height: inner)
            } else if view === zoomPreset {
                view.frame = NSRect(x: x, y: (control - 26) / 2, width: viewWidth, height: 26)
            } else {
                view.frame = NSRect(x: x, y: 1, width: content, height: inner)
            }
            if divided { zoomDividers[index].frame = NSRect(x: x + content, y: 1, width: 1, height: inner) }
            x += viewWidth
        }
        undoButton.isHidden = !layout.showHistory
        redoButton.isHidden = !layout.showHistory
        if layout.showHistory {
            redoButton.frame = NSRect(x: zoomGroup.frame.minX - 2 * spacing - control, y: y,
                                      width: control, height: control)
            undoButton.frame = NSRect(x: redoButton.frame.minX - spacing - control, y: y,
                                      width: control, height: control)
        }
        let canvasShrink: CGFloat = overflow - historyShrink
        layoutCanvasToolbar(width: canvasNatural - canvasShrink, y: y)
    }

    /// The natural widths of shipping's `.screenshot-canvas-toolbar` items: the
    /// Canvas label, W field, ×, H field, split, Trim edges and Background color.
    /// Trim and Background inherit the editor's 13 pt regular text
    /// (`.screenshot-editor button` outranks `.screenshot-canvas-tool`).
    private func canvasToolbarWidths() -> [CGFloat] {
        guard canvasToolbarLabels.count == 4 else { return [] }
        func width(_ text: String, _ font: NSFont) -> CGFloat {
            (text as NSString).size(withAttributes: [.font: font]).width
        }
        let small = NSFont.capturesUI(ofSize: tokens.number("text-xs"), weight: .medium)
        let tool = NSFont.capturesUI(ofSize: tokens.number("text-md"))
        let labels = canvasToolbarLabels.map(\.stringValue)
        let field = EditorChrome.metric("canvas_field"), gap = tokens.number("s-2")
        let toolPad = tokens.number("s-4"), iconGap = tokens.number("s-3")
        return [
            toolPad + width(labels[0], small) + iconGap,
            width(labels[1], small) + gap + field,
            width(labels[2], small),
            width(labels[3], small) + gap + field,
            1 + 2 * gap,
            2 + 2 * toolPad + 13 + iconGap + width(EditorChrome.text("header", "trim"), tool),
            2 + toolPad + 14 + iconGap + width(Self.backgroundTitle, tool) + iconGap + 11 + iconGap,
        ]
    }

    /// Shipping `.screenshot-canvas-toolbar`: a 1 pt border, 3 pt padding and
    /// 2 pt gaps. Every item keeps its natural width, so a narrower toolbar
    /// clips Background color like `overflow: hidden`.
    private func layoutCanvasToolbar(width: CGFloat, y: CGFloat) {
        let widths = canvasToolbarWidths()
        guard widths.count == 7, let trimButton, let backgroundButton else { return }
        let height = EditorChrome.metric("header_control")
        canvasToolbar.frame = NSRect(x: tokens.number("s-5"), y: y, width: max(0, width), height: height)
        let labels = canvasToolbarLabels
        let gap = tokens.number("s-2"), toolPad = tokens.number("s-4")
        // A label field draws its text 2 pt inside its frame.
        func place(_ label: NSTextField, at x: CGFloat, width: CGFloat) {
            label.frame = NSRect(x: x - 2, y: (height - 16) / 2, width: width + 4, height: 16)
        }
        var x: CGFloat = 4
        place(labels[0], at: x + toolPad, width: widths[0] - toolPad - tokens.number("s-3"))
        x += widths[0] + 2
        for (axis, field) in [canvasWidth, canvasHeight].enumerated() {
            let letter = labels[axis == 0 ? 1 : 3]
            let letterWidth = widths[axis == 0 ? 1 : 3] - gap - EditorChrome.metric("canvas_field")
            place(letter, at: x, width: letterWidth)
            field.frame = NSRect(x: x + letterWidth + gap, y: (height - 28) / 2,
                                 width: EditorChrome.metric("canvas_field"), height: 28)
            x += widths[axis == 0 ? 1 : 3] + 2
            if axis == 0 {
                place(labels[2], at: x, width: widths[2])
                x += widths[2] + 2
            }
        }
        canvasSplit.frame = NSRect(x: x + gap, y: (height - 16) / 2, width: 1, height: 16)
        x += widths[4] + 2
        trimButton.frame = NSRect(x: x, y: (height - 28) / 2, width: widths[5], height: 28)
        x += widths[5] + 2
        backgroundButton.frame = NSRect(x: x, y: (height - 28) / 2, width: widths[6], height: 28)
        backgroundCard.frame.origin = NSPoint(
            x: min(canvasToolbar.frame.minX + backgroundButton.frame.minX,
                   max(0, root.bounds.width - backgroundCard.frame.width - 8)),
            y: chromeTop + tokens.number("s-3"))
    }

    static let backgroundTitle = "Background color"

    /// Shipping `.screenshot-save-row` tracks at a window width.
    struct ExportRowLayout: Equatable {
        /// Wider than shipping's 1040 px breakpoint: the status is a column
        /// between Copy and the actions, not a row below them.
        var wide: Bool
        var disclosure: CGFloat
        var filename: CGFloat
        /// The status column (wide) or the full-width status row.
        var status: CGFloat
    }

    /// CSS grid sizing for the save row: `minmax(178px, 210px) minmax(240px,
    /// 390px) auto minmax(120px, 1fr) auto` with 12 pt gaps when wide, else
    /// `minmax(170px, 200px) minmax(230px, 1fr) auto auto` with 8 pt gaps.
    /// `secondary` and `actions` are the auto columns' content widths.
    static func exportRow(width: CGFloat, secondary: CGFloat, actions: CGFloat) -> ExportRowLayout {
        let inner = max(0, width - 2 * 12)
        if width > 1040 {
            var free = inner - 4 * 12 - secondary - actions - (178 + 240 + 120)
            var filename: CGFloat = 240
            if free < 0 { filename = max(120, filename + free); free = 0 }
            // Grid's maximize step shares free space equally between the
            // bounded tracks until each reaches its limit; the 1fr status
            // column takes what is left.
            let disclosureGrowth = min(free / 2, 32)
            let filenameGrowth = min(free - disclosureGrowth, 150)
            return ExportRowLayout(wide: true, disclosure: 178 + disclosureGrowth,
                                   filename: filename + filenameGrowth,
                                   status: 120 + free - disclosureGrowth - filenameGrowth)
        }
        let rest = max(0, inner - 3 * 8 - secondary - actions)
        var disclosure = min(200, max(170, rest - 230))
        // Below shipping's 860 pt minimum the filename keeps a usable width.
        if rest - disclosure < 120 { disclosure = max(144, rest - 120) }
        return ExportRowLayout(wide: false, disclosure: disclosure, filename: max(0, rest - disclosure),
                               status: inner)
    }

    private func exportTextWidth(_ text: String, size: String, weight: NSFont.Weight) -> CGFloat {
        ceil((text as NSString).size(withAttributes:
            [.font: NSFont.capturesUI(ofSize: tokens.number(size), weight: weight)]).width)
    }

    /// Shipping `.screenshot-export-secondary` / `-actions` buttons: 12 pt
    /// side padding, a 14 pt icon and a 6 pt gap inside a 1 pt border.
    private func exportButtonWidth(_ titles: [String], icon: Bool, minimum: CGFloat,
                                   weight: NSFont.Weight = .medium) -> CGFloat {
        let text = titles.map { exportTextWidth($0, size: "text-sm", weight: weight) }.max() ?? 0
        return max(minimum, 2 + 2 * tokens.number("s-5") + (icon ? 14 + tokens.number("s-3") : 0) + text)
    }

    /// Widths of the auto columns: [Show in Folder] Copy image, and
    /// [Save as new file] Save.
    private var exportAutoWidths: (secondary: CGFloat, actions: CGFloat, copy: CGFloat, save: CGFloat,
                                   reveal: CGFloat) {
        let gap = tokens.number("s-3")
        let copy = exportButtonWidth(["Copy image", "Copied"], icon: true, minimum: 86)
        let reveal = exportButtonWidth(["Show in Folder"], icon: false, minimum: 86)
        let save = exportButtonWidth([exportSaveButton?.title ?? "Save"], icon: true, minimum: 106,
                                     weight: .semibold)
        let secondary = copy + (showInFolderButton?.isHidden == false ? reveal + gap : 0)
        let actions = save + (saveAsNewSwitch.isHidden ? 0 : saveAsNewSwitch.preferredWidth + tokens.number("s-2") + gap)
        return (secondary, actions, copy, save, reveal)
    }

    /// One 11 pt status line at shipping's 1.35 line height.
    private static let exportStatusLine: CGFloat = 15
    /// A narrow footer's two-line failure: tighter lines fit the 32 pt
    /// between the footer's top edge and Copy image and Save.
    private static let exportCompactStatusLine: CGFloat = 13

    private func exportStatusParagraph(alignment: NSTextAlignment,
                                       line: CGFloat = ScreenshotEditorController.exportStatusLine)
        -> NSParagraphStyle {
        let style = NSMutableParagraphStyle()
        style.minimumLineHeight = line; style.maximumLineHeight = line
        style.alignment = alignment; style.lineBreakMode = .byWordWrapping
        return style
    }

    private func exportStatusTextHeight(_ text: String, width: CGFloat, weight: NSFont.Weight,
                                        maximumLines: Int,
                                        line: CGFloat = ScreenshotEditorController.exportStatusLine) -> CGFloat {
        guard !text.isEmpty, width > 0 else { return line }
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-xs"), weight: weight),
            .paragraphStyle: exportStatusParagraph(alignment: .left, line: line),
        ]
        let bounds = (text as NSString).boundingRect(with: NSSize(width: width, height: .greatestFiniteMagnitude),
            options: [.usesLineFragmentOrigin], attributes: attributes)
        let lines = max(1, min(maximumLines, Int((bounds.height / line).rounded(.up))))
        return CGFloat(lines) * line
    }

    /// The save row's height and its status block: the notice line (17 pt;
    /// up to two lines for a failure), a 2 pt gap and the warning hint, which
    /// a failure replaces. The routine "Save writes…" copy only rides on
    /// Save's tooltip. At 1040 pt and narrower the notice takes one line in
    /// the free space above Copy image and Save, so only a warning adds a row
    /// and a notice never moves the canvas under the pointer.
    private func exportRowMetrics() -> (height: CGFloat, status: CGFloat, notice: CGFloat, hint: CGFloat,
                                        layout: ExportRowLayout) {
        let auto = exportAutoWidths
        let layout = Self.exportRow(width: root.bounds.width, secondary: auto.secondary, actions: auto.actions)
        let failed = exportStatusIsError
        let notice = failed
            ? 2 + exportStatusTextHeight(exportStatus.stringValue, width: layout.status, weight: .medium,
                                         maximumLines: 2)
            : 2 + Self.exportStatusLine
        let warns = !exportHint.stringValue.isEmpty
        let hint = warns ? exportStatusTextHeight(exportHint.stringValue, width: layout.status,
                                                  weight: .regular, maximumLines: 6) : 0
        // A failure hides a warning but keeps its room, so an error never
        // moves the canvas under the pointer.
        let content = max(notice, warns ? 2 + Self.exportStatusLine + 2 + hint : 0)
        let field: CGFloat = 60 // 20 pt heading, 4 pt gap, 36 pt filename box.
        if layout.wide {
            let status = max(tokens.number("h-lg"), content)
            return (max(field, status), status, notice, hint, layout)
        }
        guard warns else { return (field, 0, notice, hint, layout) }
        let status = max(20, 2 + hint)
        return (field + tokens.number("s-4") + status, status, notice, hint, layout)
    }

    private var exportStatusIsError = false

    private func updateExportLayout() {
        // Estimates and worker receipts only need the footer. Reflow the canvas
        // when the visible settings change height, without closing a layer menu
        // or cancelling a gesture on every status update.
        if exportBar.frame.height != exportBarHeight { layoutEditor() }
        else { layoutExportBar() }
    }

    private func layoutExportBar() {
        guard exportDisclosure != nil else { return }
        let width = root.bounds.width
        let height = exportBarHeight
        exportBar.frame = NSRect(x: 0, y: root.bounds.height - height, width: width, height: height)
        exportBarRule.frame = NSRect(x: 0, y: 0, width: width, height: 1)
        let inset = tokens.number("s-5"), padding = tokens.number("s-4")
        exportSettingsPanel.isHidden = !exportSettingsOpen
        exportSettingsPanel.frame = NSRect(x: inset, y: 1 + padding, width: width - 2 * inset,
                                           height: exportSettingsHeight)
        layoutExportSettings()
        let metrics = exportRowMetrics(), row = metrics.layout
        let auto = exportAutoWidths
        let gap: CGFloat = row.wide ? 12 : 8
        let top = 1 + padding + (exportSettingsOpen ? exportSettingsHeight + padding : 0)
        // Grid `align-items: end`: every control sits on the field row's bottom.
        let bottom = top + (row.wide ? metrics.height : 60)
        let controlHeight = tokens.number("h-lg")
        let controlY = bottom - controlHeight

        // `.screenshot-export-disclosure`: 44 pt, label over the mono summary.
        exportDisclosure.frame = NSRect(x: inset, y: bottom - 44, width: row.disclosure, height: 44)
        let textX = 1 + tokens.number("s-5")
        let textWidth = max(0, row.disclosure - textX - 15 - tokens.number("s-4") - 1 - tokens.number("s-4"))
        exportDisclosureTitle.frame = NSRect(x: textX, y: 5, width: textWidth, height: 16)
        exportSummary.frame = NSRect(x: textX, y: 24, width: textWidth, height: 16)
        exportChevron.frame = NSRect(x: row.disclosure - 1 - tokens.number("s-4") - 15, y: 14.5,
                                     width: 15, height: 15)

        // `.recording-filename`: the heading (Filename, then the right-aligned
        // Saving to · path · Change… group) over the joined filename box.
        let fieldX = exportDisclosure.frame.maxX + gap
        exportFilenameBox.frame = NSRect(x: fieldX, y: controlY, width: row.filename, height: controlHeight)
        let formatWidth = max(62, tokens.number("s-4") + exportTextWidth(outputFormat.titleOfSelectedItem ?? "",
            size: "text-sm", weight: .regular) + tokens.number("s-2") + 14 + tokens.number("s-3"))
        outputFormat.frame = NSRect(x: row.filename - 1 - formatWidth, y: 1, width: formatWidth,
                                    height: controlHeight - 2)
        outputFilename.frame = NSRect(x: 1, y: 1, width: max(0, outputFormat.frame.minX - 1),
                                      height: controlHeight - 2)
        let headingY = controlY - tokens.number("s-2") - 20
        let captionWidth = exportTextWidth("Filename", size: "text-xs", weight: .medium) + 4
        let small = tokens.number("s-2")
        let changeWidth = 4 + 2 * small + exportTextWidth("Change…", size: "text-2xs", weight: .medium)
        let fieldRight = fieldX + row.filename
        changeOutputDirectoryButton.frame = NSRect(x: fieldRight - changeWidth, y: headingY,
                                                   width: changeWidth, height: 20)
        // Align Filename, Saving to, folder path, and Change… to the exact
        // baseline of the 20pt Change… button so mixed UI/mono fonts line up.
        let buttonFont = NSFont.capturesUI(ofSize: tokens.number("text-2xs"), weight: .medium)
        let buttonLineH = ceil(("Change…" as NSString).size(withAttributes: [.font: buttonFont]).height)
        let baselineY = headingY + (20 - buttonLineH) / 2 + buttonFont.ascender
        let alignToBaseline: (NSTextField, CGFloat, CGFloat) -> NSRect = { label, x, w in
            let font = label.font ?? buttonFont
            let h = ceil(("Ag" as NSString).size(withAttributes: [.font: font]).height)
            return NSRect(x: x, y: (baselineY - font.ascender).rounded(), width: w, height: h)
        }
        exportFilenameCaption.frame = alignToBaseline(exportFilenameCaption, fieldX, captionWidth)
        let savingWidth = exportTextWidth("Saving to", size: "text-2xs", weight: .medium) + 4
        let groupLeft = exportFilenameCaption.frame.maxX + tokens.number("s-4")
        let pathRoom = changeOutputDirectoryButton.frame.minX - small - (groupLeft + savingWidth + small)
        let pathText = ceil((outputLocation.stringValue as NSString).size(withAttributes:
            [.font: outputLocation.font as Any]).width) + 4
        // The whole folder when it fits (shipping capped it at 170 pt, which
        // hid where files go); a long path keeps both ends.
        let pathWidth = max(24, min(pathText, pathRoom))
        outputLocation.frame = alignToBaseline(
            outputLocation,
            changeOutputDirectoryButton.frame.minX - small - pathWidth,
            pathWidth
        )
        exportSavingToCaption.frame = alignToBaseline(
            exportSavingToCaption,
            outputLocation.frame.minX - small - savingWidth,
            savingWidth
        )

        // `.screenshot-export-secondary`: [Show in Folder] Copy image.
        let copyX = exportFilenameBox.frame.maxX + gap + auto.secondary - auto.copy
        copyImageButton.frame = NSRect(x: copyX, y: controlY, width: auto.copy, height: controlHeight)
        showInFolderButton.frame = NSRect(x: copyX - tokens.number("s-3") - auto.reveal, y: controlY,
                                          width: auto.reveal, height: controlHeight)

        // `.screenshot-export-actions`: [Save as new file |] Save.
        exportSaveButton.frame = NSRect(x: width - inset - auto.save, y: controlY, width: auto.save,
                                        height: controlHeight)
        saveAsNewSwitch.frame = NSRect(x: exportSaveButton.frame.minX - tokens.number("s-3") - small
                                           - saveAsNewSwitch.preferredWidth,
                                       y: controlY, width: saveAsNewSwitch.preferredWidth, height: controlHeight)

        // `.screenshot-export-status`: the notice over the hint, centred in a
        // 36 pt column right-aligned before the actions, or a left-aligned
        // full-width row below the field row at 1040 pt and narrower.
        // Narrower, the notice sits over Copy image and Save: one line, or two
        // tighter lines for a failure, truncated past that (its tooltip keeps
        // the full text). A warning gets its own left-aligned row below the
        // field row.
        let hintAlignment: NSTextAlignment = row.wide ? .right : .left
        let slotX = exportFilenameBox.frame.maxX + gap
        let slotWidth = max(0, width - inset - slotX)
        // The label draws its text 2 pt in from each side.
        let compactHeight = !row.wide && exportStatusIsError
            ? exportStatusTextHeight(exportStatus.stringValue, width: slotWidth - 4, weight: .medium,
                                     maximumLines: 2, line: Self.exportCompactStatusLine)
            : 0
        let wraps = compactHeight > Self.exportCompactStatusLine
        // The text's own paragraph style decides its alignment and line height,
        // so restyle it when the row switches between the wide column and the
        // full-width row, or a narrow failure starts or stops wrapping.
        let statusStyle = exportStatusParagraph(alignment: .right,
                                                line: wraps ? Self.exportCompactStatusLine : Self.exportStatusLine)
        for (label, style) in [(exportStatus, statusStyle), (exportHint, exportStatusParagraph(alignment: hintAlignment))] {
            label.alignment = style.alignment
            let text = NSMutableAttributedString(attributedString: label.attributedStringValue)
            guard text.length > 0,
                  text.attribute(.paragraphStyle, at: 0, effectiveRange: nil) as? NSParagraphStyle != style
            else { continue }
            text.addAttribute(.paragraphStyle, value: style, range: NSRange(location: 0, length: text.length))
            label.attributedStringValue = text
        }
        exportStatus.maximumNumberOfLines = row.wide ? 0 : wraps ? 2 : 1
        if row.wide {
            let statusX = copyImageButton.frame.maxX + gap
            let content = metrics.notice + (exportHint.isHidden ? 0 : 2 + metrics.hint)
            let statusTop = bottom - metrics.status + (metrics.status - content) / 2
            exportStatus.frame = NSRect(x: statusX, y: statusTop + 1, width: row.status,
                                        height: metrics.notice - 2)
            exportHint.frame = NSRect(x: statusX, y: statusTop + metrics.notice + 2, width: row.status,
                                      height: metrics.hint)
        } else if wraps {
            // Centred between the footer's top edge (or the open settings
            // panel) and the buttons.
            exportStatus.frame = NSRect(x: slotX, y: (top - padding + controlY - compactHeight) / 2,
                                        width: slotWidth, height: compactHeight)
        } else {
            exportStatus.frame = NSRect(x: slotX, y: headingY + 2, width: slotWidth,
                                        height: Self.exportStatusLine + 1)
        }
        if !row.wide {
            exportHint.frame = NSRect(x: inset, y: top + 60 + padding + 2, width: row.status,
                                      height: metrics.hint)
        }
    }

    /// The same row plan sizes the card and places its visible controls.
    private func exportSettingsLayout() -> [(key: String, x: CGFloat, row: CGFloat)] {
        let compress = outputQuality?.indexOfSelectedItem == 1
        let visible: [String] = ["size"]
            + (outputSizeMode?.indexOfSelectedItem == 3 ? ["custom"] : [])
            + ["quality"]
            + (compress ? ["preset"] : [])
            + (outputQuality?.indexOfSelectedItem == 2 ? ["maximum"] : [])
            + ["estimate"]
            + (outputQuality?.indexOfSelectedItem != 0 && comparisonDismissed ? ["comparison"] : [])
        let available = root.bounds.width - 2 * tokens.number("s-5") - 24
        var x: CGFloat = 12, row: CGFloat = 0
        var result: [(key: String, x: CGFloat, row: CGFloat)] = []
        for key in visible {
            guard let group = exportGroups[key] else { continue }
            if x > 12 && x + group.width > 12 + available { x = 12; row += 1 }
            result.append((key, x, row))
            x += group.width + 16
        }
        return result
    }

    private func layoutExportSettings() {
        let layout = exportSettingsLayout()
        for (key, group) in exportGroups {
            let shown = layout.contains { $0.key == key }
            group.caption.isHidden = !shown
            group.views.forEach { $0.0.isHidden = !shown }
        }
        for (key, x, row) in layout {
            guard let group = exportGroups[key] else { continue }
            let captionY = 8 + row * 52
            group.caption.frame = NSRect(x: x, y: captionY, width: group.width, height: 16)
            for (view, offset, viewWidth) in group.views {
                let labelLike = (view as? NSTextField).map { !$0.isEditable } ?? false
                view.frame = NSRect(x: x + offset, y: captionY + (labelLike ? 24 : 18),
                                    width: viewWidth, height: labelLike ? 18 : 28)
            }
        }
    }

    private func build() {
        // The window title names the editor; like shipping, the chrome does not repeat it.
        buildHeader()
        buildToolRail()
        let previewPanel = Surface(frame: NSRect(x: 24 + tokens.number("s-12"), y: 90,
                                                width: 640 - tokens.number("s-12"), height: 550))
        previewPanel.wantsLayer = true
        previewPanel.layer?.masksToBounds = true
        previewPanel.autoresizingMask = [.width, .height]
        root.addSubview(previewPanel)
        viewportBounds = previewPanel.bounds.insetBy(dx: 18, dy: 18)
        viewportInput.frame = viewportBounds
        viewportInput.autoresizingMask = [.width, .height]
        viewportInput.wantsLayer = true
        viewportInput.layer?.masksToBounds = true
        viewportInput.setAccessibilityLabel("Screenshot viewport")
        previewPanel.addSubview(viewportInput)
        preview.frame = viewportInput.bounds
        preview.imageScaling = .scaleAxesIndependently
        preview.setAccessibilityLabel("Edited screenshot preview")
        preview.imageChanged = { [weak self] image in self?.canvasShown(image) }
        canvasSurface.wantsLayer = true
        viewportInput.addSubview(canvasSurface)
        viewportInput.addSubview(preview)
        // The draw, selection, crop and trim overlays each span the viewport
        // and draw only strokes and chrome. Flattened into one transparent
        // layer they share a single backing store instead of four
        // viewport-sized IOSurfaces; frames, order and hit testing are unchanged.
        overlayHost.frame = viewportInput.bounds
        overlayHost.autoresizingMask = [.width, .height]
        overlayHost.wantsLayer = true
        overlayHost.canDrawSubviewsIntoLayer = true
        // Clip like the viewport the overlays used to sit in directly.
        overlayHost.layer?.masksToBounds = true
        viewportInput.addSubview(overlayHost)
        drawOverlay.frame = overlayHost.bounds
        drawOverlay.autoresizingMask = [.width, .height]
        drawOverlay.setAccessibilityLabel("Screenshot drawing canvas")
        drawOverlay.onBegin = { [weak self] in
            guard let self, self.toolShowsTransformChrome else { return }
            self.selectCanvasLayer(nil)
        }
        drawOverlay.onComplete = { [weak self] shape, start, end, points in
            self?.createDrawing(shape: shape, start: start, end: end, points: points)
        }
        drawOverlay.onPreview = { [weak self] shape, start, end, points in
            guard let self, !self.state.busy else { return }
            self.drawingPreviewPending = self.drawingRequest(shape: shape, start: start, end: end,
                                                            points: points, reportErrors: false)
            if self.drawingPreviewPending == nil { self.cancelDrawingPreview() }
            else { self.drainDrawingPreview() }
        }
        drawOverlay.onPreviewCancel = { [weak self] in
            guard let self, self.selectionOverlay.startPoint == nil else { return }
            self.cancelDrawingPreview()
        }
        drawOverlay.onWand = { [weak self] point in self?.removeImageBackground(at: point) }
        drawOverlay.onHover = { [weak self] point in self?.wandHover(point) }
        drawOverlay.brushOverImage = { [weak self] point in
            NativeBrushRing.overImage(self?.state.snapshot?.layers ?? [], at: point)
        }
        drawOverlay.onBackgroundBrush = { [weak self] mode, points in
            self?.paintImageBackground(mode: mode, points: points)
        }
        overlayHost.addSubview(drawOverlay)
        selectionOverlay.frame = preview.frame
        selectionOverlay.autoresizingMask = [.width, .height]
        selectionOverlay.setAccessibilityLabel("Screenshot layer selection canvas")
        // Help, not a tooltip: a hover tooltip covered the canvas and its Expand canvas action.
        selectionOverlay.setAccessibilityHelp("Drag a layer to move, its border to resize, or its round grip to rotate. Corner resize keeps aspect ratio; hold Shift to resize freely or snap rotation. Escape cancels.")
        selectionOverlay.hitTestLayer = { [weak self] point, tolerance in
            guard let self, let snapshot = self.state.snapshot else { return nil }
            let json = snapshot.documentJSON
            let margin = CGFloat(max(tolerance * 10 / 8, 12) + 16)
            if self.sectionControl.selectedSegment == Section.draw {
                guard let id = self.selectedLayerID else { return nil }
                if let outline = snapshot.layers.first(where: { $0.id == id })?.selectionOutline,
                   !outline.isEmpty,
                   !Self.outlinePointsContain(outline, point: point, margin: margin) {
                    return nil
                }
                guard try NativeEditorCanvas.shapeBodyHit(documentJSON: json, layerID: id,
                          shape: self.drawShape.rawValue, point: point, radius: tolerance * 10 / 8) else { return nil }
                return id
            }
            let anyCandidate = snapshot.layers.contains { layer in
                guard layer.visible, !layer.locked else { return false }
                guard let outline = layer.selectionOutline, !outline.isEmpty else { return true }
                return Self.outlinePointsContain(outline, point: point, margin: margin)
            }
            guard anyCandidate else { return nil }
            return try NativeEditorHitTesting.hit(documentJSON: json, textBoundsJSON: snapshot.textBoundsJSON,
                                                 point: point, tolerance: tolerance)
        }
        selectionOverlay.outlineForLayer = { [weak self] id in
            self?.state.snapshot?.layers.first(where: { $0.id == id })?.selectionOutline
        }
        selectionOverlay.isTextLayer = { [weak self] id in
            self?.state.snapshot?.layers.first(where: { $0.id == id })?.kind == .text
        }
        selectionOverlay.onSelect = { [weak self] id in self?.selectCanvasLayer(id) }
        selectionOverlay.onMove = { [weak self] id, dx, dy, scale in
            self?.moveCanvasLayer(id, dx: dx, dy: dy, displayScale: scale)
        }
        selectionOverlay.onRotate = { [weak self] id, radians in self?.rotateCanvasLayer(id, radians: radians) }
        selectionOverlay.onResize = { [weak self] id, handle, current, scale, lockAspect in
            self?.resizeCanvasLayer(id, handle: handle, current: current,
                                    displayScale: scale, lockAspect: lockAspect)
        }
        selectionOverlay.onPreview = { [weak self] id, edit in
            self?.textQuickBar.isHidden = true // Out of the way while dragging.
            self?.layerQuickBar.isHidden = true
            guard let self, !self.state.busy,
                  let layer = self.state.snapshot?.layers.first(where: { $0.id == id }),
                  layer.visible, !layer.locked else { return }
            self.drawingPreviewPending = ["operation": "layer", "id": id, "edit": edit]
            self.drainDrawingPreview()
        }
        selectionOverlay.onPreviewCancel = { [weak self] in
            guard let self else { return }
            DispatchQueue.main.async { [weak self] in self?.updateTextQuickBar() }
            guard self.drawOverlay.startPoint == nil else { return }
            self.cancelDrawingPreview()
        }
        selectionOverlay.onDoubleClick = { [weak self] point, tolerance in
            guard let self else { return false }
            if self.curveDoubleClick(at: point, radius: tolerance * 10 / 8) { return true }
            guard self.sectionControl.selectedSegment == Section.layers else { return false }
            return self.beginExistingTextInput(at: point, tolerance: tolerance)
        }
        selectionOverlay.curveHitTest = { [weak self] id, point, radius in
            guard let json = self?.state.snapshot?.documentJSON else { return nil }
            return try? NativeEditorCanvas.curveHit(documentJSON: json, layerID: id, point: point, radius: radius)
        }
        selectionOverlay.curvePreviewer = { [weak self] id, handle, point in
            guard let json = self?.state.snapshot?.documentJSON else { return nil }
            return try? NativeEditorCanvas.curvePreview(documentJSON: json, layerID: id, handle: handle, point: point)
        }
        selectionOverlay.onCurve = { [weak self] id, edit in self?.curveCanvasLayer(id, edit: edit) }
        selectionOverlay.hoverHintProvider = { [weak self] point, radius in
            self?.curveHoverHint(at: point, radius: radius)
        }
        expandCanvasButton = CaptureButton(NativeEditorCanvas.expandCanvas,
                                           frame: NSRect(x: 0, y: 0, width: 118, height: 28),
                                           tokens: tokens) { [weak self] in self?.expandSelectedCanvas() }
        expandCanvasButton.primary = true
        expandCanvasButton.setAccessibilityLabel(NativeEditorCanvas.expandCanvas)
        expandCanvasButton.toolTip = NativeEditorCanvas.expandTooltip
        selectionOverlay.expandButton = expandCanvasButton
        selectionOverlay.onError = { [weak self] error in self?.showError("Layer interaction failed: \(error.localizedDescription)") }
        overlayHost.addSubview(selectionOverlay)
        cropOverlay.frame = overlayHost.bounds
        cropOverlay.autoresizingMask = [.width, .height]
        cropOverlay.setAccessibilityLabel("Screenshot crop canvas")
        cropOverlay.toolTip = "Drag to choose a crop. Hold Shift to lock the ratio. Escape cancels; Apply crop commits."
        cropOverlay.onChange = { [weak self] rect in self?.stageCropSelection(rect) }
        cropOverlay.onCancel = { [weak self] in self?.clearCropSelection() }
        overlayHost.addSubview(cropOverlay)
        trimPreviewView.frame = overlayHost.bounds
        trimPreviewView.autoresizingMask = [.width, .height]
        trimPreviewView.imageRect = { [weak self] in self?.presentedImageRect ?? .zero }
        overlayHost.addSubview(trimPreviewView)
        // Above the canvas overlays: only its handle, bottom strip and Hide
        // take the pointer; every other press reaches the canvas below.
        compareView = CompressionCompareView(tokens: tokens)
        compareView.frame = viewportInput.bounds
        compareView.autoresizingMask = [.width, .height]
        compareView.isHidden = true
        compareView.onDismiss = { [weak self] in self?.dismissComparison() }
        viewportInput.addSubview(compareView)
        dropGuideView.frame = viewportInput.bounds
        dropGuideView.autoresizingMask = [.width, .height]
        dropGuideView.isHidden = true
        dropGuideView.imageRect = { [weak self] in self?.presentedImageRect ?? .zero }
        viewportInput.addSubview(dropGuideView)
        let inlineFrame = EditorInlineTextFrame(tokens: tokens)
        inlineFrame.isHidden = true
        inlineTextEditor.isRichText = false
        inlineTextEditor.drawsBackground = false
        inlineTextEditor.isHorizontallyResizable = false
        inlineTextEditor.isVerticallyResizable = false
        inlineTextEditor.allowsUndo = true
        inlineTextEditor.delegate = self
        inlineTextEditor.textContainerInset = .zero
        inlineTextEditor.textContainer?.lineFragmentPadding = 0
        inlineTextEditor.textContainer?.widthTracksTextView = false
        inlineTextEditor.focusRingType = .none
        inlineTextEditor.setAccessibilityLabel(EditorInspectorCopy.textFormat("inline_label"))
        // Shipping: Escape and clicking away commit; Return inserts a line.
        inlineTextEditor.onEscape = { [weak self] in self?.finishInlineTextInput(commit: true) }
        inlineTextEditor.onBlur = { [weak self] in self?.finishInlineTextInput(commit: true) }
        inlineFrame.addSubview(inlineTextEditor)
        viewportInput.addSubview(inlineFrame)
        inlineTextFrame = inlineFrame
        buildTextQuickBar()
        for view in [viewportInput, drawOverlay, selectionOverlay, cropOverlay] { configureViewportGestures(view) }
        drawOverlay.imageRect = { [weak self] in self?.presentedImageRect ?? .zero }
        selectionOverlay.imageRect = { [weak self] in self?.presentedImageRect ?? .zero }
        cropOverlay.imageRect = { [weak self] in self?.presentedImageRect ?? .zero }
        // Shipping `.screenshot-canvas-recenter`: fixed glass, shown only while
        // free pan leaves the canvas mostly off screen.
        recenterButton = CaptureButton(EditorChrome.text("header", "recenter"),
            frame: NSRect(x: 0, y: 0, width: 96, height: tokens.number("h-sm")), tokens: tokens, glass: true) {
            [weak self] in self?.recenterViewport()
        }
        recenterButton.textSize = tokens.number("text-sm")
        recenterButton.cornerRadius = tokens.number("h-sm") / 2
        recenterButton.isHidden = true
        previewPanel.addSubview(recenterButton)

        sectionControl = NSSegmentedControl(labels: ["Geometry", "Layers", "Draw"], trackingMode: .selectOne,
                                            target: self, action: #selector(changeSection))
        sectionControl.frame = NSRect(x: 688, y: 24, width: Self.panelWidth, height: 28)
        sectionControl.autoresizingMask = [.minXMargin]
        sectionControl.selectedSegment = Section.layers
        sectionControl.setAccessibilityLabel("Editor section")
        // Shipping has no section tabs: the rail's tool chooses the inspector.
        // The hidden control keeps the section state and its action.
        sectionControl.isHidden = true
        root.addSubview(sectionControl)

        // Shipping sidebar: Layers always sits above the tool's Properties.
        layersPanel.frame = NSRect(x: 688, y: 66, width: Self.panelWidth, height: 188)
        geometryPanel.frame = NSRect(x: 688, y: 254, width: Self.panelWidth, height: 346)
        layerPropertiesPanel.frame = geometryPanel.frame; layerPropertiesPanel.isHidden = true
        drawPanel.frame = geometryPanel.frame; drawPanel.isHidden = true
        geometryPanel.setAccessibilityLabel("Geometry controls")
        layersPanel.setAccessibilityLabel("Layer controls")
        layerPropertiesPanel.setAccessibilityLabel("Layer properties")
        drawPanel.setAccessibilityLabel("Drawing controls")
        // layoutEditor() places the inspector above the export bar.
        root.addSubview(geometryPanel); root.addSubview(layersPanel)
        root.addSubview(layerPropertiesPanel); root.addSubview(drawPanel)

        let geometryScroll = NSScrollView(frame: geometryPanel.bounds)
        geometryScroll.autoresizingMask = [.width, .height]
        geometryScroll.hasVerticalScroller = true; geometryScroll.drawsBackground = false
        geometryScroll.useTokenScrollers(tokens)
        geometryContent.frame = NSRect(x: 0, y: 0, width: Self.contentWidth, height: 256)
        geometryScroll.documentView = geometryContent
        geometryPanel.addSubview(geometryScroll)

        let width = Self.contentWidth
        let cropHeading = panelLabel("Crop", frame: NSRect(x: 0, y: 0, width: width, height: 24),
                   size: 16, weight: .semibold, parent: geometryContent)
        // Shipping "Aspect ratio": the label over a token select.
        panelFieldLabel("Aspect ratio", x: 0, y: 36, parent: geometryContent)
        cropAspect.tokens = tokens
        cropAspect.frame = NSRect(x: 0, y: 58, width: width, height: 32)
        cropAspect.setAccessibilityLabel("Crop aspect")
        for (name, ratio) in [("Free", 0.0), ("1 : 1", 1.0), ("4 : 3", 4.0 / 3),
                              ("3 : 2", 3.0 / 2), ("16 : 9", 16.0 / 9)] {
            cropAspect.addItem(withTitle: name); cropAspect.lastItem?.representedObject = ratio
        }
        cropAspect.target = self; cropAspect.action = #selector(changeCropAspect)
        geometryContent.addSubview(cropAspect)
        // With a dragged selection: read-only Width/Height, then Clear and
        // Apply crop (`.screenshot-property-actions`, two columns `--s-3` apart).
        let pair = Self.pairWidth, second = Self.pairX
        cropSizeLabels = [panelFieldLabel("Width", x: 0, y: 102, parent: geometryContent),
                          panelFieldLabel("Height", x: second, y: 102, parent: geometryContent)]
        configure(cropWidth, frame: NSRect(x: 0, y: 124, width: pair, height: 30), label: "Crop width",
                  parent: geometryContent)
        configure(cropHeight, frame: NSRect(x: second, y: 124, width: pair, height: 30), label: "Crop height",
                  parent: geometryContent)
        for field in [cropWidth, cropHeight] {
            field.isEditable = false; field.isSelectable = true; field.alignment = .left
        }
        let actionWidth = (width - tokens.number("s-3")) / 2
        clearCropButton = button("Clear", frame: NSRect(x: 0, y: 166, width: actionWidth, height: 32),
                                 parent: geometryContent) { [weak self] in self?.clearCropSelection() }
        applyCropButton = button("Apply crop", frame: NSRect(x: actionWidth + tokens.number("s-3"), y: 166,
                                                             width: actionWidth, height: 32),
                                 parent: geometryContent) {
            [weak self] in self?.applyCrop()
        }
        cropHint = panelLabel("Hold Shift while dragging to keep this aspect ratio.",
                              frame: NSRect(x: 0, y: 210, width: width, height: 34),
                              size: tokens.number("text-sm"), muted: true, parent: geometryContent)
        // Without one, shipping's drag hint.
        cropDragHint = panelLabel("Drag over the area you want to keep. Start from outside the canvas "
                                  + "to crop to an edge. Hold Shift to lock the current aspect ratio.",
                                  frame: NSRect(x: 0, y: 102, width: width, height: 54),
                                  size: tokens.number("text-sm"), muted: true, parent: geometryContent)
        // Shipping `.screenshot-property-actions button.primary.cta-pulse`.
        applyCropButton.primary = true
        applyCropButton.toolTip = "Apply crop (Return)"
        applyCropHalo.surround(applyCropButton)
        geometryContent.addSubview(applyCropHalo, positioned: .below, relativeTo: applyCropButton)
        publishCropControls()
        pinPropertiesHeading(cropHeading, in: geometryPanel, scroll: geometryScroll, height: 24)

        buildLayersPanel()
        buildDrawPanel()

        buildExportBar()
        // Floating chrome stays above the canvas, inspector and export bar.
        root.addSubview(backgroundCard)
        root.addSubview(layerMenuCard)
        root.addSubview(railTip)
        if let shapeFlyout { root.addSubview(shapeFlyout) }
        fields = [canvasWidth, canvasHeight]
        layoutEditor()
        installKeyViewLoop()
    }

    /// Tab follows the shipping DOM order: header, tool rail, canvas and
    /// inspector in build order, then the export footer like
    /// `.screenshot-export-bar` (open settings, disclosure, save location,
    /// filename, format, Show in Folder, Copy image, Save as new, Save). The
    /// active section's canvas starts focused, as `focusActiveCanvas` does.
    private func installKeyViewLoop() {
        let exportControls: [NSView?] = [
            exportSettingsPanel, exportDisclosure, changeOutputDirectoryButton, outputFilename,
            outputFormat, showInFolderButton, copyImageButton, saveAsNewSwitch, exportSaveButton,
        ]
        // Key order is independent of paint/hit-test order: keep the divider
        // above the panels, but visit it before the first inspector container.
        let order = root.subviews.flatMap { view -> [NSView] in
            if view === exportBar || view === inspectorDivider { return [] }
            return view === geometryPanel ? [inspectorDivider, view] : [view]
        } + exportControls.compactMap { $0 }
        let canvas: NSView
        switch sectionControl.selectedSegment {
        case Section.draw: canvas = drawOverlay
        case Section.layers: canvas = selectionOverlay
        default: canvas = cropOverlay
        }
        KeyViewLoop.install(order, window: window, initial: canvas)
    }

    /// The editor's key-view loop from its initial first responder, for tests.
    var keyViewOrder: [NSView] {
        guard let first = window.initialFirstResponder else { return [] }
        return KeyViewLoop.order(from: first)
    }

    /// Shipping header chrome: restored-draft banner, Canvas toolbar, Undo/Redo,
    /// zoom group, Add images and the native draft menu.
    private func buildHeader() {
        for view in [draftBanner, headerBar, headerRule, canvasToolbar, canvasSplit, zoomGroup,
                     railPanel, railRule, backgroundCard] {
            view.wantsLayer = true
        }
        draftBanner.setAccessibilityLabel(EditorChrome.text("header", "draft_restored"))
        draftBannerLabel.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
        draftBannerLabel.lineBreakMode = .byTruncatingTail
        draftBanner.addSubview(draftBannerLabel)
        draftDismissButton = button(EditorChrome.text("header", "draft_dismiss"), frame: .zero,
                                    parent: draftBanner) { [weak self] in
            self?.draftRestored = false; self?.layoutEditor()
        }
        draftDismissButton.quiet = true; draftDismissButton.textSize = tokens.number("text-sm")
        draftDismissButton.setAccessibilityLabel(EditorChrome.text("header", "draft_dismiss_label"))
        draftBanner.isHidden = true
        root.addSubview(draftBanner)

        headerBar.setAccessibilityLabel("Screenshot editor toolbar")
        root.addSubview(headerBar)
        headerBar.addSubview(headerRule)

        canvasToolbar.layer?.cornerRadius = tokens.number("r-lg")
        canvasToolbar.layer?.borderWidth = 1
        canvasToolbar.layer?.masksToBounds = true
        canvasToolbar.setAccessibilityLabel(EditorChrome.text("header", "canvas"))
        headerBar.addSubview(canvasToolbar)
        for text in [EditorChrome.text("header", "canvas"), "W", "×", "H"] {
            let label = NSTextField(labelWithString: text)
            label.font = .capturesUI(ofSize: tokens.number("text-xs"), weight: .medium)
            label.setAccessibilityElement(false)
            canvasToolbarLabels.append(label); canvasToolbar.addSubview(label)
        }
        for (field, key) in [(canvasWidth, "canvas_width"), (canvasHeight, "canvas_height")] {
            // Shipping compact `NumberInput` in `.screenshot-canvas-dim`: centred
            // mono digits, 22 pt steppers, quiet until hovered or edited.
            configure(field, frame: .zero, label: EditorChrome.text("header", key), parent: canvasToolbar)
            field.tokens = tokens; field.compact = true; field.quiet = true; field.delegate = self
            field.alignment = .center
            field.font = .capturesMono(ofSize: tokens.number("text-xs"), weight: .regular)
            field.toolTip = EditorChrome.text("header", key)
            field.minimum = { 1 }
            field.maximum = { Self.maximumLayerSize }
            // A step commits at once, like shipping's `onTextChange` + `onCommit`.
            field.stepped = { [weak self] _ in self?.canvasSizeCommitted() }
            // Enter or leaving the field commits one canvas resize, as in shipping.
            field.target = self; field.action = #selector(canvasSizeCommitted)
            field.cell?.sendsActionOnEndEditing = true
        }
        canvasToolbar.addSubview(canvasSplit)
        trimButton = button(EditorChrome.text("header", "trim"), frame: .zero, parent: canvasToolbar) {
            [weak self] in
            self?.command(["operation": "trim_canvas"], message: "Trimming canvas…", resetCrop: true)
        }
        backgroundButton = button(Self.backgroundTitle, frame: .zero, parent: canvasToolbar) {
            [weak self] in self?.toggleBackgroundCard()
        }
        for (control, icon) in [(trimButton!, "trim"), (backgroundButton!, "")] {
            // `.screenshot-editor button` outranks `.screenshot-canvas-tool`'s
            // 12 pt medium, so shipping draws these labels in 13 pt regular.
            control.quiet = true; control.textSize = tokens.number("text-md"); control.textWeight = .regular
            control.cornerRadius = tokens.number("r-sm")
            if !icon.isEmpty { control.icon = .shipping(icon); control.iconSide = 13 }
        }
        trimButton.toolTip = EditorChrome.text("header", "trim_tooltip")
        // Hover or keyboard focus previews the cut on the canvas.
        trimButton.highlightChanged = { [weak self] _, highlighted in
            self?.trimHighlighted = highlighted
            self?.refreshTrimPreview()
        }
        backgroundButton.toolTip = EditorColors.text("background_tooltip")
        backgroundButton.swatch = tokens.color("surface-raised")
        backgroundButton.trailingChevron = true

        // Shipping canvas background card: a Solid toggle and the compact swatch
        // row. Every change applies at once as its own undo step.
        let cardWidth = EditorColors.metric("menu_width")
        let cardPadding = tokens.number("s-5")
        let swatchWidth = cardWidth - 2 * cardPadding
        let swatchHeight = ColorSwatchRow.height(width: swatchWidth, compact: true, tokens: tokens)
        backgroundCard.frame = NSRect(x: 0, y: 0, width: cardWidth,
                                      height: 2 * cardPadding + 24 + tokens.number("s-4") + swatchHeight)
        backgroundCard.layer?.cornerRadius = tokens.number("r-xl")
        backgroundCard.layer?.borderWidth = 1
        backgroundCard.setAccessibilityLabel(EditorColors.text("canvas_background"))
        backgroundCard.isHidden = true
        backgroundSolid = NSButton(checkboxWithTitle: EditorColors.text("solid_background"),
                                   target: self, action: #selector(toggleSolidBackground))
        backgroundSolid.font = .capturesUI(ofSize: tokens.number("text-sm"))
        backgroundSolid.frame = NSRect(x: cardPadding, y: cardPadding, width: swatchWidth, height: 24)
        backgroundSolid.setAccessibilityLabel(EditorColors.text("solid_background"))
        backgroundCard.addSubview(backgroundSolid)
        backgroundSwatches = ColorSwatchRow(tokens: tokens, label: EditorColors.text("canvas_background"),
                                            compact: true)
        backgroundSwatches.frame = NSRect(x: cardPadding, y: backgroundSolid.frame.maxY + tokens.number("s-4"),
                                          width: swatchWidth, height: swatchHeight)
        backgroundSwatches.changed = { [weak self] color in self?.setBackground(color) }
        backgroundCard.addSubview(backgroundSwatches)

        undoButton = headerIcon("undo", label: EditorChrome.text("header", "undo")) {
            [weak self] in self?.undoDocument()
        }
        undoButton.toolTip = "\(EditorChrome.text("header", "undo")) (⌘Z)"
        redoButton = headerIcon("redo", label: EditorChrome.text("header", "redo")) {
            [weak self] in self?.redoDocument()
        }
        redoButton.toolTip = "\(EditorChrome.text("header", "redo")) (⇧⌘Z or ⌘Y)"

        zoomGroup.layer?.cornerRadius = tokens.number("r-lg")
        zoomGroup.layer?.borderWidth = 1
        zoomGroup.layer?.masksToBounds = true
        zoomGroup.setAccessibilityLabel(EditorChrome.text("header", "zoom_group"))
        headerBar.addSubview(zoomGroup)
        fitButton = headerIcon("fit", label: EditorChrome.text("header", "fit"), parent: zoomGroup) {
            [weak self] in self?.fitViewport()
        }
        fitButton.toolTip = EditorChrome.text("header", "fit_tooltip")
        zoomOutButton = headerIcon("minus", label: EditorChrome.text("header", "zoom_out"), parent: zoomGroup) {
            [weak self] in self?.scaleViewport(by: 1 / 1.25)
        }
        zoomOutButton.toolTip = "\(EditorChrome.text("header", "zoom_out")) (⌘−)"
        zoomSlider.isContinuous = true
        zoomSlider.controlSize = .small
        if let cell = zoomSlider.cell as? TokenSliderCell {
            cell.thumb = 12; cell.trackHeight = 3; cell.fillsProgress = false
        }
        zoomSlider.setAccessibilityLabel(EditorChrome.text("header", "zoom_slider"))
        zoomSlider.target = self; zoomSlider.action = #selector(changeZoomSlider)
        zoomGroup.addSubview(zoomSlider)
        zoomInButton = headerIcon("plus", label: EditorChrome.text("header", "zoom_in"), parent: zoomGroup) {
            [weak self] in self?.scaleViewport(by: 1.25)
        }
        zoomInButton.toolTip = "\(EditorChrome.text("header", "zoom_in")) (⌘+)"
        for control in [fitButton!, zoomOutButton!, zoomInButton!] {
            control.cornerRadius = 0; control.iconSide = 14
        }
        zoomPreset.isBordered = false
        zoomPreset.font = .capturesMono(ofSize: tokens.number("text-xs"), weight: .regular)
        zoomPreset.setAccessibilityLabel(EditorChrome.text("header", "zoom_preset"))
        zoomPreset.toolTip = EditorChrome.text("header", "zoom_preset_tooltip")
        zoomPreset.target = self; zoomPreset.action = #selector(changeZoomPreset)
        zoomGroup.addSubview(zoomPreset)
        for _ in 0..<4 {
            let divider = Surface(); divider.wantsLayer = true
            zoomDividers.append(divider); zoomGroup.addSubview(divider)
        }
        publishZoomPreset()

        addImagesButton = button(EditorChrome.text("header", "add_images"), frame: .zero, parent: headerBar) {
            [weak self] in self?.chooseImage()
        }
        addImagesButton.icon = .shipping("image")
        addImagesButton.textSize = tokens.number("text-sm")

        railPanel.setAccessibilityLabel("Screenshot tools")
        root.addSubview(railPanel)
        railPanel.addSubview(railRule)
        railTip.wantsLayer = true
        railTip.font = .capturesUI(ofSize: tokens.number("text-xs"), weight: .medium)
        railTip.alignment = .center
        railTip.layer?.cornerRadius = tokens.number("r-sm")
        railTip.layer?.borderWidth = 1
        railTip.isHidden = true
    }

    /// A 34pt quiet circular header icon button with its accessible name.
    private func headerIcon(_ name: String, label: String, parent: NSView? = nil,
                            action: @escaping () -> Void) -> CaptureButton {
        let control = button("", frame: NSRect(x: 0, y: 0, width: 34, height: 34),
                             parent: parent ?? headerBar, action: action)
        control.quiet = true; control.circular = true; control.icon = .shipping(name)
        control.setAccessibilityLabel(label)
        return control
    }

    @objc private func canvasSizeCommitted() {
        guard let snapshot = state.snapshot, let width = positive(canvasWidth),
              let height = positive(canvasHeight) else {
            if let snapshot = state.snapshot {
                canvasWidth.stringValue = format(snapshot.width)
                canvasHeight.stringValue = format(snapshot.height)
            }
            return
        }
        // Leaving an unchanged field is not an edit.
        guard width != snapshot.width || height != snapshot.height else { return }
        resizeCanvas()
    }

    private func toggleBackgroundCard() {
        if !backgroundCard.isHidden {
            closeBackgroundCard()
            return
        }
        backgroundCard.isHidden = false
        backgroundButton.selected = true
        publishBackgroundFields(); updateControls()
        backgroundButton.needsDisplay = true
        if backgroundCardMonitor == nil {
            backgroundCardMonitor = NSEvent.addLocalMonitorForEvents(
                matching: [.leftMouseDown, .rightMouseDown, .keyDown]
            ) { [weak self] event in
                guard let self, !self.backgroundCard.isHidden, event.window === self.window else {
                    return event
                }
                if event.type == .keyDown {
                    guard event.keyCode == 53 else { return event }
                    self.closeBackgroundCard()
                    return nil
                }
                let point = self.root.convert(event.locationInWindow, from: nil)
                let buttonFrame = self.root.convert(self.backgroundButton.bounds, from: self.backgroundButton)
                if !self.backgroundCard.frame.contains(point) && !buttonFrame.contains(point) {
                    self.closeBackgroundCard()
                }
                return event
            }
        }
    }

    private func closeBackgroundCard() {
        if let backgroundCardMonitor { NSEvent.removeMonitor(backgroundCardMonitor) }
        backgroundCardMonitor = nil
        guard !backgroundCard.isHidden else { return }
        backgroundCard.isHidden = true
        backgroundButton.selected = false
        backgroundSwatches.deactivate()
        backgroundButton.needsDisplay = true
    }

    private func undoDocument() {
        guard state.snapshot?.canUndo == true, !state.busy, inlineTextInput == nil else { return }
        command(["operation": "undo"], message: "Undoing…", resetCrop: true, clearSelectionOnSuccess: true)
    }

    private func redoDocument() {
        guard state.snapshot?.canRedo == true, !state.busy, inlineTextInput == nil else { return }
        command(["operation": "redo"], message: "Redoing…", resetCrop: true, clearSelectionOnSuccess: true)
    }

    /// Shipping rail tip: fixed glass beside the button, shown at once on hover
    /// or focus with the tool label (the tooltip keeps the shortcut).
    private func showRailTip(_ control: CaptureButton, _ visible: Bool) {
        guard visible, let entry = toolRailButtons.first(where: { $0.button === control }),
              let tool = EditorChrome.rail.first(where: { $0.key == entry.key }) else {
            railTip.isHidden = true; return
        }
        railTip.stringValue = tool.label
        let size = railTip.attributedStringValue.size()
        let height = ceil(size.height) + 10
        railTip.frame = NSRect(x: control.frame.maxX + 10, y: control.frame.midY - height / 2,
                               width: ceil(size.width) + 2 * tokens.number("s-4"), height: height)
        railTip.isHidden = false
    }

    /// Keep the existing title outside the fields' clip, like shipping's sticky
    /// heading. Rebase the document once; control positions on screen stay put.
    private func pinPropertiesHeading(_ heading: NSTextField, in panel: Surface,
                                      scroll: NSScrollView, height: CGFloat, rule: NSView? = nil) {
        guard let content = scroll.documentView else { return }
        panel.addSubview(heading)
        heading.setAccessibilityLabel("Properties heading")
        if let rule { panel.addSubview(rule) }
        for view in content.subviews { view.frame.origin.y -= height }
        content.frame.size.height = max(0, content.frame.height - height)
        scroll.autoresizingMask = [.width]
        panel.sizeDidChange = { [weak scroll] size in
            scroll?.frame = NSRect(x: 0, y: height, width: size.width, height: max(0, size.height - height))
        }
        panel.sizeDidChange?(panel.bounds.size)
    }

    private func buildDrawPanel() {
        let width = Self.contentWidth
        let scroll = NSScrollView(frame: drawPanel.bounds)
        scroll.autoresizingMask = [.width, .height]
        scroll.hasVerticalScroller = true; scroll.drawsBackground = false
        scroll.useTokenScrollers(tokens)
        let content = Surface(frame: NSRect(x: 0, y: 0, width: width, height: 390))
        scroll.documentView = content; drawPanel.addSubview(scroll)
        drawHeading = panelLabel("Draw", frame: NSRect(x: 0, y: 0, width: width, height: 24),
                   size: 16, weight: .semibold, parent: content)
        // Shipping's Eraser section opens with its intro; other tools have none.
        drawIntro = panelLabel(EditorInspectorCopy.eraser("intro"),
                               frame: NSRect(x: 0, y: 28, width: width, height: 42), muted: true,
                               parent: content)
        // The rail alone picks the tool. Eraser adds shipping's mode group.
        eraserMode = NSSegmentedControl(labels: ["Wand", "Erase", "Restore"], trackingMode: .selectOne,
                                        target: self, action: #selector(changeEraserMode))
        eraserMode.frame = NSRect(x: 0, y: 100, width: width, height: 30)
        eraserMode.segmentDistribution = .fillEqually
        eraserMode.setAccessibilityLabel("Eraser mode")
        eraserMode.isHidden = true
        content.addSubview(eraserMode)
        // Shipping Eraser sliders (`editor_chrome::eraser`): Tolerance values
        // are the wand's 0–255 channel distance, stopped at 120 like shipping.
        let tolerance = EditorMarkedSlider(
            tokens: tokens, title: EditorInspectorCopy.eraser("tolerance"),
            accessibilityLabel: EditorInspectorCopy.eraser("tolerance_label"),
            range: EditorInspectorCopy.eraserRange("tolerance_range", fallback: 0...120), value: 36,
            marks: EditorInspectorCopy.eraserMarks("tolerance_marks")) { "\(Int($0))" }
        tolerance.frame = NSRect(x: 0, y: 146, width: width, height: EditorMarkedSlider.height)
        content.addSubview(tolerance); wandTolerance = tolerance
        wandContiguous.frame = NSRect(x: 0, y: 216, width: width, height: 24)
        wandContiguous.state = .on; wandContiguous.setAccessibilityLabel("Wand contiguous only")
        wandContiguous.target = self; wandContiguous.action = #selector(wandContiguousChanged)
        content.addSubview(wandContiguous)
        let size = EditorMarkedSlider(
            tokens: tokens, title: EditorInspectorCopy.eraser("size"),
            accessibilityLabel: EditorInspectorCopy.eraser("size_label"),
            range: EditorInspectorCopy.eraserRange("size_range", fallback: 4...120), value: 28,
            marks: EditorInspectorCopy.eraserMarks("size_marks")) { "\(Int($0)) px" }
        size.frame = NSRect(x: 0, y: 146, width: width, height: EditorMarkedSlider.height)
        size.changed = { [weak self] value in
            self?.drawOverlay.brushDiameter = CGFloat(value)
            self?.refreshDrawToolPreview()
        }
        content.addSubview(size); brushSize = size
        let softness = EditorMarkedSlider(
            tokens: tokens, title: EditorInspectorCopy.eraser("softness"),
            accessibilityLabel: EditorInspectorCopy.eraser("softness_label"),
            range: EditorInspectorCopy.eraserRange("softness_range", fallback: 0...100), value: 18,
            marks: EditorInspectorCopy.eraserMarks("softness_marks")) { "\(Int($0))%" }
        softness.frame = NSRect(x: 0, y: 218, width: width, height: EditorMarkedSlider.height)
        softness.changed = { [weak self] _ in self?.refreshDrawToolPreview() }
        content.addSubview(softness); brushSoftness = softness
        drawHelper = panelLabel("Each shape or stroke becomes its own layer.",
                                frame: NSRect(x: 0, y: 408, width: width, height: 42), muted: true,
                                parent: content)
        // Only the brush sliders move down while the preview shows above them;
        // drawing and text defaults are laid out by `layoutDrawingDefaults`.
        for view in [size, softness] as [NSView] {
            drawControlBaseY[ObjectIdentifier(view)] = view.frame.minY
        }
        drawToolPreview.frame = NSRect(x: 0, y: Self.drawPreviewTop, width: width,
                                       height: EditorDrawToolPreviewView.height)
        drawToolPreview.isHidden = true
        content.addSubview(drawToolPreview)
        buildDrawingDefaultControls(in: content)
        buildCreateTextControls(in: content)
        if let drawHeading {
            pinPropertiesHeading(drawHeading, in: drawPanel, scroll: scroll, height: 24)
        }
        drawControlBaseY = drawControlBaseY.mapValues { $0 - 24 }
        publishDrawToolControls()
    }

    /// Top of the `DrawToolPreview` slot, below the Eraser mode row.
    static let drawPreviewTop: CGFloat = 116
    /// The preview's height plus one row gap.
    private var drawPreviewShift: CGFloat { EditorDrawToolPreviewView.height + 12 }
    /// Where drawing and new-text properties start in the scrollable body.
    static let drawDefaultsTop: CGFloat = 12

    /// Height of a full-width shipping `ColorField` swatch grid in Properties.
    private var panelSwatchHeight: CGFloat {
        ColorSwatchRow.height(width: inspectorContentWidth, compact: false, tokens: tokens)
    }

    /// A shipping `ColorField` in Properties: the legend, then the swatch row.
    private func panelColorField(_ legend: String, y: CGFloat, parent: NSView,
                                 changed: @escaping (String) -> Void) -> (NSTextField, ColorSwatchRow) {
        let label = panelFieldLabel(legend, x: 0, y: y, parent: parent)
        label.frame.size.width = Self.contentWidth
        label.setAccessibilityElement(false)
        let swatches = ColorSwatchRow(tokens: tokens, label: legend, compact: false)
        swatches.frame = NSRect(x: 0, y: y + 22, width: Self.contentWidth, height: panelSwatchHeight)
        swatches.changed = changed
        parent.addSubview(swatches)
        return (label, swatches)
    }

    /// Shipping's drawing-tool properties (`!selected`, not Text): the
    /// grouped-shape picker, the tool preview, the Stroke check row
    /// (closed shapes), Color/Stroke color, the Size and Opacity sliders,
    /// Filled shape and Fill color (closed shapes), then Drop shadow.
    private func buildDrawingDefaultControls(in content: NSView) {
        let width = Self.contentWidth
        let picker = EditorShapePicker(tokens: tokens, shapes: EditorChrome.shapes, flyout: false)
        picker.frame.size = picker.pickerSize(width: width)
        picker.chosen = { [weak self] key in self?.chooseGroupedShape(key) }
        content.addSubview(picker); shapePicker = picker
        for check in [drawingStroke, drawingFill, drawingDropShadow] {
            check.frame = NSRect(x: 0, y: 0, width: width, height: 24)
            check.font = .capturesUI(ofSize: tokens.number("text-sm"))
            check.target = self; check.action = #selector(drawingDefaultsChanged(_:))
            content.addSubview(check)
        }
        drawingStroke.setAccessibilityLabel("New drawing stroke")
        drawingFill.setAccessibilityLabel("New drawing fill")
        drawingDropShadow.setAccessibilityLabel("New drawing drop shadow")
        let (strokeColorLabel, strokeSwatches) = panelColorField(
            EditorColors.text("stroke_color"), y: 0, parent: content) { [weak self] _ in
            self?.updateDrawingPreviewStyle()
        }
        drawingStrokeColor = strokeSwatches; drawingStrokeColorLabel = strokeColorLabel
        // Shipping `defaultStyle.color` until a snapshot supplies its defaults;
        // new text takes this one shared Color too.
        strokeSwatches.selectedHex = "#ff3b5c"
        let strokeWidth = EditorMarkedSlider(tokens: tokens, title: "Size",
            accessibilityLabel: "New drawing stroke width", range: EditorAnnotationControls.strokeWidthRange,
            value: 8, marks: []) { "\(Int($0)) px" }
        strokeWidth.frame.size = NSSize(width: width, height: EditorMarkedSlider.plainHeight)
        strokeWidth.changed = { [weak self] value in
            guard let self else { return }
            if self.drawShape == .arrow {
                self.drawingArrowStrokeWidth = value
            } else {
                self.drawingNonArrowStrokeWidth = value
            }
            self.updateDrawingPreviewStyle()
        }
        content.addSubview(strokeWidth); drawingStrokeWidth = strokeWidth
        let opacity = EditorMarkedSlider(tokens: tokens, title: "Opacity",
            accessibilityLabel: "New drawing opacity", range: 0...100, value: 100, marks: []) { "\(Int($0))%" }
        opacity.frame.size = NSSize(width: width, height: EditorMarkedSlider.plainHeight)
        opacity.changed = { [weak self] _ in self?.updateDrawingPreviewStyle() }
        content.addSubview(opacity); drawingOpacity = opacity
        let (fillColorLabel, fillSwatches) = panelColorField(
            EditorColors.text("fill_color"), y: 0, parent: content) { [weak self] _ in
            self?.updateDrawingPreviewStyle()
        }
        drawingFillColor = fillSwatches; drawingFillColorLabel = fillColorLabel
        let shadow = EditorDropShadowFields(tokens: tokens, formatter: editorNumberFormatter, name: "New drawing")
        shadow.frame.size = NSSize(width: width - EditorDropShadowFields.indent,
            height: EditorDropShadowFields.height(width: width - EditorDropShadowFields.indent, tokens: tokens))
        // A change stops the settings following the renderer's defaults.
        shadow.changed = { [weak self] _ in self?.drawingShadowCustomized = true }
        content.addSubview(shadow); drawingShadowSettings = shadow
    }

    private func publishInitialDrawingDefaults(_ snapshot: NativeEditorSnapshot) {
        guard drawingDefaultsArtifactID != snapshot.artifactID, let style = snapshot.initialAnnotationStyle else { return }
        drawingDefaultsArtifactID = snapshot.artifactID
        drawingStrokeColor?.selectedHex = style.color
        drawingFillColor?.selectedHex = style.fill ?? style.color
        drawingNonArrowStrokeWidth = style.strokeWidth
        drawingArrowStrokeWidth = snapshot.initialArrowStrokeWidth ?? 14
        drawingStrokeWidth?.value = currentDrawingStrokeWidth
        drawingOpacity?.value = 100
        drawingStroke.state = style.strokeEnabled ? .on : .off
        drawingFill.state = style.fill == nil ? .off : .on
        drawingDropShadow.state = style.dropShadow ? .on : .off
        drawingShadowCustomized = false
        drawingDefaultsChanged()
    }

    @objc private func drawingDefaultsChanged(_ sender: Any? = nil) {
        if sender as? NSButton === drawingFill, drawingFill.state == .on, let stroke = drawingStrokeColor {
            drawingFillColor?.selectedHex = stroke.selectedHex
        }
        updateDrawingPreviewStyle()
        publishDrawToolControls()
    }

    private func updateDrawingPreviewStyle() {
        if let color = drawingStrokeColor.flatMap({ NSColor(hex: $0.selectedHex) }) { drawOverlay.strokeColor = color }
        if let color = drawingFillColor.flatMap({ NSColor(hex: $0.selectedHex) }) { drawOverlay.fillColor = color }
        if let width = drawingStrokeWidth?.value { drawOverlay.annotationStrokeWidth = CGFloat(width) }
        refreshDefaultShadowFields()
        if let opacity = drawingOpacity?.value { drawOverlay.annotationOpacity = CGFloat(opacity / 100) }
        drawOverlay.annotationStrokeEnabled = drawingStroke.state == .on
        drawOverlay.annotationFillEnabled = drawingFill.state == .on
        drawOverlay.needsDisplay = true
        refreshDrawToolPreview()
    }

    /// Untouched shadow settings show the renderer defaults for the stroke
    /// width, or for new text its size; shipping shares one shadow between the
    /// drawing defaults and new text, so a customized style applies to both.
    private func refreshDefaultShadowFields() {
        guard !drawingShadowCustomized, let settings = drawingShadowSettings else { return }
        let shadow: NativeTextShadowStyle?
        if drawShape == .text {
            shadow = number(createTextSize).flatMap { (8...512).contains($0) ? NativeDrawingStyle.textDefaultShadow(fontSize: $0) : nil }
        } else {
            shadow = drawingStrokeWidth.flatMap { try? NativeDrawingStyle.defaultShadow(strokeWidth: $0.value) }
        }
        guard let shadow else { return }
        settings.show(EditorDropShadowFields.Value(color: shadow.color, opacity: shadow.opacity, blur: shadow.blur,
                                                   offsetX: shadow.offsetX, offsetY: shadow.offsetY))
    }

    private func buildCreateTextControls(in content: NSView) {
        let width = Self.contentWidth
        let styleLabel = panelFieldLabel("New text style", x: 0, y: 0, parent: content)
        styleLabel.frame.size.width = width
        createTextPreset.tokens = tokens
        createTextPreset.frame = NSRect(x: 0, y: 0, width: width, height: 38)
        createTextPreset.setAccessibilityLabel("New text style")
        content.addSubview(createTextPreset)
        let sizeLabel = panelFieldLabel("New text size", x: 0, y: 0, parent: content)
        sizeLabel.frame.size.width = width
        configure(createTextSize, frame: NSRect(x: 0, y: 0, width: width, height: 32),
                  label: "New text size", parent: content)
        createTextSize.stringValue = format(24)
        createTextSize.delegate = self
        createTextSize.tokens = tokens
        createTextSize.minimum = { 8 }; createTextSize.maximum = { 512 }
        createTextSize.stepped = { [weak self] _ in self?.refreshDefaultShadowFields() }
        // Like shipping, new text has no Color row: it takes the drawing Color.
        createTextControls = [styleLabel, createTextPreset, sizeLabel, createTextSize]
    }

    private func publishCreateTextDefaults() {
        let selectedID = createTextPreset.selectedItem?.representedObject as? String
        createTextPreset.removeAllItems()
        createTextPreset.addItem(withTitle: "Plain")
        for preset in state.snapshot?.textStylePresets ?? [] {
            createTextPreset.addItem(withTitle: preset.label)
            createTextPreset.lastItem?.representedObject = preset.id
            // Shipping `TextStylePicker` preview chip, also shown on the trigger.
            createTextPreset.lastItem?.image = TextStyleChip.image(for: preset, tokens: tokens)
        }
        let desiredID = createTextDefaultsPublished ? selectedID
            : (state.snapshot?.textStylePresets.first(where: { $0.id == "rounded-box" })?.id
                ?? state.snapshot?.textStylePresets.first(where: { $0.id == "standard" })?.id)
        if let desiredID, let index = createTextPreset.itemArray.firstIndex(where: {
            $0.representedObject as? String == desiredID
        }) {
            createTextPreset.selectItem(at: index)
        } else {
            createTextPreset.selectItem(at: 0)
        }
        createTextDefaultsPublished = true
    }

    /// Selected text properties under Select (shipping `selected?.kind ===
    /// "text"`). Every change applies live; typing in one field is one undo step.
    private func buildTextControls(in content: NSView) {
        let width = Self.contentWidth
        textPresetLabel = panelFieldLabel("Text style", x: 0, y: 300, parent: content)
        textPreset.tokens = tokens
        textPreset.frame = NSRect(x: 0, y: 322, width: width, height: 38)
        textPreset.setAccessibilityLabel("Text style preset")
        textPreset.target = self; textPreset.action = #selector(stageTextPreset)
        content.addSubview(textPreset)
        textFamilyLabel = panelFieldLabel("Font", x: 0, y: 356, parent: content)
        textFamily.tokens = tokens
        textFamily.frame = NSRect(x: 0, y: 378, width: Self.pairWidth, height: 32)
        textFamily.setAccessibilityLabel("Text font")
        textFamily.target = self; textFamily.action = #selector(textFamilyChanged)
        content.addSubview(textFamily)
        textContentLabel = panelFieldLabel("Text", x: 0, y: 416, parent: content)
        let textScroll = NSScrollView(frame: NSRect(x: 0, y: 438, width: width, height: 82))
        textScroll.hasVerticalScroller = true; textScroll.borderType = .lineBorder
        textScroll.useTokenScrollers(tokens)
        textEditor.frame = NSRect(x: 0, y: 0, width: width - 18, height: 82)
        textEditor.isRichText = false; textEditor.isVerticallyResizable = true
        textEditor.allowsUndo = true
        textEditor.isHorizontallyResizable = false; textEditor.textContainer?.widthTracksTextView = true
        textEditor.delegate = self
        textEditor.setAccessibilityLabel("Text content"); textScroll.documentView = textEditor
        content.addSubview(textScroll); textContentScroll = textScroll
        textSizeLabel = panelFieldLabel("Size", x: Self.pairX, y: 528, parent: content)
        configure(textSize, frame: NSRect(x: Self.pairX, y: 550, width: Self.pairWidth, height: 32),
                  label: "Text size", parent: content)
        textSize.formatter = nil; textSize.stringValue = "32"; textSize.delegate = self
        textSize.tokens = tokens
        textSize.minimum = { 8 }; textSize.maximum = { 512 }
        textSize.stepped = { [weak self] field in
            self?.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
        }
        // Shipping `.screenshot-format-buttons`: B, I and the alignment icons.
        let format = EditorTextFormatButtons(tokens: tokens)
        format.frame = NSRect(x: 0, y: 588, width: width, height: 32)
        format.changed = { [weak self] in self?.textControlsChanged(field: nil) }
        content.addSubview(format); textFormat = format
        let colorField = panelColorField(EditorColors.text("text_color"), y: 628, parent: content) {
            [weak self] _ in self?.textControlsChanged(field: "color")
        }
        textColorLabel = colorField.0; textColor = colorField.1
        textBackground.frame = NSRect(x: 0, y: 740, width: width, height: 28)
        textBackground.target = self; textBackground.action = #selector(textBackgroundToggled)
        textBackground.setAccessibilityLabel("Text background"); content.addSubview(textBackground)
        // Shipping `ColorField label="Background color"` under a plate.
        let plateField = panelColorField(EditorColors.text("background"), y: 778, parent: content) {
            [weak self] _ in self?.textControlsChanged(field: "background")
        }
        textPlateColorLabel = plateField.0; textPlateColor = plateField.1
        textPlateColor.selectedHex = "#ffffff"
        textShadow.frame = NSRect(x: 0, y: 780, width: width, height: 28)
        textShadow.setAccessibilityLabel("Text drop shadow"); content.addSubview(textShadow)
        textShadow.target = self; textShadow.action = #selector(textShadowChanged)
        // Shipping `DropShadowFields` settings, indented to the check row's label.
        let shadowWidth = width - EditorDropShadowFields.indent
        let shadow = EditorDropShadowFields(tokens: tokens, formatter: editorNumberFormatter, name: "Text")
        shadow.frame = NSRect(x: EditorDropShadowFields.indent, y: 900, width: shadowWidth,
                              height: EditorDropShadowFields.height(width: shadowWidth, tokens: tokens))
        shadow.changed = { [weak self] key in self?.textControlsChanged(field: "shadow-\(key)") }
        content.addSubview(shadow); textShadowSettings = shadow
        textControls = [textPresetLabel, textPreset, textFamilyLabel, textFamily, textContentLabel, textScroll,
                        textSizeLabel, textSize, format, textColorLabel, colorField.1, textBackground,
                        textPlateColorLabel, plateField.1, textShadow, shadow]
    }

    /// Shipping text properties top to bottom from `top`, `--s-5` apart:
    /// Text style, Text, Font beside Size, the format buttons, Text color,
    /// Text background (its color only under a plate), then Drop shadow.
    /// Returns the last row's bottom.
    private func layoutTextControls(top: CGFloat) -> CGFloat {
        guard let textFormat, let textColor, let textPlateColor else { return top }
        let gap: CGFloat = 12, label: CGFloat = 22
        var y = top
        textPresetLabel?.frame.origin.y = y; textPreset.frame.origin.y = y + label
        y = textPreset.frame.maxY + gap
        textContentLabel?.frame.origin.y = y; textContentScroll?.frame.origin.y = y + label
        y += label + (textContentScroll?.frame.height ?? 82) + gap
        textFamilyLabel?.frame.origin = NSPoint(x: 0, y: y); textFamily.frame.origin = NSPoint(x: 0, y: y + label)
        textSizeLabel?.frame.origin = NSPoint(x: inspectorPairX, y: y)
        textSize.frame.origin = NSPoint(x: inspectorPairX, y: y + label)
        y = textFamily.frame.maxY + gap
        textFormat.frame.origin.y = y; y = textFormat.frame.maxY + gap
        textColorLabel?.frame.origin.y = y
        textColor.frame.origin.y = y + label; y = textColor.frame.maxY + gap
        textBackground.frame.origin.y = y; y = textBackground.frame.maxY + gap
        let plated = textBackground.state == .on && !textBackground.isHidden
        textPlateColorLabel?.isHidden = !plated; textPlateColor.isHidden = !plated
        if plated {
            textPlateColorLabel?.frame.origin.y = y; textPlateColor.frame.origin.y = y + label
            y = textPlateColor.frame.maxY + gap
        }
        textShadow.frame.origin.y = y; y = textShadow.frame.maxY + gap
        guard let settings = textShadowSettings else { return y - gap }
        settings.frame.origin.y = y
        return settings.isHidden ? y - gap : settings.frame.maxY
    }

    /// Shipping bottom export bar: a settings disclosure with a live summary,
    /// filename and format suffix, save location, Copy image, the "Save as new
    /// file" switch and the primary Save.
    private func buildExportBar() {
        exportBar.wantsLayer = true
        exportBar.setAccessibilityLabel("Export bar")
        root.addSubview(exportBar)
        exportBarRule.wantsLayer = true
        exportBar.addSubview(exportBarRule)
        exportSettingsPanel.wantsLayer = true
        exportSettingsPanel.layer?.cornerRadius = tokens.number("r-xl")
        exportSettingsPanel.layer?.borderWidth = 1
        exportSettingsPanel.setAccessibilityLabel("Export settings")
        exportSettingsPanel.isHidden = true
        exportBar.addSubview(exportSettingsPanel)

        func caption(_ text: String) -> NSTextField {
            let label = NSTextField(labelWithString: text)
            label.font = .capturesUI(ofSize: tokens.number("text-xs"), weight: .medium)
            label.identifier = NSUserInterfaceItemIdentifier("editor-muted")
            exportSettingsPanel.addSubview(label)
            return label
        }
        func add(_ view: NSView) { exportSettingsPanel.addSubview(view) }

        outputSizeMode = ClosurePopUpButton(frame: .zero, pullsDown: false)
        outputSizeMode.tokens = tokens
        outputSizeMode.addItems(withTitles: ["Original", "75%", "50%", "Custom"])
        // Shipping `CustomSelect` descriptions, shown under each label while open.
        for (index, detail) in ["Keep the capture’s pixel dimensions.",
                                "Save at 75% of the pixel width and height.",
                                "Save at half the pixel width and height.",
                                "Choose exact pixel dimensions."].enumerated() {
            outputSizeMode.item(at: index)?.toolTip = detail
        }
        outputSizeMode.setAccessibilityLabel("Output size")
        outputSizeMode.target = self; outputSizeMode.action = #selector(outputSizeModeChanged)
        add(outputSizeMode)
        outputDimensions.setAccessibilityLabel("Output dimensions")
        outputDimensions.font = .capturesMonoDigits(ofSize: tokens.number("text-2xs"), weight: .regular)
        add(outputDimensions)
        configure(outputWidth, frame: .zero, label: "Custom output width", parent: exportSettingsPanel)
        configure(outputHeight, frame: .zero, label: "Custom output height", parent: exportSettingsPanel)
        // Shipping `NumberInput`s: ▲/▼ steppers and ArrowUp/ArrowDown.
        [outputWidth, outputHeight].forEach {
            $0.formatter = outputIntegerFormatter; $0.delegate = self
            $0.tokens = tokens; $0.compact = true
            $0.minimum = { 1 }; $0.maximum = { 16_384 }
            $0.stepped = { [weak self] field in
                self?.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
            }
        }
        outputAspectLock.title = "Lock"
        outputAspectLock.state = .on
        outputAspectLock.setAccessibilityLabel("Lock output aspect ratio")
        outputAspectLock.target = self; outputAspectLock.action = #selector(outputAspectLockChanged)
        add(outputAspectLock)

        outputQuality = ClosurePopUpButton()
        outputQuality.tokens = tokens
        outputQuality.addItems(withTitles: ["Preserve quality", "Compress", "Maximum file size"])
        outputQuality.setAccessibilityLabel("Save quality")
        outputQuality.target = self; outputQuality.action = #selector(outputOptionsChanged)
        add(outputQuality)
        outputCompressionPreset.tokens = tokens
        outputCompressionPreset.addItems(withTitles: Self.outputCompressionPresets.map { $0.name })
        outputCompressionPreset.selectItem(withTitle: "Highest")
        outputCompressionPreset.setAccessibilityLabel("Compression quality")
        outputCompressionPreset.target = self
        outputCompressionPreset.action = #selector(outputCompressionPresetChanged)
        add(outputCompressionPreset)
        configure(outputMaximumSize, frame: .zero, label: "Maximum file size", parent: exportSettingsPanel)
        // Shipping's screenshot default: 10 MB, decimal units.
        outputMaximumSize.placeholderString = "Required"
        outputMaximumSize.stringValue = maximumUnit.value(10_000_000)
        outputMaximumSize.delegate = self
        outputMaximumSize.tokens = tokens; outputMaximumSize.compact = true
        // Shipping steps and floors by unit: 1/10 KB, 0.01 MB, 0.00001 GB.
        outputMaximumSize.formatter = outputMaximumFormatter
        outputMaximumSize.stepSize = { [weak self] in
            switch self?.maximumUnit ?? .megabytes {
            case .kilobytes: 1
            case .megabytes: 0.01
            case .gigabytes: 0.00001
            }
        }
        outputMaximumSize.minimum = { [weak self] in
            switch self?.maximumUnit ?? .megabytes {
            case .kilobytes: 10
            case .megabytes: 0.01
            case .gigabytes: 0.00001
            }
        }
        outputMaximumSize.stepped = { [weak self] field in
            self?.controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
        }
        outputMaximumUnit.tokens = tokens
        outputMaximumUnit.addItems(withTitles: RecordingFileSizeUnit.allCases.map { $0.label })
        outputMaximumUnit.selectItem(at: maximumUnit.rawValue)
        outputMaximumUnit.setAccessibilityLabel("Screenshot file size unit")
        outputMaximumUnit.target = self; outputMaximumUnit.action = #selector(outputMaximumUnitChanged)
        add(outputMaximumUnit)
        exportEstimateValue.setAccessibilityLabel("Estimated size")
        exportEstimateValue.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .semibold)
        exportEstimateValue.toolTip = "Estimated export file size for the current format, quality, and output size"
        add(exportEstimateValue)
        exportEstimateDelta.setAccessibilityLabel("Estimated size change")
        exportEstimateDelta.font = .capturesUI(ofSize: tokens.number("text-xs"), weight: .medium)
        exportEstimateDelta.toolTip = "Change versus the original image, before this export"
        add(exportEstimateDelta)
        // Shipping `.screenshot-show-comparison`, while a hidden comparison applies.
        showComparisonButton = button(CompressionCompareCopy.copy.show, frame: .zero,
                                      parent: exportSettingsPanel) { [weak self] in self?.showComparison() }
        func group(_ key: String, _ text: String, _ views: [(NSView, CGFloat, CGFloat)], _ width: CGFloat) {
            exportGroups[key] = (caption(text), views, width)
        }
        group("size", "Output size", [(outputSizeMode as NSView, 0, 110), (outputDimensions as NSView, 118, 110)], 228)
        group("custom", "Width × height", [(outputWidth as NSView, 0, 64), (outputHeight as NSView, 72, 64),
                                           (outputAspectLock as NSView, 144, 72)], 216)
        group("quality", "Save quality", [(outputQuality as NSView, 0, 150)], 150)
        group("preset", "Quality", [(outputCompressionPreset as NSView, 0, 104)], 104)
        group("maximum", "Maximum file size", [(outputMaximumSize as NSView, 0, 96),
                                               (outputMaximumUnit as NSView, 104, 72)], 176)
        group("estimate", "Est. size", [(exportEstimateValue as NSView, 0, 92),
                                        (exportEstimateDelta as NSView, 96, 56)], 152)
        group("comparison", CompressionCompareCopy.copy.showCaption,
              [(showComparisonButton as NSView, 0, 150)], 150)

        exportDisclosure = button("", frame: .zero, parent: exportBar) { [weak self] in
            self?.toggleExportSettings()
        }
        exportDisclosure.setAccessibilityLabel("Export settings")
        exportDisclosure.toolTip = "Show export settings"
        exportDisclosureTitle.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
        exportSummary.font = .capturesMono(ofSize: tokens.number("text-2xs"), weight: .regular)
        exportSummary.lineBreakMode = .byTruncatingTail
        exportSummary.setAccessibilityLabel("Export summary")
        exportChevron.setAccessibilityElement(false)
        [exportDisclosureTitle as NSView, exportSummary, exportChevron].forEach { exportDisclosure.addSubview($0) }

        exportFilenameCaption.font = .capturesUI(ofSize: tokens.number("text-xs"), weight: .medium)
        exportSavingToCaption.font = .capturesUI(ofSize: tokens.number("text-2xs"), weight: .medium)
        outputLocation.font = .capturesMono(ofSize: tokens.number("text-2xs"), weight: .medium)
        outputLocation.lineBreakMode = .byTruncatingMiddle
        outputLocation.setAccessibilityLabel("Save location")
        [exportFilenameCaption, exportSavingToCaption, outputLocation].forEach { exportBar.addSubview($0) }
        changeOutputDirectoryButton = button("Change…", frame: .zero, parent: exportBar) {
            [weak self] in self?.chooseOutputDirectory()
        }
        changeOutputDirectoryButton.setAccessibilityLabel("Change save location")
        // Shipping's "Change…" is a borderless text action beside the path.
        changeOutputDirectoryButton.quiet = true
        changeOutputDirectoryButton.textSize = tokens.number("text-2xs")
        changeOutputDirectoryButton.cornerRadius = tokens.number("r-sm")
        // One box: the borderless stem and the inline format select.
        exportFilenameBox.tokens = tokens
        exportFilenameBox.field = outputFilename
        exportBar.addSubview(exportFilenameBox)
        let filenameCell = TokenNumberFieldCell(textCell: "")
        filenameCell.leadingInset = tokens.number("s-4")
        filenameCell.isEditable = true; filenameCell.isScrollable = true
        filenameCell.lineBreakMode = .byTruncatingTail
        outputFilename.cell = filenameCell
        outputFilename.isBezeled = false; outputFilename.isBordered = false
        outputFilename.drawsBackground = false; outputFilename.focusRingType = .none
        outputFilename.font = .capturesUI(ofSize: tokens.number("text-sm"))
        outputFilename.setAccessibilityLabel("Saved filename")
        outputFilename.placeholderString = "Filename"
        outputFilename.delegate = self
        exportFilenameBox.addSubview(outputFilename)
        outputFormat = ClosurePopUpButton(frame: .zero, pullsDown: false)
        outputFormat.tokens = tokens
        outputFormat.selectStyle = .inline
        outputFormat.addItems(withTitles: [".png", ".jpg", ".webp"])
        outputFormat.setAccessibilityLabel("Format")
        outputFormat.target = self; outputFormat.action = #selector(outputOptionsChanged)
        exportFilenameBox.addSubview(outputFormat)
        copyImageButton = button("Copy image", frame: .zero, parent: exportBar) {
            [weak self] in self?.copyEditedImage()
        }
        copyImageButton.toolTip = "Copy the edited image to the clipboard. Does not save a file."
        copyImageButton.icon = .shipping("copy")
        showInFolderButton = button("Show in Folder", frame: .zero, parent: exportBar) {
            [weak self] in self?.revealSavedFile()
        }
        showInFolderButton.isHidden = true
        exportStatus.setAccessibilityLabel("Export status")
        exportHint.setAccessibilityLabel("Export hint")
        for label in [exportStatus, exportHint] {
            // Shipping's status text is selectable. Selecting swaps in the
            // field editor: keep the label's colour and line height, and clip
            // it to the label so it cannot wrap over the buttons.
            label.isSelectable = true; label.allowsEditingTextAttributes = true
            label.clipsToBounds = true
            label.maximumNumberOfLines = 0
            exportBar.addSubview(label)
        }
        exportStatus.cell?.truncatesLastVisibleLine = true
        saveAsNewSwitch.tokens = tokens
        saveAsNewSwitch.toolTip = "Save as a new file and leave the original untouched"
        saveAsNewSwitch.target = self; saveAsNewSwitch.action = #selector(saveAsNewChanged)
        exportBar.addSubview(saveAsNewSwitch)
        exportSaveButton = button("Save", frame: .zero, parent: exportBar) { [weak self] in self?.saveExport() }
        exportSaveButton.solid = true
        exportSaveButton.cornerRadius = 16
        exportSaveButton.icon = .shipping("save")
        for action in [copyImageButton!, showInFolderButton!, exportSaveButton!] {
            action.textSize = tokens.number("text-sm"); action.iconSide = 14
        }
        updateOutputOptionControls()
    }

    /// Shipping sidebar Layers section, shown above Properties whatever the
    /// tool: the heading (title, count pill, Add image layer), then 54pt rows
    /// with a grip, live preview, name and kind and eye/lock/⋯ quick actions.
    /// Rows drag to reorder and image rows rename on double-click. The
    /// selected layer's properties live in their own panel below.
    private var layersTitle: NSTextField?
    private func buildLayersPanel() {
        let headingHeight = Self.layersHeadingHeight
        let title = NSTextField(labelWithString: EditorChrome.text("layers", "title"))
        title.font = .capturesUI(ofSize: tokens.number("text-md"), weight: .semibold)
        title.frame = NSRect(x: 0, y: 6, width: 56, height: 18)
        title.textColor = tokens.color("text")
        title.sizeToFit(); title.frame.origin.y = (headingHeight - title.frame.height) / 2
        layersPanel.addSubview(title); layersTitle = title
        layerCount.font = .capturesMono(ofSize: tokens.number("text-2xs"), weight: .regular)
        layerCount.alignment = .center
        layerCount.sizeToFit()
        layerCountPill.wantsLayer = true
        layerCountPill.layer?.cornerRadius = 9.5
        layerCountPill.frame = NSRect(x: title.frame.maxX + tokens.number("s-3"), y: (headingHeight - 19) / 2,
                                      width: 19, height: 19)
        layerCount.frame = NSRect(x: 0, y: (19 - layerCount.frame.height) / 2,
                                  width: 19, height: layerCount.frame.height)
        layerCount.setAccessibilityLabel("Layer count")
        layerCountPill.addSubview(layerCount)
        layersPanel.addSubview(layerCountPill)
        addLayerButton = button("", frame: NSRect(x: Self.contentWidth - 30, y: (headingHeight - 30) / 2,
                                                  width: 30, height: 30),
                                parent: layersPanel) { [weak self] in self?.chooseImage() }
        addLayerButton.quiet = true; addLayerButton.icon = .shipping("plus")
        addLayerButton.autoresizingMask = [.minXMargin]
        addLayerButton.setAccessibilityLabel(EditorChrome.text("layers", "add"))
        addLayerButton.toolTip = EditorChrome.text("layers", "add")
        layerHeadingRule.wantsLayer = true
        layerHeadingRule.frame = NSRect(x: 0, y: headingHeight - 1, width: Self.panelWidth, height: 1)
        layerHeadingRule.autoresizingMask = [.width]
        layersPanel.addSubview(layerHeadingRule)

        let listTop = headingHeight + tokens.number("s-3")
        let scroll = NSScrollView(frame: NSRect(x: 0, y: listTop, width: Self.panelWidth,
                                                height: max(0, layersPanel.bounds.height - listTop)))
        scroll.autoresizingMask = [.width, .height]
        // Overlay scrollers, as in Properties: a legacy scroller would narrow
        // the clip below the rows and cover their lock/⋯ quick actions.
        scroll.hasVerticalScroller = true; scroll.scrollerStyle = .overlay
        scroll.drawsBackground = false
        scroll.useTokenScrollers(tokens)
        layerTable = EditorLayerTable(frame: scroll.bounds)
        layerTable.allowsTypeSelect = false
        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("editor-layer"))
        column.width = Self.contentWidth; layerTable.addTableColumn(column); layerTable.headerView = nil
        // 54pt rows with shipping's 2pt margins (a 58pt pitch).
        layerTable.rowHeight = 56; layerTable.intercellSpacing = NSSize(width: 0, height: 2)
        layerTable.selectionHighlightStyle = .none
        layerTable.backgroundColor = .clear
        layerTable.dataSource = self; layerTable.delegate = self
        layerTable.allowsEmptySelection = true; layerTable.setAccessibilityLabel("Screenshot layers")
        layerTable.contextMenu = { [weak self] row in self?.layerContextMenu(row: row) }
        layerTable.target = self; layerTable.doubleAction = #selector(layerRowDoubleClicked)
        layerTable.registerForDraggedTypes([Self.layerDragType])
        layerTable.setDraggingSourceOperationMask(.move, forLocal: true)
        layerTable.draggingDestinationFeedbackStyle = .gap
        scroll.documentView = layerTable; layersPanel.addSubview(scroll)
        layerListScroll = scroll

        let panelScroll = NSScrollView(frame: layerPropertiesPanel.bounds)
        panelScroll.autoresizingMask = [.width, .height]
        panelScroll.hasVerticalScroller = true; panelScroll.scrollerStyle = .overlay
        panelScroll.useTokenScrollers(tokens)
        panelScroll.drawsBackground = false
        layerContent.frame = NSRect(x: 0, y: 0, width: Self.panelWidth, height: 400)
        panelScroll.documentView = layerContent; layerPropertiesPanel.addSubview(panelScroll)
        // Shipping `.screenshot-properties-heading`: the selected layer's label.
        layerPropertiesHeading.font = .capturesUI(ofSize: tokens.number("text-md"), weight: .semibold)
        layerPropertiesHeading.lineBreakMode = .byTruncatingTail
        layerPropertiesHeading.frame = NSRect(x: 0, y: 14, width: Self.contentWidth, height: 20)
        layerPropertiesHeading.setAccessibilityLabel("Properties heading")
        layerContent.addSubview(layerPropertiesHeading)
        layerPropertiesRule.wantsLayer = true
        layerPropertiesRule.frame = NSRect(x: 0, y: 47, width: Self.panelWidth, height: 1)
        layerContent.addSubview(layerPropertiesRule)

        // Shipping image `.screenshot-number-pair` rows: live Width/Height/X/Y.
        let geometry: [(String, TokenNumberField, String)] = [
            (EditorChrome.layerGeometry("width"), layerWidth, EditorChrome.layerGeometry("width_label")),
            (EditorChrome.layerGeometry("height"), layerHeight, EditorChrome.layerGeometry("height_label")),
            ("X", layerX, EditorChrome.layerGeometry("x_label")),
            ("Y", layerY, EditorChrome.layerGeometry("y_label")),
        ]
        for (index, (text, field, label)) in geometry.enumerated() {
            let x = CGFloat(index % 2) * Self.pairX
            let y = 56 + CGFloat(index / 2) * 58
            layerGeometryLabels.append(panelFieldLabel(text, x: x, y: y, parent: layerContent))
            configure(field, frame: NSRect(x: x, y: y + 22, width: Self.pairWidth, height: 30), label: label,
                      parent: layerContent)
            field.tokens = tokens; field.delegate = self
            if index < 2 {
                field.minimum = { 1 }
                field.maximum = { Self.maximumLayerSize }
            }
            field.stepped = { [weak self] changed in self?.layerGeometryChanged(changed) }
        }
        layerGeometryHint = panelLabel(EditorChrome.layerGeometry("proportional"),
                                       frame: NSRect(x: 0, y: 172, width: Self.contentWidth, height: 34), muted: true,
                                       parent: layerContent)
        buildTextControls(in: layerContent)

        rotationSnapLabel = panelFieldLabel("Shift rotation snap", x: 0, y: 550, parent: layerContent)
        rotationSnapLabel.frame.size.width = Self.contentWidth
        rotationSnapHint = panelLabel(Self.rotationSnapHintText(15),
                                      frame: NSRect(x: 0, y: 610, width: Self.contentWidth, height: 34),
                                      size: tokens.number("text-sm"), muted: true, parent: layerContent)
        layerSectionRule.wantsLayer = true
        layerSectionRule.frame = NSRect(x: 0, y: 650, width: Self.panelWidth, height: 1)
        layerContent.addSubview(layerSectionRule)
        configure(rotationSnap, frame: NSRect(x: 0, y: 574, width: Self.contentWidth, height: 30),
                  label: "Shift rotation snap", parent: layerContent)
        rotationSnap.stringValue = "15"
        rotationSnap.toolTip = "Hold Shift while dragging the rotate handle. Does not edit the document."
        rotationSnap.delegate = self
        rotationSnap.target = self; rotationSnap.action = #selector(rotationSnapChanged)
        rotationSnap.tokens = tokens
        rotationSnap.minimum = { 1 }; rotationSnap.maximum = { 180 }
        rotationSnap.stepped = { [weak self] _ in self?.rotationSnapChanged() }
        annotationControls = EditorAnnotationControls(tokens: tokens, formatter: editorNumberFormatter,
                                                      width: Self.contentWidth)
        // Shipping applies style changes live; a burst in one field is one undo step.
        annotationControls.apply = { [weak self] patch, field in
            guard let self, let layer = self.selectedLayer else { return }
            let key = field.map { "style:\(layer.id):\($0)" } ?? self.liveOnceKey("style")
            self.liveEdit(key: key, request: ["operation": "layer", "id": layer.id,
                "edit": ["action": "annotation_style", "patch": patch]])
        }
        annotationControls.opacityChanged = { [weak self] opacity in
            guard let self, let layer = self.selectedLayer else { return }
            self.liveEdit(key: "opacity:\(layer.id)", request: ["operation": "layer", "id": layer.id,
                "edit": ["action": "opacity", "opacity": opacity]])
        }
        annotationControls.reportError = { [weak self] message in self?.showError(message) }
        annotationControls.resized = { [weak self] height in
            self?.annotationControlsHeight = height
            self?.layoutLayerInspectorTail()
        }
        layerContent.addSubview(annotationControls)
        curveControls = EditorCurveControls(tokens: tokens, width: Self.contentWidth)
        curveControls.apply = { [weak self] edit, gesture in
            guard let self, let id = self.selectedLayer?.id else { return }
            let key = gesture.map { "curve:\(id):pointer:\($0)" } ?? self.liveOnceKey("curve:\(id)")
            self.liveEdit(key: key, request: ["operation": "layer", "id": id,
                "edit": ["action": "curve", "edit": edit]])
        }
        curveControls.resized = { [weak self] _ in self?.layoutLayerInspectorTail() }
        layerContent.addSubview(curveControls)
        pinPropertiesHeading(layerPropertiesHeading, in: layerPropertiesPanel,
                             scroll: panelScroll, height: 48, rule: layerPropertiesRule)
        buildLayerMenu()
        layoutLayerInspectorTail()
    }

    static let layersHeadingHeight: CGFloat = 48
    /// Shipping's 320 px `.screenshot-sidebar` column.
    static let sidebarWidth: CGFloat = 320
    /// Panels start `--s-5` inside the column and run to its edge.
    static let panelInset: CGFloat = 12
    static let panelWidth: CGFloat = sidebarWidth - panelInset
    /// Properties content: the column less its `--s-5` padding on both sides.
    static let contentWidth: CGFloat = sidebarWidth - 2 * panelInset
    /// Shipping `.screenshot-number-pair`: two columns `--s-4` apart.
    static let pairWidth: CGFloat = (contentWidth - 8) / 2
    static let pairX: CGFloat = pairWidth + 8
    /// Shipping `MAX_SCREENSHOT_OUTPUT_DIMENSION` for layer Width/Height.
    static let maximumLayerSize = 16_384.0
    static let layerDragType = NSPasteboard.PasteboardType("es.captur.editor-layer")

    /// Shipping `.screenshot-layer-menu-panel`: Appearance (blend mode and
    /// opacity), image Transform tiles, Arrange, Combine, then Duplicate and
    /// Delete. It floats beside the inspector at the row's ⋯ button.
    private func buildLayerMenu() {
        layerMenuCard.wantsLayer = true
        layerMenuCard.layer?.cornerRadius = tokens.number("r-lg")
        layerMenuCard.layer?.borderWidth = 1
        layerMenuCard.isHidden = true
        layerMenuCard.frame = NSRect(x: 0, y: 0, width: Self.layerMenuWidth, height: 400)
        func sectionTitle(_ key: String) -> NSTextField {
            let label = NSTextField(labelWithString: EditorChrome.layerMenu(key).uppercased())
            label.font = .capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold)
            label.textColor = tokens.color("text-subtle")
            label.identifier = NSUserInterfaceItemIdentifier("editor-subtle")
            layerMenuCard.addSubview(label)
            return label
        }
        func fieldLabel(_ key: String) -> NSTextField {
            let label = NSTextField(labelWithString: EditorChrome.layerMenu(key))
            label.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
            label.textColor = tokens.color("text-muted")
            label.identifier = NSUserInterfaceItemIdentifier("editor-muted")
            layerMenuCard.addSubview(label)
            return label
        }
        func action(_ key: String, icon: String, parent: NSView? = nil,
                    perform: @escaping () -> Void) -> CaptureButton {
            let control = button(EditorChrome.layerMenu(key), frame: .zero, parent: parent ?? layerMenuCard,
                                 action: perform)
            control.icon = .shipping(icon)
            control.toolTip = EditorChrome.layerMenu(key + "_tip")
            control.setAccessibilityLabel(EditorChrome.layerMenu(key))
            return control
        }
        let blendLabel = fieldLabel("blend_mode")
        layerBlendMode.tokens = tokens
        for mode in EditorChrome.blendModes {
            layerBlendMode.addItem(withTitle: mode.label)
            layerBlendMode.lastItem?.representedObject = mode.value
        }
        layerBlendMode.setAccessibilityLabel(EditorChrome.layerMenu("blend_mode"))
        layerBlendMode.bindChange { [weak self] _ in self?.layerBlendModeChanged() }
        layerMenuCard.addSubview(layerBlendMode)
        let opacityLabel = fieldLabel("opacity")
        layerOpacityValue.font = .capturesMonoDigits(ofSize: tokens.number("text-xs"), weight: .regular)
        layerOpacityValue.alignment = .right
        layerOpacityValue.textColor = tokens.color("text-muted")
        layerOpacityValue.identifier = NSUserInterfaceItemIdentifier("editor-muted")
        layerMenuCard.addSubview(layerOpacityValue)
        layerOpacity.tokens = tokens
        layerOpacity.isContinuous = true
        layerOpacity.target = self; layerOpacity.action = #selector(layerOpacityChanged)
        layerOpacity.setAccessibilityLabel(EditorChrome.layerMenu("opacity_label"))
        layerMenuCard.addSubview(layerOpacity)
        rotateLeftButton = action("rotate_left", icon: "rotate-counterclockwise") { [weak self] in
            self?.transformLayer("rotate-counterclockwise", message: "Rotating layer left…")
        }
        rotateRightButton = action("rotate_right", icon: "rotate-clockwise") { [weak self] in
            self?.transformLayer("rotate-clockwise", message: "Rotating layer right…")
        }
        flipHorizontalButton = action("flip_horizontal", icon: "flip-horizontal") { [weak self] in
            self?.transformLayer("flip-horizontal", message: "Flipping layer horizontally…")
        }
        flipVerticalButton = action("flip_vertical", icon: "flip-vertical") { [weak self] in
            self?.transformLayer("flip-vertical", message: "Flipping layer vertically…")
        }
        bringFrontButton = action("bring_front", icon: "bring-front") { [weak self] in
            self?.arrangeLayer(front: true)
        }
        sendBackButton = action("send_back", icon: "send-back") { [weak self] in
            self?.arrangeLayer(front: false)
        }
        mergeDownButton = action("merge_down", icon: "merge-down") { [weak self] in
            self?.closeLayerMenu(); self?.combine("merge_down", id: self?.selectedLayer?.id)
        }
        mergeVisibleButton = action("merge_visible", icon: "merge-visible") { [weak self] in
            self?.closeLayerMenu(); self?.combine("merge_visible")
        }
        flattenButton = action("flatten", icon: "flatten") { [weak self] in
            self?.closeLayerMenu(); self?.combine("flatten")
        }
        for control in [bringFrontButton, sendBackButton, mergeDownButton, mergeVisibleButton, flattenButton] {
            control?.quiet = true
        }
        layerMenuFooter.wantsLayer = true
        layerMenuCard.addSubview(layerMenuFooter)
        duplicateButton = action("duplicate", icon: "duplicate", parent: layerMenuFooter) { [weak self] in
            self?.closeLayerMenu(); self?.duplicateLayer()
        }
        deleteButton = action("delete", icon: "trash", parent: layerMenuFooter) { [weak self] in
            self?.closeLayerMenu(); self?.deleteLayer()
        }
        deleteButton.signal = true
        layerMenuSections = [
            (sectionTitle("appearance"), [blendLabel, layerBlendMode, opacityLabel, layerOpacityValue, layerOpacity]),
            (sectionTitle("transform"), [rotateLeftButton!, rotateRightButton!, flipHorizontalButton!,
                                         flipVerticalButton!]),
            (sectionTitle("arrange"), [bringFrontButton!, sendBackButton!]),
            (sectionTitle("combine"), [mergeDownButton!, mergeVisibleButton!, flattenButton!]),
        ]
        for _ in layerMenuSections {
            let rule = Surface(); rule.wantsLayer = true
            layerMenuCard.addSubview(rule); layerMenuRules.append(rule)
        }
        layerMenuCard.setAccessibilityLabel("Layer settings")
    }

    static let layerMenuWidth: CGFloat = 280

    /// Lay out the popover for `image` layers (Transform is image-only) and
    /// return its height.
    @discardableResult private func layoutLayerMenu(image: Bool) -> CGFloat {
        let pad = tokens.number("s-5")
        let inner = Self.layerMenuWidth - 2 * pad
        let gap = tokens.number("s-4")
        var y: CGFloat = 0
        for (index, section) in layerMenuSections.enumerated() {
            let visible = index != 1 || image
            section.title.isHidden = !visible
            section.views.forEach { $0.isHidden = !visible }
            layerMenuRules[index].isHidden = !visible
            guard visible else { continue }
            y += pad
            section.title.frame = NSRect(x: pad, y: y, width: inner, height: 12)
            y += 12 + gap
            switch index {
            case 0:
                let views = section.views
                views[0].frame = NSRect(x: pad, y: y, width: inner, height: 16); y += 16 + tokens.number("s-3")
                views[1].frame = NSRect(x: pad, y: y, width: inner, height: tokens.number("h-md"))
                y += tokens.number("h-md") + gap
                views[2].frame = NSRect(x: pad, y: y, width: inner / 2, height: 16)
                views[3].frame = NSRect(x: pad + inner / 2, y: y, width: inner / 2, height: 16)
                y += 16 + tokens.number("s-3")
                views[4].frame = NSRect(x: pad, y: y, width: inner, height: 20); y += 20
            case 1:
                let tile = (inner - tokens.number("s-3")) / 2
                for (tileIndex, view) in section.views.enumerated() {
                    view.frame = NSRect(x: pad + CGFloat(tileIndex % 2) * (tile + tokens.number("s-3")),
                                        y: y + CGFloat(tileIndex / 2) * (36 + tokens.number("s-3")),
                                        width: tile, height: 36)
                }
                y += 2 * 36 + tokens.number("s-3")
            default:
                for (actionIndex, view) in section.views.enumerated() {
                    view.frame = NSRect(x: pad, y: y + CGFloat(actionIndex) * 36, width: inner, height: 34)
                }
                y += CGFloat(section.views.count) * 36 - 2
            }
            y += pad
            layerMenuRules[index].frame = NSRect(x: 0, y: y - 1, width: Self.layerMenuWidth, height: 1)
        }
        let footerPad = tokens.number("s-4")
        duplicateButton.frame = NSRect(x: footerPad, y: footerPad, width: Self.layerMenuWidth - 2 * footerPad,
                                       height: 34)
        deleteButton.frame = duplicateButton.frame.offsetBy(dx: 0, dy: 34 + tokens.number("s-2"))
        layerMenuFooter.frame = NSRect(x: 0, y: y, width: Self.layerMenuWidth,
                                       height: deleteButton.frame.maxY + footerPad)
        return layerMenuFooter.frame.maxY
    }

    /// Open (or, for the same layer, close) the ⋯ settings popover beside the
    /// inspector, top-aligned with the row, like shipping.
    func toggleLayerMenu(id: String) {
        if layerMenuID == id { closeLayerMenu(); return }
        guard let layers = state.snapshot?.layers, let row = layers.firstIndex(where: { $0.id == id }) else { return }
        finishLayerRename(commit: true)
        activateTool(section: Section.layers, shape: nil)
        selectLayerRow(id: id)
        layerMenuID = id
        publishLayerMenu()
        let height = layoutLayerMenu(image: layers[row].kind == .image)
        let rowRect = root.convert(layerTable.rect(ofRow: row), from: layerTable)
        let maximumTop = root.bounds.height - 8 - height
        let top = max(chromeTop + 8, min(rowRect.minY, maximumTop))
        let left = max(8, layersPanel.frame.minX - 8 - Self.layerMenuWidth)
        layerMenuCard.frame = NSRect(x: left, y: top, width: Self.layerMenuWidth, height: height)
        layerMenuCard.isHidden = false
        lastLayerRowKeys = []
        layerTable.reloadData(forRowIndexes: IndexSet(integer: row), columnIndexes: IndexSet(integer: 0))
        if layerMenuMonitor == nil {
            layerMenuMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .keyDown]) {
                [weak self] event in
                guard let self, self.layerMenuID != nil, event.window === self.window else { return event }
                if event.type == .keyDown {
                    guard event.keyCode == 53 else { return event }
                    self.closeLayerMenu(); return nil
                }
                let point = self.root.convert(event.locationInWindow, from: nil)
                if !self.layerMenuCard.frame.contains(point) && !self.layerMenuTriggerContains(point) {
                    self.closeLayerMenu()
                }
                return event
            }
        }
    }

    private func layerMenuTriggerContains(_ point: NSPoint) -> Bool {
        guard let id = layerMenuID, let row = state.snapshot?.layers.firstIndex(where: { $0.id == id }),
              let cell = layerTable.view(atColumn: 0, row: row, makeIfNecessary: false) as? EditorLayerCell else {
            return false
        }
        return root.convert(cell.menuButton.bounds, from: cell.menuButton).contains(point)
    }

    func closeLayerMenu() {
        guard layerMenuID != nil else { return }
        let id = layerMenuID
        layerMenuID = nil
        layerMenuCard.isHidden = true
        if let layerMenuMonitor { NSEvent.removeMonitor(layerMenuMonitor) }
        layerMenuMonitor = nil
        if let row = state.snapshot?.layers.firstIndex(where: { $0.id == id }) {
            lastLayerRowKeys = []
            layerTable.reloadData(forRowIndexes: IndexSet(integer: row), columnIndexes: IndexSet(integer: 0))
        }
    }

    /// Current values for the open popover.
    private func publishLayerMenu() {
        guard let id = layerMenuID, let layer = state.snapshot?.layers.first(where: { $0.id == id }) else {
            closeLayerMenu(); return
        }
        if let item = layerBlendMode.itemArray.firstIndex(where: { $0.representedObject as? String == layer.blendMode }) {
            layerBlendMode.selectItem(at: item)
        }
        if window.firstResponder !== layerOpacity { layerOpacity.doubleValue = layer.opacity }
        layerOpacityValue.stringValue = "\(Int(layerOpacity.doubleValue.rounded()))%"
        publishLayerMenuStates()
    }

    /// Enabled states for the popover's actions: its layer while open, else
    /// the selection (Command-D and Delete use Duplicate and Delete).
    private func publishLayerMenuStates() {
        guard let duplicateButton else { return }
        let snapshot = state.snapshot
        let id = layerMenuID ?? selectedLayerID
        let index = id.flatMap { id in snapshot?.layers.firstIndex { $0.id == id } }
        let layer = index.flatMap { snapshot?.layers[$0] }
        let ready = layerActionsShown
        layerBlendMode.isEnabled = ready && layer != nil
        layerOpacity.isEnabled = snapshot != nil && inlineTextInput == nil && layer != nil
        for control in [rotateLeftButton, rotateRightButton, flipHorizontalButton, flipVerticalButton] {
            control?.isEnabled = ready && layer?.kind == .image
        }
        // Shipping disables arrange for locked layers and the layer already there.
        let count = snapshot?.layers.count ?? 0
        bringFrontButton.isEnabled = ready && layer?.locked == false && (index ?? 0) > 0
        sendBackButton.isEnabled = ready && layer?.locked == false && (index ?? count) < count - 1
        mergeDownButton.isEnabled = ready && layer.map { snapshot?.mergeDownIDs.contains($0.id) == true } == true
        mergeVisibleButton.isEnabled = ready && snapshot?.canMergeVisible == true
        flattenButton.isEnabled = ready && snapshot?.canFlatten == true
        duplicateButton.isEnabled = ready && layer != nil
        deleteButton.isEnabled = ready && layer?.locked == false
    }

    @objc private func layerBlendModeChanged() {
        guard let layer = selectedLayer, layerMenuID == layer.id,
              let mode = layerBlendMode.selectedItem?.representedObject as? String,
              mode != layer.blendMode, layerActionsReady else { return }
        layerCommand(layer, edit: ["action": "blend_mode", "blend_mode": mode],
                     message: "Changing blend mode…", preferredSelection: layer.id)
    }

    @objc private func layerOpacityChanged() {
        guard let layer = selectedLayer, layerMenuID == layer.id else { return }
        let opacity = layerOpacity.doubleValue.rounded()
        layerOpacityValue.stringValue = "\(Int(opacity))%"
        liveEdit(key: "opacity:\(layer.id)", request: ["operation": "layer", "id": layer.id,
            "edit": ["action": "opacity", "opacity": opacity]])
    }

    private func arrangeLayer(front: Bool) {
        guard layerActionsReady, let layer = selectedLayer, !layer.locked else { return }
        layerCommand(layer, edit: ["action": "arrange", "front": front],
                     message: front ? "Bringing layer to front…" : "Sending layer to back…",
                     preferredSelection: layer.id)
    }

    /// Select a row as a click does: the Select tool and that layer.
    private func selectLayerRow(id: String) {
        guard let row = state.snapshot?.layers.firstIndex(where: { $0.id == id }) else { return }
        if layerTable.selectedRow != row {
            layerTable.selectRowIndexes(IndexSet(integer: row), byExtendingSelection: false)
        }
    }

    @objc private func layerRowDoubleClicked() {
        guard let layers = state.snapshot?.layers, layers.indices.contains(layerTable.clickedRow) else { return }
        beginLayerRename(id: layers[layerTable.clickedRow].id)
    }

    /// Shipping double-click rename: image layers only, in place in the row.
    func beginLayerRename(id: String) {
        guard layerActionsReady, let layers = state.snapshot?.layers,
              let row = layers.firstIndex(where: { $0.id == id }), layers[row].kind == .image else { return }
        closeLayerMenu()
        activateTool(section: Section.layers, shape: nil)
        selectLayerRow(id: id)
        renamingLayerID = id
        lastLayerRowKeys = []
        layerTable.reloadData(forRowIndexes: IndexSet(integer: row), columnIndexes: IndexSet(integer: 0))
        if let cell = layerTable.view(atColumn: 0, row: row, makeIfNecessary: true) as? EditorLayerCell {
            window.makeFirstResponder(cell.renameField)
            cell.renameField.currentEditor()?.selectAll(nil)
        }
    }

    /// Enter or leaving the field renames; Escape cancels.
    func finishLayerRename(commit: Bool) {
        guard let id = renamingLayerID else { return }
        let row = state.snapshot?.layers.firstIndex(where: { $0.id == id })
        let field = row.flatMap { layerTable.view(atColumn: 0, row: $0, makeIfNecessary: false) as? EditorLayerCell }?
            .renameField
        let name = (field?.currentEditor()?.string ?? field?.stringValue ?? "")
            .trimmingCharacters(in: .whitespacesAndNewlines)
        renamingLayerID = nil
        if let row {
            lastLayerRowKeys = []
            layerTable.reloadData(forRowIndexes: IndexSet(integer: row), columnIndexes: IndexSet(integer: 0))
        }
        if field?.currentEditor() != nil { window.makeFirstResponder(layerTable) }
        guard commit, !name.isEmpty, let layer = state.snapshot?.layers.first(where: { $0.id == id }),
              name != layer.name else { return }
        layerCommand(layer, edit: ["action": "rename", "name": name], message: "Renaming layer…",
                     preferredSelection: id)
    }

    /// Shipping live Width/Height/X/Y: each field's burst is one undo step.
    private func layerGeometryChanged(_ field: NSTextField) {
        guard let layer = selectedLayer, layer.kind == .image, !layer.locked,
              let value = number(field), value.isFinite else { return }
        let name: String
        if field === layerWidth { name = "width" } else if field === layerHeight { name = "height" }
        else if field === layerX { name = "x" } else if field === layerY { name = "y" } else { return }
        if name == "width" || name == "height" {
            guard (1...Self.maximumLayerSize).contains(value) else { return }
        }
        liveEdit(key: "geometry:\(layer.id):\(name)", request: ["operation": "layer", "id": layer.id,
            "edit": ["action": "geometry", name: value]])
    }

    private func liveEdit(key: String, request: [String: Any]) {
        guard !draining else { return }
        if let last = liveQueue.last, last.key == key {
            liveQueue[liveQueue.count - 1].request = request
        } else {
            liveQueue.append((key, request))
        }
        flushLiveQueue()
    }

    /// A key for one discrete live change: its own undo step, in order.
    private func liveOnceKey(_ kind: String) -> String {
        liveSerial += 1
        return "\(kind):once:\(liveSerial)"
    }

    private func flushLiveQueue() {
        guard !liveQueue.isEmpty, state.snapshot != nil, !state.busy, inlineTextInput == nil else { return }
        let next = liveQueue.removeFirst()
        command(["operation": "live", "key": next.key, "request": next.request],
                message: "Applying changes…", preferredSelection: selectedLayerID,
                preserveStagedTextOnFailure: true)
    }

    @objc private func changeSection() {
        cancelCrop()
        cancelDrawing()
        cancelViewportPan()
        updatePropertiesPanels()
        if sectionControl.selectedSegment != Section.layers { closeLayerMenu(); finishLayerRename(commit: true) }
        layoutLayerInspectorTail()
        // The export bar and its encoded preview do not depend on the section.
        changeOutputPreview()
        updateDrawing()
        // Shipping has no Crop section apart from the Crop tool.
        if sectionControl.selectedSegment == Section.geometry { beginCrop() }
    }

    private func updatePropertiesPanels() {
        let active = sectionControl.selectedSegment
        let section = active == Section.draw && selectedLayer != nil ? Section.layers : active
        geometryPanel.isHidden = section != Section.geometry
        layerPropertiesPanel.isHidden = section != Section.layers
        drawPanel.isHidden = section != Section.draw
    }

    @objc private func changeEraserMode() {
        let modes: [EditorDrawOverlay.Shape] = [.wand, .erase, .restore]
        guard modes.indices.contains(eraserMode.selectedSegment) else { return }
        activateTool(section: Section.draw, shape: modes[eraserMode.selectedSegment])
    }

    /// Choose a drawing tool as the rail, its Shapes flyout or Eraser mode do.
    func selectDrawTool(_ shape: EditorDrawOverlay.Shape) {
        guard state.snapshot != nil else { return }
        activateTool(section: Section.draw, shape: shape)
    }

    private func changeDrawTool() {
        cancelDrawing()
        drawOverlay.shape = drawShape
        if drawOverlay.shape == .wand || drawOverlay.shape.isBackgroundBrush {
            lastBackgroundTool = drawOverlay.shape
        }
        if isGroupedShape(drawOverlay.shape) { lastGroupedShape = drawOverlay.shape }
        publishDrawToolControls()
        updateToolRail()
    }

    private func isGroupedShape(_ shape: EditorDrawOverlay.Shape) -> Bool {
        [.rectangle, .ellipse, .line, .triangle, .diamond, .star].contains(shape)
    }

    private var toolShowsTransformChrome: Bool {
        sectionControl.selectedSegment == Section.layers
            || (sectionControl.selectedSegment == Section.draw
                && (isGroupedShape(drawShape) || drawShape == .arrow))
    }

    /// Shipping `.screenshot-tool-rail`, in `captures_app::editor_chrome` order.
    /// layoutEditor() places the buttons in the rail column.
    private func buildToolRail() {
        let icons: [String: CaptureButtonIcon] = [
            "v": .editorSelect, "c": .editorCrop, "t": .editorText, "shapes": .editorShapes,
            "a": .editorArrow, "p": .editorPen, "b": .editorBackground,
        ]
        let side = EditorChrome.metric("rail_button")
        for tool in EditorChrome.rail {
            let key = tool.key
            let control = CaptureButton("", frame: NSRect(x: 0, y: 0, width: side, height: side),
                                        tokens: tokens) { [weak self] in self?.chooseRailTool(key) }
            control.icon = icons[key]
            control.toolTip = tool.name
            control.setAccessibilityLabel(tool.name)
            control.highlightChanged = { [weak self] button, visible in self?.showRailTip(button, visible) }
            toolRailButtons.append((key, control))
            root.addSubview(control)
        }
        // Shipping `.screenshot-tool-flyout`: the grouped shapes in three
        // 44 pt columns beside the rail. build() adds it above other chrome.
        let flyout = EditorShapePicker(tokens: tokens, shapes: EditorChrome.shapes, flyout: true)
        flyout.isHidden = true
        flyout.chosen = { [weak self] key in
            self?.showShapeFlyout(false)
            self?.chooseGroupedShape(key)
            self?.window.makeFirstResponder(self?.toolRailButtons.first(where: { $0.key == "shapes" })?.button)
        }
        shapeFlyout = flyout
    }

    /// Show the Shapes flyout beside its rail button, vertically centred and
    /// kept inside the window, or hide it. While it shows, a click outside it
    /// or Escape closes it.
    func showShapeFlyout(_ visible: Bool) {
        guard let flyout = shapeFlyout else { return }
        let anchor = toolRailButtons.first(where: { $0.key == "shapes" })?.button
        guard visible, let anchor else {
            flyout.isHidden = true
            if let monitor = shapeFlyoutMonitor { NSEvent.removeMonitor(monitor); shapeFlyoutMonitor = nil }
            return
        }
        let size = flyout.pickerSize(width: 0)
        let y = min(max(0, anchor.frame.midY - size.height / 2), max(0, root.bounds.height - size.height))
        flyout.frame = NSRect(x: anchor.frame.maxX + 10, y: y, width: size.width, height: size.height)
        flyout.current = (isGroupedShape(drawShape) ? drawShape : lastGroupedShape).rawValue
        flyout.isHidden = false
        railTip.isHidden = true
        window.makeFirstResponder(flyout.buttons.first(where: { $0.key == flyout.current })?.button)
        guard shapeFlyoutMonitor == nil else { return }
        shapeFlyoutMonitor = NSEvent.addLocalMonitorForEvents(matching: [.leftMouseDown, .rightMouseDown, .keyDown]) {
            [weak self] event in
            guard let self, let flyout = self.shapeFlyout, !flyout.isHidden else { return event }
            guard event.window === self.window else { self.showShapeFlyout(false); return event }
            if event.type == .keyDown {
                return self.handleShapeFlyoutKey(event) ? nil : event
            }
            let point = self.root.convert(event.locationInWindow, from: nil)
            let button = self.toolRailButtons.first(where: { $0.key == "shapes" })?.button
            if !flyout.frame.contains(point) && button?.frame.contains(point) != true { self.showShapeFlyout(false) }
            return event
        }
    }

    /// Shipping Shapes menu: focus moves through a wrapping three-column grid;
    /// navigation alone never chooses a shape or edits the document.
    private func handleShapeFlyoutKey(_ event: NSEvent) -> Bool {
        guard event.modifierFlags.intersection([.command, .control, .option]).isEmpty,
              let flyout = shapeFlyout,
              let anchor = toolRailButtons.first(where: { $0.key == "shapes" })?.button,
              anchor.isEnabled else { return false }
        if flyout.isHidden {
            guard window.firstResponder === anchor,
                  [123, 124, 125, 126, 36, 76, 49].contains(event.keyCode) else { return false }
            chooseRailTool("shapes")
            return !flyout.isHidden
        }
        let index = flyout.buttons.firstIndex(where: { window.firstResponder === $0.button })
            ?? flyout.buttons.firstIndex(where: { $0.key == flyout.current }) ?? 0
        let next: Int
        switch event.keyCode {
        case 53, 48: // Escape / Tab (including Shift+Tab)
            showShapeFlyout(false)
            window.makeFirstResponder(anchor)
            return true
        case 36, 76, 49: // Return / keypad Enter / Space
            flyout.buttons[index].button.performClick(nil)
            return true
        case 123: next = index - 1
        case 124: next = index + 1
        case 125: next = index + 3
        case 126: next = index - 3
        case 115: next = 0 // Home
        case 119: next = flyout.buttons.count - 1 // End
        default: return false
        }
        window.makeFirstResponder(flyout.buttons[(next + flyout.buttons.count) % flyout.buttons.count].button)
        return true
    }

    private func chooseRailTool(_ key: String) {
        // The rail's enabled state (`updateToolRail`): an enabled button acts.
        guard state.snapshot != nil, !controlsBusy || inlineTextInput != nil,
              !draining, !importLoading, window.attachedSheet == nil else { return }
        if key == "shapes" {
            let open = shapeFlyout?.isHidden == false
            activateTool(section: Section.draw, shape: lastGroupedShape)
            showShapeFlyout(!open)
            if open { window.makeFirstResponder(toolRailButtons.first(where: { $0.key == "shapes" })?.button) }
            return
        } else {
            showShapeFlyout(false)
            window.makeFirstResponder(nil)
            _ = activateToolShortcut(key)
        }
        if inlineTextInput == nil { focusActiveCanvas() }
    }

    private func focusActiveCanvas() {
        switch sectionControl.selectedSegment {
        case Section.draw: window.makeFirstResponder(drawOverlay)
        case Section.layers: window.makeFirstResponder(selectionOverlay)
        default: window.makeFirstResponder(cropOverlay)
        }
    }

    private func updateToolRail() {
        for (key, button) in toolRailButtons {
            let selected: Bool
            switch key {
            case "v": selected = sectionControl?.selectedSegment == Section.layers
            case "c": selected = sectionControl?.selectedSegment == Section.geometry && cropActive
            case "shapes": selected = sectionControl?.selectedSegment == Section.draw && isGroupedShape(drawOverlay.shape)
            case "b": selected = sectionControl?.selectedSegment == Section.draw && (drawOverlay.shape == .wand || drawOverlay.shape.isBackgroundBrush)
            default:
                let shape: EditorDrawOverlay.Shape = key == "t" ? .text : key == "a" ? .arrow : .pen
                selected = sectionControl?.selectedSegment == Section.draw && drawOverlay.shape == shape
            }
            button.isEnabled = state.snapshot != nil && (!controlsBusy || inlineTextInput != nil)
                && !draining && !importLoading && window.attachedSheet == nil
            button.selected = selected; button.primary = selected
            button.setAccessibilityValue(selected ? 1 : 0)
            if key == "shapes" {
                let names: [EditorDrawOverlay.Shape: String] = [
                    .rectangle: "rectangle", .ellipse: "ellipse", .line: "line",
                    .triangle: "triangle", .diamond: "diamond", .star: "star",
                ]
                let current = isGroupedShape(drawOverlay.shape) ? drawOverlay.shape : lastGroupedShape
                let tooltip = EditorChrome.shapesTooltip(names[current] ?? "rectangle")
                if button.toolTip != tooltip { button.toolTip = tooltip }
                shapeFlyout?.current = current.rawValue
                shapeFlyout?.isEnabled = button.isEnabled
                if !button.isEnabled { showShapeFlyout(false) }
            }
            button.needsDisplay = true
        }
    }

    @objc private func wandContiguousChanged() { publishDrawToolControls() }

    private func publishDrawToolControls() {
        guard let eraserMode else { return }
        let shape = drawShape
        // Shipping's properties heading names the active tool.
        drawHeading?.stringValue = EditorChrome.toolLabel(
            shape == .text ? "t" : shape == .arrow ? "a" : shape.rawValue)
        let wand = shape == .wand
        let brush = shape.isBackgroundBrush
        eraserMode.isHidden = !(wand || brush)
        eraserMode.selectedSegment = wand ? 0 : shape == .erase ? 1 : shape == .restore ? 2 : -1
        let creatingText = shape == .text
        let creatingDrawing = !wand && !brush && !creatingText
        wandTolerance?.isHidden = !wand; wandContiguous.isHidden = !wand
        brushSize?.isHidden = !brush; brushSoftness?.isHidden = !brush
        // Like shipping, only the Eraser section carries intro and hint copy.
        drawIntro?.isHidden = !(wand || brush)
        drawHelper.isHidden = !(wand || brush)
        drawHelper.stringValue = wand
            ? EditorInspectorCopy.eraser(wandContiguous.state == .on ? "wand_contiguous_hint" : "wand_everywhere_hint")
            : EditorInspectorCopy.eraser(shape == .erase ? "erase_hint" : "restore_hint")
        // Shipping previews only the Erase/Restore brush; drawing tools show no
        // sample artwork (removed from shipping in #1076). The brush sliders
        // move down below it.
        drawToolPreview.isHidden = !brush
        let shift = brush ? drawPreviewShift : 0
        for view in drawToolPreview.superview?.subviews ?? [] {
            guard let base = drawControlBaseY[ObjectIdentifier(view)] else { continue }
            view.frame.origin.y = base + shift
        }
        if brush { drawToolPreview.frame.origin.y = Self.drawPreviewTop }
        drawingStrokeWidth?.value = currentDrawingStrokeWidth
        drawOverlay.annotationStrokeWidth = CGFloat(currentDrawingStrokeWidth)
        let defaultsBottom = layoutDrawingDefaults(drawing: creatingDrawing, text: creatingText)
        refreshDrawToolPreview()
        if shape != .wand { hideWandLoupe() }
        // Each tool's rows end at a fixed, font-independent offset.
        let bottom: CGFloat
        if wand {
            drawHelper.frame.origin.y = 192 + 24 + 8
            bottom = drawHelper.frame.maxY
        } else if brush {
            drawHelper.frame.origin.y = 194 + EditorMarkedSlider.height + 8 + shift
            bottom = drawHelper.frame.maxY
        } else {
            bottom = defaultsBottom
        }
        drawHelper.superview?.frame.size.height = bottom + 8
        refreshDefaultShadowFields()
    }

    /// Shipping's drawing-tool (`drawing`) or new-text (`text`) rows from the
    /// top of the section, `--s-5` apart; hidden rows take no space. Returns
    /// the last row's bottom.
    private func layoutDrawingDefaults(drawing: Bool, text: Bool) -> CGFloat {
        let shape = drawShape
        let closed = [.rectangle, .ellipse, .triangle, .diamond, .star].contains(shape)
        let grouped = drawing && isGroupedShape(shape)
        let stroked = drawing && (!closed || drawingStroke.state == .on)
        let filled = drawing && closed && drawingFill.state == .on
        let shadowed = (drawing || text) && drawingDropShadow.state == .on
        let gap: CGFloat = 12, label: CGFloat = 22
        var y = Self.drawDefaultsTop
        shapePicker?.isHidden = !grouped
        if grouped, let picker = shapePicker {
            picker.current = shape.rawValue
            picker.frame.origin = NSPoint(x: 0, y: y); y = picker.frame.maxY + gap
        }
        createTextControls.forEach { $0.isHidden = !text }
        if text, createTextControls.count == 4 {
            createTextControls[0].frame.origin.y = y
            createTextPreset.frame.origin.y = y + label; y = createTextPreset.frame.maxY + gap
            createTextControls[2].frame.origin.y = y
            createTextSize.frame.origin.y = y + label; y = createTextSize.frame.maxY + gap
        }
        drawingStroke.isHidden = !(drawing && closed)
        if drawing && closed { drawingStroke.frame.origin.y = y; y = drawingStroke.frame.maxY + gap }
        // Shipping names the stroke color "Color" for open tools.
        let strokeLegend = EditorColors.text(closed ? "stroke_color" : "color")
        drawingStrokeColorLabel?.stringValue = strokeLegend
        drawingStrokeColor?.relabel(strokeLegend)
        drawingStrokeColorLabel?.isHidden = !stroked; drawingStrokeColor?.isHidden = !stroked
        drawingStrokeWidth?.isHidden = !stroked
        if stroked, let legend = drawingStrokeColorLabel, let swatches = drawingStrokeColor,
           let strokeWidth = drawingStrokeWidth {
            legend.frame.origin.y = y; swatches.frame.origin.y = y + label; y = swatches.frame.maxY + gap
            strokeWidth.frame.origin.y = y; y = strokeWidth.frame.maxY + gap
        }
        drawingOpacity?.isHidden = !drawing
        if drawing, let opacity = drawingOpacity { opacity.frame.origin.y = y; y = opacity.frame.maxY + gap }
        drawingFill.isHidden = !(drawing && closed)
        if drawing && closed { drawingFill.frame.origin.y = y; y = drawingFill.frame.maxY + gap }
        drawingFillColorLabel?.isHidden = !filled; drawingFillColor?.isHidden = !filled
        if filled, let legend = drawingFillColorLabel, let swatches = drawingFillColor {
            legend.frame.origin.y = y; swatches.frame.origin.y = y + label; y = swatches.frame.maxY + gap
        }
        // Shipping's new-text section shares the drawing defaults' Drop shadow.
        drawingDropShadow.isHidden = !(drawing || text)
        if drawing || text { drawingDropShadow.frame.origin.y = y; y = drawingDropShadow.frame.maxY + gap }
        drawingShadowSettings?.isHidden = !shadowed
        if shadowed, let settings = drawingShadowSettings {
            settings.frame.origin = NSPoint(x: EditorDropShadowFields.indent, y: y); y = settings.frame.maxY + gap
        }
        return y - gap
    }

    /// Shipping's grouped-shape picker switches the tool like the flyout.
    private func chooseGroupedShape(_ key: String) {
        guard let shape = EditorDrawOverlay.Shape(rawValue: key), isGroupedShape(shape),
              state.snapshot != nil, !state.busy || inlineTextInput != nil,
              !draining, !importLoading, window.attachedSheet == nil else {
            shapePicker?.current = drawShape.rawValue; return
        }
        activateTool(section: Section.draw, shape: shape)
        if inlineTextInput == nil { focusActiveCanvas() }
    }

    /// Shipping `BrushPreview`: the Erase/Restore brush dab.
    private func refreshDrawToolPreview() {
        guard !drawToolPreview.isHidden else { return }
        drawToolPreview.update(NativeDrawToolPreview.brush(size: brushSize?.value ?? 28,
                                                           softness: brushSoftness?.value ?? 18))
    }

    /// Shipping Trim edges preview: shown while the enabled button is hovered
    /// or focused, following each new snapshot.
    func refreshTrimPreview() {
        let snapshot = state.snapshot
        trimPreviewView.canvasSize = snapshot.map { NSSize(width: $0.width, height: $0.height) } ?? .zero
        trimPreviewView.trimPreview = trimHighlighted && trimButton?.isEnabled == true
            ? snapshot?.trimPreview : nil
    }

    /// Shipping `WandColorLoupe`: sample the image under the Wand crosshair on
    /// the session queue (one request at a time, latest point wins).
    private func wandHover(_ point: NSPoint?) {
        guard let point, drawShape == .wand, drawOverlay.drawingEnabled, state.snapshot != nil,
              !drawOverlay.isViewportPanning, drawOverlay.presentedImageRect.contains(point) else {
            hideWandLoupe(); return
        }
        let request = (canvas: drawOverlay.canvasPoint(for: point),
                       cursor: root.convert(point, from: drawOverlay))
        if wandLoupeInFlight { wandLoupeQueued = request; return }
        requestWandLoupe(request)
    }

    private func requestWandLoupe(_ request: (canvas: CGPoint, cursor: CGPoint)) {
        wandLoupeInFlight = true
        let generation = wandLoupeGeneration
        worker.wandLoupe(at: request.canvas) { [weak self] loupe in
            guard let self else { return }
            self.wandLoupeInFlight = false
            if generation == self.wandLoupeGeneration {
                if let loupe { self.showWandLoupe(loupe, cursor: request.cursor) } else { self.wandLoupeView.hide() }
            }
            if let next = self.wandLoupeQueued {
                self.wandLoupeQueued = nil
                self.requestWandLoupe(next)
            }
        }
    }

    private func showWandLoupe(_ loupe: NativeWandLoupe, cursor: CGPoint) {
        guard drawShape == .wand, drawOverlay.drawingEnabled else { hideWandLoupe(); return }
        if wandLoupeView.superview !== root { root.addSubview(wandLoupeView) }
        let origin = NativeWandLoupe.position(cursor: cursor, viewport: root.bounds.size) ?? cursor
        wandLoupeView.show(loupe, circleOrigin: origin)
    }

    private func hideWandLoupe() {
        wandLoupeGeneration += 1
        wandLoupeQueued = nil
        wandLoupeView.hide()
    }

    @objc private func outputOptionsChanged() {
        if outputQuality.indexOfSelectedItem != lastQualityIndex {
            // Shipping `applyQualityMode`: a new mode shows the comparison
            // again; Preserve also recentres its split.
            lastQualityIndex = outputQuality.indexOfSelectedItem
            comparisonDismissed = false
            if lastQualityIndex == 0 { compareView?.split = 0.5 }
        }
        invalidateOutput()
        updateOutputOptionControls()
        // A different encoding is no longer the file that was just saved.
        exportInputsChanged(clearsSaved: true)
        updateControls()
    }

    /// Switching units converts the typed value, as shipping does.
    @objc private func outputMaximumUnitChanged() {
        guard let unit = RecordingFileSizeUnit(rawValue: outputMaximumUnit.indexOfSelectedItem),
              unit != maximumUnit else { return }
        if let bytes = maximumUnit.bytes(outputMaximumSize.stringValue) {
            outputMaximumSize.stringValue = unit.value(bytes)
        }
        maximumUnit = unit
        invalidateOutput()
        exportInputsChanged(clearsSaved: false)
        updateControls()
    }

    @objc private func outputSizeModeChanged() {
        if outputSizeMode.indexOfSelectedItem == 3, let snapshot = state.snapshot {
            outputWidth.stringValue = format(snapshot.width)
            outputHeight.stringValue = format(snapshot.height)
        }
        publishOutputDimensions()
        invalidateOutput()
        updateOutputOptionControls()
        exportInputsChanged(clearsSaved: false)
        updateControls()
    }

    @objc private func outputAspectLockChanged() {
        publishOutputDimensions()
        updateControls()
    }

    @objc private func rotationSnapChanged() {
        let value = number(rotationSnap) ?? selectionOverlay.rotationSnapDegrees
        let degrees = min(180, max(1, value.rounded()))
        rotationSnap.stringValue = format(degrees)
        selectionOverlay.rotationSnapDegrees = degrees
        rotationSnapHint?.stringValue = Self.rotationSnapHintText(degrees)
    }

    /// Shipping's hint under Shift rotation snap.
    /// Shipping `textStylePreset` (shared `editor_text::text_style_preset_id`):
    /// the named treatment the selected text's style picker shows.
    static func textStylePresetID(_ style: NativeTextStyle) -> String {
        let plated = style.background != nil
        if style.outlined && !plated { return "outlined" }
        if plated {
            if style.roundedBackground { return "rounded-box" }
            return style.fontFamily == "mono" ? "mono-box" : "box"
        }
        switch style.fontFamily {
        case "rounded": return "rounded"
        case "mono": return "mono"
        default: return "standard"
        }
    }

    static func rotationSnapHintText(_ degrees: Double) -> String {
        "Hold Shift while dragging the rotate handle to snap in \(Int(degrees))° increments."
    }

    func controlTextDidBeginEditing(_ notification: Notification) {
        if notification.object as? NSTextField === outputFilename { exportFilenameBox.needsDisplay = true }
    }

    func controlTextDidEndEditing(_ notification: Notification) {
        if notification.object as? NSTextField === outputFilename { exportFilenameBox.needsDisplay = true }
        if notification.object as? NSTextField === rotationSnap { rotationSnapChanged() }
        if let field = notification.object as? NSTextField,
           field.identifier == Self.layerRenameIdentifier, renamingLayerID != nil {
            finishLayerRename(commit: true)
        }
        // A field left mid-edit shows the accepted value again.
        if let field = notification.object as? NSTextField,
           [layerWidth, layerHeight, layerX, layerY].contains(where: { $0 === field }) {
            publishLayerGeometry()
        }
        // Shipping `NumberInput` drafts: leaving a text size clamps a finite
        // out-of-range draft and restores the last value for an empty one.
        if let field = notification.object as? TokenNumberField,
           field === textSize || field === createTextSize, let text = field.committedDraft() {
            field.stringValue = text
            if field === textSize {
                textControlsChanged(field: field.accessibilityLabel() ?? "field")
            } else {
                refreshDefaultShadowFields()
            }
        }
    }

    /// Escape in the inline rename field cancels the rename.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        // Shipping `NumberInput` steps on ArrowUp/ArrowDown while editing.
        if let field = control as? TokenNumberField {
            if commandSelector == #selector(NSResponder.moveUp(_:)) { field.step(up: true); return true }
            if commandSelector == #selector(NSResponder.moveDown(_:)) { field.step(up: false); return true }
            return false
        }
        guard control.identifier == Self.layerRenameIdentifier,
              commandSelector == #selector(NSResponder.cancelOperation(_:)) else { return false }
        finishLayerRename(commit: false)
        return true
    }

    static let layerRenameIdentifier = NSUserInterfaceItemIdentifier("editor-layer-rename")

    func controlTextDidChange(_ notification: Notification) {
        guard let field = notification.object as? NSTextField else { return }
        if [layerWidth, layerHeight, layerX, layerY].contains(where: { $0 === field }) {
            layerGeometryChanged(field)
            return
        }
        if field === textSize {
            textControlsChanged(field: field.accessibilityLabel() ?? "field")
            return
        }
        if field === createTextSize {
            refreshDefaultShadowFields()
            return
        }
        if field === outputWidth || field === outputHeight {
            if outputAspectLock.state == .on, let snapshot = state.snapshot,
               snapshot.width > 0, snapshot.height > 0, let value = outputInteger(field),
               (1...16_384).contains(value) {
                if field === outputWidth {
                    outputHeight.stringValue = String(max(1, UInt64((Double(value) * snapshot.height / snapshot.width).rounded())))
                } else {
                    outputWidth.stringValue = String(max(1, UInt64((Double(value) * snapshot.width / snapshot.height).rounded())))
                }
            }
            publishOutputDimensions()
            invalidateOutput()
            exportInputsChanged(clearsSaved: false)
            updateControls()
            return
        }
        if field === outputFilename {
            // Typing a name other than the source's turns on "Save as new file".
            refreshExportBar(action: ["kind": "set_stem", "stem": field.stringValue])
            clearSavedResult()
            updateControls()
            return
        }
        guard field === outputMaximumSize else { return }
        invalidateOutput()
        exportInputsChanged(clearsSaved: false)
        updateControls()
    }

    @objc private func outputCompressionPresetChanged() {
        guard outputQuality.indexOfSelectedItem == 1 else { return }
        outputOptionsChanged()
    }

    /// The canvas always shows the edited frame; the comparison covers it
    /// with the encoded After side while it applies.
    @objc private func changeOutputPreview() {
        preview.image = editedImage
        if let editedImage { viewportCanvasSize = editedImage.size }
        updateViewportGeometry()
        publishComparison()
    }

    /// Shipping's automatic comparison: Compress or Maximum with Export
    /// settings open, until Hide.
    var comparisonVisible: Bool {
        state.snapshot != nil && (outputQuality?.indexOfSelectedItem ?? 0) != 0
            && exportSettingsOpen && !comparisonDismissed
    }

    /// Encode the After side once edits or options settle (shipping's 280 ms
    /// refresh), off the session queue, exactly as Save would.
    private func scheduleComparison() {
        comparisonWork?.cancel(); comparisonWork = nil
        comparisonGeneration += 1
        comparisonOutput = nil; comparisonFailure = nil
        guard comparisonVisible else {
            comparisonPending = false; publishComparison(); return
        }
        comparisonPending = true
        let generation = comparisonGeneration
        let work = DispatchWorkItem { [weak self] in self?.runComparison(generation: generation) }
        comparisonWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + CompressionCompareCopy.screenshotRefreshDelay,
                                      execute: work)
        publishComparison()
    }

    private func runComparison(generation: Int) {
        guard generation == comparisonGeneration, comparisonVisible else { return }
        guard !comparisonRunning else { comparisonQueued = generation; return }
        let result = outputOptionsResult()
        guard let options = result.options, result.error == nil else {
            comparisonPending = false
            comparisonFailure = result.error ?? exportBarState?.error
            publishComparison(); return
        }
        comparisonRunning = true
        worker.compare(options) { [weak self] result in
            guard let self else { return }
            self.comparisonRunning = false
            guard generation == self.comparisonGeneration else {
                if let queued = self.comparisonQueued {
                    self.comparisonQueued = nil
                    self.runComparison(generation: queued)
                }
                return
            }
            self.comparisonPending = false
            switch result {
            case .success(let output): self.comparisonOutput = output; self.comparisonFailure = nil
            case .failure(let error): self.comparisonOutput = nil; self.comparisonFailure = error.localizedDescription
            }
            self.publishComparison()
        }
    }

    private func showComparison() {
        comparisonDismissed = false
        updateExportLayout()
        scheduleComparison()
    }

    private func dismissComparison() {
        comparisonDismissed = true
        comparisonWork?.cancel(); comparisonWork = nil
        comparisonGeneration += 1; comparisonPending = false
        comparisonOutput = nil
        updateExportLayout()
        publishComparison()
    }

    /// Before is the lossless flattened edit (the estimate's baseline while
    /// compressing), After the encoded file.
    private func publishComparison() {
        guard let compareView else { return }
        let suppressed = inlineTextInput != nil || drawingPreviewInFlight || drawingPreviewPending != nil
        compareView.isHidden = !comparisonVisible || suppressed || editedImage == nil
        if compareView.isHidden {
            compareView.afterImage = nil
            return
        }
        compareView.mediaRect = compareView.convert(presentedImageRect, from: viewportInput)
        compareView.afterImage = comparisonOutput?.image
        compareView.processing = comparisonPending
        compareView.failureMessage = comparisonFailure
        let before = estimate?.baselineBytes
        let after = comparisonOutput.map { UInt64($0.length) }
        if cachedCompareBadgesKey.map({ $0.0 == before && $0.1 == after && $0.2 == comparisonPending }) != true {
            cachedCompareBadgesKey = (before, after, comparisonPending)
            compareView.badges = CompressionCompareCopy.badges(
                before: before, after: after, processing: comparisonPending)
        }
        let drawing = sectionControl?.selectedSegment == Section.draw
        compareView.stripEnabled = !drawing && !cropActive
        compareView.afterHint = drawing ? CompressionCompareCopy.copy.afterHint : nil
    }

    private func copyEditedImage() {
        guard let artifactID = state.artifactID, let generation = state.beginCommand() else { return }
        exportError = nil; copyInFlight = true
        editorError = nil; updateControls()
        // Copy the published edited frame, never the selected encoded preview or
        // export budget. Encoding stays on the existing serialized editor worker.
        worker.encode(["format": "png", "quality": "preserve", "quality_value": 100,
                       "max_size_bytes": NSNull(), "png": ["max_colors": NSNull()]]) { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let data):
                guard self.state.completeOutput(generation: generation, artifactID: artifactID) else { return }
                if self.writeClipboard(data) {
                    self.editorError = nil
                    self.confirmCopy()
                } else {
                    self.showExportError("Couldn’t copy the edited image. The clipboard is unavailable; try again.")
                }
            case .failure(let error):
                guard self.state.fail(generation: generation) else { return }
                self.showExportError("Couldn’t copy the edited image: \(error.localizedDescription)")
            }
            self.copyInFlight = false
            if self.pendingSaveAfterCopy {
                self.pendingSaveAfterCopy = false
                // Like shipping's finally, Save also runs after a failed Copy
                // and validates the current filename, destination and options.
                self.saveExport()
            }
            self.updateControls()
            self.submitPendingImportIfReady()
        }
    }

    private func chooseOutputDirectory() {
        guard let artifactID = state.artifactID else { return }
        let generation = state.generation
        let directory = exportBarState?.directory ?? outputDirectory
        let current = directory.isEmpty ? nil : URL(fileURLWithPath: directory, isDirectory: true)
        let completion: (URL?) -> Void = { [weak self] selected in
            DispatchQueue.main.async {
                guard let self, let selected, !self.draining,
                      self.state.generation == generation,
                      self.state.artifactID == artifactID else { return }
                // A folder other than the source's turns on "Save as new file".
                self.refreshExportBar(action: ["kind": "set_directory", "directory": selected.path])
                self.clearSavedResult()
                self.updateControls()
            }
        }
        if let directoryPicker {
            directoryPicker(window, current, completion)
            return
        }
        let panel = Self.outputDirectoryPanel(current: current)
        panel.beginSheetModal(for: window) { response in
            completion(response == .OK ? panel.url : nil)
        }
    }

    static func outputDirectoryPanel(current: URL?) -> NSOpenPanel {
        let panel = NSOpenPanel()
        panel.title = "Choose save location"
        panel.message = "Choose save location"
        panel.prompt = "Choose"
        panel.canChooseDirectories = true
        panel.canChooseFiles = false
        panel.allowsMultipleSelection = false
        panel.canCreateDirectories = true
        panel.directoryURL = current
        return panel
    }

    // MARK: Export bar

    private func defaultOutputStem(_ date: Date = Date()) -> String {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.timeZone = .current
        formatter.dateFormat = "yyyy-MM-dd_HH-mm-ss"
        return "Captures_\(formatter.string(from: date))_edited"
    }

    /// Forget the previous screenshot's target, saved file and estimate.
    private func resetExportState(originalBytes: UInt64) {
        exportTarget = nil; exportBarState = nil
        editorError = nil
        exportError = nil; exportNotice = nil; exportNoticeToken += 1
        copyConfirmed = false; copyConfirmToken += 1
        lastSavedPath = nil
        estimate = nil; estimatePending = false; estimateGeneration += 1
        estimateWork?.cancel(); estimateWork = nil
        comparisonWork?.cancel(); comparisonWork = nil; comparisonGeneration += 1
        comparisonOutput = nil; comparisonPending = false; comparisonFailure = nil
        self.originalBytes = originalBytes > 0 ? originalBytes : nil
        outputFilename.stringValue = ""
        showOutputLocation(outputDirectory)
        publishExportBar()
    }

    /// A saved original starts in overwrite mode beside itself; otherwise the
    /// first Save writes a new file in the output folder.
    private func startExportTarget(_ snapshot: NativeEditorSnapshot) {
        let source: Any
        if let path = snapshot.originalExportPath {
            source = ["artifact_id": snapshot.sourceArtifactID ?? snapshot.artifactID, "path": path] as [String: Any]
        } else {
            source = NSNull()
        }
        refreshExportBar(initial: ["source": source, "default_directory": outputDirectory,
                                   "default_stem": defaultOutputStem()])
        scheduleEstimate()
    }

    /// Apply one target action through the shared model and republish the bar.
    private func refreshExportBar(action: [String: Any]? = nil, initial: [String: Any]? = nil) {
        guard let snapshot = state.snapshot else { publishExportBar(); return }
        var request: [String: Any] = [
            "document_size": [UInt32(max(1, snapshot.width.rounded())), UInt32(max(1, snapshot.height.rounded()))],
            "transparent_background": snapshot.background == nil,
        ]
        if let initial { request["init"] = initial } else if let exportTarget { request["target"] = exportTarget }
        else { publishExportBar(); return }
        if let action { request["action"] = action }
        var estimateValue: [String: Any] = ["pending": estimatePending]
        if let estimate {
            estimateValue["bytes"] = estimate.bytes
            if let baseline = estimate.baselineBytes { estimateValue["baseline_bytes"] = baseline }
        }
        request["estimate"] = estimateValue
        let options = outputOptionsResult()
        exportOptionsError = options.error
        // Invalid option fields still present the target; the bar explains the fix.
        request["options"] = options.options ?? fallbackOutputOptions()
        do {
            let bar = try NativeExportBar.present(request)
            exportTarget = bar.target
            exportBarState = bar
        } catch {
            exportError = "Couldn’t prepare the export: \(error.localizedDescription)"
        }
        publishExportBar()
    }

    /// Options that always encode, used only to present the target and copy.
    private func fallbackOutputOptions() -> [String: Any] {
        let formats = ["png", "jpeg", "webp"]
        let index = max(0, min(2, outputFormat?.indexOfSelectedItem ?? 0))
        return ["format": formats[index], "quality": "preserve", "quality_value": 100,
                "png": [String: Any](), "size": ["mode": "original"]]
    }

    private func publishExportBar() {
        guard exportDisclosure != nil else { return }
        let bar = exportBarState
        exportSummary.stringValue = bar?.summary ?? ""
        exportDisclosure.setAccessibilityValue(bar?.summary ?? "")
        // Typing sends set_stem with the typed text, so an edited field already matches.
        if let bar, outputFilename.stringValue != bar.stem { outputFilename.stringValue = bar.stem }
        let directory = bar?.directory ?? outputDirectory
        showOutputLocation(directory)
        if let bar {
            let jpeg = bar.sourcePath.map { URL(fileURLWithPath: $0).pathExtension.lowercased() == "jpeg" } == true
            outputFormat.item(at: 1)?.title = jpeg ? ".jpeg" : ".jpg"
            // Shipping JPEG option description while JPEG drops transparency.
            outputFormat.item(at: 1)?.toolTip = bar.hintWarning ? "Fills in transparent areas." : nil
        }
        saveAsNewSwitch.isHidden = bar?.formatRequiresCopy ?? true
        saveAsNewSwitch.state = bar?.savingCopy == false ? .off : .on
        if let bar {
            // Shipping `CustomSelect` descriptions for the current format.
            for (index, mode) in bar.qualityModes.enumerated() {
                outputQuality.item(at: index)?.toolTip = mode.description
            }
            for preset in bar.qualityPresets {
                outputCompressionPreset.item(withTitle: preset.label)?.toolTip = preset.description
            }
            exportGroups["maximum"]?.caption.toolTip = bar.maximumHelp
            outputMaximumSize.toolTip = bar.maximumHelp
        }
        exportEstimateValue.stringValue = bar?.estimateLabel ?? "—"
        exportEstimateValue.textColor = tokens.color(estimatePending ? "text-subtle" : "text")
        exportEstimateDelta.stringValue = bar?.deltaLabel ?? ""
        exportEstimateDelta.textColor = tokens.color((bar?.deltaPercent ?? 0) < 0 ? "positive-text" : "caution-text")
        let copyTitle = copyConfirmed ? "Copied" : "Copy image"
        if copyImageButton.title != copyTitle { copyImageButton.title = copyTitle }
        copyImageButton.icon = .shipping(copyConfirmed ? "check" : "copy")
        copyImageButton.setAccessibilityLabel(copyConfirmed ? "Copied" : "Copy image")
        showInFolderButton.isHidden = lastSavedPath == nil
        exportSaveButton.toolTip = bar?.hint
        // Shipping's notice line holds a failure or the latest result; the
        // hint below it stays visible unless a failure replaces it.
        let failure = exportError ?? editorError ?? exportOptionsError ?? bar?.error
        exportStatusIsError = failure != nil
        let notice = failure ?? exportNotice ?? ""
        setExportStatusText(exportStatus, notice, color: failure != nil ? "danger-text" : "positive-text",
                            weight: .medium)
        exportStatus.toolTip = notice.isEmpty ? nil : notice
        let warning = bar?.statusHint ?? ""
        exportHint.isHidden = failure != nil || warning.isEmpty
        setExportStatusText(exportHint, warning, color: "caution-text", weight: .regular)
        updateExportLayout()
        publishComparison()
    }

    /// The save folder with the home folder as `~`; the tooltip and
    /// accessibility value keep the full path.
    private func showOutputLocation(_ directory: String) {
        let shown = (directory as NSString).abbreviatingWithTildeInPath
        if outputLocation.stringValue != shown { outputLocation.stringValue = shown }
        outputLocation.toolTip = directory; outputLocation.setAccessibilityValue(directory)
    }

    private func setExportStatusText(_ label: NSTextField, _ text: String, color: String, weight: NSFont.Weight) {
        label.attributedStringValue = NSAttributedString(string: text, attributes: [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-xs"), weight: weight),
            .foregroundColor: tokens.color(color),
            .paragraphStyle: exportStatusParagraph(alignment: label.alignment),
        ])
    }

    /// Output option or pixel changes: refresh the summary and re-estimate.
    private func exportInputsChanged(clearsSaved: Bool) {
        if clearsSaved { clearSavedResult() }
        exportError = nil
        refreshExportBar()
        scheduleEstimate()
        scheduleComparison()
    }

    /// A different file, folder or encoding is no longer the saved result.
    private func clearSavedResult() {
        lastSavedPath = nil
        exportNotice = nil; exportNoticeToken += 1
        // The footer echoes a failed save; a new name or folder retires it too.
        if let exportError, editorError == exportError {
            editorError = nil
        }
        exportError = nil
        publishExportBar()
    }

    private func toggleExportSettings() {
        exportSettingsOpen.toggle()
        exportChevron.expanded = exportSettingsOpen
        exportDisclosure.toolTip = exportSettingsOpen ? "Hide export settings" : "Show export settings"
        exportDisclosure.setAccessibilityExpanded(exportSettingsOpen)
        layoutEditor()
        changeOutputPreview()
        scheduleComparison()
    }

    @objc private func saveAsNewChanged() {
        refreshExportBar(action: ["kind": "set_save_as_new", "enabled": saveAsNewSwitch.state == .on])
        clearSavedResult()
        updateControls()
    }

    private func showExportError(_ message: String) {
        exportError = message
        showError(message)
        publishExportBar()
    }

    private func confirmCopy() {
        copyConfirmed = true
        copyConfirmToken += 1
        let token = copyConfirmToken
        publishExportBar()
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.copyConfirmationDuration) { [weak self] in
            guard let self, self.copyConfirmToken == token else { return }
            self.copyConfirmed = false
            self.publishExportBar()
        }
    }

    private func showExportNotice(_ notice: String) {
        exportNotice = notice
        exportNoticeToken += 1
        let token = exportNoticeToken
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.exportConfirmationDuration) { [weak self] in
            guard let self, self.exportNoticeToken == token else { return }
            self.exportNotice = nil
            self.publishExportBar()
        }
    }

    /// Save exactly as the shared plan says: overwrite the saved original (its
    /// History entry and path are revalidated from disk, so no extra step is
    /// needed) or publish a new file that never replaces anything.
    private func saveExport() {
        guard let artifactID = state.artifactID, let bar = exportBarState else { return }
        guard !saveInFlight else { return }
        if copyInFlight {
            pendingSaveAfterCopy = true
            return
        }
        if let error = exportOptionsError ?? bar.error { showExportError(error); return }
        guard let plan = bar.plan, let options = outputOptions(),
              let generation = state.beginCommand() else { return }
        beginCommandGrace(generation)
        let overwrittenID = bar.planOverwrites ? bar.planArtifactID : nil
        let request: [String: Any] = [
            "history_root": historyRoot, "plan": plan, "options": options, "mode": captureMode,
        ]
        exportError = nil; exportNotice = nil; saveInFlight = true
        editorError = nil; updateControls(); publishExportBar()
        worker.save(request) { [weak self] result in
            guard let self else { return }
            self.saveInFlight = false
            switch result {
            case .success(let saved):
                guard self.state.completeOutput(generation: generation, artifactID: artifactID) else { return }
                self.lastSavedPath = saved.path
                self.showExportNotice(saved.notice)
                // Shipping `saveEditedImage` reveals the saved file after every
                // Save, overwrite or new file (Finder has no failure to report).
                self.revealFiles([URL(fileURLWithPath: saved.path)])
                if let warning = saved.warning {
                    self.reportError("Saved \(saved.path), but couldn’t update History: \(warning)")
                }
                if let savedID = saved.artifactID {
                    // The saved file becomes the original, as in the shipping app.
                    if let size = saved.sizeBytes, size > 0 { self.originalBytes = size }
                    self.refreshExportBar(action: ["kind": "adopt",
                                                   "source": ["artifact_id": savedID, "path": saved.path]])
                    self.scheduleEstimate()
                } else {
                    self.publishExportBar()
                }
                if let overwrittenID {
                    self.didReplaceOriginal(overwrittenID)
                } else if saved.artifactID != nil {
                    self.didSaveCopy()
                }
            case .failure(let error):
                guard self.state.fail(generation: generation) else { return }
                self.showExportError(error.localizedDescription)
            }
            self.updateControls()
            self.submitPendingImportIfReady()
        }
    }

    private func revealSavedFile() {
        guard let lastSavedPath else { return }
        revealFiles([URL(fileURLWithPath: lastSavedPath)])
    }

    /// Re-encode exactly as Save would once edits or options settle (shipping
    /// debounce), off the session queue so it never delays accepted edits.
    private func scheduleEstimate() {
        estimateWork?.cancel()
        estimateGeneration += 1
        guard state.snapshot != nil else { estimatePending = false; return }
        estimatePending = true
        let generation = estimateGeneration
        let work = DispatchWorkItem { [weak self] in self?.runEstimate(generation: generation) }
        estimateWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.estimateDelay, execute: work)
        publishExportBar()
    }

    private func runEstimate(generation: Int) {
        guard generation == estimateGeneration else { return }
        // One encode at a time: the worker runs estimates in order, so five
        // quick edits would otherwise encode five frames before the newest.
        guard !estimateRunning else { estimateQueued = generation; return }
        let result = outputOptionsResult()
        guard let options = result.options, result.error == nil, exportBarState?.error == nil else {
            estimate = nil; estimatePending = false
            refreshExportBar()
            return
        }
        var request: [String: Any] = ["options": options]
        request["original_bytes"] = originalBytes.map { $0 as Any } ?? NSNull()
        estimateRunning = true
        worker.estimate(request) { [weak self] result in
            guard let self else { return }
            self.estimateRunning = false
            guard generation == self.estimateGeneration else {
                if let queued = self.estimateQueued {
                    self.estimateQueued = nil
                    self.runEstimate(generation: queued)
                }
                return
            }
            self.estimatePending = false
            self.estimate = try? result.get()
            self.refreshExportBar()
        }
    }

    private func outputOptions() -> [String: Any]? {
        let result = outputOptionsResult()
        if let error = result.error { showExportError(error) }
        return result.options
    }

    /// Validated export options, or the message that explains the fix. No side effects.
    private func outputOptionsResult() -> (options: [String: Any]?, error: String?) {
        let formats = ["png", "jpeg", "webp"]
        let qualities = ["preserve", "compress", "maximum"]
        guard formats.indices.contains(outputFormat.indexOfSelectedItem),
              qualities.indices.contains(outputQuality.indexOfSelectedItem) else { return (nil, nil) }
        let format = formats[outputFormat.indexOfSelectedItem]
        let quality = qualities[outputQuality.indexOfSelectedItem]
        let qualityValue: UInt64
        if quality == "compress" {
            qualityValue = Self.outputCompressionPresets[outputCompressionPreset.indexOfSelectedItem].value
        } else {
            qualityValue = 100
        }
        // Shared encoding derives the PNG palette from the Compress preset.
        let png: [String: Any] = [:]
        var options: [String: Any] = [
            "format": format, "quality": quality, "quality_value": qualityValue, "png": png,
        ]
        switch outputSizeMode.indexOfSelectedItem {
        case 0: options["size"] = ["mode": "original"]
        case 1: options["size"] = ["mode": "percent", "percent": 75]
        case 2: options["size"] = ["mode": "percent", "percent": 50]
        case 3:
            guard let width = outputInteger(outputWidth), let height = outputInteger(outputHeight),
                  (1...16_384).contains(width), (1...16_384).contains(height),
                  width <= 100_000_000 / height else {
                return (nil, "Custom output dimensions must be whole numbers from 1 through 16,384 and no more than 100 million pixels.")
            }
            options["size"] = ["mode": "custom", "width": width, "height": height]
        default: return (nil, nil)
        }
        if quality == "maximum" {
            guard let budget = maximumUnit.bytes(outputMaximumSize.stringValue), budget >= 10_000 else {
                return (nil, "Enter a maximum file size of at least 10 KB.")
            }
            options["max_size_bytes"] = budget
        }
        return (options, nil)
    }

    /// Drop the comparison's After side; it and Est. size re-encode on their
    /// own schedules once the change is accepted.
    /// `keepCanvas` leaves a held drawing or transform preview on the canvas
    /// until the committed render replaces it.
    private func invalidateOutput(keepCanvas: Bool = false) {
        comparisonOutput = nil
        if !keepCanvas { preview.image = editedImage }
        if let editedImage { viewportCanvasSize = editedImage.size; updateViewportGeometry() }
        publishComparison()
    }

    private func updateOutputOptionControls() {
        guard outputFormat != nil, outputQuality != nil else { return }
        let ready = state.snapshot != nil && !controlsBusy && !saveInFlight && !draining
        let compress = outputQuality.indexOfSelectedItem == 1
        let maximum = outputQuality.indexOfSelectedItem == 2
        outputMaximumSize.isEnabled = ready && maximum
        outputMaximumUnit.isEnabled = ready && maximum
        showComparisonButton?.isEnabled = state.snapshot != nil && !draining
        outputCompressionPreset.isEnabled = ready && compress
        outputSizeMode?.isEnabled = ready
        let custom = outputSizeMode?.indexOfSelectedItem == 3
        outputWidth.isEnabled = ready && custom; outputHeight.isEnabled = ready && custom
        outputAspectLock.isEnabled = ready && custom
        // Visibility follows the shared group flow inside the settings panel.
        updateExportLayout()
    }

    private func publishOutputDimensions() {
        guard let snapshot = state.snapshot else { outputDimensions.stringValue = ""; return }
        let width: UInt64, height: UInt64
        switch outputSizeMode?.indexOfSelectedItem ?? 0 {
        case 1, 2:
            let percent = outputSizeMode.indexOfSelectedItem == 1 ? 75.0 : 50.0
            width = max(1, UInt64((snapshot.width * percent / 100).rounded()))
            height = max(1, UInt64((Double(width) * snapshot.height / snapshot.width).rounded()))
        case 3:
            guard let customWidth = outputInteger(outputWidth), let customHeight = outputInteger(outputHeight),
                  (1...16_384).contains(customWidth), (1...16_384).contains(customHeight),
                  customWidth <= 100_000_000 / customHeight else {
                outputDimensions.stringValue = "Invalid size"
                return
            }
            width = customWidth; height = customHeight
        default:
            width = UInt64(snapshot.width.rounded()); height = UInt64(snapshot.height.rounded())
        }
        outputDimensions.stringValue = "\(formatInteger(Int(width))) × \(formatInteger(Int(height)))"
    }

    private static let outputCompressionPresets: [(name: String, value: UInt64)] = [
        ("Tiny", 55), ("Smaller", 70), ("Balanced", 85), ("High", 92), ("Highest", 98),
    ]

    private var selectedLayer: NativeEditorLayer? {
        guard let id = selectedLayerID else { return nil }
        return state.snapshot?.layers.first { $0.id == id }
    }

    private func layerCommand(_ layer: NativeEditorLayer, edit: [String: Any], message: String,
                              preferredSelection: String? = nil) {
        command(["operation": "layer", "id": layer.id, "edit": edit], message: message,
                preferredSelection: preferredSelection)
    }

    private func createDrawing(shape: EditorDrawOverlay.Shape, start: NSPoint, end: NSPoint, points: [NSPoint]) {
        guard shape != .wand, let layers = state.snapshot?.layers else { return }
        if shape == .text {
            beginTextInput(at: start)
            return
        }
        guard let request = drawingRequest(shape: shape, start: start, end: end, points: points,
                                           reportErrors: true) else { return }
        command(request, message: "Drawing \(shape.rawValue)…", createdLayerExistingIDs: Set(layers.map(\.id)))
    }

    private func drawingRequest(shape: EditorDrawOverlay.Shape, start: NSPoint, end: NSPoint,
                                points: [NSPoint], reportErrors: Bool) -> [String: Any]? {
        if shape.isBackgroundBrush {
            return backgroundBrushRequest(mode: shape, points: points, reportErrors: reportErrors)
        }
        guard let style = drawingRequestStyle(shape: shape, reportErrors: reportErrors) else { return nil }
        // The Opacity slider only produces whole numbers from 0 to 100.
        let opacity = drawingOpacity?.value ?? 100
        if shape == .pen {
            return ["operation": "create_freehand_path", "points": points.map { ["x": $0.x, "y": $0.y] },
                    "style": style, "opacity": opacity]
        }
        return ["operation": shape == .line || shape == .arrow ? "create_open_shape" : "create_closed_shape",
                "shape": shape.rawValue, "start": ["x": start.x, "y": start.y],
                "end": ["x": end.x, "y": end.y], "style": style, "opacity": opacity]
    }

    private func cancelDrawingPreview(restoreImage: Bool = true) {
        drawingPreviewEpoch += 1
        drawingPreviewPending = nil
        // A commit (`restoreImage: false`) adopts the session's last preview
        // frame; a gesture that ends otherwise frees the frames kept for its
        // next preview. One still under way (back under the drag threshold)
        // keeps them for when it moves on.
        if restoreImage, drawOverlay.startPoint == nil, selectionOverlay.startPoint == nil {
            worker.endPreview()
        }
        if restoreImage && (drawOverlay.pixelPreviewVisible || selectionOverlay.pixelPreviewVisible) {
            preview.image = editedImage
        }
        drawOverlay.pixelPreviewVisible = false
        selectionOverlay.pixelPreviewVisible = false
        selectionOverlay.workerPreview = nil
    }

    private func drainDrawingPreview() {
        guard !drawingPreviewInFlight, !state.busy, state.snapshot != nil,
              let request = drawingPreviewPending else { return }
        drawingPreviewPending = nil; drawingPreviewInFlight = true
        let epoch = drawingPreviewEpoch, generation = state.generation
        worker.previewDrawing(request) { [weak self] result in
            guard let self else { return }
            self.drawingPreviewInFlight = false
            if self.drawingPreviewEpoch == epoch, self.state.generation == generation,
               !self.state.busy, self.drawOverlay.startPoint != nil || self.selectionOverlay.startPoint != nil {
                switch result {
                case .success(let preview):
                    let image = preview.image
                    self.preview.image = NSImage(cgImage: image, size: NSSize(width: image.width, height: image.height))
                    self.selectionOverlay.workerPreview = preview
                    self.drawOverlay.pixelPreviewVisible = self.drawOverlay.startPoint != nil
                    self.selectionOverlay.pixelPreviewVisible = self.selectionOverlay.startPoint != nil
                case .failure:
                    if self.drawOverlay.pixelPreviewVisible || self.selectionOverlay.pixelPreviewVisible {
                        self.preview.image = self.editedImage
                    }
                    self.drawOverlay.pixelPreviewVisible = false
                    self.selectionOverlay.pixelPreviewVisible = false
                    self.selectionOverlay.workerPreview = nil
                }
            }
            self.drainDrawingPreview()
        }
    }

    private func drawingRequestStyle(shape: EditorDrawOverlay.Shape, reportErrors: Bool) -> [String: Any]? {
        guard let color = EditorColors.normalized(drawingStrokeColor?.selectedHex ?? "") else {
            if reportErrors { showError("Choose a drawing color.") }
            return nil
        }
        // The Size slider only produces whole numbers from 2 to 40.
        let width = shape == .arrow ? drawingArrowStrokeWidth : drawingNonArrowStrokeWidth
        let closed = [.rectangle, .ellipse, .triangle, .diamond, .star].contains(shape)
        var fill: Any = NSNull()
        if closed && drawingFill.state == .on {
            guard let color = EditorColors.normalized(drawingFillColor?.selectedHex ?? "") else {
                if reportErrors { showError("Choose a drawing fill color.") }
                return nil
            }
            fill = color
        }
        updateDrawingPreviewStyle()
        var style: [String: Any] = ["color": color, "fill": fill,
            "strokeWidth": width, "strokeEnabled": drawingStroke.state == .on,
            "dropShadow": drawingDropShadow.state == .on]
        if drawingShadowCustomized, let shadow = customDrawingShadow() { style["dropShadowStyle"] = shadow }
        return style
    }

    /// The customized drawing-defaults shadow, or nil for an unusable color.
    private func customDrawingShadow() -> [String: Any]? {
        guard let shadow = drawingShadowSettings?.shadowValue,
              let color = PreferencesController.normalizeHex(shadow.color) else { return nil }
        return ["color": color, "opacity": shadow.opacity, "blur": shadow.blur,
                "offsetX": shadow.offsetX, "offsetY": shadow.offsetY]
    }

    private func beginTextInput(at point: NSPoint) {
        if beginExistingTextInput(at: point, tolerance: 0) { return }
        guard let size = number(createTextSize), (8...512).contains(size) else {
            showError("Text size must be from 8 to 512."); return
        }
        // Shipping `createPlacedTextElement` takes the drawing defaults' Color.
        guard let color = drawingStrokeColor?.selectedHex, !color.isEmpty else {
            showError("Choose a drawing color."); return
        }
        let families = state.snapshot?.fontFamilies ?? [:]
        let family = families["sans"] != nil ? "sans" : families.keys.sorted().first ?? "sans"
        var create: [String: Any] = [
            "point": ["x": point.x, "y": point.y], "text": "",
            "fontSize": size, "fontFamily": family, "color": color,
        ]
        if let preset = createTextPreset.selectedItem?.representedObject as? String {
            create["stylePreset"] = preset
        }
        // Shipping `createPlacedTextElement` takes the drawing defaults' shadow.
        create["dropShadow"] = drawingDropShadow.state == .on
        if drawingShadowCustomized, let shadow = customDrawingShadow() { create["dropShadowStyle"] = shadow }
        beginTextInput(target: ["kind": "new", "create": create], initialText: "",
                       anchor: point, fontSize: size)
    }

    @discardableResult
    private func beginExistingTextInput(at point: NSPoint, tolerance: Double) -> Bool {
        guard inlineTextInput == nil, !state.busy,
              let snapshot = state.snapshot else { return false }
        do {
            guard let id = try NativeEditorHitTesting.hit(documentJSON: snapshot.documentJSON,
                                                           textBoundsJSON: snapshot.textBoundsJSON,
                                                           point: point, tolerance: tolerance),
                  let layer = snapshot.layers.first(where: { $0.id == id }),
                  layer.kind == .text, layer.visible, !layer.locked,
                  let text = layer.textStyle?.text else { return false }
            beginTextInput(target: ["kind": "existing", "id": id], initialText: text,
                           anchor: NSPoint(x: CGFloat(layer.x), y: CGFloat(layer.y)),
                           fontSize: layer.textStyle?.fontSize ?? 32)
            return true
        } catch {
            showError("Text interaction failed: \(error.localizedDescription)")
            return true
        }
    }

    private func beginTextInput(target: [String: Any], initialText: String,
                                anchor: NSPoint, fontSize: Double) {
        guard liveQueue.isEmpty else {
            showError("Wait for property changes to apply before editing text inline.")
            return
        }
        guard inlineTextInput == nil else { return }
        inlineTextInput = InlineTextInput(inputID: UUID().uuidString.lowercased(), layerID: nil,
            isNew: target["kind"] as? String == "new", anchor: anchor, fontSize: fontSize,
            beginTarget: target, acceptedText: initialText, bufferedText: initialText)
        inlineTextEditor.string = initialText
        showInlineTextEditor(selectAtEnd: true)
        sendBeginTextInput()
    }

    private func sendBeginTextInput() {
        guard var input = inlineTextInput, !input.requestInFlight,
              let target = input.beginTarget,
              let generation = state.beginCommand() else { return }
        input.inputID = UUID().uuidString.lowercased()
        input.requestInFlight = true
        inlineTextInput = input
        editorError = nil
        updateControls()
        worker.request(["operation": "begin_text_input", "input_id": input.inputID, "target": target]) {
            [weak self] result in
            guard let self, var current = self.inlineTextInput,
                  current.inputID == input.inputID else { return }
            current.requestInFlight = false
            switch result {
            case .success(let presentation):
                guard let active = presentation.snapshot.activeTextInput,
                      active.inputID == input.inputID,
                      self.state.complete(presentation.snapshot, generation: generation) else {
                    _ = self.state.fail(generation: generation)
                    current.finishRequested = nil
                    current.nextTool = nil
                    self.inlineTextInput = current
                    self.showError("Couldn’t start editing text. Press Escape to try again.")
                    self.showInlineTextEditor()
                    self.updateControls()
                    return
                }
                let accepted = presentation.snapshot.layers
                    .first(where: { $0.id == active.layerID })?.textStyle?.text ?? current.acceptedText
                current.layerID = active.layerID
                current.beginTarget = nil
                current.acceptedText = accepted
                self.inlineTextInput = current
                self.selectedLayerID = active.layerID
                self.publishTextInputPresentation(presentation)
                self.showInlineTextEditor()
                self.editorError = nil
                if current.bufferedText != current.acceptedText {
                    self.sendBufferedTextUpdateIfNeeded()
                } else if current.finishRequested != nil {
                    self.sendFinishTextInput()
                }
            case .failure(let error):
                guard self.state.fail(generation: generation) else { return }
                if current.finishRequested == false {
                    self.dismissPendingTextInput()
                    return
                }
                current.finishRequested = nil
                current.nextTool = nil
                self.inlineTextInput = current
                self.showError("Couldn’t start inline text input: \(error.localizedDescription). Press Escape to retry.")
                self.showInlineTextEditor()
            }
            self.updateControls()
        }
    }

    func textDidChange(_ notification: Notification) {
        if notification.object as? NSTextView === textEditor {
            textControlsChanged(field: "content")
            return
        }
        guard notification.object as? NSTextView === inlineTextEditor,
              var input = inlineTextInput, !input.finishInFlight else { return }
        input.bufferedText = inlineTextEditor.string
        inlineTextInput = input
        updateInlineTextFrame() // Auto-width boxes grow as you type.
        sendBufferedTextUpdateIfNeeded()
    }

    private func sendBufferedTextUpdateIfNeeded() {
        guard var input = inlineTextInput, !input.requestInFlight,
              input.layerID != nil, input.beginTarget == nil,
              input.bufferedText != input.acceptedText,
              let generation = state.beginCommand() else {
            if let input = inlineTextInput, !input.requestInFlight,
               input.bufferedText == input.acceptedText, input.finishRequested != nil {
                sendFinishTextInput()
            }
            return
        }
        let sentText = input.bufferedText
        input.requestInFlight = true
        inlineTextInput = input
        updateControls()
        worker.request(["operation": "update_text_input", "input_id": input.inputID,
                        "text": sentText]) { [weak self] result in
            guard let self, var current = self.inlineTextInput,
                  current.inputID == input.inputID else { return }
            current.requestInFlight = false
            switch result {
            case .success(let presentation):
                guard presentation.snapshot.activeTextInput?.inputID == input.inputID else {
                    guard self.state.fail(generation: generation) else { return }
                    current.finishRequested = nil
                    current.nextTool = nil
                    self.inlineTextInput = current
                    self.showError("Couldn’t update the text. Press Escape to try again.")
                    self.showInlineTextEditor(); self.updateControls()
                    return
                }
                guard self.state.complete(presentation.snapshot, generation: generation) else { return }
                current.acceptedText = sentText
                if let active = presentation.snapshot.activeTextInput { current.layerID = active.layerID }
                self.inlineTextInput = current
                self.publishTextInputPresentation(presentation)
                if current.bufferedText != current.acceptedText {
                    self.sendBufferedTextUpdateIfNeeded()
                } else if current.finishRequested != nil {
                    self.sendFinishTextInput()
                }
            case .failure(let error):
                guard self.state.fail(generation: generation) else { return }
                if current.finishRequested == true { current.finishRequested = nil }
                current.nextTool = nil
                self.inlineTextInput = current
                self.showError("Inline text preview failed: \(error.localizedDescription). Press Escape to retry.")
                if current.finishRequested == false { self.sendFinishTextInput() }
                else { self.window.makeFirstResponder(self.inlineTextEditor) }
            }
            self.updateControls()
        }
    }

    private func finishInlineTextInput(commit: Bool) {
        guard var input = inlineTextInput, !input.finishInFlight else { return }
        if input.finishRequested != nil {
            guard !commit else { return }
        }
        input.finishRequested = commit
        if commit { input.bufferedText = inlineTextEditor.string }
        else { input.bufferedText = input.acceptedText; input.nextTool = nil; saveAfterTextInput = false }
        inlineTextInput = input
        if input.requestInFlight { return }
        if input.layerID == nil {
            // Shipping has no Cancel: after a failed Begin, finishing retries
            // unless the box is blank, which leaves the document untouched.
            let blank = input.bufferedText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            if commit && !blank { sendBeginTextInput() }
            else { dismissPendingTextInput() }
            return
        }
        if commit && input.bufferedText != input.acceptedText {
            sendBufferedTextUpdateIfNeeded()
        } else {
            sendFinishTextInput()
        }
    }

    private func sendFinishTextInput() {
        guard var input = inlineTextInput, !input.requestInFlight,
              input.layerID != nil,
              let commit = input.finishRequested,
              let generation = state.beginCommand() else { return }
        input.requestInFlight = true
        input.finishInFlight = true
        inlineTextInput = input
        editorError = nil
        updateControls()
        worker.request(["operation": "finish_text_input", "input_id": input.inputID,
                        "commit": commit]) { [weak self] result in
            guard let self, var current = self.inlineTextInput,
                  current.inputID == input.inputID else { return }
            current.requestInFlight = false
            current.finishInFlight = false
            switch result {
            case .success(let presentation):
                guard presentation.snapshot.activeTextInput == nil else {
                    guard self.state.fail(generation: generation) else { return }
                    current.finishRequested = nil
                    current.nextTool = nil
                    self.inlineTextInput = current
                    self.showError("Couldn’t finish editing text. Press Escape to try again.")
                    self.showInlineTextEditor(); self.updateControls()
                    return
                }
                guard self.state.complete(presentation.snapshot, generation: generation) else { return }
                self.inlineTextInput = nil
                self.hideInlineTextEditor()
                self.publishTextInputPresentation(presentation)
                if commit { self.invalidateOutput() }
                self.editorError = nil
                self.updateControls()
                if let tool = current.nextTool {
                    self.activateTool(section: tool.section, shape: tool.shape)
                    self.focusActiveCanvas()
                } else if commit, !self.closeAfterTextInput, let id = current.layerID,
                          presentation.snapshot.layers.contains(where: { $0.id == id }) {
                    // Like a placed shape, committed text is ready to drag,
                    // resize or format: switch to Select with it selected.
                    self.activateTool(section: Section.layers, shape: nil)
                    self.selectCanvasLayer(id)
                    // Keep a field the user clicked to end the input focused.
                    let responder = self.window.firstResponder
                    if responder === self.window || responder === self.drawOverlay
                        || responder === self.viewportInput {
                        self.focusActiveCanvas()
                    }
                }
                if self.closeAfterTextInput {
                    self.closeAfterTextInput = false
                    self.saveAfterTextInput = false
                    _ = self.windowShouldClose(self.window)
                } else if self.saveAfterTextInput {
                    self.saveAfterTextInput = false
                    if self.exportSaveButton?.isEnabled == true {
                        self.exportSaveButton?.performClick(nil)
                    }
                }
            case .failure(let error):
                guard self.state.fail(generation: generation) else { return }
                current.finishRequested = nil
                current.nextTool = nil
                self.inlineTextInput = current
                self.showError("Couldn’t finish inline text: \(error.localizedDescription). Press Escape to retry.")
                self.showInlineTextEditor()
                self.updateControls()
            }
        }
    }

    private func dismissPendingTextInput() {
        let nextTool = inlineTextInput?.nextTool
        inlineTextInput = nil
        hideInlineTextEditor()
        editorError = nil
        let shouldSave = saveAfterTextInput
        closeAfterTextInput = false
        saveAfterTextInput = false
        updateControls()
        if shouldSave, exportSaveButton?.isEnabled == true {
            exportSaveButton?.performClick(nil)
        }
        if let tool = nextTool {
            activateTool(section: tool.section, shape: tool.shape)
            focusActiveCanvas()
        }
    }

    private func textFieldsMatch(_ style: NativeTextStyle) -> Bool {
        let shadowMatches = textShadow.state != .on || (style.shadowStyle.map { shadow in
            textShadowSettings.map { $0.shadowValue == Self.shadowFieldsValue(shadow) } ?? true
        } ?? true)
        return shadowMatches && textEditor.string == style.text && textSize.stringValue == format(style.fontSize)
            && (textFamily.selectedItem?.representedObject as? String) == style.fontFamily
            && textColor?.selectedHex == style.color
            && textFormat?.bold == style.bold && textFormat?.italic == style.italic
            && textFormat?.align == style.align
            && (textBackground.state == .on) == (style.background != nil)
            && (style.background == nil || textPlateColor?.selectedHex == style.background)
            && (textPresetRounded ?? style.roundedBackground) == style.roundedBackground
            && (textShadow.state == .on) == style.dropShadow
            && (textOutline.state == .on) == style.outlined
    }

    @objc private func textShadowChanged() {
        updateTextShadowControls()
        layoutLayerInspectorTail()
        textControlsChanged(field: nil)
    }

    /// Menus, segments and checkboxes: each change is its own undo step.
    @objc private func textControlToggled() {
        layoutLayerInspectorTail()
        textControlsChanged(field: nil)
    }

    @objc private func textFamilyChanged() {
        // Shipping clears the preset's corners on non-rounded font choices;
        // choosing Rounded alone must not restore that old staged flag.
        if let family = textFamily.selectedItem?.representedObject as? String, family != "rounded" {
            textPresetRounded = false
        }
        textControlToggled()
    }

    /// Shipping "Text background": on adds the `#111318` plate and clears
    /// outline and rounding; off removes the plate only.
    @objc private func textBackgroundToggled() {
        if textBackground.state == .on {
            textPlateColor?.selectedHex = "#111318"
            textOutline.state = .off
            textPresetRounded = false
        }
        textControlToggled()
    }

    @objc private func stageTextPreset() {
        let index = textPreset.indexOfSelectedItem
        guard let presets = state.snapshot?.textStylePresets,
              presets.indices.contains(index) else { return }
        let preset = presets[index]
        guard let family = textFamily.itemArray.firstIndex(where: {
            $0.representedObject as? String == preset.fontFamily
        }) else { return }
        textFamily.selectItem(at: family)
        if let color = preset.background {
            if textBackground.state == .off { textPlateColor?.selectedHex = color }
            textBackground.state = .on
        } else { textBackground.state = .off }
        textOutline.state = preset.outlined ? .on : .off
        textPresetRounded = preset.roundedBackground
        if let choice = createTextPreset.itemArray.firstIndex(where: {
            $0.representedObject as? String == preset.id
        }) {
            createTextPreset.selectItem(at: choice)
        }
        layoutLayerInspectorTail()
        textControlsChanged(field: nil)
    }

    private func updateTextShadowControls() {
        let expanded = selectedLayer?.kind == .text && textShadow.state == .on
            && acceptedTextStyle?.shadowStyle != nil
        textShadowSettings?.isHidden = !expanded
    }

    /// A resolved text shadow as `DropShadowFields` shows it.
    static func shadowFieldsValue(_ shadow: NativeTextShadowStyle) -> EditorDropShadowFields.Value {
        EditorDropShadowFields.Value(color: shadow.color, opacity: shadow.opacity, blur: shadow.blur,
                                     offsetX: shadow.offsetX, offsetY: shadow.offsetY)
    }

    private func publishTextFields(preserveStaged: Bool = false) {
        guard let style = selectedLayer?.textStyle else {
            textControls.forEach { $0.isHidden = true }
            textFieldsID = nil; acceptedTextStyle = nil
            return
        }
        textControls.forEach { $0.isHidden = false }
        let preserve = preserveStaged && !textApplyPending && textFieldsID == selectedLayer?.id
            && acceptedTextStyle.map { !textFieldsMatch($0) } == true
        textFieldsID = selectedLayer?.id; acceptedTextStyle = style
        let stagedPreset = textPreset.selectedItem?.representedObject as? String
        textPreset.removeAllItems()
        for preset in state.snapshot?.textStylePresets ?? [] {
            textPreset.addItem(withTitle: preset.label)
            textPreset.lastItem?.representedObject = preset.id
            textPreset.lastItem?.image = TextStyleChip.image(for: preset, tokens: tokens)
        }
        // Shipping's picker shows the layer's current treatment.
        let presetID = preserve ? stagedPreset : Self.textStylePresetID(style)
        textPreset.selectItem(at: textPreset.itemArray.firstIndex {
            $0.representedObject as? String == presetID
        } ?? -1)
        if preserve { return }
        textPresetRounded = nil
        // Live edits republish the accepted values; never disturb a field
        // the user is typing in (its caret and selection stay put).
        func show(_ field: NSTextField, _ value: String) {
            if field.currentEditor() == nil && field.stringValue != value { field.stringValue = value }
        }
        if textEditor.string != style.text && window.firstResponder !== textEditor { textEditor.string = style.text }
        show(textSize, format(style.fontSize))
        textColor?.selectedHex = style.color
        textPlateColor?.selectedHex = style.background ?? "#ffffff"
        textFormat?.bold = style.bold; textFormat?.italic = style.italic
        textFormat?.align = style.align
        textBackground.state = style.background == nil ? .off : .on
        textShadow.state = style.dropShadow ? .on : .off
        textOutline.state = style.outlined ? .on : .off
        if let shadow = style.shadowStyle { textShadowSettings?.show(Self.shadowFieldsValue(shadow)) }
        updateTextShadowControls()
        textFamily.removeAllItems()
        let families = state.snapshot?.fontFamilies ?? [:]
        for option in state.snapshot?.fontFamilyOptions ?? [] {
            textFamily.addItem(withTitle: option.label)
            textFamily.lastItem?.representedObject = option.key
        }
        if families[style.fontFamily] == nil {
            textFamily.addItem(withTitle: "Saved font: \(style.fontFamily)")
            textFamily.lastItem?.representedObject = style.fontFamily
        }
        textFamily.selectItem(at: textFamily.itemArray.firstIndex {
            $0.representedObject as? String == style.fontFamily
        } ?? 0)
    }

    /// The quick format bar edits the inspector's text fields, then applies
    /// them like the inspector does, so both stay in step and each press is
    /// its own undo step.
    private func buildTextQuickBar() {
        let bar = EditorTextQuickBar(tokens: tokens)
        bar.isHidden = true
        bar.font.bindChange { [weak self, weak bar] _ in
            guard let self, let key = bar?.font.selectedItem?.representedObject as? String,
                  let index = self.textFamily.itemArray.firstIndex(where: {
                      $0.representedObject as? String == key
                  }) else { return }
            self.textFamily.selectItem(at: index)
            self.textFamilyChanged()
        }
        bar.stepped = { [weak self] larger in
            guard let self, let current = Double(self.textSize.stringValue) else { return }
            let next = EditorTextQuickBar.step(current, larger: larger)
            guard next != current else { return }
            self.textSize.stringValue = self.format(next)
            self.textControlsChanged(field: nil)
            self.updateTextQuickBar()
        }
        bar.format.changed = { [weak self, weak bar] in
            guard let self, let bar, let format = self.textFormat else { return }
            format.bold = bar.format.bold; format.italic = bar.format.italic
            format.align = bar.format.align
            self.textControlsChanged(field: nil)
        }
        viewportInput.addSubview(bar)
        textQuickBar = bar
        buildLayerQuickBar()
    }

    /// Rotate, flip and opacity over a selected image, shape or drawing.
    private func buildLayerQuickBar() {
        let bar = EditorLayerQuickBar(tokens: tokens)
        bar.isHidden = true
        bar.acted = { [weak self] action in
            guard let self, self.layerActionsReady, let layer = self.selectedLayer, !layer.locked else { return }
            if layer.kind == .image {
                let (transform, message): (String, String) = switch action {
                case .rotateLeft: ("rotate-counterclockwise", "Rotating layer left…")
                case .rotateRight: ("rotate-clockwise", "Rotating layer right…")
                case .flipHorizontal: ("flip-horizontal", "Flipping layer horizontally…")
                case .flipVertical: ("flip-vertical", "Flipping layer vertically…")
                }
                self.transformLayer(transform, message: message)
            } else {
                let turn: Double
                switch action {
                case .rotateLeft: turn = -.pi / 2
                case .rotateRight: turn = .pi / 2
                case .flipHorizontal, .flipVertical: return
                }
                // Keep the angle in (-π, π] so repeated turns stay tidy.
                var radians = layer.rotation + turn
                radians = atan2(sin(radians), cos(radians))
                if abs(radians) < 1e-9 { radians = 0 }
                self.rotateCanvasLayer(layer.id, radians: radians)
            }
        }
        bar.opacityChanged = { [weak self, weak bar] opacity in
            guard let self, let bar, let layer = self.selectedLayer, opacity != layer.opacity else { return }
            let key = bar.opacity.isPointerTracking ? "opacity:\(layer.id):\(bar.opacity.pointerGesture)"
                : self.liveOnceKey("opacity")
            self.liveEdit(key: key, request: ["operation": "layer", "id": layer.id,
                "edit": ["action": "opacity", "opacity": opacity]])
        }
        viewportInput.addSubview(bar)
        layerQuickBar = bar
    }

    /// Centre `bar` above the selected layer's box (and rotation grip), else
    /// below it, inside the viewport (`text_quick_bar::place`).
    private func placeQuickBar(_ bar: NSView, over layer: NativeEditorLayer, outline: [CGPoint],
                               snapshot: NativeEditorSnapshot) -> Bool {
        let image = presentedImageRect
        let scale = image.width / CGFloat(snapshot.width)
        var points = outline
        if let grip = NativeEditorRotationHandle(outline: outline, radians: layer.rotation, displayScale: Double(scale),
                                                 canvas: CGSize(width: snapshot.width, height: snapshot.height)) {
            let r = CGFloat(grip.hitRadius)
            points += [CGPoint(x: grip.handle.x - r, y: grip.handle.y - r),
                       CGPoint(x: grip.handle.x + r, y: grip.handle.y + r)]
        }
        let xs = points.map { image.minX + $0.x * scale }, ys = points.map { image.minY + $0.y * scale }
        guard let minX = xs.min(), let maxX = xs.max(), let minY = ys.min(), let maxY = ys.max(),
              minX.isFinite, minY.isFinite else { return false }
        let bounds = viewportInput.bounds
        let offset = EditorTextQuickBar.offset
        let size = bar.frame.size
        let left = min(max(offset, (minX + maxX) / 2 - size.width / 2), bounds.width - size.width - offset)
        let above = minY - offset - size.height
        let top = above >= offset ? above : min(maxY + offset, bounds.height - size.height - offset)
        bar.frame.origin = NSPoint(x: max(offset, left), y: max(offset, top))
        return true
    }

    /// The layer quick bar for a selected, unlocked non-text layer under Select.
    private func updateLayerQuickBar() {
        guard let bar = layerQuickBar else { return }
        guard sectionControl?.selectedSegment == Section.layers, inlineTextInput == nil, !draining,
              selectionOverlay.startPoint == nil, let snapshot = state.snapshot, snapshot.width > 0,
              let layer = selectedLayer, layer.kind != .text, layer.visible, !layer.locked,
              let outline = layer.selectionOutline, !outline.isEmpty else {
            bar.isHidden = true
            return
        }
        bar.flips = layer.kind == .image
        bar.opacityPercent = layer.opacity
        let ready = layerActionsShown
        [bar.rotateLeft, bar.rotateRight, bar.flipHorizontal, bar.flipVertical].forEach { $0.isEnabled = ready }
        bar.opacity.isEnabled = ready
        bar.isHidden = !placeQuickBar(bar, over: layer, outline: outline, snapshot: snapshot)
    }

    /// Show the bar over the selected text layer under Select, mirroring the
    /// inspector's staged values, above (or below) its selection box.
    private func updateTextQuickBar() {
        updateLayerQuickBar()
        guard let bar = textQuickBar else { return }
        guard sectionControl?.selectedSegment == Section.layers, inlineTextInput == nil, !draining,
              selectionOverlay.startPoint == nil, let snapshot = state.snapshot, snapshot.width > 0,
              let layer = selectedLayer, layer.kind == .text, layer.visible,
              let outline = layer.selectionOutline, !outline.isEmpty else {
            bar.isHidden = true
            return
        }
        let titles = textFamily.itemArray.map(\.title)
        if bar.font.itemArray.map(\.title) != titles {
            bar.font.removeAllItems()
            for item in textFamily.itemArray {
                bar.font.addItem(withTitle: item.title)
                bar.font.lastItem?.representedObject = item.representedObject
            }
        }
        bar.font.selectItem(at: textFamily.indexOfSelectedItem)
        bar.font.isEnabled = textFamily.isEnabled
        if let size = Double(textSize.stringValue) { bar.fontSize = size }
        if let format = textFormat {
            bar.format.bold = format.bold; bar.format.italic = format.italic; bar.format.align = format.align
            bar.format.isEnabled = format.isEnabled
        }
        bar.isHidden = !placeQuickBar(bar, over: layer, outline: outline, snapshot: snapshot)
    }

    /// Shipping applies text properties as they change. A typing burst in one
    /// field (`field`) is one undo step; other changes are each their own.
    private func textControlsChanged(field: String?) {
        guard let layer = selectedLayer, layer.kind == .text, inlineTextInput == nil,
              let patch = stagedTextPatch(), !patch.isEmpty else { return }
        let key = field.map { "text:\(layer.id):\($0)" } ?? liveOnceKey("text")
        liveEdit(key: key, request: ["operation": "edit_text", "id": layer.id, "patch": patch])
    }

    /// The text fields' changes from the accepted style, or nil while a field
    /// holds a value that cannot apply yet (an empty or partial color, say).
    private func stagedTextPatch() -> [String: Any]? {
        guard let style = selectedLayer?.textStyle else { return nil }
        guard let size = Double(textSize.stringValue), size.isFinite,
              size == style.fontSize || (8...512).contains(size) else { return nil }
        let color = textColor?.selectedHex ?? style.color
        guard EditorColors.normalized(color) != nil || color == style.color else { return nil }
        var patch: [String: Any] = [:]
        if textEditor.string != style.text { patch["text"] = textEditor.string }
        if size != style.fontSize { patch["fontSize"] = size }
        if let family = textFamily.selectedItem?.representedObject as? String, family != style.fontFamily {
            patch["fontFamily"] = family
        }
        if let bold = textFormat?.bold, bold != style.bold { patch["bold"] = bold }
        if let italic = textFormat?.italic, italic != style.italic { patch["italic"] = italic }
        if let align = textFormat?.align, align != style.align { patch["align"] = align }
        if color != style.color { patch["color"] = color }
        let plateColor = textPlateColor?.selectedHex ?? style.background ?? "#ffffff"
        let background = textBackground.state == .off ? nil : plateColor
        if background != nil {
            guard EditorColors.normalized(plateColor) != nil
                    || plateColor == style.background else { return nil }
        }
        if background != style.background {
            if let background { patch["background"] = background }
            else { patch["background"] = NSNull() }
        }
        let rounded = textPresetRounded ?? style.roundedBackground
        if rounded != style.roundedBackground { patch["roundedBackground"] = rounded }
        if (textShadow.state == .on) != style.dropShadow { patch["dropShadow"] = textShadow.state == .on }
        if (textOutline.state == .on) != style.outlined { patch["outlined"] = textOutline.state == .on }
        if textShadow.state == .on, let shadow = style.shadowStyle, let staged = textShadowSettings?.shadowValue {
            // Only changed settings enter the patch, so authored precision survives.
            var shadowPatch: [String: Any] = [:]
            if staged.color != shadow.color {
                guard let value = PreferencesController.normalizeHex(staged.color) else { return nil }
                shadowPatch["color"] = value
            }
            if staged.opacity != shadow.opacity { shadowPatch["opacity"] = staged.opacity }
            if staged.blur != shadow.blur { shadowPatch["blur"] = staged.blur }
            if staged.offsetX != shadow.offsetX { shadowPatch["offsetX"] = staged.offsetX }
            if staged.offsetY != shadow.offsetY { shadowPatch["offsetY"] = staged.offsetY }
            if !shadowPatch.isEmpty { patch["dropShadowStyle"] = shadowPatch }
        }
        return patch
    }

    private func removeImageBackground(at point: NSPoint) {
        guard !state.busy else { return }
        // The slider's whole-number value is the wand's own 0–255 channel
        // distance; shipping stops the slider at 120.
        let tolerance = wandTolerance?.value ?? 36
        command(["operation": "remove_image_background",
                 "point": ["x": point.x, "y": point.y],
                 "tolerance": tolerance, "contiguous": wandContiguous.state == .on],
                message: "Removing image background…")
    }

    private func paintImageBackground(mode: EditorDrawOverlay.Shape, points: [NSPoint]) {
        guard mode.isBackgroundBrush, !state.busy else { return }
        guard let request = backgroundBrushRequest(mode: mode, points: points, reportErrors: true) else { return }
        command(request, message: mode == .erase ? "Erasing image background…" : "Restoring image background…")
    }

    private func backgroundBrushRequest(mode: EditorDrawOverlay.Shape, points: [NSPoint],
                                        reportErrors: Bool) -> [String: Any]? {
        // The sliders only produce whole numbers inside the shipping ranges.
        let size = brushSize?.value ?? 28
        let softness = brushSoftness?.value ?? 18
        drawOverlay.brushDiameter = CGFloat(size)
        return ["operation": "paint_image_background", "points": points.map { ["x": $0.x, "y": $0.y] },
                "size": size, "softness": softness, "mode": mode.rawValue]
    }

    private func cancelDrawing() {
        cropOverlay.cancelGesture()
        drawOverlay.cancelGesture()
        selectionOverlay.cancelGesture()
    }

    private var fittedImageRect: NSRect {
        guard viewportCanvasSize.width > 0, viewportCanvasSize.height > 0 else { return .zero }
        // Match Tauri's Fit: `(clientWidth - 56) / width`, 28pt a side of the
        // panel (the viewport already sits 18pt in), clamped to 2–100%;
        // manual zoom has its own 5–800% range.
        let inset: CGFloat = 2 * (28 - 18)
        let scale = min(1, max(0.02, (viewportBounds.width - inset) / viewportCanvasSize.width),
                        max(0.02, (viewportBounds.height - inset) / viewportCanvasSize.height))
        let size = NSSize(width: viewportCanvasSize.width * scale,
                          height: viewportCanvasSize.height * scale)
        return NSRect(x: (viewportBounds.width - size.width) / 2,
                      y: (viewportBounds.height - size.height) / 2,
                      width: size.width, height: size.height)
    }

    var presentedImageRect: NSRect {
        viewport.rect(fit: fittedImageRect, canvas: viewportCanvasSize) ?? fittedImageRect
    }

    private func configureViewportGestures(_ view: EditorViewportGestureView) {
        view.fileDropHandler = { [weak self, weak view] phase, urls, point, dragFrame in
            guard let self, let view else { return false }
            let convertedFrame = dragFrame.map { view.convert($0, to: self.viewportInput) }
            return self.handleFileDrop(phase, urls: urls,
                                       at: view.convert(point, to: self.viewportInput),
                                       dragFrame: convertedFrame)
        }
        view.onViewportZoom = { [weak self] factor, anchor in self?.scaleViewport(by: factor, anchor: anchor) }
        view.onViewportPan = { [weak self] delta in self?.panViewport(by: delta) }
        view.onViewportPanBegan = { [weak self] in self?.cancelDrawing() }
    }

    private func handleEditorEvent(_ event: NSEvent) -> Bool {
        if inspectorDivider.handlePointer(event) { return true }
        guard event.type == .keyDown else { return false }
        if draining { return true }
        if window.firstResponder === inspectorDivider { return inspectorDivider.handleShortcut(event) }
        if handleShapeFlyoutKey(event) { return true }
        if event.keyCode == 53, layerMenuID != nil {
            closeLayerMenu()
            return true
        }
        if event.keyCode == 53, !backgroundCard.isHidden {
            closeBackgroundCard()
            return true
        }
        guard state.snapshot != nil else { return false }
        let command = event.modifierFlags.contains(.command) || event.modifierFlags.contains(.control)
        let key = event.charactersIgnoringModifiers ?? ""
        if command && (key == "+" || key == "=" || event.keyCode == 24 || event.keyCode == 69) {
            scaleViewport(by: 1.25)
        } else if command && (key == "-" || key == "_" || event.keyCode == 27 || event.keyCode == 78) {
            scaleViewport(by: 1 / 1.25)
        } else if command && (key == "0" || event.keyCode == 82) {
            setViewportZoom(100)
        } else if command && key.lowercased() == "s"
                    && event.modifierFlags.isDisjoint(with: [.shift, .option]) {
            // Shipping saves from anywhere, fields and inline text included; a
            // repeat would start a second save once the first finished.
            if !event.isARepeat {
                if inlineTextInput != nil {
                    saveAfterTextInput = true
                    finishInlineTextInput(commit: true)
                } else if exportSaveButton?.isEnabled == true {
                    exportSaveButton?.performClick(nil)
                }
            }
        } else {
            // Field editors retain typing and deletion. Document shortcuts use
            // the same accepted-command and enabled-state gates as the buttons.
            let responder = window.firstResponder
            guard !(responder is NSTextView), !(responder is NSTextField),
                  !(responder is NSPopUpButton), !(responder is NSComboBox),
                  !(responder is NSSlider), !(responder is CompressionCompareView) else { return false }
            if event.keyCode == 53 {
                cancelDrawing(); cancelViewportPan(); clearCropSelection()
                selectCanvasLayer(nil)
                return true
            }
            // Enter confirms a drawn crop, as Escape cancels it.
            if (event.keyCode == 36 || event.keyCode == 76), !command, cropSelection != nil,
               !(responder is NSButton) || toolRailButtons.contains(where: { $0.button === responder }),
               let apply = applyCropButton, apply.isEnabled, !apply.isHidden {
                apply.performClick(nil)
                return true
            }
            if !command && !event.modifierFlags.contains(.option)
                && activateToolShortcut(key.lowercased()) { return true }
            let button: CaptureButton?
            if command && key.lowercased() == "z" {
                // Undo/Redo buttons hide at or below 1040pt, like shipping; the keys still work.
                cancelDrawing(); cancelViewportPan()
                if event.modifierFlags.contains(.shift) { redoDocument() } else { undoDocument() }
                return true
            } else if command && !event.modifierFlags.contains(.shift) && key.lowercased() == "y" {
                cancelDrawing(); cancelViewportPan()
                redoDocument()
                return true
            } else if command && event.modifierFlags.contains(.shift) && key.lowercased() == "c" {
                // Shipping: ⇧⌘C copies the edited image; ⌘C copies the layer.
                if !event.isARepeat, copyImageButton?.isEnabled == true { copyImageButton?.performClick(nil) }
                return true
            } else if command && key.lowercased() == "d" {
                button = duplicateButton
            } else if command && key.lowercased() == "c" {
                if selectedLayerID != nil {
                    copyLayer(id: selectedLayerID)
                } else if !event.isARepeat, copyImageButton?.isEnabled == true {
                    copyImageButton?.performClick(nil)
                }
                return true
            } else if command && key.lowercased() == "v" {
                pasteLayer(after: selectedLayerID)
                return true
            } else if event.keyCode == 51 || event.keyCode == 117 {
                button = deleteButton
            } else if (123...126).contains(event.keyCode) {
                // Native tables and segmented selectors keep arrow navigation.
                if responder is NSControl && !(responder is CaptureButton) { return false }
                guard !state.busy, let layer = selectedLayer, !layer.locked else { return true }
                let distance = event.modifierFlags.contains(.shift) ? 10.0 : 1.0
                let delta: (Double, Double)
                switch event.keyCode {
                case 123: delta = (-distance, 0)
                case 124: delta = (distance, 0)
                case 125: delta = (0, distance)
                default: delta = (0, -distance)
                }
                cancelDrawing(); cancelViewportPan()
                layerCommand(layer, edit: ["action": "translate", "delta_x": delta.0,
                                           "delta_y": delta.1], message: "Moving layer…")
                return true
            } else { return false }
            if button?.isEnabled == true {
                cancelDrawing(); cancelViewportPan()
                button?.performClick(nil)
            }
        }
        return true
    }

    private func activateToolShortcut(_ key: String) -> Bool {
        let tool: (section: Int, shape: EditorDrawOverlay.Shape?)
        switch key {
        case "v": tool = (Section.layers, nil)
        case "c": tool = (Section.geometry, nil)
        case "t": tool = (Section.draw, .text)
        case "r": tool = (Section.draw, .rectangle)
        case "o": tool = (Section.draw, .ellipse)
        case "l": tool = (Section.draw, .line)
        case "d": tool = (Section.draw, .diamond)
        case "s": tool = (Section.draw, .star)
        case "a": tool = (Section.draw, .arrow)
        case "p": tool = (Section.draw, .pen)
        case "b": tool = (Section.draw, lastBackgroundTool)
        default: return false
        }
        // Native text/picker controls retain letter navigation; clicking a
        // button or layer row must not disable single-letter tool shortcuts.
        if let responder = window.firstResponder, responder is NSControl,
           !(responder is CaptureButton), !(responder is EditorLayerTable) {
            return false
        }
        // The tool rail's enabled state (`updateToolRail`).
        guard !controlsBusy || inlineTextInput != nil, !importLoading else { return true }
        activateTool(section: tool.section, shape: tool.shape)
        return true
    }

    private func activateTool(section: Int, shape: EditorDrawOverlay.Shape?) {
        // A rail/flyout choice finishes the latest buffer through the existing
        // transaction before changing tools, even while a preview is pending.
        if var input = inlineTextInput {
            input.nextTool = (section, shape)
            inlineTextInput = input
            finishInlineTextInput(commit: true)
            return
        }
        // Shipping clears selection even when reactivating the current tool.
        // The table's selection callback also resets its outline and inspector.
        if section != Section.layers { layerTable.deselectAll(nil) }
        if sectionControl.selectedSegment == section {
            if let shape, drawOverlay.shape == shape { return }
            if section == Section.layers || (section == Section.geometry && cropActive) {
                return
            }
        }
        cancelDrawing(); cancelViewportPan()
        if sectionControl.selectedSegment != section {
            sectionControl.selectedSegment = section
            changeSection()
        }
        if let shape {
            drawShape = shape
            changeDrawTool()
        } else if section == Section.geometry {
            beginCrop()
        }
    }

    @objc private func changeZoomPreset() {
        guard let value = zoomPreset.selectedItem?.representedObject as? Double else { return }
        if value == 0 { fitViewport() } else { setViewportZoom(value) }
    }

    @objc private func changeZoomSlider() {
        guard let percent = NativeEditorViewport.sliderZoom(position: zoomSlider.doubleValue) else { return }
        setViewportZoom(percent)
    }

    private func publishZoomPreset() {
        let current = viewport.zoomPercent
        let displayed = displayedZoomPercent
        zoomSlider.doubleValue = NativeEditorViewport.sliderPosition(percent: displayed) ?? 0
        let description = current == 0 ? "Fit (\(format(displayed))%)" : "\(format(current))%"
        zoomSlider.setAccessibilityValueDescription(description)
        zoomSlider.toolTip = "Canvas zoom: \(description). Drag to zoom from 5% to 800%."
        var values: [Double] = [0, 50, 100, 200]
        if !values.contains(current) { values.insert(current, at: 1) }
        if zoomPreset.itemArray.compactMap({ $0.representedObject as? Double }) != values {
            zoomPreset.removeAllItems()
            for value in values {
                zoomPreset.addItem(withTitle: value == 0 ? "Fit" : "\(format(value))%")
                zoomPreset.lastItem?.representedObject = value
            }
        }
        zoomPreset.selectItem(at: values.firstIndex(of: current) ?? 0)
        fitButton?.selected = current == 0; fitButton?.needsDisplay = true
        publishZoomLimits(ready: state.snapshot != nil && !controlsBusy && inlineTextInput == nil && !draining)
    }

    /// The zoom shown to the user: Fit resolves to the fitted image's scale.
    private var displayedZoomPercent: Double {
        guard viewport.zoomPercent == 0 else { return viewport.zoomPercent }
        let fitted = Double(fittedImageRect.width) / Double(max(1, viewportCanvasSize.width))
        return fitted * 100
    }

    /// Shipping disables − and + at the 5% and 800% bounds.
    private func publishZoomLimits(ready: Bool) {
        let displayed = displayedZoomPercent
        zoomOutButton?.isEnabled = ready && displayed > 5 + 0.05
        zoomInButton?.isEnabled = ready && displayed < 800 - 0.05
    }

    private func fitViewport() { cancelViewportPan(); changeViewport(to: NativeEditorViewport()) }
    private func recenterViewport() {
        cancelViewportPan()
        var next = viewport; next.panX = 0; next.panY = 0; changeViewport(to: next)
    }
    private func setViewportZoom(_ percent: Double) {
        zoomViewport(to: percent, anchor: NSPoint(x: viewportBounds.width / 2, y: viewportBounds.height / 2))
    }
    private func scaleViewport(by factor: Double, anchor: NSPoint? = nil) {
        guard factor.isFinite, factor > 0 else { return }
        let current = displayedZoomPercent
        zoomViewport(to: current * factor,
                     anchor: anchor ?? NSPoint(x: viewportBounds.width / 2, y: viewportBounds.height / 2))
    }
    private func zoomViewport(to percent: Double, anchor: NSPoint) {
        guard let next = viewport.zoomed(to: percent, anchor: anchor,
            fit: fittedImageRect, canvas: viewportCanvasSize) else { return }
        cancelViewportPan()
        changeViewport(to: next)
    }
    private func panViewport(by delta: NSPoint) {
        guard delta.x.isFinite, delta.y.isFinite else { return }
        var next = viewport; next.panX += delta.x; next.panY += delta.y; changeViewport(to: next)
    }
    private func changeViewport(to next: NativeEditorViewport) {
        cancelDrawing(); viewport = next; updateViewportGeometry()
    }
    private func cancelViewportPan() {
        viewportInput.cancelViewportPan(); drawOverlay.cancelViewportPan(); selectionOverlay.cancelViewportPan()
        cropOverlay.cancelViewportPan()
    }
    private func updateViewportGeometry() {
        preview.frame = presentedImageRect
        canvasSurface.isHidden = editedImage == nil || presentedImageRect.isEmpty
        canvasSurface.frame = presentedImageRect.insetBy(dx: -1, dy: -1)
        let vp = viewportInput.bounds
        let allEdgesOffscreen = presentedImageRect.minX < vp.minX - 64
            && presentedImageRect.minY < vp.minY - 64
            && presentedImageRect.maxX > vp.maxX + 64
            && presentedImageRect.maxY > vp.maxY + 64
        let maskInterior = !(state.snapshot?.hasOpaqueBackground == true)
        if let layer = canvasSurface.layer {
            if allEdgesOffscreen {
                if canvasSurfaceShadowSize != .zero {
                    canvasSurfaceShadowSize = .zero
                    BoxShadowLayers.remove(from: layer)
                }
            } else if canvasSurface.bounds.size != canvasSurfaceShadowSize
                || canvasSurfaceShadowMasked != maskInterior {
                canvasSurfaceShadowSize = canvasSurface.bounds.size
                canvasSurfaceShadowMasked = maskInterior
                BoxShadowLayers.install(tokens.shadow("shadow-lg"), on: layer, bounds: canvasSurface.bounds,
                                        radius: 0, maskInterior: maskInterior)
            }
        }
        recenterButton?.isHidden = editedImage == nil
            || !EditorChrome.canvasOffscreen(viewport: vp, canvas: presentedImageRect)
        updateInlineTextFrame()
        updateTextQuickBar()
        let zoomState = (viewport.zoomPercent, displayedZoomPercent)
        if lastZoomPresetState == nil
            || lastZoomPresetState?.0 != zoomState.0
            || lastZoomPresetState?.1 != zoomState.1
        {
            lastZoomPresetState = zoomState
            publishZoomPreset()
        }
        if !drawOverlay.isHidden { drawOverlay.needsDisplay = true }
        if !selectionOverlay.isHidden { selectionOverlay.needsDisplay = true }
        if !cropOverlay.isHidden { cropOverlay.needsDisplay = true }
        publishComparison()
        selectionOverlay.layoutExpandButton()
        if !dropGuideView.isHidden { dropGuideView.needsDisplay = true }
        if !trimPreviewView.isHidden { trimPreviewView.needsDisplay = true }
    }

    private func publishTextInputPresentation(_ presentation: EditorPresentation) {
        publish(presentation, resetCrop: false)
        updateInlineTextFrame()
    }

    private func showInlineTextEditor(selectAtEnd: Bool = false) {
        guard inlineTextInput != nil, let inlineTextFrame else { return }
        inlineTextFrame.isHidden = false
        updateInlineTextFrame()
        publishComparison() // Inline text fades the comparison away.
        window.makeFirstResponder(inlineTextEditor)
        if selectAtEnd {
            inlineTextEditor.setSelectedRange(NSRange(location: inlineTextEditor.string.utf16.count, length: 0))
        }
    }

    private func hideInlineTextEditor() {
        defer { publishComparison() }
        // Escape leaves the text view first responder; hiding its frame must
        // not leave document Undo routed to that invisible field. Preserve a
        // control the user already focused by clicking away.
        // The canvas overlays were hidden during input. Restore their state
        // before asking AppKit to make the active canvas first responder.
        updateDrawing()
        if window.firstResponder === inlineTextEditor { focusActiveCanvas() }
        inlineTextFrame?.isHidden = true
        inlineTextStyleKey = nil
    }

    /// The layer the inline editor draws: the session's transient layer once
    /// Begin is accepted, else the existing layer or the layer a Text click
    /// creates (`inline_text_layout`, shared with the wgpu host).
    private func inlineTextLayout() -> NativeInlineTextLayout? {
        guard let input = inlineTextInput else { return nil }
        if state.snapshot?.activeTextInput?.inputID == input.inputID,
           let layout = state.snapshot?.activeTextLayout { return layout }
        let target = input.beginTarget
        let existing = target?["kind"] as? String == "existing" ? target?["id"] as? String : nil
        if let id = input.layerID ?? existing, let element = documentTextElement(id),
           let layout = NativeInlineTextLayout.resolve(element: element) {
            return layout
        }
        if let create = target?["create"] as? [String: Any], let layout = NativeInlineTextLayout.resolve(create: create) {
            return layout
        }
        // A layer the shared layout cannot read still gets a usable box at
        // the click, in the default face.
        return NativeInlineTextLayout.resolve(create: [
            "point": ["x": Double(input.anchor.x), "y": Double(input.anchor.y)], "text": "",
            "fontSize": min(512, max(8, input.fontSize)), "fontFamily": "sans", "color": "#111318",
        ])
    }

    private func documentTextElement(_ id: String) -> [String: Any]? {
        guard let json = state.snapshot?.documentJSON,
              let document = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any],
              let elements = document["elements"] as? [[String: Any]] else { return nil }
        return elements.first { $0["id"] as? String == id && $0["kind"] as? String == "text" }
    }

    /// Shipping inline editor geometry: the layer's plate or glyph box
    /// scaled to the canvas, its padding, face, colour,
    /// outline and alignment, rotated about the frame centre. The published
    /// preview omits this layer while the input is active.
    private func updateInlineTextFrame() {
        guard let inlineTextFrame, !inlineTextFrame.isHidden, let snapshot = state.snapshot,
              let layout = inlineTextLayout() else { return }
        let image = presentedImageRect
        guard image.width > 0, image.height > 0, snapshot.width > 0,
              image.minX.isFinite, image.minY.isFinite, image.width.isFinite else { return }
        let scale = image.width / CGFloat(snapshot.width)
        let pad = layout.padding.map { $0 * scale } // top, right, bottom, left
        let alpha = min(1, max(0, layout.opacity / 100))
        let color = NSColor(hex: String(layout.color.prefix(7))) ?? tokens.color("text")
        let font = EditorTextFaces.font(family: layout.fontFamily, name: snapshot.fontFamilies[layout.fontFamily],
                                        bold: layout.bold, italic: layout.italic,
                                        size: max(1, layout.fontSize * scale))
        let lineHeight = max(1, layout.lineHeight * scale)
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = layout.align == "center" ? .center : layout.align == "right" ? .right : .left
        paragraph.minimumLineHeight = lineHeight; paragraph.maximumLineHeight = lineHeight
        paragraph.lineBreakMode = layout.autoWidth ? .byClipping : .byWordWrapping
        var attributes: [NSAttributedString.Key: Any] = [
            .font: font, .paragraphStyle: paragraph,
            // CSS line-height centres the glyphs in each line box.
            .baselineOffset: max(0, (lineHeight - (font.ascender - font.descender)) / 2),
            .foregroundColor: layout.outlined ? NSColor.clear : color.withAlphaComponent(alpha),
        ]
        if layout.outlined, layout.fontSize > 0 {
            // `-webkit-text-stroke` over a transparent fill; a positive width strokes only.
            attributes[.strokeColor] = color.withAlphaComponent(alpha)
            attributes[.strokeWidth] = layout.outlineWidth / layout.fontSize * 100
        }
        let text = inlineTextEditor.string
        let measured = NSAttributedString(string: text.isEmpty ? " " : text, attributes: attributes)
        let acceptedWidth = max(0, layout.frame.width * scale - pad[1] - pad[3])
        let wrapWidth = layout.autoWidth ? CGFloat.greatestFiniteMagnitude : max(1, acceptedWidth)
        let bounds = measured.boundingRect(with: NSSize(width: wrapWidth, height: .greatestFiniteMagnitude),
                                           options: [.usesLineFragmentOrigin])
        // Auto-width labels grow with the buffer before the session refits
        // them; the accepted box keeps its left edge, centre or right edge.
        // Size every keystroke with the session's own fit (`fit_auto_width`:
        // the widest line plus 0.35em, or 8em while blank) and never swap to
        // the accepted frame, so the box and plate do not shrink on each key
        // and grow back when the session answers.
        let contentWidth: CGFloat
        if layout.autoWidth {
            let size = layout.fontSize
            let minimum = max(8, (size * 0.5).rounded())
            let blank = text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            let fitted = blank ? max(minimum, (size * 8).rounded())
                : max(minimum, ceil(bounds.width / scale + size * 0.35))
            contentWidth = fitted * scale
        } else {
            contentWidth = acceptedWidth
        }
        // `boundingRect` with `.usesLineFragmentOrigin` already includes the
        // extra line fragment for a trailing newline, so adding another line
        // height would double-count it and shrink the box on the next key.
        // Keep the explicit newline count as a floor to match `editor_text`.
        let lineCount = text.utf8.reduce(into: 1) { if $1 == 0x0A { $0 += 1 } }
        let contentHeight = max(ceil(CGFloat(lineCount) * lineHeight), ceil(bounds.height))
        let width = contentWidth + pad[1] + pad[3]
        let height = contentHeight + pad[0] + pad[2]
        let acceptedLeft = image.minX + layout.frame.minX * scale
        let acceptedRight = acceptedLeft + layout.frame.width * scale
        let left: CGFloat
        if layout.autoWidth && layout.align == "center" {
            left = (acceptedLeft + acceptedRight) / 2 - width / 2
        } else if layout.autoWidth && layout.align == "right" {
            left = acceptedRight - width
        } else {
            left = acceptedLeft
        }
        let textFrame = NSRect(x: left, y: image.minY + layout.frame.minY * scale, width: width, height: height)
        guard textFrame.minX.isFinite, textFrame.minY.isFinite else { return }
        let outset = inlineTextFrame.outset
        inlineTextFrame.frameCenterRotation = 0
        inlineTextFrame.frame = textFrame.insetBy(dx: -outset, dy: -outset)
        // The superview is flipped (y down), so a positive angle turns
        // clockwise like the document's rotation.
        inlineTextFrame.frameCenterRotation = layout.rotation * 180 / .pi
        inlineTextFrame.plateColor = layout.background
            .flatMap { NSColor(hex: String($0.prefix(7))) }?.withAlphaComponent(alpha)
        inlineTextFrame.plateRadius = layout.plateRadius * scale
        let editorFrame = NSRect(x: outset + pad[3], y: outset + pad[0],
                                 width: max(1, width - pad[1] - pad[3]), height: max(1, height - pad[0] - pad[2]))
        inlineTextEditor.frame = editorFrame
        inlineTextEditor.textContainer?.containerSize = NSSize(width: editorFrame.width,
                                                               height: CGFloat.greatestFiniteMagnitude)
        inlineTextEditor.insertionPointColor = color
        inlineTextEditor.selectedTextAttributes = [
            .backgroundColor: tokens.color("theme-accent").withAlphaComponent(0.2),
        ]
        // Restyling the storage would end an IME composition; wait for it.
        let key = "\(font.fontName):\(font.pointSize):\(lineHeight):\(layout.align):\(layout.color):"
            + "\(layout.outlined):\(alpha)"
        inlineTextEditor.typingAttributes = attributes
        if key != inlineTextStyleKey, !inlineTextEditor.hasMarkedText(), let storage = inlineTextEditor.textStorage {
            storage.setAttributes(attributes, range: NSRange(location: 0, length: storage.length))
            inlineTextStyleKey = key
        }
    }

    private func updateDrawing() {
        updateToolRail()
        let inputResolved = inlineTextInput == nil && !draining
        let cropReady = sectionControl?.selectedSegment == Section.geometry && state.snapshot != nil
            && !controlsBusy && inputResolved
        let active = sectionControl?.selectedSegment == Section.draw
            && state.snapshot != nil && !controlsBusy && inputResolved
        let selectionReady = toolShowsTransformChrome
            && state.snapshot != nil && !controlsBusy && inputResolved && !importLoading
        // Park focus before hiding its overlay, otherwise AppKit advances to
        // the divider. Do not resign an overlay that stays visible: that would
        // cancel its gesture. Explicit divider/field focus stays untouched.
        if (window.firstResponder === cropOverlay && !(cropReady && cropActive))
            || (window.firstResponder === drawOverlay && !active)
            || (window.firstResponder === selectionOverlay && !selectionReady) {
            window.makeFirstResponder(viewportInput)
        }
        cropOverlay.croppingEnabled = cropReady && cropActive
        cropAspect.isEnabled = cropReady && cropActive
        eraserMode?.isEnabled = state.snapshot != nil && !controlsBusy && inputResolved
        wandTolerance?.isEnabled = active; wandContiguous.isEnabled = active
        brushSize?.isEnabled = active; brushSoftness?.isEnabled = active
        createTextPreset.isEnabled = active && createTextPreset.numberOfItems > 1
        createTextSize.isEnabled = active
        // Selected text edits stay editable while an
        // edit applies; changes made meanwhile queue (see `liveEdit`).
        let textReady = sectionControl?.selectedSegment != Section.geometry && state.snapshot != nil
            && inputResolved && selectedLayer?.kind == .text
        textEditor.isEditable = textReady
        textFamily.isEnabled = textReady && textFamily.numberOfItems > 1
        textPreset.isEnabled = textReady && textPreset.numberOfItems > 1
        let textFields: [NSControl] = [textSize, textBackground, textShadow]
        textFields.forEach { $0.isEnabled = textReady }
        textFormat?.isEnabled = textReady
        textColor?.isEnabled = textReady; textPlateColor?.isEnabled = textReady
        textShadowSettings?.isEnabled = textReady
        // Freeze the native responder only during an accepted Finish and restore
        // its normal state once that input has resolved.
        inlineTextEditor.isEditable = inlineTextInput?.finishInFlight != true && !draining
        drawOverlay.drawingEnabled = active
        if !active || drawShape != .wand { hideWandLoupe() }
        selectionOverlay.selectedOnly = sectionControl?.selectedSegment == Section.draw
        selectionOverlay.selectionEnabled = selectionReady
        if window.firstResponder === viewportInput, state.snapshot != nil,
           !controlsBusy, inputResolved, !importLoading {
            focusActiveCanvas()
        }
        updateTextQuickBar()
    }

    /// Properties for the selected layer, top to bottom: the heading, then
    /// image Width/Height/X/Y or the text fields, annotation style, Curve and
    /// the Shift rotation snap. Hidden groups take no space.
    private func layoutLayerInspectorTail() {
        guard let curveControls, let layerGeometryHint else { return }
        let layer = selectedLayer
        layerPropertiesHeading.stringValue = layer.map {
            toolShowsTransformChrome ? ($0.kind == .image ? $0.name : $0.rowKind)
                : EditorChrome.toolLabel(drawShape == .text ? "t" : drawShape.rawValue)
        } ?? ""
        layerPropertiesHeading.isHidden = layer == nil
        layerPropertiesRule.isHidden = layer == nil
        // The pinned 48 pt heading is outside this body. Its `--s-4` margin
        // and `--s-5` section padding remain; Shift rotation snap comes first.
        let pad: CGFloat = 12
        var y: CGFloat = 8 + pad
        let transforms = layer != nil && toolShowsTransformChrome
        rotationSnapLabel.isHidden = !transforms; rotationSnap.isHidden = !transforms
        rotationSnapHint.isHidden = !transforms; layerSectionRule.isHidden = !transforms
        if transforms {
            rotationSnapLabel.frame.origin.y = y
            rotationSnap.frame.origin.y = y + 22
            rotationSnapHint.frame.origin.y = rotationSnap.frame.maxY + pad
            y = rotationSnapHint.frame.maxY + pad
            layerSectionRule.frame.origin.y = y
            y += 1 + pad
        }
        let image = layer?.kind == .image
        let geometryViews: [NSView] = layerGeometryLabels + [layerWidth, layerHeight, layerX, layerY, layerGeometryHint]
        geometryViews.forEach { $0.isHidden = !image }
        if image {
            for (index, field) in [layerWidth, layerHeight, layerX, layerY].enumerated() {
                let x = CGFloat(index % 2) * inspectorPairX
                let rowY = y + CGFloat(index / 2) * 58
                layerGeometryLabels[index].frame.origin = NSPoint(x: x, y: rowY)
                field.frame.origin = NSPoint(x: x, y: rowY + 22)
            }
            layerGeometryHint.stringValue = EditorChrome.layerGeometry(layer?.locked == true ? "locked" : "proportional")
            layerGeometryHint.frame.origin.y = y + 116
            y = layerGeometryHint.frame.maxY + 12
        }
        let text = layer?.kind == .text
        for control in textControls where control !== textShadowSettings { control.isHidden = !text }
        if text {
            updateTextShadowControls()
            y = layoutTextControls(top: y) + 12
        } else {
            textShadowSettings?.isHidden = true
        }
        annotationControls.frame.origin.y = y
        if annotationControlsHeight > 0 { y += annotationControlsHeight + 8 }
        curveControls.frame.origin = CGPoint(x: 0, y: y)
        if !curveControls.isHidden { y += curveControls.frame.height + 8 }
        layerContent.frame.size.height = layer == nil ? 0 : y + pad
    }

    /// Accepted Width/Height/X/Y for fields the user is not typing in.
    private func publishLayerGeometry() {
        let layer = selectedLayer
        for (field, value) in [(layerWidth, layer?.width), (layerHeight, layer?.height),
                               (layerX, layer?.x), (layerY, layer?.y)] {
            guard field.currentEditor() == nil else { continue }
            field.stringValue = value.map { format($0.rounded()) } ?? ""
        }
    }

    private func curveCanvasLayer(_ id: String, edit: [String: Any]) {
        guard !state.busy, let layer = state.snapshot?.layers.first(where: { $0.id == id }),
              !layer.locked || edit["kind"] as? String == "bend" || edit["kind"] as? String == "straighten" else { return }
        command(["operation": "layer", "id": id, "edit": ["action": "curve", "edit": edit]],
                message: "Editing curve…", preferredSelection: id)
    }

    private func expandSelectedCanvas() {
        guard !state.busy, let id = selectedLayer?.id, state.snapshot?.canvasExpand[id] != nil else { return }
        command(["operation": "layer", "id": id, "edit": ["action": "expand_canvas"]],
                message: "Expanding canvas…", preferredSelection: id)
    }

    /// Shipping double-click on a line/arrow: remove a control dot, add a point
    /// on the selected path, or select an unselected path and add a point.
    private func curveDoubleClick(at point: CGPoint, radius: Double) -> Bool {
        guard !state.busy, let json = state.snapshot?.documentJSON else { return false }
        if let layer = selectedLayer, layer.visible, !layer.locked, state.snapshot?.curveHandles[layer.id] != nil,
           let hit = try? NativeEditorCanvas.curveHit(documentJSON: json, layerID: layer.id,
                                                      point: point, radius: radius) {
            if hit.handleKind == "control", let index = hit.handleIndex {
                curveCanvasLayer(layer.id, edit: ["kind": "remove", "index": index]); return true
            }
            if hit.handle != nil { return true }
            if hit.onPath, let closest = hit.closest {
                curveCanvasLayer(layer.id, edit: ["kind": "insert",
                    "point": ["x": Double(closest.x), "y": Double(closest.y)]])
                return true
            }
        }
        guard sectionControl.selectedSegment == Section.layers,
              let id = try? NativeEditorHitTesting.hit(documentJSON: json, textBoundsJSON: state.snapshot?.textBoundsJSON, point: point, tolerance: radius),
              id != selectedLayer?.id, state.snapshot?.curveHandles[id] != nil,
              let hit = try? NativeEditorCanvas.curveHit(documentJSON: json, layerID: id, point: point, radius: radius),
              hit.onPath, let closest = hit.closest else { return false }
        curveCanvasLayer(id, edit: ["kind": "insert", "point": ["x": Double(closest.x), "y": Double(closest.y)]])
        return true
    }

    private static func outlinePointsContain(_ points: [CGPoint], point: CGPoint, margin: CGFloat) -> Bool {
        guard let first = points.first else { return true }
        var minX = first.x, maxX = first.x, minY = first.y, maxY = first.y
        for p in points.dropFirst() {
            if p.x < minX { minX = p.x }
            if p.x > maxX { maxX = p.x }
            if p.y < minY { minY = p.y }
            if p.y > maxY { maxY = p.y }
        }
        return point.x >= minX - margin && point.x <= maxX + margin
            && point.y >= minY - margin && point.y <= maxY + margin
    }

    private static func curveHandlesContain(_ handles: NativeCurveHandles, point: CGPoint, margin: CGFloat) -> Bool {
        var pts = [handles.start, handles.end]
        pts.append(contentsOf: handles.controls)
        pts.append(contentsOf: handles.starters)
        pts.append(contentsOf: handles.path)
        return outlinePointsContain(pts, point: point, margin: margin)
    }

    private func curveHoverHint(at point: CGPoint, radius: Double) -> String? {
        guard !state.busy, let snapshot = state.snapshot else { return nil }
        let json = snapshot.documentJSON
        let margin = CGFloat(radius + 16)
        if let layer = selectedLayer, layer.visible, !layer.locked,
           let handles = snapshot.curveHandles[layer.id],
           Self.curveHandlesContain(handles, point: point, margin: margin),
           let hint = (try? NativeEditorCanvas.curveHit(documentJSON: json, layerID: layer.id,
                                                        point: point, radius: radius))?.hint {
            return hint
        }
        // This runs on every mouse move, and the hit test parses the whole
        // document; only an unselected curve layer near the pointer can produce the hint.
        let selectedID = selectedLayer?.id
        guard sectionControl.selectedSegment == Section.layers,
              snapshot.curveHandles.contains(where: { id, handles in
                  id != selectedID && Self.curveHandlesContain(handles, point: point, margin: margin)
              }),
              let id = try? NativeEditorHitTesting.hit(documentJSON: json, textBoundsJSON: snapshot.textBoundsJSON, point: point, tolerance: radius),
              id != selectedID, snapshot.curveHandles[id] != nil,
              let hit = try? NativeEditorCanvas.curveHit(documentJSON: json, layerID: id, point: point, radius: radius),
              hit.onPath else { return nil }
        return "Click to select · double-click path to add curve points"
    }

    /// File drags over any canvas gesture view. Points and optional drag preview
    /// frames are in viewport coordinates.
    func handleFileDrop(_ phase: EditorViewportGestureView.FileDropPhase, urls: [URL],
                        at point: NSPoint, dragFrame: CGRect? = nil) -> Bool {
        switch phase {
        case .exit:
            dropGuideView.active = false; dropGuideView.guide = nil; dropGuideView.dragPreviewFrame = nil
            return true
        case .hover:
            guard let snapshot = state.snapshot, state.artifactID != nil, inlineTextInput == nil else {
                dropGuideView.active = false; dropGuideView.guide = nil; dropGuideView.dragPreviewFrame = nil
                return false
            }
            let image = presentedImageRect
            let documentPoint = image.width > 0 && image.height > 0
                ? CGPoint(x: (point.x - image.minX) * snapshot.width / image.width,
                          y: (point.y - image.minY) * snapshot.height / image.height) : nil
            dropGuideView.canvasSize = NSSize(width: snapshot.width, height: snapshot.height)
            dropGuideView.dragPreviewFrame = dragFrame
            dropGuideView.guide = try? NativeEditorCanvas.dropGuide(documentJSON: snapshot.documentJSON,
                selectedID: selectedLayerID, point: documentPoint)
            dropGuideView.active = true
            return true
        case .drop:
            let guide = dropGuideView.guide
            dropGuideView.active = false; dropGuideView.guide = nil; dropGuideView.dragPreviewFrame = nil
            guard acceptsImageImports else { return false }
            let images = urls.filter(NativeEditorCanvas.isSupportedImage)
            guard !images.isEmpty else { showError(NativeEditorCanvas.dropUnsupported); return false }
            selectionOverlay.cancelGesture()
            enqueueImports(images.map(ImportSource.file), point: guide?.point)
            return true
        }
    }

    private func selectCanvasLayer(_ id: String?) {
        guard !state.busy else { return }
        selectedLayerID = id
        if let id, let index = state.snapshot?.layers.firstIndex(where: { $0.id == id }) { selectedLayerIndex = index }
        reconcileLayerSelection(state.snapshot?.layers ?? [], allowFallback: false)
    }

    private func moveCanvasLayer(_ id: String, dx: CGFloat, dy: CGFloat, displayScale: Double) {
        guard !state.busy, let layer = state.snapshot?.layers.first(where: { $0.id == id }),
              !layer.locked else { return }
        command(["operation": "layer", "id": id,
                 "edit": ["action": "drag_move", "delta_x": Double(dx), "delta_y": Double(dy),
                          "display_scale": displayScale]],
                message: "Moving layer…", preferredSelection: id)
    }

    private func resizeCanvasLayer(_ id: String, handle: String, current: CGPoint,
                                   displayScale: Double, lockAspect: Bool) {
        guard !state.busy, let layer = state.snapshot?.layers.first(where: { $0.id == id }),
              layer.visible, !layer.locked else { return }
        command(["operation": "layer", "id": id, "edit": [
            "action": "resize", "handle": handle,
            "current": ["x": current.x, "y": current.y],
            "display_scale": displayScale, "lock_aspect": lockAspect,
        ]], message: "Resizing layer…", preferredSelection: id)
    }

    private func rotateCanvasLayer(_ id: String, radians: Double) {
        guard !state.busy, let layer = state.snapshot?.layers.first(where: { $0.id == id }),
              layer.visible, !layer.locked else { return }
        command(["operation": "layer", "id": id,
                 "edit": ["action": "rotate", "radians": radians]],
                message: "Rotating layer…", preferredSelection: id)
    }

    private func chooseImage() {
        guard acceptsImageImports, let artifactID = state.artifactID else { return }
        selectionOverlay.cancelGesture()
        let token = importToken
        let generation = state.generation
        // Decode the complete accepted selection before committing any layer.
        let completion: ([URL]) -> Void = { [weak self] urls in
            DispatchQueue.main.async {
                guard let self, self.importToken == token,
                      self.state.generation == generation, self.state.artifactID == artifactID else { return }
                defer { self.updateControls() }
                guard !urls.isEmpty else { return }
                let images = urls.filter(NativeEditorCanvas.isSupportedImage)
                guard !images.isEmpty else { self.showError(NativeEditorCanvas.dropUnsupported); return }
                self.enqueueImports(images.map(ImportSource.file), point: nil)
            }
        }
        if let imagePicker {
            imagePicker(window, completion)
            return
        }
        let panel = Self.imagePanel()
        panel.beginSheetModal(for: window) { response in
            completion(response == .OK ? panel.urls : [])
        }
    }

    private var acceptsImageImports: Bool {
        state.artifactID != nil && state.snapshot != nil && inlineTextInput == nil
            && window.attachedSheet == nil && !draining && !closeRequested
    }

    private func enqueueImports(_ sources: [ImportSource], point: CGPoint?) {
        importQueue.append((sources, point))
        startNextImport()
    }

    /// Like shipping's imageImportQueueRef, keep batches in acceptance order,
    /// decode only one at a time and apply each to the latest document.
    private func startNextImport() {
        guard !importLoading, !importQueue.isEmpty, let artifactID = state.artifactID else { return }
        let next = importQueue.removeFirst()
        decodeImports(next.sources, point: next.point, token: importToken,
                      generation: state.generation, artifactID: artifactID)
    }

    /// Decode the whole batch off the main thread, then import as one undoable
    /// edit. Only the first image uses the drop guide point.
    private func decodeImports(_ sources: [ImportSource], point: CGPoint?, token: Int, generation: Int, artifactID: String) {
        guard importToken == token, state.generation == generation, state.artifactID == artifactID else { return }
        importLoading = true
        editorError = nil
        updateControls()
        let decoder = imageDecoder
        let sourceIDs = sources.map { source -> String? in
            guard case .file(let url) = source else { return nil }
            return PreparedDrags.artifactID(for: url)
        }
        Self.imageDecodeQueue.async {
            let result = Result { () throws -> [EditorDecodedImage] in
                var images: [EditorDecodedImage] = []
                var retainedPixels = 0
                for (source, sourceID) in zip(sources, sourceIDs) {
                    var image: EditorDecodedImage
                    switch source {
                    case .file(let url): image = try decoder(url)
                    case .bytes(let data): image = try EditorImageDecoder.decode(data)
                    }
                    image.sourceArtifactID = sourceID
                    retainedPixels = try EditorImageDecoder.validateDimensions(
                        width: image.width, height: image.height, retainedPixels: retainedPixels)
                    images.append(image)
                }
                return images
            }
            DispatchQueue.main.async { [weak self] in
                guard let self, self.importToken == token,
                      self.state.generation == generation,
                      self.state.artifactID == artifactID else { return }
                switch result {
                case .success(let images):
                    self.pendingImport = (images, generation, artifactID, point)
                    self.submitPendingImportIfReady()
                case .failure(let error):
                    self.importLoading = false
                    self.showError("Couldn’t import image: \(error.localizedDescription)")
                    self.startNextImport()
                    self.updateControls()
                }
            }
        }
    }

    static func imagePanel() -> NSOpenPanel {
        let panel = NSOpenPanel()
        panel.title = "Choose images"
        panel.message = "Choose images to add as new layers"
        panel.prompt = "Add Images"
        panel.allowedContentTypes = [.image]
        panel.canChooseDirectories = false
        panel.canChooseFiles = true
        panel.allowsMultipleSelection = true
        return panel
    }

    private func submitPendingImportIfReady() {
        if !pendingLayerPastes.isEmpty {
            guard !state.busy, acceptsImageImports else { return }
            let next = pendingLayerPastes.removeFirst()
            command(next.request, message: "Pasting layer…", preferredSelection: next.id,
                    selectToolOnSuccess: true, pastedClipboard: next.clipboard)
            return
        }
        guard let pendingImport else { return }
        guard pendingImport.generation == state.generation,
              pendingImport.artifactID == state.artifactID, state.snapshot != nil else {
            cancelPendingImport(); return
        }
        guard !state.busy, let generation = state.beginCommand() else { return }
        self.pendingImport = nil
        let token = importToken
        let selectedID = selectedLayerID
        editorError = nil
        updateControls()
        worker.importImages(pendingImport.images, selectedID: selectedID, point: pendingImport.point) { [weak self] result in
            guard let self, self.importToken == token else { return }
            self.importLoading = false
            switch result {
            case .success(let imported):
                guard self.state.complete(imported.presentation.snapshot,
                                          generation: generation) else { return }
                self.invalidateOutput()
                self.preferredLayerID = imported.layerID
                self.publish(imported.presentation, resetCrop: false)
                self.activateTool(section: Section.layers, shape: nil)
                self.editorError = nil
            case .failure(let error):
                guard self.state.fail(generation: generation) else { return }
                self.showError("Couldn’t import image: \(error.localizedDescription)")
            }
            self.submitPendingImportIfReady()
            self.startNextImport()
            self.updateControls()
        }
    }

    private func cancelPendingImport() {
        pendingLayerPastes.removeAll()
        layerClipboard = nil
        layerClipboardToken = nil
        importToken += 1
        importLoading = false
        pendingImport = nil
        importQueue.removeAll()
    }

    private func transformLayer(_ transform: String, message: String) {
        guard let layer = selectedLayer, layer.kind == .image else { return }
        layerCommand(layer, edit: ["action": "image_transform", "transform": transform],
                     message: message)
    }

    private var layerActionsReady: Bool { !state.busy && layerActionsShown }

    /// Layer actions as their buttons show them (`controlsBusy`).
    private var layerActionsShown: Bool {
        state.snapshot != nil && !controlsBusy && !importLoading
            && inlineTextInput == nil && window.attachedSheet == nil && !draining
    }

    private func duplicateLayer() {
        guard let layer = selectedLayer else { return }
        duplicateLayer(id: layer.id)
    }

    private func duplicateLayer(id: String) {
        guard layerActionsReady,
              let layer = state.snapshot?.layers.first(where: { $0.id == id }) else { return }
        let newID = UUID().uuidString.lowercased()
        cancelDrawing(); cancelViewportPan()
        layerCommand(layer, edit: ["action": "duplicate", "new_id": newID],
                     message: "Duplicating layer…", preferredSelection: newID)
    }

    private func deleteLayer() {
        guard let layer = selectedLayer, !layer.locked else { return }
        deleteLayer(id: layer.id)
    }

    private func deleteLayer(id: String) {
        guard layerActionsReady,
              let layer = state.snapshot?.layers.first(where: { $0.id == id }), !layer.locked else { return }
        cancelDrawing(); cancelViewportPan()
        layerCommand(layer, edit: ["action": "delete"], message: "Deleting layer…")
    }

    private func copyLayer(id: String?) {
        guard layerActionsReady, let id,
              state.snapshot?.layers.contains(where: { $0.id == id }) == true else { return }
        cancelDrawing(); cancelViewportPan()
        command(["operation": "copy_layer", "id": id], message: "Copying layer…",
                preserveOutputAndStatus: true, copiedLayerToken: UUID().uuidString)
    }

    private var ownsLayerClipboard: Bool {
        guard let layerClipboardToken else { return false }
        return layerPasteboard.string(forType: Self.layerClipboardType) == layerClipboardToken
    }

    private func pasteLayer(after id: String?) {
        guard acceptsImageImports, let snapshot = state.snapshot else { return }
        guard id == nil || snapshot.layers.contains(where: { $0.id == id }) else { return }
        guard ownsLayerClipboard, let clipboard = layerClipboard else {
            pasteClipboardImages()
            return
        }
        let newID = UUID().uuidString.lowercased()
        var request: [String: Any] = ["new_id": newID]
        if let id { request["after_id"] = id }
        cancelDrawing(); cancelViewportPan()
        pendingLayerPastes.append((clipboard, request, newID))
        submitPendingImportIfReady()
    }

    private func pasteClipboardImages() {
        // Snapshot actual local bytes/URLs now; never ask NSImage or HTML to
        // resolve remote URLs, and never fall back to retained drag contents.
        let sources: [ImportSource] = (layerPasteboard.pasteboardItems ?? []).compactMap { item in
            if let value = item.string(forType: .fileURL), let url = URL(string: value),
               url.isFileURL, url.host == nil || url.host == "" || url.host == "localhost",
               NativeEditorCanvas.isSupportedImage(url) { return .file(url) }
            if let data = item.data(forType: .png) ?? item.data(forType: .tiff) { return .bytes(data) }
            return nil
        }
        guard !sources.isEmpty else { return }
        cancelDrawing(); cancelViewportPan()
        enqueueImports(sources, point: nil)
    }

    private func combine(_ operation: String, id: String? = nil) {
        guard layerActionsReady, let snapshot = state.snapshot else { return }
        if operation == "merge_down" {
            guard let id, snapshot.mergeDownIDs.contains(id) else { return }
        } else if operation == "merge_visible" {
            guard snapshot.canMergeVisible else { return }
        } else {
            guard operation == "flatten", snapshot.canFlatten else { return }
        }
        let newID = UUID().uuidString.lowercased()
        var request: [String: Any] = ["operation": operation, "new_id": newID]
        if let id { request["id"] = id }
        cancelDrawing(); cancelViewportPan()
        command(request, message: "Combining layers…", preferredSelection: newID,
                selectToolOnSuccess: true)
    }

    func layerContextMenu(row: Int) -> NSMenu? {
        guard window.attachedSheet == nil,
              let snapshot = state.snapshot else { return nil }
        let targetID = snapshot.layers.indices.contains(row) ? snapshot.layers[row].id : nil
        let target = targetID.flatMap { id in snapshot.layers.first { $0.id == id } }
        let menu = NSMenu(title: "Layer actions")
        menu.autoenablesItems = false
        func add(_ title: String, _ action: Selector, enabled: Bool, id: String? = nil) {
            let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
            item.target = self; item.representedObject = id; item.isEnabled = enabled
            menu.addItem(item)
        }
        let ready = layerActionsReady
        if let target {
            add("Copy layer", #selector(copyLayerFromMenu(_:)), enabled: ready, id: target.id)
        }
        add("Paste layer", #selector(pasteLayerFromMenu(_:)),
            enabled: acceptsImageImports, id: targetID)
        if let target {
            menu.addItem(.separator())
            add("Duplicate", #selector(duplicateLayerFromMenu(_:)), enabled: ready, id: target.id)
            add("Delete", #selector(deleteLayerFromMenu(_:)), enabled: ready && !target.locked, id: target.id)
            add("Merge down", #selector(mergeDownFromMenu(_:)),
                enabled: ready && snapshot.mergeDownIDs.contains(target.id), id: target.id)
        }
        menu.addItem(.separator())
        add("Merge visible", #selector(mergeVisibleFromMenu(_:)), enabled: ready && snapshot.canMergeVisible)
        add("Flatten image", #selector(flattenFromMenu(_:)), enabled: ready && snapshot.canFlatten)
        return menu
    }

    @objc private func copyLayerFromMenu(_ sender: NSMenuItem) {
        copyLayer(id: sender.representedObject as? String)
    }

    @objc private func pasteLayerFromMenu(_ sender: NSMenuItem) {
        pasteLayer(after: sender.representedObject as? String)
    }

    @objc private func duplicateLayerFromMenu(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String else { return }
        duplicateLayer(id: id)
    }

    @objc private func deleteLayerFromMenu(_ sender: NSMenuItem) {
        guard let id = sender.representedObject as? String else { return }
        deleteLayer(id: id)
    }

    @objc private func mergeDownFromMenu(_ sender: NSMenuItem) {
        combine("merge_down", id: sender.representedObject as? String)
    }

    @objc private func mergeVisibleFromMenu(_ sender: NSMenuItem) { combine("merge_visible") }
    @objc private func flattenFromMenu(_ sender: NSMenuItem) { combine("flatten") }

    /// The Crop tool: the canvas takes a new crop drag, as in shipping.
    private func beginCrop() {
        guard state.snapshot != nil, !state.busy, !cropActive else { return }
        cropActive = true
        cropSelection = nil
        publishCropControls()
        updateControls()
        window.makeFirstResponder(cropOverlay)
    }

    /// Leaving the Crop tool drops any staged selection without applying it.
    private func cancelCrop() {
        guard cropActive || cropSelection != nil else { return }
        cropActive = false
        cropOverlay.cancelGesture()
        cropSelection = nil
        publishCropControls()
        updateControls()
    }

    /// Shipping Clear (and Escape): drop the staged selection; the tool stays
    /// ready for a new drag.
    private func clearCropSelection() {
        cropOverlay.cancelGesture()
        guard cropSelection != nil else { return }
        cropSelection = nil
        publishCropControls()
        updateControls()
    }

    @objc private func changeCropAspect() {
        cropOverlay.aspect = cropAspect.selectedItem?.representedObject as? Double ?? 0
    }

    /// A crop drag moved: stage its rectangle (document pixels).
    func stageCropSelection(_ rect: NSRect) {
        guard cropActive, rect.width > 0, rect.height > 0 else { return }
        cropSelection = rect
        publishCropControls()
        updateControls()
    }

    /// Shipping's Crop section: Aspect ratio, then the dragged selection's
    /// read-only Width/Height with Clear and Apply crop, or the drag hint.
    private func publishCropControls() {
        let rect = cropSelection
        cropOverlay.selection = rect
        let staged = rect != nil
        let stagedViews: [NSView?] = [cropWidth, cropHeight, clearCropButton, applyCropButton, cropHint,
                                      applyCropHalo]
        stagedViews.forEach { $0?.isHidden = !staged }
        cropSizeLabels.forEach { $0.isHidden = !staged }
        cropDragHint?.isHidden = staged
        cropWidth.stringValue = rect.map { format(Double($0.width)) } ?? ""
        cropHeight.stringValue = rect.map { format(Double($0.height)) } ?? ""
    }

    private func applyCrop() {
        guard let rect = cropSelection, rect.width > 0, rect.height > 0,
              rect.minX.isFinite, rect.minY.isFinite else { return }
        // The selection stays staged until the crop lands (`resetCrop`), so a
        // rejected crop can be retried.
        cropOverlay.cancelGesture()
        command(["operation": "crop", "rect": [
            "x": Double(rect.minX), "y": Double(rect.minY),
            "width": Double(rect.width), "height": Double(rect.height),
        ]], message: "Applying crop…", resetCrop: true)
    }

    private func resizeCanvas() {
        guard let width = positive(canvasWidth), let height = positive(canvasHeight) else {
            showError("Canvas width and height must be finite positive numbers."); return
        }
        command(["operation": "resize_canvas", "width": width, "height": height],
                message: "Resizing canvas…", resetCrop: true)
    }

    @objc private func toggleSolidBackground() {
        setBackground(backgroundSolid.state == .on ? lastSolidBackground : nil)
    }

    /// The background the card shows: a queued live change, else the document's.
    private var shownBackground: String? {
        if let queuedBackground { return queuedBackground }
        return state.snapshot?.background
    }

    private func publishBackgroundFields() {
        guard state.snapshot != nil else { return }
        if let color = state.snapshot?.background, queuedBackground == nil { lastSolidBackground = color }
        let shown = shownBackground
        backgroundSolid?.state = shown == nil ? .off : .on
        backgroundSwatches?.selectedHex = shown ?? lastSolidBackground
        backgroundButton?.swatch = shown.flatMap { NSColor(hex: $0) } ?? .clear
        backgroundButton?.setAccessibilityLabel(EditorColors.backgroundLabel(shown))
    }

    /// Shipping applies each background change at once as its own undo step;
    /// an unchanged value adds none (the session skips identical commits).
    private func setBackground(_ color: String?) {
        guard state.snapshot != nil, inlineTextInput == nil, !draining else { return }
        if let color { lastSolidBackground = color }
        if state.busy {
            queuedBackground = .some(color); publishBackgroundFields(); return
        }
        queuedBackground = nil
        command(["operation": "set_background", "color": color.map { $0 as Any } ?? NSNull()],
                message: "Changing canvas background…")
    }

    private func flushQueuedBackground() {
        guard let queued = queuedBackground, state.snapshot != nil, !state.busy,
              inlineTextInput == nil else { return }
        queuedBackground = nil
        command(["operation": "set_background", "color": queued.map { $0 as Any } ?? NSNull()],
                message: "Changing canvas background…")
    }

    /// Restart shipping's autosave timer after an accepted change.
    private func scheduleAutosave(_ snapshot: NativeEditorSnapshot) {
        autosaveSerial += 1
        autosaveWork?.cancel(); autosaveWork = nil
        guard snapshot.unsavedChanges else { return }
        armAutosave()
    }

    private func armAutosave() {
        guard !draining else { return } // The close/quit path owns the final write.
        let work = DispatchWorkItem { [weak self] in self?.autosaveNow() }
        autosaveWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.autosaveDelay, execute: work)
    }

    /// Save in the background: the editor stays usable and the save runs behind
    /// any accepted edit on the session queue.
    private func autosaveNow() {
        autosaveWork = nil
        guard state.snapshot?.unsavedChanges == true else { return }
        // A running edit or inline text publishes (and re-arms) when it lands.
        guard !state.busy, inlineTextInput == nil, liveQueue.isEmpty else { armAutosave(); return }
        let serial = autosaveSerial, generation = state.generation
        let artifactID = state.artifactID, draftSaved = draftSaved
        worker.autosaveDraft { [weak self] result in
            if case .success = result, let artifactID { draftSaved(artifactID) }
            // A failed autosave stays quiet, as in shipping: the next edit or
            // the close flush retries.
            guard let self, case .success(let saved) = result, self.autosaveSerial == serial,
                  self.state.autosaved(saved, generation: generation) else { return }
            if !saved.hasDraft && self.draftRestored { self.draftRestored = false; self.layoutEditor() }
        }
    }

    /// Closing or switching captures: write a pending or unsaved draft now.
    private func flushDraft() {
        let pending = autosaveWork != nil
        autosaveWork?.cancel(); autosaveWork = nil
        autosaveSerial += 1
        guard pending || state.snapshot?.unsavedChanges == true else { return }
        let artifactID = state.artifactID, draftSaved = draftSaved
        worker.autosaveDraft { result in
            if case .success = result, let artifactID { draftSaved(artifactID) }
        }
    }

    private func command(_ object: [String: Any], message: String, resetCrop: Bool = false,
                         clearSelectionOnSuccess: Bool = false,
                         preferredSelection: String? = nil,
                         createdLayerExistingIDs: Set<String>? = nil,
                         preserveStagedTextOnFailure: Bool = false,
                         preserveOutputAndStatus: Bool = false,
                         selectToolOnSuccess: Bool = false,
                         copiedLayerToken: String? = nil,
                         pastedClipboard: NativeEditorLayerClipboard? = nil) {
        guard inlineTextInput == nil else {
            showError("Finish or cancel inline text before another editor action.")
            return
        }
        guard let generation = state.beginCommand() else { return }
        beginCommandGrace(generation)
        let clipboardChange = layerPasteboard.changeCount
        // Keep showing the drawn preview (and a released transform's outline)
        // until the rendered result replaces it; reverting first made a
        // just-placed arrow blink out and a resized shape snap back.
        let heldPreview = drawOverlay.pixelPreviewVisible || selectionOverlay.pixelPreviewVisible
        selectionOverlay.holdOutline()
        cancelDrawingPreview(restoreImage: false)
        if !preserveOutputAndStatus { invalidateOutput(keepCanvas: heldPreview) }
        preferredLayerID = preferredSelection
        if !preserveOutputAndStatus { editorError = nil }
        updateControls()
        var copiedClipboard: NativeEditorLayerClipboard?
        let completion: (Result<EditorPresentation, Error>) -> Void = { [weak self] result in
            guard let self else { return }
            switch result {
            case .success(let presentation):
                guard self.state.complete(presentation.snapshot, generation: generation) else { return }
                self.selectionOverlay.releaseHeldOutline()
                // History clears selection only after an accepted response, before
                // publish can retain a surviving ID or choose a deletion fallback.
                if clearSelectionOnSuccess { self.selectedLayerID = nil }
                if let copiedLayerToken, self.layerPasteboard.changeCount == clipboardChange {
                    self.layerClipboardToken = nil
                    self.layerClipboard = nil
                    self.layerPasteboard.clearContents()
                    if self.layerPasteboard.setString(copiedLayerToken, forType: Self.layerClipboardType) {
                        self.layerClipboardToken = copiedLayerToken
                        self.layerClipboard = copiedClipboard
                    } else { self.showError("Couldn’t claim the layer clipboard.") }
                }
                if let createdLayerExistingIDs {
                    self.preferredLayerID = presentation.snapshot.layers
                        .first { !createdLayerExistingIDs.contains($0.id) }?.id
                }
                if preserveOutputAndStatus {
                    self.preferredLayerID = nil
                    if heldPreview { self.preview.image = self.editedImage }
                } else {
                    self.publish(presentation, resetCrop: resetCrop)
                    self.editorError = nil
                }
                if selectToolOnSuccess { self.activateTool(section: Section.layers, shape: nil) }
            case .failure(let error):
                guard self.state.fail(generation: generation) else { return }
                self.preferredLayerID = nil
                if heldPreview { self.preview.image = self.editedImage }
                self.selectionOverlay.releaseHeldOutline()
                // A rejected live edit ends its burst; queued edits built on it drop too.
                self.liveQueue.removeAll()
                self.showError("Editor action failed: \(error.localizedDescription)")
                if !preserveStagedTextOnFailure { self.publishSelectedLayerFields() }
                else { self.curveControls?.setHandles(self.selectedLayer.flatMap { self.state.snapshot?.curveHandles[$0.id] }) }
                self.publishBackgroundFields()
            }
            self.textApplyPending = false
            self.updateControls()
            self.submitPendingImportIfReady()
        }
        if copiedLayerToken != nil {
            worker.copyLayer(object) { result in
                completion(result.map { copied in
                    copiedClipboard = copied.1
                    return copied.0
                })
            }
        } else if let pastedClipboard {
            worker.pasteLayer(pastedClipboard, request: object, completion: completion)
        } else {
            worker.request(object, completion: completion)
        }
    }

    private func publish(_ presentation: EditorPresentation, resetCrop: Bool) {
        let snapshot = presentation.snapshot
        editedImage = NSImage(cgImage: presentation.image,
            size: NSSize(width: CGFloat(presentation.image.width),
                         height: CGFloat(presentation.image.height)))
        preview.image = editedImage
        cancelViewportPan()
        viewportCanvasSize = NSSize(width: presentation.image.width, height: presentation.image.height)
        // An edit that lands while miniaturized or occluded keeps the small canvas.
        if canvasMiniaturized || canvasOccluded { showMiniaturizedCanvas() }
        drawOverlay.canvasSize = NSSize(width: snapshot.width, height: snapshot.height)
        selectionOverlay.canvasSize = drawOverlay.canvasSize
        // A staged crop does not survive a change of canvas size.
        let cropCanvasChanged = cropOverlay.canvasSize != viewportCanvasSize
        cropOverlay.canvasSize = viewportCanvasSize // Match wgpu's rendered-pixel crop bounds.
        updateViewportGeometry()
        publishOutputDimensions()
        canvasWidth.stringValue = format(snapshot.width); canvasHeight.stringValue = format(snapshot.height)
        publishBackgroundFields()
        if !snapshot.hasDraft && draftRestored { draftRestored = false; layoutEditor() }
        if resetCrop || cropCanvasChanged { cropSelection = nil }
        publishCropControls()
        publishCreateTextDefaults()
        reconcileLayerSelection(snapshot.layers)
        publishLayerCount(snapshot.layers.count)
        // Shipping keeps one title; drafts autosave instead of flagging it.
        window.title = EditorWindowTitle.screenshot
        scheduleAutosave(snapshot)
        // New pixels or dimensions: refresh the summary, re-estimate the export
        // and re-encode the comparison's After side.
        refreshExportBar()
        scheduleEstimate()
        scheduleComparison()
    }

    private func closeNow() {
        closeRequested = false
        closeWork?.cancel(); closeWork = nil
        cancelCrop()
        cancelDrawing()
        showShapeFlyout(false)
        closeLayerMenu()
        closeBackgroundCard()
        cancelPendingImport()
        // Shipping flushes the draft on close; it runs before the session is freed.
        flushDraft()
        closeAfterTextInput = false
        saveAfterTextInput = false
        inlineTextInput = nil; hideInlineTextEditor()
        selectedLayerID = nil; preferredLayerID = nil
        backgroundSwatches?.deactivate(); queuedBackground = nil
        copyInFlight = false; pendingSaveAfterCopy = false; saveInFlight = false
        state.close(); editedImage = nil; pendingCanvas = nil; invalidateOutput(); preview.image = nil
        EditorLayerThumbnails.clear()
        EditorTextFaces.clear()
        estimateWork?.cancel(); estimateWork = nil; estimateGeneration += 1
        comparisonWork?.cancel(); comparisonWork = nil; comparisonGeneration += 1
        cancelViewportPan()
        viewport = NativeEditorViewport(); viewportCanvasSize = .zero
        worker.close(); window.orderOut(nil); updateControls()
        publishPresence()
        let pending = pendingPresentation
        pendingPresentation = nil
        if let pending { pending.open(); return }
        // Nothing reopens this window: let the owner drop the controller so the
        // window, its layer backing stores and decoded previews are freed. The
        // flushed draft and session free stay ordered on the worker's queue.
        // Deferred so AppKit finishes the close before the window goes away.
        DispatchQueue.main.async { [weak self] in
            guard let self, self.isClosedAndIdle else { return }
            self.didClose()
        }
    }

    /// Closed with no session, close, open or termination drain in flight.
    private var isClosedAndIdle: Bool {
        state.artifactID == nil && !state.busy && !closeRequested && pendingPresentation == nil
            && terminationCompletion == nil && !window.isVisible && !window.isMiniaturized
    }

    /// Keep the controls as they are for `busyControlsDelay` of a just-begun command.
    private func beginCommandGrace(_ generation: Int) {
        commandGrace = true
        let grace = DispatchWorkItem { [weak self] in
            guard let self, self.state.busy, self.state.generation == generation else { return }
            self.commandGrace = false; self.commandGraceWork = nil; self.updateControls()
        }
        commandGraceWork?.cancel(); commandGraceWork = grace
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.busyControlsDelay, execute: grace)
    }

    private func updateControls() {
        publishPresence()
        let settled = state.snapshot != nil && !state.busy && inlineTextInput == nil
        if !state.busy { commandGraceWork?.cancel(); commandGraceWork = nil; commandGrace = false }
        // Controls stay enabled through a brief edit; `state.beginCommand`
        // still ignores anything they start until it lands.
        let ready = state.snapshot != nil && !controlsBusy && inlineTextInput == nil && !draining
        fields.forEach { $0.isEnabled = ready }
        applyCropButton?.isEnabled = ready
        if let applyCropButton {
            applyCropHalo.surround(applyCropButton)
            applyCropHalo.pulsing = ready && cropSelection != nil
        }
        // Shipping `disabled={!canTrimEdges}`: nothing to trim greys it out.
        trimButton?.isEnabled = ready && state.snapshot?.canTrim == true
        backgroundButton?.isEnabled = ready
        refreshTrimPreview()
        // The card stays live while a change applies, like shipping; changes
        // made meanwhile queue (see `setBackground`).
        let backgroundLive = state.snapshot != nil && inlineTextInput == nil && !draining
        backgroundSolid?.isEnabled = backgroundLive
        backgroundSwatches?.isEnabled = backgroundLive
        if settled && queuedBackground != nil {
            DispatchQueue.main.async { [weak self] in self?.flushQueuedBackground() }
        }
        undoButton?.isEnabled = ready && state.snapshot?.canUndo == true
        redoButton?.isEnabled = ready && state.snapshot?.canRedo == true
        addImagesButton?.isEnabled = acceptsImageImports
        addLayerButton?.isEnabled = acceptsImageImports
        sectionControl?.isEnabled = ready
        // Shipping `disabled={busy === "saving"}`: Save greys the export bar only.
        let exportControlsReady = ready && !saveInFlight
        outputFormat?.isEnabled = exportControlsReady; outputQuality?.isEnabled = exportControlsReady
        exportDisclosure?.isEnabled = state.snapshot != nil && !draining
        copyImageButton?.isEnabled = exportControlsReady
        outputFilename.isEnabled = exportControlsReady
        changeOutputDirectoryButton?.isEnabled = exportControlsReady
        showInFolderButton?.isEnabled = exportControlsReady
        saveAsNewSwitch.isEnabled = exportControlsReady
        let exportReady = exportBarState.map { $0.plan != nil && $0.error == nil } == true
            && exportOptionsError == nil
        exportSaveButton?.isEnabled = exportControlsReady && exportReady
        exportSaveButton?.title = saveInFlight ? "Saving…" : "Save"
        fitButton?.isEnabled = ready
        publishZoomLimits(ready: ready)
        zoomPreset.isEnabled = ready
        zoomSlider.isEnabled = ready
        updateOutputOptionControls()
        updateDrawing()
        layerTable?.isEnabled = ready
        if settled && !liveQueue.isEmpty {
            DispatchQueue.main.async { [weak self] in self?.flushLiveQueue() }
        }
        // Live fields stay editable while an edit applies; their edits queue.
        let live = state.snapshot != nil && inlineTextInput == nil && !draining
        curveControls?.setReady(live)
        annotationControls?.setReady(live)
        let layer = live ? selectedLayer : nil
        rotationSnap.isEnabled = layer != nil
        let resizable = layer?.kind == .image && layer?.locked == false
        [layerWidth, layerHeight, layerX, layerY].forEach { $0.isEnabled = resizable }
        if layerMenuID != nil { publishLayerMenu() } else { publishLayerMenuStates() }
        if draining {
            // Run after the current completion has submitted any dependent Save.
            DispatchQueue.main.async { [weak self] in
                self?.driveTermination()
                self?.driveClose()
            }
        }
    }

    private func reconcileLayerSelection(_ layers: [NativeEditorLayer], allowFallback: Bool = true) {
        let preferred = preferredLayerID
        preferredLayerID = nil
        if let preferred, layers.contains(where: { $0.id == preferred }) {
            selectedLayerID = preferred
        } else if let selectedLayerID, layers.contains(where: { $0.id == selectedLayerID }) {
            self.selectedLayerID = selectedLayerID
        } else if layers.isEmpty {
            selectedLayerID = nil; selectedLayerIndex = 0
        } else if allowFallback && selectedLayerID != nil {
            selectedLayerIndex = min(selectedLayerIndex, layers.count - 1)
            selectedLayerID = layers[selectedLayerIndex].id
        }
        reconcilingLayerSelection = true
        defer { reconcilingLayerSelection = false }
        let controlsEnabled = state.snapshot != nil && !state.busy && inlineTextInput == nil && !draining
        let nextKeys = layers.map { layer in
            LayerRowKey(
                id: layer.id,
                rowName: layer.rowName,
                rowKind: layer.rowKind,
                name: layer.name,
                kind: layer.kind,
                rowIcon: layer.rowIcon,
                visible: layer.visible,
                locked: layer.locked,
                thumbnail: layer.thumbnail,
                renaming: renamingLayerID == layer.id,
                menuOpen: layerMenuID == layer.id,
                controlsEnabled: controlsEnabled)
        }
        if let layerTable,
           lastLayerRowKeys.count == nextKeys.count,
           layerTable.numberOfRows == nextKeys.count {
            var changed = IndexSet()
            for idx in nextKeys.indices where lastLayerRowKeys[idx] != nextKeys[idx] {
                changed.insert(idx)
            }
            if !changed.isEmpty {
                layerTable.reloadData(forRowIndexes: changed, columnIndexes: IndexSet(integer: 0))
            }
        } else {
            layerTable?.reloadData()
        }
        lastLayerRowKeys = nextKeys
        if let selectedLayerID,
           let index = layers.firstIndex(where: { $0.id == selectedLayerID }) {
            selectedLayerIndex = index
            layerTable?.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
            layerTable?.scrollRowToVisible(index)
            refreshLayerRowSelection()
        } else {
            layerTable?.deselectAll(nil)
            refreshLayerRowSelection()
        }
        publishSelectedLayerFields()
    }

    private func publishSelectedLayerFields() {
        // Queued live style edits keep the fields the user is changing.
        let layerID = selectedLayer?.id
        if !liveQueue.contains(where: { layerID != nil && $0.key.hasPrefix("style:\(layerID!):") }) {
            annotationControls?.setStyle(selectedLayer?.annotation)
        }
        if !liveQueue.contains(where: { layerID != nil && $0.key == "opacity:\(layerID!)" }) {
            annotationControls?.setOpacity(selectedLayer?.opacity)
        }
        publishTextFields(preserveStaged: true)
        publishDrawToolControls()
        selectionOverlay.documentJSON = state.snapshot?.documentJSON
        selectionOverlay.textBoundsJSON = state.snapshot?.textBoundsJSON
        selectionOverlay.selectedIsText = selectedLayer?.kind == .text
        selectionOverlay.selectedOutline = selectedLayer?.selectionOutline
        selectionOverlay.selectedLayerID = selectedLayer?.id
        selectionOverlay.selectedRotation = selectedLayer?.rotation ?? 0
        selectionOverlay.rotationEnabled = selectedLayer?.visible == true && selectedLayer?.locked == false
        selectionOverlay.resizeEnabled = selectedLayer?.visible == true && selectedLayer?.locked == false
        let curve = selectedLayer.flatMap { state.snapshot?.curveHandles[$0.id] }
        selectionOverlay.curveHandles = selectionOverlay.resizeEnabled ? curve : nil
        selectionOverlay.expandPreview = selectedLayer.flatMap { state.snapshot?.canvasExpand[$0.id] }
        if !liveQueue.contains(where: { layerID != nil && $0.key.hasPrefix("curve:\(layerID!):") }) {
            curveControls?.setHandles(curve, layerID: layerID)
        }
        publishLayerGeometry()
        if layerMenuID != nil && layerMenuID != selectedLayerID { closeLayerMenu() }
        if renamingLayerID != nil && renamingLayerID != selectedLayerID { finishLayerRename(commit: true) }
        updatePropertiesPanels()
        layoutLayerInspectorTail()
        updateControls()
    }

    func numberOfRows(in tableView: NSTableView) -> Int { state.snapshot?.layers.count ?? 0 }

    /// Shipping drag to reorder: unlocked rows drag; the drop is one undo step.
    func tableView(_ tableView: NSTableView, pasteboardWriterForRow row: Int) -> NSPasteboardWriting? {
        guard tableView === layerTable, renamingLayerID == nil, layerActionsReady,
              let layers = state.snapshot?.layers, layers.indices.contains(row), !layers[row].locked else {
            return nil
        }
        closeLayerMenu()
        let item = NSPasteboardItem()
        item.setString(layers[row].id, forType: Self.layerDragType)
        return item
    }

    func tableView(_ tableView: NSTableView, validateDrop info: NSDraggingInfo, proposedRow row: Int,
                   proposedDropOperation dropOperation: NSTableView.DropOperation) -> NSDragOperation {
        guard tableView === layerTable,
              info.draggingPasteboard.string(forType: Self.layerDragType) != nil else { return [] }
        if dropOperation == .on { tableView.setDropRow(row, dropOperation: .above) }
        return .move
    }

    func tableView(_ tableView: NSTableView, acceptDrop info: NSDraggingInfo, row: Int,
                   dropOperation: NSTableView.DropOperation) -> Bool {
        guard tableView === layerTable,
              let id = info.draggingPasteboard.string(forType: Self.layerDragType) else { return false }
        return dropLayer(id, aboveRow: row)
    }

    /// Drop a dragged layer between rows: `row` is the front-to-back display
    /// index it lands above (the row count drops it at the back).
    @discardableResult func dropLayer(_ id: String, aboveRow row: Int) -> Bool {
        guard layerActionsReady, let layers = state.snapshot?.layers,
              let index = layers.firstIndex(where: { $0.id == id }), !layers[index].locked,
              row >= 0, row <= layers.count, row != index, row != index + 1 else { return false }
        let target = row < layers.count ? (layers[row].id, "before") : (layers[layers.count - 1].id, "after")
        cancelDrawing(); cancelViewportPan()
        layerCommand(layers[index], edit: ["action": "reorder", "target_id": target.0, "placement": target.1],
                     message: "Reordering layer…", preferredSelection: id)
        return true
    }

    func tableViewSelectionDidChange(_ notification: Notification) {
        guard !reconcilingLayerSelection else { return }
        guard let layers = state.snapshot?.layers, layers.indices.contains(layerTable.selectedRow) else {
            selectedLayerID = nil; publishSelectedLayerFields(); return
        }
        selectedLayerIndex = layerTable.selectedRow
        selectedLayerID = layers[selectedLayerIndex].id
        refreshLayerRowSelection()
        // Choosing a row chooses the Select tool, like shipping.
        if !reconcilingLayerSelection { activateTool(section: Section.layers, shape: nil) }
        publishSelectedLayerFields()
    }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        guard let layers = state.snapshot?.layers, layers.indices.contains(row) else { return nil }
        let layer = layers[row]
        let title = NSTextField(labelWithString: layer.rowName)
        title.lineBreakMode = .byTruncatingTail
        title.toolTip = layer.kind == .image ? EditorChrome.text("layers", "rename") : layer.rowName
        title.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
        title.textColor = tokens.color("text")
        let detail = NSTextField(labelWithString: layer.rowKind)
        detail.lineBreakMode = .byTruncatingTail
        detail.font = .capturesUI(ofSize: tokens.number("text-xs"))
        detail.textColor = tokens.color("text-subtle"); detail.toolTip = layer.rowKind
        // Shipping fades hidden layers' name and preview.
        if !layer.visible { title.alphaValue = 0.42; detail.alphaValue = 0.42 }
        let rename = NSTextField(string: layer.name)
        rename.identifier = Self.layerRenameIdentifier
        rename.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
        rename.setAccessibilityLabel(EditorChrome.layerMenu("rename_label"))
        rename.delegate = self
        let renaming = renamingLayerID == layer.id
        rename.isHidden = !renaming; title.isHidden = renaming
        let id = layer.id
        let visibility = CaptureButton("", frame: .zero, tokens: tokens) { [weak self] in
            self?.toggleVisibility(id: id)
        }
        visibility.icon = .shipping(layer.visible ? "eye" : "eye-off")
        visibility.setAccessibilityLabel("\(layer.visible ? "Hide" : "Show") \(layer.rowName)")
        visibility.toolTip = EditorChrome.text("layers", layer.visible ? "hide" : "show")
        let lock = CaptureButton("", frame: .zero, tokens: tokens) { [weak self] in
            self?.toggleLock(id: id)
        }
        lock.icon = .shipping(layer.locked ? "lock" : "unlock")
        lock.setAccessibilityLabel("\(layer.locked ? "Unlock" : "Lock") \(layer.rowName)")
        lock.toolTip = EditorChrome.text("layers", layer.locked ? "unlock" : "lock")
        let menu = CaptureButton("", frame: .zero, tokens: tokens) { [weak self] in
            self?.toggleLayerMenu(id: id)
        }
        menu.icon = .shipping("more")
        menu.setAccessibilityLabel(String(format: "Layer settings for %@", layer.rowName))
        menu.toolTip = EditorChrome.text("layers", "menu")
        for (control, on) in [(visibility, !layer.visible), (lock, layer.locked), (menu, layerMenuID == id)] {
            control.quiet = true; control.iconSide = 14
            control.cornerRadius = tokens.number("r-sm"); control.selected = on
            control.isEnabled = state.snapshot != nil && !state.busy && inlineTextInput == nil && !draining
        }
        let cell = EditorLayerCell(title: title, detail: detail, rename: rename, iconName: layer.rowIcon,
                                   thumbnail: EditorLayerThumbnails.image(layer.thumbnail),
                                   coversPreview: layer.kind == .image, locked: layer.locked,
                                   visible: layer.visible, tokens: tokens,
                                   visibility: visibility, lock: lock, menu: menu)
        cell.rowSelected = layer.id == selectedLayerID
        cell.toolTip = layer.locked ? EditorChrome.text("layers", "locked") : EditorChrome.text("layers", "drag")
        return cell
    }

    /// Cells draw shipping's selected row; the table's own highlight is off.
    private func refreshLayerRowSelection() {
        guard let layerTable else { return }
        for row in 0..<layerTable.numberOfRows {
            (layerTable.view(atColumn: 0, row: row, makeIfNecessary: false) as? EditorLayerCell)?.rowSelected =
                state.snapshot?.layers.indices.contains(row) == true
                && state.snapshot?.layers[row].id == selectedLayerID
        }
    }

    /// Row quick actions target their own layer; lock also selects it, like shipping.
    private func toggleVisibility(id: String) {
        guard let layer = state.snapshot?.layers.first(where: { $0.id == id }) else { return }
        layerCommand(layer, edit: ["action": "visibility", "visible": !layer.visible],
                     message: layer.visible ? "Hiding layer…" : "Showing layer…",
                     preferredSelection: selectedLayerID)
    }

    private func toggleLock(id: String) {
        guard let layer = state.snapshot?.layers.first(where: { $0.id == id }) else { return }
        layerCommand(layer, edit: ["action": "lock", "locked": !layer.locked],
                     message: layer.locked ? "Unlocking layer…" : "Locking layer…",
                     preferredSelection: id)
    }

    func restyle(_ tokens: Tokens) {
        self.tokens = tokens; root.wantsLayer = true
        root.restyleTokenSubtree(tokens)
        restyleTokenScrollers(in: root, tokens)
        root.layer?.backgroundColor = tokens.color("surface-canvas").cgColor
        let dark = tokens.color("text").brightnessComponent > 0.5
        window.appearance = NSAppearance(named: dark ? .darkAqua : .aqua)
        // Inspector labels carry their ink as an identifier; plain labels
        // directly in the window are body text.
        func restyleLabels(in view: NSView) {
            for subview in view.subviews {
                if let label = subview as? NSTextField, !label.isEditable {
                    switch label.identifier?.rawValue {
                    case "editor-muted": label.textColor = tokens.color("text-muted")
                    case "editor-text": label.textColor = tokens.color("text")
                    case "editor-subtle": label.textColor = tokens.color("text-subtle")
                    default: if view === root { label.textColor = tokens.color("text") }
                    }
                }
                restyleLabels(in: subview)
            }
        }
        restyleLabels(in: root)
        restyleChrome()
        exportBar.layer?.backgroundColor = tokens.color("surface-raised").cgColor
        exportBarRule.layer?.backgroundColor = tokens.color("border-subtle").cgColor
        exportSettingsPanel.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
        exportSettingsPanel.layer?.borderColor = tokens.color("border").cgColor
        // Shipping `--editor-text-muted` captions over `--editor-text-subtle` detail.
        for label in [exportFilenameCaption, exportDisclosureTitle] {
            label.textColor = tokens.color("text-muted")
        }
        exportChevron.ink = tokens.color("text-muted")
        for label in [exportSavingToCaption, outputLocation, exportSummary, outputDimensions] {
            label.textColor = tokens.color("text-subtle")
        }
        outputFilename.textColor = tokens.color("text")
        exportFilenameBox.tokens = tokens; saveAsNewSwitch.tokens = tokens
        for group in exportGroups.values { group.caption.textColor = tokens.color("text-muted") }
        publishExportBar()
        textEditor.backgroundColor = tokens.color("surface-sunken")
        textEditor.textColor = tokens.color("text")
        textEditor.insertionPointColor = tokens.color("text")
        textEditor.font = .capturesUI(ofSize: tokens.number("text-md"))
        // The inline editor draws in the layer's own style; only its outline
        // and selection follow the theme.
        inlineTextFrame?.tokens = tokens
        inlineTextStyleKey = nil
        updateInlineTextFrame()
        for slider in [wandTolerance, brushSize, brushSoftness, drawingStrokeWidth, drawingOpacity] {
            slider?.tokens = tokens
        }
        textFormat?.tokens = tokens
        textQuickBar?.tokens = tokens
        layerQuickBar?.tokens = tokens
        for swatches in [drawingStrokeColor, drawingFillColor, textColor, textPlateColor] {
            swatches?.tokens = tokens
        }
        for settings in [drawingShadowSettings, textShadowSettings] { settings?.tokens = tokens }
        shapePicker?.tokens = tokens; shapeFlyout?.tokens = tokens
        cropOverlay.tokens = tokens
        drawOverlay.fillColor = tokens.color("theme-accent").withAlphaComponent(0.22)
        drawOverlay.strokeColor = tokens.color("theme-accent")
        drawOverlay.brushOutlineColor = tokens.color("text")
        drawOverlay.brushAccentColor = tokens.color("theme-accent")
        selectionOverlay.strokeColor = tokens.color("theme-accent")
        selectionOverlay.dotFill = tokens.color("surface-raised")
        selectionOverlay.hintFill = tokens.color("glass-strong")
        selectionOverlay.hintText = tokens.color("glass-text")
        selectionOverlay.motionTokens = tokens
        dropGuideView.motionTokens = tokens
        dropGuideView.accent = tokens.color("theme-accent")
        dropGuideView.glassFill = tokens.color("glass-strong")
        dropGuideView.glassText = tokens.color("glass-text")
        drawOverlay.needsDisplay = true
        // `--editor-canvas`: deep obsidian cinema well in dark mode, cooler `--n-5` well in light mode.
        let well = tokens.color(dark ? "n-1" : "n-5").cgColor
        viewportInput.layer?.backgroundColor = well
        viewportInput.superview?.layer?.backgroundColor = well
        canvasSurface.layer?.backgroundColor = tokens.color("border").cgColor
    }

    private func publishLayerCount(_ count: Int) {
        layerCount.stringValue = "\(count)"
        let width = max(19, ceil(layerCount.attributedStringValue.size().width) + 8)
        layerCountPill.frame.size.width = width
        layerCount.frame.size.width = width
    }

    private func restyleChrome() {
        let raised = tokens.color("surface-raised").cgColor
        let border = tokens.color("border-subtle").cgColor
        inspectorDivider.borderColor = tokens.color("border-subtle")
        headerBar.layer?.backgroundColor = raised
        railPanel.layer?.backgroundColor = tokens.color("surface-canvas").cgColor
        headerRule.layer?.backgroundColor = border
        railRule.layer?.backgroundColor = border
        for group in [canvasToolbar, zoomGroup] {
            group.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
            group.layer?.borderColor = border
        }
        zoomDividers.forEach { $0.layer?.backgroundColor = border }
        canvasSplit.layer?.backgroundColor = tokens.color("border").cgColor
        canvasToolbarLabels.forEach { $0.textColor = tokens.color("text-subtle") }
        backgroundCard.layer?.backgroundColor = tokens.color("surface-overlay").cgColor
        backgroundSwatches?.tokens = tokens
        backgroundCard.layer?.borderColor = tokens.color("border").cgColor
        draftBanner.layer?.backgroundColor = tokens.color("caution-surface").cgColor
        draftBannerLabel.textColor = tokens.color("caution-text")
        railTip.backgroundColor = .clear
        railTip.layer?.backgroundColor = tokens.color("glass-strong").cgColor
        railTip.layer?.borderColor = tokens.color("glass-border").cgColor
        railTip.textColor = tokens.color("glass-text")
        layerCount.textColor = tokens.color("text-subtle")
        layerCountPill.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
        layerHeadingRule.layer?.backgroundColor = border
        layerPropertiesRule.layer?.backgroundColor = border
        layerSectionRule.layer?.backgroundColor = border
        layerPropertiesHeading.textColor = tokens.color("text")
        layersTitle?.textColor = tokens.color("text")
        layerMenuCard.layer?.backgroundColor = tokens.color("surface-overlay").cgColor
        layerMenuCard.layer?.borderColor = tokens.color("border").cgColor
        layerMenuFooter.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
        layerMenuRules.forEach { $0.layer?.backgroundColor = border }
        layerBlendMode.tokens = tokens; layerOpacity.tokens = tokens
        // Shipping token selects in Properties and the export bar.
        let selects: [ClosurePopUpButton?] = [cropAspect, createTextPreset, textPreset, textFamily,
                                              outputFormat, outputSizeMode, outputQuality,
                                              outputCompressionPreset, outputMaximumUnit]
        for popUp in selects.compactMap({ $0 }) { popUp.tokens = tokens; popUp.needsDisplay = true }
        // Preview chips follow the appearance.
        for popUp in [createTextPreset, textPreset] {
            for item in popUp.itemArray {
                guard let id = item.representedObject as? String,
                      let preset = state.snapshot?.textStylePresets.first(where: { $0.id == id }) else { continue }
                item.image = TextStyleChip.image(for: preset, tokens: tokens)
            }
        }
        for field in [layerWidth, layerHeight, layerX, layerY, rotationSnap, createTextSize, textSize,
                      canvasWidth, canvasHeight] {
            field.tokens = tokens
        }
        (zoomSlider.cell as? TokenSliderCell)?.tokens = tokens; zoomSlider.needsDisplay = true
        for section in layerMenuSections { section.title.textColor = tokens.color("text-subtle") }
        let menuControls: [CaptureButton?] = [rotateLeftButton, rotateRightButton, flipHorizontalButton,
                                              flipVerticalButton, bringFrontButton, sendBackButton,
                                              mergeDownButton, mergeVisibleButton, flattenButton,
                                              duplicateButton, deleteButton]
        for control in menuControls.compactMap({ $0 }) { control.tokens = tokens; control.needsDisplay = true }
        lastLayerRowKeys = []
        layerTable?.reloadData()
        let controls: [CaptureButton?] = [trimButton, backgroundButton, undoButton, redoButton, fitButton,
                                          zoomOutButton, zoomInButton, addImagesButton,
                                          recenterButton, draftDismissButton, addLayerButton]
        for control in controls.compactMap({ $0 }) { control.tokens = tokens; control.needsDisplay = true }
    }

    private func configure(_ field: NSTextField, frame: NSRect, label: String,
                           parent: NSView? = nil) {
        field.frame = frame; field.setAccessibilityLabel(label)
        field.alignment = .right; field.placeholderString = "0"
        field.formatter = editorNumberFormatter; (parent ?? root).addSubview(field)
    }

    private func number(_ field: NSTextField) -> Double? {
        guard let value = editorNumberFormatter.number(from: field.stringValue)?.doubleValue,
              value.isFinite else { return nil }
        return value
    }
    private func positive(_ field: NSTextField) -> Double? {
        guard let value = number(field), value > 0 else { return nil }; return value
    }
    private func format(_ value: Double) -> String {
        editorNumberFormatter.string(from: NSNumber(value: value)) ?? String(value)
    }
    private func outputInteger(_ field: NSTextField) -> UInt64? {
        guard let value = outputIntegerFormatter.number(from: field.stringValue)?.doubleValue,
              value.isFinite, value >= 0, value.rounded() == value,
              value < Double(UInt64.max) else { return nil }
        return UInt64(value)
    }
    private func formatInteger(_ value: Int) -> String {
        outputIntegerFormatter.string(from: NSNumber(value: value)) ?? String(value)
    }

    private func showError(_ message: String) {
        if closeRequested, let input = inlineTextInput,
           !input.requestInFlight, input.finishRequested == nil {
            cancelClose()
            window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true)
            publishPresence()
        }
        editorError = message
        reportError(message)
    }

    @discardableResult private func label(_ text: String, frame: NSRect, size: CGFloat = 13,
                                           weight: NSFont.Weight = .regular,
                                           muted: Bool = false) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: text); label.frame = frame
        label.font = .capturesUI(ofSize: size, weight: weight)
        label.textColor = tokens.color(muted ? "text-muted" : "text")
        if muted { label.identifier = NSUserInterfaceItemIdentifier("editor-muted") }
        root.addSubview(label); return label
    }

    @discardableResult private func panelFieldLabel(_ text: String, x: CGFloat, y: CGFloat,
                                                     parent: NSView) -> NSTextField {
        panelLabel(text, frame: NSRect(x: x, y: y, width: 128, height: 20),
                   muted: true, parent: parent)
    }

    @discardableResult private func panelLabel(_ text: String, frame: NSRect, size: CGFloat = 13,
                                                weight: NSFont.Weight = .regular,
                                                muted: Bool = false,
                                                parent: NSView) -> NSTextField {
        let label = NSTextField(wrappingLabelWithString: text); label.frame = frame
        label.font = .capturesUI(ofSize: size, weight: weight)
        label.textColor = tokens.color(muted ? "text-muted" : "text")
        label.identifier = NSUserInterfaceItemIdentifier(muted ? "editor-muted" : "editor-text")
        parent.addSubview(label); return label
    }

    @discardableResult private func button(_ title: String, frame: NSRect,
                                            parent: NSView? = nil,
                                            action: @escaping () -> Void) -> CaptureButton {
        let button = CaptureButton(title, frame: frame, tokens: tokens, action: action)
        (parent ?? root).addSubview(button); return button
    }
}

extension EditorCropOverlay: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension EditorMakeCopySwitch: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension EditorFilenameBox: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension EditorLayerCell: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
