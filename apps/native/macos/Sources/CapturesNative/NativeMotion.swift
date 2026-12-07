import AppKit
import QuartzCore

/// One shipping animation from `captures_app::motion`, as the settings ABI's
/// `motion` operation describes it. Durations and easings name design tokens
/// where the shipping CSS does, and resolve against `Tokens`.
struct MotionKeyframes {
    enum Timing: Equatable { case token(String), millis(Double) }
    enum Easing: Equatable { case token(String), bezier([Double]) }
    struct Frame: Equatable {
        let offset: Double
        let opacity: Double
        /// Points, positive downward as in CSS.
        let translateY: Double
        let scale: Double
        /// Points, positive rightward (the dismiss slide toward a left edge
        /// is negative; right-anchored stacks mirror it).
        var translateX: Double = 0
        /// Horizontal stretch on top of `scale` (CSS `scaleX()`).
        var scaleX: Double = 1
        /// CSS `filter: blur()` radius, or the dismiss streak's horizontal
        /// deviation. Hosts apply it where they can.
        var blur: Double = 0
        /// CSS `filter: brightness()` factor (1 leaves colours alone).
        var brightness: Double = 1

        var isRest: Bool {
            opacity == 1 && translateY == 0 && scale == 1 && translateX == 0 && scaleX == 1
        }
    }

    let duration: Timing
    let delayMs: Double
    let easing: Easing
    let frames: [Frame]

    static func timing(_ value: Any?) -> Timing? {
        guard let object = value as? [String: Any] else { return nil }
        if let token = object["token"] as? String { return .token(token) }
        if let millis = object["millis"] as? NSNumber { return .millis(millis.doubleValue) }
        return nil
    }

    static func easing(_ value: Any?) -> Easing? {
        guard let object = value as? [String: Any] else { return nil }
        if let token = object["token"] as? String { return .token(token) }
        if let points = object["bezier"] as? [NSNumber], points.count == 4 {
            return .bezier(points.map(\.doubleValue))
        }
        return nil
    }

    init?(_ value: Any?) {
        guard let object = value as? [String: Any],
              let duration = Self.timing(object["duration"]),
              let easing = Self.easing(object["easing"]),
              let frames = object["frames"] as? [[String: Any]], frames.count >= 2 else { return nil }
        self.duration = duration
        self.easing = easing
        self.delayMs = (object["delay_ms"] as? NSNumber)?.doubleValue ?? 0
        self.frames = frames.map { frame in
            Frame(offset: (frame["offset"] as? NSNumber)?.doubleValue ?? 0,
                  opacity: (frame["opacity"] as? NSNumber)?.doubleValue ?? 1,
                  translateY: (frame["translate_y"] as? NSNumber)?.doubleValue ?? 0,
                  scale: (frame["scale"] as? NSNumber)?.doubleValue ?? 1,
                  translateX: (frame["translate_x"] as? NSNumber)?.doubleValue ?? 0,
                  scaleX: (frame["scale_x"] as? NSNumber)?.doubleValue ?? 1,
                  blur: (frame["blur"] as? NSNumber)?.doubleValue ?? 0,
                  brightness: (frame["brightness"] as? NSNumber)?.doubleValue ?? 1)
        }
    }

    /// Offsets of the steady middle of a lifecycle (first and last resting frame).
    var restOffsets: (first: Double, last: Double) {
        let rest = frames.filter(\.isRest)
        return (rest.first?.offset ?? 0, rest.last?.offset ?? 1)
    }
}

/// Shipping motion for AppKit, played by Core Animation.
///
/// Animations are presentation-only: they are added to a view's layer and
/// never change its model frame, alpha or transform, so code and tests that
/// read geometry immediately see the settled state. Reduced motion follows
/// the shipping global rule: entrances are skipped (they settle at rest), and
/// an exit keeps its delay and then lands on its final keyframe.
enum NativeMotion {
    static let animationKey = "captures.motion"

    struct Catalog {
        let keyframes: [String: MotionKeyframes]
        let transitions: [String: (duration: MotionKeyframes.Timing, easing: MotionKeyframes.Easing)]
    }

    static let catalog: Catalog = load(transport: SettingsBridge())

