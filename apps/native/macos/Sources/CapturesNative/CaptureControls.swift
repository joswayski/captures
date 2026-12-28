import AppKit
import QuartzCore
import CCapturesSettings

/// Shipping New Capture copy and presentation policy from
/// `captures-app::capture_menu`, shared with the wgpu host.
enum CaptureMenuPolicy {
    struct Note: Equatable {
        let lead: String
        let emphasis: String
        let trail: String
        let hint: String
        /// Preferences setting the note links to, or nil for plain text.
        let setting: String?
        var text: String { lead + emphasis + trail + hint }
    }

    struct Menu: Equatable {
        let note: Note
        let confirmText: String
        let confirmSetting: String?
        let primaryLabel: String
        let primaryAccessibilityLabel: String
        let primaryHidden: Bool
        /// Toggle key ("show_cursor", "highlight_clicks", "system_audio") → On/Off/Unavailable.
        let toggleStatus: [String: String]
    }

    struct Toggle: Equatable {
        let key: String
        let label: String
        let accessibilityLabel: String
        let unavailableReason: String
    }

    struct Guidance: Equatable {
        let title: String
        let hint: String
    }

    struct MicrophoneEntry: Equatable {
        let id: String?
        let label: String
        let enabled: Bool
    }

    /// Shipping `.capture-guidance` placement and feedback, from
    /// `captures_app::capture_menu`. Motion comes from the `motion` catalog.
    struct ChipLayout: Equatable {
        /// Resting top edge as a fraction of the overlay height (16%).
        let topFraction: CGFloat
        /// Entrance offset in points, negative upward.
        let enterOffset: CGFloat
        let rowGap: CGFloat
        let feedbackSeconds: TimeInterval
        let feedbackBorderAlpha: CGFloat
    }

    struct Copy {
        let fpsLabel: String
        let fpsAccessibilityLabel: String
        let maxResolutionLabel: String
        let maxResolutionAccessibilityLabel: String
        let microphoneLabel: String
        let fpsOptions: [Int]
        let fpsLabels: [String]
        let resolutionValues: [String]
        let resolutionLabels: [String]
        let toggles: [Toggle]
        let guidance: [String: Guidance]
        let separator: String
        let confirm: String
        let autoStart: String
        let highlightSeconds: TimeInterval
        let chip: ChipLayout
    }

    static func request(_ object: [String: Any]) throws -> [String: Any] {
        let data = try SafeJSON.data(withJSONObject: object)
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_capture_menu_v1($0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        return try AppBridge.decode(Data(bytes: response, count: strlen(response)))
    }

    static let copy: Copy = {
        do { return try CaptureMenuPolicy.loadCopy() } catch {
            preconditionFailure("Capture menu copy is unavailable: \(error)")
        }
    }()

    private static func loadCopy() throws -> Copy {
        let value = try request(["operation": "copy"])
        guard let fields = value["fields"] as? [String: Any],
              let fps = fields["fps"] as? String,
              let fpsAccessibility = fields["fps_accessibility_label"] as? String,
              let resolution = fields["max_resolution"] as? String,
              let resolutionAccessibility = fields["max_resolution_accessibility_label"] as? String,
              let microphone = fields["microphone"] as? String,
              let fpsOptions = value["fps_options"] as? [Int],
              let fpsLabels = value["fps_labels"] as? [String], fpsLabels.count == fpsOptions.count,
              let resolutions = value["resolution_options"] as? [[String: Any]],
              let toggles = value["toggles"] as? [[String: Any]],
              let guidance = value["guidance"] as? [String: [String: Any]],
              let separator = value["separator"] as? String,
              let confirm = value["confirm"] as? String,
              let autoStart = value["auto_start"] as? String,
              let highlight = value["highlight_ms"] as? Double,
              let chip = value["guidance_chip"] as? [String: Any],
              let topFraction = chip["top_fraction"] as? Double,
              let enterOffset = chip["enter_offset"] as? Double,
              let rowGap = chip["row_gap"] as? Double,
              let feedbackMs = chip["feedback_ms"] as? Double,
              let feedbackBorderAlpha = chip["feedback_border_alpha"] as? Double
        else { throw AppBridgeError.invalidResponse }
        let decodedToggles = toggles.compactMap { toggle -> Toggle? in
            guard let key = toggle["key"] as? String, let label = toggle["label"] as? String,
                  let accessibility = toggle["accessibility_label"] as? String,
                  let reason = toggle["unavailable_reason"] as? String else { return nil }
            return Toggle(key: key, label: label, accessibilityLabel: accessibility,
                unavailableReason: reason)
        }
        var decodedGuidance: [String: Guidance] = [:]
        for (key, entry) in guidance {
            guard let title = entry["title"] as? String, let hint = entry["hint"] as? String else {
                throw AppBridgeError.invalidResponse
            }
            decodedGuidance[key] = Guidance(title: title, hint: hint)
        }
        let values = resolutions.compactMap { $0["value"] as? String }
        let labels = resolutions.compactMap { $0["label"] as? String }
        guard decodedToggles.count == toggles.count, values.count == resolutions.count,
              labels.count == resolutions.count else { throw AppBridgeError.invalidResponse }
        return Copy(fpsLabel: fps, fpsAccessibilityLabel: fpsAccessibility,
            maxResolutionLabel: resolution, maxResolutionAccessibilityLabel: resolutionAccessibility,
            microphoneLabel: microphone, fpsOptions: fpsOptions, fpsLabels: fpsLabels,
            resolutionValues: values,
            resolutionLabels: labels, toggles: decodedToggles, guidance: decodedGuidance,
            separator: separator, confirm: confirm, autoStart: autoStart,
            highlightSeconds: highlight / 1000,
            chip: ChipLayout(topFraction: CGFloat(topFraction), enterOffset: CGFloat(enterOffset),
                rowGap: CGFloat(rowGap), feedbackSeconds: feedbackMs / 1000,
                feedbackBorderAlpha: CGFloat(feedbackBorderAlpha)))
    }

    static func guidance(_ key: String) -> Guidance {
        guard let guidance = copy.guidance[key] else {
            preconditionFailure("Missing capture guidance \(key)")
        }
        return guidance
    }

    static func menu(mode: UnifiedCaptureMode, autoStart: Bool, canExcludeControls: Bool,
                     controlsExcluded: Bool, error: Bool = false,
                     inFlight: CaptureControlsView.InFlight? = nil,
                     state: RecordingControlState,
                     availability: RecordingControlAvailability?) throws -> Menu {
        let value = try request([
            "operation": "menu", "mode": mode == .record ? "recording" : "screenshot",
            "auto_start": autoStart, "can_exclude_controls": canExcludeControls,
            "controls_excluded": controlsExcluded,
            "state": ["error": error, "starting": inFlight == .starting,
                      "switching_display": inFlight == .switching],
            "options": ["show_cursor": state.showCursor, "highlight_clicks": state.highlightClicks,
                        "system_audio": state.systemAudio],
            "available": ["cursor_control": availability?.cursor ?? false,
                          "click_highlights": availability?.clicks ?? false,
                          "system_audio": availability?.systemAudio ?? false],
        ])
        guard let note = value["note"] as? [String: Any],
              let lead = note["lead"] as? String, let emphasis = note["emphasis"] as? String,
              let trail = note["trail"] as? String,
              let confirm = value["confirm"] as? [String: Any],
              let confirmText = confirm["text"] as? String,
              let primary = value["primary"] as? [String: Any],
              let label = primary["label"] as? String,
              let accessibility = primary["accessibility_label"] as? String,
              let hidden = primary["hidden"] as? Bool,
              let toggles = value["toggles"] as? [[String: Any]]
        else { throw AppBridgeError.invalidResponse }
        var status: [String: String] = [:]
        for toggle in toggles {
            guard let key = toggle["key"] as? String, let text = toggle["status"] as? String else {
                throw AppBridgeError.invalidResponse
            }
            status[key] = text
        }
        return Menu(note: Note(lead: lead, emphasis: emphasis, trail: trail,
                hint: note["hint"] as? String ?? "",
                setting: (note["target"] as? [String: Any])?["setting"] as? String),
            confirmText: confirmText,
            confirmSetting: (confirm["target"] as? [String: Any])?["setting"] as? String,
            primaryLabel: label, primaryAccessibilityLabel: accessibility, primaryHidden: hidden,
            toggleStatus: status)
    }

    /// Shipping cursor/clicks coupling after `changed` flipped.
    static func coupled(changed: String, showCursor: Bool, highlightClicks: Bool) throws
        -> (showCursor: Bool, highlightClicks: Bool) {
        let value = try request(["operation": "toggle", "changed": changed,
            "show_cursor": showCursor, "highlight_clicks": highlightClicks])
        guard let cursor = value["show_cursor"] as? Bool,
              let clicks = value["highlight_clicks"] as? Bool else {
            throw AppBridgeError.invalidResponse
        }
        return (cursor, clicks)
    }

    static func microphones(available: Bool, loading: Bool, selected: String?,
                            devices: [NativeMicrophoneDevice]) throws
        -> (entries: [MicrophoneEntry], selectedLabel: String) {
        let value = try request([
            "operation": "microphones", "available": available, "loading": loading,
            "selected": selected.map { $0 as Any } ?? NSNull(),
            "devices": devices.map { ["id": $0.id, "name": $0.name] },
        ])
        guard let entries = value["entries"] as? [[String: Any]],
              let label = value["selected_label"] as? String else {
            throw AppBridgeError.invalidResponse
        }
        let decoded = entries.compactMap { entry -> MicrophoneEntry? in
            guard let text = entry["label"] as? String,
                  let enabled = entry["enabled"] as? Bool else { return nil }
            return MicrophoneEntry(id: entry["id"] as? String, label: text, enabled: enabled)
        }
        guard decoded.count == entries.count else { throw AppBridgeError.invalidResponse }
        return (decoded, label)
    }

    static func displayIdentity(name: String, width: Int, height: Int, recordingFPS: Int?,
                                displayID: String? = nil, maxResolution: String? = nil) throws
        -> (name: String, detail: String) {
        var request: [String: Any] = ["operation": "display_identity", "name": name,
                                      "width": max(0, width), "height": max(0, height)]
        if let recordingFPS { request["recording_fps"] = recordingFPS }
        if let displayID { request["display_id"] = displayID }
        if let maxResolution { request["max_resolution"] = maxResolution }
        let value = try self.request(request)
        guard let title = value["name"] as? String, let detail = value["detail"] as? String else {
            throw AppBridgeError.invalidResponse
        }
        return (title, detail)
    }

    /// Guidance ducking in flipped (top-left) view coordinates.
    static func pointerOverGuidance(_ point: NSPoint, chip: NSRect, currentlyOver: Bool) -> Bool {
        captures_capture_guidance_pointer_over_v1(Double(point.x), Double(point.y),
            Double(chip.minX), Double(chip.minY), Double(chip.maxX), Double(chip.maxY),
            currentlyOver)
    }

    /// The bar's target opacity: 0.15 while a region drag's selection overlaps
    /// it, else 1. Selection and bar share one flipped (top-left) space.
    static func menuOpacity(dragging: Bool, selection: NSRect?, bar: NSRect) -> CGFloat {
        let s = selection ?? .zero
        return CGFloat(captures_capture_menu_opacity_v1(dragging, selection != nil,
            Double(s.minX), Double(s.minY), Double(s.maxX), Double(s.maxY),
            Double(bar.minX), Double(bar.minY), Double(bar.maxX), Double(bar.maxY)))
    }
}

/// Shipping `CaptureGuidance` copy, shared by New Capture and the direct
/// region/window overlays.
enum CaptureGuidanceCopy {
    static var regionTitle: String { CaptureMenuPolicy.guidance("region").title }
    /// Shipping feedback after a click that selected nothing (1.8 s).
    static var regionFeedbackTitle: String { CaptureMenuPolicy.guidance("region_feedback").title }
    static var regionHint: String { CaptureMenuPolicy.guidance("region").hint }
    static var windowTitle: String { CaptureMenuPolicy.guidance("window").title }
    static var displayTitle: String { CaptureMenuPolicy.guidance("display").title }
    static var hint: String { CaptureMenuPolicy.guidance("window").hint }
    static var confirm: String { CaptureMenuPolicy.copy.confirm }
    static var autoStart: String { CaptureMenuPolicy.copy.autoStart }

    /// Direct overlays commit on release/click; `confirm` is only for fixtures
    /// and the manual selection mode.
    static func directHint(_ title: String, _ hint: String, confirm: Bool) -> String {
        ([title, hint] + (confirm ? [Self.confirm] : [])).joined(separator: " · ")
    }
}

/// Shipping `CaptureGuidance`: the two-row glass chip New Capture and the
/// direct Region/Window overlays show 16% from the top.
///
/// It mounts transparent and 6 points high, then fades and slides to rest. It
/// fades out in place while suppressed (a region drag) or while the pointer
/// is within 28 points, restoring only past a 12-point leave slack. Shipping
/// re-keys the chip on every feedback change, so `mount(feedback:)` replays
/// the entrance; a feedback mount adds the accent border and the sideways
/// nudge. Motion is presentation-only (the model frame and alpha settle at
/// once) and reduced motion lands every change immediately.
final class CaptureGuidanceChip: NSView {
    static let fadeKey = "captures.guidance.fade"
    static let slideKey = "captures.guidance.slide"
    static let nudgeKey = "captures.guidance.nudge"

