import AppKit
import QuartzCore
import CCapturesSettings

enum Metrics {
    static func emit(_ event: String, milliseconds: Double, detail: String = "") {
        write(["event": event, "milliseconds": milliseconds, "detail": detail])
    }
    static func write(_ fields: [String: Any]) {
        var row = fields
        row["schema"] = 1
        row["pid"] = ProcessInfo.processInfo.processIdentifier
        row["uptime"] = ProcessInfo.processInfo.systemUptime
        if let data = try? JSONSerialization.data(withJSONObject: row, options: [.sortedKeys]) {
            FileHandle.standardOutput.write(data + Data([10]))
        }
    }
}

final class Surface: NSView {
    override var isFlipped: Bool { true }
    /// Called after the view's size changes, for example when its window is
    /// resized, so fixed-frame content can lay itself out again.
    var sizeDidChange: ((NSSize) -> Void)?

    override func setFrameSize(_ newSize: NSSize) {
        let changed = newSize != frame.size
        super.setFrameSize(newSize)
        if changed { sizeDidChange?(newSize) }
    }
}

enum CaptureButtonIcon: Equatable {
    case capture
    case record
    case window
    case display
    case microphone(muted: Bool)
    case editorSelect, editorCrop, editorText, editorShapes, editorArrow, editorPen, editorBackground
    /// A named icon from the shared shipping set (`captures_icon_polylines_v1`).
    case shipping(String)
    /// The shipping HUD stop control: an 11-point rounded signal square.
    case stopSquare

    var isEditorTool: Bool {
        switch self {
        case .capture, .record, .window, .display, .microphone, .shipping, .stopSquare: return false
        default: return true
        }
    }

    var isShipping: Bool {
        switch self {
        case .shipping, .stopSquare: return true
        default: return false
        }
    }
}

/// Polylines for the shared shipping icon set, in 24-unit y-down space.
enum ShippingIcons {
    private static var cache: [String: [[NSPoint]]] = [:]

    static func polylines(_ name: String) -> [[NSPoint]] {
        if let cached = cache[name] { return cached }
        guard let response = captures_icon_polylines_v1(name) else { return [] }
        defer { captures_settings_free_v1(response) }
        guard let object = try? JSONSerialization.jsonObject(with: Data(String(cString: response).utf8))
                as? [String: Any],
              object["ok"] as? Bool == true,
              let lines = object["result"] as? [[[NSNumber]]] else { return [] }
        let result = lines.map { line in
            line.compactMap { $0.count == 2 ? NSPoint(x: $0[0].doubleValue, y: $0[1].doubleValue) : nil }
        }
        cache[name] = result
        return result
    }

    /// Stroke a named icon into `rect`, round strokes
    /// `width` units wide (1.8 unless the shipping CSS sets another).
    static func stroke(_ name: String, in rect: NSRect, width: CGFloat = 1.8, flipped: Bool = true) {
        let lines = polylines(name)
        for (index, line) in lines.enumerated() where line.count > 1 {
            let path = NSBezierPath()
            path.lineWidth = width * rect.width / 24
            path.lineCapStyle = .round; path.lineJoinStyle = .round
            for (index, point) in line.enumerated() {
                let mapped = NSPoint(x: rect.minX + point.x * rect.width / 24,
                                     y: flipped ? rect.minY + point.y * rect.height / 24
                                                : rect.maxY - point.y * rect.height / 24)
                if index == 0 { path.move(to: mapped) } else { path.line(to: mapped) }
            }
            // `.capture-icon-spark` is filled, unlike the viewfinder corners.
            if name == "capture" && index == lines.count - 1 { path.fill() }
            else { path.stroke() }
        }
    }
}

// NSButton keeps keyboard activation, target/action and accessibility behavior;
// only the visual treatment is custom. No stock Aqua bezel in the content UI.
final class CaptureButton: NSButton, TokenRestyling {
    var tokens: Tokens! { didSet { refreshElevation(); needsDisplay = true } }
    func restyle(tokens: Tokens) { self.tokens = tokens }
    var selected = false { didSet { needsDisplay = true } }
    var glass = false { didSet { refreshElevation(); needsDisplay = true } }
    var primary = false { didSet { refreshElevation(); needsDisplay = true } }
    /// Neutral high-contrast action (`--solid`), e.g. the setup primary button.
    var solid = false { didSet { refreshElevation(); needsDisplay = true } }
    var signal = false { didSet { refreshElevation(); needsDisplay = true } }
    /// Shipping armed confirmation (`.recording-recovery-row button.danger`):
    /// `--theme-signal-strong` fill and white text, `--theme-signal-deep` on hover.
    var armed = false { didSet { refreshElevation(); needsDisplay = true } }
    /// A segment whose selected fill is its switch's sliding indicator view
    /// (shipping `.capture-segmented-indicator`), so it draws no idle chrome.
    var slidingSegment = false { didSet { updateTrackingAreas(); refreshElevation(); needsDisplay = true } }
    /// A sliding segment's label: `--glass-text-muted`, easing to
    /// `--glass-text` over `--dur-3` `--ease-standard` while selected or hovered.
    private lazy var segmentLabel = NativeBoolTransition("segment_label", tokens: tokens, view: self)
    var hudControl = false { didSet { updateTrackingAreas(); refreshElevation(); needsDisplay = true } }
    /// Shipping quiet editor chrome (header icon buttons, `.screenshot-canvas-tool`):
    /// no fill until hover, muted ink that lifts to text, `.selected` for an active state.
    var quiet = false { didSet { updateTrackingAreas(); refreshElevation(); needsDisplay = true } }
    /// Overrides for shipping chrome: icon size/stroke, text size and corner radius.
    var iconSide: CGFloat? { didSet { needsDisplay = true } }
    var iconStrokeWidth: CGFloat = 1.8 { didSet { needsDisplay = true } }
    var textSize: CGFloat? { didSet { needsDisplay = true } }
    /// Overrides the medium label weight, e.g. shipping's inherited regular canvas tools.
    var textWeight: NSFont.Weight? { didSet { needsDisplay = true } }
    /// Shipping `.screenshot-canvas-bg-trigger`: an 11 pt `--text-subtle`
    /// chevron 6 pt after the label, with 8 pt leading and 6 pt trailing padding.
    var trailingChevron = false { didSet { needsDisplay = true } }
    /// A trailing shipping icon after the label ("external-link" for
    /// buttons that leave Captures), in the label's color.
    var trailingIcon: String? { didSet { needsDisplay = true } }
    /// `trailingIcon`'s side and its gap after the label (`.ui-btn svg`).
    static let trailingIconSide: CGFloat = 15
    static let trailingIconGap: CGFloat = 6
    /// The width a trailing icon adds to a button sized for its title.
    static var trailingIconWidth: CGFloat { trailingIconGap + trailingIconSide }
    var cornerRadius: CGFloat? { didSet { refreshElevation(); needsDisplay = true } }
    /// Canvas background chip drawn in place of an icon; `.clear` is transparent.
    var swatch: NSColor? { didSet { needsDisplay = true } }
    private var hoverTracking: NSTrackingArea?
    private var hovered = false
    private var pressed = false
    private var appliedHandCursor = false
    var icon: CaptureButtonIcon? {
        didSet {
            guard icon != oldValue else { return }
            updateTrackingAreas(); refreshElevation(); needsDisplay = true
        }
    }
    /// Draw only the icon; the title stays the accessible name.
    var iconOnly = false { didSet { if iconOnly != oldValue { needsDisplay = true } } }
    /// A fully rounded (circular) shape, e.g. the recording preview's play control.
    var circular = false { didSet { if circular != oldValue { refreshElevation(); needsDisplay = true } } }
    /// Shipping `.capture-record-dot` on Start recording: a signal dot ringed
    /// in accent ink whose `::after` copy plays `recording-ready-ping` while
    /// the button is enabled (resting invisible under reduced motion).
    var readyPing = false { didSet { if !readyPing { stopReadyPing() }; if readyPing != oldValue { needsDisplay = true } } }
    private var readyPingStarted: CFTimeInterval?
    private var readyPingTimer: Timer?
    private let readyPingPark = OcclusionPark()
    var actionBlock: (() -> Void)?
    /// Hover or keyboard focus changed; the recording HUD shows its styled tooltip.
    var highlightChanged: ((CaptureButton, Bool) -> Void)?
    var enterActionBlock: (() -> Void)?
    var escapeActionBlock: (() -> Void)?

    override var isEnabled: Bool {
        didSet {
            guard isEnabled != oldValue else { return }
            if !isEnabled && appliedHandCursor {
                appliedHandCursor = false
                NSCursor.arrow.set()
            }
            refreshElevation()
            window?.invalidateCursorRects(for: self)
            needsDisplay = true
        }
    }

    override var isHidden: Bool {
        didSet {
            guard isHidden else { return }
            stopReadyPing()
            if appliedHandCursor {
                appliedHandCursor = false
                NSCursor.arrow.set()
            }
        }
    }

