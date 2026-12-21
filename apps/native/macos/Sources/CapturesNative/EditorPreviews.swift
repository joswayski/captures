import AppKit
import CCapturesSettings
import QuartzCore

/// Shipping screenshot-editor previews (`ScreenshotEditor.tsx`,
/// `styles/editor-image.css`) for AppKit: the Trim edges hover preview, the
/// Wand colour loupe, the Erase/Restore `BrushPreview` and the Apply crop
/// `cta-pulse`. Geometry, copy and motion come from captures-app through
/// snapshots (`can_trim`, `trim_preview`), `captures_editor_chrome_v1`,
/// `captures_editor_wand_loupe_v1` and the motion catalog, shared with wgpu.

private func previewNumber(_ value: Any?) -> CGFloat? {
    (value as? NSNumber).map { CGFloat($0.doubleValue) }
}

private func previewPoint(_ value: Any?) -> CGPoint? {
    guard let object = value as? [String: Any], let x = previewNumber(object["x"]),
          let y = previewNumber(object["y"]) else { return nil }
    return CGPoint(x: x, y: y)
}

private func previewRect(_ value: Any?) -> CGRect? {
    guard let object = value as? [String: Any], let x = previewNumber(object["x"]),
          let y = previewNumber(object["y"]), let width = previewNumber(object["width"]),
          let height = previewNumber(object["height"]) else { return nil }
    return CGRect(x: x, y: y, width: width, height: height)
}

private func previewColor(_ value: Any?, alpha: CGFloat = 1) -> NSColor? {
    guard let channels = value as? [NSNumber], channels.count >= 3 else { return nil }
    return NSColor(srgbRed: CGFloat(channels[0].doubleValue) / 255, green: CGFloat(channels[1].doubleValue) / 255,
                   blue: CGFloat(channels[2].doubleValue) / 255, alpha: alpha)
}

/// Paint metrics the editor chrome `copy` carries for these previews.
enum NativeEditorPreviewPaint {
    private static func group(_ key: String) -> [String: Any] {
        EditorChrome.copy[key] as? [String: Any] ?? [:]
    }

    static func trim(_ key: String, _ fallback: CGFloat) -> CGFloat {
        previewNumber(group("trim")[key]) ?? fallback
    }

    /// Image-drop edge guide metrics (`snap`).
    static func snap(_ key: String, _ fallback: CGFloat) -> CGFloat {
        previewNumber(group("snap")[key]) ?? fallback
    }

    /// Expand canvas overflow and edge rail metrics (`expand`).
    static func expand(_ key: String, _ fallback: CGFloat) -> CGFloat {
        previewNumber(group("expand")[key]) ?? fallback
    }

    static func wandLoupe(_ key: String, _ fallback: CGFloat) -> CGFloat {
        previewNumber(group("wand_loupe")[key]) ?? fallback
    }

    static func drawPreview(_ key: String, _ fallback: CGFloat) -> CGFloat {
        previewNumber(group("draw_preview")[key]) ?? fallback
    }

    /// `rgba(var(--trim-rgb), alpha)`.
    static func trimColor(_ alpha: CGFloat) -> NSColor {
        previewColor(group("trim")["rgb"], alpha: alpha)
            ?? NSColor(srgbRed: 1, green: 92.0 / 255, blue: 106.0 / 255, alpha: alpha)
    }

    static func loupeChecker(dark: Bool) -> NSColor {
        previewColor(group("wand_loupe")[dark ? "checker_dark" : "checker_light"])
            ?? (dark ? NSColor(srgbRed: 0.769, green: 0.769, blue: 0.784, alpha: 1)
                : NSColor(srgbRed: 0.925, green: 0.925, blue: 0.933, alpha: 1))
    }
}

/// Shipping `.screenshot-brush-cursor` (`editor_chrome::brush_cursor`): the
/// Erase/Restore ring that replaces the system cursor over an image.
enum NativeBrushRing {
    enum Hover: Equatable { case ring, notAllowed, pan }

    private static var paint: [String: Any] { EditorChrome.copy["brush_cursor"] as? [String: Any] ?? [:] }

    private static func number(_ key: String, _ fallback: CGFloat) -> CGFloat {
        previewNumber(paint[key]) ?? fallback
    }

    private static func rgba(_ key: String, _ fallback: [CGFloat]) -> NSColor {
        let parsed = (paint[key] as? [NSNumber])?.map { CGFloat($0.doubleValue) } ?? []
        let value = parsed.count == 4 ? parsed : fallback
        return NSColor(srgbRed: value[0], green: value[1], blue: value[2], alpha: value[3])
    }

    /// Shipping `removeBgBrushScreenDiameter`: never below one point.
    static func diameter(size: CGFloat, scale: CGFloat) -> CGFloat {
        let diameter = size * max(0.01, scale)
        return diameter.isFinite ? max(1, diameter) : 1
    }

    /// Shipping `syncRemoveBgHoverCursor`: the ring over a visible image and
    /// for a whole stroke, `not-allowed` elsewhere, nothing while panning.
    static func hover(overImage: Bool, stroking: Bool, panning: Bool) -> Hover {
        if panning { return .pan }
        return stroking || overImage ? .ring : .notAllowed
    }

    /// Shipping `hitTestImageElement`: any visible image layer's rotated box
    /// (its selection outline) contains the document point.
    static func overImage(_ layers: [NativeEditorLayer], at point: CGPoint) -> Bool {
        layers.contains { layer in
            guard layer.kind == .image, layer.visible, let quad = layer.selectionOutline,
                  quad.count == 4 else { return false }
            var sign: CGFloat = 0
            for index in 0..<4 {
                let a = quad[index], b = quad[(index + 1) % 4]
                let cross = (b.x - a.x) * (point.y - a.y) - (b.y - a.y) * (point.x - a.x)
                if cross == 0 { continue }
                if sign == 0 { sign = cross } else if (sign > 0) != (cross > 0) { return false }
            }
            return true
        }
    }

    /// Hidden system cursor while the ring is shown.
    static let blankCursor = NSCursor(image: NSImage(size: NSSize(width: 1, height: 1)), hotSpot: .zero)

