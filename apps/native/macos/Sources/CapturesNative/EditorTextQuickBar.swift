import AppKit

/// `captures_app::editor_chrome::text_quick_bar`: the format bar that floats
/// over a selected text layer under Select. Font, Smaller / size / Larger,
/// then Bold, Italic and the alignments. The editor mirrors the selected
/// layer into it and applies its changes through the inspector's text fields.
final class EditorTextQuickBar: NSView {
    override var isFlipped: Bool { true }
    var tokens: Tokens {
        didSet {
            font.tokens = tokens; format.tokens = tokens
            [smaller, larger].forEach { $0.tokens = tokens }
            sizeLabel.textColor = tokens.color("text")
            refreshShadow(); needsDisplay = true
        }
    }
    let font = ClosurePopUpButton(frame: .zero, pullsDown: false)
    let smaller: EditorFormatButton
    let larger: EditorFormatButton
    let format: EditorTextFormatButtons
    private let sizeLabel = NSTextField(labelWithString: "")
    private var separators: [CGFloat] = []
    /// Smaller (false) or Larger (true) was pressed.
    var stepped: (Bool) -> Void = { _ in }

    static func copy(_ key: String) -> String { EditorChrome.text("text_quick_bar", key) }
    private static func metric(_ key: String, _ fallback: CGFloat) -> CGFloat {
        let group = EditorChrome.copy["text_quick_bar"] as? [String: Any]
        return (group?[key] as? NSNumber).map { CGFloat($0.doubleValue) } ?? fallback
    }
    /// The ladder Smaller / Larger walk (`text_quick_bar::SIZES`).
    static var sizes: [Double] {
        let group = EditorChrome.copy["text_quick_bar"] as? [String: Any]
        return (group?["sizes"] as? [NSNumber])?.map(\.doubleValue) ?? []
    }
    /// `text_quick_bar::step`.
    static func step(_ current: Double, larger: Bool) -> Double {
        let next = larger ? sizes.first { $0 > current + 1e-9 } : sizes.last { $0 < current - 1e-9 }
        return next ?? current
    }
    static var offset: CGFloat { metric("offset", 10) }

    var fontSize: Double = 32 { didSet { refreshSize() } }

    private func refreshSize() {
        sizeLabel.stringValue = fontSize.rounded() == fontSize
            ? String(Int(fontSize)) : String(format: "%.1f", fontSize)
        sizeLabel.setAccessibilityValue(sizeLabel.stringValue)
        smaller.isEnabled = Self.step(fontSize, larger: false) != fontSize
        larger.isEnabled = Self.step(fontSize, larger: true) != fontSize
    }

    init(tokens: Tokens) {
        self.tokens = tokens
        smaller = EditorFormatButton(glyph: .icon("minus"), label: Self.copy("smaller"), tokens: tokens)
        larger = EditorFormatButton(glyph: .icon("plus"), label: Self.copy("larger"), tokens: tokens)
        format = EditorTextFormatButtons(tokens: tokens)
        super.init(frame: .zero)
        wantsLayer = true
        setAccessibilityElement(true)
        setAccessibilityRole(.toolbar); setAccessibilityLabel(Self.copy("label"))
        font.tokens = tokens
        font.setAccessibilityLabel(Self.copy("font"))
        addSubview(font)
        for (button, larger) in [(smaller, false), (self.larger, true)] {
            button.borderless = true
            button.setAccessibilityRole(.button)
            button.pressed = { [weak self] in self?.stepped(larger) }
        }
        sizeLabel.font = .monospacedDigitSystemFont(ofSize: tokens.number("text-sm"), weight: .medium)
        sizeLabel.alignment = .center
        sizeLabel.textColor = tokens.color("text")
        sizeLabel.setAccessibilityLabel(Self.copy("size"))
        [smaller, sizeLabel, larger, format].forEach { addSubview($0) }
        ([format.boldButton, format.italicButton] + format.alignButtons.map(\.button)).forEach {
            $0.borderless = true
        }
        refreshSize()
        layoutControls()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    /// Lay the controls out in one row and size the bar to fit them.
    private func layoutControls() {
        let control = Self.metric("control", 28), padding = Self.metric("padding", 4)
        let gap = Self.metric("gap", 4)
        var x = padding
        func place(_ view: NSView, width: CGFloat) {
            view.frame = NSRect(x: x, y: padding, width: width, height: control)
            x += width + gap
        }
        func separate() { separators.append(x); x += 1 + gap }
        separators = []
        place(font, width: Self.metric("font_width", 116))
        separate()
        place(smaller, width: control)
        let labelHeight = ceil(sizeLabel.intrinsicContentSize.height)
        place(sizeLabel, width: Self.metric("size_width", 36))
        sizeLabel.frame.origin.y = padding + (control - labelHeight) / 2
        sizeLabel.frame.size.height = labelHeight
        place(larger, width: control)
        separate()
        place(format, width: control * 5 + gap * 4)
        setFrameSize(NSSize(width: x - gap + padding, height: control + padding * 2))
        refreshShadow()
    }

    private func refreshShadow() {
        guard let layer, bounds.width > 0 else { return }
        layer.masksToBounds = false
        BoxShadowLayers.install(tokens.shadow("shadow-md"), on: layer, bounds: bounds,
                                radius: tokens.number("r-md"), maskInterior: false)
    }

    override func draw(_ dirtyRect: NSRect) {
        let radius = tokens.number("r-md")
        let card = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        tokens.color("surface-raised").setFill(); card.fill()
        tokens.color("border-subtle").setStroke(); card.lineWidth = 1; card.stroke()
        let inset = Self.metric("padding", 4) + 4
        tokens.color("border-subtle").setFill()
        for x in separators {
            NSRect(x: x, y: inset, width: 1, height: bounds.height - inset * 2).fill(using: .sourceOver)
        }
    }

    /// Press-through: clicks between controls must not reach the canvas.
    override func mouseDown(with event: NSEvent) {}
}

/// The quick bar that floats over a selected image, shape or drawing under
/// Select, as the format bar does for text: Rotate left / right, Flip
/// horizontal / vertical (images), then Opacity. Each press is one undo step;
/// one opacity drag is one too.
final class EditorLayerQuickBar: NSView {
    override var isFlipped: Bool { true }
    var tokens: Tokens {
        didSet {
            buttons.forEach { $0.tokens = tokens }
            opacity.tokens = tokens
            opacityValue.textColor = tokens.color("text-muted")
            refreshShadow(); needsDisplay = true
        }
    }
    enum Action { case rotateLeft, rotateRight, flipHorizontal, flipVertical }
    let rotateLeft: EditorFormatButton
    let rotateRight: EditorFormatButton
    let flipHorizontal: EditorFormatButton
    let flipVertical: EditorFormatButton
    let opacity = TokenSlider(value: 100, minValue: 0, maxValue: 100, target: nil, action: nil)
    private let opacityValue = NSTextField(labelWithString: "100%")
    private var buttons: [EditorFormatButton] { [rotateLeft, rotateRight, flipHorizontal, flipVertical] }
    private var separators: [CGFloat] = []
    var acted: (Action) -> Void = { _ in }
    /// The opacity slider moved to a whole percent.
    var opacityChanged: (Double) -> Void = { _ in }