    static func load(transport: SettingsTransport) -> Catalog {
        guard let response = try? transport.request(["operation": "motion"]),
              let motion = response["motion"] as? [String: Any] else {
            return Catalog(keyframes: [:], transitions: [:])
        }
        var keyframes: [String: MotionKeyframes] = [:]
        for (name, value) in motion["keyframes"] as? [String: Any] ?? [:] {
            keyframes[name] = MotionKeyframes(value)
        }
        var transitions: [String: (duration: MotionKeyframes.Timing, easing: MotionKeyframes.Easing)] = [:]
        for (name, value) in motion["transitions"] as? [String: Any] ?? [:] {
            guard let object = value as? [String: Any],
                  let duration = MotionKeyframes.timing(object["duration"]),
                  let easing = MotionKeyframes.easing(object["easing"]) else { continue }
            transitions[name] = (duration, easing)
        }
        return Catalog(keyframes: keyframes, transitions: transitions)
    }

    // Internal read seam: fixtures can select motion without writing the
    // host's accessibility preferences. Live application code keeps this reader.
    static var motionPreference: () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    static var reduceMotion: Bool { motionPreference() }

    static func seconds(_ timing: MotionKeyframes.Timing, tokens: Tokens) -> Double {
        switch timing {
        case .token(let name): return Double(tokens.number(name)) / 1000
        case .millis(let millis): return millis / 1000
        }
    }

    static func controlPoints(_ easing: MotionKeyframes.Easing, tokens: Tokens) -> [Double] {
        switch easing {
        case .token(let name): return tokens.easing(name)
        case .bezier(let points): return points
        }
    }

    static func timingFunction(_ easing: MotionKeyframes.Easing, tokens: Tokens) -> CAMediaTimingFunction {
        let p = controlPoints(easing, tokens: tokens).map { Float($0) }
        return CAMediaTimingFunction(controlPoints: p[0], p[1], p[2], p[3])
    }

    /// Eased progress of a timing function at `x`, for self-drawn surfaces.
    static func ease(_ function: CAMediaTimingFunction, _ x: Double) -> Double {
        var first: [Float] = [0, 0]
        var second: [Float] = [0, 0]
        function.getControlPoint(at: 1, values: &first)
        function.getControlPoint(at: 2, values: &second)
        return cubicBezierProgress(Double(first[0]), Double(first[1]),
                                   Double(second[0]), Double(second[1]), x)
    }

    /// A shipping transition's duration (0 under reduced motion) and timing.
    static func transition(_ name: String, tokens: Tokens,
                           reduced: Bool = NativeMotion.reduceMotion) -> (duration: Double, timing: CAMediaTimingFunction) {
        guard let spec = catalog.transitions[name] else {
            return (0, CAMediaTimingFunction(name: .linear))
        }
        return (reduced ? 0 : seconds(spec.duration, tokens: tokens),
                timingFunction(spec.easing, tokens: tokens))
    }

    /// CSS `translate() scale()` about the layer's centre. `down` is +1 when
    /// the superlayer's y axis points down (a flipped superview), else -1.
    /// `mirrorX` flips the horizontal slide for right-anchored stacks.
    static func transform(_ frame: MotionKeyframes.Frame, layer: CALayer, down: CGFloat,
                          mirrorX: Bool = false) -> CATransform3D {
        let size = layer.bounds.size
        let cx = (0.5 - layer.anchorPoint.x) * size.width
        let cy = (0.5 - layer.anchorPoint.y) * size.height
        let tx = CGFloat(frame.translateX) * (mirrorX ? -1 : 1)
        var t = CATransform3DMakeTranslation(cx + tx, cy + down * CGFloat(frame.translateY), 0)
        t = CATransform3DScale(t, CGFloat(frame.scale * frame.scaleX), CGFloat(frame.scale), 1)
        return CATransform3DTranslate(t, -cx, -cy, 0)
    }

    /// The pose of `name` `elapsed` seconds after it starts (holding the first
    /// keyframe through its delay and the last afterwards), for surfaces that
    /// redraw themselves instead of handing keyframes to Core Animation.
    static func pose(_ name: String, at elapsed: Double, tokens: Tokens,
                     reduced: Bool = NativeMotion.reduceMotion) -> MotionKeyframes.Frame? {
        guard let spec = catalog.keyframes[name], let first = spec.frames.first,
              let last = spec.frames.last else { return nil }
        let local = elapsed - spec.delayMs / 1000
        if local < 0 { return first }
        let duration = seconds(spec.duration, tokens: tokens)
        if reduced || duration <= 0 { return last }
        let progress = min(1, local / duration)
        let p = controlPoints(spec.easing, tokens: tokens)
        for (a, b) in zip(spec.frames, spec.frames.dropFirst()) where progress <= b.offset {
            let span = b.offset - a.offset
            let t = cubicBezierProgress(p[0], p[1], p[2], p[3], span <= 0 ? 1 : (progress - a.offset) / span)
            func mix(_ x: Double, _ y: Double) -> Double { x + (y - x) * t }
            return MotionKeyframes.Frame(offset: progress, opacity: mix(a.opacity, b.opacity),
                                         translateY: mix(a.translateY, b.translateY),
                                         scale: mix(a.scale, b.scale),
                                         translateX: mix(a.translateX, b.translateX),
                                         scaleX: mix(a.scaleX, b.scaleX), blur: mix(a.blur, b.blur),
                                         brightness: mix(a.brightness, b.brightness))
        }
        return last
    }