    private let tokens: Tokens
    private let reducedMotion: () -> Bool
    private let titleLabel = NSTextField(labelWithString: "")
    private let hintLabel = NSTextField(labelWithString: "")
    private var pendingEntrance = false
    private(set) var isDucked = false
    private(set) var isSuppressed = false
    private(set) var isFeedback = false
    override var isFlipped: Bool { true }

    init(tokens: Tokens, reducedMotion: @escaping () -> Bool = { NativeMotion.reduceMotion }) {
        self.tokens = tokens
        self.reducedMotion = reducedMotion
        super.init(frame: .zero)
        wantsLayer = true
        layer?.backgroundColor = tokens.color("glass-strong").cgColor
        layer?.cornerRadius = tokens.number("r-xl")
        layer?.borderWidth = 1
        layer?.borderColor = tokens.color("glass-border-strong").cgColor
        for (label, size, weight, color) in [
            (titleLabel, tokens.number("text-md"), NSFont.Weight.semibold, "glass-text"),
            (hintLabel, tokens.number("text-xs"), NSFont.Weight.medium, "glass-text-muted"),
        ] {
            label.alignment = .center
            label.font = .capturesUI(ofSize: size, weight: weight)
            label.textColor = tokens.color(color)
            label.setAccessibilityElement(false)
            addSubview(label)
        }
        setAccessibilityElement(true)
        setAccessibilityRole(.staticText)
        // Unmounted until `setPresent(true)`.
        isHidden = true
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    var titleText: String { titleLabel.stringValue }
    var hintText: String { hintLabel.stringValue }
    var guidanceText: String { "\(titleText) · \(hintText)" }
    var titleFrame: NSRect { titleLabel.frame }
    var hintFrame: NSRect { hintLabel.frame }
    /// Mounted, not suppressed by a drag and not ducked from the pointer.
    var isShowing: Bool { !isHidden && !isSuppressed && !isDucked }
    private var lastContainer = NSRect.zero
    private var chipLayout: CaptureMenuPolicy.ChipLayout { CaptureMenuPolicy.copy.chip }

    /// Set both rows and re-centre the chip in `container` (the overlay bounds,
    /// in the flipped superview's coordinates).
    func setCopy(title: String, hint: String, in container: NSRect) {
        guard title != titleLabel.stringValue || hint != hintLabel.stringValue
            || container != lastContainer else { return }
        titleLabel.stringValue = title
        hintLabel.stringValue = hint
        setAccessibilityLabel([title, hint].filter { !$0.isEmpty }.joined(separator: ". "))
        place(in: container)
    }

    /// Resting frame: centred, its top edge 16% down `container`.
    func place(in container: NSRect) {
        lastContainer = container
        titleLabel.sizeToFit()
        hintLabel.sizeToFit()
        let padX = tokens.number("s-6"), padY = tokens.number("s-4")
        let gap = chipLayout.rowGap
        let chipWidth = ceil(max(titleLabel.frame.width, hintLabel.frame.width)) + padX * 2
        let chipHeight = ceil(titleLabel.frame.height + gap + hintLabel.frame.height) + padY * 2
        frame = NSRect(x: (container.midX - chipWidth / 2).rounded(),
            y: (container.minY + container.height * chipLayout.topFraction).rounded(),
            width: chipWidth, height: chipHeight)
        titleLabel.frame = NSRect(x: padX, y: padY, width: chipWidth - padX * 2,
            height: titleLabel.frame.height)
        hintLabel.frame = NSRect(x: padX, y: titleLabel.frame.maxY + gap, width: chipWidth - padX * 2,
            height: hintLabel.frame.height)
        // `box-shadow: var(--glass-shadow)`, rebuilt for the new size.
        if let layer {
            BoxShadowLayers.install(tokens.shadow("glass-shadow"), on: layer, bounds: bounds,
                                    radius: tokens.number("r-xl"))
        }
    }

    /// Mount or unmount. Mounting (again) plays the entrance once the chip is
    /// in a window; unmounting forgets the pointer state, like a new component.
    func setPresent(_ present: Bool) {
        guard present == isHidden else { return }
        isHidden = !present
        isDucked = false
        if present { mount(feedback: isFeedback) } else { pendingEntrance = false }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window != nil && pendingEntrance { mount(feedback: isFeedback) }
    }

    /// Shipping mount and re-key: start transparent and 6 points high, then
    /// fade and slide to rest. `feedback` adds the accent border and nudge.
    func mount(feedback: Bool) {
        isFeedback = feedback
        let border = feedback
            ? tokens.color("theme-accent").withAlphaComponent(chipLayout.feedbackBorderAlpha)
            : tokens.color("glass-border-strong")
        layer?.borderColor = border.cgColor
        guard !isHidden else { return }
        guard window != nil else { pendingEntrance = true; return }
        pendingEntrance = false
        layer?.removeAnimation(forKey: Self.slideKey)
        layer?.removeAnimation(forKey: Self.nudgeKey)
        applyOpacity(from: 0)
        guard !reducedMotion(), let layer else { return }
        let flipped = layer.superlayer?.contentsAreFlipped() ?? superview?.isFlipped ?? true
        let slide = NativeMotion.transition("capture_guidance_slide", tokens: tokens, reduced: false)
        if slide.duration > 0 {
            let animation = CABasicAnimation(keyPath: "transform.translation.y")
            animation.fromValue = (flipped ? 1 : -1) * chipLayout.enterOffset
            animation.toValue = 0
            animation.isAdditive = true
            animation.duration = slide.duration
            animation.timingFunction = slide.timing
            layer.add(animation, forKey: Self.slideKey)
        }
        guard feedback, let nudge = NativeMotion.catalog.keyframes["capture_guidance_nudge"] else { return }
        let seconds = NativeMotion.seconds(nudge.duration, tokens: tokens)
        guard seconds > 0 else { return }
        let shake = CAKeyframeAnimation(keyPath: "transform.translation.x")
        shake.values = nudge.frames.map { NSNumber(value: $0.translateX) }
        shake.keyTimes = nudge.frames.map { NSNumber(value: $0.offset) }
        let timing = NativeMotion.timingFunction(nudge.easing, tokens: tokens)
        shake.timingFunctions = Array(repeating: timing, count: max(0, nudge.frames.count - 1))
        shake.duration = seconds
        shake.beginTime = layer.convertTime(CACurrentMediaTime(), from: nil) + nudge.delayMs / 1000
        shake.fillMode = .backwards
        shake.isAdditive = true
        layer.add(shake, forKey: Self.nudgeKey)
    }

    /// Region drags hide the chip (shipping `hidden`), fading in place.
    func setSuppressed(_ suppressed: Bool) {
        guard suppressed != isSuppressed else { return }
        isSuppressed = suppressed
        applyOpacity(from: nil)
    }

    /// Shipping ducking with enter/leave hysteresis; `point` is in the
    /// superview's flipped coordinates. Returns whether the chip is ducked.
    @discardableResult
    func duck(at point: NSPoint) -> Bool {
        let ducked = !isHidden && point.x.isFinite && point.y.isFinite
            && CaptureMenuPolicy.pointerOverGuidance(point, chip: frame, currentlyOver: isDucked)
        guard ducked != isDucked else { return isDucked }
        isDucked = ducked
        applyOpacity(from: nil)
        return ducked
    }

    /// Settles the model alpha at once and fades the presentation from
    /// `start` (or wherever it is now), like a CSS opacity transition.
    private func applyOpacity(from start: Float?) {
        let target: Float = isShowing ? 1 : 0
        let current = start ?? layer?.presentation()?.opacity ?? Float(alphaValue)
        alphaValue = CGFloat(target)
        setAccessibilityElement(isShowing)
        guard let layer else { return }
        let fade = NativeMotion.transition("capture_guidance_fade", tokens: tokens, reduced: reducedMotion())
        guard fade.duration > 0, current != target, window != nil else {
            layer.removeAnimation(forKey: Self.fadeKey)
            return
        }
        let animation = CABasicAnimation(keyPath: "opacity")
        animation.fromValue = current
        animation.toValue = target
        animation.duration = fade.duration
        animation.timingFunction = fade.timing
        layer.add(animation, forKey: Self.fadeKey)
    }
}

enum UnifiedCaptureTarget: String, CaseIterable {
    case region
    case window
    case display

    var title: String {
        switch self {
        case .region: return "Region"
        case .window: return "Window"
        case .display: return "Full screen"
        }
    }

    /// The shared shipping icon (`captures_icon_polylines_v1`) for the segment.
    var iconName: String { "target-\(rawValue)" }
}

enum UnifiedCaptureMode: String, Equatable {
    case screenshot
    case record
}

struct RecordingControlState: Equatable {
    var framesPerSecond: Int
    var maxResolution: String
    var showCursor: Bool
    var highlightClicks: Bool
    var systemAudio: Bool
    var microphoneDeviceID: String?
}

struct RecordingControlAvailability: Equatable {
    let cursor: Bool
    let clicks: Bool
    let systemAudio: Bool
    let microphone: Bool
}

/// Whether "these controls" are kept out of captures (capability-derived).
struct CaptureControlsVisibility: Equatable {
    let canExclude: Bool
    let excluded: Bool

    static let excludedByDefault = CaptureControlsVisibility(canExclude: true, excluded: true)
}

/// The Full screen target's display, for the shipping identity pill.
struct CaptureDisplayIdentity: Equatable {
    let name: String
    let width: Int
    let height: Int
    /// Resolves the Display FPS option to this display's refresh rate.
    var displayID: String? = nil
}

struct UnifiedCaptureControlsState: Equatable {
    var mode: UnifiedCaptureMode
    var target: UnifiedCaptureTarget
    var aspectIndex: Int

    static let initial = UnifiedCaptureControlsState(mode: .screenshot, target: .region, aspectIndex: 0)
}

/// Shipping `recording-toggle`: a 30×18 switch followed by On/Off/Unavailable,
/// with the unavailable reason as its tooltip.
final class RecordingSwitchButton: NSButton {
    private let tokens: Tokens
    private lazy var slideTransition = NativeBoolTransition("segment_label", tokens: tokens, view: self)
    let key: String
    var isOn = false {
        didSet {
            if oldValue != isOn {
                slideTransition.set(isOn, animated: window?.isVisible == true)
            }
            refresh()
        }
    }
    var status = "Off" { didSet { refresh() } }
    var actionBlock: (() -> Void)?
    var isAnimatingSlide: Bool { slideTransition.isRunning }
    private var hovered = false
    private var hoverTracking: NSTrackingArea?

    override var isFlipped: Bool { true }

    init(frame: NSRect, tokens: Tokens, toggle: CaptureMenuPolicy.Toggle, available: Bool) {
        self.tokens = tokens; key = toggle.key
        super.init(frame: frame)
        title = ""; isBordered = false; setButtonType(.momentaryPushIn)
        target = self; action = #selector(activate)
        isEnabled = available
        toolTip = available ? nil : toggle.unavailableReason
        setAccessibilityRole(.checkBox); setAccessibilityLabel(toggle.accessibilityLabel)
        setAccessibilityHelp(available ? nil : toggle.unavailableReason)
        slideTransition.seed(false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    @objc private func activate() { if isEnabled { actionBlock?() } }

    private func refresh() {
        setAccessibilityValue(isOn ? 1 : 0)
        needsDisplay = true
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window?.isVisible == true {
            slideTransition.attachToWindow()
        } else {
            slideTransition.seed(isOn)
        }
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
        let track = NSRect(x: 1, y: (bounds.height - 18) / 2, width: 30, height: 18)
        let progress: CGFloat = window?.isVisible == true
            ? CGFloat(slideTransition.progress(toward: isOn))
            : (isOn ? 1 : 0)
        drawAnimatedSwitch(track: track, knobDiameter: 12, progress: progress, tokens: tokens,
                           hovered: hovered, pressed: cell?.isHighlighted == true,
                           enabled: isEnabled, glass: true, isFlipped: isFlipped)
        if window?.firstResponder === self {
            let ring = NSBezierPath(roundedRect: track.insetBy(dx: -2, dy: -2), xRadius: 11, yRadius: 11)
            tokens.color("theme-accent").setStroke(); ring.lineWidth = 1; ring.stroke()
        }
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-xs"), weight: .medium),
            .foregroundColor: tokens.color(isEnabled && hovered ? "glass-text" : "glass-text-muted"),
        ]
        let size = (status as NSString).size(withAttributes: attributes)
        (status as NSString).draw(at: NSPoint(x: track.maxX + tokens.number("s-3"),
            y: (bounds.height - size.height) / 2), withAttributes: attributes)
    }
}

/// Shipping `capture-selector-preferences-link`: note text with an external
/// glyph that opens Preferences at the setting it describes.
final class CaptureNoteLink: NSButton {
    private let tokens: Tokens
    private let parts: [(String, Bool)]
    let setting: String
    /// The type size token: the capture bar's `--text-xs`, the HUD's `--text-2xs`.
    private let fontToken: String
    var actionBlock: (() -> Void)?
    private var hovered = false
    private var hoverTracking: NSTrackingArea?
    static let padding = NSSize(width: 5, height: 2)
    static let icon: CGFloat = 10
    /// The icon box sits 1 pt after the text; its glyph is inset 1.875 pt on
    /// each side, so the arrow reads about 3 pt from the text, and the
    /// trailing inset is trimmed from the link's padding.
    static let iconGap: CGFloat = 1
    static let iconInset: CGFloat = 1.875

