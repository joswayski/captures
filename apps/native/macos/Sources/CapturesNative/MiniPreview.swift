import Accelerate
import AppKit
import CoreImage
import ImageIO
import QuartzCore
import CCapturesSettings

struct MiniPreviewSettings: Equatable {
    let enabled: Bool
    let placement: String
    let includeInCaptures: Bool
    /// `mini_preview_drag_style`: what a card's slot shows while its file is
    /// dragged out (`frosted`, `dock` or `well`).
    var dragStyle = "dock"

    /// The style's ABI number (`captures_preview_drag_out_new_v1`); anything
    /// unknown is the default, Dock gap.
    var dragStyleCode: UInt32 {
        switch dragStyle {
        case "frosted": 0
        case "well": 2
        default: 1
        }
    }

    /// The same stack, whatever the drag style: a style change needs no rebuild.
    func sameStack(as other: MiniPreviewSettings) -> Bool {
        enabled == other.enabled && placement == other.placement && includeInCaptures == other.includeInCaptures
    }
}

private final class MiniPreviewImageView: NSView {
    var image: NSImage { didSet { needsDisplay = true } }
    init(frame: NSRect, image: NSImage) { self.image = image; super.init(frame: frame) }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    /// Hand Core Animation a bitmap of `draw(_:)` as the layer's contents.
    /// A drawn backing store in the floating panel made every hover, Close
    /// and Delete animation hold about 100 MB of graphics memory.
    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() {
        let scale = window?.backingScaleFactor ?? layer?.contentsScale ?? 2
        let width = Int((bounds.width * scale).rounded(.up)), height = Int((bounds.height * scale).rounded(.up))
        guard width > 0, height > 0 else { return }
        let sourceImage = image.cgImage(forProposedRect: nil, context: nil, hints: nil)
        let needsExtended = (sourceImage?.bitsPerComponent ?? 8) > 8
            || (sourceImage?.colorSpace.map(CGColorSpaceUsesExtendedRange) ?? false)
        // Preserve extended Display P3 half floats for >8-bit / EDR images,
        // and use 8-bit Display P3 BGRA (half the backing memory) for SDR thumbnails.
        let context: CGContext?
        if needsExtended, let space = CGColorSpace(name: CGColorSpace.extendedDisplayP3) {
            context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 16, bytesPerRow: 0,
                                space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue
                                    | CGBitmapInfo.floatComponents.rawValue
                                    | CGBitmapInfo.byteOrder16Little.rawValue)
        } else if let space = CGColorSpace(name: CGColorSpace.displayP3) {
            context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                space: space, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue
                                    | CGBitmapInfo.byteOrder32Little.rawValue)
        } else {
            context = nil
        }
        guard let context else { return }
        context.scaleBy(x: scale, y: scale)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: isFlipped)
        draw(bounds)
        NSGraphicsContext.restoreGraphicsState()
        // Like a backing store: pixels at 1:1 from the bottom-left, the
        // rounded-up fraction clipped rather than the bitmap rescaled.
        layer?.contentsGravity = .bottomLeft
        layer?.contentsScale = scale
        layer?.contents = context.makeImage()
    }
    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        needsDisplay = true
    }
    override func draw(_ dirtyRect: NSRect) {
        let scale = max(bounds.width / image.size.width, bounds.height / image.size.height)
        let size = NSSize(width: image.size.width * scale, height: image.size.height * scale)
        let destination = NSRect(x: (bounds.width - size.width) / 2,
                                 y: (bounds.height - size.height) / 2,
                                 width: size.width, height: size.height)
        image.draw(in: destination, from: .zero, operation: .sourceOver, fraction: 1,
                   respectFlipped: true, hints: [.interpolation: NSImageInterpolation.high])
    }
}

enum MiniPreviewButtonKind: CaseIterable {
    case close, trash, edit, copy, save, folder, collapse, clear, check

    var iconName: String {
        switch self {
        case .close, .clear: return "close"
        case .trash: return "trash"
        case .edit: return "edit"
        case .copy: return "copy"
        case .save: return "save"
        case .folder: return "folder"
        case .collapse: return "preview-stack"
        case .check: return "check"
        }
    }
}

/// Observe the cell that AppKit highlights during its standard mouse tracking.
private final class MiniPreviewButtonCell: NSButtonCell {
    override var isHighlighted: Bool {
        didSet { (controlView as? MiniPreviewButton)?.mainActionTrackingChanged() }
    }
}

/// Preview-only control so this floating chrome does not inherit Workbench button styling.
final class MiniPreviewButton: NSButton {
    /// A main action's glyph pops in when it changes (Save → Saved → Show in
    /// Folder), as shipping remounts its SVG.
    var kind: MiniPreviewButtonKind {
        didSet { if popsIcon && kind != oldValue { popIcon() } }
    }
    /// Shipping `.thumbnail-main-actions svg`: Copy and Save pop new glyphs.
    var popsIcon = false { didSet { updateMainActionFeedback() } }
    private var mainFeedback = captures_preview_main_action_feedback_v1(false, false, true)
    private var mainAnimation: (start: CFTimeInterval, from: CapturesPreviewMainActionFeedback,
                                target: CapturesPreviewMainActionFeedback)?
    private var mainBrightnessAnimation: (start: CFTimeInterval, from: Double, target: Double)?
    override var isEnabled: Bool {
        didSet { updateMainActionFeedback() }
    }
    private let tokens: Tokens
    private let primary: Bool
    private var tracking: NSTrackingArea?
    private var hovered = false
    private var mainPointerPressed = false
    private var focused = false
    private let actionBlock: () -> Void
    /// Shipping Minimize: on hover/focus the icon gives way to this label and
    /// the control widens inward from the pile's screen edge.
    var hoverLabel: String? { didSet { applyHoverShape() } }
    /// `STACK_MINIMIZE_HOVER_WIDTH` (`.thumbnail-stack-minimize:hover`).
    var hoverWidth: CGFloat = 92
    /// Keep the trailing edge fixed (right-anchored piles grow leftward).
    var growsFromTrailingEdge = false
    private var restFrame: NSRect?
    /// Lifecycle CSS overrides hover: Collapse holds the pill; other toolbar
    /// transitions hold the icon. Nil restores ordinary hover/focus.
    var hoverLabelOverride: Bool? { didSet { applyHoverShape() } }
    var showsHoverLabel: Bool { hoverLabel != nil && (hoverLabelOverride ?? (hovered || focused)) }
    /// Collapse morph: 0 is the 28 pt stack icon, 1 the hover pill. The width
    /// follows the 240 ms morph, the icon/label crossfade the 180 ms swap.
    private(set) var morphWidth: Double = 0
    private(set) var morphSwap: Double = 0
    private var morphAnimation: (start: CFTimeInterval, width: Double, swap: Double, target: Double)?
    private var iconPopStart: CFTimeInterval?
    private(set) var iconHover: Double = 0 {
        didSet { applyIconHoverPose() }
    }
    private var iconHoverAnimation: (start: CFTimeInterval, from: Double, target: Double)?
    /// Drives self-drawn morph, icon pop and hover colors while they run.
    private var ticker: Timer?
    /// Shipping instant glass tip (`data-tooltip`). Labelled actions have none;
    /// the system tooltip is never used.
    var tooltipText: String?
    /// Reports hover/focus changes so the preview can show the glass tip.
    var tooltipChanged: ((MiniPreviewButton, Bool) -> Void)?
    var showsTooltip: Bool { tooltipText != nil && !isHidden && (hovered || focused) }
    /// Shared editor presence (`CAPTURES_EDITOR_PHASE_*`) of an Edit control.
    private(set) var editorPhase = UInt32(CAPTURES_EDITOR_PHASE_IDLE)
    /// `data-editor-just-opened`: the click that opened the editor keeps the
    /// pill passive ("In editor") until the pointer leaves it.
    private(set) var editorJustOpened = false
    private var editorRestFrame: NSRect?
    private var editorMorph: (start: CFTimeInterval, from: CGFloat, target: CGFloat)?
    var editorPresent: Bool { editorPhase == UInt32(CAPTURES_EDITOR_PHASE_PRESENT) }
    /// The pill's current label, for tests and accessibility checks.
    var editorLabel: String {
        String(cString: captures_preview_editor_label_v1(editorPhase, hovered || focused, editorJustOpened))
    }

    init(_ title: String, kind: MiniPreviewButtonKind, frame: NSRect, tokens: Tokens,
         primary: Bool = false, action: @escaping () -> Void) {
        self.kind = kind; self.tokens = tokens; self.primary = primary; self.actionBlock = action
        super.init(frame: frame)
        cell = MiniPreviewButtonCell(textCell: title)
        self.title = title; isBordered = false; setButtonType(.momentaryPushIn)
        target = self; self.action = #selector(activate)
        setAccessibilityLabel(title); toolTip = nil
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    deinit { ticker?.invalidate() }

    // A retained exit is decorative, including to keyboard and accessibility
    // activation. Disabling NSButton would alter its frozen hover appearance.
    override var acceptsFirstResponder: Bool {
        (superview as? MiniPreviewCardView)?.isExiting != true && super.acceptsFirstResponder
    }
    override var canBecomeKeyView: Bool {
        (superview as? MiniPreviewCardView)?.isExiting != true && super.canBecomeKeyView
    }

    /// The CSS `box-shadow` token under this control: `shadow-sm` on
    /// `.icon-button`s, `shadow-md` on the main actions and
    /// `thumbnail-control-shadow` on the stack toolbar.
    var boxShadowToken: String? { didSet { refreshBoxShadow() } }
    var boxShadowLayerCount: Int { layer?.sublayers?.filter { $0.name == BoxShadowLayers.layerName }.count ?? 0 }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        refreshBoxShadow()
        applyIconHoverPose()
        applyMainActionPose()
    }

    fileprivate func mainActionTrackingChanged() { updateMainActionFeedback() }

    private func updateMainActionFeedback() {
        guard popsIcon else { return }
        let now = CACurrentMediaTime()
        sampleMainAction(at: now)
        let target = captures_preview_main_action_feedback_v1(hovered,
            !isHidden && (mainPointerPressed || cell?.isHighlighted == true), isEnabled)
        // Opacity is not part of the CSS transition list.
        alphaValue = CGFloat(target.opacity)
        let spec = NativeMotion.transition("preview_main_action", tokens: tokens)
        if !isHidden, window?.isVisible == true, spec.duration > 0 {
            // CSS filter and transform have independent clocks. Pressing while
            // hover is arriving must not restart its unchanged brightness target.
            let poseTarget = mainAnimation?.target ?? mainFeedback
            if poseTarget.translate_y != target.translate_y || poseTarget.scale != target.scale {
                mainAnimation = (now, mainFeedback, target)
            }
            if (mainBrightnessAnimation?.target ?? mainFeedback.brightness) != target.brightness {
                mainBrightnessAnimation = (now, mainFeedback.brightness, target.brightness)
            }
            if mainAnimation != nil || mainBrightnessAnimation != nil { startTicker() }
        } else {
            mainAnimation = nil; mainBrightnessAnimation = nil; mainFeedback = target
        }
        mainFeedback.opacity = target.opacity
        applyMainActionPose(); needsDisplay = true
    }

    private func sampleMainAction(at now: CFTimeInterval) {
        let spec = NativeMotion.transition("preview_main_action", tokens: tokens)
        func progress(_ start: CFTimeInterval) -> Double {
            spec.duration > 0 ? min(1, (now - start) / spec.duration) : 1
        }
        if let animation = mainAnimation {
            let t = progress(animation.start)
            let eased = NativeMotion.ease(spec.timing, t)
            mainFeedback.translate_y = animation.from.translate_y
                + (animation.target.translate_y - animation.from.translate_y) * eased
            mainFeedback.scale = animation.from.scale + (animation.target.scale - animation.from.scale) * eased
            if t >= 1 {
                mainFeedback.translate_y = animation.target.translate_y
                mainFeedback.scale = animation.target.scale
                mainAnimation = nil
            }
        }
        if let animation = mainBrightnessAnimation {
            let t = progress(animation.start)
            mainFeedback.brightness = animation.from
                + (animation.target - animation.from) * NativeMotion.ease(spec.timing, t)
            if t >= 1 { mainFeedback.brightness = animation.target; mainBrightnessAnimation = nil }
        }
    }

    private func applyMainActionPose() {
        guard popsIcon else { return }
        wantsLayer = true
        guard let layer else { return }
        let pose = MotionKeyframes.Frame(offset: 0, opacity: 1,
            translateY: mainFeedback.translate_y, scale: mainFeedback.scale)
        let hold = CABasicAnimation(keyPath: "transform")
        hold.fromValue = NSValue(caTransform3D: NativeMotion.transform(pose, layer: layer,
            down: superview?.isFlipped == true ? 1 : -1))
        hold.toValue = hold.fromValue; hold.duration = 0
        hold.fillMode = .both; hold.isRemovedOnCompletion = false
        layer.add(hold, forKey: "preview-main-action-pose")
    }

    /// CSS brightness multiplies drawn sRGB channels, not alpha or glass fill selection.
    private func mainActionColor(_ color: NSColor) -> NSColor {
        guard popsIcon, mainFeedback.brightness != 1,
              let rgb = color.usingColorSpace(.sRGB) else { return color }
        let factor = CGFloat(mainFeedback.brightness)
        return NSColor(srgbRed: min(1, rgb.redComponent * factor),
            green: min(1, rgb.greenComponent * factor), blue: min(1, rgb.blueComponent * factor),
            alpha: rgb.alphaComponent)
    }

    /// Keep the held pose centred as Edit morphs between an icon and a pill.
    private func applyIconHoverPose() {
        guard kind == .close || kind == .trash || kind == .edit, let layer else { return }
        // Transform only presentation: the hit target and tooltip stay fixed.
        let key = "preview-icon-hover-pose"
        guard iconHover != 0 else { layer.removeAnimation(forKey: key); return }
        let pose = MotionKeyframes.Frame(offset: 0, opacity: 1, translateY: -iconHover,
                                         scale: 1 + 0.04 * iconHover)
        // AppKit owns a backing layer's model transform and can reset it
        // during display. Hold this sampled pose in presentation instead.
        let hold = CABasicAnimation(keyPath: "transform")
        hold.fromValue = NSValue(caTransform3D: NativeMotion.transform(pose, layer: layer,
            down: superview?.isFlipped == true ? 1 : -1))
        hold.toValue = hold.fromValue
        hold.duration = 0
        hold.fillMode = .both; hold.isRemovedOnCompletion = false
        layer.add(hold, forKey: key)
    }

    /// Rebuild the shadow for the current size. The present editor pill keeps
    /// its own accent glow (the button layer's shadow) instead.
    private func refreshBoxShadow() {
        guard let token = boxShadowToken, !(kind == .edit && editorPresent) else {
            BoxShadowLayers.remove(from: layer)
            return
        }
        wantsLayer = true
        guard let layer else { return }
        BoxShadowLayers.install(tokens.shadow(token), on: layer, bounds: bounds, radius: tokens.number("r-md"))
    }

    @objc private func activate() {
        guard isEnabled, (superview as? MiniPreviewCardView)?.isExiting != true else { return }
        if kind == .edit { editorJustOpened = true; needsDisplay = true }
        actionBlock()
    }

    /// Shipping `thumbnail-action-pop`: the glyph scales and fades in.
    func popIcon() {
        guard window?.isVisible == true, !NativeMotion.reduceMotion else { return }
        iconPopStart = CACurrentMediaTime()
        startTicker(); needsDisplay = true
    }

    private func startTicker() {
        guard ticker == nil else { return }
        let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in self?.tick() }
        RunLoop.main.add(timer, forMode: .common); ticker = timer
    }

    /// Advance self-drawn motion; the ticker stops once all transitions rest.
    private func tick() {
        let now = CACurrentMediaTime()
        var running = false
        if mainAnimation != nil || mainBrightnessAnimation != nil {
            sampleMainAction(at: now); applyMainActionPose(); needsDisplay = true
            running = mainAnimation != nil || mainBrightnessAnimation != nil
        }
        if let hover = iconHoverAnimation {
            let spec = NativeMotion.transition(kind == .edit ? "preview_editor_hover" : "preview_icon_hover", tokens: tokens)
            let elapsed = now - hover.start
            if spec.duration > 0, elapsed < spec.duration {
                iconHover = hover.from + (hover.target - hover.from) * NativeMotion.ease(spec.timing, elapsed / spec.duration)
                running = true
            } else {
                iconHover = hover.target; iconHoverAnimation = nil
            }
            needsDisplay = true
        }
        if let morph = morphAnimation {
            let elapsed = now - morph.start
            func value(_ name: String, from: Double) -> Double {
                let spec = NativeMotion.transition(name, tokens: tokens)
                guard spec.duration > 0, elapsed < spec.duration else { return morph.target }
                return from + (morph.target - from) * NativeMotion.ease(spec.timing, elapsed / spec.duration)
            }
            morphWidth = value("preview_minimize_morph", from: morph.width)
            morphSwap = value("preview_minimize_swap", from: morph.swap)
            if morphWidth == morph.target && morphSwap == morph.target {
                morphAnimation = nil
            } else {
                running = true
            }
            layoutMorph()
        }
        if let morph = editorMorph, let rest = editorRestFrame {
            let spec = NativeMotion.transition("preview_editor_morph", tokens: tokens)
            let elapsed = now - morph.start
            let progress = spec.duration > 0 ? min(1, elapsed / spec.duration) : 1
            let width = morph.from + (morph.target - morph.from) * CGFloat(NativeMotion.ease(spec.timing, progress))
            frame = NSRect(x: growsFromTrailingEdge ? rest.maxX - width : rest.minX,
                           y: rest.minY, width: width, height: rest.height)
            if progress < 1 { running = true } else { editorMorph = nil }
            needsDisplay = true
        }
        if let start = iconPopStart {
            if now - start < NativeMotion.duration("preview_action_icon_pop", tokens: tokens) {
                running = true
            } else {
                iconPopStart = nil
            }
            needsDisplay = true
        }
        if !running { ticker?.invalidate(); ticker = nil }
    }
    override var isHidden: Bool {
        didSet {
            guard isHidden, !oldValue else { return }
            // Hidden chrome cannot stay hovered or keep its tip on screen.
            hovered = false; editorJustOpened = false
            iconHover = 0; iconHoverAnimation = nil
            updateMainActionFeedback()
            tooltipChanged?(self, false)
        }
    }

    /// Shipping `.thumbnail-editor-control`: the compact Edit icon, or while an
    /// editor shows this capture the "In editor" pill, widening away from its
    /// corner over the shipping morph. Leaving ignores clicks.
    func setEditorPhase(_ phase: UInt32, animated: Bool, continuing previous: MiniPreviewButton? = nil) {
        guard kind == .edit else { return }
        editorPhase = phase
        let rest = editorRestFrame ?? frame
        editorRestFrame = rest
        let width = editorPresent ? pillWidth() : rest.width
        let next = NSRect(x: growsFromTrailingEdge ? rest.maxX - width : rest.minX,
                          y: rest.minY, width: width, height: rest.height)
        let idle = phase == UInt32(CAPTURES_EDITOR_PHASE_IDLE)
        let lingering = phase == UInt32(CAPTURES_EDITOR_PHASE_LINGERING)
        tooltipText = idle || lingering ? "Edit" : nil
        isEnabled = phase != UInt32(CAPTURES_EDITOR_PHASE_LEAVING)
        setAccessibilityLabel(String(cString: captures_preview_editor_label_v1(phase, true, false)))
        // `0 0 14px rgba(accent, .2)` glow around the present pill.
        wantsLayer = true
        layer?.shadowColor = tokens.color("theme-accent").cgColor
        layer?.shadowRadius = 7
        layer?.shadowOffset = .zero
        layer?.shadowOpacity = editorPresent ? 0.2 : 0
        refreshBoxShadow()
        applyIconHover()
        let morph = NativeMotion.transition("preview_editor_morph", tokens: tokens)
        if animated, window?.isVisible == true, morph.duration > 0, frame != next {
            editorMorph = (CACurrentMediaTime(), frame.width, width)
            startTicker()
        } else if let previous, let motion = previous.editorMorph, morph.duration > 0 {
            editorMorph = motion
            let carriedWidth = previous.frame.width
            frame = NSRect(x: growsFromTrailingEdge ? rest.maxX - carriedWidth : rest.minX,
                           y: rest.minY, width: carriedWidth, height: rest.height)
            startTicker()
        } else {
            editorMorph = nil
            frame = next
        }
        if let previous { editorJustOpened = previous.editorJustOpened }
        if showsTooltip { tooltipChanged?(self, true) } else { tooltipChanged?(self, false) }
        needsDisplay = true
    }

    private var pillFont: NSFont { .capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold) }

    private func pillWidth() -> CGFloat {
        func measure(_ text: String) -> Double {
            Double(NSAttributedString(string: text, attributes: [.font: pillFont]).size().width)
        }
        return CGFloat(captures_preview_editor_pill_width_v1(measure("In editor"),
                                                            measure("Show in editor")))
    }
    override func updateTrackingAreas() {
        if let tracking { removeTrackingArea(tracking) }
        var options: NSTrackingArea.Options = [.mouseEnteredAndExited, .activeAlways, .inVisibleRect]
        if popsIcon { options.insert(.enabledDuringMouseDrag) }
        tracking = NSTrackingArea(rect: .zero, options: options,
                                  owner: self, userInfo: nil)
        addTrackingArea(tracking!); super.updateTrackingAreas()
    }
    override func mouseDown(with event: NSEvent) {
        guard popsIcon, isEnabled else { super.mouseDown(with: event); return }
        // CSS :active persists while dragging outside and back in. AppKit still
        // owns tracking and action dispatch; this flag only holds the drawing.
        mainPointerPressed = true; updateMainActionFeedback()
        defer { mainPointerPressed = false; updateMainActionFeedback() }
        super.mouseDown(with: event)
    }
    override func mouseEntered(with event: NSEvent) {
        hovered = true; applyIconHover(); applyHoverShape(); updateMainActionFeedback(); needsDisplay = true
        tooltipChanged?(self, showsTooltip)
    }
    override func mouseExited(with event: NSEvent) {
        hovered = false; editorJustOpened = false; applyIconHover(); applyHoverShape(); updateMainActionFeedback(); needsDisplay = true
        tooltipChanged?(self, showsTooltip)
    }
    private func applyIconHover() {
        guard boxShadowToken == "shadow-sm" else { return }
        let target: Double = hovered && isEnabled && !isHidden ? 1 : 0
        let spec = NativeMotion.transition(kind == .edit ? "preview_editor_hover" : "preview_icon_hover", tokens: tokens)
        if isEnabled, !isHidden, window?.isVisible == true, spec.duration > 0, iconHover != target {
            iconHoverAnimation = (CACurrentMediaTime(), iconHover, target)
            startTicker()
        } else {
            iconHover = target; iconHoverAnimation = nil
        }
    }

    /// Shipping `.icon-button.delete:hover` uses white on the signal fill,
    /// not the ordinary raised-glass hover used by Close and Edit.
    var chromeBackground: NSColor {
        if popsIcon { return mainActionColor(tokens.color(primary ? "theme-accent" : "glass-strong")) }
        if primary { return tokens.color("theme-accent") }
        if boxShadowToken == "shadow-sm" {
            let rest = tokens.color("glass-strong")
            return rest.blended(withFraction: isEnabled ? iconHover : 0,
                                of: tokens.color(kind == .trash ? "theme-signal" : "glass-raised")) ?? rest
        }
        return tokens.color(hovered || cell?.isHighlighted == true ? "glass-raised" : "glass-strong")
    }
    var chromeForeground: NSColor {
        if popsIcon { return mainActionColor(tokens.color(primary ? "theme-accent-ink" : "glass-text")) }
        if primary { return tokens.color("theme-accent-ink") }
        if kind == .trash {
            let rest = tokens.color("theme-signal-text")
            return rest.blended(withFraction: isEnabled ? iconHover : 0, of: .white) ?? rest
        }
        return tokens.color("glass-text")
    }
    override func becomeFirstResponder() -> Bool {
        let result = super.becomeFirstResponder()
        if result { focused = true; applyHoverShape(); (superview as? MiniPreviewCardView)?.focusWithinChanged(); tooltipChanged?(self, showsTooltip) }
        needsDisplay = true; return result
    }
    override func resignFirstResponder() -> Bool {
        let result = super.resignFirstResponder()
        if result {
            focused = false
            if !hovered { editorJustOpened = false }
            applyHoverShape(); (superview as? MiniPreviewCardView)?.focusWithinChanged(); tooltipChanged?(self, showsTooltip)
        }
        needsDisplay = true; return result
    }
    private func applyHoverShape() {
        guard hoverLabel != nil else { return }
        let rest = restFrame ?? frame
        restFrame = rest
        let target: Double = showsHoverLabel ? 1 : 0
        if hoverLabelOverride != nil {
            morphAnimation = nil; morphWidth = target; morphSwap = target
            layoutMorph()
            return
        }
        let morph = NativeMotion.transition("preview_minimize_morph", tokens: tokens)
        if window?.isVisible == true, morph.duration > 0, morphWidth != target || morphSwap != target {
            if morphAnimation?.target != target {
                morphAnimation = (CACurrentMediaTime(), morphWidth, morphSwap, target)
            }
            startTicker()
        } else {
            morphAnimation = nil; morphWidth = target; morphSwap = target
        }
        layoutMorph()
    }

    /// Width between the resting icon and the hover pill, growing inward from
    /// the pile's screen edge.
    private func layoutMorph() {
        guard let rest = restFrame else { return }
        let width = rest.width + (max(hoverWidth, rest.width) - rest.width) * CGFloat(morphWidth)
        let next = NSRect(x: growsFromTrailingEdge ? rest.maxX - width : rest.minX,
                          y: rest.minY, width: width, height: rest.height)
        if frame != next { frame = next }
        needsDisplay = true
    }

    /// The morphing Collapse control: the stack icon slides toward the pile
    /// edge and fades as the label arrives from it (`--thumbnail-minimize-slide`).
    private func drawMorph(_ label: String) {
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5),
                                xRadius: tokens.number("r-md"), yRadius: tokens.number("r-md"))
        tokens.color("glass-strong").setFill(); path.fill()
        tokens.color("glass-border").setStroke(); path.stroke()
        NSGraphicsContext.saveGraphicsState()
        NSBezierPath(rect: bounds).addClip()
        let slide: CGFloat = growsFromTrailingEdge ? -1 : 1
        let swap = CGFloat(morphSwap)
        let restWidth = restFrame?.width ?? bounds.height
        let restMidX = growsFromTrailingEdge ? bounds.width - restWidth / 2 : restWidth / 2
        if swap < 1 {
            let side = 16 * (1 - 0.2 * swap)
            tokens.color("glass-text").withAlphaComponent(1 - swap).setStroke()
            drawIcon(in: NSRect(x: restMidX - side / 2 - 8 * slide * swap,
                                y: (bounds.height - side) / 2, width: side, height: side))
        }
        if swap > 0 {
            let text = NSAttributedString(string: label, attributes: [
                .font: NSFont.capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold),
                .foregroundColor: tokens.color("glass-text").withAlphaComponent(swap)])
            let size = text.size()
            text.draw(at: NSPoint(x: (bounds.width - size.width) / 2 + 4 * slide * (1 - swap),
                                  y: (bounds.height - size.height) / 2))
        }
        NSGraphicsContext.restoreGraphicsState()
        if focused {
            tokens.color("theme-accent").setStroke()
            let focus = NSBezierPath(roundedRect: bounds.insetBy(dx: 2, dy: 2), xRadius: 5, yRadius: 5)
            focus.lineWidth = 2; focus.stroke()
        }
    }
    /// Shipping `backdrop-filter: blur(12px)`: the blurred card media behind
    /// a card control, sized to the card. The stack toolbar sits over the
    /// transparent window, where the webview had nothing to blur.
    var backdrop: (() -> NSImage?)? { didSet { needsDisplay = true } }

    private func drawBackdrop() {
        guard let card = superview, let image = backdrop?() else { return }
        let radius = kind == .edit && editorPresent ? bounds.height / 2 : tokens.number("r-md")
        NSGraphicsContext.saveGraphicsState()
        NSBezierPath(roundedRect: bounds, xRadius: radius, yRadius: radius).addClip()
        image.draw(in: convert(card.bounds, from: card), from: .zero, operation: .sourceOver,
                   fraction: 1, respectFlipped: true, hints: nil)
        NSGraphicsContext.restoreGraphicsState()
    }

    override func draw(_ dirtyRect: NSRect) {
        drawBackdrop()
        if kind == .edit && editorPresent { drawEditorPill(); return }
        let radius = tokens.number("r-md")
        let path = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5),
                                xRadius: radius, yRadius: radius)
        if let hoverLabel, morphWidth > 0 || morphSwap > 0 {
            drawMorph(hoverLabel)
            return
        }
        let pressed = mainPointerPressed || cell?.isHighlighted == true
        chromeBackground.setFill()
        path.fill()
        if popsIcon && isEnabled {
            drawTactileSurface(in: path, radius: radius, tokens: tokens,
                               primary: primary, hovered: hovered, pressed: pressed,
                               isFlipped: isFlipped)
        }
        let borderColor = primary
            ? (popsIcon ? NSColor.black.withAlphaComponent(0.24) : NSColor.clear)
            : tokens.color(hovered && popsIcon ? "glass-border-strong" : "glass-border")
        mainActionColor(borderColor).setStroke(); path.stroke()
        let color = chromeForeground
        color.setStroke(); color.setFill()
        var iconX: CGFloat = 6
        if !title.isEmpty && bounds.width > 40 {
            let text = NSAttributedString(string: title, attributes: [.font: NSFont.capturesUI(ofSize: tokens.number("text-xs"), weight: .semibold), .foregroundColor: color])
            let size = text.size()
            let gap = tokens.number("s-3")
            iconX = (bounds.width - size.width - gap - 16) / 2
            text.draw(at: NSPoint(x: iconX + 16 + gap, y: (bounds.height - size.height) / 2))
        }
        // A new main-action glyph pops in from 65 % at a quarter opacity.
        let pop = iconPopStart.flatMap {
            NativeMotion.pose("preview_action_icon_pop", at: CACurrentMediaTime() - $0, tokens: tokens)
        }
        let side = 16 * CGFloat(pop?.scale ?? 1)
        color.withAlphaComponent(CGFloat(pop?.opacity ?? 1)).setStroke()
        drawIcon(in: NSRect(x: iconX + (16 - side) / 2, y: (bounds.height - side) / 2,
                            width: side, height: side))
        if window?.firstResponder === self {
            mainActionColor(tokens.color("theme-accent")).setStroke(); let focus = NSBezierPath(roundedRect: bounds.insetBy(dx: 2, dy: 2), xRadius: 5, yRadius: 5); focus.lineWidth = 2; focus.stroke()
        }
    }
    /// `.thumbnail-editor-control.is-present`: an accent-outlined glass pill
    /// that fills with the accent and offers "Show in editor" on hover/focus.
    private func drawEditorPill() {
        let offersAction = (hovered || focused) && !editorJustOpened
        let radius = bounds.height / 2
        let pill = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5),
                                xRadius: radius - 0.5, yRadius: radius - 0.5)
        let accent = tokens.color("theme-accent")
        // Solid glass: the pill rests over the thumbnail without the hover veil.
        (offersAction ? accent : tokens.color("glass-strong-solid")).setFill(); pill.fill()
        if !offersAction {
            accent.withAlphaComponent(0.72).setStroke(); pill.lineWidth = 1; pill.stroke()
        }
        let color = tokens.color(offersAction ? "theme-accent-ink" : "theme-accent-text")
        color.setStroke(); color.setFill()
        // Padding `3px 9px 3px 7px` inside a 1 px border; an 11 pt icon at 2.2 units.
        // The pill fits "Show in editor", so the shorter "In editor" centres
        // with its icon instead of leaving a gap on the right.
        let text = NSAttributedString(string: editorLabel, attributes: [
            .font: pillFont, .foregroundColor: color])
        let group = 11 + 5 + ceil(text.size().width)
        let icon = NSRect(x: max(8, floor((bounds.width - group) / 2)), y: (bounds.height - 11) / 2,
                          width: 11, height: 11)
        drawIcon(in: icon, lineWidth: 2.2)
        NSGraphicsContext.saveGraphicsState()
        NSBezierPath(rect: bounds.insetBy(dx: 1, dy: 1)).addClip()
        text.draw(at: NSPoint(x: icon.maxX + 5, y: (bounds.height - text.size().height) / 2))
        NSGraphicsContext.restoreGraphicsState()
        if window?.firstResponder === self {
            tokens.color("theme-accent").setStroke()
            let focus = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1),
                                     xRadius: radius - 1, yRadius: radius - 1)
            focus.lineWidth = 2; focus.stroke()
        }
    }

    private func drawIcon(in r: NSRect, lineWidth: CGFloat = 1.8) {
        ShippingIcons.stroke(kind.iconName, in: r,
                             width: kind == .collapse ? lineWidth * 1.5 : lineWidth,
                             flipped: isFlipped)
    }
}

