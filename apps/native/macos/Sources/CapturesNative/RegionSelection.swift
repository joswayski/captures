import AppKit
import CCapturesSettings

/// Event state only; all drag/aspect geometry executes the shared Rust algorithm.
struct RegionSelection {
    static let presets: [(String, Double)] = [("Free", 0), ("1:1", 1), ("4:3", 4.0/3.0),
        ("3:2", 1.5), ("16:9", 16.0/9.0), ("9:16", 9.0/16.0)]
    let bounds: CapturesSelectionBounds
    var rect = CapturesSelectionRect()
    private(set) var aspect = 0.0
    private var origin = CapturesSelectionPoint()
    private var current = CapturesSelectionPoint()
    private var initial = CapturesSelectionRect()
    private(set) var mode: UInt32?
    init(bounds: CapturesSelectionBounds) { self.bounds = bounds }
    var capturable: Bool { rect.width >= 2 && rect.height >= 2 }
    var nsRect: NSRect { NSRect(x: rect.x, y: rect.y, width: rect.width, height: rect.height) }
    var corners: [NSPoint] { [NSPoint(x: rect.x, y: rect.y), NSPoint(x: rect.x + rect.width, y: rect.y),
        NSPoint(x: rect.x, y: rect.y + rect.height), NSPoint(x: rect.x + rect.width, y: rect.y + rect.height)] }

    mutating func begin(_ point: NSPoint, handleRadius: CGFloat, shift: Bool) {
        origin = CapturesSelectionPoint(x: point.x, y: point.y); current = origin
        initial = rect
        let corner = capturable ? corners.firstIndex(where: { abs($0.x - point.x) <= handleRadius && abs($0.y - point.y) <= handleRadius }) : nil
        mode = corner.map { UInt32($0 + 2) } ?? (capturable && nsRect.contains(point) ? 1 : 0)
        update(point, shift: shift)
    }
    mutating func update(_ point: NSPoint, shift: Bool) {
        current = CapturesSelectionPoint(x: point.x, y: point.y)
        recompute(shift: shift)
    }
    mutating func recompute(shift: Bool) {
        guard let mode else { return }
        var result = rect
        if captures_selection_drag_v1(mode, origin, current, initial, bounds, aspect, shift, &result) { rect = result }
    }
    mutating func end() { mode = nil }
    mutating func setAspect(_ value: Double) {
        aspect = value
        var result = rect
        if capturable && captures_selection_constrain_v1(rect, bounds, value, &result) { rect = result }
    }
}

/// Shipping `CaptureDim` under the selection chrome, in its own layer so the
/// dim can fade in on reveal (`.capture-region .capture-shade` over `--dur-4`
/// `ease-in-out`, and New Capture's region and window shades) while the frozen
/// snapshot beneath is opaque from the first frame. The fade is
/// presentation-only; the model opacity stays 1.
///
/// The dim is a vector `CAShapeLayer` rather than a `draw(_:)` fill: redrawing
/// a full-screen backing store on every drag event made Core Animation hold
/// several screen-sized surfaces at once, a 150 MB spike per capture.
final class CaptureShadeView: NSView {
    /// The clear cut-out (rounded by `radius`) in a full-view dim of `color`,
    /// optionally tinted, and an optional stroked ring over the dim.
    struct Shape {
        var hole: NSRect?; var radius: CGFloat; var color: NSColor
        var tint: NSColor? = nil
        var ring: (rect: NSRect, radius: CGFloat, width: CGFloat, color: NSColor)? = nil
    }
    private let tokens: Tokens
    private let veil = CAShapeLayer()
    private let tint = CAShapeLayer()
    private let ring = CAShapeLayer()
    private var pendingFade = false
    var shape: () -> Shape = { Shape(hole: nil, radius: 0, color: .clear) }
    /// Whether the dim on screen at reveal fades (New Capture's Full screen
    /// shade does not).
    var fadesOnReveal: () -> Bool = { true }
    override var isFlipped: Bool { true }

