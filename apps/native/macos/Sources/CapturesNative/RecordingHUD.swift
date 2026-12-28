import AppKit
import CCapturesSettings

enum RecordingHUDColorToken: String, CaseIterable {
    case glassStrong = "glass-strong"
    case glassBorder = "glass-border"
    case glassActive = "glass-active"
    case glassText = "glass-text"
    case glassTextSubtle = "glass-text-subtle"
    case themeAccent = "theme-accent"
    case themeSignal = "theme-signal"
    case themeSignalSurface = "theme-signal-surface"
    case themeSignalText = "theme-signal-text"
    case info = "info"
}

/// The shared shipping HUD policy (`captures_recording_hud_request_v1`): control
/// states and copy, status label/dot, the inline error line and tooltip placement.
enum RecordingHUDPolicy {
    struct Control: Equatable {
        let id: String
        let label: String
        let tooltip: String
        let enabled: Bool
        let selected: Bool
        let tooltipRightAligned: Bool
    }

    struct View: Equatable {
        let statusLabel: String
        let dotToken: String
        let dotHalo: Bool
        let pulsing: Bool
        let timerRunning: Bool
        let showMeter: Bool
        let restartConfirms: Bool
        let controls: [String: Control]
    }

    static func request(_ object: [String: Any]) -> [String: Any]? {
        guard let data = try? SafeJSON.data(withJSONObject: object) else { return nil }
        let pointer = String(decoding: data, as: UTF8.self).withCString {
            captures_recording_hud_request_v1($0)
        }
        guard let pointer else { return nil }
        defer { captures_settings_free_v1(pointer) }
        guard let response = try? JSONSerialization.jsonObject(
                with: Data(bytes: pointer, count: strlen(pointer))) as? [String: Any],
              response["ok"] as? Bool == true else { return nil }
        return response["result"] as? [String: Any]
    }

    static func present(state: String, busy: Bool, hasMicrophone: Bool, microphoneMuted: Bool,
                        hideAvailable: Bool = true) -> View? {
        guard let result = request([
            "operation": "present", "state": state, "busy": busy,
            "has_microphone": hasMicrophone, "microphone_muted": microphoneMuted,
            "hide_available": hideAvailable,
        ]), let controls = result["controls"] as? [[String: Any]] else { return nil }
        var byID: [String: Control] = [:]
        for control in controls {
            guard let id = control["control"] as? String else { return nil }
            byID[id] = Control(id: id, label: control.string("label"),
                tooltip: control.string("tooltip"),
                enabled: control["enabled"] as? Bool == true,
                selected: control["selected"] as? Bool == true,
                tooltipRightAligned: control["tooltip_right_aligned"] as? Bool == true)
        }
        return View(statusLabel: result.string("status_label"),
            dotToken: result.string("dot_token", "theme-signal"),
            dotHalo: result["dot_halo"] as? Bool != false,
            pulsing: result["pulsing"] as? Bool == true,
            timerRunning: result["timer_running"] as? Bool == true,
            showMeter: result["show_meter"] as? Bool == true,
            restartConfirms: result["restart_confirms"] as? Bool != false,
            controls: byID)
    }

    /// Apply one error-line event; returns the new state and the text to show.
    static func errorLine(_ line: [String: Any], event: [String: Any],
                          sessionError: String?) -> (line: [String: Any], text: String?) {
        var object: [String: Any] = ["operation": "error_line", "line": line, "event": event]
        if let sessionError { object["session_error"] = sessionError }
        guard let result = request(object), let next = result["line"] as? [String: Any] else {
            return (line, nil)
        }
        return (next, result["text"] as? String)
    }

    /// Shipping `RecordingControlsHiddenNotice` copy (the sentence runs
    /// `beforeKeys`, one key chip per `keys` entry, then `afterKeys`) and card size.
    struct HiddenNotice: Equatable {
        let title: String
        let beforeKeys: String
        let keys: [String]
        let afterKeys: String
        let detail: String
        let size: NSSize
    }

    static func hiddenNotice(shortcut: String) -> HiddenNotice {
        let result = request(["operation": "hidden_notice", "shortcut": shortcut, "platform": "macos"])
        let title = result?.string("title", "Recording controls hidden") ?? "Recording controls hidden"
        let before = result?.string("before_keys", "Open Captures from the menu bar, or press")
            ?? "Open Captures from the menu bar, or press"
        let keys = result?["keys"] as? [String] ?? []
        let after = result?.string("after_keys", "to bring them back.") ?? "to bring them back."
        let width = (result?["width"] as? NSNumber)?.doubleValue ?? 418
        let height = (result?["height"] as? NSNumber)?.doubleValue ?? 74
        let detail = result?["detail"] as? String ?? ([before] + keys + [after]).joined(separator: " ")
        return HiddenNotice(title: title, beforeKeys: before, keys: keys, afterKeys: after,
            detail: detail, size: NSSize(width: width, height: height))
    }

    /// Flipped HUD coordinates in and out.
    static func tooltipFrame(anchor: NSRect, textSize: NSSize, rightAligned: Bool,
                             progress: Double, bounds: NSRect) -> NSRect? {
        func rect(_ value: NSRect) -> [String: Double] {
            ["x": Double(value.minX), "y": Double(value.minY),
             "width": Double(value.width), "height": Double(value.height)]
        }
        guard let result = request([
            "operation": "tooltip_frame", "anchor": rect(anchor),
            "text_width": Double(textSize.width), "text_height": Double(textSize.height),
            "right_aligned": rightAligned, "progress": progress, "bounds": rect(bounds),
        ]), let x = result["x"] as? Double, let y = result["y"] as? Double,
              let width = result["width"] as? Double, let height = result["height"] as? Double
        else { return nil }
        return NSRect(x: x, y: y, width: width, height: height)
    }
}