    /// White border over a faint white fill, a dark halo outside and a faint
    /// dark line inside; Restore dashes the border over an accent fill.
    static func draw(center: NSPoint, diameter: CGFloat, restore: Bool, accent: NSColor) {
        let radius = diameter / 2
        func circle(_ radius: CGFloat) -> NSBezierPath {
            NSBezierPath(ovalIn: NSRect(x: center.x - radius, y: center.y - radius,
                                        width: radius * 2, height: radius * 2))
        }
        let ringWidth = number("ring_width", 1.5)
        (restore ? accent.withAlphaComponent(number("restore_fill_accent_alpha", 0.08))
            : rgba("erase_fill_rgba", [1, 1, 1, 0.04])).setFill()
        circle(radius).fill()
        let haloWidth = number("halo_width", 1)
        let halo = circle(radius + haloWidth / 2); halo.lineWidth = haloWidth
        rgba("halo_rgba", [0, 0, 0, 0.55]).setStroke(); halo.stroke()
        let insetWidth = number("inset_width", 1)
        let insetRadius = radius - ringWidth - insetWidth / 2
        if insetRadius > 0 {
            let inset = circle(insetRadius); inset.lineWidth = insetWidth
            rgba("inset_rgba", [0, 0, 0, 0.28]).setStroke(); inset.stroke()
        }
        // CSS borders sit inside the box: centre the stroke half a width in.
        let border = circle(max(ringWidth / 2, radius - ringWidth / 2)); border.lineWidth = ringWidth
        if restore {
            let dash = (paint["restore_dash"] as? [NSNumber])?.map { CGFloat($0.doubleValue) } ?? [4.5, 3]
            border.setLineDash(dash, count: dash.count, phase: 0)
        }
        rgba("ring_rgba", [1, 1, 1, 0.92]).setStroke(); border.stroke()
    }
}

/// Snapshot `trim_preview`: what Trim edges would cut, in document coordinates.
struct NativeTrimPreview: Equatable {
    let keep: CGRect
    /// Cut edges in shipping's top/right/bottom/left order.
    let edges: [NativeCanvasExpand.Edge]
    /// Discarded strips, one per cut edge.
    let regions: [CGRect]

    init?(_ value: [String: Any]) {
        guard let keep = previewRect(value["keep"]), let rawEdges = value["edges"] as? [String],
              let rawRegions = value["regions"] as? [[Any]] else { return nil }
        let edges = rawEdges.compactMap { NativeCanvasExpand.Edge(rawValue: $0) }
        let regions = rawRegions.compactMap { pair -> CGRect? in pair.count == 2 ? previewRect(pair[1]) : nil }
        guard !edges.isEmpty, edges.count == rawEdges.count, regions.count == rawRegions.count else { return nil }
        self.keep = keep; self.edges = edges; self.regions = regions
    }
}

/// `captures_editor_wand_loupe_v1`: magnified natural pixels around the
/// Wand's sample and its label.
struct NativeWandLoupe: Equatable {
    let pixel: [Int]
    /// Straight-alpha RGBA, 0–255.
    let color: [Int]
    /// `extent × extent` tiles row by row; nil outside the image.
    let tiles: [[Int]?]
    let extent: Int
    /// `#rrggbb`, or `empty` when transparent.
    let text: String
    let transparent: Bool
    let accessibleLabel: String

    init?(_ value: [String: Any]) {
        guard let pixel = value["pixel"] as? [NSNumber], let color = value["color"] as? [NSNumber],
              color.count == 4, let rawTiles = value["tiles"] as? [Any],
              let extent = value["extent"] as? NSNumber, extent.intValue > 0,
              rawTiles.count == extent.intValue * extent.intValue,
              let text = value["text"] as? String, let transparent = value["transparent"] as? Bool,
              let label = value["accessible_label"] as? String else { return nil }
        self.pixel = pixel.map { $0.intValue }
        self.color = color.map { $0.intValue }
        tiles = rawTiles.map { tile -> [Int]? in
            guard let channels = tile as? [NSNumber], channels.count == 4 else { return nil }
            return channels.map { $0.intValue }
        }
        self.extent = extent.intValue
        self.text = text; self.transparent = transparent; accessibleLabel = label
    }

    /// Top-left of the loupe circle beside `cursor` (y-down points inside a
    /// viewport of `size`), flipped near the edges as shipping does.
    static func position(cursor: CGPoint, viewport size: CGSize) -> CGPoint? {
        // Matches `captures_app::editor_image_background::wand_loupe_position`
        // directly in Swift to avoid JSON FFI round-trips at 120 Hz wand hover.
        let cx = Double(cursor.x), cy = Double(cursor.y)
        let vw = Double(size.width), vh = Double(size.height)
        guard cx.isFinite, cy.isFinite, vw.isFinite, vh.isFinite else { return nil }
        let loupeSize = 84.0, offset = 18.0, margin = 8.0
        var left = cx + offset
        var top = cy + offset
        if left + loupeSize > vw - margin {
            left = cx - offset - loupeSize
        }
        if top + loupeSize > vh - margin {
            top = cy - offset - loupeSize
        }
        return CGPoint(
            x: max(min(left, vw - loupeSize - margin), margin),
            y: max(min(top, vh - loupeSize - margin), margin))
    }
}

/// Shipping `BrushPreview` geometry (`editor_chrome::draw_preview::brush`) in
/// the SVG's 160 × 72 view box. Drawing tools show no sample (shipping #1076).
struct NativeDrawToolPreview: Equatable {
    struct Brush: Equatable {
        let center: CGPoint
        let radius: CGFloat
        /// Opaque out to this fraction of the radius, then clear at the rim.
        let hardStop: CGFloat
    }

    let label: String
    let brush: Brush

    init?(_ value: [String: Any]) {
        guard let label = value["label"] as? String, let raw = value["brush"] as? [String: Any],
              let center = previewPoint(raw["center"]), let radius = previewNumber(raw["radius"]),
              let hardStop = previewNumber(raw["hard_stop"]) else { return nil }
        self.label = label
        brush = Brush(center: center, radius: radius, hardStop: hardStop)
    }

    /// Erase/Restore brush dab.
    static func brush(size: Double, softness: Double) -> NativeDrawToolPreview? {
        (EditorChrome.request(["operation": "brush_preview", "size": size, "softness": softness])
            as? [String: Any]).flatMap { NativeDrawToolPreview($0) }
    }
}

/// Drives a looping canvas-edge effect: redraws `view` at 60 Hz while the
/// effect runs, the view is in a window and motion is not reduced.
final class NativeEdgeEffectClock {
    private weak var view: NSView?
    private var timer: Timer?
    private(set) var started: CFTimeInterval?
    var reducedMotion: () -> Bool = { NativeMotion.reduceMotion }

    private let park = OcclusionPark()

    init(view: NSView) { self.view = view }

    deinit { timer?.invalidate() }

    var isAnimating: Bool { timer != nil || park.isParked }

    /// Seconds since the effect started, or 0 while idle.
    var elapsed: Double { started.map { CACurrentMediaTime() - $0 } ?? 0 }