    /// The pose of an `infinite` animation `elapsed` seconds in: after its
    /// delay it restarts every duration. Under reduced motion shipping's
    /// 0.01 ms iterations rest on the final keyframe.
    static func poseRepeating(_ name: String, at elapsed: Double, tokens: Tokens,
                              reduced: Bool = NativeMotion.reduceMotion) -> MotionKeyframes.Frame? {
        guard let spec = catalog.keyframes[name] else { return nil }
        let duration = seconds(spec.duration, tokens: tokens)
        if reduced || duration <= 0 { return spec.frames.last }
        let delay = spec.delayMs / 1000
        guard elapsed >= delay else { return spec.frames.first }
        let phase = (elapsed - delay).truncatingRemainder(dividingBy: duration)
        return pose(name, at: delay + phase, tokens: tokens, reduced: false)
    }

    /// Seconds `name` runs, including its delay (0 under reduced motion).
    static func duration(_ name: String, tokens: Tokens, reduced: Bool = NativeMotion.reduceMotion) -> Double {
        guard let spec = catalog.keyframes[name], !reduced else { return 0 }
        return spec.delayMs / 1000 + seconds(spec.duration, tokens: tokens)
    }

    /// Plays `name` (optionally only the `segment` of its keyframe offsets, for
    /// a lifecycle's entrance or exit) on `view`'s layer. `holdEnd` keeps the
    /// final keyframe on screen afterwards, for exits whose window closes
    /// later. Returns the seconds until the last keyframe, or 0 when nothing
    /// plays. The layer's model values are never changed.
    @discardableResult
    static func play(_ name: String, on view: NSView, tokens: Tokens,
                     segment: ClosedRange<Double> = 0...1, holdEnd: Bool = false,
                     delay extraDelay: Double = 0, mirrorX: Bool = false,
                     startedAgo: Double = 0,
                     key: String = NativeMotion.animationKey,
                     reduced: Bool = NativeMotion.reduceMotion,
                     preservePresentation: Bool = false) -> Double {
        guard catalog.keyframes[name] != nil else { return 0 }
        if reduced && !holdEnd { return 0 }
        view.wantsLayer = true
        guard let layer = view.layer else { return 0 }
        let flipped = layer.superlayer?.contentsAreFlipped() ?? view.superview?.isFlipped ?? false
        return play(name, onLayer: layer, down: flipped ? 1 : -1, tokens: tokens, segment: segment,
                    holdEnd: holdEnd, delay: extraDelay, mirrorX: mirrorX,
                    startedAgo: startedAgo, key: key, reduced: reduced,
                    preservePresentation: preservePresentation)
    }