    init(frame: NSRect, tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: frame)
        wantsLayer = true
        veil.fillRule = .evenOdd
        ring.fillColor = nil
        for shape in [veil, tint, ring] {
            shape.actions = ["path": NSNull(), "fillColor": NSNull(), "strokeColor": NSNull(),
                "lineWidth": NSNull(), "bounds": NSNull(), "position": NSNull(), "hidden": NSNull()]
            layer?.addSublayer(shape)
        }
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// Re-reads `shape`; call wherever the dim used to be marked for display.
    func update() {
        let current = shape()
        func rounded(_ rect: NSRect, _ radius: CGFloat) -> CGPath {
            let radius = max(0, min(radius, rect.width / 2, rect.height / 2))
            return CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil)
        }
        let path = CGMutablePath()
        path.addRect(bounds)
        if let hole = current.hole { path.addPath(rounded(hole, current.radius)) }
        veil.frame = bounds; veil.path = path; veil.fillColor = current.color.cgColor
        tint.frame = bounds; tint.isHidden = current.tint == nil || current.hole == nil
        if let color = current.tint, let hole = current.hole {
            tint.path = rounded(hole, current.radius); tint.fillColor = color.cgColor
        }
        ring.frame = bounds; ring.isHidden = current.ring == nil
        if let spec = current.ring {
            ring.path = rounded(spec.rect, spec.radius); ring.lineWidth = spec.width
            ring.strokeColor = spec.color.cgColor
        }
    }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    /// Fade the dim in once this view is on screen (skipped under Reduce Motion).
    func fadeInOnReveal() {
        pendingFade = true
        if window != nil { playFade() }
    }

    /// Whether the reveal fade is playing, for tests.
    var isFading: Bool { layer?.animation(forKey: "capture-shade-fade") != nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil && pendingFade { playFade() }
    }

    private func playFade() {
        pendingFade = false
        let tween = NativeMotion.transition("capture_shade_fade", tokens: tokens)
        guard tween.duration > 0, fadesOnReveal(), let layer else { return }
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0; fade.toValue = 1
        fade.duration = tween.duration; fade.timingFunction = tween.timing
        fade.fillMode = .backwards
        layer.add(fade, forKey: "capture-shade-fade")
    }
}

/// Paints selection chrome, in its superview's coordinates, from a view sized
/// to just the area it covers (see `cover`), so hovering redraws a chip-sized
/// backing store instead of a screen-sized one.
final class SelectionChromeView: NSView {
    var paint: () -> Void = {}
    override var isFlipped: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    /// Moves the view over `rect` (whole points, so the pixel grid matches a
    /// full-screen paint) and repaints it.
    func cover(_ rect: NSRect?) {
        guard let superview, let rect else { isHidden = true; return }
        let target = NSIntegralRect(rect.insetBy(dx: -4, dy: -4)).intersection(superview.bounds)
        isHidden = target.isEmpty
        if frame != target { frame = target }
        needsDisplay = true
    }
    override func draw(_ dirtyRect: NSRect) {
        let shift = NSAffineTransform()
        shift.translateX(by: -frame.minX, yBy: -frame.minY); shift.concat()
        paint()
    }
}

/// Takes the overlay's input; the marquee is shape layers on its layer.
private final class RegionCanvas: NSView {
    weak var selector: RegionSelectionView?
    override var isFlipped: Bool { true }
    override func mouseDown(with event: NSEvent) { selector?.mouseDown(with: event) }
    override func mouseDragged(with event: NSEvent) { selector?.mouseDragged(with: event) }
    override func mouseUp(with event: NSEvent) { selector?.mouseUp(with: event) }
    override func mouseMoved(with event: NSEvent) { selector?.mouseMoved(with: event) }
}