    /// Start (keeping an existing start time) or stop the loop.
    func update(running: Bool) {
        guard running else { started = nil; stop(); return }
        if started == nil { started = CACurrentMediaTime() }
        guard timer == nil, view?.window != nil, !reducedMotion() else { return }
        park.cancel()
        let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] timer in
            guard let self, let view = self.view, let window = view.window, !self.reducedMotion() else {
                timer.invalidate()
                self?.stop(); return
            }
            guard window.occlusionState.contains(.visible) else {
                // Keep `started`, so the loop resumes in phase.
                timer.invalidate(); self.timer = nil
                self.park.park(on: window) { [weak self] in
                    guard let self, self.started != nil else { return }
                    self.update(running: true)
                }
                return
            }
            guard !view.isHiddenOrHasHiddenAncestor else {
                timer.invalidate(); self.timer = nil
                return
            }
            view.needsDisplay = true
        }
        timer.tolerance = 0.004
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    func stop() {
        timer?.invalidate(); timer = nil
        park.cancel()
    }
}

/// Interstellar / photon-horizon canvas-edge light shared by Expand canvas,
/// Image drop, and Trim edges: an incandescent white-hot core filament fading
/// smoothly outward through layered elliptical optical coronas and drifting
/// accretion embers. Under reduced motion, particles are omitted and the
/// luminous horizon holds still.
enum NativeEdgeEffects {
    private static let srgbSpace = CGColorSpace(name: CGColorSpace.sRGB)
    private static let sheathMask: CGGradient? = srgbSpace.flatMap { space in
        CGGradient(colorsSpace: space,
                   colors: [0.0, 0.65, 1.0, 1.0, 0.65, 0.0].map { NSColor(white: 0, alpha: $0).cgColor } as CFArray,
                   locations: [0.0, 0.08, 0.25, 0.75, 0.92, 1.0])
    }

    struct HorizonPalette: Equatable {
        let hot: (CGFloat, CGFloat, CGFloat)
        let bright: (CGFloat, CGFloat, CGFloat)
        let mid: (CGFloat, CGFloat, CGFloat)
        let deep: (CGFloat, CGFloat, CGFloat)

        static func == (lhs: HorizonPalette, rhs: HorizonPalette) -> Bool {
            lhs.hot == rhs.hot && lhs.bright == rhs.bright && lhs.mid == rhs.mid && lhs.deep == rhs.deep
        }
    }

    struct HorizonParticlePose: Equatable {
        let along: CGFloat
        let outward: CGFloat
        let radius: CGFloat
        let alpha: CGFloat
    }

    /// Opacity of a looping catalog animation, 1 when it does not run.
    static func loopOpacity(_ name: String, at elapsed: Double, tokens: Tokens?, reduced: Bool) -> CGFloat {
        guard !reduced, let tokens else { return 1 }
        return CGFloat(NativeMotion.poseRepeating(name, at: elapsed, tokens: tokens, reduced: false)?.opacity ?? 1)
    }

    /// True when `tokens` represents a dark appearance (default true when nil).
    static func isDark(_ tokens: Tokens?) -> Bool {
        guard let tokens, let rgb = tokens.color("text").usingColorSpace(.sRGB) else { return true }
        return rgb.brightnessComponent > 0.5
    }