/// Shipping `.clipboard-confirmation`: shown while the clipboard still holds
/// this capture, when the Copy action is hidden.
final class MiniPreviewClipboardChip: NSView {
    static let title = "Copied to clipboard"
    private let tokens: Tokens

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        setAccessibilityElement(true); setAccessibilityRole(.staticText)
        setAccessibilityLabel(Self.title)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    private var text: NSAttributedString {
        NSAttributedString(string: Self.title, attributes: [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold),
            .foregroundColor: NSColor(srgbRed: 0xea / 255, green: 1, blue: 0xf0 / 255, alpha: 1)])
    }

    override var intrinsicContentSize: NSSize {
        let size = text.size()
        return NSSize(width: ceil(tokens.number("s-4") * 2 + 12 + tokens.number("s-2") + size.width),
                      height: ceil(max(size.height, 12) + 6))
    }

    override func draw(_ dirtyRect: NSRect) {
        let pill = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5),
                                xRadius: bounds.height / 2, yRadius: bounds.height / 2)
        NSColor(srgbRed: 10 / 255, green: 22 / 255, blue: 15 / 255, alpha: 0.9).setFill(); pill.fill()
        NSColor(srgbRed: 53 / 255, green: 163 / 255, blue: 93 / 255, alpha: 0.55).setStroke()
        pill.lineWidth = 1; pill.stroke()
        let icon = NSRect(x: tokens.number("s-4"), y: (bounds.height - 12) / 2, width: 12, height: 12)
        NSColor(srgbRed: 0x7f / 255, green: 0xd7 / 255, blue: 0x9c / 255, alpha: 1).setStroke()
        ShippingIcons.stroke("check", in: icon, width: 2.4, flipped: isFlipped)
        let label = text
        label.draw(at: NSPoint(x: icon.maxX + tokens.number("s-2"),
                               y: (bounds.height - label.size().height) / 2))
    }
}

final class MiniPreviewCardView: NSView, NSDraggingSource {
    static let savedFeedbackDuration: TimeInterval = 1
    private let tokens: Tokens
    fileprivate let mirrored: Bool
    private let imageView: MiniPreviewImageView
    /// `.thumbnail-media`: clips the hover blur and scale to the rounded card.
    private let mediaClip = NSView()
    /// `brightness(.5)` over opaque media, as a black layer at 50%.
    private let mediaDim = NSView()
    /// `.thumbnail-editor-active` ring outside the card edge.
    private let editorRing = CALayer()
    private let depthShade = NSView()
    /// The hovered pile's `0 0 0 1px rgba(accent, .55), 0 0 22px rgba(accent, .28)`.
    private let pileGlow = CALayer()
    /// Rear pile media blur radius (`pose × 1.15px`, `× 0.75px` fanned).
    private(set) var depthBlurRadius: Double = 0
    var pileGlowOpacity: Float { pileGlow.opacity }
    /// `thumbnail-capture-highlight`: the accent outline a new card fades out.
    private let highlightRing = CALayer()
    private let sizeLabel: MiniPreviewChipLabel
    /// `.thumbnail-meta .warning` beside the metadata.
    private let warningLabel = MiniPreviewChipLabel(labelWithString: "")
    private let status = NSTextField(labelWithString: "")
    private var actionButtons: [MiniPreviewButton] = []
    private var saveButton: MiniPreviewButton?
    private var copyButton: MiniPreviewButton?
    private var closeButton: MiniPreviewButton?
    private var editButton: MiniPreviewButton?
    private let clipboardChip: MiniPreviewClipboardChip
    /// The clipboard still holds this capture: Copy hides and the chip shows.
    private(set) var clipboardCurrent = false
    /// Surviving cards keep the chip's entrance age when the panel rebuilds.
    private(set) var clipboardArrivedAt: CFTimeInterval?
    /// The last copy of this capture failed ("Clipboard unavailable").
    var copyFailed = false { didSet { updateWarning() } }
    /// The shown warning chip, for tests and accessibility checks.
    /// The warning shipping picks for this card, whether or not hover chrome
    /// currently covers the metadata row it sits in.
    var warningText: String? { warningLabel.stringValue.isEmpty ? nil : warningLabel.stringValue }
    /// Locked while an exit plays: no hover, focus or clicks.
    private(set) var isExiting = false
    /// The capture highlight is still fading.
    var isHighlighting: Bool { highlightRing.animation(forKey: "preview-capture-highlight") != nil }
    private var savedFeedbackSince: CFTimeInterval?
    private var savedFeedbackToken = 0
    private var highlightToken = 0
    private var saved = false
    private var tracking: NSTrackingArea?
    private var compact = false
    private var chromeVisible = false
    private var pointerInside = false
    /// Shared editor presence phase (`CAPTURES_EDITOR_PHASE_*`).
    private(set) var editorPhase = UInt32(CAPTURES_EDITOR_PHASE_IDLE)
    private var editorPinned: Bool { editorPhase != UInt32(CAPTURES_EDITOR_PHASE_IDLE) }
    private var backdrops: [String: NSImage] = [:]
    /// The stack's stale-pointer lock: hover waits for real pointer movement.
    var isHoverLocked: () -> Bool = { false }
    /// Shipping hover media treatment is applied (blur, brightness, scale).
    private(set) var mediaHovered = false
    /// Target Gaussian radius of the media's Core Image blur filter.
    private(set) var mediaBlurRadius: Double = 0
    var mediaDimOpacity: CGFloat { mediaDim.alphaValue }
    var mediaScale: CGFloat { mediaClip.bounds.width > 0 ? imageView.frame.width / mediaClip.bounds.width : 1 }
    var editorRingOpacity: Float { editorRing.opacity }
    var iconButtons: [MiniPreviewButton] { actionButtons.filter { $0.tooltipText != nil || $0.kind == .edit } }
    var editControl: MiniPreviewButton? { editButton }
    private var press: NSPoint?
    private var pressEvent: NSEvent?
    private(set) var fileDragStarted = false
    var preparedDragPath: String?
    var dragEnded: ((NSPoint, NSDragOperation) -> Void)?
    /// A file drag of this card began (`MiniPreviewController.beginDragOut`).
    var dragBegan: (() -> Void)?
    /// How the slot shows while the file is out (`preview_drag_style`), or
    /// nil at rest.
    private(set) var dragPose: CapturesPreviewDragPose?
    private var dragOverlay: MiniPreviewDragOverlay?
    /// Carried up or down the stack: no hover chrome, raised, `lift` 0…1.
    var carrying = false { didSet { if carrying != oldValue { refreshChrome() } } }
    private var reorderLift: CGFloat = 0
    /// The press's gesture: undecided, reordering the stack, or settled
    /// (a file drag, or nothing more this press).
    private enum Gesture { case none, pressed, reorder, done }
    private var gesture = Gesture.none
    /// The stack's reorder: begin (false when it can't reorder now), move
    /// (points down from the press, pointer in window; true when the pointer
    /// left the stack and the gesture becomes a file drag), end (cancelled).
    var reorderBegan: () -> Bool = { false }
    var reorderMoved: (CGFloat, NSPoint) -> Bool = { _, _ in false }
    var reorderEnded: (Bool) -> Void = { _ in }
    var stackCount: () -> Int = { 1 }
    var isOutboundFileDragEnabled: Bool { !compact && preparedDragPath != nil }
    private(set) var artifactID: String
    var hasVisibleLabels: Bool { !sizeLabel.isHidden || !status.isHidden }
    /// When the size label's expand reveal starts (layer time), while it plays.
    var labelRevealBeginTime: CFTimeInterval? {
        sizeLabel.layer?.animation(forKey: "preview-labels-reveal")?.beginTime
    }
    override var isFlipped: Bool { true }

    /// Keeps the collapsed pile's pose: see `MiniPreviewCardLayer`.
    override func makeBackingLayer() -> CALayer { MiniPreviewCardLayer() }

    init(frame: NSRect, artifactID: String, image: NSImage, tokens: Tokens,
         width: Int, height: Int, sizeBytes: UInt64 = 0, saved: Bool, rightAnchor: Bool,
         copy: @escaping () -> Void, save: @escaping () -> Void,
         open: @escaping () -> Void, trash: @escaping () -> Void,
         dismiss: @escaping () -> Void, discard: @escaping () -> Void) {
        self.artifactID = artifactID; self.tokens = tokens
        self.mirrored = rightAnchor
        self.saved = saved
        imageView = MiniPreviewImageView(frame: frame, image: image)
        sizeLabel = MiniPreviewChipLabel(labelWithString: Self.metadata(sizeBytes: sizeBytes))
        clipboardChip = MiniPreviewClipboardChip(tokens: tokens)
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = tokens.color("glass-strong").cgColor
        layer?.cornerRadius = tokens.number("thumbnail-card-radius")
        layer?.borderWidth = 1; layer?.borderColor = tokens.color("glass-border").cgColor

        mediaClip.frame = bounds; mediaClip.wantsLayer = true
        mediaClip.layer?.cornerRadius = tokens.number("thumbnail-card-radius")
        mediaClip.layer?.masksToBounds = true
        mediaClip.setAccessibilityElement(false)
        addSubview(mediaClip)
        imageView.frame = mediaClip.bounds
        imageView.wantsLayer = true
        imageView.layerUsesCoreImageFilters = true
        if let blur = CIFilter(name: "CIGaussianBlur") {
            blur.setDefaults(); blur.setValue(0, forKey: kCIInputRadiusKey); blur.name = "blur"
            imageView.layer?.filters = [blur]
        }
        imageView.setAccessibilityLabel("Screenshot thumbnail")
        mediaClip.addSubview(imageView)
        mediaDim.frame = mediaClip.bounds; mediaDim.wantsLayer = true
        mediaDim.layer?.backgroundColor = NSColor.black.cgColor
        mediaDim.alphaValue = 0; mediaDim.setAccessibilityElement(false)
        mediaClip.addSubview(mediaDim)

        depthShade.frame = bounds; depthShade.wantsLayer = true
        depthShade.layer?.cornerRadius = tokens.number("thumbnail-card-radius")
        depthShade.isHidden = true; depthShade.setAccessibilityElement(false)
        addSubview(depthShade)

        let inset: CGFloat = 8
        Self.makeChip(sizeLabel); Self.makeChip(warningLabel)
        sizeLabel.font = .capturesUI(ofSize: tokens.number("text-2xs")); sizeLabel.textColor = tokens.color("glass-text")
        // Shipping `.thumbnail-meta > span`: 3 px × `--s-3` padding at 1.3 line height.
        let metadataWidth = ceil(sizeLabel.attributedStringValue.size().width) + Self.chipPadding * 2
        sizeLabel.frame = NSRect(x: inset, y: bounds.height - inset - Self.chipHeight,
                                  width: min(metadataWidth, bounds.width - inset * 2), height: Self.chipHeight)
        styleLabelBacking(sizeLabel); addSubview(sizeLabel)
        // `.thumbnail-meta > span`: `backdrop-filter: blur(8px)` under the fill.
        for chip in [sizeLabel, warningLabel] {
            chip.backdrop = { [weak self] in self?.mediaBackdrop(radius: 8) }
        }
        warningLabel.font = .capturesUI(ofSize: tokens.number("text-2xs"))
        warningLabel.textColor = tokens.color("theme-accent-text")
        warningLabel.alignment = .center
        styleLabelBacking(warningLabel); warningLabel.isHidden = true; addSubview(warningLabel)
        let chipSize = clipboardChip.intrinsicContentSize
        clipboardChip.frame = NSRect(x: bounds.width - inset - chipSize.width,
                                     y: bounds.height - inset - chipSize.height,
                                     width: chipSize.width, height: chipSize.height)
        clipboardChip.isHidden = true; addSubview(clipboardChip)
        status.frame = NSRect(x: bounds.width - 126, y: bounds.height - 25, width: 118, height: 17)
        status.alignment = .right; status.lineBreakMode = .byTruncatingTail
        status.font = .capturesUI(ofSize: tokens.number("text-sm"))
        status.textColor = tokens.color("glass-text-muted"); styleLabelBacking(status)
        status.isHidden = true; addSubview(status)

        let gap = tokens.number("s-3")
        let outerX = mirrored ? bounds.width - inset - 28 : inset
        let groupStart = mirrored && saved ? outerX - 28 - gap : outerX
        let close = addButton("Close", .close, x: groupStart, y: inset, action: dismiss)
        close.tooltipText = "Close"
        closeButton = close
        // Before a folder save Delete dissolves only the preview; after it,
        // Delete moves the export to the Trash.
        let delete = addButton("Delete", .trash, x: groupStart + (saved ? 28 + gap : 0), y: inset) { [weak self] in
            self?.saved == true ? trash() : discard()
        }
        delete.tooltipText = "Delete"
        let edit = addButton("Edit", .edit, x: mirrored ? inset : bounds.width - 36, y: inset, action: open)
        edit.tooltipText = "Edit"
        // The present pill widens away from the inner corner.
        edit.growsFromTrailingEdge = !mirrored
        editButton = edit
        let centerX = (bounds.width - 140) / 2
        let centerTop = (bounds.height - 64 - gap) / 2
        copyButton = addButton("Copy", .copy, x: centerX, y: centerTop, width: 140, action: copy)
        copyButton?.popsIcon = true
        let saveControl = addButton(saved ? "Show in Folder" : "Save file", saved ? .folder : .save,
                                    x: centerX, y: centerTop + 32 + gap, width: 140, primary: true, action: save)
        saveControl.popsIcon = true
        saveButton = saveControl
        setChromeVisible(false)
        // `0 0 0 2px rgba(accent, .9), 0 0 14px rgba(accent, .28)`, drawn under
        // the media so the glow shows only outside the card.
        let radius = tokens.number("thumbnail-card-radius")
        let accent = tokens.color("theme-accent")
        let accentRGB = Array(tokens.colors["theme-accent"]!.prefix(3))
        editorRing.frame = bounds.insetBy(dx: -2, dy: -2)
        editorRing.cornerRadius = radius + 2
        editorRing.borderWidth = 2
        editorRing.borderColor = accent.withAlphaComponent(0.9).cgColor
        BoxShadowLayers.install([BoxShadowLayer(x: 0, y: 0, blur: 14, spread: 0, color: accentRGB + [0.28])],
            on: editorRing, bounds: CGRect(x: 2, y: 2, width: bounds.width, height: bounds.height), radius: radius)
        editorRing.opacity = 0
        layer?.insertSublayer(editorRing, at: 0)
        // `0 0 0 1px rgba(accent, .85), 0 0 18px rgba(accent, .24)` over the card.
        highlightRing.frame = bounds
        highlightRing.cornerRadius = radius
        highlightRing.borderWidth = 1
        highlightRing.borderColor = accent.withAlphaComponent(0.85).cgColor
        BoxShadowLayers.install([BoxShadowLayer(x: 0, y: 0, blur: 18, spread: 0, color: accentRGB + [0.24])],
            on: highlightRing, bounds: bounds, radius: radius)
        highlightRing.opacity = 0
        layer?.addSublayer(highlightRing)
        if let layer {
            // `--thumbnail-card-shadow`, under everything the card draws.
            BoxShadowLayers.install(tokens.shadow("thumbnail-card-shadow"), on: layer, bounds: bounds, radius: radius)
            pileGlow.frame = bounds.insetBy(dx: -1, dy: -1)
            pileGlow.cornerRadius = radius + 1
            pileGlow.borderWidth = 1
            pileGlow.borderColor = accent.withAlphaComponent(0.55).cgColor
            let glowBounds = CGRect(x: 1, y: 1, width: bounds.width, height: bounds.height)
            pileGlow.shadowPath = BoxShadowLayers.roundedPath(glowBounds, radius: radius)
            pileGlow.shadowColor = accent.cgColor
            pileGlow.shadowOpacity = 0.28
            pileGlow.shadowRadius = 11
            pileGlow.shadowOffset = .zero
            let outside = CAShapeLayer()
            let cutout = CGMutablePath()
            cutout.addRect(pileGlow.bounds.insetBy(dx: -48, dy: -48))
            cutout.addPath(BoxShadowLayers.roundedPath(glowBounds, radius: radius))
            outside.frame = pileGlow.bounds
            outside.path = cutout
            outside.fillRule = .evenOdd
            pileGlow.mask = outside
            pileGlow.opacity = 0
            layer.insertSublayer(pileGlow, at: 0)
        }
        setAccessibilityRole(.group); setAccessibilityLabel("Screenshot mini preview")
    }