    /// [`play(_:on:)`] for a bare layer. `down` is +1 when its superlayer's y
    /// axis points down. `startedAgo` resumes an animation that began earlier
    /// (a rebuilt view keeps its card's highlight); `repeats` loops it after
    /// its delay, like CSS `infinite`.
    @discardableResult
    static func play(_ name: String, onLayer layer: CALayer, down: CGFloat, tokens: Tokens,
                     segment: ClosedRange<Double> = 0...1, holdEnd: Bool = false,
                     delay extraDelay: Double = 0, mirrorX: Bool = false,
                     startedAgo: Double = 0, repeats: Bool = false,
                     key: String = NativeMotion.animationKey,
                     reduced: Bool = NativeMotion.reduceMotion,
                     preservePresentation: Bool = false) -> Double {
        guard let spec = catalog.keyframes[name] else { return 0 }
        if reduced && !holdEnd { return 0 }
        let span = segment.upperBound - segment.lowerBound
        let frames = spec.frames.filter { segment.contains($0.offset) }
        guard span > 0, frames.count >= 2 else { return 0 }
        let delay = spec.delayMs / 1000 + extraDelay
        // Shipping's reduced-motion rule keeps the delay, then a 0.01 ms run.
        let duration = reduced ? 0.00001 : seconds(spec.duration, tokens: tokens) * span
        let keyTimes = frames.map { NSNumber(value: ($0.offset - segment.lowerBound) / span) }
        let timing = timingFunction(spec.easing, tokens: tokens)
        let segments = Array(repeating: timing, count: frames.count - 1)

        // Clear all composes the exit with the currently presented arrival/hover,
        // including during its stagger. Other animations keep their existing base.
        let presented = layer.presentation() ?? layer
        let baseOpacity = preservePresentation ? Double(presented.opacity) : 1
        // The streak's first frame already has locked-hover scale. Remove it
        // before composing with the captured pose, so time zero cannot jump.
        let baseTransform = preservePresentation
            ? CATransform3DConcat(presented.transform,
                CATransform3DInvert(transform(frames[0], layer: layer, down: down, mirrorX: mirrorX)))
            : CATransform3DIdentity
        let opacity = CAKeyframeAnimation(keyPath: "opacity")
        opacity.values = frames.map { NSNumber(value: $0.opacity * baseOpacity) }
        opacity.keyTimes = keyTimes
        opacity.timingFunctions = segments
        let move = CAKeyframeAnimation(keyPath: "transform")
        move.values = frames.map {
            NSValue(caTransform3D: CATransform3DConcat(baseTransform,
                transform($0, layer: layer, down: down, mirrorX: mirrorX)))
        }
        move.keyTimes = keyTimes
        move.timingFunctions = segments

        let group = CAAnimationGroup()
        group.animations = [opacity, move]
        group.duration = duration
        group.beginTime = layer.convertTime(CACurrentMediaTime(), from: nil) + delay - startedAgo
        group.fillMode = holdEnd ? .both : .backwards
        group.isRemovedOnCompletion = !holdEnd
        if repeats && !reduced { group.repeatCount = .infinity }
        layer.add(group, forKey: key)
        return max(0, delay + duration - startedAgo)
    }

    /// Plays the `blur` of `name`'s keyframes (CSS `filter: blur()`) on the
    /// radius of `layer`'s Core Image filter named `filter`, with the same
    /// timing as [`play(_:onLayer:)`]. Presentation-only like it: the filter's
    /// model radius is left alone. Returns seconds, or 0 when nothing plays
    /// (reduced motion, or keyframes without a blur).
    @discardableResult
    static func playBlur(_ name: String, onLayer layer: CALayer, filter: String, tokens: Tokens,
                         key: String, reduced: Bool = NativeMotion.reduceMotion) -> Double {
        guard !reduced, let spec = catalog.keyframes[name],
              spec.frames.contains(where: { $0.blur != 0 }) else { return 0 }
        let delay = spec.delayMs / 1000
        let duration = seconds(spec.duration, tokens: tokens)
        guard duration > 0 else { return 0 }
        let blur = CAKeyframeAnimation(keyPath: "filters.\(filter).inputRadius")
        blur.values = spec.frames.map { NSNumber(value: $0.blur) }
        blur.keyTimes = spec.frames.map { NSNumber(value: $0.offset) }
        blur.timingFunctions = Array(repeating: timingFunction(spec.easing, tokens: tokens),
                                     count: spec.frames.count - 1)
        blur.duration = duration
        blur.beginTime = layer.convertTime(CACurrentMediaTime(), from: nil) + delay
        blur.fillMode = .backwards
        layer.add(blur, forKey: key)
        return delay + duration
    }

    /// Removes any playing or held motion, returning the view to rest.
    static func cancel(on view: NSView) {
        view.layer?.removeAnimation(forKey: animationKey)
    }

    static func isPlaying(on view: NSView) -> Bool {
        view.layer?.animation(forKey: animationKey) != nil
    }

    /// Lifecycle helpers: the entrance runs up to the first resting keyframe,
    /// the exit from the last resting keyframe to the end.
    @discardableResult
    static func playEntrance(_ name: String, on view: NSView, tokens: Tokens,
                             reduced: Bool = NativeMotion.reduceMotion) -> Double {
        guard !reduced, let spec = catalog.keyframes[name] else { return 0 }
        return play(name, on: view, tokens: tokens, segment: 0...spec.restOffsets.first, reduced: false)
    }