    /// Flip applies to image layers only; shapes and drawings hide it.
    var flips = true { didSet { if flips != oldValue { layoutControls() } } }

    var opacityPercent: Double = 100 {
        didSet {
            if !opacity.isPointerTracking { opacity.doubleValue = opacityPercent }
            opacityValue.stringValue = "\(Int(opacityPercent.rounded()))%"
        }
    }

    init(tokens: Tokens) {
        self.tokens = tokens
        func make(_ icon: String, _ label: String) -> EditorFormatButton {
            let button = EditorFormatButton(glyph: .icon(icon), label: label, tokens: tokens)
            button.borderless = true
            button.setAccessibilityRole(.button)
            return button
        }
        rotateLeft = make("rotate-counterclockwise", "Rotate left")
        rotateRight = make("rotate-clockwise", "Rotate right")
        flipHorizontal = make("flip-horizontal", "Flip horizontal")
        flipVertical = make("flip-vertical", "Flip vertical")
        super.init(frame: .zero)
        wantsLayer = true
        setAccessibilityElement(true)
        setAccessibilityRole(.toolbar); setAccessibilityLabel("Layer quick actions")
        for (button, action) in zip(buttons, [Action.rotateLeft, .rotateRight, .flipHorizontal, .flipVertical]) {
            button.pressed = { [weak self] in self?.acted(action) }
            addSubview(button)
        }
        opacity.tokens = tokens
        opacity.isContinuous = true
        opacity.target = self; opacity.action = #selector(opacityMoved)
        // Distinct from the inspector's "Opacity" and the layer card's "Layer opacity".
        opacity.setAccessibilityLabel("Quick bar opacity")
        opacity.toolTip = "Opacity"
        addSubview(opacity)
        opacityValue.font = .capturesMonoDigits(ofSize: tokens.number("text-xs"), weight: .medium)
        opacityValue.alignment = .right
        opacityValue.textColor = tokens.color("text-muted")
        addSubview(opacityValue)
        layoutControls()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    @objc private func opacityMoved() {
        let value = opacity.doubleValue.rounded()
        opacityValue.stringValue = "\(Int(value))%"
        opacityChanged(value)
    }

    private func layoutControls() {
        let control: CGFloat = 28, padding: CGFloat = 4, gap: CGFloat = 4
        var x = padding
        func place(_ view: NSView, width: CGFloat, height: CGFloat = control) {
            view.frame = NSRect(x: x, y: padding + (control - height) / 2, width: width, height: height)
            x += width + gap
        }
        separators = []
        place(rotateLeft, width: control); place(rotateRight, width: control)
        flipHorizontal.isHidden = !flips; flipVertical.isHidden = !flips
        if flips { place(flipHorizontal, width: control); place(flipVertical, width: control) }
        separators.append(x); x += 1 + gap + 4
        place(opacity, width: 96, height: 20)
        place(opacityValue, width: 40, height: ceil(opacityValue.intrinsicContentSize.height))
        setFrameSize(NSSize(width: x - gap + padding + 4, height: control + padding * 2))
        refreshShadow(); needsDisplay = true
    }

    private func refreshShadow() {
        guard let layer, bounds.width > 0 else { return }
        layer.masksToBounds = false
        BoxShadowLayers.install(tokens.shadow("shadow-md"), on: layer, bounds: bounds,
                                radius: tokens.number("r-md"), maskInterior: false)
    }

    override func draw(_ dirtyRect: NSRect) {
        let radius = tokens.number("r-md")
        let card = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        tokens.color("surface-raised").setFill(); card.fill()
        tokens.color("border-subtle").setStroke(); card.lineWidth = 1; card.stroke()
        tokens.color("border-subtle").setFill()
        for x in separators { NSRect(x: x, y: 8, width: 1, height: bounds.height - 16).fill(using: .sourceOver) }
    }

    /// Press-through: clicks between controls must not reach the canvas.
    override func mouseDown(with event: NSEvent) {}
}