    /// Shipping `thumbnail-capture-highlight`: hold the outline for a second,
    /// then fade it. `startedAgo` resumes it on a rebuilt stack.
    /// The highlight ends on the main-queue clock, like the stack's exits and
    /// rebuilds. Core Animation's own removal of a finished animation is not
    /// guaranteed while the window server is not compositing the panel (an
    /// occluded panel, as on the self-hosted CI VM), and the card would then
    /// report a highlight forever.
    func playCaptureHighlight(startedAgo: Double = 0) {
        highlightToken &+= 1
        let token = highlightToken
        let seconds = NativeMotion.play("preview_capture_highlight", onLayer: highlightRing, down: 1,
                                        tokens: tokens, startedAgo: startedAgo,
                                        key: "preview-capture-highlight")
        guard seconds > 0 else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in
            guard let self, self.highlightToken == token else { return }
            self.highlightRing.removeAnimation(forKey: "preview-capture-highlight")
        }
    }

    /// Shipping `.thumbnail-meta .warning`: "Not in History" or "Clipboard
    /// unavailable" beside the metadata, which native captures reach only
    /// through a failed copy (History is written before a card appears).
    private func updateWarning() {
        let pointer: UnsafePointer<CChar>? = captures_preview_card_warning_v1(clipboardCurrent, true, copyFailed)
        let warning = pointer.map { String(cString: $0) }
        warningLabel.stringValue = warning ?? ""
        warningLabel.setAccessibilityLabel(warning)
        let width = ceil(warningLabel.attributedStringValue.size().width) + Self.chipPadding * 2
        warningLabel.frame = NSRect(x: sizeLabel.frame.maxX + tokens.number("s-3"), y: sizeLabel.frame.minY,
                                    width: min(width, max(0, bounds.width - sizeLabel.frame.maxX - 16)),
                                    height: sizeLabel.frame.height)
        let hidden = warning == nil || sizeLabel.isHidden || isExiting
        // An unchanged state leaves a running metadata fade alone.
        if warningLabel.isHidden != hidden { warningLabel.isHidden = hidden }
    }

    /// Clear all retains the presented media, including a partial hover/arrival.
    /// Individual Close/Delete keep the existing locked-hover treatment.
    func beginExit(preserveAppearance: Bool = false) {
        isExiting = true
        if preserveAppearance {
            CATransaction.begin(); CATransaction.setDisableActions(true)
            for view in [imageView as NSView, mediaDim] {
                guard let layer = view.layer else { continue }
                let current = layer.presentation() ?? layer
                let frame = current.frame
                let position = current.position, bounds = current.bounds
                let transform = current.transform, opacity = current.opacity
                let filters = current.filters?.map { ($0 as? CIFilter)?.copy() ?? $0 }
                layer.removeAllAnimations()
                // Freeze AppKit's model too; a later layout must not restore
                // the animator's hover target over this presentation snapshot.
                view.frame = frame; view.alphaValue = CGFloat(opacity)
                layer.position = position; layer.bounds = bounds
                layer.transform = transform; layer.opacity = opacity; layer.filters = filters
            }
            CATransaction.commit()
        } else {
            setMediaHovered(true, animated: false)
        }
        sizeLabel.isHidden = true; warningLabel.isHidden = true; status.isHidden = true
        actionButtons.forEach { $0.tooltipChanged?($0, false) }
    }

    /// `thumbnail-dismiss-streak`: the media stretches and smears into a
    /// horizontal motion blur inside its clip.
    func playDismissStreak(delay: Double, preserveAppearance: Bool = false) {
        guard let layer = imageView.layer,
              let spec = NativeMotion.catalog.keyframes["preview_dismiss_streak"] else { return }
        NativeMotion.play("preview_dismiss_streak", onLayer: layer, down: 1, tokens: tokens,
                          holdEnd: true, delay: delay, key: "preview-dismiss-streak",
                          preservePresentation: preserveAppearance)
        guard let streak = CIFilter(name: "CIMotionBlur") else { return }
        streak.setDefaults()
        streak.setValue(0, forKey: kCIInputRadiusKey)
        streak.setValue(0, forKey: kCIInputAngleKey)
        streak.name = "streak"
        layer.filters = (layer.filters ?? []) + [streak]
        let blur = CAKeyframeAnimation(keyPath: "filters.streak.inputRadius")
        // The existing base filters stay composed underneath the streak.
        blur.values = spec.frames.map { NSNumber(value: $0.offset == 0 ? 0 : $0.blur) }
        blur.keyTimes = spec.frames.map { NSNumber(value: $0.offset) }
        let timing = NativeMotion.timingFunction(spec.easing, tokens: tokens)
        blur.timingFunctions = Array(repeating: timing, count: spec.frames.count - 1)
        blur.duration = NativeMotion.seconds(spec.duration, tokens: tokens)
        blur.beginTime = layer.convertTime(CACurrentMediaTime(), from: nil) + delay
        blur.fillMode = .both
        blur.isRemovedOnCompletion = false
        layer.add(blur, forKey: "preview-dismiss-streak-blur")
    }

    /// `thumbnail-arrive`'s `filter: blur(3px → 0)` on the media, through a
    /// second Core Image Gaussian so the hover and depth blur keep their own
    /// radius. The filter is added for the arrival and removed once it lands.
    @discardableResult func playArrivalBlur(reduced: Bool = NativeMotion.reduceMotion) -> Bool {
        guard !reduced, let layer = imageView.layer,
              let arrive = CIFilter(name: "CIGaussianBlur") else { return false }
        arrive.setDefaults(); arrive.setValue(0, forKey: kCIInputRadiusKey); arrive.name = "arrive"
        let others = (layer.filters ?? []).filter { ($0 as? CIFilter)?.name != "arrive" }
        layer.filters = others + [arrive]
        CATransaction.begin()
        CATransaction.setCompletionBlock { [weak layer] in
            guard let layer, layer.animation(forKey: "preview-arrive-blur") == nil else { return }
            layer.filters = (layer.filters ?? []).filter { ($0 as? CIFilter)?.name != "arrive" }
        }
        let seconds = NativeMotion.playBlur("preview_card_arrive", onLayer: layer, filter: "arrive",
                                            tokens: tokens, key: "preview-arrive-blur", reduced: false)
        CATransaction.commit()
        if seconds == 0 { layer.filters = others }
        return seconds > 0
    }

    /// Show new media, such as an open editor's canvas, in place.
    func setMedia(_ image: NSImage) {
        imageView.image = image
        backdrops.removeAll()
        // Chrome backdrops show the media as presented.
        actionButtons.forEach { $0.needsDisplay = true }
        [sizeLabel, warningLabel].forEach { $0.needsDisplay = true }
    }

    /// The media as a dust source: cover-cropped to the card in its rounded
    /// rect, unfiltered (the chips carry the hover blur and brightness).
    func dustSource(scale: CGFloat) -> CGImage? {
        let image = imageView.image
        let width = Int((bounds.width * scale).rounded()), height = Int((bounds.height * scale).rounded())
        guard width > 0, height > 0, image.size.width > 0, image.size.height > 0,
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: width * 4, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        context.scaleBy(x: scale, y: scale)
        let radius = tokens.number("thumbnail-card-radius")
        let rect = CGRect(origin: .zero, size: bounds.size)
        context.addPath(CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil))
        context.clip()
        let cover = max(rect.width / image.size.width, rect.height / image.size.height)
        let size = NSSize(width: image.size.width * cover, height: image.size.height * cover)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
        image.draw(in: NSRect(x: (rect.width - size.width) / 2, y: (rect.height - size.height) / 2,
                              width: size.width, height: size.height),
                   from: .zero, operation: .copy, fraction: 1)
        NSGraphicsContext.restoreGraphicsState()
        return context.makeImage()
    }

    /// Centre of Delete, where the ash front starts.
    var deleteOrigin: CGPoint {
        let tables = PreviewMotionTables.shared
        let left = saved ? tables.deleteOriginAfterCloseX : tables.deleteOriginFirstX
        return CGPoint(x: mirrored ? bounds.width - left : left, y: tables.deleteOriginY)
    }

    /// The card as it looks at its Delete, for its dust: the solid glass
    /// fill, `media` (its hover look, card-sized at `scale`), then its
    /// outline and controls, cut to its crisp rounded rect, top row first.
    /// The chips are pieces of it, so the controls break apart with the card
    /// and its edge stays opaque where neighbouring pieces overlap.
    func dustLook(media: CGImage, scale: CGFloat) -> CGImage? {
        guard let layer else { return nil }
        let size = bounds.size
        let width = Int((size.width * scale).rounded()), height = Int((size.height * scale).rounded())
        guard width > 0, height > 0, let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: width * 4, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue) else { return nil }
        context.scaleBy(x: scale, y: scale)
        let rect = CGRect(origin: .zero, size: size)
        let radius = tokens.number("thumbnail-card-radius")
        context.addPath(CGPath(roundedRect: rect, cornerWidth: radius, cornerHeight: radius, transform: nil))
        context.clip()
        context.setFillColor(tokens.color("glass-strong-solid").cgColor)
        context.fill(rect)
        context.draw(media, in: rect)
        // The outline and controls, top-down, without the media or the fill.
        displayIfNeeded()
        let fill = layer.backgroundColor
        CATransaction.begin(); CATransaction.setDisableActions(true)
        mediaClip.layer?.isHidden = true; layer.backgroundColor = nil
        context.saveGState()
        context.translateBy(x: 0, y: size.height)
        context.scaleBy(x: 1, y: -1)
        layer.render(in: context)
        context.restoreGState()
        mediaClip.layer?.isHidden = false; layer.backgroundColor = fill
        CATransaction.commit()
        return context.makeImage()
    }

    /// The dust chips are the card, controls included, from the first
    /// frame: everything inside the card leaves at once, and only its
    /// shadow outside fades (`thumbnail-delete-frame-fade`, 0.5 s).
    func fadeForDust() {
        guard let layer else { return }
        CATransaction.begin(); CATransaction.setDisableActions(true)
        // Only what lies outside the card's rounded rect: its shadow.
        let mask = CAShapeLayer()
        let outside = CGMutablePath()
        outside.addRect(bounds.insetBy(dx: -64, dy: -64))
        outside.addPath(BoxShadowLayers.roundedPath(bounds, radius: tokens.number("thumbnail-card-radius")))
        mask.frame = bounds
        mask.path = outside
        mask.fillRule = .evenOdd
        layer.mask = mask
        CATransaction.commit()
        let duration = 0.5
        let fade = CAKeyframeAnimation(keyPath: "opacity")
        fade.values = [1, 0]
        fade.keyTimes = [0, 1]
        fade.timingFunctions = [CAMediaTimingFunction(controlPoints: 0.22, 0.1, 0.25, 1)]
        fade.duration = duration
        fade.fillMode = .forwards
        fade.isRemovedOnCompletion = false
        layer.add(fade, forKey: "preview-dust-source")
    }

    /// Shipping `backdrop-filter: blur(radius)` behind this card's chrome: the
    /// media as presented now, blurred again, sized to the card. Cached per
    /// radius, hover state and backing scale.
    func mediaBackdrop(radius: CGFloat) -> NSImage? {
        let scale = window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2
        let key = "\(radius) \(mediaHovered) \(scale)"
        if let cached = backdrops[key] { return cached }
        let image = MiniPreviewBackdrop.render(image: imageView.image,
            mediaFrame: convert(imageView.bounds, from: imageView), cardSize: bounds.size,
            radius: radius, hovered: mediaHovered, scale: scale)
        backdrops[key] = image
        return image
    }

    /// Shipping `.thumbnail-stack-minimized .thumbnail-media { filter: blur() }`
    /// on a compact card, through the media's Core Image Gaussian.
    func setDepthBlur(_ radius: Double, from start: Double? = nil, duration: Double = 0,
                      timing: CAMediaTimingFunction? = nil, delay: Double = 0) {
        guard let layer = imageView.layer else { return }
        let from = start ?? currentDepthBlur
        depthBlurRadius = radius
        layer.setValue(radius, forKeyPath: "filters.blur.inputRadius")
        guard duration > 0, window?.isVisible == true, from != radius else {
            layer.removeAnimation(forKey: "preview-depth-blur")
            return
        }
        let blur = CABasicAnimation(keyPath: "filters.blur.inputRadius")
        blur.fromValue = from; blur.toValue = radius
        blur.duration = duration
        blur.timingFunction = timing ?? CAMediaTimingFunction(name: .easeInEaseOut)
        // A staggered fan layer holds its old radius until its turn.
        blur.beginTime = layer.convertTime(CACurrentMediaTime(), from: nil) + delay
        blur.fillMode = .backwards
        layer.add(blur, forKey: "preview-depth-blur")
    }

    /// The media blur on screen now, mid-transition included.
    var currentDepthBlur: Double {
        (imageView.layer?.presentation()?.value(forKeyPath: "filters.blur.inputRadius") as? Double)
            ?? depthBlurRadius
    }

    /// The hovered pile's accent ring and glow, easing with the fan.
    func setPileGlow(_ visible: Bool, duration: Double, timing: CAMediaTimingFunction? = nil,
                     delay: Double = 0) {
        let target: Float = visible ? 1 : 0
        if duration > 0, window?.isVisible == true, pileGlow.opacity != target {
            let fade = CABasicAnimation(keyPath: "opacity")
            fade.fromValue = (pileGlow.presentation() ?? pileGlow).opacity
            fade.toValue = target
            fade.duration = duration
            fade.timingFunction = timing ?? CAMediaTimingFunction(name: .easeInEaseOut)
            fade.beginTime = pileGlow.convertTime(CACurrentMediaTime(), from: nil) + delay
            fade.fillMode = .backwards
            pileGlow.add(fade, forKey: "preview-pile-glow")
        }
        CATransaction.begin(); CATransaction.setDisableActions(true)
        pileGlow.opacity = target
        CATransaction.commit()
    }

    /// The compact depth shade eases with the stack's flight.
    func setDepthShade(visible: Bool, animated: Bool) {
        if animated { depthShade.animator().alphaValue = visible ? 1 : 0 } else { depthShade.alphaValue = visible ? 1 : 0 }
    }

    /// Apply the shared editor presence: the Edit control morphs into the
    /// "In editor" pill, stays pinned while leaving and lingering, and the card
    /// ring arrives over `0.22s ease` and eases out over the 550 ms leave.
    func setEditorPhase(_ phase: UInt32, animated: Bool, continuing previous: MiniPreviewCardView? = nil) {
        editorPhase = phase
        let survivor = !compact && previous?.compact == false && !NativeMotion.reduceMotion ? previous : nil
        editButton?.setEditorPhase(phase, animated: animated, continuing: survivor?.editButton)
        let present = phase == UInt32(CAPTURES_EDITOR_PHASE_PRESENT)
        let target: Float = present && !compact ? 1 : 0
        let spec = NativeMotion.transition(present ? "preview_editor_ring" : "preview_editor_ring_leave",
                                           tokens: tokens)
        let from = (editorRing.presentation() ?? editorRing).opacity
        editorRing.removeAnimation(forKey: "preview-editor-ring")
        if animated, window?.isVisible == true, spec.duration > 0, editorRing.opacity != target {
            let fade = CABasicAnimation(keyPath: "opacity")
            fade.fromValue = from
            fade.toValue = target
            fade.duration = spec.duration
            fade.timingFunction = spec.timing
            fade.beginTime = editorRing.convertTime(CACurrentMediaTime(), from: nil)
            editorRing.add(fade, forKey: "preview-editor-ring")
        } else if let survivor,
                  let fade = survivor.editorRing.animation(forKey: "preview-editor-ring")?.copy() as? CAAnimation {
            // CALayer returns an immutable animation; retime its owned copy.
            fade.beginTime = editorRing.convertTime(survivor.editorRing.convertTime(fade.beginTime, to: nil), from: nil)
            editorRing.add(fade, forKey: "preview-editor-ring")
        }
        CATransaction.begin(); CATransaction.setDisableActions(true)
        editorRing.opacity = target
        CATransaction.commit()
        if compact { editButton?.isHidden = true } else { setChromeVisible(chromeVisible, animated: animated) }
    }

    /// `html:not(.thumbnail-native-tracking) .thumbnail-card:hover img`: blur,
    /// darken and scale the media over its shipping transitions.
    private func setMediaHovered(_ requested: Bool, animated: Bool = true) {
        let hovered = requested
        guard hovered != mediaHovered else { return }
        mediaHovered = hovered
        // Chrome backdrops show the media as presented.
        actionButtons.forEach { $0.needsDisplay = true }
        let media = captures_preview_hover_media_v1()
        let live = animated && window?.isVisible == true
        let filter = NativeMotion.transition("preview_media_filter", tokens: tokens)
        let scaling = NativeMotion.transition("preview_media_scale", tokens: tokens)
        let radius = hovered ? media.blur : 0
        let from = mediaBlurRadius
        mediaBlurRadius = radius
        if let layer = imageView.layer {
            layer.setValue(radius, forKeyPath: "filters.blur.inputRadius")
            if live, filter.duration > 0 {
                let blur = CABasicAnimation(keyPath: "filters.blur.inputRadius")
                blur.fromValue = from; blur.toValue = radius
                blur.duration = filter.duration; blur.timingFunction = filter.timing
                layer.add(blur, forKey: "preview-media-blur")
            }
        }
        let dim = hovered ? CGFloat(1 - media.brightness) : 0
        let scale = hovered ? CGFloat(media.scale) : 1
        let size = NSSize(width: mediaClip.bounds.width * scale, height: mediaClip.bounds.height * scale)
        let scaled = NSRect(x: (mediaClip.bounds.width - size.width) / 2,
                            y: (mediaClip.bounds.height - size.height) / 2,
                            width: size.width, height: size.height)
        guard live else {
            mediaDim.alphaValue = dim; imageView.frame = scaled
            return
        }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = filter.duration; context.timingFunction = filter.timing
            mediaDim.animator().alphaValue = dim
        }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = scaling.duration; context.timingFunction = scaling.timing
            imageView.animator().frame = scaled
        }
    }

    /// Re-evaluate pointer hover after the stack's stale-pointer lock changes.
    func hoverLockChanged() { refreshChrome() }

    /// Shipping `:focus-within` matches only while the document has focus,
    /// so a card's (or its controls') keyboard focus counts only while the
    /// panel is key. Merely ordering the panel in makes its initial card
    /// first responder; that alone must not raise chrome.
    private var hasKeyFocusWithin: Bool {
        guard let window, window.isKeyWindow, let responder = window.firstResponder as? NSView else { return false }
        return responder.isDescendant(of: self)
    }

    /// A card moved into a rebuilt stack starts like a new one: outside the
    /// pointer, which may no longer be over its new frame, and without a
    /// settle that targets its old slot.
    fileprivate func resetForReuse() {
        layer?.removeAnimation(forKey: "preview-settle-position")
        pointerInside = false
        press = nil; pressEvent = nil
        carrying = false; setReorderLift(0); gesture = .none
        refreshChrome()
    }

    /// The frame origin the running settle's `toValue` lands on, set with it.
    fileprivate var settleLanding = NSPoint.zero

    /// The frame origin the card rests at: where its settle lands, or where it is.
    fileprivate var settledOrigin: NSPoint {
        layer?.animation(forKey: "preview-settle-position") == nil ? frame.origin : settleLanding
    }

    /// AppKit hit-tests clicks and tracks hover against the frame, but the
    /// settle slides only the layer: keep the frame where the slide draws the
    /// card. Lands it and returns false once the slide has ended.
    fileprivate func followSettle() -> Bool {
        guard let layer, let move = layer.animation(forKey: "preview-settle-position") as? CABasicAnimation,
              let from = (move.fromValue as? NSValue)?.pointValue,
              let to = (move.toValue as? NSValue)?.pointValue else { return false }
        let now = layer.convertTime(CACurrentMediaTime(), from: nil)
        let progress = move.duration > 0 ? min(1, max(0, (now - move.beginTime) / move.duration)) : 1
        let eased = progress < 1
            ? CGFloat(NativeMotion.ease(move.timingFunction ?? CAMediaTimingFunction(name: .linear), progress)) : 1
        // Measured from the landing, not the backing layer's position, which
        // is not usable while the card reattaches to a rebuilt stack.
        let origin = NSPoint(x: settleLanding.x + (from.x - to.x) * (1 - eased),
                             y: settleLanding.y + (from.y - to.y) * (1 - eased))
        CATransaction.begin(); CATransaction.setDisableActions(true)
        if origin != frame.origin { setFrameOrigin(origin) }
        if progress >= 1 { layer.removeAnimation(forKey: "preview-settle-position") }
        CATransaction.commit()
        return progress < 1
    }

    /// Pointer hover (once unlocked) or key-window focus within keeps chrome up.
    fileprivate func refreshChrome() {
        guard !isExiting else { return }
        // A card carried up the stack or out of it shows no chrome.
        let away = dragPose != nil || carrying || fileDragStarted
        setChromeVisible(!away && ((pointerInside && !isHoverLocked()) || hasKeyFocusWithin))
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func setStatus(_ value: String, detail: String? = nil) {
        status.stringValue = value
        status.isHidden = compact || value.isEmpty
        status.setAccessibilityLabel(value.isEmpty ? nil : value)
        status.toolTip = detail
    }

    static func metadata(sizeBytes: UInt64) -> String {
        guard let value = captures_preview_card_metadata_v1(sizeBytes) else { return "" }
        defer { captures_settings_free_v1(value) }
        return String(cString: value)
    }

    var metadataText: String { sizeLabel.stringValue }

    func setClipboardCurrent(_ current: Bool, startedAt: CFTimeInterval? = nil) {
        guard clipboardCurrent != current else { return }
        clipboardCurrent = current
        clipboardArrivedAt = current ? (startedAt ?? CACurrentMediaTime()) : nil
        // With Copy hidden, the remaining centered action sits at the card center.
        let gap = tokens.number("s-3")
        saveButton?.frame.origin.y = current ? (bounds.height - 32) / 2
            : (bounds.height - 64 - gap) / 2 + 32 + gap
        copyButton?.isHidden = compact || !chromeVisible || current
        clipboardChip.isHidden = compact || !current
        // `clipboard-confirmation-arrive`; a returning Copy remounts its glyph.
        let elapsed = clipboardArrivedAt.map { CACurrentMediaTime() - $0 } ?? 0
        if current && !compact {
            clipboardChip.wantsLayer = true
            if elapsed < NativeMotion.duration("preview_clipboard_chip_arrive", tokens: tokens) {
                NativeMotion.play("preview_clipboard_chip_arrive", on: clipboardChip, tokens: tokens,
                                  startedAgo: elapsed, key: "preview-clipboard-arrive")
            }
        } else if !current {
            copyButton?.popIcon()
        }
        updateWarning()
    }

    /// Brief shipping "Saved" confirmation on the Save/Show in Folder action.
    func showSavedFeedback(startedAgo: Double = 0) {
        let remaining = Self.savedFeedbackDuration - startedAgo
        guard remaining > 0 else { return }
        savedFeedbackToken &+= 1
        let token = savedFeedbackToken
        let deadline = DispatchTime.now() + remaining
        savedFeedbackSince = CACurrentMediaTime() - startedAgo
        updateSaveButton(saved: saved)
        DispatchQueue.main.asyncAfter(deadline: deadline) { [weak self] in
            guard let self, self.savedFeedbackToken == token else { return }
            self.savedFeedbackSince = nil
            self.updateSaveButton(saved: self.saved)
        }
    }

    /// Rebuilding a surviving card must not erase its error or restart Saved.
    func continueFeedback(from previous: MiniPreviewCardView) {
        setStatus(previous.status.stringValue, detail: previous.status.toolTip)
        if let since = previous.savedFeedbackSince {
            showSavedFeedback(startedAgo: CACurrentMediaTime() - since)
        }
    }

    func setMainActionBusy(_ busy: Bool) {
        for button in [copyButton, saveButton].compactMap({ $0 }) {
            button.isEnabled = !busy
        }
    }

    func updateSaveButton(saved: Bool) {
        let confirming = savedFeedbackSince != nil
        let title = confirming ? "Saved" : saved ? "Show in Folder" : "Save file"
        saveButton?.title = title
        saveButton?.kind = confirming ? .check : saved ? .folder : .save
        saveButton?.setAccessibilityLabel(title)
        self.saved = saved
        let step = 28 + tokens.number("s-3")
        let start = mirrored ? bounds.width - 36 - (saved ? step : 0) : 8
        closeButton?.frame.origin.x = start
        let delete = actionButtons.first(where: { $0.kind == .trash })
        delete?.frame.origin.x = start + (saved ? step : 0)
        setChromeVisible(chromeVisible)
        saveButton?.needsDisplay = true
    }

    var statusText: String { status.stringValue }

    func setCompact(_ compact: Bool, depth: Int) {
        self.compact = compact
        depthShade.isHidden = !compact || depth == 0
        depthShade.layer?.backgroundColor = tokens.color("glass-strong-solid")
            .withAlphaComponent(CGFloat(captures_preview_dim_opacity_v1(depth))).cgColor
        sizeLabel.isHidden = compact || chromeVisible
        status.isHidden = compact || status.stringValue.isEmpty
        actionButtons.forEach { if $0 !== editButton { $0.isHidden = compact || !chromeVisible } }
        if clipboardCurrent { copyButton?.isHidden = true }
        clipboardChip.isHidden = compact || !clipboardCurrent
        closeButton?.isHidden = compact || !chromeVisible || !saved
        editButton?.isHidden = compact || !(chromeVisible || editorPinned)
        CATransaction.begin(); CATransaction.setDisableActions(true)
        editorRing.opacity = !compact && editorPhase == UInt32(CAPTURES_EDITOR_PHASE_PRESENT) ? 1 : 0
        CATransaction.commit()
        // Clear the pile blur first: the hover blur shares the media filter.
        if !compact {
            if depthBlurRadius != 0 { setDepthBlur(0) }
            setPileGlow(false, duration: 0)
        }
        setMediaHovered(!compact && chromeVisible, animated: false)
        updateWarning()
    }

    /// A card landing from the expanding pile eases back the labels compact
    /// hid (size, warning, status, clipboard chip, a pinned editor control and
    /// its ring) after `delay` seconds, instead of showing them at once.
    func revealLabels(delay: Double) {
        guard !compact, !isExiting, window?.isVisible == true else { return }
        let views: [NSView?] = [sizeLabel, warningLabel, status, clipboardChip, editButton]
        for view in views.compactMap({ $0 }) where !view.isHidden {
            NativeMotion.play("preview_labels_reveal", on: view, tokens: tokens, delay: delay,
                              key: "preview-labels-reveal")
        }
        guard editorRing.opacity > 0, !NativeMotion.reduceMotion,
              let spec = NativeMotion.catalog.keyframes["preview_labels_reveal"] else { return }
        let fade = CABasicAnimation(keyPath: "opacity")
        fade.fromValue = 0
        fade.toValue = editorRing.opacity
        fade.duration = NativeMotion.seconds(spec.duration, tokens: tokens)
        fade.timingFunction = NativeMotion.timingFunction(spec.easing, tokens: tokens)
        fade.beginTime = editorRing.convertTime(CACurrentMediaTime(), from: nil) + delay
        fade.fillMode = .backwards
        editorRing.add(fade, forKey: "preview-editor-ring")
    }

    @discardableResult private func addButton(_ title: String, _ kind: MiniPreviewButtonKind, x: CGFloat,
        y: CGFloat, width: CGFloat = 28, primary: Bool = false, action: @escaping () -> Void) -> MiniPreviewButton {
        let button = MiniPreviewButton(title, kind: kind, frame: NSRect(x: x, y: y, width: width, height: kind == .copy || kind == .save || kind == .folder ? 32 : 28), tokens: tokens, primary: primary, action: action)
        button.boxShadowToken = kind == .copy || kind == .save || kind == .folder ? "shadow-md" : "shadow-sm"
        button.backdrop = { [weak self] in self?.mediaBackdrop(radius: 12) }
        addSubview(button); actionButtons.append(button); return button
    }

    private func setChromeVisible(_ visible: Bool, animated: Bool = true) {
        guard !compact, !isExiting else { return }
        chromeVisible = visible
        let reduced = !animated || NativeMotion.reduceMotion
        // Shipping fades the chrome (and nudges the action rows into place)
        // while its buttons stop taking clicks at once.
        let mainActionsHeight = 64 + tokens.number("s-3")
        for button in actionButtons where button !== editButton {
            let hidden = !visible || (button === copyButton && clipboardCurrent)
                || (button === closeButton && !saved)
            let main = button === copyButton || button === saveButton
            NativeMotion.setHidden(hidden, fading: button, fade: "preview_chrome_fade",
                                   slide: ("preview_chrome_slide", main ? mainActionsHeight * 0.03 : -3),
                                   tokens: tokens, reduced: reduced)
        }
        // An open, leaving or lingering editor keeps the control pinned.
        if let editButton {
            NativeMotion.setHidden(!visible && !editorPinned, fading: editButton,
                                   fade: "preview_chrome_fade", tokens: tokens, reduced: reduced)
        }
        NativeMotion.setHidden(visible, fading: sizeLabel, fade: "preview_meta_fade",
                               tokens: tokens, reduced: reduced)
        NativeMotion.setHidden(visible || warningLabel.stringValue.isEmpty, fading: warningLabel,
                               fade: "preview_meta_fade", tokens: tokens, reduced: reduced)
        setMediaHovered(visible)
        updateWarning()
    }
    override var acceptsFirstResponder: Bool { !compact && !isExiting }
    override func becomeFirstResponder() -> Bool {
        let result = super.becomeFirstResponder()
        if result, window?.isKeyWindow == true { setChromeVisible(true) }
        return result
    }
    override func resignFirstResponder() -> Bool {
        let result = super.resignFirstResponder()
        if result { focusWithinChanged() }
        return result
    }
    /// Shipping `:focus-within`: keyboard focus on the card or one of its
    /// controls keeps the chrome up while the panel is key. Once focus
    /// leaves, the chrome hides unless the pointer is still over the card.
    fileprivate func focusWithinChanged() {
        // The window's first responder updates after this callback returns.
        DispatchQueue.main.async { [weak self] in self?.refreshChrome() }
    }
    override func updateTrackingAreas() {
        if let tracking { removeTrackingArea(tracking) }
        tracking = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect], owner: self, userInfo: nil)
        addTrackingArea(tracking!); super.updateTrackingAreas()
    }
    override func mouseEntered(with event: NSEvent) {
        pointerInside = true
        refreshChrome()
    }
    override func mouseExited(with event: NSEvent) {
        pointerInside = false
        let focusedControl = window?.isKeyWindow == true
            && actionButtons.contains { $0.window?.firstResponder === $0 }
        if !focusedControl { setChromeVisible(false) }
    }

    /// `--s-3` of horizontal padding and 19 pt height (10 px text at 1.3, 3 px above and below).
    static let chipPadding: CGFloat = 6, chipHeight: CGFloat = 19

    /// A metadata chip: text centred both ways inside its padded frame.
    private static func makeChip(_ label: NSTextField) {
        let text = label.stringValue
        let cell = FeedbackFieldCell(textCell: text)
        cell.horizontalInset = 0; cell.alignment = .center
        cell.isEditable = false; cell.isSelectable = false
        cell.isBordered = false; cell.drawsBackground = false
        cell.lineBreakMode = .byTruncatingTail; cell.truncatesLastVisibleLine = true
        label.cell = cell
        label.isBordered = false; label.drawsBackground = false
    }

    private func styleLabelBacking(_ label: NSTextField) {
        label.wantsLayer = true
        // Shipping's translucent `rgba(10, 10, 14, 0.66)` chip fill, not opaque glass.
        let fill = NSColor(srgbRed: 10 / 255, green: 10 / 255, blue: 14 / 255, alpha: 0.66)
        // Chips draw the fill over their blurred backdrop.
        if let chip = label as? MiniPreviewChipLabel { chip.fill = fill } else { label.layer?.backgroundColor = fill.cgColor }
        label.layer?.cornerRadius = tokens.number("r-xs")
        label.layer?.masksToBounds = true
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard !isExiting, !compact, let hit = super.hitTest(point) else { return nil }
        // The image and labels are decorative; receive their gestures on the
        // card. Buttons retain their own click handling.
        return actionButtons.contains(where: { hit === $0 && !$0.isHidden }) ? hit : self
    }

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    override func mouseDown(with event: NSEvent) {
        press = event.locationInWindow
        pressEvent = event
        gesture = .pressed
        if fileDragStarted { setFileDragging(false) }
        // Shipping `grabbing` while the card is held; the drag session's own
        // cursor takes over once the file leaves the card.
        if isOutboundFileDragEnabled { NSCursor.closedHand.set() }
    }

    /// A mostly vertical press in an expanded stack reorders it; anything
    /// else, or a reorder whose pointer leaves the stack, drags the file out.
    override func mouseDragged(with event: NSEvent) {
        guard !fileDragStarted, let press else { return }
        let dx = event.locationInWindow.x - press.x
        let dy = press.y - event.locationInWindow.y
        switch gesture {
        case .reorder:
            guard reorderMoved(dy, event.locationInWindow) else { return }
            reorderEnded(true)
            if beginFileDrag(event) { gesture = .done }
        case .pressed:
            switch captures_preview_press_intent_v1(Double(dx), Double(dy), stackCount()) {
            case 0: return
            case 1 where !compact && reorderBegan():
                gesture = .reorder
                _ = reorderMoved(dy, event.locationInWindow)
            default:
                // An export still being prepared starts the drag on a later step.
                if beginFileDrag(event) { gesture = .done }
            }
        case .none, .done: return
        }
    }

    private func beginFileDrag(_ event: NSEvent) -> Bool {
        guard isOutboundFileDragEnabled, !fileDragStarted, let path = preparedDragPath,
              imageView.image.size.width > 0, imageView.image.size.height > 0 else { return false }
        setFileDragging(true)
        let item = NSDraggingItem(pasteboardWriter: NSURL(fileURLWithPath: path))
        item.setDraggingFrame(mediaClip.frame, contents: imageView.image)
        HotKeysDuringDrags.began(beginDraggingSession(with: [item], event: pressEvent ?? event, source: self))
        dragBegan?()
        return true
    }

    override func mouseUp(with event: NSEvent) {
        if gesture == .reorder { reorderEnded(false) }
        gesture = .none
        press = nil
        pressEvent = nil
        if isOutboundFileDragEnabled, bounds.contains(convert(event.locationInWindow, from: nil)) {
            NSCursor.openHand.set()
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        if gesture == .reorder {
            reorderEnded(true)
            cancelReorderGesture()
            return
        }
        super.rightMouseDown(with: event)
    }

    func cancelReorderGesture() {
        guard gesture == .reorder else { return }
        gesture = .done
        if isOutboundFileDragEnabled { NSCursor.openHand.set() }
    }

    /// A file drag of this card is running. How its slot looks meanwhile
    /// is the drag style's pose (`applyDragPose`).
    func setFileDragging(_ active: Bool) {
        fileDragStarted = active
        refreshChrome()
    }

    static let restPose = CapturesPreviewDragPose(opacity: 1, scale: 1, media_blur: 0, media_opacity: 1,
        media_scale: 1, fill_opacity: 1, chrome_opacity: 1, hairline: 0, well: 0, glyph: 0,
        glyph_scale: 1, slot: 1)

    /// Show the slot in a drag style's `pose` while its file is out, or at
    /// rest (nil). Every part fades with its own multiplier, so a style
    /// changes smoothly in and out at 60 Hz without rebuilding anything.
    func applyDragPose(_ pose: CapturesPreviewDragPose?) {
        let wasPosed = dragPose != nil
        guard pose != nil || wasPosed, let layer else { return }
        dragPose = pose
        let p = pose ?? Self.restPose
        CATransaction.begin(); CATransaction.setDisableActions(true)
        if pose != nil {
            // An arrival still playing animates the card's opacity, and a
            // hover leaving animates the media; either would override the pose.
            layer.removeAnimation(forKey: NativeMotion.animationKey)
            imageView.layer?.removeAnimation(forKey: "preview-media-blur")
            imageView.layer?.removeAnimation(forKey: "frame")
            imageView.layer?.removeAnimation(forKey: "bounds")
            imageView.layer?.removeAnimation(forKey: "position")
            // A fresh capture's accent ring has done its job once the card
            // is dragged; left running it would outline the empty slot.
            highlightRing.removeAnimation(forKey: "preview-capture-highlight")
        }
        alphaValue = CGFloat(p.opacity)
        updateTransform(scale: CGFloat(p.scale))
        imageView.alphaValue = CGFloat(p.media_opacity)
        let blur = pose == nil ? mediaBlurRadius : p.media_blur
        imageView.layer?.setValue(blur, forKeyPath: "filters.blur.inputRadius")
        if pose != nil || !mediaHovered {
            let s = CGFloat(p.media_scale), b = mediaClip.bounds
            imageView.frame = NSRect(x: b.width * (1 - s) / 2, y: b.height * (1 - s) / 2,
                                     width: b.width * s, height: b.height * s)
        }
        let chrome = CGFloat(p.chrome_opacity)
        layer.backgroundColor = tokens.color("glass-strong")
            .withAlphaComponent(tokens.color("glass-strong").alphaComponent * CGFloat(p.fill_opacity)).cgColor
        layer.borderColor = tokens.color("glass-border")
            .withAlphaComponent(tokens.color("glass-border").alphaComponent * chrome).cgColor
        for shadow in layer.sublayers ?? [] where shadow.name == BoxShadowLayers.layerName {
            shadow.opacity = Float(chrome)
        }
        for view in [sizeLabel, warningLabel, status, clipboardChip] as [NSView] { view.alphaValue = chrome }
        editButton?.alphaValue = chrome
        let ring: CGFloat = !compact && editorPhase == UInt32(CAPTURES_EDITOR_PHASE_PRESENT) ? 1 : 0
        editorRing.opacity = Float(ring * chrome)
        if pose != nil, dragOverlay == nil {
            let overlay = MiniPreviewDragOverlay(tokens: tokens, bounds: bounds,
                                                 radius: tokens.number("thumbnail-card-radius"))
            layer.addSublayer(overlay); dragOverlay = overlay
        }
        dragOverlay?.apply(p)
        if pose == nil { dragOverlay?.removeFromSuperlayer(); dragOverlay = nil }
        CATransaction.commit()
        if pose == nil { refreshChrome() }
    }

    /// The carried card's lift while the stack is reordered (0…1).
    func setReorderLift(_ lift: CGFloat) {
        guard lift != reorderLift, let layer else { return }
        reorderLift = lift
        CATransaction.begin(); CATransaction.setDisableActions(true)
        updateTransform(scale: CGFloat(dragPose?.scale ?? 1))
        // A raised shadow under the lifted card.
        layer.shadowPath = BoxShadowLayers.roundedPath(bounds, radius: tokens.number("thumbnail-card-radius"))
        layer.shadowColor = NSColor.black.cgColor
        layer.shadowRadius = 18; layer.shadowOffset = .zero
        layer.shadowOpacity = Float(0.32 * lift)
        layer.zPosition = lift > 0 || carrying ? 1 : 0
        CATransaction.commit()
    }

    private func updateTransform(scale: CGFloat) {
        guard let layer else { return }
        let metrics = captures_preview_drag_style_metrics_v1()
        let lift = 1 + (CGFloat(metrics.reorder_lift_scale) - 1) * reorderLift
        layer.transform = centredScale(scale * lift, of: layer)
    }

    func draggingSession(_ session: NSDraggingSession,
                         sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        sourceOperationMask(for: context)
    }

    func sourceOperationMask(for context: NSDraggingContext) -> NSDragOperation { .copy }

    func draggingSession(_ session: NSDraggingSession, endedAt screenPoint: NSPoint,
                         operation: NSDragOperation) {
        HotKeysDuringDrags.ended(session)
        finishDrag(at: screenPoint, operation: operation)
    }

    func finishDrag(at screenPoint: NSPoint, operation: NSDragOperation) {
        press = nil
        pressEvent = nil
        setFileDragging(false)
        if let window {
            pointerInside = bounds.contains(convert(window.convertPoint(fromScreen: screenPoint), from: nil))
        }
        dragEnded?(screenPoint, operation)
        refreshChrome()
    }
}