    override var isFlipped: Bool { true }
    override func resetCursorRects() {
        if isEnabled { addCursorRect(bounds, cursor: .pointingHand) }
    }

    init(parts: [(String, Bool)], setting: String, tokens: Tokens, fontToken: String = "text-xs") {
        self.parts = parts; self.setting = setting; self.tokens = tokens; self.fontToken = fontToken
        super.init(frame: .zero)
        title = ""; isBordered = false; setButtonType(.momentaryPushIn)
        target = self; action = #selector(activate)
        setAccessibilityRole(.link); setAccessibilityLabel(text)
        frame.size = intrinsicContentSize
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    var text: String { parts.map(\.0).joined() }
    @objc private func activate() { actionBlock?() }

    private func attributed(active: Bool) -> NSAttributedString {
        let result = NSMutableAttributedString()
        for (text, strong) in parts {
            result.append(NSAttributedString(string: text, attributes: [
                .font: NSFont.capturesUI(ofSize: tokens.number(fontToken),
                    weight: strong ? .bold : .medium),
                .foregroundColor: tokens.color(active ? "theme-accent-text-strong"
                    : strong ? "glass-text" : "glass-text-subtle"),
            ]))
        }
        return result
    }

    override var intrinsicContentSize: NSSize {
        let size = attributed(active: false).size()
        return NSSize(width: ceil(size.width) + Self.padding.width * 2 + Self.iconGap + Self.icon
                - floor(Self.iconInset),
            height: ceil(size.height) + Self.padding.height * 2)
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
        let focused = window?.firstResponder === self
        let active = hovered || focused
        if active {
            tokens.color("glass-hover").setFill()
            NSBezierPath(roundedRect: bounds, xRadius: tokens.number("r-sm"),
                yRadius: tokens.number("r-sm")).fill()
        }
        if focused {
            let ring = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1),
                xRadius: tokens.number("r-sm"), yRadius: tokens.number("r-sm"))
            tokens.color("theme-accent").setStroke(); ring.lineWidth = 2; ring.stroke()
        }
        let text = attributed(active: active)
        let size = text.size()
        let textY = (bounds.height - size.height) / 2
        text.draw(at: NSPoint(x: Self.padding.width, y: textY))
        // Shipping `ExternalPreferenceIcon`: an open box with an outward
        // arrow, tucked after the text and raised to its top right like an
        // external link (the glyph's top sits just above the cap height).
        // From the text's exact advance (snapped to half a point), not the
        // rounded-up width, so the gap doesn't vary by up to 1 pt per string.
        let origin = NSPoint(x: ((Self.padding.width + size.width + Self.iconGap) * 2).rounded() / 2, y: textY)
        (active ? tokens.color("theme-accent-text-strong")
            : tokens.color("glass-text-subtle").withAlphaComponent(0.72)).setStroke()
        // Shipping's 1.6-unit stroke on a 16-unit viewBox becomes 2.4/24.
        ShippingIcons.stroke("external-link",
            in: NSRect(origin: origin, size: NSSize(width: Self.icon, height: Self.icon)),
            width: 2.4, flipped: isFlipped)
    }
}

/// Shipping `.recording-selector-error` (`role="alert"`): the capture menu's
/// last row after a failed start or display switch. A full-width band under
/// the note with a `--danger-border` top rule, the signal tint at 16%,
/// `--theme-signal-text` at `--text-sm`, `--s-4 --s-5` padding and the
/// panel's `--r-2xl` bottom corners.
final class CaptureMenuErrorBand: NSView {
    private let tokens: Tokens
    let label = NSTextField(wrappingLabelWithString: "")
    override var isFlipped: Bool { true }

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        label.font = .capturesUI(ofSize: tokens.number("text-sm"))
        label.textColor = tokens.color("theme-signal-text")
        label.drawsBackground = false; label.isBordered = false
        label.setAccessibilityElement(false)
        addSubview(label)
        setAccessibilityElement(true); setAccessibilityRole(.staticText)
        isHidden = true
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    var message: String { label.stringValue }

    /// Sets the copy for a band `width` wide and returns its height.
    func setMessage(_ message: String, width: CGFloat) -> CGFloat {
        let padX = tokens.number("s-5"), padY = tokens.number("s-4")
        label.stringValue = message
        setAccessibilityLabel(message)
        let textWidth = max(1, width - 2 * padX)
        let textHeight = ceil(label.sizeThatFits(NSSize(width: textWidth,
            height: .greatestFiniteMagnitude)).height)
        label.frame = NSRect(x: padX, y: padY, width: textWidth, height: textHeight)
        needsDisplay = true
        return textHeight + 2 * padY
    }

    override func draw(_ dirtyRect: NSRect) {
        let w = bounds.width, h = bounds.height
        let r = min(tokens.number("r-2xl"), h / 2, w / 2)
        // Flipped: the top edge is square, the bottom corners follow the panel.
        let band = NSBezierPath()
        band.move(to: NSPoint(x: 0, y: 0))
        band.line(to: NSPoint(x: w, y: 0))
        band.line(to: NSPoint(x: w, y: h - r))
        band.appendArc(withCenter: NSPoint(x: w - r, y: h - r), radius: r,
            startAngle: 0, endAngle: 90, clockwise: false)
        band.line(to: NSPoint(x: r, y: h))
        band.appendArc(withCenter: NSPoint(x: r, y: h - r), radius: r,
            startAngle: 90, endAngle: 180, clockwise: false)
        band.close()
        tokens.color("theme-signal").withAlphaComponent(0.16).setFill()
        band.fill()
        tokens.color("danger-border").setFill()
        NSRect(x: 0, y: 0, width: w, height: 1).fill()
    }
}

final class CaptureControlsView: NSView {
    /// A start or display switch the owner has sent and the menu still shows
    /// (shipping `starting` / `switchingDisplay`).
    enum InFlight { case starting, switching }

    private let tokens: Tokens
    private let autoStart: Bool
    private let visibility: CaptureControlsVisibility
    private var targetButtons: [UnifiedCaptureTarget: CaptureButton] = [:]
    private let aspectLabel = NSTextField(labelWithString: "Aspect")
    private let aspectMenu: ClosurePopUpButton
    private let displayMenu: ClosurePopUpButton
    private let captureButton: CaptureButton
    private let screenshotButton: CaptureButton
    private let recordButton: CaptureButton
    private let recordingAvailability: RecordingControlAvailability?
    private var recordingSwitches: [RecordingSwitchButton] = []
    private var fieldLabels: [NSTextField] = []
    private var noteViews: [NSView] = []
    /// Bumped whenever the note links are rebuilt, so the key view loop that
    /// holds the old links is relinked.
    private(set) var noteRevision = 0
    private let fpsMenu: ClosurePopUpButton
    private let resolutionMenu: ClosurePopUpButton
    private let microphoneMenu: ClosurePopUpButton
    private var microphoneIDs: [String?] = []
    private var microphoneDevices: [NativeMicrophoneDevice]
    /// Shipping `devicesLoading`: the select is disabled and shows the
    /// loading rows until `setMicrophones`.
    private(set) var microphonesLoading = false
    private var microphonesLoaded: Bool
    /// Enumerates microphones the first time the menu shows Record (shipping
    /// `loadAudioDevices`); the owner answers with `setMicrophones`.
    var loadMicrophones: (() -> Void)?
    private(set) var inFlight: InFlight?
    /// Shipping's inline menu error after a failed start or display switch;
    /// cleared when the next one begins.
    private(set) var inlineError: String?
    let errorBand: CaptureMenuErrorBand
    private var panelDragOffset: NSPoint?
    /// Shipping `.capture-segmented-indicator`s for the mode and target switches.
    let modeIndicator = NSView()
    let targetIndicator = NSView()
    /// The switches' sunken tracks.
    let modeTrack = NSView()
    let targetTrack = NSView()
    /// Whether the narrow bar has room for the "Aspect" label.
    private var aspectLabelFits = true
    private var captureEnabled = false
    /// The top row's controls, and how far they are shifted to center them
    /// when the note or Record row makes the panel wider than the row.
    private var topRow: [NSView] = []
    private var topRowShift: CGFloat = 0
    /// How far the Record options row is shifted to stay centered.
    private var optionsRowShift: CGFloat = 0
    private(set) var menuState: CaptureMenuPolicy.Menu?
    var switchTarget: (UnifiedCaptureTarget) -> Void = { _ in }
    var switchMode: (UnifiedCaptureMode) -> Void = { _ in }
    var recordingControlsChanged: (RecordingControlState) -> Void = { _ in }
    var changeAspect: (Int) -> Void = { _ in }
    var changeDisplay: (Int) -> Void = { _ in }
    /// Opens Preferences at a setting key (a note link); the owner dismisses the menu.
    var openPreference: (String) -> Void = { _ in }
    /// Internal observer (the selector's identity pill); owners use recordingControlsChanged.
    var stateChanged: () -> Void = {}
    var confirm: () -> Void = {}
    var cancel: () -> Void = {}
    private(set) var target: UnifiedCaptureTarget = .region
    private(set) var mode: UnifiedCaptureMode = .screenshot
    private(set) var recordingState: RecordingControlState

    override var isFlipped: Bool { true }

    /// The note text the menu currently shows, for accessibility and tests.
    var noteText: String {
        guard let menu = menuState else { return "" }
        return [menu.note.text, CaptureMenuPolicy.copy.separator, menu.confirmText]
            .joined(separator: " ")
    }
    var noteLinks: [CaptureNoteLink] { noteViews.compactMap { $0 as? CaptureNoteLink } }
    var primaryTitle: String { captureButton.title }
    var primaryHidden: Bool { captureButton.isHidden }
    var primaryEnabled: Bool { captureButton.isEnabled }