    private static func mixRGB(_ a: (CGFloat, CGFloat, CGFloat),
                               _ b: (CGFloat, CGFloat, CGFloat),
                               _ t: CGFloat) -> (CGFloat, CGFloat, CGFloat) {
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t, a.2 + (b.2 - a.2) * t)
    }

    private static func srgb(_ rgb: (CGFloat, CGFloat, CGFloat), _ alpha: CGFloat) -> CGColor {
        NSColor(srgbRed: rgb.0, green: rgb.1, blue: rgb.2, alpha: max(0, min(1, alpha))).cgColor
    }

    /// Incandescent photon-horizon palette matching `editor_canvas::horizon_palette`.
    static func horizonPalette(_ accent: NSColor, dark: Bool) -> HorizonPalette {
        let rgb = accent.usingColorSpace(.sRGB) ?? accent
        let mid = (rgb.redComponent, rgb.greenComponent, rgb.blueComponent)
        let warmWhite: (CGFloat, CGFloat, CGFloat) = (1, 0.99, 0.96)
        let softWhite: (CGFloat, CGFloat, CGFloat) = (1, 0.98, 0.94)
        return HorizonPalette(
            hot: mixRGB(mid, warmWhite, dark ? 0.84 : 0.65),
            bright: mixRGB(mid, softWhite, dark ? 0.36 : 0.16),
            mid: mid,
            deep: dark ? mixRGB(mid, (0, 0, 0), 0.24) : mid
        )
    }

    private static func hash01(_ n: UInt32) -> Double {
        var x = n &* 747_796_405 &+ 2_891_336_453
        x = ((x >> ((x >> 28) &+ 4)) ^ x) &* 277_803_737
        x = (x >> 22) ^ x
        return Double(x) / 4_294_967_296.0
    }

    /// Deterministic accretion ember pose matching `editor_canvas::horizon_particle_pose`.
    static func particlePose(index: Int, elapsed: Double, edgeLength: CGFloat, depth: CGFloat,
                             intensity: CGFloat, dark: Bool) -> HorizonParticlePose? {
        guard elapsed.isFinite, edgeLength > 1, depth > 1, intensity > 0.001 else { return nil }
        let i = UInt32(truncatingIfNeeded: index)
        let u1 = hash01(i &* 17 &+ 3)
        let u2 = hash01(i &* 31 &+ 7)
        let centered = (u1 + u2 - 1.0) * 0.94
        let duration = 1.6 + hash01(i &* 43 &+ 11) * 1.9
        let t = max(0, elapsed) + hash01(i &* 59 &+ 19) * duration
        let phase = t.truncatingRemainder(dividingBy: duration) / duration
        let moved = 1.0 - pow(1.0 - phase, 2.1)
        let edgeFalloff = max(0.35, cos(centered * .pi * 0.5))
        let travel = Double(depth) * (0.45 + hash01(i &* 71 &+ 23) * 0.72) * edgeFalloff
        let outward = 2.0 + travel * moved
        let driftDir = (centered >= 0 ? 1.0 : -1.0) * (0.4 + 0.6 * abs(centered))
        let sway = sin(phase * .pi * 1.5 + hash01(i &* 89 &+ 5) * .pi * 2.0) * 4.5
        let along = centered * Double(edgeLength) * 0.5 + driftDir * 16.0 * moved * moved + sway * moved
        let fadeIn = min(1.0, phase / 0.14)
        let fadeOut = pow(max(0.0, 1.0 - max(0.0, (phase - 0.18) / 0.82)), 1.65)
        let twinkle = 0.72 + 0.28 * sin(elapsed * (4.0 + hash01(i &* 97 &+ 13) * 5.0) + Double(i) * 2.1)
        let alpha = fadeIn * fadeOut * twinkle * Double(intensity) * (dark ? 0.95 : 0.85)
        guard alpha >= 0.015 else { return nil }
        let sizeSeed = hash01(i &* 107 &+ 29)
        let baseR = sizeSeed > 0.80 ? (2.2 + (sizeSeed - 0.80) * 6.0) : (0.9 + sizeSeed * 1.3)
        let radius = max(1.2, baseR * (2.6 - 0.8 * moved))
        return HorizonParticlePose(along: CGFloat(along), outward: CGFloat(outward),
                                   radius: CGFloat(radius), alpha: CGFloat(alpha))
    }

    /// Non-overlapping margin strips inside `grown` that lie outside `canvas`
    /// (top, bottom, left, right), matching `editor_canvas::expand_extension_strips`.
    static func extensionStrips(grown: CGRect, canvas: CGRect) -> [CGRect] {
        let eps: CGFloat = 0.5
        var strips: [CGRect] = []
        if grown.minY < canvas.minY - eps {
            strips.append(CGRect(x: grown.minX, y: grown.minY,
                                 width: grown.width, height: canvas.minY - grown.minY))
        }
        if grown.maxY > canvas.maxY + eps {
            strips.append(CGRect(x: grown.minX, y: canvas.maxY,
                                 width: grown.width, height: grown.maxY - canvas.maxY))
        }
        let midTop = max(grown.minY, canvas.minY)
        let midBottom = min(grown.maxY, canvas.maxY)
        if midBottom > midTop + eps {
            if grown.minX < canvas.minX - eps {
                strips.append(CGRect(x: grown.minX, y: midTop,
                                     width: canvas.minX - grown.minX, height: midBottom - midTop))
            }
            if grown.maxX > canvas.maxX + eps {
                strips.append(CGRect(x: canvas.maxX, y: midTop,
                                     width: grown.maxX - canvas.maxX, height: midBottom - midTop))
            }
        }
        return strips
    }

    /// Depth of the image-drop horizon aura on a target `across` points deep.
    static func dropHorizonDepth(across: CGFloat) -> CGFloat {
        guard across > 0 else { return 0 }
        let paint = NativeEditorPreviewPaint.self
        let minDepth = paint.snap("horizon_min_depth", 44)
        let maxDepth = paint.snap("horizon_depth", 92)
        let fraction = paint.snap("horizon_fraction", 0.42)
        return min(maxDepth, max(minDepth, across * fraction))
    }

    /// Draw the Interstellar photon-horizon light field and drifting accretion
    /// embers outward from one `edge` of `target`.
    static func drawHorizonEdge(_ context: CGContext, target: CGRect, edge: NativeCanvasExpand.Edge,
                                accent: NSColor, depth: CGFloat, intensity: CGFloat,
                                elapsed: Double, dark: Bool, reduced: Bool, particles: Bool) {
        let len = (edge == .top || edge == .bottom) ? target.width : target.height
        guard len > 1, depth > 1, intensity > 0.001, let space = srgbSpace else { return }

        let pal = horizonPalette(accent, dark: dark)
        let breathe: CGFloat = reduced ? 1 : CGFloat(0.92 + 0.08 * sin(elapsed * 2.0 * .pi / 2.2))
        let strength = max(0, min(1, intensity * breathe))
        let half = len * 0.5
        let blendMode: CGBlendMode = dark ? .plusLighter : .normal
        let alphaScale: CGFloat = dark ? 1.0 : 0.88

        context.saveGState()
        switch edge {
        case .top:
            context.translateBy(x: target.midX, y: target.minY)
            context.scaleBy(x: 1, y: -1)
        case .bottom:
            context.translateBy(x: target.midX, y: target.maxY)
        case .right:
            context.translateBy(x: target.maxX, y: target.midY)
            context.rotate(by: -.pi / 2)
        case .left:
            context.translateBy(x: target.minX, y: target.midY)
            context.rotate(by: .pi / 2)
        }

        // 1-3. Layered elliptical optical coronas clipped to the outward half-plane.
        context.saveGState()
        context.clip(to: CGRect(x: -half * 1.22, y: -3, width: len * 1.22, height: depth * 1.25 + 3))
        context.setBlendMode(blendMode)

        func drawEllipseAura(rx: CGFloat, ry: CGFloat, offsetY: CGFloat = 0,
                             colors: [CGColor], locations: [CGFloat]) {
            guard rx > 0.5, ry > 0.5,
                  let grad = CGGradient(colorsSpace: space, colors: colors as CFArray, locations: locations)
            else { return }
            context.saveGState()
            if offsetY != 0 { context.translateBy(x: 0, y: offsetY) }
            context.scaleBy(x: rx, y: ry)
            context.drawRadialGradient(grad, startCenter: .zero, startRadius: 0,
                                       endCenter: .zero, endRadius: 1, options: [])
            context.restoreGState()
        }

        // Deep atmospheric corona
        drawEllipseAura(
            rx: half * 1.15, ry: depth * 1.15,
            colors: [
                srgb(pal.bright, 0.36 * strength * alphaScale),
                srgb(pal.mid, 0.22 * strength * alphaScale),
                srgb(pal.mid, 0.095 * strength * alphaScale),
                srgb(pal.deep, 0.03 * strength * alphaScale),
                srgb(pal.deep, 0),
            ],
            locations: [0.0, 0.22, 0.48, 0.74, 1.0]
        )

        // Inner accretion disk glow
        drawEllipseAura(
            rx: half * 1.02, ry: depth * 0.44,
            colors: [
                srgb(pal.hot, 0.46 * strength * alphaScale),
                srgb(pal.bright, 0.28 * strength * alphaScale),
                srgb(pal.mid, 0.08 * strength * alphaScale),
                srgb(pal.mid, 0),
            ],
            locations: [0.0, 0.25, 0.58, 1.0]
        )

        // Tight gravitational-lensing arch
        drawEllipseAura(
            rx: half * 0.88, ry: depth * 0.16, offsetY: 2,
            colors: [
                srgb(pal.hot, 0.55 * strength * alphaScale),
                srgb(pal.bright, 0.22 * strength * alphaScale),
                srgb(pal.mid, 0.05 * strength * alphaScale),
                srgb(pal.mid, 0),
            ],
            locations: [0.0, 0.35, 0.72, 1.0]
        )
        context.restoreGState()

        // 4. Tapered silky optical sheath + razor-hot incandescent core filament.
        if let sheath = CGGradient(
            colorsSpace: space,
            colors: [
                srgb(pal.mid, 0),
                srgb(pal.bright, 0.42 * strength),
                srgb(pal.hot, 0.72 * strength),
                srgb(pal.bright, 0.32 * strength),
                srgb(pal.mid, 0),
            ] as CFArray,
            locations: [0.0, 0.34, 0.44, 0.58, 1.0]
        ), let mask = sheathMask {
            context.saveGState()
            context.setBlendMode(blendMode)
            context.clip(to: CGRect(x: -half, y: -5, width: len, height: 13))
            context.beginTransparencyLayer(auxiliaryInfo: nil)
            context.drawLinearGradient(sheath, start: CGPoint(x: 0, y: -5), end: CGPoint(x: 0, y: 8), options: [])
            context.setBlendMode(.destinationIn)
            context.drawLinearGradient(mask, start: CGPoint(x: -half, y: 0), end: CGPoint(x: half, y: 0), options: [])
            context.endTransparencyLayer()
            context.restoreGState()
        }

        if !dark, let rim = CGGradient(
            colorsSpace: space,
            colors: [
                srgb(pal.deep, 0),
                srgb(pal.deep, 0.45 * strength),
                srgb(pal.deep, 0.45 * strength),
                srgb(pal.deep, 0),
            ] as CFArray,
            locations: [0.0, 0.10, 0.90, 1.0]
        ) {
            context.saveGState()
            context.setLineWidth(3.0)
            context.setLineCap(.round)
            context.move(to: CGPoint(x: -half, y: 0))
            context.addLine(to: CGPoint(x: half, y: 0))
            context.replacePathWithStrokedPath()
            context.clip()
            context.drawLinearGradient(rim, start: CGPoint(x: -half, y: 0), end: CGPoint(x: half, y: 0), options: [])
            context.restoreGState()
        }

        if let core = CGGradient(
            colorsSpace: space,
            colors: [
                srgb(pal.mid, 0),
                srgb(pal.bright, 0.85 * strength),
                srgb(pal.hot, 0.98 * strength),
                srgb((1, 0.995, 0.98), strength),
                srgb(pal.hot, 0.98 * strength),
                srgb(pal.bright, 0.85 * strength),
                srgb(pal.mid, 0),
            ] as CFArray,
            locations: [0.0, 0.07, 0.28, 0.50, 0.72, 0.93, 1.0]
        ) {
            context.saveGState()
            context.setBlendMode(blendMode)
            context.setLineWidth(1.8)
            context.setLineCap(.round)
            context.move(to: CGPoint(x: -half, y: 0))
            context.addLine(to: CGPoint(x: half, y: 0))
            context.replacePathWithStrokedPath()
            context.clip()
            context.drawLinearGradient(core, start: CGPoint(x: -half, y: 0), end: CGPoint(x: half, y: 0), options: [])
            context.restoreGState()
        }

        // 5. Fine glowing accretion embers & micro-motes drifting outward along curved orbital paths.
        if particles && !reduced {
            let count = max(1, Int(NativeEditorPreviewPaint.snap("particle_count", 34)))
            context.saveGState()
            context.setBlendMode(blendMode)
            for index in 0..<count {
                guard let pose = particlePose(index: index, elapsed: elapsed, edgeLength: len,
                                              depth: depth, intensity: intensity, dark: dark)
                else { continue }
                let moteColors: [CGColor] = dark
                    ? [srgb((1, 0.995, 0.97), pose.alpha),
                       srgb(pal.hot, pose.alpha * 0.75),
                       srgb(pal.mid, pose.alpha * 0.26),
                       srgb(pal.mid, 0)]
                    : [srgb(pal.hot, pose.alpha),
                       srgb(pal.mid, pose.alpha * 0.82),
                       srgb(pal.deep, pose.alpha * 0.26),
                       srgb(pal.mid, 0)]
                let locations: [CGFloat] = dark ? [0.0, 0.24, 0.52, 1.0] : [0.0, 0.28, 0.58, 1.0]
                guard let mote = CGGradient(colorsSpace: space, colors: moteColors as CFArray,
                                            locations: locations)
                else { continue }
                let center = CGPoint(x: pose.along, y: pose.outward)
                context.drawRadialGradient(mote, startCenter: center, startRadius: 0,
                                           endCenter: center, endRadius: pose.radius, options: [])
            }
            context.restoreGState()
        }

        context.restoreGState()
    }

    /// Image-drop photon-horizon edge cue.
    static func drawDropEdge(_ context: CGContext, target: CGRect, edge: NativeCanvasExpand.Edge,
                             accent: NSColor, tokens: Tokens?, elapsed: Double, reduced: Bool) {
        let across = (edge == .top || edge == .bottom) ? target.height : target.width
        let depth = dropHorizonDepth(across: across)
        drawHorizonEdge(context, target: target, edge: edge, accent: accent, depth: depth,
                        intensity: 1, elapsed: elapsed, dark: isDark(tokens), reduced: reduced, particles: true)
    }

    /// Expand canvas photon-horizon edge cue.
    static func drawExpandEdge(_ context: CGContext, target: CGRect, edge: NativeCanvasExpand.Edge,
                               accent: NSColor, tokens: Tokens?, intensity: CGFloat,
                               elapsed: Double, reduced: Bool, particles: Bool) {
        let depth = NativeEditorPreviewPaint.expand("horizon_depth", 68)
        drawHorizonEdge(context, target: target, edge: edge, accent: accent, depth: depth,
                        intensity: intensity, elapsed: elapsed, dark: isDark(tokens),
                        reduced: reduced, particles: particles)
    }
}