/// Same retained image/canvas/native-button tree in live selection and CI fixtures.
/// Only the shade, canvas and changed labels redraw on input; no display timer
/// (the shade's reveal fade is a Core Animation opacity animation).
final class RegionSelectionView: NSView {
    private let tokens: Tokens
    private let autoStart: Bool
    private(set) var selection: RegionSelection
    private let canvas = RegionCanvas()
    private var marquee: MarqueeLayers!
    private let shade: CaptureShadeView
    private let toolbar = NSView()
    private let guidance: CaptureGuidanceChip
    private let dimensions = NSTextField(labelWithString: "")
    private var aspectButtons: [CaptureButton] = []
    private var captureButton: CaptureButton!
    var confirm: (CapturesSelectionRect) -> Void
    var cancel: () -> Void
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    init(frame: NSRect, image: CGImage?, tokens: Tokens, autoStart: Bool,
         confirm: @escaping (CapturesSelectionRect) -> Void, cancel: @escaping () -> Void) {
        self.tokens = tokens; self.autoStart = autoStart; self.confirm = confirm; self.cancel = cancel
        guidance = CaptureGuidanceChip(tokens: tokens)
        shade = CaptureShadeView(frame: NSRect(origin: .zero, size: frame.size), tokens: tokens)
        selection = RegionSelection(bounds: CapturesSelectionBounds(width: frame.width, height: frame.height))
        super.init(frame: frame)
        wantsLayer = true
        if let image {
            let background = NSImageView(frame: bounds)
            background.wantsLayer = true
            background.image = NSImage(cgImage: image, size: bounds.size)
            background.imageScaling = .scaleAxesIndependently
            background.setAccessibilityElement(false)
            addSubview(background)
        }
        shade.shape = { [weak self] in self?.shadeShape ?? CaptureShadeView.Shape(hole: nil, radius: 0, color: .clear) }
        addSubview(shade)
        shade.fadeInOnReveal()
        canvas.frame = bounds; canvas.wantsLayer = true; canvas.selector = self
        canvas.setAccessibilityElement(false); addSubview(canvas)
        marquee = MarqueeLayers(in: canvas.layer!)
        let gap = tokens.number("s-4"), height = tokens.number("h-lg")
        let buttonWidth = tokens.number("s-12")
        toolbar.wantsLayer = true; toolbar.layer?.backgroundColor = tokens.color("glass-strong").cgColor
        toolbar.layer?.cornerRadius = tokens.number("r-xl")
        toolbar.layer?.borderWidth = 1; toolbar.layer?.borderColor = tokens.color("glass-border").cgColor
        let width = buttonWidth * 8.5 + gap * 9
        toolbar.frame = NSRect(x: (frame.width - width) / 2, y: frame.height - height - gap * 4, width: width, height: height + gap * 2)
        addSubview(toolbar)
        // The shipping direct overlay has no toolbar: a drag commits on release.
        toolbar.isHidden = autoStart
        for (index, preset) in RegionSelection.presets.enumerated() {
            let button = CaptureButton(preset.0, frame: NSRect(x: gap + CGFloat(index) * (buttonWidth + gap), y: gap,
                width: buttonWidth, height: height), tokens: tokens, glass: true) { [weak self] in
                self?.setAspect(preset.1)
            }
            button.setAccessibilityLabel("Region aspect \(preset.0)")
            aspectButtons.append(button); toolbar.addSubview(button)
        }
        captureButton = CaptureButton("Capture", frame: NSRect(x: gap + 6 * (buttonWidth + gap), y: gap,
            width: buttonWidth * 1.5, height: height), tokens: tokens, glass: true) { [weak self] in self?.confirmSelection() }
        captureButton.selected = true
        captureButton.keyEquivalent = "\r"; captureButton.keyEquivalentModifierMask = []
        toolbar.addSubview(captureButton)
        let close = CaptureButton("Cancel", frame: NSRect(x: captureButton.frame.maxX + gap, y: gap,
            width: buttonWidth, height: height), tokens: tokens, glass: true) { [weak self] in self?.cancel() }
        close.keyEquivalent = "\u{1b}"; close.keyEquivalentModifierMask = []
        toolbar.addSubview(close)
        // Shipping `CaptureGuidance`, 16% from the top; hidden while dragging.
        addSubview(guidance)
        setGuidanceCopy(feedback: false)
        guidance.setPresent(true)
        dimensions.font = .capturesMonoDigits(ofSize: tokens.number("text-xs"), weight: .semibold)
        dimensions.textColor = tokens.color("glass-text"); dimensions.alignment = .center
        dimensions.wantsLayer = true
        dimensions.layer?.backgroundColor = tokens.color("glass-strong").cgColor
        dimensions.layer?.borderWidth = 1
        dimensions.layer?.borderColor = tokens.color("glass-border").cgColor
        dimensions.layer?.cornerRadius = tokens.number("h-xs") / 2; addSubview(dimensions)
        setAccessibilityRole(.group); setAccessibilityLabel("Capture region selector")
        update()
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func setAspect(_ value: Double) { selection.setAspect(value); update() }
    func begin(_ point: NSPoint, shift: Bool = false) {
        selection.begin(point, handleRadius: tokens.number("s-4"), shift: shift); update()
    }
    func drag(_ point: NSPoint, shift: Bool = false) { selection.update(point, shift: shift); update() }
    func end() {
        guard selection.mode != nil else { return }
        let created = selection.mode == 0
        selection.end(); update()
        guard autoStart && created else { return }
        if selection.capturable { confirmSelection() } else { showSelectionFeedback() }
    }

    private var feedbackToken = 0
    /// Shipping `showSelectionFeedback`: a click without a region re-keys the
    /// chip with "Click and drag to select a region", the accent border and
    /// the nudge for 1.8 seconds, then re-keys it back.
    private func showSelectionFeedback() {
        feedbackToken &+= 1
        let token = feedbackToken
        setGuidanceCopy(feedback: true)
        guidance.mount(feedback: true)
        let seconds = CaptureMenuPolicy.copy.chip.feedbackSeconds
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in
            guard let self, self.feedbackToken == token else { return }
            self.setGuidanceCopy(feedback: false)
            self.guidance.mount(feedback: false)
        }
    }