    init(frame: NSRect, tokens: Tokens, autoStart: Bool, displayTitles: [String],
         selectedDisplay: Int, recordingState: RecordingControlState = RecordingControlState(
            framesPerSecond: 60, maxResolution: "original", showCursor: true,
            highlightClicks: false, systemAudio: false, microphoneDeviceID: nil),
         recordingAvailability: RecordingControlAvailability? = nil,
         microphoneDevices: [NativeMicrophoneDevice] = [],
         microphonesLoaded: Bool = true,
         visibility: CaptureControlsVisibility = .excludedByDefault) {
        self.tokens = tokens; self.autoStart = autoStart; self.visibility = visibility
        self.recordingState = recordingState; self.recordingAvailability = recordingAvailability
        self.microphoneDevices = microphoneDevices; self.microphonesLoaded = microphonesLoaded
        aspectMenu = ClosurePopUpButton(frame: .zero, pullsDown: false)
        displayMenu = ClosurePopUpButton(frame: .zero, pullsDown: false)
        fpsMenu = ClosurePopUpButton(frame: .zero, pullsDown: false)
        resolutionMenu = ClosurePopUpButton(frame: .zero, pullsDown: false)
        microphoneMenu = ClosurePopUpButton(frame: .zero, pullsDown: false)
        captureButton = CaptureButton("Capture", frame: .zero, tokens: tokens, glass: true) {}
        screenshotButton = CaptureButton("Screenshot", frame: .zero, tokens: tokens, glass: true) {}
        recordButton = CaptureButton("Record", frame: .zero, tokens: tokens, glass: true) {}
        errorBand = CaptureMenuErrorBand(tokens: tokens)
        super.init(frame: frame)
        for menu in [aspectMenu, displayMenu, fpsMenu, resolutionMenu, microphoneMenu] {
            menu.selectStyle = .glass
        }
        wantsLayer = true
        layer?.backgroundColor = tokens.color("glass-strong").cgColor
        layer?.cornerRadius = tokens.number("r-3xl")
        layer?.borderWidth = 1; layer?.borderColor = tokens.color("glass-border").cgColor
        layer?.shadowColor = NSColor.black.cgColor; layer?.shadowOpacity = 0.44
        layer?.shadowRadius = 22; layer?.shadowOffset = NSSize(width: 0, height: -8)
        layer?.shadowPath = BoxShadowLayers.roundedPath(bounds, radius: tokens.number("r-3xl"))
        setAccessibilityRole(.group); setAccessibilityLabel("Capture controls")

        let narrow = frame.width < 820
        let close = control("Close", x: 8, width: 32) { [weak self] in self?.cancel() }
        // Every top-row control is centered on the 36 pt switches (y 10…46).
        close.frame = NSRect(x: 8, y: 12, width: 32, height: 32)
        close.icon = .shipping("close"); close.iconOnly = true; close.iconSide = 15
        // Shipping `.capture-selector-close`: a borderless circular ghost that only
        // fills with `--glass-hover` under the pointer.
        close.hudControl = true; close.circular = true
        close.setAccessibilityLabel("Close capture controls")
        // Shipping `.capture-action-switch` / `.recording-target-switch`: a
        // 36 pt track (1 pt border, 3 pt padding) of 28 pt segments sized to
        // their 12 px label, 15 px icon, `--s-3` gap and `--s-5` padding.
        // The narrow bar keeps everything on one row with `--s-3` padding.
        let segmentFont = NSFont.capturesUI(ofSize: tokens.number("text-sm"), weight: .medium)
        let segmentPadding = tokens.number(narrow ? "s-3" : "s-5")
        func segmentWidth(_ title: String) -> CGFloat {
            ceil((title as NSString).size(withAttributes: [.font: segmentFont]).width)
                + 15 + tokens.number("s-3") + 2 * segmentPadding
        }
        func segment(_ button: CaptureButton, x: CGFloat) {
            button.frame = NSRect(x: x, y: 14, width: segmentWidth(button.title), height: 28)
            button.cornerRadius = 14
            button.textSize = tokens.number("text-sm"); button.iconSide = 15
        }
        let modeTrackX: CGFloat = 48
        let screenshot = screenshotButton
        segment(screenshot, x: modeTrackX + 4)
        addSubview(screenshot)
        screenshot.icon = .capture
        screenshot.actionBlock = { [weak self] in self?.selectMode(.screenshot, notify: true) }
        screenshot.setAccessibilityRole(.radioButton); screenshot.setAccessibilityLabel("Screenshot")
        screenshot.enterActionBlock = { [weak self] in self?.confirm() }
        let record = recordButton
        segment(record, x: screenshot.frame.maxX)
        addSubview(record)
        record.icon = .record
        record.actionBlock = { [weak self] in self?.selectMode(.record, notify: true) }
        record.setAccessibilityRole(.radioButton); record.setAccessibilityLabel("Record video")
        record.enterActionBlock = { [weak self] in self?.confirm() }
        modeTrack.frame = NSRect(x: modeTrackX, y: 10, width: record.frame.maxX + 4 - modeTrackX, height: 36)

        let dividerX = modeTrack.frame.maxX + 8
        let divider = NSView(frame: NSRect(x: dividerX, y: 16, width: 1, height: 24))
        divider.wantsLayer = true; divider.layer?.backgroundColor = tokens.color("glass-border").cgColor
        addSubview(divider)

        let targetTrackX = dividerX + 9
        var x = targetTrackX + 4
        for mode in UnifiedCaptureTarget.allCases {
            let button = control(mode.title, x: x, width: 0) { [weak self] in
                self?.selectTarget(mode, notify: true)
            }
            segment(button, x: x)
            button.setAccessibilityRole(.radioButton)
            button.setAccessibilityLabel(mode.title)
            // Shipping `CaptureTargetIcon` (15 px), from the shared icon set.
            button.icon = .shipping(mode.iconName)
            button.enterActionBlock = { [weak self] in self?.confirm() }
            targetButtons[mode] = button
            x = button.frame.maxX
        }
        targetTrack.frame = NSRect(x: targetTrackX, y: 10, width: x + 4 - targetTrackX, height: 36)
        for track in [modeTrack, targetTrack] {
            track.wantsLayer = true
            track.layer?.backgroundColor = NSColor.black.withAlphaComponent(0.36).cgColor
            track.layer?.cornerRadius = 18
            addSubview(track, positioned: .below, relativeTo: nil)
        }
        // Shipping's `role="group"` switches, "Capture type" and "Capture target".
        let modeSegments: [NSView] = [screenshotButton, recordButton]
        let targetSegments: [NSView] = UnifiedCaptureTarget.allCases.compactMap { targetButtons[$0] }
        for (track, label, segments) in [(modeTrack, "Capture type", modeSegments),
                                         (targetTrack, "Capture target", targetSegments)] {
            track.setAccessibilityElement(true); track.setAccessibilityRole(.group)
            track.setAccessibilityLabel(label)
            track.setAccessibilityChildren(segments)
            segments.forEach { $0.setAccessibilityParent(track) }
        }

        // Shipping `.recording-region-aspect-picker`: an `--s-3`-spaced 11 px
        // label and a content-sized select, 150 pt together.
        let pickerX = targetTrack.frame.maxX + 8
        // Leaves room for the primary's `--s-4` gap, `--s-2` margin and the trailing padding.
        let pickerRight = frame.width - 112 - 12 - 8
        aspectLabel.font = .capturesUI(ofSize: tokens.number("text-xs"), weight: .medium)
        aspectLabel.textColor = tokens.color("glass-text-subtle")
        let labelSize = aspectLabel.intrinsicContentSize
        let selectWidth = min(150 - ceil(labelSize.width) - tokens.number("s-3"), pickerRight - pickerX)
        let labelFits = pickerRight - pickerX >= ceil(labelSize.width) + tokens.number("s-3") + 76
        aspectLabel.frame = NSRect(x: pickerX, y: 10 + (36 - labelSize.height) / 2,
                                   width: ceil(labelSize.width), height: labelSize.height)
        aspectLabelFits = labelFits
        addSubview(aspectLabel)
        let selectX = labelFits ? aspectLabel.frame.maxX + tokens.number("s-3") : pickerX
        aspectMenu.frame = NSRect(x: selectX, y: 10,
            width: labelFits ? selectWidth : max(60, pickerRight - pickerX), height: 36)
        aspectMenu.tokens = tokens
        aspectMenu.addItems(withTitles: RegionSelection.presets.map { $0.0 })
        aspectMenu.setAccessibilityLabel("Region aspect ratio")
        aspectMenu.bindChange { [weak self] index in self?.changeAspect(index) }
        addSubview(aspectMenu)

        displayMenu.frame = NSRect(x: pickerX, y: 10, width: min(190, pickerRight - pickerX), height: 36)
        displayMenu.tokens = tokens; displayMenu.addItems(withTitles: displayTitles)
        displayMenu.selectItem(at: selectedDisplay)
        displayMenu.setAccessibilityLabel("Display")
        displayMenu.bindChange { [weak self] index in self?.changeDisplay(index) }
        addSubview(displayMenu)
        updateSelectAvailability()

        captureButton.frame = NSRect(x: frame.width - 122, y: 8, width: 112, height: 40)
        captureButton.icon = .capture
        captureButton.cornerRadius = 20
        captureButton.primary = true; captureButton.actionBlock = { [weak self] in self?.confirm() }
        captureButton.enterActionBlock = { [weak self] in self?.confirm() }
        captureButton.setAccessibilityLabel("Take screenshot")
        captureButton.keyEquivalent = "\r"; captureButton.keyEquivalentModifierMask = []
        addSubview(captureButton)

        for button in subviews.compactMap({ $0 as? CaptureButton }) {
            button.escapeActionBlock = { [weak self] in self?.cancel() }
        }
        let indicators: [(NSView, NSView?)] = [
            (modeIndicator, screenshot), (targetIndicator, targetButtons[.region]),
        ]
        for (indicator, below) in indicators {
            // Aperture `.on-media .capture-segmented-indicator`: raised glass pill,
            // `--shadow-sm` and an inset `--glass-border` ring.
            indicator.wantsLayer = true
            indicator.layer?.backgroundColor = tokens.color("glass-raised").cgColor
            indicator.layer?.borderColor = tokens.color("glass-border").cgColor
            indicator.layer?.borderWidth = 1
            indicator.layer?.cornerRadius = 14
            indicator.layer?.shadowColor = NSColor.black.cgColor
            indicator.layer?.shadowOpacity = 0.32; indicator.layer?.shadowRadius = 3
            indicator.layer?.shadowOffset = NSSize(width: 0, height: -2)
            indicator.setAccessibilityElement(false)
            addSubview(indicator, positioned: .below, relativeTo: below)
        }
        for button in [screenshot, record] + Array(targetButtons.values) { button.slidingSegment = true }
        topRow = subviews.filter { $0.frame.maxY <= 52 }
        configureRecordingRow()
        addSubview(errorBand)
        selectTarget(.region, notify: false)
        selectMode(.screenshot, notify: false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func hitTest(_ point: NSPoint) -> NSView? {
        guard let hit = super.hitTest(point) else { return nil }
        return hit is NSButton ? hit : self
    }

    /// The selector leaves the panel out of its crosshair cursor rects and
    /// refreshes them when the panel moves or resizes.
    var frameChanged: () -> Void = {}
    override var frame: NSRect {
        didSet { if frame != oldValue { frameChanged() } }
    }

    private var cursorTracking: NSTrackingArea?
    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let cursorTracking { removeTrackingArea(cursorTracking) }
        let tracking = NSTrackingArea(rect: .zero,
            options: [.cursorUpdate, .mouseMoved, .activeAlways, .inVisibleRect],
            owner: self, userInfo: nil)
        addTrackingArea(tracking); cursorTracking = tracking
    }

    /// Shipping's panel cursors: a pointing hand over enabled controls, and
    /// `grab` / `grabbing` on the blank glass that drags the panel.
    func cursor(at point: NSPoint) -> NSCursor {
        if panelDragOffset != nil { return .closedHand }
        guard let superview else { return .openHand }
        let location = convert(point, to: superview)
        // A drag clamped at the screen edge can end with the pointer off the panel.
        if !frame.contains(location), let outside = cursorOutside(location) { return outside }
        let hit = hitTest(location)
        return (hit as? NSControl)?.isEnabled == true ? .pointingHand : .openHand
    }

    private func updateCursor(_ event: NSEvent) {
        cursor(at: convert(event.locationInWindow, from: nil)).set()
    }

    override func cursorUpdate(with event: NSEvent) { updateCursor(event) }
    override func mouseMoved(with event: NSEvent) {
        updateCursor(event)
        super.mouseMoved(with: event)
    }

    override func mouseDown(with event: NSEvent) {
        guard let superview else { return }
        beginPanelDrag(at: superview.convert(event.locationInWindow, from: nil))
        updateCursor(event)
    }

    override func mouseDragged(with event: NSEvent) {
        guard let superview else { return }
        dragPanel(to: superview.convert(event.locationInWindow, from: nil))
        updateCursor(event)
    }

    override func mouseUp(with event: NSEvent) {
        endPanelDrag()
        updateCursor(event)
    }

    /// The selector's cursor once the pointer is off the panel.
    var cursorOutside: (NSPoint) -> NSCursor? = { _ in nil }

    override func viewDidMoveToSuperview() {
        super.viewDidMoveToSuperview()
        if superview != nil { layoutPanel(keepingBottom: true) }
    }

    func beginPanelDrag(at point: NSPoint) {
        panelDragOffset = NSPoint(x: point.x - frame.minX, y: point.y - frame.minY)
    }

    func dragPanel(to point: NSPoint) {
        guard let superview, let offset = panelDragOffset else { return }
        let inset: CGFloat = 16
        let maxX = max(inset, superview.bounds.width - frame.width - inset)
        let maxY = max(inset, superview.bounds.height - frame.height - inset)
        frame.origin = NSPoint(x: min(max(inset, point.x - offset.x), maxX),
            y: min(max(inset, point.y - offset.y), maxY))
    }

    func endPanelDrag() { panelDragOffset = nil }

    private func control(_ title: String, x: CGFloat, width: CGFloat,
                         action: @escaping () -> Void) -> CaptureButton {
        let button = CaptureButton(title, frame: NSRect(x: x, y: 12, width: width, height: 36),
            tokens: tokens, glass: true, action: action)
        addSubview(button); return button
    }

    /// Shipping `recording-options-row` columns: FPS, Max resolution, three
    /// switches, then the microphone select at shipping's `minmax(180px, 240px)`
    /// minimum so it no longer stretches across the spare width.
    private static let fieldColumns: [(x: CGFloat, width: CGFloat)] = [
        (16, 76), (100, 124), (232, 100), (340, 100), (448, 112),
    ]
    private static let microphoneX: CGFloat = 568
    private static let microphoneWidth: CGFloat = 180
    /// The options row's width with 16 pt on each side.
    private static let optionsRowWidth: CGFloat = microphoneX + microphoneWidth + 16
    private static let fieldLabelY: CGFloat = 56
    private static let fieldControlY: CGFloat = 74

    private func fieldLabel(_ text: String, column: (x: CGFloat, width: CGFloat)) {
        // Shipping `.recording-field` captions render uppercase.
        let label = NSTextField(labelWithString: text.uppercased())
        label.frame = NSRect(x: column.x, y: Self.fieldLabelY, width: column.width, height: 14)
        label.font = .capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold)
        label.textColor = tokens.color("glass-text-subtle")
        label.lineBreakMode = .byTruncatingTail
        label.setAccessibilityElement(false)
        fieldLabels.append(label); addSubview(label)
    }

    private func configureRecordingRow() {
        let copy = CaptureMenuPolicy.copy
        let columns = Self.fieldColumns
        fieldLabel(copy.fpsLabel, column: columns[0])
        fpsMenu.frame = NSRect(x: columns[0].x, y: Self.fieldControlY, width: columns[0].width, height: 36)
        fpsMenu.tokens = tokens
        fpsMenu.addItems(withTitles: copy.fpsLabels)
        fpsMenu.selectItem(at: copy.fpsOptions.firstIndex(of: recordingState.framesPerSecond) ?? 0)
        fpsMenu.setAccessibilityLabel(copy.fpsAccessibilityLabel)
        fpsMenu.bindChange { [weak self] index in
            guard let self, copy.fpsOptions.indices.contains(index) else { return }
            self.recordingState.framesPerSecond = copy.fpsOptions[index]
            self.recordingControlsChanged(self.recordingState)
            self.stateChanged()
        }
        addSubview(fpsMenu)
        fieldLabel(copy.maxResolutionLabel, column: columns[1])
        resolutionMenu.frame = NSRect(x: columns[1].x, y: Self.fieldControlY,
            width: columns[1].width, height: 36)
        resolutionMenu.tokens = tokens
        resolutionMenu.addItems(withTitles: copy.resolutionLabels)
        resolutionMenu.selectItem(at: copy.resolutionValues
            .firstIndex(of: recordingState.maxResolution) ?? 0)
        resolutionMenu.setAccessibilityLabel(copy.maxResolutionAccessibilityLabel)
        resolutionMenu.bindChange { [weak self] index in
            guard let self, copy.resolutionValues.indices.contains(index) else { return }
            self.recordingState.maxResolution = copy.resolutionValues[index]
            self.recordingControlsChanged(self.recordingState)
            self.stateChanged()
        }
        addSubview(resolutionMenu)
        for (index, toggle) in copy.toggles.enumerated() {
            let column = columns[min(2 + index, columns.count - 1)]
            fieldLabel(toggle.label, column: column)
            let available: Bool
            switch toggle.key {
            case "show_cursor": available = recordingAvailability?.cursor ?? false
            case "highlight_clicks": available = recordingAvailability?.clicks ?? false
            default: available = recordingAvailability?.systemAudio ?? false
            }
            let button = RecordingSwitchButton(frame: NSRect(x: column.x, y: Self.fieldControlY,
                width: column.width, height: 36), tokens: tokens, toggle: toggle, available: available)
            button.actionBlock = { [weak self, weak button] in
                guard let self, let button else { return }
                self.toggleRecordingOption(button.key)
            }
            recordingSwitches.append(button); addSubview(button)
        }
        fieldLabel(copy.microphoneLabel, column: (x: Self.microphoneX, width: Self.microphoneWidth))
        configureMicrophoneMenu()
    }

    private func toggleRecordingOption(_ key: String) {
        switch key {
        case "show_cursor": recordingState.showCursor.toggle()
        case "highlight_clicks": recordingState.highlightClicks.toggle()
        case "system_audio": recordingState.systemAudio.toggle()
        default: return
        }
        if key != "system_audio",
           let coupled = try? CaptureMenuPolicy.coupled(changed: key,
               showCursor: recordingState.showCursor,
               highlightClicks: recordingState.highlightClicks) {
            recordingState.showCursor = coupled.showCursor
            recordingState.highlightClicks = coupled.highlightClicks
        }
        updateRecordingControls()
        recordingControlsChanged(recordingState)
        stateChanged()
    }

    private func refreshMenu() {
        menuState = try? CaptureMenuPolicy.menu(mode: mode, autoStart: autoStart,
            canExcludeControls: visibility.canExclude, controlsExcluded: visibility.excluded,
            error: inlineError != nil, inFlight: inFlight, state: recordingState,
            availability: recordingAvailability)
    }

    /// Shows "Capturing…"/"Starting…" or "Switching…" (nil ends it) while the
    /// owner's start or display switch runs. Starting disables the primary.
    /// Like shipping, a new start or switch clears the inline error.
    func setWindowTargetUnavailable() {
        guard let button = targetButtons[.window], target != .window else { return }
        button.isEnabled = false
        button.toolTip = "Window capture is not available in this desktop session"
        button.setAccessibilityHelp(button.toolTip)
    }

    /// The switch segments are reported inside their group tracks.
    override func accessibilityChildren() -> [Any]? {
        let grouped = Set(([screenshotButton, recordButton] + Array(targetButtons.values)).map(ObjectIdentifier.init))
        return super.accessibilityChildren()?.filter { child in
            guard let object = child as AnyObject? else { return true }
            return !grouped.contains(ObjectIdentifier(object))
        }
    }

    func setInFlight(_ value: InFlight?) {
        guard inFlight != value else { return }
        inFlight = value
        if value != nil, inlineError != nil {
            inlineError = nil
            layoutPanel(keepingBottom: true)
        }
        refreshMenu(); updatePrimary(); updateSelectAvailability()
    }

    /// Shipping disables Display while a switch or start runs or with one
    /// display, and Aspect while a start runs.
    private func updateSelectAvailability() {
        displayMenu.isEnabled = inFlight == nil && displayMenu.numberOfItems > 1
        aspectMenu.isEnabled = inFlight != .starting
    }

    /// Shipping `RecordingSelector`'s failed `start_recording` or
    /// `select_capture_display`: the menu stays open with its selections, the
    /// in-flight label ends, and the error shows inline under the note until
    /// the next start or switch. Under auto-start the primary returns as
    /// Retry capture / Retry recording.
    func showInlineError(_ message: String) {
        inFlight = nil
        inlineError = message
        layoutPanel(keepingBottom: true)
        refreshMenu(); updatePrimary(); updateSelectAvailability()
        NSAccessibility.post(element: errorBand, notification: .announcementRequested,
            userInfo: [.announcement: message, .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }

    /// Devices for the microphone select, ending "Loading microphones…".
    func setMicrophones(_ devices: [NativeMicrophoneDevice]) {
        microphoneDevices = devices; microphonesLoaded = true; microphonesLoading = false
        rebuildMicrophoneItems()
    }

    private func requestMicrophonesIfNeeded() {
        guard mode == .record, recordingAvailability?.microphone == true, !microphonesLoaded,
              !microphonesLoading, let loadMicrophones else { return }
        microphonesLoading = true
        rebuildMicrophoneItems()
        loadMicrophones()
    }

    private func updateRecordingControls() {
        refreshMenu()
        let recording = mode == .record
        fpsMenu.isHidden = !recording
        resolutionMenu.isHidden = !recording
        microphoneMenu.isHidden = !recording
        for label in fieldLabels { label.isHidden = !recording }
        for button in recordingSwitches {
            button.isHidden = !recording
            let on: Bool
            switch button.key {
            case "show_cursor": on = recordingState.showCursor
            case "highlight_clicks": on = recordingState.highlightClicks
            default: on = recordingState.systemAudio
            }
            button.isOn = button.isEnabled && on
            button.status = menuState?.toggleStatus[button.key] ?? (button.isEnabled ? "Off" : "Unavailable")
        }
        updatePrimary()
        layoutNote()
    }

    private func updatePrimary() {
        let recording = mode == .record
        captureButton.title = menuState?.primaryLabel ?? (recording ? "Start recording" : "Capture")
        captureButton.icon = recording ? .record : .capture
        captureButton.readyPing = recording
        captureButton.setAccessibilityLabel(menuState?.primaryAccessibilityLabel
            ?? (recording ? "Start recording" : "Take screenshot"))
        captureButton.isEnabled = captureEnabled && inFlight != .starting
        let hidden = menuState?.primaryHidden ?? autoStart
        if captureButton.isHidden != hidden {
            captureButton.isHidden = hidden
            layoutPanel(keepingBottom: true)
        }
        captureButton.needsDisplay = true
    }

    private var noteWidth: CGFloat {
        noteViews.reduce(0) { $0 + $1.frame.width } + tokens.number("s-2") * CGFloat(max(0, noteViews.count - 1))
    }

    /// Shipping `capture-selector-note`, centered on the panel's last row.
    private func layoutNote() {
        noteViews.forEach { $0.removeFromSuperview() }; noteViews = []
        noteRevision &+= 1
        guard let menu = menuState else { return }
        let note = menu.note
        let noteParts: [(String, Bool)] = [(note.lead, false), (note.emphasis, true),
            (note.trail, false), (note.hint, false)].filter { !$0.0.isEmpty }
        noteViews.append(noteView(parts: noteParts, setting: note.setting))
        noteViews.append(noteView(parts: [(CaptureMenuPolicy.copy.separator, false)], setting: nil))
        noteViews.append(noteView(parts: [(menu.confirmText, false)], setting: menu.confirmSetting))
        let gap = tokens.number("s-2")
        var x = max(16, (bounds.width - noteWidth) / 2)
        let midY = baseHeight - 15
        for view in noteViews {
            view.frame.origin = NSPoint(x: x, y: (midY - view.frame.height / 2).rounded())
            x += view.frame.width + gap
            addSubview(view)
        }
    }

    private func noteView(parts: [(String, Bool)], setting: String?) -> NSView {
        if let setting {
            let link = CaptureNoteLink(parts: parts, setting: setting, tokens: tokens)
            link.actionBlock = { [weak self] in self?.openPreference(setting) }
            return link
        }
        let text = NSMutableAttributedString()
        for (part, strong) in parts {
            text.append(NSAttributedString(string: part, attributes: [
                .font: NSFont.capturesUI(ofSize: tokens.number("text-xs"),
                    weight: strong ? .bold : .medium),
                .foregroundColor: tokens.color(strong ? "glass-text" : "glass-text-subtle"),
            ]))
        }
        let label = NSTextField(labelWithAttributedString: text)
        label.sizeToFit()
        label.setAccessibilityLabel(text.string)
        return label
    }

    func selectMode(_ mode: UnifiedCaptureMode, notify: Bool) {
        self.mode = mode
        let arriving = mode == .record && !recordButton.selected
        screenshotButton.selected = mode == .screenshot
        recordButton.selected = mode == .record
        screenshotButton.setAccessibilityValue(mode == .screenshot ? 1 : 0)
        recordButton.setAccessibilityValue(mode == .record ? 1 : 0)
        slideIndicator(modeIndicator, to: mode == .record ? recordButton : screenshotButton)
        updateRecordingControls()
        layoutPanel(keepingBottom: false)
        if arriving { playRecordingRowEntrance() }
        requestMicrophonesIfNeeded()
        if notify { switchMode(mode) }
    }

    /// The panel's height without the error band.
    private var baseHeight: CGFloat { mode == .record ? 154 : 86 }

    /// Sizes the panel for the mode and the inline error band. A mode change
    /// re-anchors it 26 points above the bottom; the error band grows it
    /// upward from where it is, so a dragged panel stays put.
    private func layoutPanel(keepingBottom: Bool) {
        var bandHeight: CGFloat = 0
        if let superview {
            // Shipping's `max-content` panel: the top row's last control plus
            // the same 8 pt the close button sits from the leading edge, and
            // at least the note (16 pt each side) and the Record options row.
            var rowEnd: CGFloat
            switch target {
            case .region: rowEnd = aspectMenu.frame.maxX
            case .window: rowEnd = targetTrack.frame.maxX
            case .display: rowEnd = displayMenu.frame.maxX
            }
            rowEnd -= topRowShift
            let primaryWidth: CGFloat = mode == .record ? 152 : 112
            let trailing: CGFloat = 8
            let rowWidth = captureButton.isHidden ? rowEnd + trailing : rowEnd + 12 + primaryWidth + trailing
            var width = max(rowWidth, noteWidth + 32)
            if mode == .record { width = max(width, Self.optionsRowWidth) }
            width = min(superview.bounds.width - 32, width)
            // Unlike shipping's start-aligned row, center it so the glass
            // after the last control matches the glass before the close button.
            let shift = max(0, ((width - rowWidth) / 2).rounded(.down))
            for view in topRow { view.frame.origin.x += shift - topRowShift }
            topRowShift = shift
            rowEnd += shift
            if let inlineError { bandHeight = errorBand.setMessage(inlineError, width: width) }
            let height = baseHeight + bandHeight
            let x = min(max(16, frame.midX - width / 2), superview.bounds.width - width - 16)
            let y = keepingBottom
                ? max(8, frame.maxY - height)
                : superview.bounds.height - height - 26
            frame = NSRect(x: x, y: y, width: width, height: height)
            captureButton.frame = NSRect(x: min(rowEnd + 12, width - primaryWidth - trailing),
                y: 8, width: primaryWidth, height: 40)
            // A wider top row centers the options row under it.
            let optionsShift = max(0, ((width - Self.optionsRowWidth) / 2).rounded(.down))
            let optionsRow: [NSView] = [fpsMenu, resolutionMenu, microphoneMenu]
                + (fieldLabels as [NSView]) + (recordingSwitches as [NSView])
            for view in optionsRow { view.frame.origin.x += optionsShift - optionsRowShift }
            optionsRowShift = optionsShift
            // A display too narrow for the row narrows only the microphone.
            microphoneMenu.frame.size.width = min(Self.microphoneWidth,
                max(116, width - Self.microphoneX - 16))
            if let label = fieldLabels.last { label.frame.size.width = microphoneMenu.frame.width }
        } else if let inlineError {
            bandHeight = errorBand.setMessage(inlineError, width: bounds.width)
            frame.size.height = baseHeight + bandHeight
        }
        errorBand.frame = NSRect(x: 0, y: baseHeight, width: bounds.width, height: bandHeight)
        errorBand.isHidden = inlineError == nil
        layoutNote()
        layer?.shadowPath = BoxShadowLayers.roundedPath(bounds, radius: tokens.number("r-3xl"))
    }

    /// Moves a switch's indicator under the selected segment. The first
    /// placement and offscreen or Reduce Motion changes jump; otherwise it
    /// slides over the shipping `--dur-4` `--ease-standard` transition.
    private func slideIndicator(_ indicator: NSView, to button: NSButton) {
        let target = button.frame
        let placed = indicator.frame.width > 0
        let tween = NativeMotion.transition("segmented_indicator", tokens: tokens)
        guard placed, window?.isVisible == true, tween.duration > 0 else {
            indicator.frame = target
            return
        }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = tween.duration
            context.timingFunction = tween.timing
            indicator.animator().frame = target
        }
    }

    /// Shipping `recording-options-arrive` (40 ms delay, 5 pt drop and fade)
    /// on the Record row. Presentation-only; skipped under Reduce Motion.
    private func playRecordingRowEntrance() {
        guard window?.isVisible == true else { return }
        let row: [NSView] = [fpsMenu, resolutionMenu, microphoneMenu]
            + (fieldLabels as [NSView]) + (recordingSwitches as [NSView])
        for view in row where !view.isHidden {
            NativeMotion.play("capture_menu_options_arrive", on: view, tokens: tokens)
        }
    }

    func selectTarget(_ target: UnifiedCaptureTarget, notify: Bool) {
        self.target = target
        for (mode, button) in targetButtons {
            button.selected = mode == target
            button.setAccessibilityValue(button.selected ? 1 : 0)
            button.needsDisplay = true
        }
        if let button = targetButtons[target] { slideIndicator(targetIndicator, to: button) }
        aspectLabel.isHidden = target != .region || !aspectLabelFits
        aspectMenu.isHidden = target != .region
        displayMenu.isHidden = target != .display
        layoutPanel(keepingBottom: true)
        if notify { switchTarget(target) }
    }

    func selectAspect(_ index: Int) { aspectMenu.selectItem(at: index) }
    func selectDisplay(_ index: Int) { displayMenu.selectItem(at: index) }
    func selectMicrophone(_ index: Int, notify: Bool) {
        guard microphoneIDs.indices.contains(index), microphoneMenu.isEnabled,
              microphoneMenu.item(at: index)?.isEnabled != false else { return }
        microphoneMenu.selectItem(at: index)
        recordingState.microphoneDeviceID = microphoneIDs[index]
        if notify { recordingControlsChanged(recordingState) }
    }
    /// Tests and the selector: flip a recording switch as a click would.
    func toggleRecordingSwitch(_ key: String) {
        guard let button = recordingSwitches.first(where: { $0.key == key }), button.isEnabled else { return }
        toggleRecordingOption(key)
    }
    func setCaptureEnabled(_ enabled: Bool) {
        guard captureEnabled != enabled else { return }
        captureEnabled = enabled
        updatePrimary()
    }

    private func configureMicrophoneMenu() {
        microphoneMenu.frame = NSRect(x: Self.microphoneX, y: Self.fieldControlY,
            width: Self.microphoneWidth, height: 36)
        microphoneMenu.tokens = tokens
        microphoneMenu.setAccessibilityLabel(CaptureMenuPolicy.copy.microphoneLabel)
        microphoneMenu.autoenablesItems = false
        rebuildMicrophoneItems()
        microphoneMenu.bindChange { [weak self] index in
            self?.selectMicrophone(index, notify: true)
        }
        addSubview(microphoneMenu)
    }

    /// Shipping microphone options: while devices enumerate (after the menu
    /// first shows Record) the select is disabled, lists "Loading
    /// microphones…" and names a saved device "Loading microphone…".
    private func rebuildMicrophoneItems() {
        let available = recordingAvailability?.microphone ?? false
        microphoneMenu.isEnabled = available && !microphonesLoading
        let options = try? CaptureMenuPolicy.microphones(available: available,
            loading: microphonesLoading, selected: recordingState.microphoneDeviceID,
            devices: microphoneDevices)
        let entries = options?.entries ?? [CaptureMenuPolicy.MicrophoneEntry(id: nil,
            label: available ? "Off" : "Unavailable", enabled: true)]
        microphoneMenu.removeAllItems()
        microphoneIDs = entries.map(\.id)
        microphoneMenu.addItems(withTitles: entries.map(\.label))
        for (index, entry) in entries.enumerated() {
            microphoneMenu.item(at: index)?.isEnabled = entry.enabled
        }
        let selected = microphoneIDs.firstIndex(where: {
            $0 == recordingState.microphoneDeviceID
        }) ?? 0
        microphoneMenu.selectItem(at: selected)
    }
}

/// Takes the overlay's input; the selection frame is shape layers on its layer.
private final class UnifiedCaptureCanvas: NSView {
    weak var selector: UnifiedCaptureSelectionView?
    override var isFlipped: Bool { true }
    override func mouseDown(with event: NSEvent) { selector?.mouseDown(with: event) }
    override func mouseDragged(with event: NSEvent) { selector?.mouseDragged(with: event) }
    override func mouseUp(with event: NSEvent) { selector?.mouseUp(with: event) }
    override func mouseMoved(with event: NSEvent) { selector?.mouseMoved(with: event) }
    override func resetCursorRects() {
        guard let selector else { return }
        // Overlapping cursor rects resolve arbitrarily, so each area is cut
        // out of the ones below it: the capture menu (its own cursors), the
        // corner handles, the drawn region, then the target cursor.
        let menu = convert(selector.controls.frame, from: selector).intersection(bounds)
        var holes = menu.isEmpty ? [] : [menu]
        if selector.target == .region {
            CaptureCursors.addRegionRects(to: self, selection: selector.region,
                radius: selector.handleRadius, from: selector, holes: &holes)
        }
        let cursor: NSCursor = switch selector.target {
        case .region: .crosshair
        case .window: CaptureCursors.window
        case .display: .arrow
        }
        for rect in CaptureCursors.carve(bounds, minus: holes) { addCursorRect(rect, cursor: cursor) }
    }
}

/// Shipping capture cursors (`capture.css`): crosshair to draw a region, move
/// over a drawn one, diagonal resize on its corners, and
/// `--capture-action-cursor` over windows.
enum CaptureCursors {
    /// `--capture-action-cursor` (`base.css`): a 32 pt dark rounded tile with a
    /// white hairline and the capture glyph, hot spot at its centre.
    static let window: NSCursor = {
        let image = NSImage(size: NSSize(width: 32, height: 32), flipped: true) { _ in
            let tile = NSBezierPath(roundedRect: NSRect(x: 3, y: 3, width: 26, height: 26),
                                    xRadius: 8, yRadius: 8)
            NSColor(srgbRed: 0x10 / 255, green: 0x15 / 255, blue: 0x1d / 255, alpha: 1).setFill()
            tile.fill()
            tile.lineWidth = 1.5; NSColor.white.setStroke(); tile.stroke()
            NSColor(srgbRed: 0xf4 / 255, green: 0xf4 / 255, blue: 0xf2 / 255, alpha: 1).setFill()
            // The cursor draws the 24-unit glyph's 16-unit viewfinder at 14 pt
            // (x 9–23) with 1.8 pt strokes.
            ShippingIcons.stroke("capture", in: NSRect(x: 5.5, y: 5.5, width: 21, height: 21),
                                 width: 1.8 * 24 / 21)
            return true
        }
        return NSCursor(image: image, hotSpot: NSPoint(x: 16, y: 16))
    }()