/// Shipping `.screenshot-canvas-trim-hint`, shown while Trim edges is hovered
/// or focused: red-tinted discarded margins, a dashed outline of the kept
/// area, and pulsing cut edges with blooms and particles. Under reduced
/// motion it is static and particle-free. Never takes pointer events.
final class EditorTrimPreviewView: NSView {
    override var isFlipped: Bool { true }
    var imageRect: () -> NSRect = { .zero }
    var canvasSize = NSSize.zero
    var reducedMotion: () -> Bool = { NativeMotion.reduceMotion }
    private var tokens: Tokens { didSet { needsDisplay = true } }
    private var trimStarted: CFTimeInterval?
    private var trimTimer: Timer?
    /// Non-nil while the preview shows.
    var trimPreview: NativeTrimPreview? {
        didSet {
            isHidden = trimPreview == nil
            if trimPreview == nil {
                stopAnimating()
            } else if oldValue == nil {
                trimStarted = CACurrentMediaTime()
            }
            startAnimatingIfNeeded()
            needsDisplay = true
        }
    }
    /// True while the breathing hint schedules redraws.
    var isAnimating: Bool { trimTimer != nil || trimPark.isParked }
    private let trimPark = OcclusionPark()

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        isHidden = true
        setAccessibilityElement(false)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    deinit { trimTimer?.invalidate() }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil { stopAnimating() } else { startAnimatingIfNeeded() }
    }

    override func viewDidUnhide() {
        super.viewDidUnhide()
        startAnimatingIfNeeded()
    }

    private func startAnimatingIfNeeded() {
        guard trimPreview != nil, trimTimer == nil, window != nil,
              !isHiddenOrHasHiddenAncestor, !reducedMotion() else { return }
        trimPark.cancel()
        let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] timer in
            guard let self, self.trimPreview != nil, let window = self.window, !self.reducedMotion() else {
                timer.invalidate()
                self?.stopAnimating(); return
            }
            guard window.occlusionState.contains(.visible) else {
                timer.invalidate(); self.trimTimer = nil
                self.trimPark.park(on: window) { [weak self] in self?.startAnimatingIfNeeded() }
                return
            }
            guard !self.isHiddenOrHasHiddenAncestor else {
                timer.invalidate(); self.trimTimer = nil
                return
            }
            self.needsDisplay = true
        }
        timer.tolerance = 0.004
        RunLoop.main.add(timer, forMode: .common)
        trimTimer = timer
    }

    private func stopAnimating() {
        trimTimer?.invalidate(); trimTimer = nil
        trimPark.cancel()
    }

    func project(_ rect: CGRect) -> CGRect {
        let image = imageRect()
        guard canvasSize.width > 0, canvasSize.height > 0 else { return .zero }
        let scale = image.width / canvasSize.width
        return CGRect(x: image.minX + rect.minX * scale, y: image.minY + rect.minY * scale,
                      width: rect.width * scale, height: rect.height * scale)
    }

    /// The breathing loops' opacities `elapsed` seconds in. They have no fill
    /// mode, so under reduced motion each element rests on its own style (1).
    func breathing(at elapsed: Double, reduced: Bool) -> (region: CGFloat, keep: CGFloat, edge: CGFloat) {
        guard !reduced else { return (1, 1, 1) }
        func opacity(_ name: String) -> CGFloat {
            CGFloat(NativeMotion.poseRepeating(name, at: elapsed, tokens: tokens, reduced: false)?.opacity ?? 1)
        }
        return (opacity("trim_region_breathe"), opacity("trim_keep_breathe"), opacity("trim_edge_pulse"))
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard let trimPreview, let context = NSGraphicsContext.current?.cgContext else { return }
        let reduced = reducedMotion()
        let elapsed = CACurrentMediaTime() - (trimStarted ?? CACurrentMediaTime())
        let pose = breathing(at: elapsed, reduced: reduced)
        let paint = NativeEditorPreviewPaint.self
        for region in trimPreview.regions {
            let rect = project(region)
            paint.trimColor(paint.trim("region_alpha", 0.12) * pose.region).setFill()
            NSBezierPath(rect: rect).fill()
        }
        let keep = project(trimPreview.keep)
        let radius = paint.trim("keep_radius", 2)
        let keepWidth = paint.trim("keep_width", 1.25)
        let keepInset = keepWidth / 2
        let keepRect = keep.insetBy(dx: keepInset, dy: keepInset)
        if keepRect.width > 0, keepRect.height > 0 {
            let outline = NSBezierPath(roundedRect: keepRect,
                                       xRadius: max(0, radius - keepInset), yRadius: max(0, radius - keepInset))
            outline.lineWidth = keepWidth
            outline.lineCapStyle = .round
            outline.setLineDash([5, 4], count: 2, phase: 0)
            paint.trimColor(paint.trim("keep_alpha", 0.55) * pose.keep).setStroke()
            outline.stroke()
        }

        let depth = paint.trim("horizon_depth", 74)
        let dark = NativeEdgeEffects.isDark(tokens)
        let red = paint.trimColor(1)
        for edge in trimPreview.edges {
            NativeEdgeEffects.drawHorizonEdge(context, target: keep, edge: edge, accent: red,
                                              depth: depth, intensity: pose.edge, elapsed: elapsed,
                                              dark: dark, reduced: reduced, particles: true)
        }
    }
}

