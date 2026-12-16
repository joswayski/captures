import AppKit

/// Shipping countdown headings. The shipping CSS uppercases the heading; the
/// source copy stays sentence case for assistive technology.
enum CountdownKind {
    case screenshot, recording

    var heading: String {
        switch self {
        case .screenshot: return "Screenshot in"
        case .recording: return "Recording starts in"
        }
    }
}

/// AppKit text over a fixed media palette, matching the shipping countdown.
/// Only the numeral changes each second; no per-frame view/layer construction.
final class ScreenshotCountdownContent: NSView {
    private let tokens: Tokens
    private let kind: CountdownKind
    private let heading: NSTextField
    private let number = NSTextField(labelWithString: "")
    private let hint = NSTextField(labelWithString: "Press Esc to cancel")
    private(set) var cancelling = false
    /// Spoken once the countdown is on screen (shipping's `aria-live="assertive"`).
    private var announcing = false
    override var isFlipped: Bool { true }

    init(frame: NSRect, tokens: Tokens, remaining: Int, kind: CountdownKind = .screenshot) {
        self.tokens = tokens
        self.kind = kind
        heading = NSTextField(labelWithString: kind.heading.uppercased())
        super.init(frame: frame)
        wantsLayer = true
        layer?.backgroundColor = tokens.color("glass-countdown-scrim").cgColor
        // One element, like shipping's single live region: VoiceOver's focus
        // on the panel reads the whole countdown, not just the heading.
        setAccessibilityElement(true); setAccessibilityRole(.staticText)
        for field in [heading, number, hint] {
            field.setAccessibilityElement(false)
            field.alignment = .center
            field.textColor = tokens.color(field === number ? "glass-text" : "glass-text-muted")
            addSubview(field)
        }
        setRemaining(remaining)
        needsLayout = true
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func setRemaining(_ value: Int) {
        guard number.stringValue != String(value) else { return }
        number.stringValue = String(value)
        applyTracking()
        updateAccessibilityLabel()
        if announcing { announce(String(value)) }
    }

    /// The first announcement carries the heading, the number and the hint;
    /// each later second speaks only its number.
    func announceStart() {
        guard !announcing else { return }
        announcing = true
        announce(spokenText)
    }

    private var spokenText: String { "\(kind.heading) \(number.stringValue). \(hint.stringValue)" }
    private func updateAccessibilityLabel() { setAccessibilityLabel(spokenText) }

    private func announce(_ text: String) {
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested, userInfo: [
            .announcement: text, .priority: NSAccessibilityPriorityLevel.high.rawValue,
        ])
    }

    /// Shipping copy while Esc is being honoured, before the overlay closes.
    func setCancelling() {
        guard !cancelling else { return }
        cancelling = true
        hint.stringValue = "Cancelling…"
        updateAccessibilityLabel()
        if announcing { announce(hint.stringValue) }
    }

    /// Shipping `recording-countdown-fade-in` on the scrim and `-content-in`
    /// on the text. Presentation-only; skipped under Reduce Motion.
    func playEntrance() {
        NativeMotion.play("countdown_in", on: self, tokens: tokens)
        for field in [heading, number, hint] {
            NativeMotion.play("countdown_content_in", on: field, tokens: tokens)
        }
    }

    /// Shipping `.recording-countdown.exiting`: the scrim and text fade out
    /// and hold there until the panel closes (at once under Reduce Motion).
    func playExit() {
        NativeMotion.play("countdown_out", on: self, tokens: tokens, holdEnd: true)
        for field in [heading, number, hint] {
            NativeMotion.play("countdown_content_out", on: field, tokens: tokens, holdEnd: true)
        }
    }

    /// Shipping letter-spacing: the heading uses `--tracking-wide` (0.04em)
    /// and the numeral `--tracking-tighter` (-0.022em).
    private func applyTracking() {
        for (field, em) in [(heading, tokens.number("tracking-wide")), (number, tokens.number("tracking-tighter"))] {
            guard let font = field.font, let color = field.textColor else { continue }
            let paragraph = NSMutableParagraphStyle(); paragraph.alignment = .center
            field.attributedStringValue = NSAttributedString(string: field.stringValue, attributes: [
                .font: font, .foregroundColor: color, .paragraphStyle: paragraph, .kern: font.pointSize * em,
            ])
        }
    }

    override func layout() {
        super.layout()
        let labelSize = min(tokens.number("countdown-label-max"), max(tokens.number("countdown-label-min"), bounds.width * 0.016))
        let numberSize = min(tokens.number("countdown-number-max"), max(tokens.number("countdown-number-min"), bounds.width * 0.26))
        heading.font = .capturesUI(ofSize: labelSize, weight: .medium)
        number.font = .capturesMonoDigits(ofSize: numberSize, weight: .bold)
        hint.font = .capturesUI(ofSize: tokens.number("text-md"))
        applyTracking()
        // Shipping `.countdown-number`: line-height 0.95 with 0.04em / 0.06em
        // margins, so its slot is 1.05em. Digits have no descenders, so the
        // field's taller line box can be cut to the slot without clipping.
        let slot = numberSize * 1.05
        let height = labelSize * 1.4 + slot + tokens.number("s-7") + tokens.number("text-md") * 1.5
        let top = (bounds.height - height) / 2
        heading.frame = NSRect(x: 0, y: top, width: bounds.width, height: labelSize * 1.4)
        number.frame = NSRect(x: 0, y: heading.frame.maxY, width: bounds.width, height: slot)
        hint.frame = NSRect(x: 0, y: heading.frame.maxY + slot + tokens.number("s-7"),
                            width: bounds.width, height: tokens.number("text-md") * 1.5)
    }
}

final class ScreenshotCountdownPanel: NSPanel {
    /// Shipping `RECORDING_COUNTDOWN_FADE_OUT_MS`: how long "Cancelling…" stays up.
    static let cancelLinger: TimeInterval = 0.18
    let countdownContent: ScreenshotCountdownContent
    private var playedEntrance = false
    override var canBecomeKey: Bool { true }

    override func orderFrontRegardless() {
        super.orderFrontRegardless()
        guard !playedEntrance else { return }
        playedEntrance = true
        countdownContent.playEntrance()
        countdownContent.announceStart()
    }

    init(screen: NSScreen, tokens: Tokens, remaining: Int, kind: CountdownKind = .screenshot) {
        countdownContent = ScreenshotCountdownContent(frame: NSRect(origin: .zero, size: screen.frame.size),
            tokens: tokens, remaining: remaining, kind: kind)
        super.init(contentRect: screen.frame, styleMask: [.borderless, .nonactivatingPanel], backing: .buffered, defer: false)
        isReleasedWhenClosed = false; isOpaque = false; backgroundColor = .clear; hasShadow = false
        // Capture flows no longer activate Captures, and an inactive app's
        // panels hide by default, which left the countdown running unseen.
        hidesOnDeactivate = false
        level = .screenSaver; collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        sharingType = .none; contentView = countdownContent
    }

    /// Shows "Cancelling…" briefly, then closes. The panel ignores input while
    /// it lingers so the restored desktop is immediately usable.
    func closeAfterCancelling() {
        countdownContent.setCancelling()
        fadeOutAndClose()
    }

    /// Shipping `.recording-countdown.exiting`, used as well once a recording
    /// is running: fade out without taking input, then close.
    func fadeOutAndClose() {
        countdownContent.playExit()
        ignoresMouseEvents = true
        DispatchQueue.main.asyncAfter(deadline: .now() + Self.cancelLinger) { [self] in close() }
    }
}