    /// Seconds the exit of a lifecycle takes, so a host can start it that long
    /// before the window closes.
    static func exitDuration(_ name: String, tokens: Tokens) -> Double {
        guard let spec = catalog.keyframes[name] else { return 0 }
        return seconds(spec.duration, tokens: tokens) * (1 - spec.restOffsets.last)
    }

    /// Under reduced motion a lifecycle notice stays still and visible until
    /// its window closes (shipping's 0.01 ms rule would hide it at once).
    @discardableResult
    static func playExit(_ name: String, on view: NSView, tokens: Tokens,
                         reduced: Bool = NativeMotion.reduceMotion) -> Double {
        guard !reduced, let spec = catalog.keyframes[name] else { return 0 }
        return play(name, on: view, tokens: tokens, segment: spec.restOffsets.last...1,
                    holdEnd: true, reduced: false)
    }
}

extension NativeMotion {
    private static let fadeKey = "native-fade"
    private static let slideKey = "native-fade-slide"
    private static let fadeTokenKey = "native-fade-token"

    /// A CSS `opacity` (and optional `translateY`) transition on hover chrome
    /// whose `pointer-events` switch at once: `isHidden` (hit testing,
    /// accessibility) changes now, and a view fading out keeps drawing its
    /// last frame until the fade ends. `hiddenOffsetY` is the CSS nudge, in
    /// points down, the view rests at while hidden. Reversals start from the
    /// presented value; nothing animates under reduced motion or offscreen.
    static func setHidden(_ hidden: Bool, fading view: NSView, fade: String,
                          slide: (name: String, hiddenOffsetY: CGFloat)? = nil, tokens: Tokens,
                          reduced: Bool = NativeMotion.reduceMotion) {
        guard view.isHidden != hidden else { return }
        let inFlight = view.layer?.animation(forKey: fadeKey) != nil
        let presented = view.layer?.presentation()
        let fromOpacity = inFlight ? presented?.opacity ?? (hidden ? 1 : 0) : (hidden ? 1 : 0)
        let fromY = inFlight && view.layer?.animation(forKey: slideKey) != nil
            ? CGFloat(presented?.transform.m42 ?? 0) : nil
        view.isHidden = hidden
        guard let layer = view.layer else { return }
        let token = UUID().uuidString
        layer.setValue(token, forKey: fadeTokenKey)
        layer.removeAnimation(forKey: fadeKey); layer.removeAnimation(forKey: slideKey)
        let spec = transition(fade, tokens: tokens, reduced: reduced)
        guard spec.duration > 0, view.window?.isVisible == true else { return }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        CATransaction.setCompletionBlock { [weak view] in
            guard let view, let layer = view.layer,
                  layer.value(forKey: fadeTokenKey) as? String == token else { return }
            layer.removeAnimation(forKey: fadeKey); layer.removeAnimation(forKey: slideKey)
            // AppKit hid the layer with the view; the fade held it on screen.
            if view.isHidden { layer.isHidden = true }
        }
        if hidden { layer.isHidden = false }
        let opacity = CABasicAnimation(keyPath: "opacity")
        opacity.fromValue = fromOpacity
        opacity.toValue = hidden ? 0 : 1
        opacity.duration = spec.duration
        opacity.timingFunction = spec.timing
        opacity.fillMode = .forwards
        opacity.isRemovedOnCompletion = false
        layer.add(opacity, forKey: fadeKey)
        if let slide {
            let slideSpec = transition(slide.name, tokens: tokens, reduced: reduced)
            let down: CGFloat = view.superview?.isFlipped == true ? 1 : -1
            let rest = slide.hiddenOffsetY * down
            let move = CABasicAnimation(keyPath: "transform.translation.y")
            move.isAdditive = true
            move.fromValue = fromY ?? (hidden ? 0 : rest)
            move.toValue = hidden ? rest : 0
            move.duration = slideSpec.duration
            move.timingFunction = slideSpec.timing
            move.fillMode = .forwards
            move.isRemovedOnCompletion = false
            layer.add(move, forKey: slideKey)
        }
        CATransaction.commit()
    }

    /// Whether `setHidden(_:fading:…)` is still easing `view`, for tests.
    static func isFading(_ view: NSView) -> Bool {
        view.layer?.animation(forKey: fadeKey) != nil
    }
}

/// A self-drawn boolean `transition`, such as a segment label easing to its
/// hovered or selected colour: eased 0…1 progress toward the latest target.
/// It redraws its view on a display-rate timer only while it runs, and the
/// first target lands at once (nothing animates on creation).
final class NativeBoolTransition {
    private let name: String
    private let tokens: Tokens
    private weak var view: NSView?
    private var target: Bool?
    private var from = 0.0
    private var started: CFTimeInterval = 0
    private var timer: Timer?

    init(_ name: String, tokens: Tokens, view: NSView) {
        self.name = name; self.tokens = tokens; self.view = view
    }
    deinit { timer?.invalidate() }

    /// Whether a change is still easing, for tests.
    var isRunning: Bool { timer != nil }

    /// Land immediately on `on` without scheduling redraws.
    func seed(_ on: Bool) {
        timer?.invalidate(); timer = nil
        target = on; from = on ? 1 : 0; started = -.infinity
    }

    /// Ease from `previous` toward `on` (used when a rebuilt control mounts
    /// after its backing value flipped).
    func start(from previous: Bool, toward on: Bool,
               now: CFTimeInterval = CACurrentMediaTime(),
               reduced: Bool = NativeMotion.reduceMotion) {
        guard previous != on, !reduced else { seed(on); return }
        from = previous ? 1 : 0; target = on; started = now
        startTimer(reduced: reduced)
    }

    /// Retarget to `on`, animating from the current eased progress when
    /// `animated` is true and a prior state was seeded.
    func set(_ on: Bool, animated: Bool = true,
             now: CFTimeInterval = CACurrentMediaTime(),
             reduced: Bool = NativeMotion.reduceMotion) {
        guard animated, target != nil, !reduced else { seed(on); return }
        guard target != on else { return }
        from = value(at: now, reduced: reduced); target = on; started = now
        startTimer(reduced: reduced)
    }

    /// Start or stop the display-rate timer when the owning view joins or
    /// leaves a window.
    func attachToWindow(reduced: Bool = NativeMotion.reduceMotion) {
        guard view?.window != nil else {
            timer?.invalidate(); timer = nil
            return
        }
        guard target != nil else { return }
        let duration = NativeMotion.transition(name, tokens: tokens, reduced: reduced).duration
        guard duration > 0, CACurrentMediaTime() - started < duration else { return }
        startTimer(reduced: reduced)
    }

    /// Retarget to `on` when it changed and return the progress now.
    func progress(toward on: Bool, now: CFTimeInterval = CACurrentMediaTime(),
                  reduced: Bool = NativeMotion.reduceMotion) -> Double {
        if target == nil {
            target = on; from = on ? 1 : 0; started = -.infinity
        } else if target != on {
            from = value(at: now, reduced: reduced); target = on; started = now
            startTimer(reduced: reduced)
        }
        return value(at: now, reduced: reduced)
    }

    private func value(at now: CFTimeInterval, reduced: Bool) -> Double {
        let goal = target == true ? 1.0 : 0.0
        let spec = NativeMotion.transition(name, tokens: tokens, reduced: reduced)
        guard spec.duration > 0 else { return goal }
        let t = min(1, max(0, (now - started) / spec.duration))
        return from + (goal - from) * NativeMotion.ease(spec.timing, t)
    }

    private func startTimer(reduced: Bool) {
        let duration = NativeMotion.transition(name, tokens: tokens, reduced: reduced).duration
        guard timer == nil, duration > 0, view?.window != nil else { return }
        let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] timer in
            guard let self, let view = self.view else { timer.invalidate(); return }
            view.needsDisplay = true
            if CACurrentMediaTime() - self.started >= duration {
                timer.invalidate(); self.timer = nil
            }
        }
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }
}

/// Parks a display-rate animation timer while its window is covered,
/// minimized, closed or on another Space, so the loop stops waking the app
/// (60 times a second per timer) while nothing of it can be seen. `resume`
/// runs once the window is visible again; loops pose from their start time,
/// so the first frame after resuming is in phase.
final class OcclusionPark {
    private var token: NSObjectProtocol?

    var isParked: Bool { token != nil }

    func park(on window: NSWindow, resume: @escaping () -> Void) {
        guard token == nil else { return }
        token = NotificationCenter.default.addObserver(
            forName: NSWindow.didChangeOcclusionStateNotification, object: window, queue: .main
        ) { [weak self, weak window] _ in
            guard let self, let window, window.occlusionState.contains(.visible) else { return }
            self.cancel()
            resume()
        }
    }

    func cancel() {
        if let token { NotificationCenter.default.removeObserver(token) }
        token = nil
    }

    deinit { cancel() }
}