    /// `nwse-resize` on the top-left/bottom-right handles, `nesw-resize` on
    /// the others, in `RegionSelection.corners` order.
    static func resize(corner: Int) -> NSCursor {
        guard #available(macOS 15.0, *) else { return .crosshair }
        let positions: [NSCursor.FrameResizePosition] = [.topLeft, .topRight, .bottomLeft, .bottomRight]
        return .frameResize(position: positions[corner], directions: .all)
    }

    /// Resize cursors on a drawn region's corner handles (the same radius a
    /// press resizes from) and move inside it, cut out of `holes`, which then
    /// gains both so the caller's crosshair goes around them.
    static func addRegionRects(to view: NSView, selection: RegionSelection, radius: CGFloat,
                               from source: NSView, holes: inout [NSRect]) {
        guard selection.capturable else { return }
        for (corner, point) in selection.corners.enumerated() {
            let center = view.convert(point, from: source)
            let handle = NSRect(x: center.x - radius, y: center.y - radius,
                                width: radius * 2, height: radius * 2).intersection(view.bounds)
            for rect in carve(handle, minus: holes) { view.addCursorRect(rect, cursor: resize(corner: corner)) }
            holes.append(handle)
        }
        let region = view.convert(selection.nsRect, from: source).intersection(view.bounds)
        for rect in carve(region, minus: holes) { view.addCursorRect(rect, cursor: .openHand) }
        holes.append(region)
    }

    /// `rect` minus every hole, as non-overlapping rectangles.
    static func carve(_ rect: NSRect, minus holes: [NSRect]) -> [NSRect] {
        guard rect.width > 0, rect.height > 0 else { return [] }
        guard let hole = holes.first(where: { $0.intersects(rect) }) else { return [rect] }
        let cut = hole.intersection(rect)
        return [
            NSRect(x: rect.minX, y: rect.minY, width: rect.width, height: cut.minY - rect.minY),
            NSRect(x: rect.minX, y: cut.maxY, width: rect.width, height: rect.maxY - cut.maxY),
            NSRect(x: rect.minX, y: cut.minY, width: cut.minX - rect.minX, height: cut.height),
            NSRect(x: cut.maxX, y: cut.minY, width: rect.maxX - cut.maxX, height: cut.height),
        ].flatMap { carve($0, minus: holes) }
    }
}

/// Shipping `.recording-display-icon`: a 68 × 50 glass tile holding the 34 pt
/// Full screen icon, above the display name.
final class DisplayIdentityIcon: NSView {
    private let tokens: Tokens
    override var isFlipped: Bool { true }

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: NSRect(x: 0, y: 0, width: 68, height: 50))
        wantsLayer = true
        layer?.backgroundColor = tokens.color("glass").cgColor
        layer?.borderColor = tokens.color("glass-border-strong").cgColor
        layer?.borderWidth = 1
        layer?.cornerRadius = tokens.number("r-xl")
        // `--glass-shadow`'s dominant 0 16px 44px layer.
        layer?.shadowColor = NSColor.black.cgColor; layer?.shadowOpacity = 0.44
        layer?.shadowRadius = 22; layer?.shadowOffset = NSSize(width: 0, height: -16)
        layer?.shadowPath = BoxShadowLayers.roundedPath(bounds, radius: tokens.number("r-xl"))
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func draw(_ dirtyRect: NSRect) {
        tokens.color("glass-text").setStroke()
        ShippingIcons.stroke("target-display",
            in: NSRect(x: (bounds.width - 34) / 2, y: (bounds.height - 34) / 2, width: 34, height: 34),
            width: 1.4)
    }
}

/// Shipping `.recording-window-target`: a "Select <window>" button over each
/// window, for keyboard and VoiceOver only. Pointer input falls through to the
/// selector, which hit-tests the z-ordered windows itself.
final class CaptureWindowTargetView: NSView {
    let index: Int
    private let tokens: Tokens
    private let radius: CGFloat
    var onFocus: (Int) -> Void = { _ in }
    var onSelect: (Int) -> Void = { _ in }

    init(index: Int, target: WindowSelectionTarget, tokens: Tokens) {
        self.index = index; self.tokens = tokens
        radius = min(target.cornerRadius, target.rect.width / 2, target.rect.height / 2)
        super.init(frame: target.rect)
        setAccessibilityElement(true); setAccessibilityRole(.button)
        setAccessibilityLabel("Select \(target.title.isEmpty ? "window" : target.title)")
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
    override func becomeFirstResponder() -> Bool {
        needsDisplay = true; onFocus(index); return true
    }
    override func resignFirstResponder() -> Bool { needsDisplay = true; return true }
    override func keyDown(with event: NSEvent) {
        if [36, 49, 76].contains(event.keyCode) { onSelect(index) } else { super.keyDown(with: event) }
    }
    override func accessibilityPerformPress() -> Bool { onSelect(index); return true }

    /// `:focus-visible`: the accent tint and an outer 2 pt accent ring.
    override func draw(_ dirtyRect: NSRect) {
        guard window?.firstResponder === self else { return }
        let hole = NSBezierPath(roundedRect: bounds, xRadius: radius, yRadius: radius)
        tokens.color("theme-accent").withAlphaComponent(0.14).setFill(); hole.fill()
        let ring = NSBezierPath(roundedRect: bounds.insetBy(dx: 1, dy: 1), xRadius: max(0, radius - 1),
                                yRadius: max(0, radius - 1))
        ring.lineWidth = 2; tokens.color("theme-accent").setStroke(); ring.stroke()
    }
}

final class UnifiedCaptureSelectionView: NSView {
    typealias HitTest = (CapturesSelectionPoint) -> Int64?