struct MiniPreviewResource {
    var artifact: CaptureArtifact
    var image: NSImage
    var generation = 0
}

/// AppKit pushes a layer-backed view's (identity) affine transform onto its
/// layer whenever it syncs layer geometry: on every frame change in a visible
/// window and when a window first builds its layer tree. That wiped the pile
/// pose from a freshly collapsed stack, so its rear cards sat flat until the
/// first hover re-applied it. Cards never rotate as views, so the push is
/// dropped; the pile, flight and exit motion set `transform` themselves.
private final class MiniPreviewCardLayer: CALayer {
    override func setAffineTransform(_ m: CGAffineTransform) {
        guard !m.isIdentity else { return }
        super.setAffineTransform(m)
    }
}

private final class MiniPreviewDocumentView: NSView {
    override var isFlipped: Bool { true }
}

private final class MiniPreviewExpandButton: NSButton {
    private let actionBlock: () -> Void
    private let move: (NSPoint) -> Void
    private var press: NSPoint?
    private var frameOrigin = NSPoint.zero
    private var dragging = false
    private let fan: (Bool) -> Void
    /// The carried pile's desktop pointer, nil when the carry ends.
    private let carry: (NSPoint?) -> Void
    private var tracking: NSTrackingArea?
    var isPressed: Bool { press != nil }
    /// Keeps AppKit tracking synced when the hit target resizes on fan enter/exit.
    var assumedHovered = false

    init(frame: NSRect, count: Int, move: @escaping (NSPoint) -> Void,
         fan: @escaping (Bool) -> Void, carry: @escaping (NSPoint?) -> Void = { _ in },
         action: @escaping () -> Void) {
        actionBlock = action; self.move = move; self.fan = fan; self.carry = carry
        super.init(frame: frame)
        title = ""; isBordered = false; setButtonType(.momentaryPushIn)
        target = self; self.action = #selector(activate)
        // Shipping's collapsed hit target is named but carries no tooltip.
        setAccessibilityLabel(count == 1 ? "Expand preview" : "Expand \(count) previews")
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    @objc private func activate() { actionBlock() }
    override func draw(_ dirtyRect: NSRect) {}
    override func updateTrackingAreas() {
        if let tracking { removeTrackingArea(tracking) }
        var options: NSTrackingArea.Options = [.mouseEnteredAndExited, .activeAlways]
        if assumedHovered { options.insert(.assumeInside) }
        let next = NSTrackingArea(rect: bounds, options: options,
                                  owner: self, userInfo: nil)
        addTrackingArea(next); tracking = next
        super.updateTrackingAreas()
    }
    override func mouseEntered(with event: NSEvent) { fan(true) }
    override func mouseExited(with event: NSEvent) { if press == nil { fan(false) } }
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
    override func mouseDown(with event: NSEvent) {
        guard let window else { return }
        press = window.convertPoint(toScreen: event.locationInWindow); fan(true)
        frameOrigin = window.frame.origin; dragging = false
    }
    override func mouseDragged(with event: NSEvent) {
        guard let window, let press else { return }
        let current = window.convertPoint(toScreen: event.locationInWindow)
        let delta = NSSize(width: current.x - press.x, height: current.y - press.y)
        // Shipping's collapsed-pile threshold is eight logical points, radial.
        guard dragging || hypot(delta.width, delta.height) >= 8 else { return }
        // Shipping `.thumbnail-stack-dragging` shows `grabbing` while carried.
        if !dragging { NSCursor.closedHand.set() }
        dragging = true
        move(NSPoint(x: frameOrigin.x + delta.width, y: frameOrigin.y + delta.height))
        carry(current)
    }
    override func mouseUp(with event: NSEvent) {
        let clicked = press != nil && !dragging && bounds.contains(convert(event.locationInWindow, from: nil))
        if dragging {
            carry(nil)
            (bounds.contains(convert(event.locationInWindow, from: nil)) ? NSCursor.pointingHand : .arrow).set()
        }
        press = nil; dragging = false
        fan(bounds.contains(convert(event.locationInWindow, from: nil)))
        if clicked { actionBlock() }
    }
}

/// Shipping `.thumbnail-overflow-cue`: a centered chevron tab on the stack
/// edge that scrolls one card slot toward hidden captures.
final class MiniPreviewOverflowCue: NSButton {
    static let size = NSSize(width: 46, height: 22)
    let above: Bool
    private let tokens: Tokens
    private let actionBlock: () -> Void
    private var tracking: NSTrackingArea?
    private var hovered = false
    override var isFlipped: Bool { true }

    init(above: Bool, label: String, frame: NSRect, tokens: Tokens, action: @escaping () -> Void) {
        self.above = above; self.tokens = tokens; actionBlock = action
        super.init(frame: frame)
        title = ""; isBordered = false; setButtonType(.momentaryPushIn)
        target = self; self.action = #selector(activate)
        // Named for accessibility; shipping cues carry no tooltip.
        setAccessibilityLabel(label)
        // `box-shadow: var(--glass-shadow)`; the square corners sit on the
        // window edge, so a uniformly rounded shadow differs only off-screen.
        wantsLayer = true
        if let layer {
            BoxShadowLayers.install(tokens.shadow("glass-shadow"), on: layer, bounds: bounds,
                                    radius: tokens.number("r-lg"))
        }
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    @objc private func activate() { actionBlock() }
    override func updateTrackingAreas() {
        if let tracking { removeTrackingArea(tracking) }
        let next = NSTrackingArea(rect: .zero, options: [.mouseEnteredAndExited, .activeAlways, .inVisibleRect],
                                  owner: self, userInfo: nil)
        addTrackingArea(next); tracking = next
        super.updateTrackingAreas()
    }
    override func mouseEntered(with event: NSEvent) { hovered = true; needsDisplay = true }
    override func mouseExited(with event: NSEvent) { hovered = false; needsDisplay = true }

    /// Shipping `backdrop-filter: blur(14px)`: the blurred media of each card
    /// under the cue, sized to that card, with its frame in cue coordinates
    /// and its corner radius.
    var backdrop: (() -> [(image: NSImage, frame: NSRect, radius: CGFloat)])? { didSet { needsDisplay = true } }

    override func draw(_ dirtyRect: NSRect) {
        // Only the edge facing the cards is rounded; the other sits on the window edge.
        let b = bounds.insetBy(dx: 0.5, dy: 0.5)
        let r = min(tokens.number("r-lg"), b.height / 2)
        let path = NSBezierPath()
        if above {
            path.move(to: NSPoint(x: b.minX, y: b.minY)); path.line(to: NSPoint(x: b.maxX, y: b.minY))
            path.line(to: NSPoint(x: b.maxX, y: b.maxY - r))
            path.appendArc(from: NSPoint(x: b.maxX, y: b.maxY), to: NSPoint(x: b.maxX - r, y: b.maxY), radius: r)
            path.line(to: NSPoint(x: b.minX + r, y: b.maxY))
            path.appendArc(from: NSPoint(x: b.minX, y: b.maxY), to: NSPoint(x: b.minX, y: b.maxY - r), radius: r)
        } else {
            path.move(to: NSPoint(x: b.minX, y: b.maxY)); path.line(to: NSPoint(x: b.minX, y: b.minY + r))
            path.appendArc(from: NSPoint(x: b.minX, y: b.minY), to: NSPoint(x: b.minX + r, y: b.minY), radius: r)
            path.line(to: NSPoint(x: b.maxX - r, y: b.minY))
            path.appendArc(from: NSPoint(x: b.maxX, y: b.minY), to: NSPoint(x: b.maxX, y: b.minY + r), radius: r)
            path.line(to: NSPoint(x: b.maxX, y: b.maxY))
        }
        path.close()
        if let layers = backdrop?(), !layers.isEmpty {
            NSGraphicsContext.saveGraphicsState()
            path.addClip()
            for layer in layers {
                NSGraphicsContext.saveGraphicsState()
                NSBezierPath(roundedRect: layer.frame, xRadius: layer.radius, yRadius: layer.radius).addClip()
                layer.image.draw(in: layer.frame, from: .zero, operation: .sourceOver, fraction: 1,
                                 respectFlipped: true, hints: nil)
                NSGraphicsContext.restoreGraphicsState()
            }
            NSGraphicsContext.restoreGraphicsState()
        }
        tokens.color(hovered || cell?.isHighlighted == true ? "glass-raised" : "glass-strong").setFill(); path.fill()
        tokens.color("glass-border").setStroke(); path.lineWidth = 1; path.stroke()
        // Shipping 16-unit chevron (`M3.5 10 8 5.5 12.5 10` / `M3.5 6 8 10.5 12.5 6`).
        let box = NSRect(x: (bounds.width - 16) / 2, y: (bounds.height - 16) / 2, width: 16, height: 16)
        tokens.color("glass-text").setStroke()
        ShippingIcons.stroke(above ? "preview-overflow-up" : "preview-overflow-down",
                             in: box, width: 3, flipped: isFlipped)
        if window?.firstResponder === self {
            tokens.color("theme-accent").setStroke()
            let focus = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: r, yRadius: r)
            focus.lineWidth = 2; focus.stroke()
        }
    }
}

private final class MiniPreviewScrollView: NSScrollView {
    var suppressesScroll: () -> Bool = { false }
    override func scrollWheel(with event: NSEvent) {
        if suppressesScroll() { return }
        super.scrollWheel(with: event)
    }
}

final class MiniPreviewView: NSView {
    private let geometry: CapturesPreviewGeometry
    private let tokens: Tokens
    private let scroll = MiniPreviewScrollView()
    private let document = MiniPreviewDocumentView()
    private var cards: [String: MiniPreviewCardView] = [:]
    private let generations: [String: Int]
    private var restLayouts: [String: CapturesPreviewCardLayout]
    private var hoverLayouts: [String: CapturesPreviewCardLayout]
    private(set) var pileHovered = false
    private var pileExpandButton: MiniPreviewExpandButton?
    private var pileFrontFrame: NSRect?
    private var collapseButton: MiniPreviewButton?
    private var clearButton: MiniPreviewButton?
    private var overflowCues: [MiniPreviewOverflowCue] = []
    /// Top-anchored stacks open icon tips below (not `topAnchor`, an NSView member).
    private var anchoredAtTop: Bool
    /// Right-anchored stacks mirror the Close streak.
    private let anchoredRight: Bool
    /// One card slot (card plus gap), for survivors settling into a hole.
    private let cardSlot: CGFloat
    private let stackCollapsed: Bool
    /// Collapse or expand the stack, as its Collapse and pile controls do.
    private let setStackCollapsed: (Bool) -> Void
    /// Clear all hides overflow controls until a new stack view replaces this one.
    private var stackClearing = false
    /// Shipping pile gravity (-1 top … 1 bottom); spin fades in toward 0.
    private(set) var pileGravity: Double
    /// Cards playing an exit in place, and their dust overlays.
    private(set) var exitingArtifactIDs: Set<String> = []
    private var clearingArtifactIDs: Set<String> = []
    var ordinaryExitingArtifactIDs: Set<String> { exitingArtifactIDs.subtracting(clearingArtifactIDs) }
    private var dustOverlays: [String: PreviewMotionOverlay] = [:]
    /// The latest list <-> pile flight; an older flight's end never lands.
    private var flyToken = 0
    /// When the latest flight ends; cards still flying are not reused.
    private var flyUntil: CFTimeInterval = 0
    /// Cards taken over from the previous stack instead of being rebuilt.
    private var reusedArtifactIDs: Set<String> = []
    /// An old toolbar entrance cannot unlock a newer leaving/clearing toolbar.
    private var toolbarToken = 0
    /// Dust chips on screen, for tests.
    var dustChipCount: Int {
        dustOverlays.values.reduce(0) { count, overlay in
            count + (overlay.content.sublayers?.filter { $0.name != DustDissolve.neckName }.count ?? 0)
        }
    }
    /// One shared glass tip for card icons and the stack toolbar.
    let tooltipView: GlassTooltipView
    private weak var tooltipOwner: MiniPreviewButton?
    /// The styled tooltip currently shown, for tests and accessibility checks.
    var visibleTooltip: String? { tooltipView.isHidden ? nil : tooltipView.text }
    var visibleTooltipFrame: NSRect? { tooltipView.isHidden ? nil : tooltipView.frame }
    /// Shipping stale-pointer suppression (`data-thumbnail-suppress-card-hover`).
    private var hoverLock = CapturesCardHoverLock()
    private var pointerTracking: NSTrackingArea?
    var isCardHoverLocked: Bool { hoverLock.locked }
    var visibleOverflowCueLabels: [String] {
        overflowCues.filter { !$0.isHidden }.compactMap { $0.accessibilityLabel() }
    }
    var stackToolbarButtons: [MiniPreviewButton] { [clearButton, collapseButton].compactMap { $0 } }
    private(set) var artifactIDs: [String] = []
    /// A card carried up or down the stack (`captures_preview_reorder_*`).
    private var reorder: (handle: OpaquePointer, id: String)?
    /// `reorder` opens a slot for a file hovering the stack (`hoverDragOut`).
    private var hoverReorder = false
    private var reorderOffsets: [String: CGFloat] = [:]
    /// The card whose file is out and its drag style's pose.
    private(set) var dragOut: (id: String, pose: CapturesPreviewDragPose)?
    /// Cards sit off their rest slots (a reorder or a closing slot).
    private var transientLayout = false
    /// Moves settling cards' frames with their slide (`followSettles`).
    private var settleTimer: Timer?
    private var reorderTimer: Timer?
    /// A reorder settled with the card at a new position: commit it.
    var reorderCommitted: (String, Int) -> Void = { _, _ in }
    var isReordering: Bool { reorder != nil }
    var isDirectReordering: Bool { reorder != nil && !hoverReorder }
    var renderedArtifactIDs: [String] { artifactIDs.filter { cards[$0] != nil } }
    var cardPaintOrder: [String] {
        document.subviews.compactMap { ($0 as? MiniPreviewCardView)?.artifactID }
    }
    var visibleCardActionTitles: [String] {
        cards.values.flatMap { card in
            card.subviews.compactMap { $0 as? MiniPreviewButton }
                .filter { !$0.isHidden }.map(\.title)
        }
    }
    var visibleCardLabelCount: Int { cards.values.filter(\.hasVisibleLabels).count }
    var pileExpandAccessibilityLabel: String? { pileExpandButton?.accessibilityLabel() }
    var documentHeight: CGFloat { document.frame.height }
    var viewportHeight: CGFloat { scroll.contentView.bounds.height }
    var scrollOffsetY: CGFloat { scroll.contentView.bounds.minY }
    override var isFlipped: Bool { true }

    init(geometry: CapturesPreviewGeometry, contentHeight: Double,
         resources: [String: MiniPreviewResource],
         ids: [String], layouts: [String: CapturesPreviewCardLayout],
         hoverLayouts: [String: CapturesPreviewCardLayout] = [:], collapsed: Bool,
         topAnchor: Bool, rightAnchor: Bool, tokens: Tokens, pileGravity: Double? = nil,
         copy: @escaping (String) -> Void,
         save: @escaping (String) -> Void, open: @escaping (String) -> Void,
         trash: @escaping (String) -> Void, dismiss: @escaping (String) -> Void,
         discard: @escaping (String) -> Void = { _ in },
         setCollapsed: @escaping (Bool) -> Void,
         clearAll: @escaping () -> Void, move: @escaping (NSPoint) -> Void = { _ in },
         reusing previous: MiniPreviewView? = nil) {
        self.geometry = geometry; self.tokens = tokens; self.restLayouts = layouts
        self.hoverLayouts = hoverLayouts; anchoredAtTop = topAnchor
        anchoredRight = rightAnchor; stackCollapsed = collapsed; setStackCollapsed = setCollapsed
        generations = resources.mapValues(\.generation)
        self.pileGravity = pileGravity ?? (topAnchor ? -1 : 1)
        let slots = ids.compactMap { id in layouts[id].map { CGFloat($0.y) } }.sorted()
        cardSlot = slots.count >= 2 ? slots[1] - slots[0] : CGFloat(geometry.card_height)
        tooltipView = GlassTooltipView(tokens: tokens, style: .previewIcon)
        artifactIDs = ids
        super.init(frame: NSRect(x: 0, y: 0, width: geometry.width, height: geometry.height))
        wantsLayer = true

        scroll.frame = bounds; scroll.autoresizingMask = [.width, .height]
        scroll.suppressesScroll = { [weak self] in self?.isDirectReordering == true }
        // Shipping `.thumbnail-stack` hides its scroll bar; edge chevrons cue overflow.
        scroll.drawsBackground = false; scroll.hasVerticalScroller = false
        scroll.scrollerStyle = .overlay; scroll.borderType = .noBorder
        scroll.contentView.drawsBackground = false
        addSubview(scroll)

        let padding = CGFloat(geometry.padding), cardHeight = CGFloat(geometry.card_height)
        let cardWidth = bounds.width - padding * 2
        let documentHeight = collapsed ? bounds.height : max(bounds.height, CGFloat(contentHeight))
        document.frame = NSRect(x: 0, y: 0, width: bounds.width,
            height: documentHeight)
        scroll.documentView = document

        // An arrival keeps the expanded list's settled cards: building and
        // first drawing every card again cost 45-55 ms with five on screen.
        let reusable = previous.flatMap { previous in
            !collapsed && !previous.stackCollapsed && previous.flyUntil <= CACurrentMediaTime() ? previous : nil
        }
        for id in ids {
            guard let resource = resources[id], let layout = layouts[id] else { continue }
            let frame = NSRect(x: padding, y: CGFloat(layout.y), width: cardWidth, height: cardHeight)
            let card: MiniPreviewCardView
            if let reusable, let old = reusable.cards[id], !old.isExiting, old.mirrored == rightAnchor,
               old.frame.size == frame.size, reusable.generations[id] == resource.generation {
                reusable.cards[id] = nil
                card = old
                card.frame = frame
                card.resetForReuse()
                reusedArtifactIDs.insert(id)
            } else {
                card = MiniPreviewCardView(frame: frame, artifactID: id,
                    image: resource.image, tokens: tokens,
                    width: resource.artifact.width, height: resource.artifact.height,
                    sizeBytes: resource.artifact.sizeBytes,
                    saved: resource.artifact.savedPath != nil, rightAnchor: rightAnchor,
                    copy: { copy(id) }, save: { save(id) }, open: { open(id) },
                    trash: { trash(id) }, dismiss: { dismiss(id) }, discard: { discard(id) })
            }
            card.isHidden = false
            card.setCompact(collapsed, depth: layout.depth)
            card.setAccessibilityElement(layout.interactive)
            card.isHoverLocked = { [weak self] in self?.hoverLock.locked == true }
            card.stackCount = { [weak self] in self?.artifactIDs.count ?? 1 }
            card.reorderBegan = { [weak self] in self?.beginReorder(id) ?? false }
            card.reorderMoved = { [weak self] dy, point in self?.moveReorder(dy, pointer: point) ?? false }
            card.reorderEnded = { [weak self] cancel in self?.endReorder(cancel: cancel) }
            for button in card.iconButtons {
                button.tooltipChanged = { [weak self] owner, visible in
                    self?.setTooltip(for: owner, visible: visible)
                }
            }
            document.addSubview(card); cards[id] = card
        }
        if collapsed {
            for (id, card) in cards {
                guard let layout = layouts[id] else { continue }
                card.setFrameOrigin(pileOrigin(id, layout: layout, hovered: false))
            }
            applyPilePoses(hovered: false, duration: 0)
        }

        if collapsed, let front = ids.compactMap({ id in
            layouts[id].map { (id, $0) }
        }).first(where: { $0.1.interactive }), let card = cards[front.0] {
            pileFrontFrame = card.frame
            let expandFrame = pileExpandFrame(hovered: false) ?? card.frame
            let expand = MiniPreviewExpandButton(frame: expandFrame, count: ids.count, move: move,
                fan: { [weak self] hovered in self?.setPileHovered(hovered) },
                carry: { [weak self] point in self?.carryPile(at: point) }) {
                setCollapsed(false)
            }
            document.addSubview(expand); pileExpandButton = expand
        }

        if !collapsed {
            // Cues sit over the cards and under the stack toolbar, as shipped.
            for above in [true, false] {
                let size = MiniPreviewOverflowCue.size
                let label = String(cString: captures_preview_overflow_label_v1(above, topAnchor))
                let cue = MiniPreviewOverflowCue(above: above, label: label,
                    frame: NSRect(x: (bounds.width - size.width) / 2,
                                  y: above ? 6 : bounds.height - 6 - size.height,
                                  width: size.width, height: size.height),
                    tokens: tokens) { [weak self] in self?.scrollStack(bySlots: above ? -1 : 1) }
                cue.isHidden = true
                cue.backdrop = { [weak self, weak cue] in
                    guard let self, let cue else { return [] }
                    let radius = self.tokens.number("thumbnail-card-radius")
                    return self.cards.values.compactMap { card in
                        let frame = cue.convert(card.bounds, from: card)
                        guard !card.isHidden, frame.intersects(cue.bounds),
                              let image = card.mediaBackdrop(radius: 14) else { return nil }
                        return (image, frame, radius)
                    }
                }
                addSubview(cue); overflowCues.append(cue)
            }
            scroll.contentView.postsBoundsChangedNotifications = true
            NotificationCenter.default.addObserver(self, selector: #selector(scrollBoundsChanged(_:)),
                name: NSView.boundsDidChangeNotification, object: scroll.contentView)
        }

        let controlY = topAnchor ? 16 : bounds.height - 44
        if !collapsed && resources.count >= 2 {
            let outerX = rightAnchor ? bounds.width - padding - 28 : padding
            let step = 28 + tokens.number("s-1")
            let adjacentX = rightAnchor ? outerX - step : outerX + step
            // Clear all stays on the outside edge so the Collapse pill never covers it.
            let clear = MiniPreviewButton("Clear all previews", kind: .clear,
                frame: NSRect(x: outerX, y: controlY, width: 28, height: 28), tokens: tokens,
                action: clearAll)
            clear.tooltipText = "Clear all"
            clear.tooltipChanged = { [weak self] owner, visible in
                self?.setTooltip(for: owner, visible: visible)
            }
            // Collapse swaps its icon for a label instead of carrying a tip.
            let collapse = MiniPreviewButton("Collapse previews", kind: .collapse,
                frame: NSRect(x: adjacentX, y: controlY, width: 28, height: 28), tokens: tokens) {
                setCollapsed(true)
            }
            collapse.growsFromTrailingEdge = rightAnchor
            collapse.hoverLabel = "Collapse"
            clear.boxShadowToken = "thumbnail-control-shadow"; collapse.boxShadowToken = "thumbnail-control-shadow"
            addSubview(collapse); addSubview(clear)
            collapseButton = collapse; clearButton = clear
        }

        if !collapsed {
            let newestAtTop = topAnchor
            let destinationY = newestAtTop ? 0 : max(0, document.bounds.height - scroll.contentView.bounds.height)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: destinationY))
            scroll.reflectScrolledClipView(scroll.contentView)
            updateOverflowCues()
        }
        addSubview(tooltipView)
        setAccessibilityRole(.group)
        setAccessibilityLabel(resources.count == 1 ? "Screenshot mini preview" : "\(resources.count) screenshot mini previews")
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    deinit {
        NotificationCenter.default.removeObserver(self)
        carryTimer?.invalidate()
        settleTimer?.invalidate()
        stopReorder()
    }

    func setStatus(_ value: String, detail: String? = nil, for artifactID: String) {
        cards[artifactID]?.setStatus(value, detail: detail)
    }

    /// Play `id`'s exit in its slot: the Close streak, or dust from the trash
    /// control (the scale-and-fade fallback when chips cannot be built).
    /// Returns how long the slot is held and when survivors may start to
    /// settle, or nil when nothing plays (reduced motion, a hidden panel, a
    /// compact pile, or an unknown card).
    func playExit(for id: String, kind: MiniPreviewExitKind, delay: Double = 0,
                  preserveAppearance: Bool = false) -> PreviewMotionTables.Exit? {
        guard let card = cards[id], !card.isExiting, !stackCollapsed, window?.isVisible == true,
              !NativeMotion.reduceMotion else { return nil }
        let tables = PreviewMotionTables.shared
        if tooltipOwner?.isDescendant(of: card) == true {
            tooltipOwner = nil
            tooltipView.dismiss(duration: 0, timing: nil) { true }
        }
        // A settling card leaves from where its slide has drawn it. Freeze
        // it there before building the dust source or streak.
        if let layer = card.layer, card.followSettle() {
            layer.removeAnimation(forKey: "preview-settle-position")
        }
        // Paint above the survivors that slide into the slot.
        // Clear all has no settlers; retain its presentation tree until frozen.
        if !preserveAppearance, let superview = card.superview {
            card.removeFromSuperview(); superview.addSubview(card)
        }
        card.beginExit(preserveAppearance: preserveAppearance)
        exitingArtifactIDs.insert(id)
        if preserveAppearance { clearingArtifactIDs.insert(id) }
        switch kind {
        case .dismiss:
            NativeMotion.play("preview_dismiss", on: card, tokens: tokens, holdEnd: true, delay: delay,
                              mirrorX: anchoredRight, key: "preview-exit",
                              preservePresentation: preserveAppearance)
            card.playDismissStreak(delay: delay, preserveAppearance: preserveAppearance)
            return PreviewMotionTables.Exit(hold: delay + tables.dismiss.hold,
                                            settleDelay: delay + tables.dismiss.settleDelay)
        case .dust:
            if playDust(on: card) { return tables.dust }
            NativeMotion.play("preview_delete_fallback", on: card, tokens: tokens, holdEnd: true,
                              key: "preview-exit")
            return tables.fallback
        }
    }

    private func playDust(on card: MiniPreviewCardView) -> Bool {
        let scale = window?.backingScaleFactor ?? 2
        let pad = PreviewMotionTables.shared.dustPad
        // The card as it looks at the click: its hover-look media under its
        // outline and controls, which break apart with it.
        guard pad > 0, let media = card.dustSource(scale: scale),
              let textures = try? DustTextures(),
              let hovered = try? textures.surface(source: media, card: card.bounds.size, scale: scale),
              let source = card.dustLook(media: hovered, scale: scale) else { return false }
        let seed = UInt32(truncatingIfNeeded: card.artifactID.unicodeScalars.reduce(5381) { ($0 &* 33) &+ Int($1.value) })
        let particles = PreviewMotionTables.dustParticles(card: card.bounds.size,
            image: NSSize(width: source.width, height: source.height), origin: card.deleteOrigin, seed: seed)
        guard !particles.isEmpty,
              let chips = try? textures.prepare(source: source, particles: particles, scale: scale,
                                                reference: false, darken: false),
              chips.count == particles.count
        else { return false }
        let overlay = PreviewMotionOverlay(frame: card.frame.insetBy(dx: -pad, dy: -pad))
        card.superview?.addSubview(overlay, positioned: .above, relativeTo: card)
        DustDissolve.play(in: overlay.content, chips: chips, particles: particles, surface: source, pad: pad,
                          radius: tokens.number("thumbnail-card-radius"), scale: scale)
        card.fadeForDust()
        dustOverlays[card.artifactID] = overlay
        return true
    }