    private func setGuidanceCopy(feedback: Bool) {
        var hint = CaptureGuidanceCopy.regionHint
        if !autoStart { hint += " · " + CaptureGuidanceCopy.confirm }
        guidance.setCopy(title: feedback ? CaptureGuidanceCopy.regionFeedbackTitle : CaptureGuidanceCopy.regionTitle,
            hint: hint, in: bounds)
    }

    var guidanceText: String { guidance.guidanceText }
    var guidanceChip: CaptureGuidanceChip { guidance }
    var isGuidanceVisible: Bool { guidance.isShowing }
    func confirmSelection() { if selection.capturable && selection.mode == nil { confirm(selection.rect) } }
    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self); begin(convert(event.locationInWindow, from: nil), shift: event.modifierFlags.contains(.shift))
    }
    override func mouseDragged(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        guidance.duck(at: point)
        drag(point, shift: event.modifierFlags.contains(.shift))
    }
    override func mouseMoved(with event: NSEvent) { guidance.duck(at: convert(event.locationInWindow, from: nil)) }
    override func mouseUp(with event: NSEvent) { drag(convert(event.locationInWindow, from: nil), shift: event.modifierFlags.contains(.shift)); end() }
    override func flagsChanged(with event: NSEvent) {
        guard selection.mode != nil else { return }
        selection.recompute(shift: event.modifierFlags.contains(.shift)); update()
    }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { cancel() }
        else if event.keyCode == 36 || event.keyCode == 76 { confirmSelection() }
        else { super.keyDown(with: event) }
    }
    override func resetCursorRects() {
        var holes = toolbar.isHidden ? [] : [toolbar.frame]
        CaptureCursors.addRegionRects(to: self, selection: selection, radius: tokens.number("s-4"),
                                      from: self, holes: &holes)
        for rect in CaptureCursors.carve(bounds, minus: holes) { addCursorRect(rect, cursor: .crosshair) }
    }

    private func update() {
        let dragging = selection.mode != nil
        if !dragging {
            window?.invalidateCursorRects(for: self)
        }
        marquee.update(selection.capturable ? selection.nsRect : nil, radius: 0, tokens: tokens,
            in: canvas.bounds)
        shade.update()
        guidance.setSuppressed(dragging)
        let canCapture = selection.capturable && !dragging
        if captureButton.isEnabled != canCapture {
            captureButton.isEnabled = canCapture
            captureButton.needsDisplay = true
        }
        if !toolbar.isHidden {
            for (index, button) in aspectButtons.enumerated() {
                let selected = selection.aspect == RegionSelection.presets[index].1
                if button.selected != selected {
                    button.selected = selected
                    button.setAccessibilityValue(selected ? 1 : 0)
                    button.needsDisplay = true
                }
            }
        }
        dimensions.isHidden = !selection.capturable
        let text = "\(Int(selection.rect.width.rounded())) × \(Int(selection.rect.height.rounded()))"
        if dimensions.stringValue != text {
            dimensions.stringValue = text
            dimensions.setAccessibilityLabel("Selected region \(text) logical pixels")
        }
        let labelWidth = dimensions.intrinsicContentSize.width + tokens.number("s-4") * 2
        // Shipping `.selection-dimensions`: left-aligned inside the 1.5 pt border,
        // 30 pt above the box, or `--s-3` inside it near the top of the screen.
        let border: CGFloat = 1.5
        dimensions.frame = NSRect(x: min(max(0, selection.rect.x + border), bounds.width - labelWidth),
            y: selection.rect.y + border + (selection.rect.y < 30 ? tokens.number("s-3") : -30),
            width: labelWidth, height: tokens.number("h-xs"))
    }

    private var shadeShape: CaptureShadeView.Shape {
        CaptureShadeView.Shape(hole: selection.capturable ? selection.nsRect : nil, radius: 0,
            color: tokens.color("capture-shade"))
    }

    /// The reveal fade of the dim, for tests.
    var isShadeFading: Bool { shade.isFading }
}

/// Shipping marquee: a 1.5 pt accent border between a 1 pt dark outer
/// hairline and a 1 pt light inner hairline. The direct `.selection-box` is
/// square and has no handles; New Capture rounds it by 2 pt. Stroked shape
/// layers, so a drag only changes their paths: no backing store is redrawn
/// or reallocated as the selection grows.
final class MarqueeLayers {
    private let lines = (0..<3).map { _ in CAShapeLayer() }
    private let corners = CAShapeLayer()
    private static let specs: [(inset: CGFloat, width: CGFloat, color: String, extra: CGFloat)] = [
        (-0.5, 1.0, "selection-hairline-outer", 0.5),
        (0.75, 1.5, "theme-accent", -0.75),
        (2.0, 1.0, "selection-hairline-inner", -2.0)]

    init(in host: CALayer) {
        for line in lines + [corners] {
            line.fillColor = nil
            line.actions = ["path": NSNull(), "strokeColor": NSNull(), "lineWidth": NSNull(),
                "bounds": NSNull(), "position": NSNull(), "hidden": NSNull()]
            host.addSublayer(line)
        }
        corners.lineCap = .round
        corners.lineJoin = .round
    }

    func update(_ rect: NSRect?, radius: CGFloat, tokens: Tokens, in bounds: NSRect) {
        for (line, spec) in zip(lines, Self.specs) {
            line.frame = bounds
            guard let rect else { line.isHidden = true; continue }
            line.isHidden = false
            let box = rect.insetBy(dx: spec.inset, dy: spec.inset)
            let corner = max(0, min(radius + spec.extra, box.width / 2, box.height / 2))
            line.path = CGPath(roundedRect: box, cornerWidth: corner, cornerHeight: corner, transform: nil)
            line.lineWidth = spec.width; line.strokeColor = tokens.color(spec.color).cgColor
        }
        corners.frame = bounds
        guard let rect, rect.width >= 24, rect.height >= 24 else { corners.isHidden = true; return }
        corners.isHidden = false
        let arm = min(11, min(rect.width, rect.height) * 0.25)
        let box = rect.insetBy(dx: -1.25, dy: -1.25)
        let ticks = CGMutablePath()
        // Top-left, top-right, bottom-left, bottom-right optical viewfinder brackets.
        ticks.move(to: CGPoint(x: box.minX, y: box.minY + arm))
        ticks.addLine(to: CGPoint(x: box.minX, y: box.minY))
        ticks.addLine(to: CGPoint(x: box.minX + arm, y: box.minY))
        ticks.move(to: CGPoint(x: box.maxX - arm, y: box.minY))
        ticks.addLine(to: CGPoint(x: box.maxX, y: box.minY))
        ticks.addLine(to: CGPoint(x: box.maxX, y: box.minY + arm))
        ticks.move(to: CGPoint(x: box.minX, y: box.maxY - arm))
        ticks.addLine(to: CGPoint(x: box.minX, y: box.maxY))
        ticks.addLine(to: CGPoint(x: box.minX + arm, y: box.maxY))
        ticks.move(to: CGPoint(x: box.maxX - arm, y: box.maxY))
        ticks.addLine(to: CGPoint(x: box.maxX, y: box.maxY))
        ticks.addLine(to: CGPoint(x: box.maxX, y: box.maxY - arm))
        corners.path = ticks
        corners.lineWidth = 2.0
        corners.strokeColor = tokens.color("theme-accent").cgColor
    }
}

final class RegionSelectionPanel: NSPanel {
    let selector: RegionSelectionView
    override var canBecomeKey: Bool { true }
    init(screen: NSScreen, image: CGImage?, tokens: Tokens, autoStart: Bool,
         confirm: @escaping (CapturesSelectionRect) -> Void, cancel: @escaping () -> Void) {
        selector = RegionSelectionView(frame: NSRect(origin: .zero, size: screen.frame.size), image: image,
            tokens: tokens, autoStart: autoStart, confirm: confirm, cancel: cancel)
        // Nonactivating (see `CaptureActivationHandoff`): it takes key without
        // activating Captures, so clicks over a full-screen app reach it.
        super.init(contentRect: screen.frame, styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered, defer: false)
        isReleasedWhenClosed = false; isOpaque = false; backgroundColor = .clear; hasShadow = false
        hidesOnDeactivate = false
        colorSpace = .sRGB
        level = .screenSaver; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        sharingType = .none; acceptsMouseMovedEvents = true; contentView = selector
        makeFirstResponder(selector)
    }
}