    init(_ title: String, frame: NSRect, tokens: Tokens, glass: Bool = false, action: @escaping () -> Void) {
        super.init(frame: frame)
        self.tokens = tokens
        self.glass = glass
        self.title = title
        actionBlock = action
        isBordered = false
        // The token ring replaces the system focus ring.
        focusRingType = .none
        setButtonType(.momentaryPushIn)
        target = self
        self.action = #selector(activate)
        setAccessibilityLabel(title)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    deinit { stopReadyPing() }
    @objc private func activate() { actionBlock?() }

    private var isRaisedControl: Bool {
        !hudControl && !quiet && icon?.isEditorTool != true && !slidingSegment
    }

    private var effectiveRadius: CGFloat {
        // `.screenshot-tool-rail button`: `--r-lg` on the border box, drawn
        // one point inside it.
        if icon?.isEditorTool == true { return tokens.number("r-lg") - 1 }
        return circular ? min(bounds.width, bounds.height) / 2 - 1
            : cornerRadius ?? tokens.number(hudControl ? "r-sm" : "r-md")
    }

    private func refreshElevation() {
        guard let tokens else { return }
        applyTactileElevation(on: self, tokens: tokens, radius: effectiveRadius,
                              raised: isRaisedControl, primary: primary,
                              hovered: hovered, pressed: pressed, enabled: isEnabled)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil {
            stopReadyPing()
            if appliedHandCursor {
                appliedHandCursor = false
                NSCursor.arrow.set()
            }
        }
        refreshElevation()
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        refreshElevation()
    }

    override func resetCursorRects() {
        if isEnabled { addCursorRect(bounds, cursor: .pointingHand) }
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let hoverTracking { removeTrackingArea(hoverTracking) }
        let tracking = NSTrackingArea(rect: .zero,
            options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
            owner: self, userInfo: nil)
        addTrackingArea(tracking); hoverTracking = tracking
    }

    override func mouseEntered(with event: NSEvent) {
        hovered = true; refreshElevation(); needsDisplay = true
        if isEnabled && window?.isKeyWindow != true {
            NSCursor.pointingHand.set(); appliedHandCursor = true
        }
        highlightChanged?(self, true)
    }
    override func mouseExited(with event: NSEvent) {
        hovered = false; refreshElevation(); needsDisplay = true
        if appliedHandCursor {
            appliedHandCursor = false; NSCursor.arrow.set()
        }
        highlightChanged?(self, window?.firstResponder === self)
    }

    override func mouseDown(with event: NSEvent) {
        guard isEnabled else { return }
        pressed = true; refreshElevation(); needsDisplay = true
        super.mouseDown(with: event)
        pressed = false; refreshElevation(); needsDisplay = true
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        needsDisplay = true
        if accepted { highlightChanged?(self, true) }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder()
        needsDisplay = true
        if accepted { highlightChanged?(self, hovered) }
        return accepted
    }

    override func keyDown(with event: NSEvent) {
        if (event.keyCode == 36 || event.keyCode == 76), let enterActionBlock {
            enterActionBlock()
        } else if event.keyCode == 53, let escapeActionBlock {
            escapeActionBlock()
        } else {
            super.keyDown(with: event)
        }
    }

    /// The sliding segment's label ink now (see `segmentLabel`).
    var segmentLabelColor: NSColor {
        let lit = CGFloat(segmentLabel.progress(toward: selected || hovered))
        let muted = tokens.color("glass-text-muted")
        return muted.blended(withFraction: lit, of: tokens.color("glass-text")) ?? muted
    }

    override func draw(_ dirtyRect: NSRect) {
        let editorTool = icon?.isEditorTool == true
        let radius = effectiveRadius
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1),
            xRadius: radius, yRadius: radius)
        let activePress = pressed || cell?.isHighlighted == true
        if hudControl {
            let fill: String? = !isEnabled ? nil
                : signal ? (hovered || activePress ? "theme-signal-strong" : "theme-signal")
                : activePress || selected ? "glass-active" : hovered ? "glass-hover" : nil
            if let fill { tokens.color(fill).setFill(); path.fill() }
            if isEnabled && signal {
                NSColor.black.withAlphaComponent(0.14).setStroke()
                path.lineWidth = 1; path.stroke()
            } else if isEnabled && selected {
                tokens.color("theme-accent").withAlphaComponent(0.35).setStroke()
                path.lineWidth = 1; path.stroke()
            } else if isEnabled && hovered {
                tokens.color("glass-border").setStroke()
                path.lineWidth = 1; path.stroke()
            }
        } else if quiet {
            if selected || (isEnabled && (hovered || activePress)) {
                tokens.color(selected ? "surface-selected" : "surface-hover").setFill()
                path.fill()
                tokens.color(selected ? "theme-accent" : "border-subtle")
                    .withAlphaComponent(selected ? 0.32 : 1).setStroke()
                path.lineWidth = 1; path.stroke()
            }
        } else if editorTool {
            if isEnabled && (selected || hovered || activePress) {
                tokens.color(selected ? "theme-accent" : "surface-hover").setFill()
                path.fill()
                if selected {
                    drawTactileSurface(in: path, radius: radius, tokens: tokens,
                                       primary: true, hovered: hovered, pressed: activePress,
                                       isFlipped: isFlipped)
                    NSColor.black.withAlphaComponent(0.12).setStroke()
                    path.lineWidth = 1; path.stroke()
                } else {
                    tokens.color("border-subtle").setStroke()
                    path.lineWidth = 1; path.stroke()
                }
            }
        } else if slidingSegment {
            if isEnabled && activePress {
                tokens.color(glass ? "glass-active" : "surface-active").setFill()
                path.fill()
            }
        } else if armed && isEnabled {
            tokens.color(hovered || activePress ? "theme-signal-deep" : "theme-signal-strong").setFill()
            path.fill()
            drawTactileSurface(in: path, radius: radius, tokens: tokens,
                               primary: true, hovered: hovered, pressed: activePress,
                               isFlipped: isFlipped)
            NSColor.black.withAlphaComponent(0.14).setStroke()
            path.lineWidth = 1; path.stroke()
        } else if solid {
            let alpha: CGFloat = isEnabled ? 1 : 0.4
            tokens.color(isEnabled && (hovered || activePress) ? "solid-hover" : "solid")
                .faded(alpha).setFill()
            path.fill()
            if isEnabled {
                drawTactileSurface(in: path, radius: radius, tokens: tokens,
                                   primary: false, hovered: hovered, pressed: activePress,
                                   isFlipped: isFlipped)
                NSColor.black.withAlphaComponent(0.1).setStroke()
                path.lineWidth = 1; path.stroke()
            }
        } else {
            // Shipping disables the primary with `opacity: 0.4`, keeping the accent.
            let fadedPrimary = primary && !isEnabled
            let fill = fadedPrimary ? "theme-accent" : !isEnabled ? (glass ? "glass" : "surface-sunken")
                : signal ? (hovered || activePress ? "theme-signal" : "theme-signal-surface")
                : primary ? (hovered && !activePress ? "theme-accent-hover" : "theme-accent")
                : activePress ? (glass ? "glass-active" : "surface-active")
                : selected ? (glass ? "glass-active" : "surface-selected")
                : hovered ? (glass ? "glass-hover" : "control-hover")
                : (glass ? "glass-raised" : "control")
            let baseColor = tokens.color(fill).faded(fadedPrimary ? 0.4 : 1)
            baseColor.setFill()
            path.fill()
            if isEnabled {
                drawTactileSurface(in: path, radius: radius, tokens: tokens,
                                   primary: primary || (signal && (hovered || activePress)),
                                   hovered: hovered, pressed: activePress, isFlipped: isFlipped)
            }
            if !fadedPrimary {
                let borderColor = signal && isEnabled ? tokens.color("theme-signal")
                    : primary && isEnabled ? NSColor.black.withAlphaComponent(0.14)
                    : selected && isEnabled ? tokens.color("theme-accent")
                    : tokens.color(glass ? (hovered ? "glass-border-strong" : "glass-border")
                                         : (hovered ? "border-strong" : "control-border"))
                borderColor.setStroke()
                path.lineWidth = 1
                path.stroke()
            }
        }
        let font = NSFont.capturesUI(ofSize: textSize ?? tokens.number("text-md"),
                                     weight: textWeight ?? (solid || primary ? .semibold : .medium)) // Shipping primaries are semibold.
        var foreground = solid
            ? tokens.color("solid-ink").faded(isEnabled ? 1 : 0.4)
            : tokens.color(isEnabled
            ? (signal ? (hovered || activePress ? "theme-signal-ink" : "theme-signal")
                : primary ? "theme-accent-ink" : glass ? "glass-text" : "text")
            : (glass ? "glass-text-subtle" : "text-faint"))
        if primary && !isEnabled && !solid {
            foreground = tokens.color("theme-accent-ink").faded(0.4)
        }
        if hudControl {
            foreground = tokens.color(!isEnabled ? "glass-text-subtle"
                : signal ? "theme-signal-ink"
                : selected ? "theme-accent"
                : hovered || cell?.isHighlighted == true ? "glass-text" : "glass-text-muted")
        } else if editorTool && isEnabled && !selected {
            foreground = tokens.color(hovered ? "text" : "text-muted")
        } else if slidingSegment && glass && isEnabled {
            foreground = segmentLabelColor
        } else if quiet {
            let dark = tokens.color("text").brightnessComponent > 0.5
            foreground = selected
                ? tokens.color(dark ? "theme-accent-text" : "theme-accent-readable")
                : tokens.color(isEnabled && (hovered || cell?.isHighlighted == true) ? "text" : "text-muted")
                    .faded(isEnabled ? 1 : 0.32)
        }
        if armed && isEnabled && !hudControl { foreground = .white }
        let attributes: [NSAttributedString.Key: Any] = [
            .font: font, .foregroundColor: foreground,
        ]
        let label = iconOnly && (icon != nil || swatch != nil) ? "" : title
        let size = (label as NSString).size(withAttributes: attributes)
        let glyphSide: CGFloat = iconSide ?? (swatch != nil ? 14
            : icon?.isEditorTool == true ? tokens.number("s-6") + tokens.number("s-1")
            : icon?.isShipping == true ? 16 : 14)
        let hasGlyph = icon != nil || swatch != nil
        let iconWidth: CGFloat = !hasGlyph ? 0 : (label.isEmpty ? glyphSide : glyphSide + 6)
        let chevronWidth: CGFloat = trailingChevron ? 6 + 11
            : trailingIcon != nil ? Self.trailingIconGap + Self.trailingIconSide : 0
        // The trigger's 8/6 pt padding puts its content 1 pt right of center.
        let startX = (bounds.width - size.width - iconWidth - chevronWidth) / 2 + (trailingChevron ? 1 : 0)
        let glyphRect = NSRect(x: startX, y: (bounds.height - glyphSide) / 2,
                               width: glyphSide, height: glyphSide)
        if let swatch {
            drawSwatch(swatch, in: glyphRect)
        } else if let icon {
            draw(icon, in: glyphRect, color: foreground)
        }
        (label as NSString).draw(at: CGPoint(x: startX + iconWidth,
            y: (bounds.height - size.height) / 2), withAttributes: attributes)
        if trailingChevron {
            tokens.color("text-subtle").faded(isEnabled ? 1 : 0.32).setStroke()
            ShippingIcons.stroke("editor-chevron-down", in: NSRect(x: startX + iconWidth + size.width + 6,
                y: (bounds.height - 11) / 2, width: 11, height: 11), width: iconStrokeWidth)
        } else if let trailingIcon {
            foreground.setStroke()
            ShippingIcons.stroke(trailingIcon, in: NSRect(
                x: startX + iconWidth + size.width + Self.trailingIconGap,
                y: (bounds.height - Self.trailingIconSide) / 2,
                width: Self.trailingIconSide, height: Self.trailingIconSide), width: 1.7)
        }
        // Shipping `.ui-btn:focus-visible`: AppKit only gives a button first
        // responder through keyboard navigation, so this is focus-visible.
        if focusRingVisible { drawFocusRing(tokens, in: bounds, radius: radius) }
    }

    /// Keyboard focus in a key window, like shipping `:focus-visible`.
    var focusRingVisible: Bool { window?.firstResponder === self && isEnabled }

    /// The ready ping's copy (scale and opacity), or nil while it is not
    /// drawn. Keeps a display timer only while it animates.
    func readyPingPose(at time: CFTimeInterval = CACurrentMediaTime(),
                       reduced: Bool = NativeMotion.reduceMotion) -> (scale: CGFloat, opacity: CGFloat)? {
        guard readyPing, isEnabled else { stopReadyPing(); return nil }
        if readyPingStarted == nil && window != nil { readyPingStarted = time }
        // Before it is drawn in a window, `time` is the elapsed time.
        let started = readyPingStarted ?? 0
        guard let pose = NativeMotion.poseRepeating("capture_record_ready_ping", at: time - started,
                                                    tokens: tokens, reduced: reduced) else { return nil }
        if !reduced && readyPingTimer == nil && window != nil {
            readyPingPark.cancel()
            let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] timer in
                guard let self, self.readyPing, self.isEnabled, let window = self.window else {
                    self?.stopReadyPing(); return
                }
                // Covered, minimized or on another Space: park until it shows
                // again, then redraw, which restarts the timer in phase.
                guard window.occlusionState.contains(.visible) else {
                    timer.invalidate(); self.readyPingTimer = nil
                    self.readyPingPark.park(on: window) { [weak self] in self?.needsDisplay = true }
                    return
                }
                guard !self.isHiddenOrHasHiddenAncestor else { return }
                self.needsDisplay = true
            }
            RunLoop.main.add(timer, forMode: .common)
            readyPingTimer = timer
        }
        return pose.opacity > 0 ? (CGFloat(pose.scale), CGFloat(pose.opacity)) : nil
    }

    private func stopReadyPing() {
        readyPingTimer?.invalidate(); readyPingTimer = nil; readyPingStarted = nil
        readyPingPark.cancel()
    }

    /// Shipping `.screenshot-canvas-bg-chip`: a 14 px swatch, checkered when clear.
    private func drawSwatch(_ color: NSColor, in rect: NSRect) {
        let chip = NSBezierPath(roundedRect: rect, xRadius: tokens.number("r-xs"), yRadius: tokens.number("r-xs"))
        NSGraphicsContext.saveGraphicsState()
        chip.addClip()
        if color.alphaComponent == 0 {
            tokens.color("surface-raised").setFill(); rect.fill()
            tokens.color("n-5").setFill()
            let cell = rect.width / 4
            for row in 0..<4 { for column in 0..<4 where (row + column) % 2 == 0 {
                NSRect(x: rect.minX + CGFloat(column) * cell, y: rect.minY + CGFloat(row) * cell,
                       width: cell, height: cell).fill()
            } }
        } else {
            color.setFill(); rect.fill()
        }
        NSGraphicsContext.restoreGraphicsState()
        tokens.color("border-strong").setStroke(); chip.lineWidth = 1; chip.stroke()
    }

    private func draw(_ icon: CaptureButtonIcon, in rect: NSRect, color: NSColor) {
        color.setStroke(); color.setFill()
        switch icon {
        case .shipping(let name):
            ShippingIcons.stroke(name, in: rect, width: iconStrokeWidth)
        case .stopSquare:
            NSBezierPath(roundedRect: NSRect(x: rect.midX - 5.5, y: rect.midY - 5.5, width: 11, height: 11),
                         xRadius: 2, yRadius: 2).fill()
        case .editorSelect: ShippingIcons.stroke("select", in: rect, width: 1.75)
        case .editorCrop: ShippingIcons.stroke("crop", in: rect, width: 1.75)
        case .editorText: ShippingIcons.stroke("text", in: rect, width: 1.75)
        case .editorShapes: ShippingIcons.stroke("shapes", in: rect, width: 1.75)
        case .editorArrow: ShippingIcons.stroke("arrow", in: rect, width: 1.75)
        case .editorPen: ShippingIcons.stroke("pen", in: rect, width: 1.75)
        case .editorBackground: ShippingIcons.stroke("remove-bg", in: rect, width: 1.75)
        case .record where readyPing:
            let dot = NSRect(x: rect.midX - 5, y: rect.midY - 5, width: 10, height: 10)
            if let ping = readyPingPose() {
                let side = 10 * ping.scale
                tokens.color("theme-signal").withAlphaComponent(ping.opacity).setFill()
                NSBezierPath(ovalIn: NSRect(x: rect.midX - side / 2, y: rect.midY - side / 2,
                                            width: side, height: side)).fill()
            }
            // `box-shadow: 0 0 0 1.5px var(--theme-accent-ink)` outside the dot.
            tokens.color("theme-accent-ink").setFill()
            NSBezierPath(ovalIn: dot.insetBy(dx: -1.5, dy: -1.5)).fill()
            tokens.color("theme-signal").setFill()
            NSBezierPath(ovalIn: dot).fill()
        case .record:
            // Shipping `.capture-record-dot`: always `--theme-signal`, 9 pt in a segment.
            let side: CGFloat = slidingSegment ? 9 : 10
            tokens.color("theme-signal").faded(isEnabled ? 1 : 0.4).setFill()
            NSBezierPath(ovalIn: NSRect(x: rect.midX - side / 2, y: rect.midY - side / 2,
                                        width: side, height: side)).fill()
        case .capture:
            // Shipping `CaptureIcon`: rounded corner brackets and a filled spark.
            ShippingIcons.stroke("capture", in: rect, width: iconStrokeWidth)
        case .window:
            let path = NSBezierPath(roundedRect: rect.insetBy(dx: 1, dy: 2), xRadius: 2, yRadius: 2)
            path.lineWidth = 1.4; path.stroke()
            let divider = NSBezierPath(); divider.move(to: NSPoint(x: rect.minX + 1, y: rect.minY + 5))
            divider.line(to: NSPoint(x: rect.maxX - 1, y: rect.minY + 5)); divider.stroke()
        case .display:
            let screen = NSBezierPath(roundedRect: NSRect(x: rect.minX, y: rect.minY + 3,
                width: rect.width, height: 10), xRadius: 2, yRadius: 2)
            screen.lineWidth = 1.4; screen.stroke()
            let stand = NSBezierPath(); stand.move(to: NSPoint(x: rect.midX, y: rect.minY + 3))
            stand.line(to: NSPoint(x: rect.midX, y: rect.minY))
            stand.move(to: NSPoint(x: rect.midX - 3, y: rect.minY))
            stand.line(to: NSPoint(x: rect.midX + 3, y: rect.minY)); stand.stroke()
        case .microphone(let muted):
            // The geometry below is bottom-up; NSButton draws in flipped coordinates.
            NSGraphicsContext.saveGraphicsState()
            defer { NSGraphicsContext.restoreGraphicsState() }
            if isFlipped {
                let transform = NSAffineTransform()
                transform.translateX(by: 0, yBy: rect.minY + rect.maxY)
                transform.scaleX(by: 1, yBy: -1)
                transform.concat()
            }
            let capsule = NSBezierPath(roundedRect: NSRect(x: rect.midX - 2.5, y: rect.minY + 5,
                width: 5, height: 8), xRadius: 2.5, yRadius: 2.5)
            capsule.lineWidth = 1.4; capsule.stroke()
            let stand = NSBezierPath(); stand.lineWidth = 1.4
            stand.move(to: NSPoint(x: rect.minX + 2, y: rect.minY + 8))
            stand.curve(to: NSPoint(x: rect.maxX - 2, y: rect.minY + 8),
                controlPoint1: NSPoint(x: rect.minX + 2, y: rect.minY + 1),
                controlPoint2: NSPoint(x: rect.maxX - 2, y: rect.minY + 1))
            stand.move(to: NSPoint(x: rect.midX, y: rect.minY + 3))
            stand.line(to: NSPoint(x: rect.midX, y: rect.minY))
            stand.move(to: NSPoint(x: rect.midX - 3, y: rect.minY))
            stand.line(to: NSPoint(x: rect.midX + 3, y: rect.minY)); stand.stroke()
            if muted {
                let slash = NSBezierPath(); slash.lineWidth = 1.6
                slash.move(to: NSPoint(x: rect.minX, y: rect.maxY))
                slash.line(to: NSPoint(x: rect.maxX, y: rect.minY)); slash.stroke()
            }
        }
    }
}

final class RootWindowCloseHandler: NSObject, NSWindowDelegate {
    weak var rootWindow: NSWindow?
    private let closePreviews: () -> Void
    private let terminate: () -> Void
    private let hidesRootWindow: Bool
    /// The live History window was closed (hidden), or shown again.
    var rootWindowHidden: () -> Void = {}
    var rootWindowShown: () -> Void = {}

    init(rootWindow: NSWindow, closePreviews: @escaping () -> Void,
         terminate: @escaping () -> Void, hidesRootWindow: Bool = false) {
        self.rootWindow = rootWindow; self.closePreviews = closePreviews
        self.terminate = terminate; self.hidesRootWindow = hidesRootWindow
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard sender === rootWindow else { return true }
        if hidesRootWindow {
            sender.orderOut(nil)
            rootWindowHidden()
            return false
        }
        closePreviews()
        return true
    }

    func windowWillClose(_ notification: Notification) {
        guard let closing = notification.object as? NSWindow,
              closing === rootWindow else { return }
        terminate()
    }

    /// Moves a hidden root window's content, frame, appearance and focus into
    /// a window from `makeWindow`, which becomes the root window this handler
    /// hides on close, and detaches the old one. Returns the new window, or
    /// nil when the root window is shown, minimized, full screen or has a
    /// sheet, which leaves it alone (see `scheduleHistoryWindowRecycle`).
    func recycleHiddenRootWindow(making makeWindow: () -> NSWindow) -> NSWindow? {
        guard let old = rootWindow, !old.isVisible, !old.isMiniaturized,
              !old.styleMask.contains(.fullScreen), old.attachedSheet == nil,
              let content = old.contentView else { return nil }
        let fresh = makeWindow()
        fresh.setFrame(old.frame, display: false)
        fresh.appearance = old.appearance
        fresh.autorecalculatesKeyViewLoop = old.autorecalculatesKeyViewLoop
        let initial = old.initialFirstResponder
        let focused = old.firstResponder as? NSView
        old.delegate = nil
        old.contentView = NSView()
        fresh.contentView = content
        fresh.initialFirstResponder = initial
        if let focused, focused.window === fresh { fresh.makeFirstResponder(focused) }
        fresh.delegate = self
        rootWindow = fresh
        return fresh
    }

    // Key status arrives inside makeKeyAndOrderFront, before the first draw.
    func windowDidBecomeKey(_ notification: Notification) {
        guard (notification.object as? NSWindow) === rootWindow else { return }
        rootWindowShown()
    }

    func windowDidChangeOcclusionState(_ notification: Notification) {
        guard let window = notification.object as? NSWindow, window === rootWindow,
              window.occlusionState.contains(.visible) else { return }
        rootWindowShown()
    }
}

final class LiveStatusActions: NSObject, NSMenuDelegate {
    private let newCaptureAction: () -> Void
    private let captureAction: (StillCaptureKind) -> Void
    private let recordAction: (UnifiedCaptureTarget) -> Void
    private let historyAction: () -> Void
    private let preferencesAction: () -> Void
    private let feedbackAction: () -> Void
    private let updateCheckAction: (() -> Void)?
    private let outputFolderAction: () -> Void
    private let quitAction: () -> Void
    /// `captureShortcutSignature` order: New Capture, Screenshot Region/Window/
    /// Display, Record Region/Window/Display. Shown as key equivalents.
    var shortcuts: [String] = []
    /// Shipping `tray_update_item`: nil keeps "Check for Updates…" in place.
    var updateItem: (label: String, enabled: Bool, pinFirst: Bool)?
    /// Shortcuts another app holds, with their "… is used by another app —
    /// Change Shortcut…" row. Their capture items show no key equivalent.
    var conflicts: [CaptureShortcut: String] = [:]
    /// Runs just before the menu shows, to check the conflicts again.
    var willOpen: (() -> Void)?
    var didClose: (() -> Void)?
    private let changeShortcutAction: () -> Void

    init(newCapture: @escaping () -> Void,
         capture: @escaping (StillCaptureKind) -> Void,
         record: @escaping (UnifiedCaptureTarget) -> Void = { _ in },
         history: @escaping () -> Void, preferences: @escaping () -> Void,
         feedback: @escaping () -> Void = {},
         checkUpdates: (() -> Void)? = nil,
         changeShortcut: @escaping () -> Void = {},
         outputFolder: @escaping () -> Void, quit: @escaping () -> Void) {
        newCaptureAction = newCapture; captureAction = capture; recordAction = record
        historyAction = history; preferencesAction = preferences; feedbackAction = feedback
        updateCheckAction = checkUpdates; changeShortcutAction = changeShortcut
        outputFolderAction = outputFolder; quitAction = quit
    }

    @objc func newCapture() { newCaptureAction() }
    @objc func captureRegion() { captureAction(.region) }
    @objc func captureWindow() { captureAction(.window) }
    @objc func captureDisplay() { captureAction(.display) }
    @objc func recordRegion() { recordAction(.region) }
    @objc func recordWindow() { recordAction(.window) }
    @objc func recordDisplay() { recordAction(.display) }
    @objc func showHistory() { historyAction() }
    @objc func showPreferences() { preferencesAction() }
    @objc func sendFeedback() { feedbackAction() }
    @objc func checkUpdates() { updateCheckAction?() }
    @objc func changeShortcut() { changeShortcutAction() }
    @objc func openOutputFolder() { outputFolderAction() }
    @objc func quit() { quitAction() }

    /// Shipping `build_tray_menu` order. Hidden recording controls return
    /// through any capture item or New Capture, as in the shipping tray.
    func makeMenu() -> NSMenu {
        let menu = NSMenu()
        menu.delegate = self
        populate(menu)
        return menu
    }

    func menuNeedsUpdate(_ menu: NSMenu) {
        guard let willOpen else { return }
        willOpen()
        menu.removeAllItems()
        populate(menu)
    }

    func menuDidClose(_ menu: NSMenu) { didClose?() }

    private static let shortcutOrder: [CaptureShortcut] = [.newCapture, .region, .window, .display,
                                                           .recordRegion, .recordWindow, .recordDisplay]

    private func populate(_ menu: NSMenu) {
        let updates = NSMenuItem(title: updateItem?.label ?? "Check for Updates…",
                                 action: #selector(checkUpdates), keyEquivalent: "")
        updates.target = self
        updates.isEnabled = updateCheckAction != nil && updateItem?.enabled != false
        // An available or installing update moves to the top, like shipping.
        let pinned = updateItem?.pinFirst == true
        if pinned { menu.addItem(updates); menu.addItem(.separator()) }
        // A shortcut another app holds is pinned first, each naming its action,
        // so the menu says which one never fires before anything else.
        let held = Self.shortcutOrder.compactMap { conflicts[$0] }
        for label in held { add(label, action: #selector(changeShortcut), to: menu) }
        if !held.isEmpty { menu.addItem(.separator()) }
        add("New Capture…", action: #selector(newCapture), shortcut: 0, to: menu)
        add("Screenshot Region", action: #selector(captureRegion), shortcut: 1, to: menu)
        add("Screenshot Window", action: #selector(captureWindow), shortcut: 2, to: menu)
        add("Screenshot Display", action: #selector(captureDisplay), shortcut: 3, to: menu)
        add("Record Region", action: #selector(recordRegion), shortcut: 4, to: menu)
        add("Record Window", action: #selector(recordWindow), shortcut: 5, to: menu)
        add("Record Display", action: #selector(recordDisplay), shortcut: 6, to: menu)
        menu.addItem(.separator())
        add("Capture History", action: #selector(showHistory), to: menu)
        add("Open Save Location", action: #selector(openOutputFolder), to: menu)
        add("Preferences", action: #selector(showPreferences), to: menu)
        add("Send Feedback…", action: #selector(sendFeedback), to: menu)
        if !pinned { menu.addItem(updates) }
        menu.addItem(.separator())
        add("Quit Captures", action: #selector(quit), to: menu)
        menu.autoenablesItems = false
    }

    private func add(_ title: String, action: Selector, shortcut: Int? = nil, to menu: NSMenu) {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: "")
        if let shortcut, shortcuts.indices.contains(shortcut),
           conflicts[Self.shortcutOrder[shortcut]] == nil,
           let key = menuKeyEquivalent(shortcuts[shortcut]) {
            item.keyEquivalent = key.character
            item.keyEquivalentModifierMask = key.modifiers
        }
        item.target = self
        menu.addItem(item)
    }
}

/// A saved shortcut ("CommandOrControl+Shift+Space", "Ctrl+Alt+KeyR") as an
/// NSMenuItem key equivalent, or nil when AppKit cannot display it.
func menuKeyEquivalent(_ shortcut: String) -> (character: String, modifiers: NSEvent.ModifierFlags)? {
    let tokens = shortcut.split(separator: "+").map { $0.trimmingCharacters(in: .whitespaces) }
    guard let key = tokens.last, !key.isEmpty else { return nil }
    var modifiers: NSEvent.ModifierFlags = []
    for token in tokens.dropLast() {
        switch token.lowercased() {
        case "commandorcontrol", "commandorctrl", "cmdorctrl", "cmdorcontrol",
             "command", "cmd", "super", "meta": modifiers.insert(.command)
        case "control", "ctrl": modifiers.insert(.control)
        case "shift": modifiers.insert(.shift)
        case "alt", "option": modifiers.insert(.option)
        default: return nil
        }
    }
    let lower = key.lowercased()
    let character: String
    if lower.hasPrefix("key"), key.count == 4 { character = String(key.suffix(1)).lowercased() }
    else if lower.hasPrefix("digit"), key.count == 6 { character = String(key.suffix(1)) }
    else if key.count == 1 { character = key.lowercased() }
    else if lower == "space" { character = " " }
    else if lower == "enter" || lower == "return" { character = "\r" }
    else if lower == "tab" { character = "\t" }
    else if lower == "escape" || lower == "esc" { character = "\u{1b}" }
    else if lower.hasPrefix("f"), let number = Int(lower.dropFirst()), (1...20).contains(number),
            let scalar = UnicodeScalar(UInt32(NSF1FunctionKey + number - 1)) {
        character = String(Character(scalar))
    } else { return nil }
    return (character, modifiers)
}

struct StartupDecision: Equatable {
    let scene: String
    let showsWindow: Bool
    let activatesApplication: Bool
}

/// Whether the user can see `window` now: an update restart reopens
/// Preferences (in front) only then. `isVisible` alone also counts a window
/// left behind other apps or on another Space, so every later update kept
/// bringing back a Preferences window the user had long stopped looking at.
func isOnScreen(_ window: NSWindow) -> Bool {
    window.isVisible && window.isOnActiveSpace && window.occlusionState.contains(.visible)
}

func startupDecision(options: Options) -> StartupDecision {
    let hiddenLive = options.live && options.scene == "idle"
    return StartupDecision(scene: options.live ? "live" : options.scene,
        showsWindow: options.scene != "idle", activatesApplication: !hiddenLive)
}

func captureShortcutSignature(_ settings: [String: Any]) -> [String] {
    let recording = settings["recording"] as? [String: Any] ?? [:]
    return [settings.string("new_capture_shortcut"), settings.string("region_shortcut"), settings.string("window_shortcut"),
        settings.string("display_shortcut"), recording.string("video_shortcut"),
        recording.string("window_shortcut"), recording.string("display_shortcut")]
}

/// A capture or recording in flight keeps shortcuts enabled so the shared
/// routes deliver every chord to the host, which routes it like shipping
/// (`captures_app::capture_error::busy_route`).
func captureShortcutsEnabled(captureBusy: Bool, selectorGeneration: UInt64? = nil,
                             recordingControlsHidden: Bool = false,
                             captureRoutes: Bool = false) -> Bool {
    !captureBusy || selectorGeneration != nil || recordingControlsHidden || captureRoutes
}

func captureShortcutsSuspended(preferencesFocused: Bool, recordingShortcut: Bool) -> Bool {
    preferencesFocused && recordingShortcut
}

func preferencesWindowFocused(visible: Bool, key: Bool, attachedSheetKey: Bool) -> Bool {
    visible && (key || attachedSheetKey)
}

func stillCaptureKind(for shortcut: CaptureShortcut) -> StillCaptureKind? {
    switch shortcut {
    case .newCapture, .recordRegion, .recordWindow, .recordDisplay: return nil
    case .region: return .region
    case .window: return .window
    case .display: return .display
    }
}

/// Where a still capture from the tray or a shortcut starts.
enum StillCaptureRoute: Equatable {
    case capture(StillCaptureKind)
    /// The capture menu in Screenshot mode on this target.
    case menu(UnifiedCaptureTarget)
    /// The same screenshot beside the running or paused recording.
    case recordingScreenshot(StillCaptureKind)
    /// Refused silently, like shipping's `CaptureInProgress`.
    case ignore
}

/// Where the display shortcut and tray "Screenshot Display" go for the
/// recording's state (`captures_app::capture_error::display_route`). Region
/// and window follow the same recording states
/// (`captures_app::capture_error::screenshot_route`).
enum DisplayCaptureRoute: String, Equatable {
    case captureMenu = "capture_menu"
    case captureDisplay = "capture_display"
    case ignore

    /// `recordingState` is the shipping recording state name ("recording",
    /// "paused", "countdown", "finalizing", "failed"), or nil without a session.
    init(recordingState: String?, transport: SettingsTransport = SettingsBridge()) throws {
        var request: [String: Any] = ["operation": "display_capture_route"]
        if let recordingState { request["recording"] = recordingState }
        let response = try transport.request(request)
        guard let raw = response["route"] as? String, let route = DisplayCaptureRoute(rawValue: raw)
        else { throw SettingsStoreError.invalidResponse }
        self = route
    }
}

/// Shipping display shortcut and tray "Screenshot Display" open the capture
/// menu on Full screen with its display picker; region and window open their
/// selector. A running or paused recording takes the same screenshot beside
/// it instead (`start_capture_inner`); a take that is counting down or
/// finalizing refuses it silently.
func stillCaptureRoute(for kind: StillCaptureKind, displayRoute: DisplayCaptureRoute) -> StillCaptureRoute {
    switch displayRoute {
    case .captureMenu: return kind == .display ? .menu(.display) : .capture(kind)
    case .captureDisplay: return .recordingScreenshot(kind)
    case .ignore: return .ignore
    }
}

/// Where New Capture goes (`captures_app::capture_error::new_capture_route`).
enum NewCaptureRoute: Equatable {
    case captureMenu
    /// Show the take's hidden controls and nothing else.
    case restoreControls
    /// Shipping reports the busy recording session in the capture error dialog.
    case inProgress(message: String)

    /// `recordingState` is the shipping recording state name, or nil without
    /// a session.
    init(recordingState: String?, controlsHidden: Bool,
         transport: SettingsTransport = SettingsBridge()) throws {
        var request: [String: Any] = ["operation": "new_capture_route", "controls_hidden": controlsHidden]
        if let recordingState { request["recording"] = recordingState }
        let response = try transport.request(request)
        switch response["route"] as? String {
        case "capture_menu": self = .captureMenu
        case "restore_controls": self = .restoreControls
        case "in_progress":
            guard let message = response["message"] as? String else {
                throw SettingsStoreError.invalidResponse
            }
            self = .inProgress(message: message)
        default: throw SettingsStoreError.invalidResponse
        }
    }
}

/// A capture shortcut or tray item.
enum CaptureAction: Equatable {
    case newCapture
    case screenshot(StillCaptureKind)
    case record(UnifiedCaptureTarget)
}

/// What is open or in flight when a capture action arrives
/// (`captures_app::capture_error::Activity`).
enum CaptureActivity: Equatable {
    case idle
    /// A region or window selector is on screen.
    case selector
    /// The capture menu is on screen, on this target in Screenshot mode, or
    /// on nil in Record mode.
    case menu(screenshotTarget: UnifiedCaptureTarget?)
    /// A screenshot is preparing, counting down or capturing.
    case busy
}

/// Where a capture action goes while a capture is open or in flight
/// (`captures_app::capture_error::busy_route`).
enum BusyCaptureRoute: Equatable {
    /// Nothing is open: the idle routes decide.
    case idle
    case restoreControls
    case inProgress(message: String)
    case ignore
    /// Freeze the open UI into a new region or window selector.
    case recaptureSelector(StillCaptureKind)
    /// Beside a running take: capture the display at once with the selector in it.
    case recaptureDisplay
    /// Freeze the open UI into the capture menu.
    case recaptureMenu(record: Bool, target: UnifiedCaptureTarget)
    /// Switch the open menu in place.
    case switchMenu(record: Bool, target: UnifiedCaptureTarget)

    init(action: CaptureAction, activity: CaptureActivity, recordingState: String?,
         controlsOnScreen: Bool, transport: SettingsTransport = SettingsBridge()) throws {
        var request: [String: Any] = ["operation": "busy_capture_route",
                                      "controls_on_screen": controlsOnScreen]
        switch action {
        case .newCapture:
            request["action"] = "new_capture"
        case .screenshot(let kind):
            request["action"] = "screenshot"
            switch kind {
            case .region: request["target"] = "region"
            case .window: request["target"] = "window"
            case .display: request["target"] = "display"
            }
        case .record(let target):
            request["action"] = "record"
            request["target"] = target.rawValue
        }
        switch activity {
        case .idle: request["activity"] = "idle"
        case .selector: request["activity"] = "selector"
        case .busy: request["activity"] = "busy"
        case .menu(let target):
            request["activity"] = "menu"
            if let target { request["menu_target"] = target.rawValue }
        }
        if let recordingState { request["recording"] = recordingState }
        let response = try transport.request(request)
        let target = (response["target"] as? String).flatMap(UnifiedCaptureTarget.init(rawValue:))
        let record = response["record"] as? Bool
        switch response["route"] as? String {
        case "idle": self = .idle
        case "restore_controls": self = .restoreControls
        case "ignore": self = .ignore
        case "recapture_display": self = .recaptureDisplay
        case "in_progress":
            guard let message = response["message"] as? String else {
                throw SettingsStoreError.invalidResponse
            }
            self = .inProgress(message: message)
        case "recapture_selector":
            switch target {
            case .region?: self = .recaptureSelector(.region)
            case .window?: self = .recaptureSelector(.window)
            default: throw SettingsStoreError.invalidResponse
            }
        case "recapture_menu":
            guard let target, let record else { throw SettingsStoreError.invalidResponse }
            self = .recaptureMenu(record: record, target: target)
        case "switch_menu":
            guard let target, let record else { throw SettingsStoreError.invalidResponse }
            self = .switchMenu(record: record, target: target)
        default: throw SettingsStoreError.invalidResponse
        }
    }
}

/// What the host does after the live controller routed a capture action.
enum BusyCaptureOutcome: Equatable {
    /// Nothing is open: start it the idle way.
    case idle
    /// Recaptured, switched, restored or refused silently.
    case handled
    /// Show the shipping "Captures" error dialog with this message.
    case inProgress(message: String)
}

/// The brand's monochrome capture mark (the shared `capture` icon: viewfinder
/// brackets, lens ring and filled shutter dot) as the menu bar template. The
/// app icon has no single-color mark to lift out at 22 pt since the FunSaver
/// Shutter refresh, so the menu bar draws the mark the rest of the UI uses.
func statusItemTemplate() -> NSImage? {
    guard !ShippingIcons.polylines("capture").isEmpty else { return nil }
    let template = NSImage(size: NSSize(width: 22, height: 22), flipped: true) { rect in
        NSColor.black.set()
        ShippingIcons.stroke("capture", in: rect)
        return true
    }
    template.isTemplate = true
    template.accessibilityDescription = statusItemName
    return template
}

/// Side-by-side test installs (`--side-by-side`) stay distinguishable from
/// the installed Captures in the menu bar, like Win32/GTK `TRAY_NAME`.
let statusItemName = Bundle.main.bundleIdentifier == "io.github.joswayski.captures.nativetest"
    ? "Captures Native Test" : "Captures"

func configureStatusItemButton(_ button: NSStatusBarButton) {
    if let image = statusItemTemplate() {
        button.image = image
    } else {
        button.title = "C"
    }
    button.setAccessibilityLabel(statusItemName)
}

/// `.terminateLater` runs a nested modal loop. Invoke Quit from the run loop,
/// not a GCD main-queue callout, so that loop can drain main-queue worker replies.
func requestApplicationTermination(terminate: @escaping () -> Void = { NSApp.terminate(nil) }) {
    RunLoop.main.perform(inModes: [.default], block: terminate)
}

/// Logout, restart and shutdown quit apps with a reason on the quit event;
/// the user's own Quit (menu, Dock, Command-Q) has none.
func systemIsEndingSession() -> Bool {
    guard let reason = NSAppleEventManager.shared().currentAppleEvent?
        .attributeDescriptor(forKeyword: AEKeyword(kAEQuitReason))?.typeCodeValue
    else { return false }
    return [kAELogOut, kAEReallyLogOut, kAEShowRestartDialog, kAERestart, kAEShowShutdownDialog, kAEShutDown]
        .map { OSType($0) }.contains(reason)
}

func performTermination(flushPreferences: () -> Void, cancelCapture: () -> Void,
                        closeShortcuts: () -> Void, closePreviews: () -> Void,
                        drainActions: () -> Void,
                        removeExerciseDirectory: () -> Void) {
    flushPreferences()
    cancelCapture()
    closeShortcuts()
    closePreviews()
    drainActions()
    removeExerciseDirectory()
}

final class Workbench: NSObject, NSApplicationDelegate, NSTableViewDataSource, NSTableViewDelegate {
    let options: Options
    private var nativeInstance: NativeInstance?
    private let crashDiagnostics: CrashDiagnostics?
    private var instanceWakeObserver: NSObjectProtocol?
    private var window: NSWindow!
    private var content: Surface!
    private var preview: PreviewView?
    private var table: NSTableView?
    private var preferencesController: PreferencesController?
    private var feedbackController: FeedbackController?
    private var sharingController: SharingController?
    private var liveController: LiveCaptureController?
    private var pendingOpenImages: [String] = []
    private var miniPreviews: MiniPreviewController?
    private var miniPreviewActions: MiniPreviewActions?
    private var rootWindowCloseHandler: RootWindowCloseHandler?
    private var historyWindowRecycle: DispatchWorkItem?
    /// Preferences and setup open in their own windows beside History.
    private let appWindows = AppWindows()
    private var statusItem: NSStatusItem?
    private var statusActions: LiveStatusActions?
    private var startupNotice: StartupNoticeController?
    private var captureShortcuts: NativeCaptureShortcuts?
    private var shortcutWakeObserver: NSObjectProtocol?
    private var shortcutFocusObservers: [NSObjectProtocol] = []
    private var shortcutSignature: [String]?
    private var shortcutConflicts = ShortcutConflicts(rows: [], tooltip: "")
    private var shortcutEnabled: Bool?
    private var shortcutSelectorGeneration: UInt64?
    private var captureBusy = false
    private var terminating = false
    private var terminationPending = false
    private var shutdownUpdateIntent: [String: Any]?
    private var installUpdateRequested = false {
        didSet { refreshStatusMenu(); options.nativeUpdateChecks?.setInstalling(installUpdateRequested) }
    }
    private var statusMenuSignature: [String]?
    private var updateHealth: UpdateHealthCoordinator?
    private var onboardingReady = false
    private var onboardingWasPresented = false
    private var onboardingController: OnboardingController?
    private var onboardingView: OnboardingView?
    private var permissionController: OnboardingController?
    private var permissionSheet: NSWindow?
    private var liveContent: Surface?
    private var liveStyleRevision = 0
    private var renderedLiveStyleRevision = -1
    private var regionSelector: RegionSelectionView?
    private var windowSelector: WindowSelectionView?
    private var updateNotice: UpdateNoticeController?
    /// Preferences' Hide update pop-ups: new versions never open the notice
    /// on their own; the menu bar item and Preferences still show them.
    private var hideUpdateNotices = false
    private var updateNoticeSettings: SettingsStore?
    private var scene: String
    private var appearance: String
    private var theme: String
    private var customTheme: [String: Any] = [:]
    private var paused = false
    private var historyCount: Int
    private lazy var resolvedTokens = makeTokens()
    private var exerciseDirectory: URL?
    private var tokens: Tokens { resolvedTokens }
    private func makeTokens() -> Tokens {
        let mode = appearance == "system"
            ? (NSApp.effectiveAppearance.bestMatch(from: [.darkAqua, .aqua]) == .darkAqua ? "dark" : "light")
            : appearance
        let base = Tokens.variants["\(mode)-\(theme)"] ?? Tokens.variants["\(mode)-mustard"]!
        return theme == "custom" ? base.applyingCustomTheme(customTheme, light: mode == "light") : base
    }

    init(options: Options, nativeInstance: NativeInstance? = nil, crashDiagnostics: CrashDiagnostics? = nil) {
        self.options = options
        self.nativeInstance = nativeInstance
        self.crashDiagnostics = crashDiagnostics
        pendingOpenImages = options.openMedia
        scene = startupDecision(options: options).scene
        appearance = options.appearance
        theme = options.theme
        historyCount = options.historyCount
        super.init()
        options.nativeUpdateChecks?.didChange = { [weak self] in
            self?.preferencesController?.refreshUpdateChecks()
            self?.refreshLiveUpdateNotice()
            self?.refreshStatusMenu()
        }
        options.nativeUpdateChecks?.requestInstallation = { [weak self] in
            guard let self, (self.options.previewChannel || self.options.nativeUpdateInstallSession != nil),
                  !self.terminationPending, !self.terminating, !self.installUpdateRequested
            else { return false }
            let windows = self.liveController?.snapshotUpdateWindows() ?? []
            do {
                try self.liveController?.validateUpdateRestart([
                    "preview_artifact_ids": self.miniPreviews?.restartArtifactIDs ?? [],
                    "capture_windows": self.liveController?.resolveUpdateWindows(windows) ?? windows,
                ])
            } catch {
                self.presentHostError(title: "Couldn’t Restart Captures", message: error.localizedDescription)
                return false
            }
            self.installUpdateRequested = true
            requestApplicationTermination()
            return true
        }
        if options.previewChannel {
            // Read Hide update pop-ups before the first check can raise a notice.
            let start: ([String: Any]) -> Void = { [weak self] settings in
                self?.hideUpdateNotices = settings.bool("hide_update_notices")
                self?.options.nativeUpdateChecks?.startPreviewChecks()
            }
            if let store = try? SettingsStore(path: options.settingsFile) {
                store.load { result in
                    if case .success(let settings) = result { start(settings) } else { start([:]) }
                }
            } else { start([:]) }
        }
        if let file = options.nativeUpdateReadyFile, let token = options.nativeUpdateReadyToken,
           let acknowledgement = try? UpdateHealthAcknowledgement(file: file, token: token) {
            updateHealth = UpdateHealthCoordinator(acknowledgement: acknowledgement) {
                let tools = try NativeMediaTools.packaged()
                try tools.verify()
            }
        }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        if let failure = BackgroundCursor.enable() {
            FileHandle.standardError.write(Data("Captures pointer cursors: \(failure)\n".utf8))
        }
        if nativeInstance != nil {
            instanceWakeObserver = NotificationCenter.default.addObserver(
                forName: NativeInstance.wakeNotification, object: nil, queue: .main
            ) { [weak self] _ in self?.drainInstanceRequests() }
        }
        AppMainMenu(appName: options.live ? "Captures" : "Captures Native Workbench",
                    quitTitle: options.live ? "Quit Captures" : "Quit Captures Native Workbench",
                    actions: AppMainMenuActions(target: self, quit: #selector(quitApplication),
                                                find: #selector(showFind), findNext: #selector(findNext),
                                                findPrevious: #selector(findPrevious)))
            .install(in: NSApp)
        if options.live {
            // The shipping Capture History window; Preferences and setup open
            // in their own windows (`AppWindows`).
            window = AppWindows.makeWindow(.history)
        } else {
            window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 1000, height: 720),
                styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
            window.title = "Captures Native — development fixtures"
            window.isReleasedWhenClosed = false
            window.center()
        }
        let miniPreviews = MiniPreviewController(tokens: tokens)
        let miniPreviewActions = MiniPreviewActions(settingsPath: options.settingsFile)
        miniPreviewActions.bind(previews: miniPreviews)
        miniPreviews.copyArtifact = { [weak miniPreviewActions] artifact in miniPreviewActions?.copy(artifact) }
        miniPreviews.saveArtifact = { [weak miniPreviewActions] artifact in miniPreviewActions?.save(artifact) }
        miniPreviews.openArtifact = { [weak self] artifact in self?.openPreview(artifact) }
        miniPreviews.trashArtifact = { [weak miniPreviewActions] artifact in miniPreviewActions?.trash(artifact) }
        miniPreviews.prepareDrag = { [weak miniPreviewActions] artifact, completion in
            miniPreviewActions?.prepareDrag(artifact, completion: completion)
        }
        self.miniPreviews = miniPreviews
        self.miniPreviewActions = miniPreviewActions
        let rootWindowCloseHandler = RootWindowCloseHandler(rootWindow: window,
            closePreviews: { [weak miniPreviews] in miniPreviews?.close() },
            terminate: { requestApplicationTermination() }, hidesRootWindow: options.live)
        rootWindowCloseHandler.rootWindowHidden = { [weak self] in
            self?.liveController?.releaseHistoryResources()
            self?.scheduleHistoryWindowRecycle()
        }
        rootWindowCloseHandler.rootWindowShown = { [weak self] in
            self?.liveController?.historyDidShow()
        }
        self.rootWindowCloseHandler = rootWindowCloseHandler
        window.delegate = rootWindowCloseHandler
        if options.live {
            appWindows.adopt(window, as: .history)
            appWindows.shouldClose = { [weak self] kind in
                // Unfinished setup stays open; the menu bar item reopens the rest.
                kind != .setup || self?.onboardingReady == true
            }
            appWindows.didClose = { [weak self] kind in self?.appWindowClosed(kind) }
        }
        if options.live { scene = "onboarding" }
        render()
        if options.live {
            installStatusItem()
            startOnboarding()
        }
        let startup = startupDecision(options: options)
        if !options.live, startup.showsWindow { window.makeKeyAndOrderFront(nil) }
        if !options.live, startup.activatesApplication { NSApp.activate(ignoringOtherApps: true) }
        var ready: [String: Any] = ["event": "ready", "scene": scene, "window": window.windowNumber,
            "scale": window.backingScaleFactor, "appearance": appearance, "theme": theme,
            "referenceChips": options.referenceChips]
        // The synthetic workbench table's row count; the live app reads real History.
        if !options.live { ready["historyCount"] = historyCount }
        Metrics.write(ready)
        DistributedNotificationCenter.default().addObserver(self, selector: #selector(systemAppearanceChanged),
            name: NSNotification.Name("AppleInterfaceThemeChangedNotification"), object: nil)
        if let path = options.screenshot {
            DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self] in self?.captureWindow(to: path) }
        }
        if options.exercise {
            for cycle in 0..<6 {
                DispatchQueue.main.asyncAfter(deadline: .now() + 2 + Double(cycle) * 4) { [weak self] in
                    self?.exercise(cycle)
                }
            }
        }
        if let seconds = options.quitAfter {
            DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { requestApplicationTermination() }
        }
        // Also drain once after the workspace is ready. A worker wake posted
        // before the observer existed therefore cannot strand startup traffic.
        drainInstanceRequests()
        // Diagnostics exist only for an elected live primary. Offer retained
        // evidence after the workspace is initialized, never in fixtures or a
        // forwarded secondary.
        if options.live, options.scene != "idle", crashDiagnostics?.preview != nil {
            DispatchQueue.main.async { [weak self] in self?.showFeedback() }
        }
    }

    func application(_ sender: NSApplication, openFiles filenames: [String]) {
        guard options.live else {
            let message = "Opening external media requires --live; fixture mode cannot open files."
            if window != nil { presentHostError(title: "Media Open Unavailable", message: message) }
            else { FileHandle.standardError.write(Data("\(message)\n".utf8)) }
            sender.reply(toOpenOrPrint: .failure)
            return
        }
        pendingOpenImages.append(contentsOf: filenames)
        drainOpenImages()
        sender.reply(toOpenOrPrint: .success)
    }

    private func drainOpenImages() {
        guard options.live, onboardingReady, permissionSheet == nil, !pendingOpenImages.isEmpty else { return }
        if scene != "live" { scene = "live"; render() }
        guard let liveController else { return }
        liveController.openImages(pendingOpenImages)
        pendingOpenImages.removeAll()
    }

    private func drainInstanceRequests() {
        guard let nativeInstance else { return }
        do {
            for _ in 0..<32 {
                guard let paths = try nativeInstance.nextRequest() else { break }
                if paths.isEmpty {
                    _ = applicationShouldHandleReopen(NSApp,
                        hasVisibleWindows: NSApp.windows.contains(where: \.isVisible))
                    Metrics.write(["event": "instance-relaunch"])
                } else {
                    pendingOpenImages.append(contentsOf: paths)
                    drainOpenImages()
                }
            }
        } catch {
            presentHostError(title: "Couldn’t Open Captures", message: error.localizedDescription)
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { !options.live }
    func applicationDidBecomeActive(_ notification: Notification) {
        if let permissionController, !permissionController.busy { permissionController.check() }
        // Re-checks access, and restarts after a long enough visit to System
        // Settings like the shipping setup window.
        guard scene == "onboarding" else { return }
        onboardingController?.becameActive()
    }
    func applicationDidResignActive(_ notification: Notification) {
        guard scene == "onboarding" else { return }
        onboardingController?.resignedActive()
    }

    /// The restart intent's `preferences_stacking` and `capture_stacking`:
    /// each reopens where it sat, not in front of what the user moved on to.
    private func updateWindowStacking() -> [String: Any] {
        var ours = liveController?.updateEditorWindows() ?? [:]
        if let preferences = appWindows.window(.preferences), isOnScreen(preferences) {
            ours[UpdateReopen.preferences] = preferences
        }
        let found = WindowStacking.record(Set(ours.values.map(\.windowNumber)))
        var result: [String: Any] = [:]
        // And where each sits on screen, to reopen there at the same size.
        let frames = ours.compactMapValues(UpdateReopen.frame)
        if !frames.isEmpty { result[UpdateReopen.framesKey] = frames }
        if let preferences = ours.removeValue(forKey: UpdateReopen.preferences),
           let stacking = found[preferences.windowNumber] {
            result[WindowStacking.preferencesKey] = stacking.json
        }
        let captures = ours.compactMapValues { found[$0.windowNumber]?.json }
        if !captures.isEmpty { result[WindowStacking.captureKey] = captures }
        return result
    }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        guard !terminationPending else { return .terminateLater }
        terminationPending = true
        terminating = true
        // Read while AppKit still handles the quit event.
        let endingSession = systemIsEndingSession()
        // Preparation closes editor session state. Preserve open owner IDs first.
        let updateWindows = liveController?.snapshotUpdateWindows() ?? []
        // Where Preferences and each editor sit now among the user's windows,
        // before preparation closes anything.
        let stacking = updateWindowStacking()
        // Reply only after returning .terminateLater, even with no live editor.
        // The main queue must keep running to submit Save queued during Copy.
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            let finished: (Bool) -> Void = { [weak self] accepted in
                guard let self, self.terminationPending else { return }
                var restart: [String: Any] = [
                    "restore_preferences": self.appWindows.window(.preferences).map(isOnScreen) == true,
                    "preview_artifact_ids": self.miniPreviews?.restartArtifactIDs ?? [],
                    "capture_windows": self.liveController?.resolveUpdateWindows(updateWindows) ?? updateWindows,
                ]
                restart.merge(stacking) { current, _ in current }
                guard accepted else {
                    let installing = self.installUpdateRequested
                    self.installUpdateRequested = false
                    self.terminating = false; self.terminationPending = false
                    if installing { self.liveController?.restoreUpdateSession(restart) }
                    sender.reply(toApplicationShouldTerminate: false); return
                }
                if self.installUpdateRequested {
                    do { try self.liveController?.validateUpdateRestart(restart) }
                    catch {
                        self.installUpdateRequested = false
                        self.terminating = false; self.terminationPending = false
                        self.liveController?.restoreUpdateSession(restart)
                        sender.reply(toApplicationShouldTerminate: false)
                        self.presentHostError(title: "Couldn’t Restart Captures", message: error.localizedDescription)
                        return
                    }
                }
                if var intent = self.options.nativeUpdateShutdownIntent,
                   let status = self.options.nativeUpdateChecks?.stagedShutdownStatus() {
                    intent["status"] = status
                    intent["restart"] = restart
                    if self.installUpdateRequested, let session = self.options.nativeUpdateInstallSession {
                        intent["install_session"] = session
                    }
                    self.shutdownUpdateIntent = intent
                }
                if self.installUpdateRequested && self.options.previewChannel {
                    do { try self.options.nativeUpdateChecks?.launchPreviewInstall(
                        restart: restart) }
                    catch {
                        self.shutdownUpdateIntent = nil
                        self.installUpdateRequested = false
                        self.terminating = false; self.terminationPending = false
                        self.liveController?.restoreUpdateSession(restart)
                        sender.reply(toApplicationShouldTerminate: false)
                        self.presentHostError(title: "Couldn’t Restart Captures", message: error.localizedDescription)
                        return
                    }
                }
                if self.installUpdateRequested && !self.options.previewChannel && self.shutdownUpdateIntent == nil {
                    self.installUpdateRequested = false
                    self.terminating = false; self.terminationPending = false
                    self.liveController?.restoreUpdateSession(restart)
                    sender.reply(toApplicationShouldTerminate: false)
                    self.presentHostError(title: "Couldn’t Restart Captures", message: "The verified update is no longer available. Check again before requesting installation.")
                    return
                }
                let quit = { [self] in
                    // The user's Quit installs a downloaded update after
                    // Captures exits; logout, restart and shutdown only quit,
                    // so the system never cuts a replacement short.
                    if self.options.previewChannel && !self.installUpdateRequested && !endingSession {
                        self.options.nativeUpdateChecks?.installOnQuit()
                    }
                    // A vetoed Quit must leave startup monitoring usable. Once
                    // accepted, cancel before AppKit exits (run() need not return).
                    self.updateHealth?.cancel()
                    StartupRecovery.finish()
                    self.nativeInstance?.stopAccepting()
                    var remaining = 2
                    let drained = { [weak self] in
                        remaining -= 1
                        guard remaining == 0 else { return }
                        guard let self else { return }
                        self.finishTermination(); self.terminationPending = false
                        sender.reply(toApplicationShouldTerminate: true)
                    }
                    if let sharing = self.sharingController { sharing.model.shutdown(completion: drained) }
                    else { drained() }
                    if let checks = self.options.nativeUpdateChecks { checks.shutdown(completion: drained) }
                    else { drained() }
                }
                // The notice counts "Restarting in 3…" down and fades, as on
                // Windows and Linux, before Captures quits. The helper waits
                // up to two minutes for the package lock, well past the hold.
                let hold = self.installUpdateRequested
                    ? self.updateNotice?.restartExitEnd?.timeIntervalSinceNow ?? 0 : 0
                if hold > 0 { DispatchQueue.main.asyncAfter(deadline: .now() + hold, execute: quit) }
                else { quit() }
            }
            if let liveController = self.liveController {
                liveController.prepareEditorForTermination(completion: finished)
            } else { finished(true) }
        }
        return .terminateLater
    }

    private func finishTermination() {
        nativeInstance?.stopAccepting()
        onboardingController?.flush()
        permissionController?.flush()
        performTermination(flushPreferences: { [weak self] in self?.preferencesController?.flush() },
            cancelCapture: { [weak self] in self?.liveController?.finishCapture() },
            closeShortcuts: { [weak self] in self?.closeCaptureShortcuts() },
            closePreviews: { [weak self] in self?.miniPreviews?.close() },
            drainActions: {
                LiveCaptureController.flush(includeThumbnails: self.installUpdateRequested)
                if self.installUpdateRequested { FeedbackBridge.flush() }
            },
            removeExerciseDirectory: { [weak self] in
                if let directory = self?.exerciseDirectory {
                    try? FileManager.default.removeItem(at: directory)
                }
            })
        if let intent = shutdownUpdateIntent {
            shutdownUpdateIntent = nil
            do { try updateShutdownIntent(intent) }
            catch {
                // Normal Quit still finishes. A failed record cannot authorize
                // helper handoff, and must not be replaced by guessed intent.
                fputs("Development shutdown intent was not published: \(error.localizedDescription)\n", stderr)
            }
        }
        do { try crashDiagnostics?.markClean() }
        catch { presentHostError(title: "Diagnostics Couldn’t Close", message: "Your captures are safe, but Captures couldn’t clear the crash report.") }
        if let instanceWakeObserver {
            NotificationCenter.default.removeObserver(instanceWakeObserver)
            self.instanceWakeObserver = nil
        }
        nativeInstance?.close()
        nativeInstance = nil
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        guard options.live else { return true }
        // Shipping `focus_primary_app_window`.
        if onboardingReady, liveController?.showRecordingControls() == true { return true }
        let reopenEditor = liveController?.visibleEditorWindow
        switch appReactivation(onboardingComplete: onboardingReady, restoreRecordingControls: false,
                               visible: appWindows.visibleKinds, editorVisible: reopenEditor != nil) {
        case .showSetup, .focus(.setup):
            showOnboarding()
        case .focusEditor:
            if let reopenEditor {
                if reopenEditor.isMiniaturized { reopenEditor.deminiaturize(nil) }
                reopenEditor.makeKeyAndOrderFront(nil)
                NSApp.activate(ignoringOtherApps: true)
            }
        case .focus(.history):
            showHistory()
        case .focus(.preferences), .showPreferences:
            showPreferences()
        case .restoreRecordingControls:
            _ = liveController?.showRecordingControls()
        }
        return true
    }

    @objc private func quitApplication() { requestApplicationTermination() }

    @objc private func showFind() {
        if scene == "preferences" || appWindows.window(.preferences)?.isKeyWindow == true {
            preferencesController?.showFind()
        }
    }
    @objc private func findNext() { preferencesController?.stepFind(1) }
    @objc private func findPrevious() { preferencesController?.stepFind(-1) }
    @objc private func systemAppearanceChanged() {
        guard appearance == "system" else { return }
        resolvedTokens = makeTokens()
        if scene == "onboarding" { render(); return }
        preferencesController?.restyle()
        feedbackController?.restyle(tokens)
        sharingController?.restyle(tokens)
        updateNotice?.restyle(tokens)
        miniPreviews?.restyle(tokens)
        liveController?.restyleEditors(tokens)
        renderPermissionSheet()
        liveStyleRevision += 1
        rebuildRenderedLiveWorkspaceIfNeeded()
    }

    /// The setup permission cards over Capture History. Shipping has no
    /// standalone entry: a denied capture opens it when the Restart & Retry
    /// dialog cannot be offered. Returns whether the sheet opened.
    @discardableResult private func showPermissions() -> Bool {
        guard onboardingReady, !terminating, !captureBusy, window.attachedSheet == nil else { return false }
        do {
            // Use a separate controller: a completed profile must not run the
            // first-run completion/restart callbacks when checking revoked access.
            preferencesController?.flush()
            permissionController = OnboardingController(store: try SettingsStore(path: options.settingsFile))
            let sheet = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 700, height: 620),
                styleMask: [.titled], backing: .buffered, defer: false)
            sheet.title = "Capture permissions"
            sheet.isReleasedWhenClosed = false
            permissionSheet = sheet
            refreshLiveUpdateNotice()
            renderPermissionSheet()
            liveController?.setPermissionsVisible(true)
            // The permissions sheet sits over Capture History.
            if !window.isVisible || window.isMiniaturized { showHistory() }
            window.beginSheet(sheet)
            permissionController?.check()
            return true
        } catch {
            presentHostError(title: "Permissions Unavailable", message: error.localizedDescription)
            return false
        }
    }

    private func renderPermissionSheet() {
        guard let permissionSheet, let permissionController else { return }
        permissionSheet.appearance = NSAppearance(named: tokens.color("text").brightnessComponent > 0.5 ? .darkAqua : .aqua)
        permissionSheet.contentView = OnboardingView(frame: NSRect(x: 0, y: 0, width: 700, height: 620),
            tokens: tokens, controller: permissionController, done: { [weak self] in self?.closePermissions() })
    }

    private func closePermissions() {
        guard let sheet = permissionSheet, permissionController?.busy == false else { return }
        window.endSheet(sheet)
        sheet.orderOut(nil)
        permissionSheet = nil
        permissionController = nil
        liveController?.setPermissionsVisible(false)
        refreshLiveUpdateNotice()
        drainOpenImages()
    }

    private func startOnboarding() {
        do {
            let store = try SettingsStore(path: options.settingsFile)
            let controller = OnboardingController(store: store)
            controller.completed = { [weak self] in self?.finishOnboarding() }
            controller.requiresAttention = { [weak self] in
                guard let self, !self.onboardingWasPresented else { return }
                self.showOnboarding()
            }
            onboardingController = controller
            scene = "onboarding"
            render()
            store.load { [weak self, weak controller] result in
                guard let self, let controller else { return }
                if case .success(let settings) = result {
                    if !self.options.appearanceOverride { self.appearance = settings.string("appearance", "system") }
                    if !self.options.themeOverride { self.theme = settings.string("theme", "mustard") }
                    self.customTheme = settings["custom_theme"] as? [String: Any] ?? [:]
                    self.resolvedTokens = self.makeTokens()
                    // Mini previews outlive renders; they start before settings load.
                    self.miniPreviews?.restyle(self.tokens)
                    self.render()
                    // The menu bar item and first render are done. Setup opens
                    // only when access needs attention, and most launches never
                    // show it, so readiness must not wait for that window.
                    if let health = self.updateHealth {
                        if let setup = self.appWindows.window(.setup) {
                            setup.contentView?.layoutSubtreeIfNeeded()
                            setup.displayIfNeeded()
                        }
                        health.workspaceDidRender()
                    }
                    self.updateHealth?.settingsDidLoad()
                }
                controller.check()
            }
        } catch {
            showOnboarding()
            presentHostError(title: "Setup Unavailable", message: error.localizedDescription)
        }
    }

    private func showOnboarding() {
        guard options.live else { return }
        onboardingWasPresented = true
        scene = "onboarding"
        render()
        appWindows.show(.setup)
    }

    private func finishOnboarding() {
        guard !onboardingReady else { return }
        onboardingReady = true
        scene = "live"
        render()
        installCaptureShortcuts()
        // Shipping skips the interactive launch when a Screen Recording
        // relaunch scheduled a capture, then runs that capture.
        let retry = takeScheduledCaptureRetry()
        let startup = startupDecision(options: options)
        if retry == nil, options.live, options.screenshot == nil,
           let trigger = startupNoticeTrigger(setupWasPresented: onboardingWasPresented,
               hiddenLaunch: !startup.showsWindow, openingMedia: !pendingOpenImages.isEmpty) {
            showStartupNotice(trigger)
        }
        // Shipping hides the setup window when setup completes and shows only
        // the launch notice. A visible launch of a finished profile opens
        // Preferences (`interactive_launch_action`); opening files shows only
        // their editors, and a scheduled Restart & Retry capture runs without
        // showing either.
        appWindows.close(.setup)
        window.orderOut(nil)
        liveController?.releaseHistoryResources()
        let launchAction = interactiveLaunch(onboardingComplete: true,
                                             launchedQuietly: !startup.showsWindow,
                                             openingFiles: !pendingOpenImages.isEmpty,
                                             restorePreferences: options.nativeUpdateRestorePreferences)
        // An update restart reopens Preferences and editors where they sat
        // among the user's windows, as on Windows.
        let reopen = options.nativeUpdateRestart.map(UpdateReopen.init)
        if retry == nil, !onboardingWasPresented,
           launchAction == .preferences || launchAction == .startupNoticeAndPreferences {
            if let reopen, options.nativeUpdateRestorePreferences {
                showPreferences(reopen: reopen)
            } else {
                showPreferences()
                NSApp.activate(ignoringOtherApps: true)
            }
        }
        drainOpenImages()
        if let restart = options.nativeUpdateRestart {
            liveController?.updateReopen = reopen
            liveController?.restoreUpdateSession(restart)
        }
        if let retry { liveController?.retryCaptureAfterRestart(retry) }
    }

    private func takeScheduledCaptureRetry() -> StillCaptureKind? {
        guard options.live else { return nil }
        do {
            return try CapturePermissionRecovery(settingsPath: options.settingsFile).takePendingCapture()
        } catch {
            Metrics.write(["event": "permission-retry-error", "detail": error.localizedDescription])
            return nil
        }
    }

    /// Shipping `report_capture_error` on macOS: a denied capture offers
    /// "Restart & Retry" when access was requested this launch, otherwise
    /// "Reset, Restart & Retry". Without a prompt it opens the permission
    /// cards. Returns false to fall back to the plain error.
    private func offerScreenPermissionRecovery(kind: StillCaptureKind, message: String) -> Bool {
        guard options.live, !terminating,
              let recovery = try? CapturePermissionRecovery(settingsPath: options.settingsFile),
              recovery.isPermissionDenied(message) else { return false }
        guard let prompt = try? recovery.prompt() else { return showPermissions() }
        guard window.attachedSheet == nil else {
            Metrics.write(["event": "permission-recovery", "detail": "sheet busy"])
            return true
        }
        let alert = NSAlert()
        alert.alertStyle = prompt.critical ? .critical : .informational
        alert.messageText = prompt.title
        alert.informativeText = prompt.message
        alert.addButton(withTitle: prompt.confirm)
        alert.addButton(withTitle: prompt.cancel)
        if !window.isVisible {
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
        Metrics.write(["event": "permission-recovery", "recovery": prompt.recovery.rawValue])
        alert.beginSheetModal(for: window) { [weak self] response in
            guard response == .alertFirstButtonReturn else { return }
            self?.restartAndRetryCapture(kind, reset: prompt.recovery == .resetAndRestart,
                recovery: recovery, title: prompt.title)
        }
        return true
    }

    private func restartAndRetryCapture(_ kind: StillCaptureKind, reset: Bool,
                                        recovery: CapturePermissionRecovery, title: String) {
        guard options.live, !terminating, !captureBusy else { return }
        preferencesController?.flush()
        let bundleIdentifier = Bundle.main.bundleIdentifier
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            let result = Result { () throws -> Void in
                if reset { try recovery.resetScreenPermission(bundleIdentifier: bundleIdentifier) }
                try recovery.scheduleRetry(kind)
            }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch result {
                case .success:
                    self.relaunchForCaptureRetry(recovery: recovery, title: title)
                case .failure(let error):
                    self.presentHostError(title: title,
                        message: recovery.failureMessage(error.localizedDescription))
                }
            }
        }
    }

    private func relaunchForCaptureRetry(recovery: CapturePermissionRecovery, title: String) {
        let abandon: (String) -> Void = { [weak self] reason in
            // Never leave a retry behind that a later ordinary launch would run.
            _ = try? recovery.takePendingCapture()
            self?.presentHostError(title: title, message: recovery.failureMessage(reason))
        }
        // Shipping restarts through a normal exit, so unsaved editor work that
        // cannot be drained cancels the restart before a new host starts.
        guard !terminating, !captureBusy, liveController?.prepareEditorForTermination() != false else {
            abandon("Finish or close the open work, then try again.")
            return
        }
        closeCaptureShortcuts()
        relaunch { [weak self] reason in
            guard let self else { return }
            _ = try? recovery.takePendingCapture()
            self.shortcutSignature = nil
            if self.onboardingReady { self.installCaptureShortcuts() }
            self.presentHostError(title: title, message: recovery.failureMessage(reason))
        }
    }

    /// Shipping launch notice pointing at the menu bar item, with the saved
    /// New Capture shortcut. Nonactivating; the Close button dismisses it.
    private func showStartupNotice(_ trigger: StartupNoticeTrigger) {
        let controller = startupNotice ?? StartupNoticeController(tokens: tokens)
        controller.statusItemFrame = { [weak self] in self?.statusItem?.button?.window?.frame }
        startupNotice = controller
        let present: ([String: Any]) -> Void = { [weak controller] settings in
            let saved = settings.string("new_capture_shortcut", StartupNoticeCopy.defaultShortcut)
            let shortcut = saved.trimmingCharacters(in: .whitespaces).isEmpty
                ? StartupNoticeCopy.defaultShortcut : saved
            let keys = (try? NativeCaptureShortcuts.display(shortcut)) ?? []
            controller?.present(trigger: trigger, keys: keys)
        }
        guard let store = try? SettingsStore(path: options.settingsFile) else { present([:]); return }
        store.load { result in
            if case .success(let settings) = result { present(settings) } else { present([:]) }
        }
    }

    private func restartAfterPermissionRequest() {
        // This first-run restart is unavailable after the workspace opens, so
        // there can be no active recording or unsaved editor to abandon.
        guard !onboardingReady, !terminating, onboardingController?.busy == false else {
            onboardingView?.restartFailed()
            return
        }
        onboardingController?.flush()
        relaunch { [weak self] restartError in
            self?.onboardingView?.restartFailed()
            self?.presentHostError(title: "Couldn’t Restart Captures", message: restartError)
        }
    }

    /// Starts a fresh live host with the same profile and quits this one.
    /// `failed` runs when spawning fails and this process kept its instance lock.
    private func relaunch(failed: @escaping (String) -> Void) {
        // Permission restarts are ordinary exits, never an installation request.
        installUpdateRequested = false
        if let sharing = sharingController {
            // Never release profile ownership while accepted sharing can write.
            terminating = true
            sharing.model.shutdown { [weak self] in
                guard let self else { return }
                self.sharingController = nil
                // A Quit arriving during this drain must not spawn a new host.
                guard !self.terminationPending else { return }
                self.terminating = false
                self.relaunch(failed: failed)
            }
            return
        }
        preferencesController?.flush()
        LiveCaptureController.flush()
        do { try crashDiagnostics?.markClean() }
        catch {
            failed("Captures could not safely prepare diagnostics for restart.")
            return
        }
        nativeInstance?.stopAccepting()
        drainInstanceRequests()
        nativeInstance?.close()
        nativeInstance = nil
        do {
            let process = Process()
            process.executableURL = Bundle.main.executableURL ?? URL(fileURLWithPath: CommandLine.arguments[0])
            process.arguments = permissionRestartArguments(options: options, pendingMedia: pendingOpenImages)
            try process.run()
            terminating = true
            requestApplicationTermination()
        } catch {
            // Re-elect this process when spawning fails so instance delivery is
            // not silently left without an owner.
            let restartError = error.localizedDescription
            do {
                let result = try NativeInstance.start(historyRoot: options.historyRoot, paths: pendingOpenImages)
                nativeInstance = result.owner
                if !result.primary {
                    // Another primary accepted the queued media. Do not keep
                    // a second live host after losing the election.
                    requestApplicationTermination()
                    return
                }
                do { try crashDiagnostics?.resume() }
                catch {
                    presentHostError(title: "Diagnostics Unavailable",
                        message: "Captures restored its application lock, but could not rearm previous-session diagnostics.")
                }
                failed(restartError)
            } catch {
                presentHostError(title: "Couldn’t Restart Captures",
                    message: "\(restartError) Captures could not restore its application lock and will quit. Reopen it to continue setup.")
                requestApplicationTermination()
            }
        }
    }

    private func render() {
        let started = CACurrentMediaTime()
        preview = nil
        table = nil
        regionSelector = nil
        windowSelector = nil
        if scene != "update" && !options.live {
            updateNotice?.close(); updateNotice = nil; updateNoticeSettings = nil
        }
        if !options.live {
            liveController?.finishCapture()
            liveController = nil
            liveContent = nil
        }
        if options.live, scene == "live", let liveContent, liveController != nil {
            content = liveContent
            window.contentView = liveContent
            Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000, detail: scene)
            return
        }
        if options.live, scene == "onboarding" {
            // First-run setup has its own window; History stays untouched.
            renderSetup()
            Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000,
                detail: scene)
            return
        }
        if scene == "sharing" {
            if sharingController == nil {
                window.styleMask.insert(.resizable)
                window.setContentSize(NSSize(width: 480, height: 720))
                sharingController = SharingController(tokens: tokens, fixtureWindow: window)
            }
            sharingController?.restyle(tokens)
            content = sharingController?.root
            Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000, detail: scene)
            return
        }
        content = Surface(frame: NSRect(origin: .zero,
            size: options.live ? window.contentLayoutRect.size : NSSize(width: 1000, height: 720)))
        content.wantsLayer = true
        content.layer!.backgroundColor = tokens.color("surface-canvas").cgColor
        window.appearance = NSAppearance(named: tokens.color("text").brightnessComponent > 0.5 ? .darkAqua : .aqua)
        window.contentView = content
        if scene == "preferences" {
            preferencesController = makePreferencesController(root: content)
            Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000, detail: scene)
            return
        }
        // Live Preferences lives in its own window, independent of History.
        if !options.live { preferencesController = nil }
        if scene == "region" {
            let selector = RegionSelectionView(frame: content.bounds, image: PreviewView.fixtureImage(scale: 2048.0 / 284.0),
                tokens: tokens, autoStart: false, confirm: { rect in
                    Metrics.write(["event": "region-confirm", "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height, "fixture": true])
                }, cancel: { [weak self] in self?.scene = "preferences"; self?.render() })
            regionSelector = selector; content.addSubview(selector); window.makeFirstResponder(selector)
            label("Region selection fixture · no capture access", x: 24, y: 20, width: 650, glass: true)
            Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000, detail: scene)
            return
        }
        if scene == "window" {
            let targets = [
                WindowSelectionTarget(id: "fixture-front", title: "Draft capture", appName: "Editor",
                    rect: NSRect(x: 96, y: 84, width: 510, height: 352), cornerRadius: 25),
                WindowSelectionTarget(id: "fixture-back", title: "Reference", appName: "Browser",
                    rect: NSRect(x: 440, y: 190, width: 470, height: 380), cornerRadius: 10),
            ]
            let selector = WindowSelectionView(frame: content.bounds,
                image: PreviewView.fixtureImage(scale: 2048.0 / 284.0), targets: targets,
                tokens: tokens, autoStart: false,
                hitTest: { point in point.x < 380 ? 0 : (point.x < 760 ? 1 : -1) },
                confirm: { target in Metrics.write(["event": "window-confirm", "target": String(describing: target), "fixture": true]) },
                cancel: { [weak self] in self?.scene = "preferences"; self?.render() })
            selector.hover(NSPoint(x: 180, y: 140))
            windowSelector = selector; content.addSubview(selector); window.makeFirstResponder(selector)
            label("Window selection fixture · shared hit testing is simulated", x: 24, y: 20, width: 650, glass: true)
            Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000, detail: scene)
            return
        }
        if scene == "live" {
            liveContent = content
            liveController = LiveCaptureController(root: content, window: window, tokens: tokens,
                historyRoot: options.historyRoot, settingsPath: options.settingsFile,
                miniPreviews: miniPreviews, miniPreviewActions: miniPreviewActions,
                captureStateChanged: { [weak self] busy in
                    self?.captureBusy = busy
                    self?.updateShortcutState()
                    self?.refreshLiveUpdateNotice()
                    if !busy {
                        DispatchQueue.main.async { [weak self] in
                            self?.rebuildRenderedLiveWorkspaceIfNeeded()
                        }
                    }
                }, selectorGenerationChanged: { [weak self] generation in
                    self?.shortcutSelectorGeneration = generation
                    self?.updateShortcutState()
                }, recordingControlsVisibilityChanged: { [weak self] _ in
                    self?.updateShortcutState()
                }, reportError: { [weak self] message in
                    // Shipping `report_capture_error`: a "Captures" dialog.
                    let copy = CaptureErrorCopy.current
                    self?.presentHostError(title: copy.title, message: message, button: copy.button)
                }, screenPermissionDenied: { [weak self] kind, message in
                    self?.offerScreenPermissionRecovery(kind: kind, message: message) ?? false
                }, showPreferenceSetting: { [weak self] setting in
                    self?.showPreferences(revealing: setting)
                })
            liveController?.editorClosed = { [weak self] in
                DispatchQueue.main.async { self?.rebuildRenderedLiveWorkspaceIfNeeded() }
            }
            liveController?.editorsChanged = { [weak self] in self?.refreshLiveUpdateNotice() }
            renderedLiveStyleRevision = liveStyleRevision
            // Built while History is hidden (launch, a style rebuild): tile no
            // cards until it is shown, or their layers stay resident.
            if options.live, !window.isVisible { liveController?.releaseHistoryResources() }
            drainOpenImages()
            Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000, detail: scene)
            return
        }
        let sidebar = Surface(frame: NSRect(x: 0, y: 0, width: 196, height: 720))
        sidebar.wantsLayer = true
        sidebar.layer!.backgroundColor = tokens.color("surface-sunken").cgColor
        content.addSubview(sidebar)
        if let url = NativeResources.bundle.url(forResource: "icon", withExtension: "svg"),
           let image = NSImage(contentsOf: url) {
            let icon = NSImageView(frame: NSRect(x: 20, y: 20, width: 28, height: 28))
            icon.image = image
            icon.setAccessibilityElement(false)
            sidebar.addSubview(icon)
        }
        label("Captures", x: 58, y: 22, width: 125, size: "text-xl", parent: sidebar)
        for (i, name) in ["preferences", "history", "hud", "preview", "region", "window", "update"].enumerated() {
            let button = CaptureButton(Self.sceneTitle(name),
                frame: NSRect(x: 12, y: 70 + i * 44, width: 172, height: 34), tokens: tokens) { [weak self] in
                    self?.scene = name
                    self?.render()
                }
            button.selected = scene == name
            sidebar.addSubview(button)
        }
        label("Fixture mode", x: 24, y: 640, width: 155, size: "text-sm", muted: true, parent: sidebar)
        label("No capture access", x: 24, y: 663, width: 155, size: "text-sm", muted: true, parent: sidebar)
        label(Self.sceneTitle(scene),
            x: 220, y: 20, width: 650, size: "text-xl")
        label("Native rendering workbench · synthetic data, not functional parity",
            x: 220, y: 47, width: 740, size: "text-sm", muted: true)
        switch scene {
        case "history": history()
        case "hud": hud()
        case "preview": previews()
        case "update": updateNoticeFixture()
        default: break
        }
        Metrics.emit("scene-construction", milliseconds: (CACurrentMediaTime() - started) * 1000, detail: scene)
    }

    /// Preferences in `root`: the fixture scene, or the live Preferences window.
    private func makePreferencesController(root: Surface) -> PreferencesController? {
        do {
            let path = options.exercise
                ? exerciseSettingsPath()
                : options.settingsFile
            let store = try SettingsStore(path: path)
            return PreferencesController(root: root, store: store, tokens: { [weak self] in self?.tokens ?? Tokens.variants["dark-mustard"]! }, appearanceChanged: { [weak self] appearance, theme, customTheme in
                guard let self else { return }
                let changed = self.appearance != appearance || self.theme != theme || !NSDictionary(dictionary: self.customTheme).isEqual(to: customTheme)
                self.appearance = appearance
                self.theme = theme
                self.customTheme = customTheme
                if changed {
                    self.resolvedTokens = self.makeTokens()
                    self.liveStyleRevision += 1
                    self.feedbackController?.restyle(self.tokens)
                    self.sharingController?.restyle(self.tokens)
                    self.updateNotice?.restyle(self.tokens)
                    self.miniPreviews?.restyle(self.tokens)
                    self.liveController?.restyleEditors(self.tokens)
                }
                let chosen = appearance == "system" ? nil : NSAppearance(named: appearance == "dark" ? .darkAqua : .aqua)
                self.window.appearance = chosen
                self.appWindows.window(.preferences)?.appearance = chosen
                // Shipping re-themes every window on `settings-changed`;
                // History, the capture bar and HUD rebuild from the new tokens.
                if changed { self.rebuildRenderedLiveWorkspaceIfNeeded() }
            }, settingsChanged: { [weak self] settings in
                self?.options.nativeUpdateChecks?.setShowChangelog(settings.bool("show_update_changelog", true))
                self?.hideUpdateNotices = settings.bool("hide_update_notices")
                if let include = settings["include_recording_controls_in_captures"] as? Bool {
                    self?.liveController?.recordingControlsInclusionChanged(include: include)
                }
                guard let enabled = settings["show_mini_previews"] as? Bool,
                      let placement = settings["mini_preview_placement"] as? String,
                      let include = settings["include_mini_previews_in_captures"] as? Bool
                else { return }
                // Every Preferences edit lands here (twice: on change and after
                // saving). Rebuilding the panel for unrelated settings made
                // presented mini previews jump, so only rebuild on a real change.
                let next = MiniPreviewSettings(enabled: enabled, placement: placement,
                    includeInCaptures: include,
                    dragStyle: settings["mini_preview_drag_style"] as? String ?? "dock")
                guard let previews = self?.miniPreviews, previews.settings != next else { return }
                previews.updateSettings(next)
            }, settingsPersisted: { [weak self] settings in
                self?.updateCaptureShortcuts(settings: settings)
                self?.options.nativeUpdateChecks?.setShowChangelog(settings.bool("show_update_changelog", true))
                self?.hideUpdateNotices = settings.bool("hide_update_notices")
            }, shortcutRecordingChanged: { [weak self] _ in
                self?.updateShortcutState()
            }, showHistory: { [weak self] in self?.showHistory() },
               liveCaptureAvailable: options.live,
               showFeedback: { [weak self] in self?.showFeedback() },
               loginItemService: options.live && !options.exercise
                ? NativeLoginItemService(historyRoot: options.historyRoot,
                                         settingsFile: options.settingsFile) : nil,
               updateChecks: options.nativeUpdateChecks,
               initialAppearance: options.appearanceOverride ? options.appearance : nil,
               initialTheme: options.themeOverride ? options.theme : nil)
        } catch {
            label("Preferences unavailable: \(error.localizedDescription)", x: 32, y: 32, width: 900, parent: root)
            return nil
        }
    }

    /// Build the live Preferences window's content once, when it opens.
    private func buildPreferencesWindow(_ preferencesWindow: NSWindow) {
        let root = Surface(frame: NSRect(origin: .zero, size: preferencesWindow.contentLayoutRect.size))
        root.wantsLayer = true
        root.layer!.backgroundColor = tokens.color("surface-canvas").cgColor
        root.autoresizingMask = [.width, .height]
        preferencesWindow.appearance = NSAppearance(named: tokens.color("text").brightnessComponent > 0.5 ? .darkAqua : .aqua)
        preferencesWindow.contentView = root
        preferencesController = makePreferencesController(root: root)
        preferencesController?.setShortcutConflicts(shortcutConflictNotes)
    }

    /// First-run setup in its own window (shipping `show_onboarding`).
    private func renderSetup() {
        let setup = appWindows.prepare(.setup) { _ in }
        let root = Surface(frame: NSRect(origin: .zero, size: setup.contentLayoutRect.size))
        root.wantsLayer = true
        root.layer!.backgroundColor = tokens.color("surface-canvas").cgColor
        root.autoresizingMask = [.width, .height]
        setup.appearance = NSAppearance(named: tokens.color("text").brightnessComponent > 0.5 ? .darkAqua : .aqua)
        setup.contentView = root
        if let onboardingController {
            let view = OnboardingView(frame: root.bounds, tokens: tokens, controller: onboardingController)
            view.autoresizingMask = [.width, .height]
            view.restartRequested = { [weak self] in self?.restartAfterPermissionRequest() }
            root.addSubview(view)
            onboardingView = view
        } else {
            label("Setup is unavailable. Retry to continue.", x: 48, y: 80, width: 400, parent: root)
            root.addSubview(CaptureButton("Retry setup", frame: NSRect(x: 48, y: 130, width: 150, height: 34), tokens: tokens) {
                [weak self] in self?.startOnboarding()
            })
        }
    }

    /// A separate window closed. Preferences flushes and releases its editor;
    /// the next open builds a fresh window, like the shipping app.
    private func appWindowClosed(_ kind: AppWindowKind) {
        switch kind {
        case .preferences:
            preferencesController?.flush()
            preferencesController = nil
            updateShortcutState()
        case .setup:
            onboardingView = nil
        case .history:
            break
        }
    }

    /// The live document windows (and their sheets) whose key state matters
    /// to capture shortcuts.
    private func isDocumentWindow(_ candidate: NSWindow) -> Bool {
        if let sharingWindow = sharingController?.window,
           candidate === sharingWindow || candidate.sheetParent === sharingWindow { return true }
        return candidate === window || candidate.sheetParent === window || appWindows.kind(of: candidate) != nil
    }

    static func sceneTitle(_ name: String) -> String {
        switch name {
        case "hud": return "Recording controls"
        case "update": return "Update notice"
        default: return name.capitalized
        }
    }

    /// Stub-driven update notice. Only an explicit --settings-file persists the
    /// Hide / What's new choice; fixtures never touch the development profile.
    private func updateNoticeFixture() {
        label("Stub status source: no updater, download, install or relaunch is connected.",
            x: 220, y: 90, width: 740, size: "text-sm", muted: true)
        for (i, name) in UpdateNoticeModel.fixtures.enumerated() {
            let button = CaptureButton(name, frame: NSRect(x: 220 + (i % 5) * 150, y: 130 + (i / 5) * 44,
                width: 140, height: 34), tokens: tokens) { [weak self] in self?.showUpdateNotice(name) }
            content.addSubview(button)
        }
        if updateNotice == nil { showUpdateNotice(options.updateState ?? "available") }
    }

    private func refreshLiveUpdateNotice() {
        guard options.live, let checks = options.nativeUpdateChecks else { return }
        // Quitting to install keeps the notice: it counts the restart down.
        let suspended = !onboardingReady || (terminating && !installUpdateRequested) || permissionSheet != nil
        guard !suspended else {
            updateNotice?.setSuspended(true); return
        }
        // A capture leaves an open notice on screen, so it can be captured
        // like any window (as on Windows), but holds a new one until it ends.
        if captureBusy, updateNotice?.model.visible != true { return }
        // Shipping's `will_close_open_captures`: only an open editor, which
        // the update closes and reopens, adds the note. A capture in progress
        // does not: Update waits for it. Refreshes the notice when it changes.
        checks.setOpenCaptures(liveController?.snapshotUpdateWindows().isEmpty == false)
        guard let presentation = checks.notice else { return }
        if updateNotice == nil {
            let controller = UpdateNoticeController(tokens: tokens, tray: "none")
            controller.statusItemFrame = { [weak self] in self?.statusItem?.button?.window?.frame }
            controller.model.checkAgain = { [weak self] in
                guard let self, !self.captureBusy, !self.terminating, self.permissionSheet == nil else { return }
                self.options.nativeUpdateChecks?.check()
            }
            controller.model.acquire = { [weak self] action in
                guard let self, !self.captureBusy, !self.terminating, self.permissionSheet == nil,
                      let checks = self.options.nativeUpdateChecks else { return }
                // An installed app's Update (or Try again) is the Preferences
                // card's one step: download and verify, then install.
                if action == .install, checks.card != nil { checks.performCardStep() }
                else { checks.acquire(action) }
            }
            controller.model.openPullRequest = { value in
                guard let url = URL(string: value) else { return false }
                return NSWorkspace.shared.open(url)
            }
            updateNotice = controller
        }
        updateNotice?.setSuspended(false)
        do { try updateNotice?.model.receiveCheck(presentation, generation: checks.generation, raise: !hideUpdateNotices) }
        catch { Metrics.write(["event": "update-notice-error", "error": error.localizedDescription]) }
    }

    private func showUpdateNotice(_ fixture: String) {
        if updateNotice == nil {
            let controller = UpdateNoticeController(tokens: tokens, tray: options.updateTray ?? "top")
            controller.dustAt = options.dustAt
            if let path = options.settingsFile, let store = try? SettingsStore(path: path) {
                updateNoticeSettings = store
                store.load { [weak controller] result in
                    guard case .success(let settings) = result else { return }
                    controller?.model.showChangelog = settings.bool("show_update_changelog", true)
                    controller?.refresh()
                }
            }
            updateNotice = controller
        }
        updateNotice?.present(fixture: fixture)
    }

    private func openPreview(_ artifact: CaptureArtifact) {
        if permissionSheet != nil || liveController?.externalOpenPending == true { return }
        liveController?.openPreview(artifact)
    }

    private func installStatusItem() {
        let actions = LiveStatusActions(newCapture: { [weak self] in
            self?.preferencesController?.flush()
            self?.performCaptureAction(.newCapture)
        }, capture: { [weak self] kind in
            self?.preferencesController?.flush()
            self?.performCaptureAction(.screenshot(kind))
        }, record: { [weak self] target in
            self?.preferencesController?.flush()
            self?.performCaptureAction(.record(target))
        }, history: { [weak self] in
            self?.showHistory()
        }, preferences: { [weak self] in
            self?.showPreferences()
        }, feedback: { [weak self] in
            self?.showFeedback()
        }, checkUpdates: options.nativeUpdateChecks == nil ? nil : { [weak self] in
            guard let self, self.onboardingReady, !self.terminating, !self.captureBusy,
                  self.window.attachedSheet == nil else { return }
            // Shipping `handle_tray_action`: an available update shows its notice.
            if self.statusActions?.updateItem?.pinFirst == true {
                self.refreshLiveUpdateNotice()
                if self.updateNotice?.model.reveal() == true { return }
                self.showPreferences(); self.preferencesController?.revealUpdates(); return
            }
            // Preferences' Updates card reports the result (as on Windows).
            self.showPreferences()
            self.options.nativeUpdateChecks?.check(quietly: true)
            self.preferencesController?.revealUpdates()
        }, changeShortcut: { [weak self] in
            self?.showPreferences()
            self?.preferencesController?.revealShortcuts()
        }, outputFolder: { [weak self] in
            self?.openOutputFolder()
        }, quit: {
            requestApplicationTermination()
        })
        actions.willOpen = { [weak self] in self?.refreshShortcutConflicts(recheck: true, rebuildMenu: false) }
        // After the chosen item's action, never while AppKit still holds the menu.
        actions.didClose = { [weak self] in DispatchQueue.main.async { self?.refreshStatusMenu() } }
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        if let button = item.button { configureStatusItemButton(button) }
        statusActions = actions
        statusItem = item
        refreshStatusMenu(force: true)
    }

    /// Rebuilds the menu-bar menu when its shortcuts or update row change;
    /// the button's tooltip follows the update state (shipping `tray_tooltip`).
    private func refreshStatusMenu(force: Bool = false) {
        guard let statusActions, let statusItem else { return }
        let tray = options.nativeUpdateChecks?.presentation["tray"] as? [String: Any]
        let item: (label: String, enabled: Bool, pinFirst: Bool)?
        let tooltip: String
        if installUpdateRequested {
            item = ("Restarting Captures…", false, true); tooltip = "Captures — Installing update"
        } else if let tray, let label = tray["label"] as? String {
            item = (label, tray["enabled"] as? Bool ?? true, tray["pin_first"] as? Bool ?? false)
            tooltip = tray["tooltip"] as? String ?? "Captures"
        } else {
            item = nil; tooltip = "Captures"
        }
        // A shortcut another app holds outranks the update state's tooltip.
        let shownTooltip = shortcutConflicts.tooltip.isEmpty ? tooltip : shortcutConflicts.tooltip
        let signature = statusActions.shortcuts + shortcutConflicts.rows.map(\.label) + [item?.label ?? "", "\(item?.enabled ?? true)",
                                                    "\(item?.pinFirst ?? false)", shownTooltip]
        guard force || signature != statusMenuSignature else { return }
        statusMenuSignature = signature
        statusActions.updateItem = item
        statusActions.conflicts = Dictionary(uniqueKeysWithValues: shortcutConflicts.rows.map { ($0.action, $0.label) })
        statusItem.menu = statusActions.makeMenu()
        statusItem.button?.toolTip = shownTooltip
    }

    /// Follow the shortcuts another app holds into the menu, its tooltip and
    /// Preferences. `recheck` claims them again first (the menu is opening);
    /// without `rebuildMenu` the open menu repopulates itself.
    private func refreshShortcutConflicts(recheck: Bool, rebuildMenu: Bool = true) {
        guard let captureShortcuts, !terminating else { return }
        do {
            shortcutConflicts = try captureShortcuts.conflicts(recheck: recheck && !shortcutsSuspended)
        } catch {
            Metrics.write(["event": "shortcut-conflicts-error", "detail": error.localizedDescription])
            return
        }
        preferencesController?.setShortcutConflicts(shortcutConflictNotes)
        if rebuildMenu {
            refreshStatusMenu()
        } else {
            // The tooltip and signature follow once the menu closes.
            statusActions?.conflicts = Dictionary(uniqueKeysWithValues: shortcutConflicts.rows.map { ($0.action, $0.label) })
        }
    }

    private var shortcutConflictNotes: [String: String] {
        Dictionary(uniqueKeysWithValues: shortcutConflicts.rows.map { ($0.action.settingIdentifier, $0.note) })
    }

    private func installCaptureShortcuts() {
        shortcutWakeObserver = NotificationCenter.default.addObserver(
            forName: NativeCaptureShortcuts.wakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            self?.drainCaptureShortcuts()
        }
        for name in [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification] {
            shortcutFocusObservers.append(NotificationCenter.default.addObserver(
                forName: name, object: nil, queue: .main
            ) { [weak self] notification in
                guard let self, let changed = notification.object as? NSWindow,
                      self.isDocumentWindow(changed) else { return }
                self.updateShortcutState()
            })
        }
        do {
            let store = try SettingsStore(path: options.settingsFile)
            store.load { [weak self] result in
                guard let self else { return }
                switch result {
                case .success(let settings): self.updateCaptureShortcuts(settings: settings)
                case .failure(let error): self.reportShortcutError(error)
                }
            }
        } catch {
            reportShortcutError(error)
        }
    }

    private func updateCaptureShortcuts(settings: [String: Any]) {
        guard !terminating else { return }
        let signature = captureShortcutSignature(settings)
        guard signature != shortcutSignature else { return }
        do {
            if let captureShortcuts {
                try captureShortcuts.update(settings: settings)
            } else {
                captureShortcuts = try NativeCaptureShortcuts(settings: settings)
                shortcutEnabled = nil
            }
            shortcutSignature = signature
            statusActions?.shortcuts = signature
            refreshStatusMenu()
            updateShortcutState()
        } catch {
            reportShortcutError(error)
        }
    }

    private func updateShortcutState() {
        guard let captureShortcuts else { return }
        do {
            try captureShortcuts.setSuspended(shortcutsSuspended)
            try captureShortcuts.setSelectorGeneration(shortcutSelectorGeneration)
        } catch {
            reportShortcutError(error)
            return
        }
        let controlsHidden = liveController?.recordingControlsHidden == true
        let captureRoutes = liveController?.captureInFlight == true
        captureShortcuts.setRestoreOnly(controlsHidden)
        captureShortcuts.setCaptureBusy(captureRoutes)
        refreshShortcutConflicts(recheck: false)
        let enabled = captureShortcutsEnabled(captureBusy: captureBusy,
            selectorGeneration: shortcutSelectorGeneration,
            recordingControlsHidden: controlsHidden,
            captureRoutes: captureRoutes)
        if enabled != shortcutEnabled {
            captureShortcuts.setEnabled(enabled)
            shortcutEnabled = enabled
        }
    }

    private func drainCaptureShortcuts() {
        guard onboardingReady, !terminating, !shortcutsSuspended,
              captureShortcutsEnabled(captureBusy: captureBusy,
                  selectorGeneration: shortcutSelectorGeneration,
                  recordingControlsHidden: liveController?.recordingControlsHidden == true,
                  captureRoutes: liveController?.captureInFlight == true),
              let captureShortcuts else { return }
        do {
            while let action = try captureShortcuts.nextAction() {
                // Shipping routes the shortcuts and the tray items alike.
                performCaptureAction(action.captureAction)
                if captureBusy && shortcutSelectorGeneration == nil { break }
            }
        } catch {
            reportShortcutError(error)
        }
    }

    private func closeCaptureShortcuts() {
        if let shortcutWakeObserver {
            NotificationCenter.default.removeObserver(shortcutWakeObserver)
            self.shortcutWakeObserver = nil
        }
        for observer in shortcutFocusObservers {
            NotificationCenter.default.removeObserver(observer)
        }
        shortcutFocusObservers.removeAll()
        captureShortcuts?.close()
        captureShortcuts = nil
        shortcutEnabled = nil
        shortcutSelectorGeneration = nil
    }

    private func reportShortcutError(_ error: Error) {
        Metrics.write(["event": "shortcut-error", "detail": error.localizedDescription])
        presentHostError(title: "Capture Shortcuts Unavailable", message: error.localizedDescription)
    }

    /// A capture shortcut or tray item. While a capture is open or in flight
    /// the live controller routes it (recapture, switch the menu, restore the
    /// controls or refuse); otherwise it starts the idle way.
    private func performCaptureAction(_ action: CaptureAction) {
        guard onboardingReady else { showOnboarding(); return }
        guard permissionSheet == nil else { window.makeKeyAndOrderFront(nil); return }
        switch liveController?.routeBusyCaptureAction(action) ?? .idle {
        case .handled:
            return
        case .inProgress(let message):
            let copy = CaptureErrorCopy.current
            presentHostError(title: copy.title, message: message, button: copy.button)
            return
        case .idle:
            break
        }
        switch action {
        case .newCapture: launchNewCapture()
        case .screenshot(let kind): launchCapture(kind)
        case .record(let target): launchNewCapture(recordingTarget: target)
        }
    }

    private func launchCapture(_ kind: StillCaptureKind) {
        guard onboardingReady else { showOnboarding(); return }
        guard permissionSheet == nil else { window.makeKeyAndOrderFront(nil); return }
        let route = stillCaptureRoute(for: kind,
            displayRoute: liveController?.displayCaptureRoute ?? .captureMenu)
        switch route {
        case .recordingScreenshot(let target):
            // Shipping `start_capture_inner` beside the take: hidden controls
            // stay hidden, and a busy take refuses it silently.
            _ = liveController?.captureWhileRecording(target)
            return
        case .ignore:
            return
        case .capture, .menu:
            break
        }
        if case .menu(let target) = route {
            launchNewCapture(screenshotTarget: target)
            return
        }
        guard liveController?.capture(kind) == true else {
            presentHostError(title: "Capture Unavailable",
                message: "The capture workspace is still loading or another capture is already active.")
            return
        }
    }

    private func launchNewCapture(recordingTarget: UnifiedCaptureTarget? = nil,
                                  screenshotTarget: UnifiedCaptureTarget? = nil) {
        guard onboardingReady else { showOnboarding(); return }
        guard permissionSheet == nil else { window.makeKeyAndOrderFront(nil); return }
        switch liveController?.newCaptureRoute ?? .captureMenu {
        case .restoreControls:
            // Shipping `open_capture_controls` brings hidden controls back;
            // Record items go straight to the busy selector and do nothing.
            if recordingTarget == nil { _ = liveController?.showRecordingControls() }
            return
        case .inProgress(let message):
            // Shipping reports New Capture in the "Captures" dialog and
            // refuses a second recording silently (`CaptureInProgress`).
            if recordingTarget == nil {
                let copy = CaptureErrorCopy.current
                presentHostError(title: copy.title, message: message, button: copy.button)
            }
            return
        case .captureMenu:
            break
        }
        guard liveController?.newCapture(recordingTarget: recordingTarget,
                                         screenshotTarget: screenshotTarget) == true else {
            presentHostError(title: "Capture Unavailable",
                message: "The capture workspace is still loading or another capture is already active.")
            return
        }
    }

    /// The window server keeps a hidden window's last frame, with the surfaces
    /// of every card it showed (about 13 MB at 1020 by 720), for as long as the
    /// window exists, and draws nothing new into it while it is hidden. Once
    /// History has faded out, move its content into a fresh window and let the
    /// old one go; the next show draws into the new one as before.
    private func scheduleHistoryWindowRecycle() {
        historyWindowRecycle?.cancel()
        let recycle = DispatchWorkItem { [weak self] in self?.recycleHistoryWindow() }
        historyWindowRecycle = recycle
        DispatchQueue.main.asyncAfter(deadline: .now() + 1, execute: recycle)
    }

    private func recycleHistoryWindow() {
        guard options.live, let handler = rootWindowCloseHandler,
              let fresh = handler.recycleHiddenRootWindow(making: { AppWindows.makeWindow(.history) })
        else { return }
        appWindows.adopt(fresh, as: .history)
        window = fresh
        liveController?.historyWindowReplaced(fresh)
    }

    /// Shipping `show_capture_history`: show, restore and focus the History
    /// window. Preferences stays open beside it.
    private func showHistory() {
        guard permissionSheet == nil else { window.makeKeyAndOrderFront(nil); return }
        guard options.live else {
            scene = "history"; render(); return
        }
        guard onboardingReady else { showOnboarding(); return }
        preferencesController?.flush()
        scene = "live"
        _ = discardLiveWorkspaceForStyleChange()
        render()
        updateShortcutState()
        liveController?.refreshHistory()
        // A closed History window kept no cards. Tile and draw them before it
        // is ordered front, so it never shows its empty last frame.
        liveController?.historyDidShow()
        window.contentView?.layoutSubtreeIfNeeded()
        window.displayIfNeeded()
        if window.isMiniaturized { window.deminiaturize(nil) }
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
    }

    /// `revealing`: a capture-menu note link's setting key, scrolled to and
    /// briefly highlighted like the shipping `preferences-target` event.
    private func showPreferences(revealing setting: String? = nil, reopen: UpdateReopen? = nil) {
        guard permissionSheet == nil else { window.makeKeyAndOrderFront(nil); return }
        guard !options.live || onboardingReady else { showOnboarding(); return }
        guard options.live else {
            preferencesController?.flush()
            scene = "preferences"
            render()
            if let setting { preferencesController?.revealSetting(setting) }
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            return
        }
        // Shipping `show_preferences`: its own window, created once and then
        // shown, restored and focused. History is left as it is.
        if let reopen {
            let shown = appWindows.prepare(.preferences) { [weak self] created in self?.buildPreferencesWindow(created) }
            reopen.show(shown, for: UpdateReopen.preferences)
        } else {
            appWindows.show(.preferences) { [weak self] created in self?.buildPreferencesWindow(created) }
        }
        if let setting { preferencesController?.revealSetting(setting) }
        updateShortcutState()
    }

    private func showFeedback() {
        if feedbackController == nil {
            feedbackController = FeedbackController(tokens: tokens, live: options.live)
            feedbackController?.didClose = { [weak self] in self?.feedbackController = nil }
        }
        feedbackController?.restyle(tokens)
        // A previous session that did not close normally adds the review
        // card, as on Windows and Linux, until it is dismissed.
        feedbackController?.setReview(crashDiagnostics?.preview) { [weak self] in
            do { try self?.crashDiagnostics?.dismiss() } catch {
                throw AppBridgeError.backend("Couldn’t dismiss the crash report. Try again.")
            }
        }
        // Shipping opens feedback in its own window, not over Preferences.
        feedbackController?.present()
    }

    private func openOutputFolder() {
        LiveCaptureController.queue.async { [settingsPath = options.settingsFile] in
            let result = Result { () throws -> URL in
                let path = try CapturePreferences.load(path: settingsPath).directory
                let url = URL(fileURLWithPath: path, isDirectory: true)
                try FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
                return url
            }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch result {
                case .success(let url):
                    if !NSWorkspace.shared.open(url) {
                        self.presentHostError(title: "Couldn’t Open Save Location",
                            message: "The configured output folder could not be opened.")
                    }
                case .failure(let error):
                    self.presentHostError(title: "Couldn’t Open Save Location",
                        message: error.localizedDescription)
                }
            }
        }
    }

    @discardableResult private func discardLiveWorkspaceForStyleChange() -> Bool {
        guard scene == "live", !captureBusy, liveController?.hasOpenEditor != true,
              renderedLiveStyleRevision != liveStyleRevision else { return false }
        guard liveController?.prepareEditorForTermination() != false else { return false }
        liveController?.finishCapture()
        liveController = nil
        liveContent = nil
        return true
    }

    private func rebuildRenderedLiveWorkspaceIfNeeded() {
        guard discardLiveWorkspaceForStyleChange() else { return }
        render()
        liveController?.refreshHistory()
    }

    private func presentHostError(title: String, message: String, button: String = "OK") {
        // Before setup completes the alert belongs to the setup window, not
        // the (still empty) History window.
        let host: NSWindow = options.live && !onboardingReady
            ? appWindows.prepare(.setup, build: { [weak self] _ in self?.renderSetup() }) : window
        guard host.attachedSheet == nil else {
            Metrics.write(["event": "host-error", "detail": "\(title): \(message)"])
            return
        }
        let alert = NSAlert()
        alert.alertStyle = .warning
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: button)
        if !host.isVisible {
            host.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
        }
        alert.beginSheetModal(for: host)
    }

    private var shortcutsSuspended: Bool {
        captureShortcutsSuspended(preferencesFocused: preferencesFocused,
            recordingShortcut: preferencesController?.isRecordingShortcut == true)
    }

    private var preferencesFocused: Bool {
        guard options.live, let preferencesWindow = appWindows.window(.preferences) else { return false }
        return preferencesWindowFocused(visible: preferencesWindow.isVisible,
            key: preferencesWindow.isKeyWindow,
            attachedSheetKey: preferencesWindow.attachedSheet?.isKeyWindow == true)
    }

    private func exerciseSettingsPath() -> String {
        if exerciseDirectory == nil {
            let directory = FileManager.default.temporaryDirectory.appendingPathComponent("captures-native-exercise-\(ProcessInfo.processInfo.processIdentifier)")
            try? FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
            exerciseDirectory = directory
        }
        return exerciseDirectory!.appendingPathComponent("settings.json").path
    }

    @discardableResult private func label(_ text: String, x: CGFloat, y: CGFloat, width: CGFloat,
        size: String = "text-md", muted: Bool = false, glass: Bool = false, parent: NSView? = nil) -> NSTextField {
        let field = NSTextField(labelWithString: text)
        field.frame = NSRect(x: x, y: y, width: width, height: 26)
        field.font = NSFont.capturesUI(ofSize: tokens.number(size), weight: size == "text-xl" ? .semibold : .regular)
        field.textColor = tokens.color(glass ? "glass-text" : (muted ? "text-muted" : "text"))
        (parent ?? content).addSubview(field)
        return field
    }

    private func panel(_ rect: NSRect, glass: Bool = false) -> Surface {
        let view = Surface(frame: rect)
        view.wantsLayer = true
        view.layer!.backgroundColor = tokens.color(glass ? "glass-strong" : "surface-raised").cgColor
        view.layer!.cornerRadius = tokens.number("r-xl")
        view.layer!.borderWidth = 1
        view.layer!.borderColor = tokens.color(glass ? "glass-border" : "border").cgColor
        content.addSubview(view)
        return view
    }

    private func captureWindow(to path: String) {
        // The update scene's subject is the floating notice panel, not the fixture buttons.
        let notice = scene == "update" ? updateNotice?.contentView : nil
        guard let view = notice ?? window.contentView else { return }
        let representation: NSBitmapImageRep
        if notice != nil, options.dustAt != nil, let layer = view.layer?.presentation() {
            // `--dust-at`: the held dust is only in the presentation tree.
            let scale = view.window?.backingScaleFactor ?? 2
            let width = Int(ceil(view.bounds.width * scale)), height = Int(ceil(view.bounds.height * scale))
            guard let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return }
            context.translateBy(x: 0, y: CGFloat(height))
            context.scaleBy(x: scale, y: -scale)
            layer.render(in: context)
            guard let image = context.makeImage() else { return }
            representation = NSBitmapImageRep(cgImage: image)
        } else {
            guard let cached = view.bitmapImageRepForCachingDisplay(in: view.bounds) else { return }
            view.cacheDisplay(in: view.bounds, to: cached)
            representation = cached
        }
        guard let data = representation.representation(using: .png, properties: [:]) else { return }
        do {
            try data.write(to: URL(fileURLWithPath: path), options: .atomic)
            Metrics.write(["event": "screenshot", "path": path, "window": (view.window ?? window).windowNumber])
        } catch { Metrics.write(["event": "screenshot-error", "detail": error.localizedDescription]) }
    }

    private func history() {
        label("\(historyCount) synthetic captures · reusable native rows", x: 220, y: 90, width: 620, muted: true)
        let empty = CaptureButton(historyCount == 0 ? "Load 1,000" : "Empty state",
            frame: NSRect(x: 836, y: 82, width: 136, height: 34), tokens: tokens) { [weak self] in
                guard let self else { return }
                self.historyCount = self.historyCount == 0 ? 1000 : 0
                self.render()
            }
        content.addSubview(empty)
        if historyCount == 0 {
            label("No captures yet", x: 240, y: 170, width: 650, size: "text-xl")
            return
        }
        let scroll = NSScrollView(frame: NSRect(x: 220, y: 130, width: 752, height: 550))
        scroll.hasVerticalScroller = true; scroll.useTokenScrollers(tokens)
        scroll.drawsBackground = false
        let table = NSTableView(frame: scroll.bounds)
        let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier("capture"))
        column.width = 728
        table.addTableColumn(column)
        table.headerView = nil
        table.rowHeight = 68
        table.backgroundColor = tokens.color("surface-canvas")
        table.selectionHighlightStyle = .none
        table.dataSource = self
        table.delegate = self
        table.setAccessibilityLabel("Capture history fixtures")
        scroll.documentView = table
        content.addSubview(scroll)
        self.table = table
    }

    func numberOfRows(in tableView: NSTableView) -> Int { historyCount }

    func tableView(_ tableView: NSTableView, viewFor tableColumn: NSTableColumn?, row: Int) -> NSView? {
        let id = NSUserInterfaceItemIdentifier("capture-row")
        let view = tableView.makeView(withIdentifier: id, owner: self) as? NSTableCellView ?? NSTableCellView()
        view.identifier = id
        view.subviews.forEach { $0.removeFromSuperview() }
        view.wantsLayer = true
        view.layer!.backgroundColor = tokens.color("surface-raised").cgColor
        view.layer!.cornerRadius = tokens.number("r-lg")
        let title = NSTextField(labelWithString: "\(row % 3 == 0 ? "Recording" : "Screenshot") \(row + 1)")
        title.frame = NSRect(x: 16, y: 32, width: 690, height: 22)
        title.font = .capturesUI(ofSize: tokens.number("text-md"), weight: .medium)
        title.textColor = tokens.color("text")
        let subtitle = NSTextField(labelWithString: row % 3 == 0 ? "Video · 00:24 · fixture" : "1920 × 1080 · PNG · fixture")
        subtitle.frame = NSRect(x: 16, y: 10, width: 690, height: 20)
        subtitle.font = .capturesUI(ofSize: tokens.number("text-sm"))
        subtitle.textColor = tokens.color("text-muted")
        view.addSubview(title)
        view.addSubview(subtitle)
        view.textField = title
        return view
    }

    private func hud() {
        let view = panel(NSRect(x: 320, y: 270, width: 550, height: 100), glass: true)
        label(paused ? "Paused · 00:24" : "Recording · 00:24", x: 24, y: 19, width: 250,
            size: "text-lg", glass: true, parent: view)
        label("Static timer fixture — no recording engine", x: 24, y: 53, width: 320,
            size: "text-sm", glass: true, parent: view)
        let button = CaptureButton(paused ? "Resume" : "Pause", frame: NSRect(x: 378, y: 30, width: 145, height: 36), tokens: tokens, glass: true) { [weak self] in
            guard let self else { return }
            self.paused.toggle()
            self.render()
        }
        view.addSubview(button)
    }

    private func previews() {
        do {
            let view = try PreviewView(frame: NSRect(x: 320, y: 80, width: 524, height: 550), reference: options.referenceChips)
            content.addSubview(view)
            preview = view
            for (index, name) in ["Cold dissolve", "Warm dissolve", "Reset"].enumerated() {
                content.addSubview(CaptureButton(name, frame: NSRect(x: 280 + index * 220, y: 645, width: 200, height: 34), tokens: tokens) { [weak view] in
                    view?.reset()
                    if index < 2 { view?.dissolve(cold: index == 0) }
                })
            }
        } catch {
            label("Preview unavailable: \(error)", x: 220, y: 140, width: 750)
            Metrics.emit("effect-error", milliseconds: 0, detail: String(describing: error))
        }
    }

    private func exercise(_ cycle: Int) {
        let started = CACurrentMediaTime()
        switch scene {
        case "preferences": preferencesController?.exerciseAppearance(cycle % 2 == 0 ? "light" : "dark")
        case "history": table?.scrollRowToVisible(cycle % 2 == 0 ? max(0, historyCount - 1) : 0)
        case "hud": paused.toggle(); render()
        case "preview": preview?.reset(); preview?.dissolve(cold: cycle % 2 == 0)
        case "region":
            if let view = regionSelector {
                switch cycle {
                case 0: view.begin(NSPoint(x: 100, y: 80)); view.drag(NSPoint(x: 520, y: 300)); view.end()
                case 1:
                    let center = NSPoint(x: view.selection.nsRect.midX, y: view.selection.nsRect.midY)
                    view.begin(center); view.drag(NSPoint(x: center.x + 42, y: center.y + 27)); view.end()
                case 2: view.setAspect(1)
                case 3:
                    let corner = view.selection.corners[3]
                    view.begin(corner); view.drag(NSPoint(x: corner.x + 120, y: corner.y + 70)); view.end()
                case 4: view.setAspect(16.0 / 9.0); view.begin(NSPoint(x: 800, y: 100)); view.drag(NSPoint(x: 500, y: 400), shift: true)
                default: view.drag(NSPoint(x: 500, y: 400)); view.end()
                }
            }
        case "window":
            windowSelector?.hover(NSPoint(x: cycle % 2 == 0 ? 180 : 900, y: 140))
        default: break
        }
        Metrics.emit("scripted-action", milliseconds: (CACurrentMediaTime() - started) * 1000,
            detail: "\(scene), cycle=\(cycle); CPU submission, not presentation latency")
    }
}