    /// An arrival cancels Clear-owned exits only. Move ordinary exits and
    /// settlers into the new layout without restarting their layer clocks.
    func continueExits(from previous: MiniPreviewView, retaining exits: Set<String>) {
        exitingArtifactIDs = exits
        let cancelled = previous.ordinaryExitingArtifactIDs.subtracting(exits)
        CATransaction.begin(); CATransaction.setDisableActions(true)
        for (index, id) in artifactIDs.enumerated() {
            guard let card = previous.cards[id], let oldLayout = previous.restLayouts[id],
                  let layout = restLayouts[id], let layer = card.layer,
                  !card.isExiting || exits.contains(id) else { continue }
            let shift = CGFloat(layout.y - oldLayout.y)
            let oldOrigin = card.settledOrigin
            let presentation = layer.presentation()?.position
            // CALayer's installed animations are read-only. Retarget a copy.
            let move = layer.animation(forKey: "preview-settle-position")?.copy() as? CABasicAnimation
            let cancelledSettle = previous.artifactIDs.drop(while: { $0 != id }).dropFirst()
                .contains(where: { cancelled.contains($0) })
            var origin = oldOrigin
            if card.isExiting {
                origin.y += shift
            } else {
                let holes = artifactIDs.dropFirst(index + 1).filter { exits.contains($0) }.count
                origin.y = CGFloat(layout.y) + CGFloat(holes) * (anchoredAtTop ? -cardSlot : cardSlot)
            }
            cards[id]?.removeFromSuperview()
            document.addSubview(card); cards[id] = card
            card.setFrameOrigin(origin)
            if let move, let destination = card.layer,
               let from = move.fromValue as? NSValue, let to = move.toValue as? NSValue {
                // Hidden/reattaching backing layers can have infinite positions.
                // The owned animation endpoints and NSView frames stay finite.
                if cancelledSettle {
                    let now = destination.convertTime(CACurrentMediaTime(), from: nil)
                    let elapsed = max(0, now - move.beginTime)
                    let progress = min(1, elapsed / move.duration)
                    let eased = NativeMotion.ease(move.timingFunction ?? CAMediaTimingFunction(name: .default), progress)
                    let sampled = NSPoint(x: from.pointValue.x + (to.pointValue.x - from.pointValue.x) * eased,
                        y: from.pointValue.y + (to.pointValue.y - from.pointValue.y) * eased)
                    let current = presentation.flatMap { $0.x.isFinite && $0.y.isFinite ? $0 : nil } ?? sampled
                    move.duration = max(0, move.duration - max(0, now - move.beginTime))
                    move.beginTime = max(now, move.beginTime)
                    move.fromValue = NSValue(point: NSPoint(x: current.x, y: current.y + shift))
                } else {
                    move.fromValue = NSValue(point: NSPoint(x: from.pointValue.x, y: from.pointValue.y + shift))
                }
                move.toValue = NSValue(point: NSPoint(x: to.pointValue.x + origin.x - oldOrigin.x,
                    y: to.pointValue.y + origin.y - oldOrigin.y))
                if move.duration > 0 {
                    card.settleLanding = origin
                    destination.add(move, forKey: "preview-settle-position")
                } else {
                    destination.removeAnimation(forKey: "preview-settle-position")
                }
            }
            card.isHoverLocked = { [weak self] in self?.hoverLock.locked == true }
            card.stackCount = { [weak self] in self?.artifactIDs.count ?? 1 }
            card.reorderBegan = { [weak self] in self?.beginReorder(id) ?? false }
            card.reorderMoved = { [weak self] dy, point in self?.moveReorder(dy, pointer: point) ?? false }
            card.reorderEnded = { [weak self] cancel in self?.endReorder(cancel: cancel) }
            for button in card.iconButtons {
                button.tooltipChanged = { [weak self] owner, visible in
                    self?.setTooltip(for: owner, visible: visible)
                }
            }
            if let overlay = previous.dustOverlays[id], exits.contains(id) {
                let frame = overlay.frame
                document.addSubview(overlay, positioned: .above, relativeTo: card)
                overlay.setFrameOrigin(NSPoint(x: frame.minX, y: frame.minY + shift))
                dustOverlays[id] = overlay
            }
        }
        // Exits paint over every live card, including newly arriving ones.
        for id in artifactIDs where exits.contains(id) {
            guard let card = cards[id] else { continue }
            document.addSubview(card, positioned: .above, relativeTo: nil)
            if let overlay = dustOverlays[id] {
                document.addSubview(overlay, positioned: .above, relativeTo: nil)
            }
        }
        CATransaction.commit()
        followSettles()
        if let window { installKeyViewLoop(in: window) }
    }

    /// Older cards slide one slot toward the stack anchor into `id`'s slot
    /// after `delay`: bottom-anchored stacks move them down, top-anchored up.
    /// Retarget from the current presentation, holding it until the latest
    /// exit is ready. The landing accumulates the destination for all holes;
    /// the frame follows the slide. Cards already leaving keep their place.
    func settleSurvivors(into id: String, after delay: Double) {
        guard let index = artifactIDs.firstIndex(of: id) else { return }
        let older = Array(artifactIDs[..<index])
        let shift = anchoredAtTop ? -cardSlot : cardSlot
        let settle = NativeMotion.transition("preview_stack_settle", tokens: tokens)
        for id in older where !exitingArtifactIDs.contains(id) {
            guard let card = cards[id], let layer = card.layer else { continue }
            let from = (layer.presentation() ?? layer).position
            let landing = card.settledOrigin
            let ready = layer.convertTime(CACurrentMediaTime(), from: nil) + max(0, delay)
            let start = max(ready, layer.animation(forKey: "preview-settle-position")?.beginTime ?? ready)
            CATransaction.begin(); CATransaction.setDisableActions(true)
            card.setFrameOrigin(NSPoint(x: landing.x, y: landing.y + shift))
            layer.removeAnimation(forKey: "preview-settle-position")
            if settle.duration > 0 {
                let move = CABasicAnimation(keyPath: "position")
                move.fromValue = NSValue(point: from)
                move.toValue = NSValue(point: layer.position)
                move.duration = settle.duration
                move.timingFunction = settle.timing
                move.beginTime = start
                // `followSettle` lands the frame before it removes the slide.
                move.fillMode = .both
                move.isRemovedOnCompletion = false
                card.settleLanding = card.frame.origin
                layer.add(move, forKey: "preview-settle-position")
            }
            CATransaction.commit()
        }
        followSettles()
    }

    /// Keep sliding cards' frames on their drawn slots each display frame
    /// (`MiniPreviewCardView.followSettle`) until every settle has landed.
    private func followSettles() {
        var sliding = false
        for card in cards.values where card.followSettle() { sliding = true }
        if !sliding {
            settleTimer?.invalidate(); settleTimer = nil
        } else if settleTimer == nil {
            let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in self?.followSettles() }
            RunLoop.main.add(timer, forMode: .common)
            settleTimer = timer
        }
    }

    /// Play a stack toolbar motion on Clear all and Collapse. The controls
    /// ignore clicks while it plays, as shipping does; `holdEnd` keeps a
    /// leaving toolbar on its last keyframe until the stack rebuilds, and an
    /// entering one unlocks afterwards.
    func playToolbar(_ name: String, holdEnd: Bool) {
        toolbarToken &+= 1
        let token = toolbarToken
        // Shipping's tip is part of its button and leaves with the toolbar;
        // this tip is a sibling view, so drop it before the toolbar animates.
        if name != "preview_toolbar_in", let owner = tooltipOwner, stackToolbarButtons.contains(owner) {
            setTooltip(for: owner, visible: false)
        }
        if name == "preview_toolbar_clear" {
            stackClearing = true
            updateOverflowCues()
        }
        switch name {
        case "preview_toolbar_out": collapseButton?.hoverLabelOverride = true
        case "preview_toolbar_in", "preview_toolbar_exit", "preview_toolbar_clear":
            collapseButton?.hoverLabelOverride = false
        default: collapseButton?.hoverLabelOverride = nil
        }
        let seconds = stackToolbarButtons.map {
            NativeMotion.play(name, on: $0, tokens: tokens, holdEnd: holdEnd, key: "preview-toolbar")
        }.max() ?? 0
        guard seconds > 0 else { collapseButton?.hoverLabelOverride = nil; return }
        stackToolbarButtons.forEach { $0.isEnabled = false }
        guard !holdEnd else { return }
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) { [weak self] in
            guard let self, self.toolbarToken == token else { return }
            self.collapseButton?.hoverLabelOverride = nil
            self.stackToolbarButtons.forEach { $0.isEnabled = true }
        }
    }

    /// Screen rects of every card, carried across a rebuild for the list ↔
    /// pile flight.
    func cardScreenFrames() -> [String: NSRect] {
        guard let window else { return [:] }
        return cards.mapValues { window.convertToScreen($0.convert($0.bounds, to: nil)) }
    }

    /// Each card's media blur on screen, carried across a rebuild so expand
    /// starts from the pile's live blur.
    func cardMediaBlurs() -> [String: Double] { cards.mapValues(\.currentDepthBlur) }

    /// Each card's pile pose on screen (fanned while hovered), carried across
    /// a rebuild so expand starts from the pile's live pose.
    func cardTransforms() -> [String: CATransform3D] {
        cards.compactMapValues { card in card.layer.map { $0.presentation()?.transform ?? $0.transform } }
    }

    /// Shipping `thumbnail-card-expand` / minimize run: cards fly between the
    /// list and the pile with the compact look (chrome hidden, depth shade
    /// easing) over the shipping 0.52 s. Collapsing flies from the laid-out
    /// frames to the `screenFrames` slots, each rear card easing into its rest
    /// pose on a pile with `pileGravity` so the rebuilt pile takes over without
    /// a jump; expanding flies from them, easing out of `transforms` (the
    /// pile's live poses). Returns seconds.
    @discardableResult
    func playFly(_ screenFrames: [String: NSRect], collapsing: Bool, depths: [String: Int],
                 blurs: [String: Double] = [:], pileGravity: Double? = nil,
                 transforms: [String: CATransform3D] = [:]) -> Double {
        let fly = NativeMotion.transition("preview_stack_fly", tokens: tokens)
        guard let window, window.isVisible, fly.duration > 0 else { return 0 }
        overflowCues.forEach { $0.isHidden = true }
        var moves: [(MiniPreviewCardView, NSRect)] = []
        for (id, card) in cards {
            guard let screen = screenFrames[id], let superview = card.superview else { continue }
            let local = superview.convert(window.convertFromScreen(screen), from: nil)
            let laid = card.frame
            var pile = NSRect(origin: local.origin, size: laid.size)
            let depth = depths[id] ?? 0
            if collapsing, let layer = card.layer {
                // The rebuilt pile's `pileOrigin` and `applyPilePoses`.
                var target = CATransform3DIdentity
                if let pose = pilePose(for: id, depth: depth, hovered: false, gravity: pileGravity),
                   let projection = pileProjection(for: id, depth: depth, hovered: false, gravity: pileGravity) {
                    pile.origin.x += CGFloat(pose.dx); pile.origin.y += CGFloat(pose.slot_dy)
                    target = Self.pileTransform(projection: projection, size: laid.size,
                                                anchorPoint: layer.anchorPoint, flipped: superview.isFlipped)
                }
                animateFlyTransform(layer, to: target, from: layer.presentation()?.transform ?? layer.transform,
                                    fly: fly)
            } else if let layer = card.layer, let start = transforms[id] {
                animateFlyTransform(layer, to: CATransform3DIdentity, from: start, fly: fly)
            }
            card.setCompact(true, depth: depth)
            card.setDepthShade(visible: !collapsing, animated: false)
            // The rest blur rides the flight in while collapsing. Expanding
            // clears the blur each card had on screen (shipping
            // `thumbnail-card-expand-blur` from `--thumbnail-stack-expand-blur-from`,
            // usually the fanned pile's), else the rest blur.
            let rest = captures_preview_pile_media_blur_v1(depths[id] ?? 0, false)
            card.setDepthBlur(collapsing ? rest : 0, from: collapsing ? 0 : blurs[id] ?? rest,
                              duration: fly.duration, timing: fly.timing)
            // Expanding drops the hovered pile's glow over `--dur-4`.
            if !collapsing { card.setPileGlow(false, duration: Double(tokens.number("dur-4")) / 1000) }
            if !collapsing { card.frame = pile }
            moves.append((card, collapsing ? pile : laid))
        }
        flyToken &+= 1
        let token = flyToken
        flyUntil = CACurrentMediaTime() + fly.duration
        NSAnimationContext.runAnimationGroup { context in
            context.duration = fly.duration
            context.timingFunction = fly.timing
            for (card, target) in moves {
                card.animator().frame = target
                card.setDepthShade(visible: collapsing, animated: true)
            }
        }
        // Expanded cards ease their labels back, front card first, when the
        // flight ends on the main-queue clock (the same clock as the collapse
        // rebuild), not on Core Animation's completion, which never arrives
        // while the window server is not compositing the panel (an occluded
        // panel).
        if !collapsing {
            DispatchQueue.main.asyncAfter(deadline: .now() + fly.duration) { [weak self] in
                guard let self, self.flyToken == token else { return }
                for (card, _) in moves {
                    card.setCompact(false, depth: 0)
                    let depth = depths[card.artifactID] ?? 0
                    card.revealLabels(delay: captures_preview_label_reveal_delay_ms_v1(depth) / 1000)
                }
                self.updateOverflowCues()
            }
        }
        return fly.duration
    }

    private func animateFlyTransform(_ layer: CALayer, to target: CATransform3D, from start: CATransform3D,
                                     fly: (duration: Double, timing: CAMediaTimingFunction)) {
        layer.transform = target
        guard !CATransform3DEqualToTransform(start, target) else { return }
        let animation = CABasicAnimation(keyPath: "transform")
        animation.fromValue = NSValue(caTransform3D: start)
        animation.toValue = NSValue(caTransform3D: target)
        animation.duration = fly.duration
        animation.timingFunction = fly.timing
        layer.add(animation, forKey: "pile-fly-transform")
    }

    /// Resume a new card's capture highlight on this (possibly rebuilt) stack.
    func playCaptureHighlight(for artifactID: String, startedAgo: Double = 0) {
        cards[artifactID]?.playCaptureHighlight(startedAgo: startedAgo)
    }

    func setCopyFailed(_ failed: Bool, for artifactID: String) { cards[artifactID]?.copyFailed = failed }

    func warningText(for artifactID: String) -> String? { cards[artifactID]?.warningText }

    /// Escape cancels an active reorder, or collapses an expanded stack, as on
    /// Windows and Linux. False when it is already collapsed (or empty), so the
    /// key goes on as usual.
    func collapseFromKeyboard() -> Bool {
        if isDirectReordering {
            if let id = reorder?.id { cards[id]?.cancelReorderGesture() }
            endReorder(cancel: true)
            return true
        }
        guard !stackCollapsed, !artifactIDs.isEmpty else { return false }
        setStackCollapsed(true)
        return true
    }

    /// Focus-driven chrome follows the panel's key state (`MiniPreviewPanel`).
    func keyStateChanged() { cards.values.forEach { $0.refreshChrome() } }

    /// Shipping DOM order: the collapsed pile's expand control, the stack
    /// toolbar (Clear all, Minimize), the overflow cues, then each card and
    /// its controls (Close, Delete, Edit, Share, Copy, Save file or Show in Folder).
    /// Focus starts on the first expanded card, else the expand control.
    func installKeyViewLoop(in window: NSWindow) {
        var order = ([pileExpandButton, clearButton, collapseButton] as [NSView?]).compactMap { $0 }
        order += overflowCues.map { $0 as NSView }
        order.append(scroll)
        let card = KeyViewLoop.candidates(in: scroll).first { $0 is MiniPreviewCardView }
        KeyViewLoop.install(order, window: window, initial: card)
    }

    func setEditorPhase(_ phase: UInt32, for artifactID: String, animated: Bool,
                        continuing previous: MiniPreviewView? = nil) {
        if previous != nil, reusedArtifactIDs.contains(artifactID),
           cards[artifactID]?.editorPhase == phase { return }
        let old = previous?.cards[artifactID]
        let survivor = old?.isExiting == false && old?.editorPhase == phase
            && generations[artifactID] == previous?.generations[artifactID] ? old : nil
        cards[artifactID]?.setEditorPhase(phase, animated: animated, continuing: survivor)
    }

    func editControl(for artifactID: String) -> MiniPreviewButton? { cards[artifactID]?.editControl }

    func card(for artifactID: String) -> MiniPreviewCardView? { cards[artifactID] }

    /// Shipping instant glass tip under (or, in bottom-anchored stacks, over)
    /// a hovered or focused icon. It fades and nudges 2 pt over the shipping
    /// tooltip transition and never takes the mouse.
    func setTooltip(for button: MiniPreviewButton, visible: Bool) {
        let spec = NativeMotion.transition(button.kind == .clear ? "preview_stack_tooltip"
                                           : "preview_icon_tooltip", tokens: tokens)
        let duration = window?.isVisible == true ? spec.duration : 0
        // A stack toolbar button is disabled while its toolbar animates, and
        // stays put under the pointer while Clear all streaks the cards out.
        let toolbarLeaving = stackToolbarButtons.contains(button) && (stackClearing || !button.isEnabled)
        guard visible, let text = button.tooltipText, !button.isHidden, !toolbarLeaving,
              (button.superview as? MiniPreviewCardView)?.isExiting != true else {
            guard tooltipOwner === button else { return }
            tooltipOwner = nil
            tooltipView.dismiss(duration: duration, timing: spec.timing) { [weak self] in
                self?.tooltipOwner == nil
            }
            return
        }
        tooltipOwner = button
        let size = tooltipView.textSize(for: text)
        let anchor = button.convert(button.bounds, to: self)
        // Shared rule: bottom-anchored stacks open tips above their icons.
        let above = !anchoredAtTop
        func tipFrame(_ progress: Double) -> NSRect {
            let value = captures_preview_icon_tooltip_frame_v1(
                CapturesTrayNoticeRect(x: Double(anchor.minX), y: Double(anchor.minY),
                                       width: Double(anchor.width), height: Double(anchor.height)),
                Double(size.width), Double(size.height), above, progress)
            return NSRect(x: value.x, y: value.y, width: value.width, height: value.height)
        }
        let hidden = tipFrame(0)
        let shown = tipFrame(1)
        tooltipView.present(text: text, frame: shown, nudgeY: hidden.minY - shown.minY,
                            duration: duration, timing: spec.timing, wasHidden: tooltipView.isHidden)
    }

    override func updateTrackingAreas() {
        if let pointerTracking { removeTrackingArea(pointerTracking) }
        let next = NSTrackingArea(rect: .zero,
            options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways, .inVisibleRect],
            owner: self, userInfo: nil)
        addTrackingArea(next); pointerTracking = next
        super.updateTrackingAreas()
    }

    override func mouseEntered(with event: NSEvent) {
        guard event.trackingArea === pointerTracking else { super.mouseEntered(with: event); return }
        refreshCursor(at: convert(event.locationInWindow, from: nil))
    }

    override func mouseMoved(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        samplePointer(point)
        refreshCursor(at: point)
    }

    /// A pointer that jumps onto a control and rests sends only this event:
    /// entering the stack brings no `mouseMoved`, and the card under it shows
    /// its controls in its own `mouseEntered`, which can run after this one.
    /// Check again once the event is handled so the hand needs no second move.
    private func refreshCursor(at point: NSPoint) {
        updateCursor(at: point)
        DispatchQueue.main.async { [weak self] in
            guard let self, let window = self.window else { return }
            let now = self.convert(window.mouseLocationOutsideOfEventStream, from: nil)
            if self.bounds.contains(now) { self.updateCursor(at: now) }
        }
    }

    override func mouseExited(with event: NSEvent) {
        // Only this view's own area means the pointer left the stack; other
        // views forward their exits up the responder chain.
        guard event.type == .mouseExited, event.trackingArea === pointerTracking else { return }
        samplePointer(nil)
        updateCursor(at: nil)
        if stackCollapsed, pileExpandButton?.isPressed != true { setPileHovered(false) }
    }

    /// True while this stack shows a hand, so leaving it restores the arrow
    /// once instead of overriding cursors elsewhere on screen.
    private var showsHandCursor = false

    /// Shipping `button { cursor: pointer }`, the minimized pile's pointer and
    /// `.thumbnail-card { cursor: grab }` on a draggable card body.
    /// The nonactivating panel is rarely key, and AppKit applies cursor rects
    /// only in the key window, so set the cursor on every pointer sample as
    /// the Tauri host does. `BackgroundCursor` lets that take effect while
    /// Captures is not the active app.
    private func updateCursor(at point: NSPoint?) {
        if let point, let cursor = pointerCursor(at: point) {
            cursor.set(); showsHandCursor = true
        } else if showsHandCursor {
            NSCursor.arrow.set(); showsHandCursor = false
        }
    }

    /// The hand `point` (this view's coordinates) shows: pointing over an
    /// enabled preview control, open over a card that drags out as a file,
    /// nil (the arrow) elsewhere.
    func pointerCursor(at point: NSPoint) -> NSCursor? {
        var view = hitTest(superview.map { convert(point, to: $0) } ?? point)
        while let current = view, current !== self {
            if let button = current as? NSButton {
                return button.isEnabled && (button is MiniPreviewButton
                    || button is MiniPreviewOverflowCue || button is MiniPreviewExpandButton) ? .pointingHand : nil
            }
            if let card = current as? MiniPreviewCardView {
                return card.isOutboundFileDragEnabled ? .openHand : nil
            }
            view = current.superview
        }
        return nil
    }

    /// Whether `point` (this view's coordinates) is over an enabled preview control.
    func pointerTarget(at point: NSPoint) -> Bool { pointerCursor(at: point) == .pointingHand }

    /// Hold card hover off after an expand or a new capture until the pointer
    /// really moves. A pointer already outside the stack releases it at once.
    func lockCardHover(releaseIfPointerOutside: Bool = true) {
        _ = captures_preview_hover_lock_v1(&hoverLock, UInt32(CAPTURES_HOVER_LOCK_LOCK), 0, 0)
        cards.values.forEach { $0.hoverLockChanged() }
        if releaseIfPointerOutside, let window {
            let point = convert(window.mouseLocationOutsideOfEventStream, from: nil)
            samplePointer(bounds.contains(point) ? point : nil)
        }
    }

    /// Feed a pointer sample in this view's coordinates (nil when outside).
    func samplePointer(_ point: NSPoint?) {
        let wasLocked = hoverLock.locked
        if let point {
            _ = captures_preview_hover_lock_v1(&hoverLock, UInt32(CAPTURES_HOVER_LOCK_POINTER),
                                               Double(point.x), Double(point.y))
        } else {
            _ = captures_preview_hover_lock_v1(&hoverLock, UInt32(CAPTURES_HOVER_LOCK_POINTER_OUTSIDE), 0, 0)
        }
        if wasLocked != hoverLock.locked { cards.values.forEach { $0.hoverLockChanged() } }
    }

    @objc private func scrollBoundsChanged(_ notification: Notification) {
        updateOverflowCues()
        // Cards scroll under the cues' backdrops.
        overflowCues.forEach { $0.needsDisplay = true }
    }

    /// Show a cue only on an edge that hides cards (shared 1 px tolerance).
    func updateOverflowCues() {
        let edges = captures_preview_overflow_v1(Double(scrollOffsetY), Double(documentHeight),
                                                 Double(viewportHeight))
        for cue in overflowCues {
            let bit = UInt32(cue.above ? CAPTURES_PREVIEW_OVERFLOW_ABOVE : CAPTURES_PREVIEW_OVERFLOW_BELOW)
            cue.isHidden = stackClearing || edges & bit == 0
        }
    }

    /// Shipping `scrollStackBy`: scroll whole card slots, clamped to the content.
    func scrollStack(bySlots slots: Int32) {
        let target = captures_preview_scroll_target_v1(Double(scrollOffsetY), Double(documentHeight),
                                                       Double(viewportHeight), slots)
        let clip = scroll.contentView
        let duration = NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
            ? 0 : Double(tokens.number("dur-3")) / 1000
        NSAnimationContext.runAnimationGroup({ context in
            context.duration = duration
            context.timingFunction = CAMediaTimingFunction(name: .easeOut)
            clip.animator().setBoundsOrigin(NSPoint(x: 0, y: CGFloat(target)))
        }, completionHandler: { [weak self] in
            guard let self else { return }
            self.scroll.reflectScrolledClipView(self.scroll.contentView)
            self.updateOverflowCues()
        })
    }

    func updateSavedState(_ saved: Bool, for artifactID: String) {
        cards[artifactID]?.updateSaveButton(saved: saved)
    }

    func showSavedFeedback(for artifactID: String) { cards[artifactID]?.showSavedFeedback() }

    /// Shipping `shouldScrollThumbnailStackToEnd`: only a new card (or expanding
    /// the pile) lands on the newest capture; any other rebuild keeps the
    /// reader where they had scrolled, clamped to the new content.
    func continueScroll(from previous: MiniPreviewView) {
        guard !stackCollapsed, !previous.stackCollapsed,
              Set(artifactIDs).isSubset(of: previous.artifactIDs) else { return }
        let maxY = max(0, document.bounds.height - scroll.contentView.bounds.height)
        let targetY: CGFloat
        if anchoredAtTop {
            targetY = min(maxY, previous.scrollOffsetY)
        } else {
            let oldMaxY = max(0, previous.document.bounds.height - previous.scroll.contentView.bounds.height)
            let distanceFromBottom = max(0, oldMaxY - previous.scrollOffsetY)
            targetY = max(0, maxY - distanceFromBottom)
        }
        scroll.contentView.scroll(to: NSPoint(x: 0, y: targetY))
        scroll.reflectScrolledClipView(scroll.contentView)
        updateOverflowCues()
    }

    func continueFeedback(from previous: MiniPreviewView) {
        for (id, card) in cards {
            guard let old = previous.cards[id], !old.isExiting else { continue }
            card.continueFeedback(from: old)
        }
    }

    func setClipboardOwner(_ owner: String?, continuing previous: MiniPreviewView? = nil) {
        for (id, card) in cards {
            let old = previous?.cards[id]
            let started = old?.isExiting == false ? old?.clipboardArrivedAt : nil
            card.setClipboardCurrent(id == owner, startedAt: started)
        }
    }

    func isClipboardCurrent(for artifactID: String) -> Bool { cards[artifactID]?.clipboardCurrent == true }

    func metadataText(for artifactID: String) -> String? { cards[artifactID]?.metadataText }

    func setPreparedDragPath(_ path: String?, for artifactID: String) {
        cards[artifactID]?.preparedDragPath = path
    }

    func containsPreparedDragPath(_ path: String) -> Bool {
        cards.values.contains { $0.preparedDragPath == path }
    }

    func setDragEnded(_ callback: @escaping (String, NSPoint, NSDragOperation) -> Void) {
        for (id, card) in cards {
            card.dragEnded = { point, operation in callback(id, point, operation) }
        }
    }

    func setFileDragging(_ active: Bool, for artifactID: String) { cards[artifactID]?.setFileDragging(active) }

    func setDragBegan(_ callback: @escaping (String) -> Void) {
        for (id, card) in cards { card.dragBegan = { callback(id) } }
    }

    /// The card whose file is out shows its drag style's `pose`; cards
    /// older than it follow its slot as it closes toward the anchored edge.
    func setDragOut(_ id: String, pose: CapturesPreviewDragPose) {
        guard !stackCollapsed else { return }
        dragOut = (id, pose)
        cards[id]?.applyDragPose(pose)
        layoutTransient()
        // A held hovering reorder follows the slot the pose opens.
        if reorderTimer == nil, reorder?.id == id { tickReorder() }
    }

    func clearDragOut(_ id: String) {
        guard dragOut?.id == id else { return }
        dragOut = nil
        cards[id]?.applyDragPose(nil)
        layoutTransient()
    }

    private static var nowMs: Double { CACurrentMediaTime() * 1000 }

    private func beginReorder(_ id: String) -> Bool {
        guard !stackCollapsed, reorder == nil, dragOut == nil, exitingArtifactIDs.isEmpty,
              artifactIDs.count >= 2, let from = artifactIDs.firstIndex(of: id), let card = cards[id],
              let handle = captures_preview_reorder_new_v1(artifactIDs.count, from, anchoredAtTop,
                                                           Self.nowMs, NativeMotion.reduceMotion)
        else { return false }
        startReorder(handle, id: id, card: card)
        return true
    }

    private func startReorder(_ handle: OpaquePointer, id: String, card: MiniPreviewCardView) {
        reorder = (handle, id)
        if let owner = tooltipOwner { setTooltip(for: owner, visible: false) }
        card.carrying = true
        tickReorder()
    }

    /// Returns whether the pointer left the stack, so the press becomes a
    /// file drag.
    private func moveReorder(_ dy: CGFloat, pointer: NSPoint) -> Bool {
        guard let reorder, let card = cards[reorder.id] else { return false }
        captures_preview_reorder_pointer_v1(reorder.handle, Double(dy))
        tickReorder()
        let point = document.convert(pointer, from: nil)
        let tops = artifactIDs.compactMap { restLayouts[$0].map { CGFloat($0.y) } }
        guard var first = tops.min(), var last = tops.max() else { return false }
        last += card.frame.height
        let visible = document.visibleRect
        if visible.height > 0 {
            first = max(first, visible.minY)
            last = min(last, visible.maxY)
        }
        let outside = max(0, card.frame.minX - point.x, point.x - card.frame.maxX)
        let beyond = max(first - point.y, point.y - last)
        return captures_preview_reorder_escapes_v1(Double(outside), Double(beyond))
    }

    private func endReorder(cancel: Bool) {
        guard let reorder else { return }
        captures_preview_reorder_release_v1(reorder.handle, cancel, Self.nowMs)
        tickReorder()
    }

    private func tickReorder() {
        guard let current = reorder else { return }
        var offsets = [Double](repeating: 0, count: artifactIDs.count)
        var lift = 0.0, from = 0, to = 0
        // A card whose file is out hands its closing slot to the reorder, so
        // the slot reopening and the cards making room never add up.
        let slot = dragOut.flatMap { $0.id == current.id ? $0.pose.slot : nil } ?? 1
        captures_preview_reorder_set_slot_v1(current.handle, slot)
        let settled = captures_preview_reorder_frame_v1(current.handle, Self.nowMs, &offsets, offsets.count,
                                                        &lift, &from, &to)
        for (index, id) in artifactIDs.enumerated() { reorderOffsets[id] = CGFloat(offsets[index]) }
        cards[current.id]?.setReorderLift(CGFloat(lift))
        guard settled else {
            layoutTransient()
            // A hovering file holds its open slot without ticking; the next
            // aim, pointer step, drag pose or release ticks again.
            if !captures_preview_reorder_moving_v1(current.handle) {
                reorderTimer?.invalidate(); reorderTimer = nil
            } else if reorderTimer == nil {
                let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in self?.tickReorder() }
                RunLoop.main.add(timer, forMode: .common)
                reorderTimer = timer
            }
            return
        }
        stopReorder()
        // The cards already sit in their new slots, where the rebuilt stack
        // lays them out without offsets.
        if from != to { reorderCommitted(current.id, to) } else { layoutTransient() }
    }

    private func stopReorder() {
        guard let current = reorder else { return }
        reorderTimer?.invalidate(); reorderTimer = nil
        captures_preview_reorder_free_v1(current.handle)
        reorder = nil
        hoverReorder = false
        reorderOffsets.removeAll()
        if let card = cards[current.id] { card.carrying = false; card.setReorderLift(0) }
    }

    /// The stack is being replaced: drop a reorder in progress.
    func cancelTransients() {
        stopReorder()
        layoutTransient()
    }

    /// Place cards off their rest slots for a reorder or a closing slot,
    /// and back on them once neither runs.
    private func layoutTransient() {
        guard !stackCollapsed else { return }
        let active = reorder != nil || dragOut != nil
        guard active || transientLayout else { return }
        transientLayout = active
        // A carried card's slot moves with its reorder instead.
        let dragIndex = dragOut.flatMap { $0.id == reorder?.id ? nil : artifactIDs.firstIndex(of: $0.id) }
        let shift = dragOut.map { CGFloat(captures_preview_closing_shift_v1($0.pose.slot, anchoredAtTop)) } ?? 0
        CATransaction.begin(); CATransaction.setDisableActions(true)
        for (index, id) in artifactIDs.enumerated() where !exitingArtifactIDs.contains(id) {
            guard let card = cards[id], let rest = restLayouts[id] else { continue }
            // Do not clobber a survivor's active exit-settle animation when an
            // unrelated file drag-out ticks.
            guard card.layer?.animation(forKey: "preview-settle-position") == nil else { continue }
            var y = CGFloat(rest.y) + (reorderOffsets[id] ?? 0)
            if let dragIndex, index < dragIndex { y += shift }
            guard card.settledOrigin.y != y else { continue }
            card.setFrameOrigin(NSPoint(x: card.frame.minX, y: y))
        }
        CATransaction.commit()
    }

    func continueFileDrags(from previous: MiniPreviewView) {
        for (id, card) in cards where previous.cards[id]?.fileDragStarted == true
            && generations[id] == previous.generations[id] {
            card.setFileDragging(true)
        }
    }

    /// `id`'s file came back onto the stack at `screenPoint`: its index and
    /// the slot under the pointer, or nil when the stack cannot move it.
    func landing(for id: String, at screenPoint: NSPoint) -> (from: Int, to: Int)? {
        guard !stackCollapsed, reorder == nil, exitingArtifactIDs.isEmpty, artifactIDs.count >= 2,
              let from = artifactIDs.firstIndex(of: id), let to = dropSlot(at: screenPoint)
        else { return nil }
        return (from, to)
    }

    /// The slot a drag of `id` that begins at `screenPoint` over the stack
    /// departs from: the one under the pointer (the card's own, or the one a
    /// reorder that escaped into the drag had carried it to).
    func departureSlot(for id: String, at screenPoint: NSPoint) -> Int? {
        dropSlot(at: screenPoint) ?? artifactIDs.firstIndex(of: id)
    }

    /// Whether `screenPoint` crosses into a slot other than `departure`, the
    /// one a drag of `id` that is still leaving departs from.
    func aimsElsewhere(_ id: String, at screenPoint: NSPoint, from departure: Int?) -> Bool {
        guard let departure, let to = hoverSlot(for: id, at: screenPoint, from: departure) else { return false }
        return to != departure
    }

    private func contentY(at screenPoint: NSPoint) -> Double? {
        guard let window else { return nil }
        return Double(document.convert(window.convertPoint(fromScreen: screenPoint), from: nil).y)
    }

    /// The chronological slot nearest `screenPoint` (when dropping without a
    /// prior hover slot).
    private func dropSlot(at screenPoint: NSPoint) -> Int? {
        guard !artifactIDs.isEmpty, let y = contentY(at: screenPoint) else { return nil }
        return Int(captures_preview_drop_index_v1(artifactIDs.count, y, anchoredAtTop))
    }

    /// The chronological slot a hovering file aims at relative to its current
    /// slot (or `departure`, the one a drag still leaving departs from),
    /// using the shared hysteresis so crossing a card gap never flips
    /// prematurely.
    private func hoverSlot(for id: String, at screenPoint: NSPoint, from departure: Int? = nil) -> Int? {
        guard !artifactIDs.isEmpty, let from = artifactIDs.firstIndex(of: id),
              let y = contentY(at: screenPoint) else { return nil }
        let current: Int
        if let departure {
            current = departure
        } else if hoverReorder, let reorder, reorder.id == id,
           captures_preview_reorder_is_hovering_v1(reorder.handle) {
            current = Int(captures_preview_reorder_to_v1(reorder.handle))
        } else {
            current = from
        }
        return Int(captures_preview_hover_drop_index_v1(artifactIDs.count, current, y, anchoredAtTop))
    }

    /// `id`'s file is back over the stack at `screenPoint`, or left it
    /// (nil): the cards it would pass open the slot under the pointer (its
    /// home slot once the file left), until `landHover` or `cancelHover`.
    /// A drag that was still leaving aims from `departure`.
    func hoverDragOut(_ id: String, at screenPoint: NSPoint?, from departure: Int? = nil) {
        guard let from = artifactIDs.firstIndex(of: id) else { return }
        let to = screenPoint.flatMap { hoverSlot(for: id, at: $0, from: departure) } ?? from
        let settled = !stackCollapsed && exitingArtifactIDs.isEmpty
        if let reorder, reorder.id == id {
            if hoverReorder {
                let before = Int(captures_preview_reorder_to_v1(reorder.handle))
                captures_preview_reorder_aim_v1(reorder.handle, to)
                if to != before || captures_preview_reorder_moving_v1(reorder.handle) {
                    tickReorder()
                }
            } else if settled, to != from {
                // Take over a cancelled direct carry still gliding home.
                hoverReorder = true
                captures_preview_reorder_resume_hover_v1(reorder.handle, to)
                tickReorder()
            }
            return
        }
        if reorder == nil, to != from, settled, let card = cards[id],
           let handle = captures_preview_reorder_hovering_v1(artifactIDs.count, from, anchoredAtTop,
                                                             Self.nowMs, NativeMotion.reduceMotion) {
            startReorder(handle, id: id, card: card)
            hoverReorder = true
            captures_preview_reorder_aim_v1(handle, to)
            tickReorder()
        }
    }

    /// `id`'s file was dropped on the stack at `screenPoint` while hovering
    /// it (or while a cancelled direct carry of `id` was still gliding home):
    /// the card lands in the slot there. False when no reorder was active.
    func landHover(_ id: String, at screenPoint: NSPoint) -> Bool {
        guard let reorder, reorder.id == id else { return false }
        if hoverReorder {
            if let to = hoverSlot(for: id, at: screenPoint) {
                captures_preview_reorder_aim_v1(reorder.handle, to)
            }
        } else if let to = dropSlot(at: screenPoint) {
            captures_preview_reorder_resume_hover_v1(reorder.handle, to)
        } else {
            return false
        }
        hoverReorder = false
        captures_preview_reorder_release_v1(reorder.handle, false, Self.nowMs)
        tickReorder()
        return true
    }

    /// `id`'s drag ended anywhere else: a slot opened for it closes.
    func cancelHover(_ id: String) {
        guard hoverReorder, let reorder, reorder.id == id else { return }
        hoverReorder = false
        captures_preview_reorder_release_v1(reorder.handle, true, Self.nowMs)
        tickReorder()
    }

    /// The card returns into chronological `to` as if carried there: the
    /// cards it passes glide out of its way, then the order commits.
    func beginLanding(_ id: String, from: Int, to: Int) {
        guard reorder == nil, let card = cards[id],
              let handle = captures_preview_reorder_landing_v1(artifactIDs.count, from, to, anchoredAtTop,
                                                               Self.nowMs, NativeMotion.reduceMotion)
        else { return }
        startReorder(handle, id: id, card: card)
    }

    /// Shipping `thumbnail-arrive`: a newly decoded card rises, fades in and
    /// sharpens from its 3 px blur. Presentation-only; skipped under Reduce Motion.
    @discardableResult func playArrival(for artifactID: String) -> Bool {
        guard let card = cards[artifactID] else { return false }
        card.playArrivalBlur()
        return NativeMotion.play("preview_card_arrive", on: card, tokens: tokens) > 0
    }

    func statusText(for artifactID: String) -> String? { cards[artifactID]?.statusText }

    func activatePileExpand() { pileExpandButton?.performClick(nil) }

    private func pileExpandFrame(hovered: Bool) -> NSRect? {
        guard let front = pileFrontFrame else { return nil }
        let extents = captures_preview_pile_hit_extents_v1(
            artifactIDs.count, hovered, pileGravity, anchoredAtTop)
        let above = CGFloat(extents.above), below = CGFloat(extents.below)
        return NSRect(x: front.minX, y: front.minY - above,
                      width: front.width, height: front.height + above + below)
    }

    func setPileHovered(_ hovered: Bool) {
        guard hovered != pileHovered else { return }
        pileHovered = hovered
        pileExpandButton?.assumedHovered = hovered
        if let frame = pileExpandFrame(hovered: hovered) {
            pileExpandButton?.frame = frame
        }
        animatePile(hovered: hovered)
    }

    /// Ease every card to its rest or fanned pose from where it is now over
    /// `--stack-fan-dur` / `--stack-fan-ease`, each layer 16 ms later per
    /// depth: the lift cascades instead of moving as a slab.
    private func animatePile(hovered: Bool) {
        let fan = NativeMotion.transition("preview_stack_fan", tokens: tokens)
        for (id, card) in cards {
            guard let layout = (hovered ? hoverLayouts[id] : restLayouts[id]) else { continue }
            let origin = pileOrigin(id, layout: layout, hovered: hovered)
            guard fan.duration > 0, window?.isVisible == true, let layer = card.layer else {
                card.setFrameOrigin(origin)
                continue
            }
            let from = (layer.presentation() ?? layer).position
            CATransaction.begin(); CATransaction.setDisableActions(true)
            card.setFrameOrigin(origin)
            CATransaction.commit()
            let move = CABasicAnimation(keyPath: "position")
            move.fromValue = NSValue(point: from)
            move.toValue = NSValue(point: layer.position)
            move.duration = fan.duration
            move.timingFunction = fan.timing
            move.beginTime = layer.convertTime(CACurrentMediaTime(), from: nil)
                + captures_preview_fan_delay_ms_v1(layout.depth, false) / 1000
            move.fillMode = .backwards
            layer.add(move, forKey: "pile-fan-position")
        }
        applyPilePoses(hovered: hovered, duration: fan.duration, timing: fan.timing)
    }

    /// Dragging the pile re-derives gravity (shipping updates it per move),
    /// so the spin fades in toward the middle of the screen.
    func updatePileGravity(_ gravity: Double, topAnchor: Bool,
                           layouts: [String: CapturesPreviewCardLayout],
                           hoverLayouts: [String: CapturesPreviewCardLayout]) {
        guard stackCollapsed, gravity != pileGravity || topAnchor != anchoredAtTop else { return }
        anchoredAtTop = topAnchor; restLayouts = layouts; self.hoverLayouts = hoverLayouts
        pileGravity = gravity
        for (id, card) in cards {
            guard let layout = (pileHovered ? hoverLayouts[id] : restLayouts[id]) else { continue }
            card.layer?.removeAnimation(forKey: "pile-pose")
            card.layer?.removeAnimation(forKey: "pile-fan-position")
            card.setFrameOrigin(pileOrigin(id, layout: layout, hovered: pileHovered))
        }
        if let frame = pileExpandFrame(hovered: pileHovered) {
            pileExpandButton?.frame = frame
        }
        applyPilePoses(hovered: pileHovered, duration: 0)
        if carryReady { applyCarryPoses() }
    }

    // Shipping drag sway (`.thumbnail-stack-drag-sway`): once a carry has
    // held the fan open for its gather (`thumbnailStackFanCollapseMs`), the
    // rear cards lean with the pointer's velocity through the shared spring;
    // dropping eases them back over the fan's staggered transition.
    private var carryStarted: CFTimeInterval?
    private var carryReady = false
    private var carrySway = CapturesDragSway()
    private var carryPointer: NSPoint?
    private var carrySample: (point: NSPoint, time: CFTimeInterval)?
    private var carryTimer: Timer?
    /// The carried pile's lean now, in points (y down), for tests.
    var pileLean: (x: Double, y: Double) { (carrySway.position_x, carrySway.position_y) }

    /// A carry's desktop pointer (screen points), or nil when it ends.
    func carryPile(at point: NSPoint?) {
        guard stackCollapsed else { return }
        guard let point else { endCarry(); return }
        carryPointer = point
        if carryStarted == nil {
            carryStarted = CACurrentMediaTime(); carryReady = false
            carrySway = CapturesDragSway(); carrySample = nil
        }
        guard !NativeMotion.reduceMotion, carryTimer == nil else { return }
        let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in self?.stepCarry() }
        RunLoop.main.add(timer, forMode: .common)
        carryTimer = timer
    }

    /// One display frame of the carry: wait out the gather, then tick the
    /// lean with the pointer's step since the last frame.
    func stepCarry(now: CFTimeInterval = CACurrentMediaTime()) {
        guard let started = carryStarted, let pointer = carryPointer else { stopCarryTimer(); return }
        if !carryReady {
            let fan = NativeMotion.transition("preview_stack_fan", tokens: tokens)
            let deepest = restLayouts.values.map(\.depth).max() ?? 0
            guard now - started >= fan.duration + captures_preview_fan_delay_ms_v1(deepest, false) / 1000
            else { return }
            carryReady = true; carrySway = CapturesDragSway(); carrySample = (point: pointer, time: now)
        }
        let last = carrySample ?? (point: pointer, time: now - 0.016)
        // Screen y points up; the shipping lean's y points down.
        let settled = captures_preview_drag_sway_tick_v1(&carrySway, Double(pointer.x - last.point.x),
            Double(last.point.y - pointer.y), (now - last.time) * 1000, NativeMotion.reduceMotion)
        carrySample = (point: pointer, time: now)
        applyCarryPoses()
        // A still pointer lets the timer stop; the next sample restarts it.
        if settled { stopCarryTimer() }
    }

    private func stopCarryTimer() { carryTimer?.invalidate(); carryTimer = nil }

    private func endCarry() {
        let leaned = carryReady && (carrySway.position_x != 0 || carrySway.position_y != 0)
        stopCarryTimer()
        carryStarted = nil; carryReady = false; carrySway = CapturesDragSway()
        carrySample = nil; carryPointer = nil
        if leaned { animatePile(hovered: pileHovered) }
    }

    /// The fanned pile with the current lean, applied at once.
    private func applyCarryPoses() {
        CATransaction.begin(); CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        for (id, card) in cards {
            guard let layout = hoverLayouts[id], layout.depth > 0, let layer = card.layer else { continue }
            var pose = CapturesPreviewPilePose()
            var matrix = [Double](repeating: 0, count: 9)
            let ok = id.withCString { name in
                matrix.withUnsafeMutableBufferPointer {
                    captures_preview_pile_sway_pose_v1(name, layout.depth, pileGravity, anchoredAtTop,
                        carrySway.position_x, carrySway.position_y, &pose, $0.baseAddress)
                }
            }
            guard ok else { continue }
            layer.removeAnimation(forKey: "pile-pose"); layer.removeAnimation(forKey: "pile-fan-position")
            card.setFrameOrigin(NSPoint(x: CGFloat(geometry.padding) + CGFloat(pose.dx),
                                        y: CGFloat(layout.y) + CGFloat(pose.slot_dy)))
            layer.transform = Self.pileTransform(projection: matrix, size: card.bounds.size,
                                                 anchorPoint: layer.anchorPoint, flipped: document.isFlipped)
        }
    }

    /// Shipping rear-card pile pose (`captures_preview_pile_pose_v1`).
    func pilePose(for id: String, depth: Int, hovered: Bool,
                  gravity: Double? = nil) -> CapturesPreviewPilePose? {
        guard depth > 0 else { return nil }
        var pose = CapturesPreviewPilePose()
        let ok = id.withCString {
            captures_preview_pile_pose_v1($0, depth, hovered, gravity ?? pileGravity, anchoredAtTop, &pose)
        }
        return ok ? pose : nil
    }

    /// The card origin: its slot plus the pose's recession, jitter and drift.
    private func pileOrigin(_ id: String, layout: CapturesPreviewCardLayout, hovered: Bool) -> NSPoint {
        let pose = pilePose(for: id, depth: layout.depth, hovered: hovered)
        return NSPoint(x: CGFloat(geometry.padding) + CGFloat(pose?.dx ?? 0),
                       y: CGFloat(layout.y) + CGFloat(pose?.slot_dy ?? 0))
    }

    /// Shipping rear-card 3D pose (`captures_preview_pile_projection_v1`).
    func pileProjection(for id: String, depth: Int, hovered: Bool, gravity: Double? = nil) -> [Double]? {
        guard depth > 0 else { return nil }
        var matrix = [Double](repeating: 0, count: 9)
        let ok = id.withCString { name in
            matrix.withUnsafeMutableBufferPointer {
                captures_preview_pile_projection_v1(name, depth, hovered, gravity ?? pileGravity, anchoredAtTop,
                                                    $0.baseAddress)
            }
        }
        return ok ? matrix : nil
    }

    /// The shared pose's projective map (row-major 3×3 on card-centre points,
    /// y down) as a layer transform about the card centre. Core Animation
    /// divides by w, so the `rotateX` tilt keeps its keystone.
    static func pileTransform(projection m: [Double], size: CGSize, anchorPoint: CGPoint,
                              flipped: Bool) -> CATransform3D {
        guard m.count == 9 else { return CATransform3DIdentity }
        let centre = CGPoint(x: (0.5 - anchorPoint.x) * size.width, y: (0.5 - anchorPoint.y) * size.height)
        // A y-up layer sees the y-down map conjugated by a y flip.
        let f: Double = flipped ? 1 : -1
        var map = CATransform3DIdentity
        map.m11 = CGFloat(m[0]); map.m21 = CGFloat(m[1] * f); map.m41 = CGFloat(m[2])
        map.m12 = CGFloat(m[3] * f); map.m22 = CGFloat(m[4]); map.m42 = CGFloat(m[5] * f)
        map.m14 = CGFloat(m[6]); map.m24 = CGFloat(m[7] * f); map.m44 = CGFloat(m[8])
        var transform = CATransform3DMakeTranslation(-centre.x, -centre.y, 0)
        transform = CATransform3DConcat(transform, map)
        return CATransform3DConcat(transform, CATransform3DMakeTranslation(centre.x, centre.y, 0))
    }

    private func applyPilePoses(hovered: Bool, duration: CFTimeInterval,
                                timing: CAMediaTimingFunction? = nil) {
        guard stackCollapsed else { return }
        for (id, card) in cards {
            guard let layout = (hovered ? hoverLayouts[id] : restLayouts[id]),
                  let layer = card.layer else { continue }
            let target = pileProjection(for: id, depth: layout.depth, hovered: hovered).map {
                Self.pileTransform(projection: $0, size: card.bounds.size, anchorPoint: layer.anchorPoint,
                                   flipped: document.isFlipped)
            } ?? CATransform3DIdentity
            let delay = captures_preview_fan_delay_ms_v1(layout.depth, false) / 1000
            card.setDepthBlur(captures_preview_pile_media_blur_v1(layout.depth, hovered), duration: duration,
                              timing: timing, delay: captures_preview_fan_delay_ms_v1(layout.depth, true) / 1000)
            card.setPileGlow(hovered, duration: duration, timing: timing, delay: delay)
            if duration > 0 {
                let animation = CABasicAnimation(keyPath: "transform")
                animation.fromValue = NSValue(caTransform3D: layer.presentation()?.transform ?? layer.transform)
                animation.toValue = NSValue(caTransform3D: target)
                animation.duration = duration
                animation.timingFunction = timing ?? CAMediaTimingFunction(name: .easeInEaseOut)
                animation.beginTime = layer.convertTime(CACurrentMediaTime(), from: nil) + delay
                animation.fillMode = .backwards
                layer.add(animation, forKey: "pile-pose")
            }
            layer.transform = target
        }
    }
}

final class MiniPreviewPanel: NSPanel {
    let previewView: MiniPreviewView
    /// Shipping's nonactivating panel is key-capable, so Tab reaches the card
    /// controls. Here it takes keyboard focus only while Captures is already
    /// active (Ctrl-F6, Cmd-`), never from a click over another app, and
    /// `becomesKeyOnlyIfNeeded` keeps clicks from taking focus from an editor.
    override var canBecomeKey: Bool { NSApp.isActive }
    override var canBecomeMain: Bool { false }
    /// Ordering the panel in already makes its initial card first responder;
    /// that focus shows chrome only once the panel is key (Ctrl-F6, Cmd-`).
    override func becomeKey() { super.becomeKey(); previewView.keyStateChanged() }
    override func resignKey() { super.resignKey(); previewView.keyStateChanged() }
    /// Escape (keyboard focus only arrives through Ctrl-F6 or Cmd-`)
    /// collapses an expanded stack, as on Windows and Linux.
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53, previewView.collapseFromKeyboard() { return }
        super.keyDown(with: event)
    }

    init(frame: NSRect, geometry: CapturesPreviewGeometry, contentHeight: Double,
         resources: [String: MiniPreviewResource], ids: [String],
         layouts: [String: CapturesPreviewCardLayout],
         hoverLayouts: [String: CapturesPreviewCardLayout] = [:], collapsed: Bool,
         topAnchor: Bool, rightAnchor: Bool, tokens: Tokens, pileGravity: Double? = nil,
         copy: @escaping (String) -> Void,
         save: @escaping (String) -> Void, open: @escaping (String) -> Void,
         trash: @escaping (String) -> Void, dismiss: @escaping (String) -> Void,
         discard: @escaping (String) -> Void = { _ in },
         setCollapsed: @escaping (Bool) -> Void,
         clearAll: @escaping () -> Void, move: @escaping (NSPoint) -> Void = { _ in },
         reusing previous: MiniPreviewView? = nil) {
        previewView = MiniPreviewView(geometry: geometry, contentHeight: contentHeight,
            resources: resources, ids: ids,
            layouts: layouts, hoverLayouts: hoverLayouts, collapsed: collapsed,
            topAnchor: topAnchor, rightAnchor: rightAnchor, tokens: tokens, pileGravity: pileGravity,
            copy: copy, save: save, open: open, trash: trash, dismiss: dismiss, discard: discard,
            setCollapsed: setCollapsed, clearAll: clearAll, move: move, reusing: previous)
        super.init(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel],
                   backing: .buffered, defer: false)
        isReleasedWhenClosed = false; isOpaque = false; backgroundColor = .clear
        hasShadow = false; level = .floating
        // Rebuilds swap panels (after Collapse's flight, exits, Clear all);
        // AppKit's inferred order-in/out zoom made the settled pile shrink and
        // spring back. The cards carry all the motion themselves.
        animationBehavior = .none
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        hidesOnDeactivate = false; isMovable = false; contentView = previewView
        becomesKeyOnlyIfNeeded = true
        previewView.installKeyViewLoop(in: self)
        registerForDraggedTypes([.fileURL])
        setAccessibilityLabel(ids.count == 1 ? "Screenshot mini preview" : "Screenshot mini previews")
    }

    /// One of the stack's own cards is dragged over it, at this screen
    /// point, or left it (nil).
    var dragHover: (NSPoint?) -> Void = { _ in }
    /// True after AppKit exited this drop target (including Esc-cancel while
    /// hovering), cleared on re-entry or drop.
    private(set) var dragTargetExited = false

    @objc func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        guard let url = sender.draggingPasteboard.string(forType: .fileURL).flatMap(URL.init(string:)),
              previewView.containsPreparedDragPath(url.path) else { return [] }
        dragTargetExited = false
        dragHover(convertPoint(toScreen: sender.draggingLocation))
        return .copy
    }

    @objc func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation { draggingEntered(sender) }

    @objc func draggingExited(_ sender: NSDraggingInfo?) {
        dragTargetExited = true
        dragHover(nil)
    }

    @objc func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        dragTargetExited = false
        return draggingEntered(sender).contains(.copy)
    }
}

/// How a card leaves the stack: Close's streak, or Delete's dust.
enum MiniPreviewExitKind { case dismiss, dust }

/// How a History Restore ended (`MiniPreviewController.restore`).
enum MiniPreviewRestoreOutcome {
    case shown
    /// The card was already in the stack; nothing moved.
    case alreadyShowing
    /// The card was dismissed, cleared or replaced before it decoded.
    case cancelled
    case failed(Error)
}

/// AppKit presentation for recent screenshots. Rust owns visibility,
/// membership/order/collapse, card layout, and monitor-relative placement.
final class MiniPreviewController {
    typealias ArtifactAction = (CaptureArtifact) -> Void

    private let policy: NativePreviewPolicy
    private let stack: NativePreviewStack
    var restartArtifactIDs: [String] { stack.ids }
    private var tokens: Tokens
    private let customImageLoader: ((String) throws -> NSImage)?
    private let screenProvider: () -> [NSScreen]
    private var panel: MiniPreviewPanel?
    private var resources: [String: MiniPreviewResource] = [:]
    private(set) var settings = MiniPreviewSettings(enabled: false, placement: "bottom_right",
                                               includeInCaptures: false)
    private var screenID: String?
    private(set) var stackOrigin: CapturesPreviewOrigin?
    private var draggedPlacement: String?
    private var stackPlacement: String { stackOrigin == nil ? settings.placement : draggedPlacement ?? settings.placement }
    private var pendingDecodes: [String: Int] = [:]
    private var cardGenerations: [String: Int] = [:]
    private var busyActions: [String: Int] = [:]
    private var preparedDrags: [String: (imagePath: String, previewPath: String, path: String)] = [:]
    /// The card whose file is out, playing its drag style until it settles.
    private var dragOut: MiniPreviewDragOut?
    private var visibilityPendingArtifactID: String?
    private var nextDecodeToken = 0
    /// The capture this app last copied, valid until the pasteboard changes.
    private var clipboardOwner: (pasteboard: NSPasteboard, changeCount: Int, artifactID: String)?
    private var clipboardTimer: Timer?
    /// Captures an open screenshot editor window shows (visible or minimized).
    private var editorArtifactIDs: Set<String> = []
    private var editorPresence: [String: CapturesEditorPresence] = [:]
    private var editorPresenceWake: DispatchWorkItem?
    /// The rebuild that ends running exits and flights (the panel keeps its
    /// old layout until then), and when it is due.
    private var viewTransition: DispatchWorkItem?
    private var viewTransitionDeadline: CFTimeInterval = 0
    /// Ordinary exits survive arrivals; Clear-owned holds and flights do not.
    private var exitDeadlines: [String: CFTimeInterval] = [:]
    /// When each card arrived, so a rebuilt stack resumes its highlight.
    private var arrivals: [String: CFTimeInterval] = [:]
    /// Captures whose last clipboard copy failed ("Clipboard unavailable").
    private var copyFailures: Set<String> = []
    /// Saved cards whose Delete dissolved before their export moves to the
    /// Trash (shipping's order); a failed Trash puts them back in their slot.
    private var trashing: [String: (resource: MiniPreviewResource, index: Int, generation: Int?,
                                    screenID: String?, origin: CapturesPreviewOrigin?, placement: String?)] = [:]
    var copyArtifact: ArtifactAction = { _ in }
    var saveArtifact: ArtifactAction = { _ in }
    var openArtifact: ArtifactAction = { _ in }
    var trashArtifact: ArtifactAction = { _ in }
    var prepareDrag: (CaptureArtifact, @escaping (String?) -> Void) -> Void = { _, completion in
        completion(nil)
    }
    deinit {
        clipboardTimer?.invalidate()
        editorPresenceWake?.cancel()
        viewTransition?.cancel()
    }
    var presentedArtifactID: String? { stack.ids.last }
    var presentedArtifactIDs: [String] { stack.ids }
    var decodedArtifactIDs: [String] { stack.ids.filter { resources[$0] != nil } }
    var isCollapsed: Bool { stack.isCollapsed }
    var isPanelVisible: Bool { panel?.isVisible == true }
    /// The stack on screen, for tests (it may still show exiting cards).
    var previewView: MiniPreviewView? { panel?.previewView }
    func statusText(for artifactID: String) -> String? {
        panel?.previewView.statusText(for: artifactID)
    }
    func isClipboardCurrent(for artifactID: String) -> Bool {
        panel?.previewView.isClipboardCurrent(for: artifactID) == true
    }
    func metadataText(for artifactID: String) -> String? {
        panel?.previewView.metadataText(for: artifactID)
    }

    /// Record that `artifactID` was just written to `pasteboard`.
    func recordClipboardCopy(artifactID: String, pasteboard: NSPasteboard) {
        precondition(Thread.isMainThread)
        clipboardOwner = (pasteboard, pasteboard.changeCount, artifactID)
        refreshClipboardOwner()
    }

    func showSavedFeedback(for artifactID: String) {
        panel?.previewView.showSavedFeedback(for: artifactID)
    }

    /// A copy of `artifactID` failed or succeeded: shipping warns
    /// "Clipboard unavailable" on the card until a copy works.
    func recordCopyResult(artifactID: String, succeeded: Bool) {
        precondition(Thread.isMainThread)
        if succeeded { copyFailures.remove(artifactID) } else if stack.ids.contains(artifactID) {
            copyFailures.insert(artifactID)
        }
        panel?.previewView.setCopyFailed(!succeeded && stack.ids.contains(artifactID), for: artifactID)
    }

    func warningText(for artifactID: String) -> String? { panel?.previewView.warningText(for: artifactID) }

    /// Whether exits or a flight are still playing before the stack rebuilds.
    var isTransitioning: Bool { viewTransition != nil }

    /// Rebuild once every running exit or flight has ended.
    private func scheduleRebuild(after seconds: Double) {
        let deadline = CACurrentMediaTime() + seconds
        guard viewTransition == nil || deadline > viewTransitionDeadline else { return }
        viewTransition?.cancel()
        viewTransitionDeadline = deadline
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.viewTransition = nil
            self.finishView()
        }
        viewTransition = work
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds, execute: work)
    }

    /// End running exits and flights now.
    private func settleTransitions() {
        guard let work = viewTransition else { return }
        work.cancel(); viewTransition = nil
        finishView()
    }

    /// Show the stack as it now is: rebuilt, or closed when empty.
    private func finishView() {
        exitDeadlines.removeAll()
        if stack.ids.isEmpty || !settings.enabled {
            panel?.close(); panel = nil; screenID = nil; stackOrigin = nil
            refreshClipboardOwner()
        } else {
            makePanel(); updateVisibility()
        }
    }

    /// The host's open screenshot editors changed: cards whose capture is in
    /// one show the "In editor" pill and ring; a closed editor plays the
    /// shared leave and Edit linger.
    func setEditorArtifacts(_ ids: Set<String>) {
        precondition(Thread.isMainThread)
        editorArtifactIDs = ids
        updateEditorPresence(animated: true)
    }

    func editorPhase(for artifactID: String) -> UInt32 {
        editorPresence[artifactID]?.phase ?? UInt32(CAPTURES_EDITOR_PHASE_IDLE)
    }

    private static var presenceClockMs: Double { ProcessInfo.processInfo.systemUptime * 1000 }

    private func updateEditorPresence(animated: Bool) {
        editorPresenceWake?.cancel(); editorPresenceWake = nil
        let now = Self.presenceClockMs
        let reduced = NativeMotion.reduceMotion
        var wake: Double?
        var next: [String: CapturesEditorPresence] = [:]
        for id in stack.ids {
            var presence = editorPresence[id]
                ?? CapturesEditorPresence(active: false, phase: UInt32(CAPTURES_EDITOR_PHASE_IDLE), since_ms: now)
            if captures_preview_editor_presence_update_v1(&presence, editorArtifactIDs.contains(id), now, reduced) {
                panel?.previewView.setEditorPhase(presence.phase, for: id, animated: animated)
            }
            next[id] = presence
            let wait = captures_preview_editor_presence_next_v1(presence, now, reduced)
            if wait >= 0 { wake = min(wake ?? wait, wait) }
        }
        editorPresence = next
        guard let wake else { return }
        let work = DispatchWorkItem { [weak self] in self?.updateEditorPresence(animated: true) }
        editorPresenceWake = work
        DispatchQueue.main.asyncAfter(deadline: .now() + wake / 1000 + 0.001, execute: work)
    }

    /// Forget ownership once another write changes the pasteboard, then show
    /// the shipping chip only on the card that still owns it.
    func refreshClipboardOwner(continuing previous: MiniPreviewView? = nil) {
        if let owner = clipboardOwner, owner.pasteboard.changeCount != owner.changeCount {
            clipboardOwner = nil
        }
        panel?.previewView.setClipboardOwner(clipboardOwner?.artifactID, continuing: previous)
        if clipboardOwner != nil, panel?.isVisible == true, !stack.isCollapsed {
            guard clipboardTimer == nil else { return }
            let timer = Timer(timeInterval: 1, repeats: true) { [weak self] _ in
                self?.refreshClipboardOwner()
            }
            // The chip may lag a copy elsewhere slightly; let macOS coalesce the wakeup.
            timer.tolerance = 0.5
            RunLoop.main.add(timer, forMode: .common); clipboardTimer = timer
        } else {
            clipboardTimer?.invalidate(); clipboardTimer = nil
        }
    }

    init(tokens: Tokens, policy: NativePreviewPolicy = NativePreviewPolicy(),
         stack: NativePreviewStack = NativePreviewStack(),
         screenProvider: @escaping () -> [NSScreen] = { NSScreen.screens },
         imageLoader: ((String) throws -> NSImage)? = nil) {
        self.tokens = tokens; self.policy = policy; self.stack = stack
        self.screenProvider = screenProvider; self.customImageLoader = imageLoader
    }

    func beginCapture(settings: MiniPreviewSettings) -> UInt64? {
        precondition(Thread.isMainThread)
        if !settings.enabled || self.settings.placement != settings.placement { stackOrigin = nil }
        self.settings = settings
        guard let generation = policy.beginCapture() else { return nil }
        policy.suppressCaptureUI(true)
        updateVisibility()
        return generation
    }

    func restoreCapture(generation: UInt64?) {
        precondition(Thread.isMainThread)
        if let generation, policy.restore(generation: generation) {
            visibilityPendingArtifactID = nil
        }
        policy.suppressCaptureUI(false)
        updateVisibility()
    }

    func present(_ artifact: CaptureArtifact, on screenID: String,
                 settings: MiniPreviewSettings, generation: UInt64?) {
        precondition(Thread.isMainThread)
        self.settings = settings; self.screenID = screenID
        guard let generation, policy.wait(generation: generation, artifact: artifact.id) else {
            restoreCapture(generation: generation); return
        }
        guard stack.insert(artifact.id) else {
            restoreCapture(generation: generation); return
        }
        visibilityPendingArtifactID = artifact.id
        policy.suppressCaptureUI(false)
        decode(artifact) { _ in }
    }

    /// Shipping History Restore (`restore_history_artifact`): bring a
    /// screenshot back as the front card without a capture generation or
    /// clipboard copy. A card already in the stack stays where it is, like
    /// shipping, which never duplicates or reorders it. An empty stack opens
    /// on `screenID`; otherwise the pile keeps its display and position.
    /// `completion` runs on the main queue once the card decoded, failed,
    /// or was dismissed first.
    func restore(_ artifact: CaptureArtifact, on screenID: String?, settings: MiniPreviewSettings,
                 completion: @escaping (MiniPreviewRestoreOutcome) -> Void) {
        precondition(Thread.isMainThread)
        guard !stack.ids.contains(artifact.id) else {
            if stack.isCollapsed { setCollapsed(false) }
            completion(.alreadyShowing)
            return
        }
        if stack.ids.isEmpty {
            if !settings.enabled || self.settings.placement != settings.placement { stackOrigin = nil }
            self.screenID = screenID
        }
        self.settings = settings
        guard stack.insert(artifact.id) else { completion(.alreadyShowing); return }
        var restored = artifact
        restored.savedPath = artifact.availableSavedPath
        decode(restored) { [weak self] outcome in
            if case .shown = outcome, let self, self.stack.isCollapsed {
                self.setCollapsed(false)
            }
            completion(outcome)
        }
    }

    /// Decode a card just inserted into `stack` and present it.
    private func decode(_ artifact: CaptureArtifact,
                        completion: @escaping (MiniPreviewRestoreOutcome) -> Void) {
        nextDecodeToken &+= 1
        let decodeToken = nextDecodeToken
        pendingDecodes[artifact.id] = decodeToken
        cardGenerations[artifact.id] = decodeToken
        busyActions[artifact.id] = nil
        preparedDrags[artifact.id] = nil
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            guard let self else { return }
            let result = Result {
                if let customImageLoader = self.customImageLoader {
                    return try customImageLoader(artifact.previewPath)
                }
                return try MiniPreviewController.loadCardImage(
                    previewPath: artifact.previewPath,
                    imagePath: artifact.imagePath
                )
            }
            DispatchQueue.main.async { [weak self] in
                guard let self, self.pendingDecodes[artifact.id] == decodeToken,
                      self.stack.ids.contains(artifact.id) else { completion(.cancelled); return }
                self.pendingDecodes[artifact.id] = nil
                switch result {
                case .success(let image):
                    if self.policy.ready(artifact: artifact.id) {
                        self.visibilityPendingArtifactID = nil
                    }
                    self.resources[artifact.id] = MiniPreviewResource(artifact: artifact, image: image, generation: decodeToken)
                    self.arrivals[artifact.id] = CACurrentMediaTime()
                    if self.settings.enabled {
                        self.makePanel(preservingExits: true, reusingCards: true)
                        self.updateVisibility()
                        self.panel?.previewView.playArrival(for: artifact.id)
                        // A card appearing under a resting pointer waits for it to move.
                        self.panel?.previewView.lockCardHover()
                    } else {
                        self.panel?.close(); self.panel = nil
                        self.refreshClipboardOwner()
                    }
                    self.prepareFileDrag(for: artifact)
                    completion(.shown)
                case .failure(let error):
                    if self.visibilityPendingArtifactID == artifact.id,
                       self.policy.stopWaiting() {
                        self.visibilityPendingArtifactID = nil
                    }
                    _ = self.stack.remove(artifact.id)
                    self.resources[artifact.id] = nil
                    self.makePanel(preservingExits: true)
                    self.updateVisibility()
                    completion(.failed(error))
                }
            }
        }
    }

    /// Redraw the stack in a new appearance or accent.
    func restyle(_ tokens: Tokens) {
        precondition(Thread.isMainThread)
        self.tokens = tokens
        if settings.enabled, !stack.ids.isEmpty { makePanel(); updateVisibility() }
    }

    func updateSettings(_ settings: MiniPreviewSettings) {
        precondition(Thread.isMainThread)
        if !settings.enabled || self.settings.placement != settings.placement { stackOrigin = nil }
        // A new drag style alone applies to the next drag; the stack stays put.
        let styleOnly = self.settings.dragStyle != settings.dragStyle && self.settings.sameStack(as: settings)
        self.settings = settings
        guard !styleOnly else { return }
        if !settings.enabled {
            if stack.isCollapsed { stack.setCollapsed(false) }
            panel?.close(); panel = nil
            refreshClipboardOwner()
            return
        }
        if !stack.ids.isEmpty { makePanel() }
        updateVisibility()
    }

    func reconcileHistory(ids: Set<String>) {
        precondition(Thread.isMainThread)
        var changed = false
        for id in Array(pendingDecodes.keys) where !ids.contains(id) {
            pendingDecodes[id] = nil
            changed = stack.remove(id) || changed
            if visibilityPendingArtifactID == id, policy.stopWaiting() {
                visibilityPendingArtifactID = nil
                changed = true
            }
        }
        let removed = stack.ids.filter { !ids.contains($0) }
        for id in removed {
            _ = stack.remove(id); resources[id] = nil; preparedDrags[id] = nil
            cardGenerations[id] = nil
        }
        if changed || !removed.isEmpty {
            if settings.enabled { makePanel(preservingExits: true); updateVisibility() }
            else { panel?.close(); panel = nil; refreshClipboardOwner() }
        }
    }

    func setStatus(_ value: String, detail: String? = nil, for artifactID: String) {
        guard resources[artifactID] != nil else { return }
        panel?.previewView.setStatus(value, detail: detail, for: artifactID)
    }

    @discardableResult
    func updateSavedPath(_ path: String, for artifact: CaptureArtifact) -> Bool {
        precondition(Thread.isMainThread)
        guard var resource = resources[artifact.id],
              resource.artifact.imagePath == artifact.imagePath,
              resource.artifact.previewPath == artifact.previewPath,
              stack.ids.contains(artifact.id) else { return false }
        resource.artifact.savedPath = path
        resources[artifact.id] = resource
        panel?.previewView.updateSavedState(true, for: artifact.id)
        prepareFileDrag(for: resource.artifact)
        return true
    }

    func refreshArtifacts(_ artifacts: [CaptureArtifact]) {
        precondition(Thread.isMainThread)
        for artifact in artifacts {
            guard var resource = resources[artifact.id] else { continue }
            var refreshed = artifact
            // A reload must neither reattach a missing export on Restore nor
            // erase an accepted Save with an older History snapshot.
            refreshed.savedPath = artifact.availableSavedPath ?? resource.artifact.savedPath
            let changedExport = refreshed.savedPath != resource.artifact.savedPath
            resource.artifact = refreshed
            resources[artifact.id] = resource
            panel?.previewView.updateSavedState(refreshed.savedPath != nil, for: artifact.id)
            if changedExport { prepareFileDrag(for: refreshed) }
        }
    }

    /// Whether a mini-preview card currently exists for this capture.
    func hasCard(for artifactID: String) -> Bool {
        precondition(Thread.isMainThread)
        return resources[artifactID] != nil
    }

    /// The screenshot editor's canvas for this capture: the card shows the
    /// edit as it happens and keeps it through stack rebuilds.
    func showEdited(_ image: NSImage, for artifactID: String) {
        precondition(Thread.isMainThread)
        guard resources[artifactID] != nil else { return }
        resources[artifactID]?.image = image
        panel?.previewView.card(for: artifactID)?.setMedia(image)
    }

    /// The editor saved this capture's draft: export the saved edits on drag.
    func refreshFileDrag(for artifactID: String) {
        precondition(Thread.isMainThread)
        guard let artifact = resources[artifactID]?.artifact else { return }
        prepareFileDrag(for: artifact)
    }

    private func prepareFileDrag(for artifact: CaptureArtifact) {
        guard let generation = cardGenerations[artifact.id] else { return }
        preparedDrags[artifact.id] = nil
        panel?.previewView.setPreparedDragPath(nil, for: artifact.id)
        prepareDrag(artifact) { [weak self] path in
            guard let self, let path, self.cardGenerations[artifact.id] == generation,
                  self.contains(artifact, savedPath: artifact.savedPath) else { return }
            self.preparedDrags[artifact.id] = (artifact.imagePath, artifact.previewPath, path)
            self.panel?.previewView.setPreparedDragPath(path, for: artifact.id)
        }
    }

    func contains(_ artifact: CaptureArtifact) -> Bool {
        guard let current = resources[artifact.id]?.artifact else { return false }
        return stack.ids.contains(artifact.id) && current.imagePath == artifact.imagePath
            && current.previewPath == artifact.previewPath
    }

    func contains(_ artifact: CaptureArtifact, savedPath: String?) -> Bool {
        contains(artifact) && resources[artifact.id]?.artifact.savedPath == savedPath
    }

    /// Copy/unsaved Save share the shipping main-action gate. Completion may
    /// still perform its accepted I/O, but only its source generation owns UI.
    func beginMainAction(for artifact: CaptureArtifact) -> (() -> Bool)? {
        precondition(Thread.isMainThread)
        guard contains(artifact), let generation = cardGenerations[artifact.id],
              busyActions[artifact.id] == nil else { return nil }
        busyActions[artifact.id] = generation
        panel?.previewView.card(for: artifact.id)?.setMainActionBusy(true)
        return { [weak self] in
            guard let self, self.busyActions[artifact.id] == generation else { return false }
            self.busyActions[artifact.id] = nil
            guard self.cardGenerations[artifact.id] == generation else { return false }
            self.panel?.previewView.card(for: artifact.id)?.setMainActionBusy(false)
            return self.contains(artifact)
        }
    }

    /// Remove a card. Close plays shipping's streak and Delete its dust in
    /// the card's slot while older cards settle into it; the stack rebuilds
    /// once the exit ends. `exit: nil` (a drag onto another app, a replaced
    /// original) removes it at once.
    @discardableResult
    func dismiss(_ artifactID: String, exit: MiniPreviewExitKind? = .dismiss) -> Double {
        precondition(Thread.isMainThread)
        let liveBefore = stack.ids.count
        guard stack.remove(artifactID) else { return 0 }
        pendingDecodes[artifactID] = nil
        if visibilityPendingArtifactID == artifactID, policy.stopWaiting() {
            visibilityPendingArtifactID = nil
        }
        resources[artifactID] = nil
        preparedDrags[artifactID] = nil
        cardGenerations[artifactID] = nil
        arrivals[artifactID] = nil; copyFailures.remove(artifactID)
        if let exit, let view = panel?.previewView,
           let played = view.playExit(for: artifactID, kind: exit) {
            // Fewer than two live cards: the stack toolbar leaves with the card.
            if liveBefore >= 2 && stack.ids.count < 2 { view.playToolbar("preview_toolbar_exit", holdEnd: true) }
            view.settleSurvivors(into: artifactID, after: played.settleDelay)
            // Older cards settle under the resting pointer that pressed Close
            // or Delete; they wait for it to move before showing hover.
            view.lockCardHover()
            if stack.ids.isEmpty { screenID = nil; stackOrigin = nil }
            exitDeadlines[artifactID] = CACurrentMediaTime() + played.hold
            scheduleRebuild(after: played.hold)
            return played.hold
        }
        if exit == nil, !stack.ids.isEmpty, settings.enabled, !exitDeadlines.isEmpty {
            makePanel(preservingExits: true)
            updateVisibility()
            return 0
        }
        finishView()
        return 0
    }

    /// A saved card's Delete: shipping dissolves the card first and moves its
    /// export to the Trash once the dust has played and the stack settled.
    /// Returns the seconds to wait before the Trash request, or nil when the
    /// card is not in the stack.
    func beginTrash(_ artifactID: String) -> Double? {
        precondition(Thread.isMainThread)
        guard let resource = resources[artifactID],
              let index = stack.ids.firstIndex(of: artifactID) else { return nil }
        trashing[artifactID] = (resource, index, cardGenerations[artifactID], screenID, stackOrigin, draggedPlacement)
        return dismiss(artifactID, exit: .dust)
    }

    /// The export is in the Trash: forget the dissolved card.
    func finishTrash(_ artifactID: String) {
        precondition(Thread.isMainThread)
        trashing[artifactID] = nil
    }

    /// The Trash failed: like shipping's unlocked card, it returns to its
    /// slot with the error, ready to retry. A card presented again under the
    /// same ID in the meantime stays as it is.
    @discardableResult
    func restoreTrashed(_ artifactID: String, status: String, detail: String? = nil) -> Bool {
        precondition(Thread.isMainThread)
        guard let pending = trashing.removeValue(forKey: artifactID), resources[artifactID] == nil,
              stack.restore(artifactID, at: pending.index) else { return false }
        resources[artifactID] = pending.resource
        cardGenerations[artifactID] = pending.generation
        if screenID == nil { screenID = pending.screenID }
        if stackOrigin == nil { stackOrigin = pending.origin; draggedPlacement = pending.placement }
        makePanel(preservingExits: true); updateVisibility()
        prepareFileDrag(for: pending.resource.artifact)
        setStatus(status, detail: detail, for: artifactID)
        return true
    }

    /// Clear all: every card streaks out, bottom first, without settling, and
    /// the stack toolbar leaves with the first streak.
    func clearAll() {
        precondition(Thread.isMainThread)
        let snapshot = stack.ids
        guard !snapshot.isEmpty else { return }
        _ = stack.removeAll(snapshot)
        snapshot.forEach { id in
            resources[id] = nil; pendingDecodes[id] = nil
            preparedDrags[id] = nil; cardGenerations[id] = nil
            arrivals[id] = nil; copyFailures.remove(id)
        }
        if let pending = visibilityPendingArtifactID, snapshot.contains(pending),
           policy.stopWaiting() {
            visibilityPendingArtifactID = nil
        }
        let topAnchor = stackPlacement.hasPrefix("top_")
        var hold: Double?
        if let view = panel?.previewView {
            for (index, id) in snapshot.enumerated() {
                let delay = captures_preview_clear_delay_ms_v1(snapshot.count, index, topAnchor) / 1000
                if let played = view.playExit(for: id, kind: .dismiss, delay: delay, preserveAppearance: true) {
                    hold = max(hold ?? 0, played.hold)
                }
            }
            if hold != nil { view.playToolbar("preview_toolbar_clear", holdEnd: true) }
        }
        if stack.ids.isEmpty { screenID = nil; stackOrigin = nil }
        if let hold { scheduleRebuild(after: hold) } else { finishView() }
    }

    /// Collapse and expand. The cards fly between the list and the pile
    /// (shipping `thumbnail-card-expand` and the minimize run) while the stack
    /// toolbar leaves or enters; collapsing rebuilds once the pile is reached.
    func setCollapsed(_ collapsed: Bool) {
        precondition(Thread.isMainThread)
        guard stack.isCollapsed != collapsed else { return }
        dragOut?.finish()
        settleTransitions()
        let before = panel?.isVisible == true ? panel?.previewView.cardScreenFrames() ?? [:] : [:]
        let blurs = panel?.isVisible == true ? panel?.previewView.cardMediaBlurs() ?? [:] : [:]
        let transforms = panel?.isVisible == true ? panel?.previewView.cardTransforms() ?? [:] : [:]
        stack.setCollapsed(collapsed)
        let depths = cardDepths()
        if collapsed, let view = panel?.previewView, let pile = pileScreenFrames(),
           view.playFly(pile, collapsing: true, depths: depths, pileGravity: pileGravity()) > 0 {
            view.playToolbar("preview_toolbar_out", holdEnd: true)
            scheduleRebuild(after: NativeMotion.transition("preview_stack_fly", tokens: tokens).duration)
            return
        }
        makePanel(); updateVisibility()
        if !collapsed, !before.isEmpty, let view = panel?.previewView,
           view.playFly(before, collapsing: false, depths: depths, blurs: blurs, transforms: transforms) > 0 {
            view.playToolbar("preview_toolbar_in", holdEnd: false)
        }
        // Expanding leaves the pointer over a card it never hovered.
        if !collapsed { panel?.previewView.lockCardHover() }
    }

    private func cardDepths() -> [String: Int] {
        let count = stack.ids.count
        return Dictionary(uniqueKeysWithValues: stack.ids.enumerated().map { ($1, count - 1 - $0) })
    }

    /// The collapsed pile's gravity, as `makePanel` gives the rebuilt pile.
    private func pileGravity() -> Double? {
        guard let screen = targetScreen(), let monitor = Self.monitor(for: screen) else { return nil }
        return NativePreviewLayout.gravity(monitor: monitor, count: stack.ids.count,
                                           origin: stackOrigin, placement: stackPlacement)
    }

    /// Where each card sits in the collapsed pile, in screen coordinates.
    private func pileScreenFrames() -> [String: NSRect]? {
        let ids = stack.ids
        guard !ids.isEmpty, let screen = targetScreen(), let monitor = Self.monitor(for: screen),
              let geometry = NativePreviewLayout.geometry(monitor: monitor, count: ids.count,
                  collapsed: true, origin: stackOrigin, placement: stackPlacement) else { return nil }
        let frame = Self.appKitFrame(geometry: geometry, monitor: monitor, screenFrame: screen.frame)
        let topAnchor = stackPlacement.hasPrefix("top_")
        let padding = CGFloat(geometry.padding), height = CGFloat(geometry.card_height)
        var frames: [String: NSRect] = [:]
        for (index, id) in ids.enumerated() {
            guard let layout = stack.cardLayout(index: index, topAnchor: topAnchor) else { continue }
            frames[id] = NSRect(x: frame.minX + padding, y: frame.maxY - CGFloat(layout.y) - height,
                                width: frame.width - padding * 2, height: height)
        }
        return frames
    }

    /// A card's file drag began: its slot plays the chosen drag style.
    private func beginDragOut(_ artifactID: String) {
        dragOut?.finish()
        let generation = cardGenerations[artifactID]
        let mouse = NSEvent.mouseLocation
        let departure = panel?.frame.contains(mouse) == true
            ? panel?.previewView.departureSlot(for: artifactID, at: mouse) : nil
        let drag = MiniPreviewDragOut(artifactID: artifactID, style: settings.dragStyleCode,
                                      reducedMotion: NativeMotion.reduceMotion, departure: departure)
        drag.apply = { [weak self] pose in
            guard let self, self.cardGenerations[artifactID] == generation else { return }
            self.panel?.previewView.setDragOut(artifactID, pose: pose)
        }
        drag.completed = { [weak self, weak drag] dropped in
            guard let self else { return }
            if self.dragOut === drag { self.dragOut = nil }
            // An accepted drop: the imprint faded and its slot closed, so the
            // rebuilt stack takes the same positions.
            if dropped, self.cardGenerations[artifactID] == generation, self.stack.ids.contains(artifactID) {
                self.dismiss(artifactID, exit: nil)
            } else {
                self.panel?.previewView.clearDragOut(artifactID)
            }
        }
        dragOut = drag
        drag.start()
    }

    /// The card's file is back over its stack at `point` (screen), or left
    /// it (nil): the card shows again in the slot it would land in.
    private func hoverDragOut(at point: NSPoint?) {
        guard let drag = dragOut else { return }
        let departure = drag.departure
        let elsewhere = point.map {
            panel?.previewView.aimsElsewhere(drag.artifactID, at: $0, from: departure) == true
        } ?? false
        let hovering = drag.hover(point != nil, aimedElsewhere: elsewhere)
        panel?.previewView.hoverDragOut(drag.artifactID, at: hovering ? point : nil, from: departure)
    }

    /// Returns whether this card's drag style was playing.
    @discardableResult
    private func endDragOut(_ artifactID: String, dropped: Bool) -> Bool {
        panel?.previewView.cancelHover(artifactID)
        guard let drag = dragOut, drag.artifactID == artifactID else { return false }
        drag.end(dropped: dropped)
        return true
    }

    /// A card's file was dropped back on its stack: it returns into the slot
    /// under the pointer, as a reorder would. A dock whose gap has closed
    /// moves the card there at once and reopens the gap there; otherwise the
    /// cards it passes glide out of its way while it returns.
    private func landDragOut(_ artifactID: String, at point: NSPoint) {
        let view = panel?.previewView
        // Hovering, the stack already opened a slot: land there.
        if view?.landHover(artifactID, at: point) == true {
            endDragOut(artifactID, dropped: false)
            return
        }
        let landing = view?.landing(for: artifactID, at: point)
        let closed = view?.dragOut.map { $0.id == artifactID && $0.pose.slot < 0.5 } ?? false
        endDragOut(artifactID, dropped: false)
        guard let view, let landing, landing.from != landing.to else { return }
        if closed { commitReorder(artifactID, to: landing.to) }
        else { view.beginLanding(artifactID, from: landing.from, to: landing.to) }
    }

    /// A card carried within the stack settled at chronological `index`. A
    /// returning drag keeps its pose in the rebuilt stack.
    private func commitReorder(_ artifactID: String, to index: Int) {
        let pose = panel?.previewView.dragOut.flatMap { $0.id == artifactID ? $0.pose : nil }
        guard stack.move(artifactID, to: index) else { return }
        makePanel(reusingCards: true)
        updateVisibility()
        if let pose { panel?.previewView.setDragOut(artifactID, pose: pose) }
    }

    func close() {
        precondition(Thread.isMainThread)
        dragOut?.cancel(); dragOut = nil
        viewTransition?.cancel(); viewTransition = nil
        _ = policy.stopWaiting(); visibilityPendingArtifactID = nil; screenID = nil
        stackOrigin = nil
        let ids = stack.ids; _ = stack.removeAll(ids)
        resources.removeAll(); pendingDecodes.removeAll()
        preparedDrags.removeAll(); cardGenerations.removeAll(); busyActions.removeAll()
        arrivals.removeAll(); copyFailures.removeAll(); exitDeadlines.removeAll()
        panel?.close(); panel = nil
        editorPresenceWake?.cancel(); editorPresenceWake = nil
        refreshClipboardOwner()
    }

    /// `reusingCards` (a new card arriving) moves the unchanged cards of a
    /// settled, expanded stack into the new panel instead of rebuilding them.
    private func makePanel(preservingExits: Bool = false, reusingCards: Bool = false) {
        let previous = panel
        let liveIDs = stack.ids
        var exits = preservingExits ? previous?.previewView.ordinaryExitingArtifactIDs ?? [] : []
        exits.subtract(liveIDs)
        exitDeadlines = exitDeadlines.filter { exits.contains($0.key) }
        let remaining = (exitDeadlines.values.max() ?? 0) - CACurrentMediaTime()
        if remaining <= 0 { exits.removeAll(); exitDeadlines.removeAll() }
        viewTransition?.cancel(); viewTransition = nil
        panel = nil
        var ids = liveIDs
        if let view = previous?.previewView, !exits.isEmpty {
            // Keep ghosts in chronological slots without reordering Rust's live
            // membership. Restoring an exiting ID uses its new live position.
            let old = view.artifactIDs
            let new = Set(liveIDs).subtracting(old.filter { !view.exitingArtifactIDs.contains($0) })
            for (index, id) in old.enumerated().reversed() where exits.contains(id) {
                let successor = old.dropFirst(index + 1).first { ids.contains($0) && !new.contains($0) }
                let insertion = successor.flatMap { ids.firstIndex(of: $0) }
                    ?? ids.firstIndex(where: { new.contains($0) }) ?? ids.endIndex
                ids.insert(id, at: insertion)
            }
        }
        // Layout-only stack: ghosts must never regain controller membership.
        let layoutStack = NativePreviewStack()
        ids.forEach { layoutStack.insert($0) }
        layoutStack.setCollapsed(stack.isCollapsed)
        if ids.isEmpty { stackOrigin = nil }
        guard !ids.isEmpty, let screen = targetScreen(),
              let monitor = Self.monitor(for: screen),
              let geometry = NativePreviewLayout.geometry(monitor: monitor, count: ids.count,
                  collapsed: stack.isCollapsed, origin: stackOrigin,
                  placement: stackPlacement) else { previous?.close(); return }
        let topAnchor = stackPlacement.hasPrefix("top_")
        let rightAnchor = stackPlacement.hasSuffix("_right")
        let layouts = Dictionary(uniqueKeysWithValues: ids.enumerated().compactMap { index, id in
            layoutStack.cardLayout(index: index, topAnchor: topAnchor).map { (id, $0) }
        })
        let hoverLayouts = Dictionary(uniqueKeysWithValues: ids.enumerated().compactMap { index, id in
            layoutStack.cardLayout(index: index, topAnchor: topAnchor, hovered: true).map { (id, $0) }
        })
        let frame = Self.appKitFrame(geometry: geometry, monitor: monitor,
                                     screenFrame: screen.frame)
        let gravity = NativePreviewLayout.gravity(monitor: monitor, count: ids.count,
            origin: stackOrigin, placement: stackPlacement)
        let sourceArtifacts = resources.mapValues(\.artifact)
        let sourceGenerations = cardGenerations
        let next = MiniPreviewPanel(frame: frame, geometry: geometry,
            contentHeight: layoutStack.contentHeight,
            resources: resources, ids: ids, layouts: layouts, hoverLayouts: hoverLayouts,
            collapsed: stack.isCollapsed, topAnchor: topAnchor, rightAnchor: rightAnchor, tokens: tokens,
            pileGravity: gravity,
            copy: { [weak self] in self?.perform(\.copyArtifact, artifactID: $0) },
            save: { [weak self] in self?.perform(\.saveArtifact, artifactID: $0) },
            open: { [weak self] in self?.perform(\.openArtifact, artifactID: $0) },
            trash: { [weak self] in self?.perform(\.trashArtifact, artifactID: $0) },
            dismiss: { [weak self] in self?.dismiss($0) },
            discard: { [weak self] in self?.dismiss($0, exit: .dust) },
            setCollapsed: { [weak self] in self?.setCollapsed($0) },
            clearAll: { [weak self] in self?.clearAll() },
            move: { [weak self] in self?.moveStack(to: $0) },
            reusing: reusingCards && exits.isEmpty ? previous?.previewView : nil)
        if let view = previous?.previewView, !exits.isEmpty {
            next.previewView.continueExits(from: view, retaining: exits)
            scheduleRebuild(after: max(0, (exitDeadlines.values.max() ?? 0) - CACurrentMediaTime()))
        }
        if let view = previous?.previewView {
            next.previewView.continueFeedback(from: view)
            next.previewView.continueScroll(from: view)
            // The rebuilt cards keep a stale-pointer lock, sampled afresh in
            // the new panel's coordinates.
            if view.isCardHoverLocked { next.previewView.lockCardHover() }
        }
        previous?.previewView.cancelTransients()
        previous?.close()
        next.sharingType = settings.includeInCaptures ? .readOnly : .none
        for id in liveIDs {
            guard let artifact = resources[id]?.artifact, let prepared = preparedDrags[id],
                  prepared.imagePath == artifact.imagePath,
                  prepared.previewPath == artifact.previewPath else { continue }
            next.previewView.setPreparedDragPath(prepared.path, for: id)
        }
        next.previewView.setDragBegan { [weak self] id in self?.beginDragOut(id) }
        next.dragHover = { [weak self] point in self?.hoverDragOut(at: point) }
        next.previewView.reorderCommitted = { [weak self] id, index in self?.commitReorder(id, to: index) }
        next.previewView.setDragEnded { [weak self] id, point, operation in
            guard let self else { return }
            guard let source = sourceArtifacts[id], self.contains(source),
                  self.cardGenerations[id] == sourceGenerations[id] else {
                self.endDragOut(id, dropped: false); return
            }
            self.panel?.previewView.setFileDragging(false, for: id)
            let cancelledOnStack = !operation.contains(.copy) && self.panel?.dragTargetExited == true
            // Only the frontmost window at the drop counts: a Captures window
            // behind the app that took the file, or on another Space, must
            // not bring the card back.
            let ownWindow = NSApp.window(withWindowNumber:
                NSWindow.windowNumber(at: point, belowWindowWithWindowNumber: 0))
            if self.panel?.frame.contains(point) == true, !cancelledOnStack {
                self.landDragOut(id, at: point)
            } else if operation.contains(.copy), ownWindow == nil || ownWindow === self.panel {
                // The slot closes before the card leaves the stack.
                if !self.endDragOut(id, dropped: true) { self.dismiss(id, exit: nil) }
            } else {
                self.endDragOut(id, dropped: false)
            }
        }
        panel = next
        refreshClipboardOwner(continuing: previous?.previewView)
        updateEditorPresence(animated: false)
        if let previous {
            next.previewView.continueFileDrags(from: previous.previewView)
        }
        // A held drag pose no longer ticks: show it on the rebuilt stack.
        dragOut?.reapply()
        for id in liveIDs {
            next.previewView.card(for: id)?.setMainActionBusy(busyActions[id] == cardGenerations[id] && busyActions[id] != nil)
            next.previewView.setEditorPhase(editorPhase(for: id), for: id, animated: false,
                                           continuing: previous?.previewView)
        }
        let now = CACurrentMediaTime()
        let highlight = NativeMotion.duration("preview_capture_highlight", tokens: tokens)
        for id in liveIDs {
            next.previewView.setCopyFailed(copyFailures.contains(id), for: id)
            // A card keeps its capture highlight across rebuilds.
            if let arrived = arrivals[id], now - arrived < highlight {
                next.previewView.playCaptureHighlight(for: id, startedAgo: now - arrived)
            }
        }
    }

    private func perform(_ action: KeyPath<MiniPreviewController, ArtifactAction>,
                         artifactID: String) {
        guard stack.ids.contains(artifactID), let artifact = resources[artifactID]?.artifact else { return }
        self[keyPath: action](artifact)
    }

    private func targetScreen() -> NSScreen? {
        let screens = screenProvider()
        if let screenID {
            return screens.first { Self.displayID(for: $0) == screenID } ?? screens.first
        }
        return screens.first
    }

    private func updateVisibility() {
        guard let panel else { return }
        panel.sharingType = settings.includeInCaptures ? .readOnly : .none
        // A panel playing exits or a flight keeps its frame until it rebuilds.
        if viewTransition == nil, let screen = targetScreen() { position(panel: panel, on: screen) }
        let count = max(stack.ids.count, isTransitioning ? panel.previewView.exitingArtifactIDs.count : 0)
        if policy.visible(count: count, enabled: settings.enabled,
                          includeInCaptures: settings.includeInCaptures) {
            panel.orderFrontRegardless()
        } else {
            panel.orderOut(nil)
        }
        refreshClipboardOwner()
    }

    private func position(panel: NSPanel, on screen: NSScreen) {
        guard let monitor = Self.monitor(for: screen),
              let geometry = NativePreviewLayout.geometry(monitor: monitor, count: stack.ids.count,
                  collapsed: stack.isCollapsed, origin: stackOrigin,
                  placement: stackPlacement) else { return }
        panel.setFrame(Self.appKitFrame(geometry: geometry, monitor: monitor,
                                       screenFrame: screen.frame), display: panel.isVisible)
    }

    func moveStack(to position: NSPoint) {
        settleTransitions()
        guard stack.isCollapsed, settings.enabled, let panel, panel.isVisible else { return }
        let center = NSPoint(x: position.x + panel.frame.width / 2,
                             y: position.y + panel.frame.height / 2)
        if let movedScreen = screenProvider().first(where: { $0.frame.contains(center) }),
           let movedID = Self.displayID(for: movedScreen) {
            screenID = movedID
        }
        guard let screen = targetScreen(), let monitor = Self.monitor(for: screen) else { return }
        let scale = max(1, monitor.scale_factor)
        let logical = NSPoint(x: Double(monitor.full_x) / scale + position.x - screen.frame.minX,
            y: Double(monitor.full_y) / scale + screen.frame.maxY - position.y - panel.frame.height)
        var placement = stackPlacement
        stackOrigin = NativePreviewLayout.movedOrigin(monitor: monitor, count: stack.ids.count,
            frameOrigin: logical, placement: &placement)
        draggedPlacement = placement
        self.position(panel: panel, on: screen)
        if let gravity = NativePreviewLayout.gravity(monitor: monitor, count: stack.ids.count,
                                                     origin: stackOrigin, placement: stackPlacement) {
            let top = placement.hasPrefix("top_")
            let layouts = Dictionary(uniqueKeysWithValues: stack.ids.enumerated().compactMap { index, id in
                stack.cardLayout(index: index, topAnchor: top).map { (id, $0) }
            })
            let hovered = Dictionary(uniqueKeysWithValues: stack.ids.enumerated().compactMap { index, id in
                stack.cardLayout(index: index, topAnchor: top, hovered: true).map { (id, $0) }
            })
            panel.previewView.updatePileGravity(gravity, topAnchor: top, layouts: layouts, hoverLayouts: hovered)
        }
    }

    static func displayID(for screen: NSScreen) -> String? {
        (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.stringValue
    }

    static func monitor(for screen: NSScreen) -> CapturesPreviewMonitor? {
        guard let number = screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber else { return nil }
        let display = CGDirectDisplayID(number.uint32Value)
        let full = CGDisplayBounds(display)
        let pixelsWide = CGFloat(CGDisplayPixelsWide(display))
        let scale = full.width > 0 ? max(1, pixelsWide / full.width) : max(1, screen.backingScaleFactor)
        let visible = screen.visibleFrame
        let workX = (full.minX + visible.minX - screen.frame.minX) * scale
        let workY = (full.minY + screen.frame.maxY - visible.maxY) * scale
        return CapturesPreviewMonitor(work_x: Int32(workX.rounded()), work_y: Int32(workY.rounded()),
            work_width: UInt32(max(0, (visible.width * scale).rounded())),
            work_height: UInt32(max(0, (visible.height * scale).rounded())),
            full_x: Int32((full.minX * scale).rounded()),
            full_y: Int32((full.minY * scale).rounded()),
            full_width: UInt32(max(0, (full.width * scale).rounded())),
            full_height: UInt32(max(0, (full.height * scale).rounded())),
            scale_factor: Double(scale))
    }

    static func appKitFrame(geometry: CapturesPreviewGeometry, monitor: CapturesPreviewMonitor,
                            screenFrame: NSRect) -> NSRect {
        let scale = max(1, monitor.scale_factor)
        let localX = geometry.x - Double(monitor.full_x) / scale
        let localTop = geometry.y - Double(monitor.full_y) / scale
        return NSRect(x: screenFrame.minX + localX,
            y: screenFrame.maxY - localTop - geometry.height,
            width: geometry.width, height: geometry.height)
    }

    /// Mini preview card bitmap target at 2× Retina (`284 × 160` logical pt).
    static let cardThumbnailWidth = 568
    static let cardThumbnailHeight = 320

    /// Centered `object-fit: cover` crop for a mini preview card, downscaled to
    /// at most `targetWidth × targetHeight` without upscaling so tall and wide
    /// captures stay sharp instead of blowing up History's `contain` thumbnail.
    static func coverThumbnail(_ image: CGImage,
                               targetWidth: Int = cardThumbnailWidth,
                               targetHeight: Int = cardThumbnailHeight) -> CGImage {
        let targetW = max(1, targetWidth), targetH = max(1, targetHeight)
        let sw = image.width, sh = image.height
        guard sw > 0, sh > 0 else { return image }
        let wratio = Double(targetW) / Double(sw)
        let hratio = Double(targetH) / Double(sh)
        let cropW: Int
        let cropH: Int
        if wratio > hratio {
            cropW = sw
            cropH = min(sh, max(1, Int(ceil(Double(sw) * Double(targetH) / Double(targetW)))))
        } else {
            cropW = min(sw, max(1, Int(ceil(Double(sh) * Double(targetW) / Double(targetH)))))
            cropH = sh
        }
        let cropRect = CGRect(x: (sw - cropW) / 2, y: (sh - cropH) / 2,
                              width: cropW, height: cropH)
        let cropped = (cropW == sw && cropH == sh) ? image : (image.cropping(to: cropRect) ?? image)
        if cropped.width <= targetW && cropped.height <= targetH {
            return cropped
        }
        let srgb = CGColorSpace(name: CGColorSpace.sRGB)!
        let renderSpace = (cropped.colorSpace?.model == .rgb ? cropped.colorSpace : nil) ?? srgb
        let opaque = cropped.alphaInfo == .noneSkipLast
            || cropped.alphaInfo == .noneSkipFirst
            || cropped.alphaInfo == .none
        let bitmapInfo = (opaque ? CGImageAlphaInfo.noneSkipLast : CGImageAlphaInfo.premultipliedLast).rawValue
        let context = CGContext(data: nil, width: targetW, height: targetH, bitsPerComponent: 8,
                                bytesPerRow: 0, space: renderSpace, bitmapInfo: bitmapInfo)
            ?? CGContext(data: nil, width: targetW, height: targetH, bitsPerComponent: 8,
                         bytesPerRow: 0, space: srgb, bitmapInfo: bitmapInfo)
        guard let context else { return cropped }
        context.interpolationQuality = .high
        context.draw(cropped, in: CGRect(x: 0, y: 0, width: targetW, height: targetH))
        return context.makeImage() ?? cropped
    }

    private static func pixelSize(of path: String) -> (width: Int, height: Int)? {
        guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL, nil),
              let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
              let width = props[kCGImagePropertyPixelWidth] as? Int,
              let height = props[kCGImagePropertyPixelHeight] as? Int,
              width > 0, height > 0 else { return nil }
        if let orientation = props[kCGImagePropertyOrientation] as? Int, (5...8).contains(orientation) {
            return (height, width)
        }
        return (width, height)
    }

    private static func decodeForCardThumbnail(path: String) throws -> CGImage {
        guard let source = CGImageSourceCreateWithURL(URL(fileURLWithPath: path) as CFURL,
                                                      [kCGImageSourceShouldCache: false] as CFDictionary) else {
            throw AppBridgeError.invalidResponse
        }
        let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        let orientation = props?[kCGImagePropertyOrientation] as? Int ?? 1
        let rawWidth = props?[kCGImagePropertyPixelWidth] as? Int ?? 0
        let rawHeight = props?[kCGImagePropertyPixelHeight] as? Int ?? 0
        let orientedWidth = (5...8).contains(orientation) ? rawHeight : rawWidth
        let orientedHeight = (5...8).contains(orientation) ? rawWidth : rawHeight
        // Compute the smallest max-pixel dimension that still covers the
        // 568×320 card thumbnail, avoiding a 33-59 MB full-resolution 4K/5K
        // decode before `coverThumbnail` crops and downsamples it.
        var targetMaxPixel: Int?
        if orientedWidth > 0 && orientedHeight > 0 {
            let coverScale = max(
                Double(cardThumbnailWidth) / Double(orientedWidth),
                Double(cardThumbnailHeight) / Double(orientedHeight)
            )
            if coverScale < 1.0 {
                let scaledLongEdge = Int(ceil(Double(max(orientedWidth, orientedHeight)) * coverScale))
                targetMaxPixel = max(scaledLongEdge, max(cardThumbnailWidth, cardThumbnailHeight))
            }
        }
        let image: CGImage?
        if let maxDim = targetMaxPixel {
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: maxDim,
                kCGImageSourceShouldCacheImmediately: true,
            ]
            image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
                ?? CGImageSourceCreateImageAtIndex(source, 0,
                    [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
        } else if orientation != 1 {
            let maxDim = max(rawWidth, rawHeight)
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceCreateThumbnailWithTransform: true,
                kCGImageSourceThumbnailMaxPixelSize: max(maxDim, 1),
                kCGImageSourceShouldCacheImmediately: true,
            ]
            image = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
                ?? CGImageSourceCreateImageAtIndex(source, 0,
                    [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
        } else {
            image = CGImageSourceCreateImageAtIndex(source, 0,
                [kCGImageSourceShouldCacheImmediately: true] as CFDictionary)
        }
        guard let image else { throw AppBridgeError.invalidResponse }
        return image
    }

    static func loadImage(path: String) throws -> NSImage {
        let covered = coverThumbnail(try decodeForCardThumbnail(path: path))
        return NSImage(cgImage: covered, size: NSSize(width: covered.width, height: covered.height))
    }

    static func loadCardImage(previewPath: String, imagePath: String) throws -> NSImage {
        let previewSize = pixelSize(of: previewPath)
        let previewCovers = previewSize.map {
            $0.width >= cardThumbnailWidth && $0.height >= cardThumbnailHeight
        } ?? false
        let originalPath = (imagePath != previewPath && !imagePath.isEmpty) ? imagePath : nil
        let preferOriginal: Bool
        if !previewCovers, let originalPath {
            if let previewSize, let originalSize = pixelSize(of: originalPath) {
                preferOriginal = originalSize.width > previewSize.width
                    || originalSize.height > previewSize.height
            } else {
                preferOriginal = previewSize == nil && pixelSize(of: originalPath) != nil
            }
        } else {
            preferOriginal = false
        }
        let primary = preferOriginal ? (originalPath ?? previewPath) : previewPath
        let fallback: String? = (primary != previewPath)
            ? previewPath
            : (originalPath != primary ? originalPath : nil)
        let decoded: CGImage
        do {
            decoded = try decodeForCardThumbnail(path: primary)
        } catch {
            guard let fallback else { throw error }
            decoded = try decodeForCardThumbnail(path: fallback)
        }
        let covered = coverThumbnail(decoded)
        return NSImage(cgImage: covered, size: NSSize(width: covered.width, height: covered.height))
    }
}

/// Copy/save/trash jobs outlive the workspace scene so the nonactivating preview
/// remains useful while Preferences owns the root window.
final class MiniPreviewActions {
    private let transport: AppTransport
    private let loadPreferences: () throws -> CapturePreferences
    private let pasteboard: () -> NSPasteboard
    private let fileExists: (String) -> Bool
    private let revealFiles: ([URL]) -> Void
    private weak var previews: MiniPreviewController?
    private var boundToPreviews = false
    private var historyRoot: String?
    private var inFlight: Set<String> = []

    init(settingsPath: String?, transport: AppTransport = AppBridge(),
         loadPreferences: (() throws -> CapturePreferences)? = nil,
         pasteboard: @escaping () -> NSPasteboard = { .general },
         fileExists: @escaping (String) -> Bool = {
             var directory: ObjCBool = false
             return FileManager.default.fileExists(atPath: $0, isDirectory: &directory)
                 && !directory.boolValue
         },
         revealFiles: @escaping ([URL]) -> Void = { NSWorkspace.shared.activateFileViewerSelecting($0) }) {
        self.transport = transport
        self.loadPreferences = loadPreferences ?? { try CapturePreferences.load(path: settingsPath) }
        self.pasteboard = pasteboard
        self.fileExists = fileExists; self.revealFiles = revealFiles
    }

    func bind(previews: MiniPreviewController) {
        self.previews = previews; boundToPreviews = true
    }
    func configure(historyRoot: String) {
        // Style changes reconstruct LiveCaptureController, but retained exports
        // must survive for the whole process, not just one workspace render.
        guard self.historyRoot != historyRoot else { return }
        self.historyRoot = historyRoot
        LiveCaptureController.queue.async { [transport] in
            // Serialized ahead of preparation; never clear a live OS drag.
            _ = try? transport.request(["operation": "clear_previous_preview_drags",
                                        "root": historyRoot])
        }
    }

    func prepareDrag(_ artifact: CaptureArtifact, completion: @escaping (String?) -> Void) {
        guard let historyRoot, !artifact.id.isEmpty else { completion(nil); return }
        LiveCaptureController.queue.async { [weak self, transport] in
            let result = Result { try transport.request(["operation": "prepare_preview_drag",
                                                         "root": historyRoot, "id": artifact.id]) }
            let response = try? result.get()
            let path = response?["id"] as? String == artifact.id
                ? response?["path"] as? String : nil
            DispatchQueue.main.async {
                // Shipping shows a failed drag preparation on the card.
                if path == nil {
                    let detail: String
                    if case .failure(let error) = result { detail = error.localizedDescription }
                    else { detail = "The capture file could not be prepared for dragging." }
                    self?.previews?.setStatus("Drag unavailable", detail: detail, for: artifact.id)
                }
                if let path { PreparedDrags.record(path: path, artifactID: artifact.id) }
                completion(path)
            }
        }
    }

    func copy(_ artifact: CaptureArtifact) {
        let completion: (() -> Bool)? = boundToPreviews ? previews?.beginMainAction(for: artifact) : { true }
        guard let completion else { return }
        previews?.setStatus("", for: artifact.id)
        let imagePath = artifact.effectiveImagePath(historyRoot: historyRoot)
        LiveCaptureController.queue.async { [weak self] in
            let result = Result { try Data(contentsOf: URL(fileURLWithPath: imagePath)) }
            DispatchQueue.main.async {
                guard let self else { return }
                let current = completion()
                switch result {
                case .success(let png):
                    let pasteboard = self.pasteboard(); pasteboard.clearContents()
                    let copied = pasteboard.setData(png, forType: .png)
                    guard current else { return }
                    // Success shows the shipping "Copied to clipboard" chip.
                    self.previews?.setStatus(copied ? "" : "Copy failed", for: artifact.id)
                    self.previews?.recordCopyResult(artifactID: artifact.id, succeeded: copied)
                    if copied {
                        self.previews?.recordClipboardCopy(artifactID: artifact.id, pasteboard: pasteboard)
                    }
                case .failure(let error):
                    guard current else { return }
                    self.previews?.setStatus("Copy failed", detail: error.localizedDescription, for: artifact.id)
                    self.previews?.recordCopyResult(artifactID: artifact.id, succeeded: false)
                }
            }
        }
    }

    func save(_ artifact: CaptureArtifact) {
        guard (!boundToPreviews || previews?.contains(artifact) == true),
              !inFlight.contains(artifact.id) else { return }
        inFlight.insert(artifact.id)
        if let path = artifact.savedPath {
            previews?.setStatus("", for: artifact.id)
            LiveCaptureController.queue.async { [weak self] in
                guard let self else { return }
                let exists = self.fileExists(path)
                DispatchQueue.main.async { [weak self] in
                    guard let self else { return }
                    self.inFlight.remove(artifact.id)
                    guard !self.boundToPreviews || self.previews?.contains(artifact) == true else { return }
                    if exists {
                        self.revealFiles([URL(fileURLWithPath: path)])
                        self.previews?.setStatus("", for: artifact.id)
                    } else {
                        self.previews?.setStatus("Export missing", for: artifact.id)
                    }
                }
            }
            return
        }
        let completion: (() -> Bool)? = boundToPreviews ? previews?.beginMainAction(for: artifact) : { true }
        guard let completion else { inFlight.remove(artifact.id); return }
        guard let historyRoot else {
            inFlight.remove(artifact.id)
            _ = completion()
            previews?.setStatus("Save unavailable", for: artifact.id); return
        }
        previews?.setStatus("", for: artifact.id)
        LiveCaptureController.queue.async { [weak self] in
            guard let self else { return }
            let result = Result { () throws -> String in
                let preferences = try self.loadPreferences()
                let response = try self.transport.request(["operation": "save_screenshot",
                    "root": historyRoot, "id": artifact.id,
                    "directory": preferences.directory, "format": preferences.format])
                guard let path = response["path"] as? String,
                      !path.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                else { throw AppBridgeError.invalidResponse }
                return path
            }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.inFlight.remove(artifact.id)
                guard completion() else { return }
                switch result {
                case .success(let path):
                    guard !self.boundToPreviews
                            || self.previews?.updateSavedPath(path, for: artifact) == true else { return }
                    self.previews?.setStatus("", for: artifact.id)
                    self.previews?.showSavedFeedback(for: artifact.id)
                case .failure(let error):
                    self.previews?.setStatus("Save failed", detail: error.localizedDescription, for: artifact.id)
                }
            }
        }
    }

    func trash(_ artifact: CaptureArtifact) {
        let savedPath = artifact.savedPath
        guard (!boundToPreviews || previews?.contains(artifact, savedPath: savedPath) == true),
              !inFlight.contains(artifact.id) else { return }
        inFlight.insert(artifact.id)
        guard let historyRoot else {
            inFlight.remove(artifact.id)
            previews?.setStatus("Trash unavailable", for: artifact.id)
            return
        }
        // Shipping dissolves the card first and moves the export to the Trash
        // once the dust has played; a failure brings the card back.
        let wait = boundToPreviews ? previews?.beginTrash(artifact.id) ?? 0 : 0
        LiveCaptureController.queue.asyncAfter(deadline: .now() + wait) { [weak self] in
            guard let self else { return }
            let result = Result { () throws -> Void in
                let response = try self.transport.request(["operation": "trash_preview",
                    "root": historyRoot, "id": artifact.id,
                    "saved_path": savedPath.map { $0 as Any } ?? NSNull()])
                guard response["kind"] as? String == "preview_trashed",
                      response["id"] as? String == artifact.id else {
                    throw AppBridgeError.invalidResponse
                }
            }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                self.inFlight.remove(artifact.id)
                guard self.boundToPreviews else { return }
                switch result {
                case .success: self.previews?.finishTrash(artifact.id)
                case .failure(let error):
                    self.previews?.restoreTrashed(artifact.id, status: "Trash failed",
                                                  detail: error.localizedDescription)
                }
            }
        }
    }
}

/// Shipping `.thumbnail-meta > span`: a metadata chip that draws its
/// `backdrop-filter: blur(8px)` and translucent fill under its text.
final class MiniPreviewChipLabel: NSTextField {
    /// The blurred card media behind the chip, sized to the card.
    var backdrop: (() -> NSImage?)?
    var fill: NSColor? { didSet { needsDisplay = true } }
    override func draw(_ dirtyRect: NSRect) {
        // The layer's rounded `masksToBounds` clips both to the chip.
        if let card = superview, let image = backdrop?() {
            image.draw(in: convert(card.bounds, from: card), from: .zero, operation: .sourceOver,
                       fraction: 1, respectFlipped: true, hints: nil)
        }
        if let fill { fill.setFill(); bounds.fill(using: .sourceOver) }
        super.draw(dirtyRect)
    }
}

/// Shipping `backdrop-filter: blur()` over a mini preview card. A webview
/// blurs only its own page, so behind card chrome that is the card media as
/// presented (resting, or hover-blurred, darkened and scaled); it is drawn
/// here, blurred again, rather than through Core Animation background filters,
/// which still draw for hidden layers on macOS. Nothing samples the desktop,
/// so the panel's capture exclusion is unaffected.
enum MiniPreviewBackdrop {
    /// Rendered on the CPU with vImage: a Core Image context here started a
    /// GPU context that held about 80 MB for the rest of the session. Colour
    /// stays in encoded sRGB, as browsers filter it.
    static func render(image: NSImage, mediaFrame: NSRect, cardSize: NSSize, radius: CGFloat,
                       hovered: Bool, scale: CGFloat) -> NSImage? {
        let hover = captures_preview_hover_media_v1()
        // The media's own hover blur and this blur compose as Gaussians; three
        // box passes approximate one (each adds variance (w² − 1) / 12).
        // When sigma >= 4 px on a >= 64 px canvas, blurring at 0.5x scale uses
        // 4x fewer pixels and 2x smaller box radius with visually identical output.
        let fullWidth = Int(ceil(cardSize.width * scale)), fullHeight = Int(ceil(cardSize.height * scale))
        let baseRadius = hovered ? (radius * radius + CGFloat(hover.blur * hover.blur)).squareRoot() : radius
        // Only downscale on Retina (>= 2x) so effScale never drops below 1 px/pt
        // (avoids aliasing high-frequency 1x stripes in headless tests).
        let downsample: CGFloat = (scale >= 2.0 && baseRadius * scale >= 8.0 && fullWidth >= 64 && fullHeight >= 64) ? 0.5 : 1.0
        let effScale = scale * downsample
        let width = Int(ceil(cardSize.width * effScale)), height = Int(ceil(cardSize.height * effScale))
        guard width > 0, height > 0, image.size.width > 0, image.size.height > 0,
              let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8,
                                      bytesPerRow: width * 4, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.scaleBy(x: effScale, y: effScale)
        // The media's aspect fill (MiniPreviewImageView), scaled on hover about
        // its centre; `mediaFrame` is in the card's flipped coordinates.
        let fit = max(mediaFrame.width / image.size.width, mediaFrame.height / image.size.height)
            * (hovered ? CGFloat(hover.scale) : 1)
        let size = NSSize(width: image.size.width * fit, height: image.size.height * fit)
        let flip = { (rect: NSRect) in NSRect(x: rect.minX, y: cardSize.height - rect.maxY,
                                              width: rect.width, height: rect.height) }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: false)
        NSGraphicsContext.current?.imageInterpolation = .high
        NSBezierPath(rect: flip(mediaFrame)).addClip()
        image.draw(in: flip(NSRect(x: mediaFrame.midX - size.width / 2, y: mediaFrame.midY - size.height / 2,
                                   width: size.width, height: size.height)),
                   from: .zero, operation: .copy, fraction: 1)
        if hovered {
            // `filter: brightness(0.5)`: black at half alpha halves opaque colour.
            NSColor.black.withAlphaComponent(CGFloat(1 - hover.brightness)).setFill()
            flip(mediaFrame).fill(using: .sourceAtop)
        }
        NSGraphicsContext.restoreGraphicsState()
        guard let data = context.data else { return nil }
        let sigma = baseRadius * effScale
        let box = UInt32(max(1, Int((4 * sigma * sigma + 1).squareRoot().rounded()) | 1))
        var source = vImage_Buffer(data: data, height: vImagePixelCount(height), width: vImagePixelCount(width),
                                   rowBytes: width * 4)
        guard let scratch = malloc(width * height * 4) else { return nil }
        defer { free(scratch) }
        var other = vImage_Buffer(data: scratch, height: source.height, width: source.width, rowBytes: width * 4)
        let tempBytes = vImageBoxConvolve_ARGB8888(&source, &other, nil, 0, 0, box, box, nil,
                                                   vImage_Flags(kvImageEdgeExtend | kvImageGetTempBufferSize))
        guard tempBytes >= 0 else { return nil }
        let tempBuffer = tempBytes > 0 ? malloc(tempBytes) : nil
        defer { if let tempBuffer { free(tempBuffer) } }
        for pass in 0..<3 {
            let error = pass % 2 == 0
                ? vImageBoxConvolve_ARGB8888(&source, &other, tempBuffer, 0, 0, box, box, nil, vImage_Flags(kvImageEdgeExtend))
                : vImageBoxConvolve_ARGB8888(&other, &source, tempBuffer, 0, 0, box, box, nil, vImage_Flags(kvImageEdgeExtend))
            guard error == kvImageNoError else { return nil }
        }
        // Three passes end in `other`; copy back into the context's bitmap.
        memcpy(data, scratch, width * height * 4)
        guard let output = context.makeImage() else { return nil }
        return NSImage(cgImage: output, size: cardSize)
    }
}