/// Shipping `WandColorLoupe`: a magnified circle of natural pixels beside the
/// crosshair with a swatch and hex pill below. Never takes pointer events.
final class EditorWandLoupeView: NSView {
    override var isFlipped: Bool { true }
    private var tokens: Tokens { didSet { needsDisplay = true } }
    private(set) var loupe: NativeWandLoupe?
    static var diameter: CGFloat { NativeEditorPreviewPaint.wandLoupe("size", 84) }
    /// Room around the circle for the drop shadow and the pill below.
    static let margin: CGFloat = 28

    init(tokens: Tokens) {
        self.tokens = tokens
        let side = Self.diameter + 2 * Self.margin
        super.init(frame: NSRect(x: 0, y: 0, width: max(side, 150), height: side + 12))
        isHidden = true
        setAccessibilityElement(true)
        setAccessibilityRole(.helpTag)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    /// The circle's frame in this view.
    var circleRect: CGRect {
        CGRect(x: (bounds.width - Self.diameter) / 2, y: Self.margin / 2,
               width: Self.diameter, height: Self.diameter)
    }

    /// Show `value` with the circle's top-left at `origin` in the superview.
    func show(_ value: NativeWandLoupe, circleOrigin origin: CGPoint) {
        loupe = value
        let circle = circleRect
        setFrameOrigin(NSPoint(x: origin.x - circle.minX, y: origin.y - circle.minY))
        setAccessibilityLabel(value.accessibleLabel)
        isHidden = false
        needsDisplay = true
    }

    func hide() {
        loupe = nil
        isHidden = true
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard let loupe else { return }
        let circle = circleRect
        let oval = NSBezierPath(ovalIn: circle)
        // `drop-shadow(0 8px 18px rgba(0, 0, 0, 0.42))`.
        NSGraphicsContext.saveGraphicsState()
        let shadow = NSShadow()
        shadow.shadowColor = NSColor(white: 0, alpha: 0.42)
        shadow.shadowBlurRadius = 18
        shadow.shadowOffset = NSSize(width: 0, height: -8)
        shadow.set()
        NSColor.white.setFill(); oval.fill()
        NSGraphicsContext.restoreGraphicsState()

        NSGraphicsContext.saveGraphicsState()
        oval.addClip()
        let checker = NativeEditorPreviewPaint.wandLoupe("checker_cell", 6)
        let columns = Int(ceil(circle.width / checker))
        for row in 0..<columns {
            for column in 0..<columns {
                NativeEditorPreviewPaint.loupeChecker(dark: (row + column) % 2 == 0).setFill()
                NSRect(x: circle.minX + CGFloat(column) * checker, y: circle.minY + CGFloat(row) * checker,
                       width: checker, height: checker).fill()
            }
        }
        let extent = max(1, loupe.extent)
        let cell = circle.width / CGFloat(extent)
        for (index, tile) in loupe.tiles.enumerated() {
            guard let tile, tile.count == 4, tile[3] > 0 else { continue }
            NSColor(srgbRed: CGFloat(tile[0]) / 255, green: CGFloat(tile[1]) / 255,
                    blue: CGFloat(tile[2]) / 255, alpha: CGFloat(tile[3]) / 255).setFill()
            NSRect(x: circle.minX + CGFloat(index % extent) * cell, y: circle.minY + CGFloat(index / extent) * cell,
                   width: cell, height: cell).fill()
        }
        // Grid between source pixels.
        let hairline = 1 / max(1, window?.backingScaleFactor ?? 1)
        let grid = NSBezierPath()
        for index in 1..<extent {
            let offset = CGFloat(index) * cell
            grid.move(to: NSPoint(x: circle.minX + offset, y: circle.minY))
            grid.line(to: NSPoint(x: circle.minX + offset, y: circle.maxY))
            grid.move(to: NSPoint(x: circle.minX, y: circle.minY + offset))
            grid.line(to: NSPoint(x: circle.maxX, y: circle.minY + offset))
        }
        grid.lineWidth = hairline
        NSColor(white: 0, alpha: NativeEditorPreviewPaint.wandLoupe("grid_alpha", 0.18)).setStroke()
        grid.stroke()
        // The keyed centre sample.
        let center = CGFloat(extent / 2) * cell
        let inner = NSBezierPath(rect: NSRect(x: circle.minX + center + 0.5, y: circle.minY + center + 0.5,
                                              width: cell - 1, height: cell - 1))
        inner.lineWidth = 1.5
        NSColor(white: 1, alpha: 0.95).setStroke(); inner.stroke()
        let outer = NSBezierPath(rect: NSRect(x: circle.minX + center, y: circle.minY + center,
                                              width: cell, height: cell))
        outer.lineWidth = 1
        NSColor(white: 0, alpha: 0.55).setStroke(); outer.stroke()
        NSGraphicsContext.restoreGraphicsState()

        // `.screenshot-wand-loupe-rim`.
        let rim = NSBezierPath(ovalIn: circle.insetBy(dx: 1, dy: 1))
        rim.lineWidth = 2
        NSColor(white: 1, alpha: 0.92).setStroke(); rim.stroke()
        let outline = NSBezierPath(ovalIn: circle.insetBy(dx: -0.5, dy: -0.5))
        outline.lineWidth = 1
        NSColor(white: 0, alpha: 0.55).setStroke(); outline.stroke()
        let inset = NSBezierPath(ovalIn: circle.insetBy(dx: 2.5, dy: 2.5))
        inset.lineWidth = 1
        NSColor(white: 0, alpha: 0.28).setStroke(); inset.stroke()

        // `.screenshot-wand-loupe-meta`: swatch and hex in a glass pill.
        let font = NSFont.capturesMonoDigits(ofSize: tokens.number("text-sm"), weight: .medium)
        let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: tokens.color("glass-text")]
        let text = loupe.text as NSString
        let textSize = text.size(withAttributes: attributes)
        let swatch: CGFloat = 14
        let gap = tokens.number("s-3")
        let pillSize = CGSize(width: 4 + swatch + gap + ceil(textSize.width) + 7,
                              height: max(swatch, ceil(textSize.height)) + 6)
        let pill = CGRect(x: circle.midX - pillSize.width / 2,
                          y: circle.maxY + NativeEditorPreviewPaint.wandLoupe("meta_gap", 6),
                          width: pillSize.width, height: pillSize.height)
        let plate = NSBezierPath(roundedRect: pill, xRadius: pill.height / 2, yRadius: pill.height / 2)
        tokens.color("glass-strong").setFill(); plate.fill()
        plate.lineWidth = 1
        tokens.color("glass-border").setStroke(); plate.stroke()
        let chip = CGRect(x: pill.minX + 4, y: pill.midY - swatch / 2, width: swatch, height: swatch)
        let chipPath = NSBezierPath(ovalIn: chip)
        if loupe.transparent {
            NSGraphicsContext.saveGraphicsState()
            chipPath.addClip()
            for row in 0..<3 {
                for column in 0..<3 {
                    NativeEditorPreviewPaint.loupeChecker(dark: (row + column) % 2 == 0).setFill()
                    NSRect(x: chip.minX + CGFloat(column) * swatch / 3, y: chip.minY + CGFloat(row) * swatch / 3,
                           width: swatch / 3, height: swatch / 3).fill()
                }
            }
            NSGraphicsContext.restoreGraphicsState()
        } else if loupe.color.count == 4 {
            NSColor(srgbRed: CGFloat(loupe.color[0]) / 255, green: CGFloat(loupe.color[1]) / 255,
                    blue: CGFloat(loupe.color[2]) / 255, alpha: 1).setFill()
            chipPath.fill()
        }
        chipPath.lineWidth = 1
        NSColor(white: 1, alpha: 0.55).setStroke(); chipPath.stroke()
        text.draw(at: CGPoint(x: chip.maxX + gap, y: pill.midY - textSize.height / 2), withAttributes: attributes)
    }
}