    private let tokens: Tokens
    private let autoStart: Bool
    private let targets: [WindowSelectionTarget]
    private let hitTest: HitTest
    private let canvas = UnifiedCaptureCanvas()
    private var marquee: MarqueeLayers!
    /// The window and Full screen targets' accent border, and the region's handles.
    private let border = CAShapeLayer()
    private let handles = (0..<4).map { _ in CAShapeLayer() }
    private let shade: CaptureShadeView
    private(set) var region: RegionSelection
    private(set) var selectedWindowIndex: Int64?
    private(set) var hoveredWindowIndex: Int64 = -1
    private(set) var target: UnifiedCaptureTarget = .region
    private(set) var mode: UnifiedCaptureMode = .screenshot
    private(set) var aspectIndex = 0
    let controls: CaptureControlsView
    private let selectionLabel = NSTextField(labelWithString: "")
    private(set) var windowTargetViews: [CaptureWindowTargetView] = []
    private let guidance: CaptureGuidanceChip
    private let identityIcon: DisplayIdentityIcon
    private let identityName = NSTextField(labelWithString: "")
    private let identityDetail = NSTextField(labelWithString: "")
    private let displayIdentity: CaptureDisplayIdentity?
    private let currentDisplayTitle: String
    private var regionGestureActive = false
    private var lastCanvasCursor: NSCursor?
    private var lastKeyViewTarget: UnifiedCaptureTarget?
    private var lastNoteRevision: Int?
    /// The bar's target opacity (`CaptureMenuPolicy.menuOpacity`).
    private(set) var controlsOpacity: CGFloat = 1
    /// Window mode pointer is over the desktop or shell chrome.
    private var hoveringDisplay = false
    var isGuidanceDucked: Bool { guidance.isDucked }
    var confirm: (WindowSelectionChoice) -> Void
    var cancel: () -> Void
    var changeDisplay: (Int) -> Void
    /// A note link: open Preferences at this setting key.
    var openPreference: (String) -> Void = { _ in }

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    init(frame: NSRect, image: CGImage?, targets: [WindowSelectionTarget], tokens: Tokens,
         autoStart: Bool, hitTest: @escaping HitTest, displayTitles: [String],
         selectedDisplay: Int, confirm: @escaping (WindowSelectionChoice) -> Void,
         cancel: @escaping () -> Void, changeDisplay: @escaping (Int) -> Void,
         recordingState: RecordingControlState = RecordingControlState(
            framesPerSecond: 60, maxResolution: "original", showCursor: true, highlightClicks: false,
            systemAudio: false, microphoneDeviceID: nil),
         recordingAvailability: RecordingControlAvailability? = nil,
         microphoneDevices: [NativeMicrophoneDevice] = [],
         microphonesLoaded: Bool = true,
         visibility: CaptureControlsVisibility = .excludedByDefault,
         displayIdentity: CaptureDisplayIdentity? = nil) {
        self.tokens = tokens; self.autoStart = autoStart; self.targets = targets
        self.hitTest = hitTest; self.confirm = confirm; self.cancel = cancel
        self.changeDisplay = changeDisplay; self.displayIdentity = displayIdentity
        guidance = CaptureGuidanceChip(tokens: tokens)
        shade = CaptureShadeView(frame: NSRect(origin: .zero, size: frame.size), tokens: tokens)
        identityIcon = DisplayIdentityIcon(tokens: tokens)
        currentDisplayTitle = displayTitles.indices.contains(selectedDisplay)
            ? displayTitles[selectedDisplay] : "Full screen"
        region = RegionSelection(bounds: CapturesSelectionBounds(width: frame.width, height: frame.height))
        let controlsWidth = min(frame.width - 32, 854)
        controls = CaptureControlsView(frame: NSRect(x: (frame.width - controlsWidth) / 2,
            y: frame.height - 112, width: controlsWidth, height: 86), tokens: tokens,
            autoStart: autoStart, displayTitles: displayTitles, selectedDisplay: selectedDisplay,
            recordingState: recordingState, recordingAvailability: recordingAvailability,
            microphoneDevices: microphoneDevices, microphonesLoaded: microphonesLoaded,
            visibility: visibility)
        super.init(frame: frame)
        // Shipping disables Window when the session lists no windows.
        if targets.isEmpty { controls.setWindowTargetUnavailable() }
        wantsLayer = true; layer?.backgroundColor = NSColor.clear.cgColor
        if let image {
            let background = NSImageView(frame: bounds)
            background.image = NSImage(cgImage: image, size: bounds.size)
            background.imageScaling = .scaleAxesIndependently
            background.setAccessibilityElement(false); addSubview(background)
        }
        shade.shape = { [weak self] in self?.shadeShape ?? CaptureShadeView.Shape(hole: nil, radius: 0, color: .clear) }
        shade.fadesOnReveal = { [weak self] in self?.target != .display }
        addSubview(shade)
        shade.fadeInOnReveal()
        canvas.frame = bounds; canvas.selector = self; canvas.setAccessibilityElement(false)
        addSubview(canvas)
        canvas.wantsLayer = true
        marquee = MarqueeLayers(in: canvas.layer!)
        for shape in [border] + handles {
            shape.actions = ["path": NSNull(), "fillColor": NSNull(), "strokeColor": NSNull(),
                "lineWidth": NSNull(), "bounds": NSNull(), "position": NSNull(), "hidden": NSNull()]
            canvas.layer?.addSublayer(shape)
        }
        addSubview(guidance)
        addSubview(identityIcon)
        // Shipping `recording-display-identity`: the icon tile, then shadowed text.
        for (label, size, weight, color) in [
            (identityName, tokens.number("text-2xl"), NSFont.Weight.semibold, "glass-text"),
            (identityDetail, tokens.number("text-md"), NSFont.Weight.regular, "glass-text-muted"),
        ] {
            label.alignment = .center
            label.font = .capturesMonoDigits(ofSize: size, weight: weight)
            label.textColor = tokens.color(color)
            let shadow = NSShadow()
            shadow.shadowColor = NSColor.black.withAlphaComponent(0.5)
            shadow.shadowOffset = NSSize(width: 0, height: -2); shadow.shadowBlurRadius = 12
            label.shadow = shadow
            addSubview(label)
        }
        selectionLabel.font = .capturesMonoDigits(ofSize: tokens.number("text-xs"), weight: .semibold)
        selectionLabel.textColor = tokens.color("glass-text")
        selectionLabel.alignment = .center; selectionLabel.wantsLayer = true
        selectionLabel.layer?.backgroundColor = tokens.color("glass-strong").cgColor
        selectionLabel.layer?.borderWidth = 1
        selectionLabel.layer?.borderColor = tokens.color("glass-border").cgColor
        selectionLabel.layer?.cornerRadius = tokens.number("h-xs") / 2
        addSubview(selectionLabel)
        controls.switchTarget = { [weak self] target in self?.setTarget(target) }
        controls.switchMode = { [weak self] mode in self?.setMode(mode) }
        controls.changeAspect = { [weak self] index in self?.setAspect(index) }
        controls.changeDisplay = { [weak self] index in
            guard let self, self.controls.inFlight == nil else { return }
            self.changeDisplay(index)
        }
        controls.openPreference = { [weak self] setting in self?.openPreference(setting) }
        controls.cursorOutside = { [weak self] point in self?.canvasCursor(at: point) }
        controls.frameChanged = { [weak self] in
            guard let self else { return }
            self.window?.invalidateCursorRects(for: self.canvas)
        }
        controls.stateChanged = { [weak self] in self?.update() }
        controls.confirm = { [weak self] in self?.confirmSelection() }
        controls.cancel = { [weak self] in self?.cancel() }
        // Like shipping's DOM, the window targets (front to back) precede the controls.
        for (index, target) in targets.enumerated() {
            let view = CaptureWindowTargetView(index: index, target: target, tokens: tokens)
            view.onFocus = { [weak self] index in self?.focusWindowTarget(index) }
            view.onSelect = { [weak self] index in self?.selectWindowTarget(index) }
            windowTargetViews.append(view); addSubview(view)
        }
        addSubview(controls)
        setAccessibilityRole(.group); setAccessibilityLabel("New Capture screenshot selector")
        update()
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    var isGuidanceVisible: Bool { !guidance.isHidden && !guidance.isSuppressed }
    var guidanceText: String { guidance.guidanceText }
    var guidanceFrame: NSRect { guidance.frame }
    var guidanceChip: CaptureGuidanceChip { guidance }
    var isDisplayIdentityVisible: Bool { !identityName.isHidden }
    /// The shipping `.recording-display-icon` tile, when Full screen shows it.
    var displayIdentityIconFrame: NSRect? { identityIcon.isHidden ? nil : identityIcon.frame }
    var displayIdentityNameFrame: NSRect { identityName.frame }
    var displayIdentityText: String { "\(identityName.stringValue) · \(identityDetail.stringValue)" }
    var controlsState: UnifiedCaptureControlsState {
        UnifiedCaptureControlsState(mode: mode, target: target, aspectIndex: aspectIndex)
    }

    var choice: WindowSelectionChoice? {
        switch target {
        case .region: return region.capturable && region.mode == nil ? .region(region.rect) : nil
        case .window:
            guard let index = selectedWindowIndex, index >= 0, index < Int64(targets.count) else { return nil }
            return .window(index: Int(index), id: targets[Int(index)].id)
        case .display: return .display
        }
    }

    func setTarget(_ target: UnifiedCaptureTarget) {
        self.target = target; controls.selectTarget(target, notify: false)
        hoveringDisplay = false
        // Refresh first: if the auto-started capture fails, the menu stays
        // open and its Retry primary must be enabled for Full screen.
        update()
        // Shipping auto-start applies to both Screenshot and Record.
        if target == .display && autoStart { confirmSelection() }
    }

    func setMode(_ mode: UnifiedCaptureMode) {
        self.mode = mode; controls.selectMode(mode, notify: false); update()
    }

    func setTargetFromShortcut(_ target: UnifiedCaptureTarget, mode: UnifiedCaptureMode = .screenshot) {
        setMode(mode)
        hoveredWindowIndex = -1; hoveringDisplay = false
        if target != .window { selectedWindowIndex = nil }
        self.target = target
        controls.selectTarget(target, notify: false)
        update()
    }

    func setAspect(_ index: Int) {
        guard RegionSelection.presets.indices.contains(index) else { return }
        aspectIndex = index
        region.setAspect(RegionSelection.presets[index].1)
        controls.selectAspect(index); update()
    }

    /// `armAutoStart` is false for the first restoration of a tray/shortcut
    /// request: like keyboard target changes, that never auto-starts. A display
    /// replacement re-arms Full screen auto-start, as shipping does.
    func restoreControls(_ state: UnifiedCaptureControlsState, armAutoStart: Bool = true) {
        setAspect(state.aspectIndex)
        setMode(state.mode)
        if armAutoStart {
            setTarget(state.target)
        } else {
            target = state.target; hoveringDisplay = false
            controls.selectTarget(state.target, notify: false)
            update()
        }
    }

    /// How near a corner a press resizes instead of moving or redrawing.
    var handleRadius: CGFloat { tokens.number("s-4") }

    func beginRegion(_ point: NSPoint, shift: Bool = false) {
        guard target == .region else { return }
        region.begin(point, handleRadius: handleRadius, shift: shift); update()
    }
    func dragRegion(_ point: NSPoint, shift: Bool = false) {
        guard target == .region else { return }
        region.update(point, shift: shift); update()
    }
    func endRegion() {
        guard target == .region, region.mode != nil else { return }
        let created = region.mode == 0
        region.end(); update()
        if autoStart && created { confirmSelection() }
    }

    @discardableResult func hoverWindow(_ point: NSPoint) -> Bool {
        guard target == .window, point.x.isFinite, point.y.isFinite,
              let index = hitTest(CapturesSelectionPoint(x: point.x, y: point.y)),
              index == -1 || (index >= 0 && index < Int64(targets.count)) else { return false }
        let overDisplay = index < 0
        if hoveredWindowIndex == index && hoveringDisplay == overDisplay { return true }
        hoveredWindowIndex = index; hoveringDisplay = overDisplay; update(); return true
    }

    func selectWindow(_ point: NSPoint) {
        guard hoverWindow(point) else { return }
        if hoveredWindowIndex < 0 {
            selectedWindowIndex = nil; setTarget(.display)
        } else {
            selectedWindowIndex = hoveredWindowIndex; update()
            if autoStart { confirmSelection() }
        }
    }

    /// A focused window target highlights like a hovered one.
    func focusWindowTarget(_ index: Int) {
        guard target == .window, targets.indices.contains(index) else { return }
        hoveredWindowIndex = Int64(index); hoveringDisplay = false; update()
    }

    /// Keyboard activation of a "Select <window>" target.
    func selectWindowTarget(_ index: Int) {
        guard target == .window, controls.inFlight == nil, targets.indices.contains(index) else { return }
        hoveredWindowIndex = Int64(index); hoveringDisplay = false
        selectedWindowIndex = Int64(index); update()
        if autoStart { confirmSelection() }
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        relinkKeyViews()
    }

    /// Explicit Tab order like shipping's DOM: the window targets, then the
    /// controls. The selector surface itself only starts the loop. Relinked on
    /// every update because the controls swap their views with the target.
    private func relinkKeyViews() {
        guard let window else { return }
        let chain = KeyViewLoop.install(windowTargetViews + [controls], window: window, initial: self)
        nextKeyView = chain.first
    }

    /// Shipping `start()` returns while a start or display switch is in flight.
    func confirmSelection() {
        guard controls.inFlight == nil, let choice else { return }
        confirm(choice)
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let point = convert(event.locationInWindow, from: nil)
        guard !controls.frame.contains(point) else {
            regionGestureActive = false
            return
        }
        switch target {
        case .region:
            regionGestureActive = true
            beginRegion(point, shift: event.modifierFlags.contains(.shift))
        case .window: selectWindow(point)
        case .display: if autoStart { confirmSelection() }
        }
    }
    override func mouseDragged(with event: NSEvent) {
        duckGuidance(at: convert(event.locationInWindow, from: nil))
        if target == .region && regionGestureActive {
            dragRegion(convert(event.locationInWindow, from: nil),
                shift: event.modifierFlags.contains(.shift))
        }
    }
    override func mouseUp(with event: NSEvent) {
        if target == .region && regionGestureActive {
            dragRegion(convert(event.locationInWindow, from: nil),
                shift: event.modifierFlags.contains(.shift)); endRegion()
        }
        regionGestureActive = false
    }
    override func mouseMoved(with event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        if target == .window { _ = hoverWindow(point) }
        duckGuidance(at: point)
        // Cursor rects alone miss the move off the menu after a panel drag,
        // which left the grab cursor stuck over the screen.
        if !controls.frame.contains(point) {
            let cursor = canvasCursor(at: point)
            if lastCanvasCursor !== cursor { lastCanvasCursor = cursor; cursor.set() }
        } else {
            lastCanvasCursor = nil
        }
    }

    /// The cursor `UnifiedCaptureCanvas.resetCursorRects` gives this point
    /// outside the menu.
    func canvasCursor(at point: NSPoint) -> NSCursor {
        if target == .region, region.capturable {
            for (corner, center) in region.corners.enumerated()
            where abs(point.x - center.x) <= handleRadius && abs(point.y - center.y) <= handleRadius {
                return CaptureCursors.resize(corner: corner)
            }
            if region.nsRect.contains(point) { return .openHand }
        }
        return switch target {
        case .region: .crosshair
        case .window: CaptureCursors.window
        case .display: .arrow
        }
    }

    /// Shipping guidance ducking: fade when the pointer nears the chip (28 pt),
    /// restore only once it leaves the wider 40 pt zone.
    func duckGuidance(at point: NSPoint) {
        guidance.duck(at: point)
    }
    override func flagsChanged(with event: NSEvent) {
        if target == .region {
            region.recompute(shift: event.modifierFlags.contains(.shift)); update()
        }
    }
    override func keyDown(with event: NSEvent) {
        if event.keyCode == 53 { cancel() }
        else if event.keyCode == 36 || event.keyCode == 76 { confirmSelection() }
        else { super.keyDown(with: event) }
    }
    func updatePointerLocation() {
        guard target == .window, let window else { return }
        let point = window.convertPoint(fromScreen: NSEvent.mouseLocation)
        _ = hoverWindow(convert(point, from: nil))
    }

    /// A region drag over the bar fades it out of the way (the guidance fade's
    /// 200 ms), so the screen under it stays visible.
    private func yieldControls() {
        let dragging = target == .region && region.mode != nil
        let opacity = CaptureMenuPolicy.menuOpacity(dragging: dragging,
            selection: target == .region ? region.nsRect : nil, bar: controls.frame)
        guard opacity != controlsOpacity else { return }
        controlsOpacity = opacity
        let fade = NativeMotion.transition("capture_guidance_fade", tokens: tokens)
        NSAnimationContext.runAnimationGroup { context in
            context.duration = fade.duration
            context.timingFunction = fade.timing
            controls.animator().alphaValue = opacity
        }
    }

    private func update() {
        controls.setCaptureEnabled(choice != nil)
        if lastKeyViewTarget != target || lastNoteRevision != controls.noteRevision {
            lastKeyViewTarget = target
            lastNoteRevision = controls.noteRevision
            for view in windowTargetViews { view.isHidden = target != .window }
            relinkKeyViews()
        }
        let label: String
        let rect: NSRect?
        var guidanceCopy: CaptureMenuPolicy.Guidance?
        switch target {
        case .region:
            guidanceCopy = CaptureMenuPolicy.guidance("region")
            label = region.capturable
                ? "\(Int(region.rect.width.rounded())) × \(Int(region.rect.height.rounded()))" : ""
            rect = region.capturable ? region.nsRect : nil
        case .window:
            let active = hoveredWindowIndex >= 0 ? hoveredWindowIndex : selectedWindowIndex ?? -1
            if active >= 0, active < Int64(targets.count) {
                label = targets[Int(active)].name; rect = targets[Int(active)].rect
            } else {
                label = ""; rect = nil
            }
            // Shipping: guidance stays until a window is selected; the desktop
            // and shell chrome switch it to the display copy.
            if selectedWindowIndex == nil {
                guidanceCopy = CaptureMenuPolicy.guidance(hoveringDisplay ? "display" : "window")
            }
        case .display:
            label = ""; rect = nil
        }
        // Shipping unmounts the chip once a window is selected (or on Full
        // screen); region guidance fades while a selection gesture is active.
        if let guidanceCopy {
            guidance.setCopy(title: guidanceCopy.title, hint: guidanceCopy.hint, in: bounds)
        }
        guidance.setPresent(guidanceCopy != nil)
        guidance.setSuppressed(target == .region && region.mode != nil)
        yieldControls()
        updateDisplayIdentity()
        if selectionLabel.stringValue != label {
            selectionLabel.stringValue = label
            selectionLabel.setAccessibilityLabel(label)
        }
        selectionLabel.isHidden = label.isEmpty
        if let rect {
            let width = min(max(80, selectionLabel.intrinsicContentSize.width + tokens.number("s-6")),
                bounds.width - tokens.number("s-8"))
            let height = tokens.number("h-xs")
            selectionLabel.frame = NSRect(x: min(max(tokens.number("s-4"), rect.midX - width / 2),
                bounds.width - width - tokens.number("s-4")),
                y: rect.minY >= height + tokens.number("s-3")
                    ? rect.minY - height - tokens.number("s-3") : rect.minY + tokens.number("s-3"),
                width: width, height: height)
        }
        updateSelectionLayers(); shade.update()
        if !(target == .region && region.mode != nil) {
            lastCanvasCursor = nil
            window?.invalidateCursorRects(for: canvas)
        }
    }

    /// Shipping Full screen identity: display name, then W × H and Record FPS.
    private func updateDisplayIdentity() {
        let visible = target == .display
        identityName.isHidden = !visible; identityDetail.isHidden = !visible
        identityIcon.isHidden = !visible
        guard visible else { return }
        let fallback = currentDisplayTitle.components(separatedBy: " · ")
        let identity = displayIdentity.flatMap {
            try? CaptureMenuPolicy.displayIdentity(name: $0.name, width: $0.width,
                height: $0.height,
                recordingFPS: mode == .record ? controls.recordingState.framesPerSecond : nil,
                displayID: $0.displayID,
                maxResolution: controls.recordingState.maxResolution)
        } ?? (name: fallback.first ?? currentDisplayTitle,
               detail: fallback.dropFirst().joined(separator: " · "))
        identityName.stringValue = identity.name; identityDetail.stringValue = identity.detail
        identityName.sizeToFit(); identityDetail.sizeToFit()
        let gap = tokens.number("s-4")
        let iconHeight = identityIcon.frame.height
        let height = iconHeight + gap + identityName.frame.height + gap + identityDetail.frame.height
        let top = (bounds.height / 2 - height * 0.6).rounded()
        let width = min(bounds.width - 32, max(280, identityName.frame.width, identityDetail.frame.width))
        identityIcon.frame.origin = NSPoint(x: ((bounds.width - identityIcon.frame.width) / 2).rounded(),
            y: top)
        identityName.frame = NSRect(x: (bounds.width - width) / 2, y: top + iconHeight + gap,
            width: width, height: identityName.frame.height)
        identityDetail.frame = NSRect(x: (bounds.width - width) / 2,
            y: identityName.frame.maxY + gap, width: width, height: identityDetail.frame.height)
        identityName.setAccessibilityLabel("\(identity.name), \(identity.detail)")
        identityDetail.setAccessibilityElement(false)
    }

    private var selectionShape: (rect: NSRect?, radius: CGFloat) {
        switch target {
        case .region: return (region.capturable ? region.nsRect : nil, 0)
        case .window:
            let active = hoveredWindowIndex >= 0 ? hoveredWindowIndex : selectedWindowIndex ?? -1
            guard active >= 0, active < Int64(targets.count) else { return (nil, 0) }
            return (targets[Int(active)].rect, targets[Int(active)].cornerRadius)
        case .display: return (bounds.insetBy(dx: 2, dy: 2), 0)
        }
    }

    private var shadeShape: CaptureShadeView.Shape {
        let (selectedRect, radius) = selectionShape
        // Full screen keeps a uniform veil across the whole display so the
        // white display identity card stays legible over bright windows.
        let hole = target == .display ? nil : selectedRect
        // Shipping `CaptureDim`: the window and display targets use the stronger shade.
        return CaptureShadeView.Shape(hole: hole, radius: radius,
            color: tokens.color(target == .window || target == .display ? "capture-shade-window" : "capture-shade"))
    }

    /// The reveal fade of the dim, for tests.
    var isShadeFading: Bool { shade.isFading }

    /// `.recording-selection-frame` for the region (2 pt corners, hairlines
    /// and four handles); a 1.5 pt accent border for a window or Full screen.
    private func updateSelectionLayers() {
        let (selectedRect, radius) = selectionShape
        let region = target == .region ? selectedRect : nil
        marquee.update(region, radius: 2, tokens: tokens, in: canvas.bounds)
        let corners = region == nil ? [] : self.region.corners
        for (index, handle) in handles.enumerated() {
            handle.frame = canvas.bounds
            handle.isHidden = index >= corners.count
            guard index < corners.count else { continue }
            let corner = corners[index]
            handle.path = CGPath(ellipseIn: CGRect(x: corner.x - 5, y: corner.y - 5, width: 10, height: 10),
                                 transform: nil)
            handle.fillColor = tokens.color("theme-accent").cgColor
            handle.lineWidth = tokens.number("s-1")
            handle.strokeColor = tokens.color("theme-accent-ink").cgColor
        }
        border.frame = canvas.bounds
        border.isHidden = selectedRect == nil || target == .region
        if let selectedRect, target != .region {
            let corner = max(0, min(radius, selectedRect.width / 2, selectedRect.height / 2))
            border.path = CGPath(roundedRect: selectedRect, cornerWidth: corner, cornerHeight: corner, transform: nil)
            border.fillColor = nil; border.lineWidth = 1.5
            border.strokeColor = tokens.color("theme-accent").cgColor
        }
    }
}

final class UnifiedCapturePanel: NSPanel {
    let selector: UnifiedCaptureSelectionView
    override var canBecomeKey: Bool { true }
    override func cancelOperation(_ sender: Any?) { selector.cancel() }

    init(screen: NSScreen, image: CGImage?, targets: [WindowSelectionTarget], tokens: Tokens,
         autoStart: Bool, hitTest: @escaping UnifiedCaptureSelectionView.HitTest,
         displayTitles: [String], selectedDisplay: Int,
         confirm: @escaping (WindowSelectionChoice) -> Void, cancel: @escaping () -> Void,
         changeDisplay: @escaping (Int) -> Void,
         recordingState: RecordingControlState = RecordingControlState(
            framesPerSecond: 60, maxResolution: "original", showCursor: true,
            highlightClicks: false, systemAudio: false, microphoneDeviceID: nil),
         recordingAvailability: RecordingControlAvailability? = nil,
         microphoneDevices: [NativeMicrophoneDevice] = [],
         microphonesLoaded: Bool = true,
         visibility: CaptureControlsVisibility = .excludedByDefault,
         displayIdentity: CaptureDisplayIdentity? = nil) {
        selector = UnifiedCaptureSelectionView(frame: NSRect(origin: .zero, size: screen.frame.size),
            image: image, targets: targets, tokens: tokens, autoStart: autoStart,
            hitTest: hitTest, displayTitles: displayTitles, selectedDisplay: selectedDisplay,
            confirm: confirm, cancel: cancel, changeDisplay: changeDisplay,
            recordingState: recordingState, recordingAvailability: recordingAvailability,
            microphoneDevices: microphoneDevices, microphonesLoaded: microphonesLoaded,
            visibility: visibility,
            displayIdentity: displayIdentity)
        // Nonactivating, like `RegionSelectionPanel`.
        super.init(contentRect: screen.frame, styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered, defer: false)
        title = "Captures Capture Controls"
        isReleasedWhenClosed = false; isOpaque = false; backgroundColor = .clear; hasShadow = false
        hidesOnDeactivate = false
        colorSpace = .sRGB
        level = .screenSaver; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        sharingType = .none; acceptsMouseMovedEvents = true; contentView = selector
        makeFirstResponder(selector)
    }
}