/// Shipping `.recording-tooltip > [role="tooltip"]`: a fixed-glass pill with an
/// xs medium label. It never takes the mouse.
final class RecordingHUDTooltipView: GlassTooltipView {
    init(tokens: Tokens) { super.init(tokens: tokens, style: .recordingHUD) }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
}

final class RecordingHUDView: NSView {
    private let tokens: Tokens
    /// Where the controls can be kept out of captures (macOS), the notice
    /// links to that Preferences row instead of pointing at Hide controls.
    private let canExcludeControls: Bool
    private(set) var noticeLink: CaptureNoteLink?
    private(set) var controlsExcluded: Bool
    private let statusDot = NSView()
    private let timerLabel = NSTextField(labelWithString: "0:00")
    private let statusLabel = NSTextField(labelWithString: "")
    private let noticeLabel = NSTextField(labelWithString: "These controls won’t show in recordings")
    /// Shipping `.recording-hud-error`: one signal line below the controls.
    private let errorLabel = NSTextField(labelWithString: "")
    let tooltipView: RecordingHUDTooltipView
    private let stopButton: CaptureButton
    private let pauseButton: CaptureButton
    private let restartButton: CaptureButton
    private let screenshotButton: CaptureButton
    private let microphoneButton: CaptureButton
    private let trashButton: CaptureButton
    private let hideButton: CaptureButton
    private let meterTrack = NSView()
    private let meterFill = NSView()
    private let meterLabel = NSTextField(labelWithString: "OFF")
    /// The visible glass card; the view itself stays clear.
    let card = NSView()
    private var meterLevel = 0.0
    private var lifecycleButtons: [CaptureButton] = []
    private var controlIDs: [ObjectIdentifier: String] = [:]
    private var tooltips: [ObjectIdentifier: (text: String, rightAligned: Bool)] = [:]
    private weak var tooltipOwner: CaptureButton?
    private var lifecycleActionsEnabled = true
    private var elapsedMilliseconds: UInt64 = 0
    private var resumedAt: Date?
    private var timer: Timer?
    private var timerSuspended = false
    private var errorState: [String: Any] = [:]
    private var sessionError: String?
    private var lastControlsKey: (state: String, busy: Bool, hasMicrophone: Bool, microphoneMuted: Bool)?
    private var microphoneConfigured = false
    private var lastWarning: String??
    private var lastMeterText: String?
    private var lastMeterValue: String?
    /// "recording", "paused", "finalizing" or "failed" (shared RecordingState names).
    private(set) var state = "recording"
    private(set) var paused = false
    private(set) var microphoneMuted = false
    private(set) var microphoneAvailable = false
    private(set) var policy: RecordingHUDPolicy.View?
    private(set) var errorText: String?
    var pauseOrResume: () -> Void = {}
    var toggleMicrophone: () -> Void = {}
    var restart: () -> Void = {}
    var screenshot: () -> Void = {}
    var stop: () -> Void = {}
    var discard: () -> Void = {}
    var hide: () -> Void = {}
    /// Opens Preferences at a setting (the notice's link).
    var openPreference: (String) -> Void = { _ in }

    override var isFlipped: Bool { true }

    /// A failed take retries at once; a running take asks first (shared policy).
    var restartConfirms: Bool { policy?.restartConfirms ?? true }
    /// The styled tooltip currently shown, for tests and accessibility checks.
    var visibleTooltip: String? { tooltipView.isHidden ? nil : tooltipView.text }

    init(frame: NSRect, tokens: Tokens, excludedFromCapture: Bool = true,
         canExcludeControls: Bool = false) {
        self.tokens = tokens
        self.canExcludeControls = canExcludeControls
        controlsExcluded = excludedFromCapture
        func button(_ icon: CaptureButtonIcon, x: CGFloat) -> CaptureButton {
            let button = CaptureButton("", frame: NSRect(x: x, y: 30, width: 34, height: 34),
                tokens: tokens, glass: true) {}
            button.icon = icon
            button.circular = true
            return button
        }
        // Shipping `.recording-hud-actions`: 34 pt buttons (Stop 36) at a
        // 4 pt gap, right-aligned 15 pt inside the 418 pt card, with the
        // 34 × 4 level meter between Screenshot and Microphone.
        stopButton = button(.stopSquare, x: 101)
        stopButton.frame.size.width = 36
        pauseButton = button(.shipping("pause"), x: 141)
        restartButton = button(.shipping("restart"), x: 179)
        screenshotButton = button(.shipping("capture"), x: 217)
        microphoneButton = button(.shipping("microphone"), x: 301)
        trashButton = button(.shipping("trash"), x: 339)
        hideButton = button(.shipping("hide-controls"), x: 381)
        tooltipView = RecordingHUDTooltipView(tokens: tokens)
        super.init(frame: frame)
        // Shipping `.recording-hud`: a 418 × 70 capsule 6 pt inside the 430 × 102
        // window (r-3xl, 6/8/8 padding); the rest of the window stays clear
        // for tooltips and the error line.
        wantsLayer = true
        card.frame = NSRect(x: 6, y: 6, width: frame.width - 12, height: 70)
        card.wantsLayer = true
        card.layer?.backgroundColor = tokens.color(RecordingHUDColorToken.glassStrong.rawValue).cgColor
        card.layer?.cornerRadius = tokens.number("r-3xl")
        card.layer?.borderWidth = 1
        card.layer?.borderColor = tokens.color(RecordingHUDColorToken.glassBorder.rawValue).cgColor
        card.layer?.shadowColor = NSColor.black.cgColor; card.layer?.shadowOpacity = 0.44
        card.layer?.shadowRadius = 8; card.layer?.shadowOffset = NSSize(width: 0, height: -3)
        card.layer?.shadowPath = BoxShadowLayers.roundedPath(card.bounds, radius: tokens.number("r-3xl"))
        card.setAccessibilityElement(false)
        addSubview(card)
        setAccessibilityRole(.group); setAccessibilityLabel("Recording controls")

        noticeLabel.frame = NSRect(x: 15, y: 12, width: frame.width - 30, height: 14)
        noticeLabel.alignment = .center
        noticeLabel.font = .capturesUI(ofSize: tokens.number("text-2xs"), weight: .medium)
        noticeLabel.textColor = tokens.color(RecordingHUDColorToken.glassTextSubtle.rawValue)
        noticeLabel.lineBreakMode = .byTruncatingTail
        addSubview(noticeLabel)
        setControlsExcluded(excludedFromCapture)

        statusDot.frame = NSRect(x: 15, y: 42, width: 10, height: 10)
        statusDot.wantsLayer = true; statusDot.layer?.cornerRadius = 5
        // Shipping `box-shadow: 0 0 0 4px rgba(signal, 0.16)` halo.
        statusDot.layer?.borderWidth = 0; statusDot.layer?.masksToBounds = false
        statusDot.layer?.shadowOpacity = 1; statusDot.layer?.shadowRadius = 0
        statusDot.layer?.shadowOffset = .zero
        statusDot.layer?.shadowPath = CGPath(ellipseIn: CGRect(x: -4, y: -4, width: 18, height: 18),
                                             transform: nil)
        addSubview(statusDot)
        // Shipping `.recording-hud-status strong`: `--text-lg` (15 px) semibold.
        timerLabel.frame = NSRect(x: 32, y: 31, width: 68, height: 20)
        timerLabel.font = .capturesMonoDigits(ofSize: 15, weight: .semibold)
        timerLabel.textColor = tokens.color(RecordingHUDColorToken.glassText.rawValue); addSubview(timerLabel)
        statusLabel.frame = NSRect(x: 32, y: 49, width: 68, height: 14)
        statusLabel.font = .capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold)
        statusLabel.textColor = tokens.color(RecordingHUDColorToken.glassTextSubtle.rawValue)
        addSubview(statusLabel)

        stopButton.signal = true
        stopButton.actionBlock = { [weak self] in self?.stop() }
        pauseButton.actionBlock = { [weak self] in self?.pauseOrResume() }
        restartButton.actionBlock = { [weak self] in self?.restart() }
        screenshotButton.actionBlock = { [weak self] in self?.screenshot() }
        microphoneButton.actionBlock = { [weak self] in self?.toggleMicrophone() }
        trashButton.actionBlock = { [weak self] in self?.discard() }
        hideButton.actionBlock = { [weak self] in self?.hide() }
        for (button, id) in [(stopButton, "stop"), (pauseButton, "pause_resume"),
                             (restartButton, "restart"), (screenshotButton, "screenshot"),
                             (microphoneButton, "microphone"), (trashButton, "delete"),
                             (hideButton, "hide")] {
            controlIDs[ObjectIdentifier(button)] = id
            button.highlightChanged = { [weak self] button, highlighted in
                self?.setTooltip(for: button, visible: highlighted)
            }
            addSubview(button)
        }
        // Shipping `.recording-microphone-level`: an inline 34 × 4 pill,
        // rgba(0,0,0,.4) track with a `--positive` fill and no text label.
        meterTrack.frame = NSRect(x: 259, y: 45, width: 34, height: 4)
        meterTrack.wantsLayer = true
        meterTrack.layer?.backgroundColor = NSColor.black.withAlphaComponent(0.4).cgColor
        meterTrack.layer?.cornerRadius = 2
        meterFill.frame = NSRect(x: 0, y: 0, width: 0, height: 4)
        meterFill.wantsLayer = true
        meterFill.layer?.backgroundColor = tokens.color("positive").cgColor
        meterFill.layer?.cornerRadius = 2
        meterFill.setAccessibilityElement(false)
        meterTrack.addSubview(meterFill); addSubview(meterTrack)
        meterLabel.frame = NSRect(x: 262, y: 39, width: 42, height: 16)
        meterLabel.alignment = .center
        meterLabel.font = .capturesUI(ofSize: 9, weight: .medium)
        meterLabel.textColor = tokens.color(RecordingHUDColorToken.glassTextSubtle.rawValue)
        meterLabel.setAccessibilityElement(false)
        meterTrack.setAccessibilityElement(true)
        meterTrack.setAccessibilityRole(.progressIndicator)
        meterTrack.setAccessibilityLabel("Microphone level")
        lifecycleButtons = [stopButton, pauseButton, restartButton, screenshotButton,
                            microphoneButton, trashButton, hideButton]
        // The controls never take keyboard focus (the panel never becomes key).
        // Refusing first responder also keeps VoiceOver's cursor where it is:
        // otherwise its focus attempt resets the cursor to the window.
        for case let button as CaptureButton in subviews { button.hudControl = true; button.refusesFirstResponder = true }

        // Shipping `.recording-hud-error`: 2xs signal text, one line, ellipsis.
        errorLabel.frame = NSRect(x: 16, y: 79, width: 398, height: 15)
        errorLabel.alignment = .center
        errorLabel.font = .capturesUI(ofSize: tokens.number("text-2xs"), weight: .medium)
        errorLabel.textColor = tokens.color(RecordingHUDColorToken.themeSignalText.rawValue)
        errorLabel.lineBreakMode = .byTruncatingTail
        errorLabel.maximumNumberOfLines = 1
        errorLabel.isHidden = true
        errorLabel.setAccessibilityRole(.staticText)
        addSubview(errorLabel)
        addSubview(tooltipView)
        setPaused(false, elapsedMilliseconds: 0)
        setMicrophone(muted: false, available: false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// Shipping `recording-pulse`: 1.6 s, opacity 0.6 and scale 0.84 at the midpoint.
    private func setDotPulsing(_ pulsing: Bool) {
        guard let layer = statusDot.layer else { return }
        let wanted = pulsing && !NSWorkspace.shared.accessibilityDisplayShouldReduceMotion
        // Status polls refresh the HUD every second; keep a running pulse in phase.
        guard wanted != (layer.animation(forKey: "recording-pulse") != nil) else { return }
        layer.removeAnimation(forKey: "recording-pulse")
        guard wanted else { return }
        let opacity = CAKeyframeAnimation(keyPath: "opacity")
        opacity.values = [1, 0.6, 1]
        let scale = CAKeyframeAnimation(keyPath: "transform.scale")
        scale.values = [1, 0.84, 1]
        let group = CAAnimationGroup()
        group.animations = [opacity, scale]
        group.duration = 1.6; group.repeatCount = .infinity
        group.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
        layer.add(group, forKey: "recording-pulse")
    }

    var dotPulsing: Bool { statusDot.layer?.animation(forKey: "recording-pulse") != nil }

    func setPaused(_ paused: Bool, elapsedMilliseconds: UInt64) {
        setState(paused ? "paused" : "recording", elapsedMilliseconds: elapsedMilliseconds)
    }

    /// Shipping keeps the HUD up as "Saving…" with a frozen timer while finalizing.
    func setSaving() {
        let running = resumedAt.map { UInt64(max(0, Date().timeIntervalSince($0)) * 1_000) } ?? 0
        setState("finalizing", elapsedMilliseconds: elapsedMilliseconds + running)
    }

    /// The engine could not start the take: Retry recording and Delete remain.
    func setFailed(error: String, sessionError: String?, elapsedMilliseconds: UInt64) {
        self.sessionError = sessionError
        lastWarning = nil
        setState("failed", elapsedMilliseconds: elapsedMilliseconds)
        applyError(["event": "action_failed", "message": error])
    }

    private func setState(_ state: String, elapsedMilliseconds: UInt64) {
        let paused = state == "paused"
        let changed = self.paused != paused || self.state != state
        if state != "failed" { sessionError = nil }
        self.state = state; self.paused = paused
        // Reset the meter after the new state is stored so its label reads it.
        if changed { setMicrophoneLevel(0) }
        self.elapsedMilliseconds = elapsedMilliseconds
        refreshControls()
        let running = policy?.timerRunning ?? (state == "recording")
        resumedAt = running ? Date() : nil
        pauseButton.icon = .shipping(paused ? "resume" : "pause")
        updateTimer()
        syncTimer()
        if changed || state == "failed" { applyError(nil) }
    }

    func setTimerSuspended(_ suspended: Bool) {
        guard timerSuspended != suspended else { return }
        timerSuspended = suspended
        if !suspended { updateTimer() }
        syncTimer()
    }

    private func syncTimer() {
        let running = (policy?.timerRunning ?? (state == "recording")) && !timerSuspended
        if running {
            if timer == nil {
                let timer = Timer(timeInterval: 0.25, repeats: true) { [weak self] _ in self?.updateTimer() }
                timer.tolerance = 0.05
                self.timer = timer; RunLoop.main.add(timer, forMode: .common)
            }
        } else {
            timer?.invalidate(); timer = nil
        }
    }

    /// Re-evaluate every control from the shared shipping policy.
    private func refreshControls() {
        let key = (state: state, busy: !lifecycleActionsEnabled,
                   hasMicrophone: microphoneAvailable, microphoneMuted: microphoneMuted)
        if let last = lastControlsKey,
           last.state == key.state, last.busy == key.busy,
           last.hasMicrophone == key.hasMicrophone, last.microphoneMuted == key.microphoneMuted {
            return
        }
        guard let view = RecordingHUDPolicy.present(state: state, busy: !lifecycleActionsEnabled,
            hasMicrophone: microphoneAvailable, microphoneMuted: microphoneMuted) else { return }
        lastControlsKey = key
        policy = view
        // Shipping CSS uppercases the status label; assistive tech reads its copy.
        statusLabel.stringValue = view.statusLabel.uppercased()
        statusLabel.setAccessibilityLabel(view.statusLabel)
        let dot = tokens.color(view.dotToken)
        statusDot.layer?.backgroundColor = dot.cgColor
        statusDot.layer?.shadowColor = view.dotHalo ? dot.withAlphaComponent(0.16).cgColor : nil
        setDotPulsing(view.pulsing)
        for button in lifecycleButtons {
            guard let id = controlIDs[ObjectIdentifier(button)], let control = view.controls[id] else {
                continue
            }
            button.isEnabled = control.enabled
            button.selected = control.selected
            button.setAccessibilityLabel(control.label)
            // The styled tooltip replaces the delayed system tooltip.
            button.toolTip = nil
            tooltips[ObjectIdentifier(button)] = (control.tooltip, control.tooltipRightAligned)
            button.needsDisplay = true
        }
        microphoneButton.setAccessibilityValue(microphoneMuted ? 1 : 0)
        if let owner = tooltipOwner { setTooltip(for: owner, visible: true, animated: false) }
    }

    /// Shipping shows the tooltip under a hovered or focused button, disabled ones
    /// included, with no delay; it fades and slides 3 pt over `--dur-1`.
    private func setTooltip(for button: CaptureButton, visible: Bool, animated: Bool = true) {
        // Offscreen (tests, hidden panels) there is nothing to animate.
        let spec = NativeMotion.transition("tooltip", tokens: tokens)
        let duration = animated && window?.isVisible == true
            ? spec.duration : 0
        guard visible, let tooltip = tooltips[ObjectIdentifier(button)] else {
            guard tooltipOwner === button else { return }
            tooltipOwner = nil
            tooltipView.dismiss(duration: duration, timing: spec.timing) { [weak self] in
                self?.tooltipOwner == nil
            }
            return
        }
        tooltipOwner = button
        let textSize = tooltipView.textSize(for: tooltip.text)
        guard let hidden = RecordingHUDPolicy.tooltipFrame(anchor: button.frame, textSize: textSize,
                  rightAligned: tooltip.rightAligned, progress: 0, bounds: bounds),
              let shown = RecordingHUDPolicy.tooltipFrame(anchor: button.frame, textSize: textSize,
                  rightAligned: tooltip.rightAligned, progress: 1, bounds: bounds) else { return }
        tooltipView.present(text: tooltip.text, frame: shown, nudgeY: hidden.minY - shown.minY,
                            duration: duration, timing: spec.timing, wasHidden: tooltipView.isHidden)
    }

    /// Engine warnings (microphone or desktop audio) appear on the inline error
    /// line once per change, like shipping's `recording-warning` event.
    func setWarning(_ warning: String?) {
        guard lastWarning != .some(warning) else { return }
        lastWarning = .some(warning)
        let value: Any = warning.map { $0 as Any } ?? NSNull()
        applyError(["event": "warning", "warning": value])
    }

    /// A HUD action failed; shipping shows it on the inline error line.
    func showActionError(_ message: String) {
        lastWarning = nil
        applyError(["event": "action_failed", "message": message])
    }

    /// Shipping clears the error line whenever a HUD action starts.
    func actionStarted() {
        lastWarning = nil
        applyError(["event": "action_started"])
    }

    /// A new take starts with no error line.
    func resetErrors() {
        sessionError = nil
        lastWarning = nil
        applyError(["event": "session_changed"])
    }

    private func applyError(_ event: [String: Any]?) {
        if let event {
            let result = RecordingHUDPolicy.errorLine(errorState, event: event,
                sessionError: sessionError)
            errorState = result.line
            errorText = result.text
        } else {
            errorText = (errorState["message"] as? String) ?? sessionError.flatMap { error in
                RecordingHUDPolicy.request(["operation": "error_message", "message": error])?
                    .string("message")
            }
        }
        errorLabel.stringValue = errorText ?? ""
        errorLabel.setAccessibilityLabel(errorText)
        errorLabel.isHidden = errorText == nil
        // The card grows to hold the error line, as shipping's does.
        card.frame.size.height = errorText == nil ? 70 : errorLabel.frame.maxY + 6 - card.frame.minY
        card.layer?.shadowPath = BoxShadowLayers.roundedPath(card.bounds, radius: tokens.number("r-3xl"))
    }

    /// Shipping `.recording-hud-privacy`. Where the controls can be kept out
    /// of captures, the sentence links to "Include recording controls in
    /// captures" like the capture bar's note; elsewhere it is plain text that
    /// points at Hide controls.
    func setControlsExcluded(_ excluded: Bool) {
        controlsExcluded = excluded
        noticeLink?.removeFromSuperview(); noticeLink = nil
        guard canExcludeControls else {
            noticeLabel.isHidden = false
            showNotice(excluded ? "These controls won’t show in recordings"
                : "These controls will show in recordings · Use Hide controls to keep them out")
            return
        }
        noticeLabel.isHidden = true
        let setting = "include_recording_controls_in_captures"
        let link = CaptureNoteLink(parts: [("These controls ", false),
            (excluded ? "won’t" : "will", true), (" show in recordings", false)],
            setting: setting, tokens: tokens, fontToken: "text-2xs")
        // Like the other controls it never takes focus from the recorded app.
        link.refusesFirstResponder = true
        link.actionBlock = { [weak self] in self?.openPreference(setting) }
        link.frame.origin = NSPoint(x: ((bounds.width - link.frame.width) / 2).rounded(),
            y: (noticeLabel.frame.midY - link.frame.height / 2).rounded())
        // Below the tooltip, which is added last.
        if tooltipView.superview === self {
            addSubview(link, positioned: .below, relativeTo: tooltipView)
        } else {
            addSubview(link)
        }
        noticeLink = link
    }

    /// Subtle 2xs text with **will**/**won’t** in bold glass text.
    private func showNotice(_ text: String) {
        let size = tokens.number("text-2xs")
        let paragraph = NSMutableParagraphStyle()
        paragraph.alignment = .center; paragraph.lineBreakMode = .byTruncatingTail
        let attributed = NSMutableAttributedString(string: text, attributes: [
            .font: NSFont.capturesUI(ofSize: size, weight: .medium),
            .foregroundColor: tokens.color(RecordingHUDColorToken.glassTextSubtle.rawValue),
            .paragraphStyle: paragraph,
        ])
        if let range = ["won’t", "will"].lazy
            .map({ (text as NSString).range(of: " \($0) ") })
            .first(where: { $0.location != NSNotFound }) {
            attributed.addAttributes([
                .font: NSFont.capturesUI(ofSize: size, weight: .bold),
                .foregroundColor: tokens.color(RecordingHUDColorToken.glassText.rawValue),
            ], range: NSRange(location: range.location + 1, length: range.length - 2))
        }
        noticeLabel.attributedStringValue = attributed
        noticeLabel.setAccessibilityLabel(text)
    }

    func setMicrophone(muted: Bool, available: Bool) {
        if microphoneConfigured, microphoneMuted == muted, microphoneAvailable == available { return }
        microphoneConfigured = true
        if microphoneMuted != muted || microphoneAvailable != available { setMicrophoneLevel(0) }
        microphoneMuted = muted
        microphoneAvailable = available
        microphoneButton.icon = .shipping(muted ? "microphone-muted" : "microphone")
        // Shipping hides the level meter entirely without a selected microphone.
        meterTrack.isHidden = !available; meterLabel.isHidden = !available
        layoutControls()
        refreshControls()
        updateMeterLabel()
    }

    /// Position the action buttons right-to-left from `hideButton`, collapsing
    /// the microphone level meter's slot when no microphone is selected so no
    /// empty gap remains between Screenshot and Microphone.
    private func layoutControls() {
        hideButton.frame.origin.x = 381
        trashButton.frame.origin.x = 339
        microphoneButton.frame.origin.x = 301
        let screenshotX: CGFloat
        if microphoneAvailable {
            meterTrack.frame.origin.x = 259
            meterLabel.frame.origin.x = 262
            screenshotX = 217
        } else {
            screenshotX = 263
        }
        screenshotButton.frame.origin.x = screenshotX
        restartButton.frame.origin.x = screenshotX - 38
        pauseButton.frame.origin.x = screenshotX - 76
        stopButton.frame.origin.x = screenshotX - 116
    }

    func setMicrophoneLevel(_ peak: Double) {
        let level = state == "recording" && !microphoneMuted && microphoneAvailable
            && lifecycleActionsEnabled
            ? min(1, max(0, peak.isFinite ? peak : 0)) : 0
        meterLevel = level
        meterFill.frame.size.width = meterTrack.bounds.width * level
        updateMeterLabel()
    }

    private func updateMeterLabel() {
        let state = !microphoneAvailable ? "off" : paused ? "paused"
            : microphoneMuted ? "muted"
            : !lifecycleActionsEnabled || self.state != "recording" ? "busy" : "recording"
        let text = state == "recording" ? "\(Int((meterLevel * 100).rounded()))%" : state.uppercased()
        if lastMeterText != text {
            lastMeterText = text
            meterLabel.stringValue = text
        }
        let value = "\(Int((meterLevel * 100).rounded()))%, \(state)"
        if lastMeterValue != value {
            lastMeterValue = value
            meterTrack.setAccessibilityValue(value)
            meterTrack.toolTip = "Microphone level: \(value)"
        }
    }

    func setLifecycleActionsEnabled(_ enabled: Bool) {
        if policy != nil, lifecycleActionsEnabled == enabled { return }
        lifecycleActionsEnabled = enabled
        if !enabled { setMicrophoneLevel(0) }
        refreshControls()
        updateMeterLabel()
    }

    private func updateTimer() {
        let running = resumedAt.map { UInt64(max(0, Date().timeIntervalSince($0)) * 1_000) } ?? 0
        let text = formatRecordingTime(milliseconds: elapsedMilliseconds + running)
        guard timerLabel.stringValue != text else { return }
        // The 15 pt `--text-lg` set in init fits h:mm:ss too; resizing here
        // pushed the timer into the status label below it.
        timerLabel.stringValue = text
    }

    deinit { timer?.invalidate() }
}

/// Shipping `recordingStatusLabel` copy for the running states (shared policy
/// supplies the rest).
func recordingStatusLabel(paused: Bool) -> String { paused ? "Paused" : "Recording" }

/// Mirrors `captures_app::recording_timeline::format_recording_time` and the
/// shipping `formatRecordingTime`: m:ss below an hour, h:mm:ss from one hour.
func formatRecordingTime(milliseconds: UInt64) -> String {
    let total = milliseconds / 1_000
    let hours = total / 3_600
    let minutes = total % 3_600 / 60
    let seconds = total % 60
    let padded: (UInt64) -> String = { $0 < 10 ? "0\($0)" : "\($0)" }
    return hours > 0 ? "\(hours):\(padded(minutes)):\(padded(seconds))" : "\(minutes):\(padded(seconds))"
}

final class RecordingHUDPanel: NSPanel {
    let hud: RecordingHUDView

    init(screen: NSScreen, tokens: Tokens, excludedFromCapture: Bool, canExcludeControls: Bool) {
        let size = NSSize(width: 430, height: 102)
        let visible = screen.visibleFrame
        let origin = NSPoint(x: visible.midX - size.width / 2, y: visible.minY + 20)
        hud = RecordingHUDView(frame: NSRect(origin: .zero, size: size), tokens: tokens,
            excludedFromCapture: excludedFromCapture, canExcludeControls: canExcludeControls)
        super.init(contentRect: NSRect(origin: origin, size: size), styleMask: [.borderless],
            backing: .buffered, defer: false)
        title = "Captures Recording Controls"
        isReleasedWhenClosed = false; isOpaque = false; backgroundColor = .clear
        hasShadow = false; level = .floating; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        // A click on a control can activate Captures; the controls must stay
        // up when the recorded app takes focus back (NSPanel hides by default).
        hidesOnDeactivate = false
        sharingType = excludedFromCapture ? .none : .readOnly
        // Shipping `startHudDrag`: the HUD background moves the window; buttons still click.
        isMovableByWindowBackground = true
        contentView = hud
    }

    override func orderFrontRegardless() {
        super.orderFrontRegardless()
        CapturesApplication.accessibilityFallbackWindow = self
        NSAccessibility.post(element: NSApp as Any, notification: .focusedWindowChanged)
    }
}

/// A rounded token tile with a centred shared shipping icon: shipping
/// `.recording-controls-hidden-icon` and `.recording-saved-icon`.
/// `CaptureIcon`'s spark (its last path) is filled, like `.capture-icon-spark`.
final class ShippingIconTile: NSView {
    override var isFlipped: Bool { true }
    let glyph: String
    private let tokens: Tokens
    private let inkToken: String
    private let glyphSide: CGFloat
    private let strokeUnits: CGFloat

    init(frame: NSRect, tokens: Tokens, glyph: String, fill: String, ink: String,
         glyphSide: CGFloat, strokeUnits: CGFloat) {
        self.glyph = glyph; self.tokens = tokens; inkToken = ink
        self.glyphSide = glyphSide; self.strokeUnits = strokeUnits
        super.init(frame: frame)
        wantsLayer = true
        layer?.cornerRadius = tokens.number("r-lg")
        layer?.backgroundColor = tokens.color(fill).cgColor
        setAccessibilityElement(false)
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func draw(_ dirtyRect: NSRect) {
        let rect = NSRect(x: (bounds.width - glyphSide) / 2, y: (bounds.height - glyphSide) / 2,
                          width: glyphSide, height: glyphSide)
        let ink = tokens.color(inkToken)
        ink.setStroke(); ink.setFill()
        let lines = ShippingIcons.polylines(glyph)
        for (index, line) in lines.enumerated() where line.count > 1 {
            let path = NSBezierPath()
            path.lineWidth = strokeUnits * rect.width / 24
            path.lineCapStyle = .round; path.lineJoinStyle = .round
            for (pointIndex, point) in line.enumerated() {
                let mapped = NSPoint(x: rect.minX + point.x * rect.width / 24,
                                     y: rect.minY + point.y * rect.height / 24)
                if pointIndex == 0 { path.move(to: mapped) } else { path.line(to: mapped) }
            }
            if glyph == "capture" && index == lines.count - 1 {
                path.close(); path.fill()
            } else {
                path.stroke()
            }
        }
    }
}

/// Shipping `.recording-controls-hidden-notice`: an accent capture tile, then a
/// bold title over left-aligned copy whose New Capture shortcut is drawn as
/// `kbd` chips that wrap with the sentence (`flex-wrap`, `gap: var(--s-2)`).
final class RecordingControlsHiddenNoticeView: NSView {
    override var isFlipped: Bool { true }

    struct BodyItem: Equatable {
        let text: String
        let frame: NSRect
        let chip: Bool
    }

    let notice: RecordingHUDPolicy.HiddenNotice
    let tile: ShippingIconTile
    let titleLabel: NSTextField
    private let tokens: Tokens
    private(set) var bodyItems: [BodyItem] = []

    init(frame: NSRect, tokens: Tokens, notice: RecordingHUDPolicy.HiddenNotice) {
        self.notice = notice; self.tokens = tokens
        let padding = tokens.number("s-5")
        tile = ShippingIconTile(frame: NSRect(x: padding, y: (frame.height - 34) / 2, width: 34, height: 34),
            tokens: tokens, glyph: "capture", fill: "theme-accent", ink: "theme-accent-ink",
            glyphSide: 20, strokeUnits: 1.8)
        titleLabel = NSTextField(labelWithString: notice.title)
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = tokens.color(RecordingHUDColorToken.glassStrong.rawValue).cgColor
        layer?.cornerRadius = tokens.number("r-xl")
        layer?.borderWidth = 1
        layer?.borderColor = tokens.color(RecordingHUDColorToken.glassBorder.rawValue).cgColor
        layer?.shadowColor = NSColor.black.cgColor
        layer?.shadowOpacity = 0.4
        layer?.shadowRadius = 18
        layer?.shadowOffset = NSSize(width: 0, height: -6)
        layer?.shadowPath = BoxShadowLayers.roundedPath(bounds, radius: tokens.number("r-xl"))
        // Shipping `role="status"`.
        setAccessibilityElement(true)
        setAccessibilityRole(.staticText)
        setAccessibilityLabel("\(notice.title). \(notice.detail)")
        addSubview(tile)
        titleLabel.font = .capturesUI(ofSize: tokens.number("text-sm"), weight: .semibold)
        titleLabel.textColor = tokens.color(RecordingHUDColorToken.glassText.rawValue)
        titleLabel.lineBreakMode = .byTruncatingTail
        addSubview(titleLabel)
        layoutContent()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    private var textAttributes: [NSAttributedString.Key: Any] {
        [.font: NSFont.capturesUI(ofSize: tokens.number("text-xs")),
         .foregroundColor: tokens.color("glass-text-muted")]
    }
    private var chipAttributes: [NSAttributedString.Key: Any] {
        [.font: NSFont.capturesUI(ofSize: tokens.number("text-2xs"), weight: .semibold),
         .foregroundColor: tokens.color(RecordingHUDColorToken.glassText.rawValue)]
    }

    /// Positions the title and the wrapped body from measured text, so any
    /// system font keeps every piece inside the card.
    private func layoutContent() {
        let padding = tokens.number("s-5"), gap = tokens.number("s-2")
        let left = tile.frame.maxX + padding
        let width = max(0, bounds.width - padding - left)
        let titleHeight = ceil(titleLabel.intrinsicContentSize.height)
        // `kbd`: 2 × 5 pt padding, a 20 pt minimum width and a 2 pt bottom border.
        let pieces: [(String, Bool)] = [(notice.beforeKeys, false)] + notice.keys.map { ($0, true) }
            + [(notice.afterKeys, false)]
        let sizes = pieces.map { piece -> NSSize in
            let (text, chip) = piece
            let size = (text as NSString).size(withAttributes: chip ? chipAttributes : textAttributes)
            return chip ? NSSize(width: max(20, ceil(size.width) + 12), height: ceil(size.height) + 7)
                : NSSize(width: min(width, ceil(size.width)), height: ceil(size.height))
        }
        let lineHeight = sizes.map(\.height).max() ?? 0
        var rows: [[Int]] = [[]]
        var x: CGFloat = 0
        for (index, size) in sizes.enumerated() {
            if x > 0 && x + size.width > width { rows.append([]); x = 0 }
            rows[rows.count - 1].append(index)
            x += size.width + gap
        }
        let bodyHeight = CGFloat(rows.count) * lineHeight + CGFloat(rows.count - 1) * gap
        let top = floor((bounds.height - titleHeight - 3 - bodyHeight) / 2)
        // An NSTextField draws 2 pt in from its frame; the body is drawn directly.
        titleLabel.frame = NSRect(x: left - 2, y: top, width: width + 2, height: titleHeight)
        var items: [BodyItem] = []
        var y = top + titleHeight + 3
        for row in rows {
            x = 0
            for index in row {
                let size = sizes[index]
                items.append(BodyItem(text: pieces[index].0,
                    frame: NSRect(x: left + x, y: y + (lineHeight - size.height) / 2,
                                  width: size.width, height: size.height),
                    chip: pieces[index].1))
                x += size.width + gap
            }
            y += lineHeight + gap
        }
        bodyItems = items
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        for item in bodyItems {
            if item.chip {
                let radius = tokens.number("r-xs")
                let chip = NSBezierPath(roundedRect: item.frame.insetBy(dx: 0.5, dy: 0.5),
                                        xRadius: radius, yRadius: radius)
                NSColor.white.withAlphaComponent(0.08).setFill(); chip.fill()
                tokens.color("glass-border-strong").setStroke()
                chip.lineWidth = 1; chip.stroke()
                // `border-bottom-width: 2px`.
                let bottom = NSBezierPath()
                bottom.move(to: NSPoint(x: item.frame.minX + radius, y: item.frame.maxY - 1.5))
                bottom.line(to: NSPoint(x: item.frame.maxX - radius, y: item.frame.maxY - 1.5))
                bottom.lineWidth = 1; bottom.stroke()
                let size = (item.text as NSString).size(withAttributes: chipAttributes)
                (item.text as NSString).draw(at: NSPoint(x: item.frame.midX - size.width / 2,
                                                         y: item.frame.minY + 3),
                                             withAttributes: chipAttributes)
            } else {
                (item.text as NSString).draw(with: item.frame,
                    options: [.usesLineFragmentOrigin, .truncatesLastVisibleLine],
                    attributes: textAttributes)
            }
        }
    }
}

final class RecordingControlsHiddenNoticePanel: NSPanel {
    static let motion = "recording_controls_hidden_lifecycle"

    init(screen: NSScreen, tokens: Tokens, shortcut: String) {
        let hiddenNotice = RecordingHUDPolicy.hiddenNotice(shortcut: shortcut)
        let size = hiddenNotice.size
        let visible = screen.visibleFrame
        // Centred where the 430 × 102 HUD sat (20 pt above the visible bottom).
        let origin = NSPoint(x: visible.midX - size.width / 2, y: visible.minY + 20 + (102 - size.height) / 2)
        super.init(contentRect: NSRect(origin: origin, size: size), styleMask: [.borderless],
            backing: .buffered, defer: false)
        title = hiddenNotice.title
        isReleasedWhenClosed = false
        isOpaque = false
        backgroundColor = .clear
        hasShadow = false
        level = .floating
        collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        hidesOnDeactivate = false
        sharingType = .none
        ignoresMouseEvents = true
        contentView = RecordingControlsHiddenNoticeView(
            frame: NSRect(origin: .zero, size: size), tokens: tokens, notice: hiddenNotice)
    }
}