/// Shipping `.screenshot-draw-preview-brush`: an 88 pt checkerboard card
/// showing the Erase/Restore brush dab.
final class EditorDrawToolPreviewView: NSView {
    override var isFlipped: Bool { true }
    private var tokens: Tokens { didSet { needsDisplay = true } }
    private(set) var sample: NativeDrawToolPreview?
    static var height: CGFloat { NativeEditorPreviewPaint.drawPreview("height", 88) }

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: NSRect(x: 0, y: 0, width: 252, height: Self.height))
        setAccessibilityElement(true)
        setAccessibilityRole(.image)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    func update(_ value: NativeDrawToolPreview?) {
        sample = value
        setAccessibilityLabel(value?.label)
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        let radius = tokens.number("r-md")
        let card = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        NSGraphicsContext.saveGraphicsState()
        card.addClip()
        tokens.color("canvas-checker-b").setFill(); bounds.fill()
        tokens.color("canvas-checker-a").setFill()
        let square = NativeEditorPreviewPaint.drawPreview("checker", 8)
        let columns = Int(ceil(bounds.width / square)), rows = Int(ceil(bounds.height / square))
        for row in 0..<rows {
            for column in 0..<columns where (row + column) % 2 == 0 {
                NSRect(x: CGFloat(column) * square, y: CGFloat(row) * square, width: square, height: square).fill()
            }
        }
        if let brush = sample?.brush, let context = NSGraphicsContext.current?.cgContext,
           let space = CGColorSpace(name: CGColorSpace.sRGB) {
            let inner = bounds.insetBy(dx: 1, dy: 1)
            let scale = min(inner.width / 160, inner.height / 72)
            let center = CGPoint(x: inner.minX + (inner.width - 160 * scale) / 2 + brush.center.x * scale,
                                 y: inner.minY + (inner.height - 72 * scale) / 2 + brush.center.y * scale)
            // Radial gradient in `--solid`: opaque to the hard stop, clear at the rim.
            let solid = tokens.color("solid")
            let colors = [solid.withAlphaComponent(1).cgColor, solid.withAlphaComponent(1).cgColor,
                          solid.withAlphaComponent(0).cgColor] as CFArray
            if let gradient = CGGradient(colorsSpace: space, colors: colors,
                                         locations: [0, min(max(brush.hardStop, 0), 1), 1]) {
                context.drawRadialGradient(gradient, startCenter: center, startRadius: 0, endCenter: center,
                                           endRadius: brush.radius * scale, options: [])
            }
        }
        NSGraphicsContext.restoreGraphicsState()
        card.lineWidth = 1
        tokens.color("border-subtle").setStroke(); card.stroke()
    }
}

