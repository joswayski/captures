import AppKit

struct Tokens: Decodable {
    let colors: [String: [Double]]
    let numbers: [String: Double]
    /// `--ease-*` tokens as cubic-bezier control points.
    let easings: [String: [Double]]?
    /// `box-shadow` tokens (`shadow-*`, `glass-shadow`, `thumbnail-card-shadow`),
    /// first layer on top.
    let shadows: [String: [BoxShadowLayer]]?
    /// Pre-built `NSColor` instances so hot `draw(_:)` paths avoid allocating
    /// a fresh `NSColor` on every lookup.
    private let resolvedColors: [String: NSColor]

    private enum CodingKeys: String, CodingKey {
        case colors, numbers, easings, shadows
    }

    init(colors: [String: [Double]], numbers: [String: Double],
         easings: [String: [Double]]?, shadows: [String: [BoxShadowLayer]]?) {
        self.colors = colors
        self.numbers = numbers
        self.easings = easings
        self.shadows = shadows
        self.resolvedColors = Self.resolveColors(colors)
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let colors = try container.decode([String: [Double]].self, forKey: .colors)
        let numbers = try container.decode([String: Double].self, forKey: .numbers)
        let easings = try container.decodeIfPresent([String: [Double]].self, forKey: .easings)
        let shadows = try container.decodeIfPresent([String: [BoxShadowLayer]].self, forKey: .shadows)
        self.init(colors: colors, numbers: numbers, easings: easings, shadows: shadows)
    }

    private static func resolveColors(_ colors: [String: [Double]]) -> [String: NSColor] {
        var resolved: [String: NSColor] = [:]
        resolved.reserveCapacity(colors.count)
        for (name, c) in colors where c.count == 4 {
            resolved[name] = NSColor(srgbRed: c[0], green: c[1], blue: c[2], alpha: c[3])
        }
        return resolved
    }

    static let variants: [String: Tokens] = {
        let url = NativeResources.bundle.url(forResource: "tokens", withExtension: "json")!
        return try! JSONDecoder().decode([String: Tokens].self, from: Data(contentsOf: url))
    }()

    func color(_ name: String) -> NSColor {
        if let cached = resolvedColors[name] {
            return cached
        }
        assertionFailure("Missing color \(name)")
        return .clear
    }

    func number(_ name: String) -> CGFloat {
        guard let n = numbers[name] else {
            assertionFailure("Missing number \(name)")
            return 0
        }
        return CGFloat(n)
    }

    func easing(_ name: String) -> [Double] {
        guard let points = easings?[name], points.count == 4 else {
            assertionFailure("Missing easing \(name)")
            return [0, 0, 1, 1]
        }
        return points
    }

    func shadow(_ name: String) -> [BoxShadowLayer] {
        guard let layers = shadows?[name] else {
            assertionFailure("Missing shadow \(name)")
            return []
        }
        return layers
    }

    func applyingCustomTheme(_ custom: [String: Any], light: Bool,
                             transport: SettingsTransport = SettingsBridge()) -> Tokens {
        guard let response = try? transport.request([
            "operation": "theme", "accent": custom.string("accent", "#32d3ff"),
            "signal": custom.string("signal", "#ff4fc3"), "light": light,
        ]), let derived = response["colors"] as? [String: [Double]] else { return self }
        return Tokens(colors: colors.merging(derived) { _, value in value }, numbers: numbers, easings: easings,
                      shadows: shadows)
    }
}

/// One CSS `box-shadow` layer: offsets, blur radius and spread in points,
/// unmultiplied sRGB color.
struct BoxShadowLayer: Decodable, Equatable {
    let x: Double
    let y: Double
    let blur: Double
    let spread: Double
    let color: [Double]

    var nsColor: NSColor {
        NSColor(srgbRed: color[0], green: color[1], blue: color[2], alpha: color.count > 3 ? color[3] : 1)
    }
}

/// CSS `box-shadow` layers as Core Animation shadow sublayers. Each layer
/// casts from a rounded-rect `shadowPath` (grown by the spread) with
/// `shadowRadius` = blur / 2, Core Animation's Gaussian standard deviation,
/// matching CSS's blur-radius-to-sigma rule. Offsets follow the repository's
/// layer-backed convention (negative height moves the shadow down).
enum BoxShadowLayers {
    static let layerName = "captures-box-shadow"

    /// Insert (or replace) the layers under `host`'s content for a
    /// `bounds`-sized element with `radius` corners. Pass `maskInterior: false`
    /// when the host view's own opaque background already covers the shadow's
    /// interior, avoiding an offscreen Metal mask render pass per shadow layer.
    @discardableResult
    static func install(_ shadows: [BoxShadowLayer], on host: CALayer, bounds: CGRect,
                        radius: CGFloat, opacity: Float = 1, maskInterior: Bool = true) -> [CALayer] {
        CATransaction.begin(); CATransaction.setDisableActions(true)
        defer { CATransaction.commit() }
        remove(from: host)
        var installed: [CALayer] = []
        // CSS paints the first layer on top: insert the last one lowest.
        for shadow in shadows.reversed() {
            let layer = CALayer()
            layer.name = layerName
            layer.frame = bounds
            let local = CGRect(origin: .zero, size: bounds.size)
            let spread = CGFloat(shadow.spread)
            let shape = local.insetBy(dx: -spread, dy: -spread)
            guard !shape.isNull, !shape.isEmpty else { continue }
            layer.shadowPath = roundedPath(shape, radius: radius + spread)
            layer.shadowColor = shadow.nsColor.withAlphaComponent(1).cgColor
            layer.shadowOpacity = Float(shadow.color.count > 3 ? shadow.color[3] : 1)
            layer.shadowRadius = CGFloat(shadow.blur) / 2
            layer.shadowOffset = CGSize(width: shadow.x, height: -shadow.y)
            layer.opacity = opacity
            if maskInterior {
                // CSS never paints an outer shadow under its element.
                let outside = CAShapeLayer()
                let reach = CGFloat(shadow.blur) * 2 + abs(spread) + CGFloat(max(abs(shadow.x), abs(shadow.y))) + 4
                let cutout = CGMutablePath()
                cutout.addRect(local.insetBy(dx: -reach, dy: -reach))
                cutout.addPath(roundedPath(local, radius: radius))
                outside.frame = local
                outside.path = cutout
                outside.fillRule = .evenOdd
                layer.mask = outside
            }
            host.insertSublayer(layer, at: UInt32(installed.count))
            installed.append(layer)
        }
        return installed
    }

    static func remove(from host: CALayer?) {
        host?.sublayers?.filter { $0.name == layerName }.forEach { $0.removeFromSuperlayer() }
    }

    /// A rounded rect path; CGPath requires corners within half each side.
    static func roundedPath(_ rect: CGRect, radius: CGFloat) -> CGPath {
        let corner = max(0, min(radius, rect.width / 2, rect.height / 2))
        return CGPath(roundedRect: rect, cornerWidth: corner, cornerHeight: corner, transform: nil)
    }
}

extension NSColor {
    /// CSS `opacity` on a token: scales the token's own alpha, so a translucent
    /// border such as `--border-strong` stays translucent.
    func faded(_ opacity: CGFloat) -> NSColor { withAlphaComponent(alphaComponent * opacity) }

    /// `#RRGGBB`, `#RGB`, or editor `#RRGGBBAA` with the picker's opacity.
    convenience init?(hex: String) {
        guard let value = EditorColors.normalized(hex),
              let rgb = Int(value.dropFirst().prefix(6), radix: 16) else { return nil }
        let alpha = value.utf8.count == 9 ? Int(value.suffix(2), radix: 16).map { CGFloat($0) / 255 } ?? 1 : 1
        self.init(srgbRed: CGFloat((rgb >> 16) & 255) / 255, green: CGFloat((rgb >> 8) & 255) / 255,
                  blue: CGFloat(rgb & 255) / 255, alpha: alpha)
    }

    var rgbHex: String? {
        guard let color = usingColorSpace(.sRGB) else { return nil }
        return String(format: "#%02X%02X%02X", Int((color.redComponent * 255).rounded()),
                      Int((color.greenComponent * 255).rounded()), Int((color.blueComponent * 255).rounded()))
    }
}

/// A token-drawn view that takes a new theme in place, so an open window
/// re-themes without being rebuilt (shipping `useAppearanceSync` re-applies
/// appearance and accent in every window on `settings-changed`).
protocol TokenRestyling: AnyObject {
    func restyle(tokens: Tokens)
}

extension NSView {
    /// Hand `tokens` to every token-drawn view in this subtree.
    func restyleTokenSubtree(_ tokens: Tokens) {
        (self as? TokenRestyling)?.restyle(tokens: tokens)
        subviews.forEach { $0.restyleTokenSubtree(tokens) }
    }
}