/// Shipping `.screenshot-property-actions button.primary.cta-pulse`: an accent
/// halo behind Apply crop that swells and fades every 2.4 s while a crop is
/// staged, resting invisible under reduced motion. Sits behind its button in
/// the same superview and never takes pointer events.
final class EditorCtaHalo: NSView {
    override var isFlipped: Bool { true }
    private var tokens: Tokens { didSet { needsDisplay = true } }
    private var haloStarted: CFTimeInterval?
    private var haloTimer: Timer?
    var reducedMotion: () -> Bool = { NativeMotion.reduceMotion }
    /// Room around the button for the full-strength ring.
    static let outset: CGFloat = 8
    static var spread: CGFloat { ctaMetric("spread", 5) }
    static var alpha: CGFloat { ctaMetric("alpha", 0.22) }

    private static let catalog = (try? SettingsBridge().request(["operation": "motion"]))?["motion"] as? [String: Any]
    private static func ctaMetric(_ key: String, _ fallback: CGFloat) -> CGFloat {
        previewNumber((catalog?["editor_cta"] as? [String: Any])?[key]) ?? fallback
    }

    var pulsing = false {
        didSet {
            guard pulsing != oldValue else { return }
            if pulsing { haloStarted = CACurrentMediaTime() } else { stopPulse() }
            startPulseIfNeeded()
            needsDisplay = true
        }
    }
    /// True while the halo schedules redraws.
    var isAnimating: Bool { haloTimer != nil || haloPark.isParked }
    private let haloPark = OcclusionPark()

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        setAccessibilityElement(false)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    deinit { haloTimer?.invalidate() }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        if window == nil {
            haloTimer?.invalidate(); haloTimer = nil
            haloPark.cancel()
        } else {
            startPulseIfNeeded()
        }
    }

    /// Place the halo around `button` (same superview).
    func surround(_ button: NSView) {
        frame = button.frame.insetBy(dx: -Self.outset, dy: -Self.outset)
    }

    /// The ring's spread and strength `elapsed` seconds into the loop.
    func halo(at elapsed: Double, reduced: Bool) -> (spread: CGFloat, opacity: CGFloat) {
        guard pulsing else { return (0, 0) }
        let pose = NativeMotion.poseRepeating("editor_cta_pulse", at: elapsed, tokens: tokens, reduced: reduced)
        let opacity = CGFloat(pose?.opacity ?? 0)
        return (Self.spread * opacity, opacity)
    }

    override func viewDidUnhide() {
        super.viewDidUnhide()
        startPulseIfNeeded()
    }

    private func startPulseIfNeeded() {
        guard pulsing, haloTimer == nil, window != nil,
              !isHiddenOrHasHiddenAncestor, !reducedMotion() else { return }
        haloPark.cancel()
        let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] timer in
            guard let self, self.pulsing, let window = self.window, !self.reducedMotion() else {
                timer.invalidate()
                self?.haloTimer = nil
                return
            }
            guard window.occlusionState.contains(.visible) else {
                timer.invalidate(); self.haloTimer = nil
                self.haloPark.park(on: window) { [weak self] in self?.startPulseIfNeeded() }
                return
            }
            guard !self.isHiddenOrHasHiddenAncestor else {
                timer.invalidate(); self.haloTimer = nil
                return
            }
            self.needsDisplay = true
        }
        timer.tolerance = 0.004
        RunLoop.main.add(timer, forMode: .common)
        haloTimer = timer
    }

    private func stopPulse() {
        haloTimer?.invalidate(); haloTimer = nil; haloStarted = nil
        haloPark.cancel()
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        let elapsed = CACurrentMediaTime() - (haloStarted ?? CACurrentMediaTime())
        let ring = halo(at: elapsed, reduced: reducedMotion())
        guard ring.spread > 0.01 else { return }
        // `box-shadow: 0 0 0 <spread> rgba(accent, 0.22)` flush outside the button.
        let button = bounds.insetBy(dx: Self.outset, dy: Self.outset)
        let radius = tokens.number("r-md") + ring.spread / 2
        let path = NSBezierPath(roundedRect: button.insetBy(dx: -ring.spread / 2, dy: -ring.spread / 2),
                                xRadius: radius, yRadius: radius)
        path.lineWidth = ring.spread
        tokens.color("theme-accent").withAlphaComponent(Self.alpha * ring.opacity).setStroke()
        path.stroke()
    }
}


extension EditorTrimPreviewView: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension EditorWandLoupeView: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension EditorDrawToolPreviewView: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension EditorCtaHalo: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }