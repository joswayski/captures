import AppKit
import UniformTypeIdentifiers

final class RecordingTrimHandle: NSView {
    let edge: NativeRecordingTimelineEdge
    weak var timeline: RecordingTrimTimeline?
    var enabled = false { didSet { updateAccessibility(); needsDisplay = true } }

    init(edge: NativeRecordingTimelineEdge, timeline: RecordingTrimTimeline) {
        self.edge = edge; self.timeline = timeline
        super.init(frame: .zero)
        setAccessibilityElement(true)
        setAccessibilityRole(.slider); setAccessibilityOrientation(.horizontal)
        setAccessibilityLabel(edge == .start ? "Recording trim start handle"
                                             : "Recording trim end handle")
        toolTip = edge == .start ? "Trim start · I sets it at the playhead"
                                 : "Trim end · O sets it at the playhead"
        updateAccessibility()
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override var acceptsFirstResponder: Bool { enabled }

    override func mouseDown(with event: NSEvent) {
        guard enabled, let timeline else { return }
        window?.makeFirstResponder(self)
        timeline.beginDrag(edge: edge, at: timeline.convert(event.locationInWindow, from: nil).x)
    }

    override func mouseDragged(with event: NSEvent) {
        timeline?.continueDrag(at: timeline?.convert(event.locationInWindow, from: nil).x ?? 0)
    }

    override func mouseUp(with event: NSEvent) {
        guard let timeline else { return }
        timeline.continueDrag(at: timeline.convert(event.locationInWindow, from: nil).x)
        timeline.endDrag()
    }

    override func keyDown(with event: NSEvent) {
        guard let timeline else { return }
        let direction: Int
        let page: Bool
        switch event.keyCode {
        case 123, 125: direction = -1; page = false
        case 124, 126: direction = 1; page = false
        case 116: direction = 1; page = true
        case 121: direction = -1; page = true
        case 53: timeline.endDrag(); return
        default: super.keyDown(with: event); return
        }
        timeline.nudge(edge: edge, direction: direction, page: page)
    }

    override func resignFirstResponder() -> Bool {
        timeline?.endDrag()
        let accepted = super.resignFirstResponder()
        needsDisplay = true; timeline?.needsDisplay = true
        return accepted
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        needsDisplay = true; timeline?.needsDisplay = true
        return accepted
    }

    override func accessibilityPerformIncrement() -> Bool {
        guard enabled, let timeline else { return false }
        timeline.nudge(edge: edge, direction: 1, page: false); return true
    }

    override func accessibilityPerformDecrement() -> Bool {
        guard enabled, let timeline else { return false }
        timeline.nudge(edge: edge, direction: -1, page: false); return true
    }

    func updateAccessibility() {
        guard let timeline else { return }
        setAccessibilityEnabled(enabled)
        setAccessibilityMinValue(NSNumber(value: edge == .start ? 0 : timeline.startMilliseconds + 1))
        setAccessibilityMaxValue(NSNumber(value: edge == .start
            ? max(0, timeline.endMilliseconds - 1) : timeline.durationMilliseconds))
        setAccessibilityValue(NSNumber(value: edge == .start
            ? timeline.startMilliseconds : timeline.endMilliseconds))
        // Shipping `aria-valuetext`: the trim time as "0:02.000", not raw milliseconds.
        let value = edge == .start ? timeline.startMilliseconds : timeline.endMilliseconds
        let description = timeline.viewport.isZoomed
            ? RecordingEditorCopy.preciseTime(UInt64(value))
            : RecordingEditorCopy.time(UInt64(value), duration: UInt64(timeline.durationMilliseconds))
        guard description != accessibilityValueDescription() else { return }
        setAccessibilityValueDescription(description)
        // VoiceOver speaks the new time as arrow keys move the handle.
        if window?.firstResponder === self { NSAccessibility.post(element: self, notification: .valueChanged) }
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let timeline else { return }
        let tokens = timeline.tokens
        let focused = window?.firstResponder === self
        // `.timeline-trim-handle`: an accent bar with two grip lines.
        let barWidth = tokens.number("s-4")
        let bar = NSRect(x: bounds.midX - barWidth / 2, y: 0, width: barWidth, height: bounds.height)
        let path = NSBezierPath(roundedRect: bar, xRadius: tokens.number("r-xs"),
                                yRadius: tokens.number("r-xs"))
        tokens.color(enabled ? "theme-accent" : "text-faint").setFill(); path.fill()
        tokens.color("theme-accent-ink").withAlphaComponent(0.45).setStroke()
        for offset in [-tokens.number("s-1"), tokens.number("s-1")] {
            let grip = NSBezierPath()
            grip.move(to: NSPoint(x: bar.midX + offset, y: bar.midY - 7))
            grip.line(to: NSPoint(x: bar.midX + offset, y: bar.midY + 7))
            grip.lineWidth = 1; grip.stroke()
        }
        if focused {
            let ring = NSBezierPath(roundedRect: bar.insetBy(dx: -2, dy: 1),
                                    xRadius: tokens.number("r-xs"), yRadius: tokens.number("r-xs"))
            tokens.color("text").setStroke(); ring.lineWidth = 2; ring.stroke()
        }
    }
}

/// Shipping `.timeline-track` height; the view adds a little room for the playhead cap.
let recordingTimelineTrackHeight: CGFloat = 76

/// `.recording-export-progress`: a thin accent bar on the save footer's top edge.
final class RecordingProgressBar: NSView {
    var tokens: Tokens? { didSet { needsDisplay = true } }
    var doubleValue: Double = 0 { didSet { needsDisplay = true } }
    let maxValue: Double = 1_000

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        setAccessibilityElement(true)
        setAccessibilityRole(.progressIndicator)
        setAccessibilityLabel("Recording export progress")
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        guard let tokens else { return }
        tokens.color("surface-sunken").setFill(); bounds.fill()
        let fraction = CGFloat(min(max(doubleValue / maxValue, 0), 1))
        tokens.color("theme-accent").setFill()
        NSRect(x: 0, y: 0, width: bounds.width * fraction, height: bounds.height).fill()
    }
}

/// The timeline's 2pt playhead bar and 10×8 cap, moved as its own layer-backed
/// view so playback advances it without redrawing the 12-frame filmstrip.
private final class RecordingTimelinePlayheadView: NSView {
    override var isFlipped: Bool { true }
    var tokens: Tokens { didSet { needsDisplay = true } }

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        wantsLayer = true
        setAccessibilityElement(false)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    override func draw(_ dirtyRect: NSRect) {
        tokens.color("text").setFill()
        NSRect(x: 4, y: 0, width: 2, height: bounds.height).fill()
        NSBezierPath(roundedRect: NSRect(x: 0, y: 0, width: 10, height: 8),
                     xRadius: 3, yRadius: 3).fill()
    }
}

/// Pass-through 1.5pt playhead line inside the zoomed pan overview bar,
/// isolated as its own layer-backed view so zoomed playback does not redraw
/// the filmstrip or ruler every frame.
private final class RecordingPanPlayheadView: NSView {
    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        wantsLayer = true
        setAccessibilityElement(false)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override func hitTest(_ point: NSPoint) -> NSView? { nil }
}

final class RecordingTrimTimeline: NSView {
    static let rulerHeight: CGFloat = 18
    static let panBarGap: CGFloat = 6
    static let panBarHeight: CGFloat = 14

    static func preferredHeight(zoomed: Bool) -> CGFloat {
        rulerHeight + recordingTimelineTrackHeight + 6 + (zoomed ? panBarGap + panBarHeight : 0)
    }

    fileprivate var tokens: Tokens {
        didSet {
            needsDisplay = true
            playheadView.tokens = tokens
            panPlayheadView.layer?.backgroundColor = tokens.color("text").withAlphaComponent(0.65).cgColor
            startHandle.needsDisplay = true
            endHandle.needsDisplay = true
        }
    }
    fileprivate(set) var durationMilliseconds: UInt64 = 1
    fileprivate(set) var startMilliseconds: UInt64 = 0
    fileprivate(set) var endMilliseconds: UInt64 = 1
    private(set) var viewport = NativeRecordingTimelineViewport.full(durationMilliseconds: 1)
    var onStage: ((NativeRecordingTimelineEdge, UInt64) -> Void)?
    /// Paused handles seek their edge on press, drag and keyboard adjustment.
    var onTrimPreview: ((UInt64) -> Void)?
    /// The track seeks throughout a drag; hosts coalesce frame decoding.
    var onSeek: ((UInt64) -> Void)?
    var onScrubEnd: (() -> Void)?
    /// The drawn playhead moved (playback, a scrub or an accepted seek).
    var onPlayheadChange: (() -> Void)?
    /// The visible timeline window changed via zoom or pan.
    var onViewportChange: ((NativeRecordingTimelineViewport) -> Void)?
    var seekEnabled = false { didSet { if !seekEnabled { scrubbing = false } } }
    private(set) var scrubbing = false
    private var panDragging = false
    private var panDragStartX: CGFloat = 0
    private var panDragStartMilliseconds: Double = 0
    private var drag: NativeRecordingTimelineDrag?
    private var dragEdge: NativeRecordingTimelineEdge?
    var trimming: Bool { drag != nil }
    private(set) var editingEnabled = false
    private var thumbnailImage: NSImage?
    private var zoomedStrip: RecordingTimelineRangeImage?
    private var zoomedStripImage: NSImage?
    private var playbackPositionMilliseconds: UInt64?
    private var acceptedPositionMilliseconds: UInt64?
    private var cachedHandleTime: (value: UInt64, duration: UInt64, zoomed: Bool, text: NSString)?
    private var cachedRuler: (viewport: NativeRecordingTimelineViewport, width: Int,
                              ruler: RecordingEditorCopy.TimelineRuler)?
    private(set) var thumbnailStateDescription = "Timeline not loaded"
    private let playheadView: RecordingTimelinePlayheadView
    private let panPlayheadView = RecordingPanPlayheadView(frame: .zero)
    private lazy var startHandle = RecordingTrimHandle(edge: .start, timeline: self)
    private lazy var endHandle = RecordingTrimHandle(edge: .end, timeline: self)

    init(tokens: Tokens) {
        self.tokens = tokens
        playheadView = RecordingTimelinePlayheadView(tokens: tokens)
        super.init(frame: .zero)
        setAccessibilityElement(true)
        setAccessibilityRole(.group)
        setAccessibilityLabel("Recording trim range")
        playheadView.isHidden = true
        panPlayheadView.layer?.backgroundColor = tokens.color("text").withAlphaComponent(0.65).cgColor
        panPlayheadView.isHidden = true
        addSubview(playheadView)
        addSubview(panPlayheadView)
        addSubview(startHandle); addSubview(endHandle)
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override var isFlipped: Bool { true }

    /// Hand Core Animation a bitmap of `draw(_:)` as the layer's contents, as
    /// History cards do. Redrawing a drawn backing store (the editor does as
    /// soon as the recording loads) held about 90 MB of owned graphics memory
    /// for the next two seconds.
    override var wantsUpdateLayer: Bool { true }
    override func updateLayer() {
        guard let layer else { return }
        let scale = window?.backingScaleFactor ?? layer.contentsScale
        let pixels = CGSize(width: bounds.width * scale, height: bounds.height * scale)
        let width = Int(pixels.width.rounded(.up)), height = Int(pixels.height.rounded(.up))
        guard width > 0, height > 0,
              let space = window?.colorSpace?.cgColorSpace ?? CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: space, bitmapInfo: CGImageAlphaInfo.premultipliedFirst.rawValue
                                          | CGBitmapInfo.byteOrder32Little.rawValue)
        else { layer.contents = nil; return }
        context.scaleBy(x: scale, y: scale)
        context.translateBy(x: 0, y: bounds.height); context.scaleBy(x: 1, y: -1)
        // AppKit clips draw(_:) to the bounds, which trims strokes that straddle the edge.
        context.clip(to: bounds)
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(cgContext: context, flipped: true)
        draw(bounds)
        NSGraphicsContext.restoreGraphicsState()
        // Like a backing store: 1:1 pixels, any rounded-up fraction cropped
        // rather than the bitmap rescaled (contentsRect is unit coordinates
        // from the image's top-left).
        layer.contentsScale = scale
        layer.contentsGravity = .resize
        layer.contentsRect = CGRect(x: 0, y: (CGFloat(height) - pixels.height) / CGFloat(height),
                                    width: pixels.width / CGFloat(width), height: pixels.height / CGFloat(height))
        layer.contents = context.makeImage()
    }

    override func viewDidChangeBackingProperties() {
        super.viewDidChangeBackingProperties()
        needsDisplay = true
    }

    private var showsRuler: Bool { bounds.height >= 48 }
    private var showsPanBar: Bool { viewport.isZoomed && bounds.height >= 64 }

    private var rulerRect: NSRect {
        guard showsRuler else { return .zero }
        return NSRect(x: 10, y: 0, width: max(1, bounds.width - 20), height: Self.rulerHeight)
    }

    private var trackFrameRect: NSRect {
        let top: CGFloat = showsRuler ? Self.rulerHeight : 0
        let bottomReserve: CGFloat = showsPanBar ? (Self.panBarGap + Self.panBarHeight) : 0
        let available = max(7, bounds.height - top - bottomReserve)
        return NSRect(x: 0, y: top + 3, width: bounds.width, height: max(1, available - 6))
    }

    private var trackRect: NSRect {
        let frame = trackFrameRect
        return NSRect(x: 10, y: frame.minY, width: max(1, bounds.width - 20), height: frame.height)
    }

    private var panBarRect: NSRect {
        guard showsPanBar else { return .zero }
        let y = trackFrameRect.maxY + 3 + Self.panBarGap
        return NSRect(x: 10, y: y, width: max(1, bounds.width - 20), height: Self.panBarHeight)
    }

    private var panThumbRect: NSRect {
        let bar = panBarRect
        guard bar.width > 0, bar.height > 0, viewport.durationMilliseconds > 0 else { return .zero }
        let spanRatio = CGFloat(viewport.spanMilliseconds / viewport.durationMilliseconds)
        let thumbWidth = min(bar.width, max(24, bar.width * spanRatio))
        let travel = max(0, bar.width - thumbWidth)
        let maxStart = max(1, viewport.durationMilliseconds - viewport.spanMilliseconds)
        let fraction = CGFloat(min(max(0, viewport.startMilliseconds / maxStart), 1))
        return NSRect(x: bar.minX + travel * fraction, y: bar.minY + 2,
                      width: thumbWidth, height: max(1, bar.height - 4))
    }

    func setValues(start: UInt64, end: UInt64, duration: UInt64) {
        guard duration > 0, start < end, end <= duration else { return }
        let durationChanged = duration != durationMilliseconds
        durationMilliseconds = duration; startMilliseconds = start; endMilliseconds = end
        if durationChanged {
            viewport = .full(durationMilliseconds: Double(duration))
            zoomedStrip = nil; zoomedStripImage = nil; cachedRuler = nil
        } else {
            viewport = NativeRecordingTimelineViewport(
                startMilliseconds: viewport.startMilliseconds,
                spanMilliseconds: viewport.spanMilliseconds,
                durationMilliseconds: Double(duration))
        }
        updateHandles(); updatePlayhead(); needsDisplay = true
    }

    func setViewport(_ next: NativeRecordingTimelineViewport, notify: Bool = true) {
        let clamped = NativeRecordingTimelineViewport(
            startMilliseconds: next.startMilliseconds,
            spanMilliseconds: next.spanMilliseconds,
            durationMilliseconds: Double(max(1, durationMilliseconds)))
        guard clamped != viewport else { return }
        viewport = clamped
        cachedRuler = nil
        if !viewport.isZoomed {
            zoomedStrip = nil; zoomedStripImage = nil
        }
        updateHandles(); updatePlayhead(); needsDisplay = true
        if notify { onViewportChange?(viewport) }
    }

    func resetViewport(notify: Bool = true) {
        setViewport(.full(durationMilliseconds: Double(max(1, durationMilliseconds))), notify: notify)
    }

    func zoomBy(_ factor: Double, anchorRatio: Double? = nil) {
        guard durationMilliseconds > 1 else { return }
        if let anchorRatio {
            setViewport(viewport.zoomAt(factor: factor, anchorRatio: anchorRatio))
        } else {
            let anchor = Double(playheadMilliseconds ?? startMilliseconds)
            setViewport(viewport.zoomAround(timeMilliseconds: anchor, factor: factor))
        }
    }

    func ensurePlayheadVisible(_ milliseconds: UInt64) {
        guard viewport.isZoomed else { return }
        setViewport(viewport.ensuringVisible(Double(milliseconds)))
    }

    func followPlayhead(_ milliseconds: UInt64) {
        guard viewport.isZoomed, !panDragging, !scrubbing, !trimming else { return }
        setViewport(viewport.followingPlayhead(Double(milliseconds)))
    }

    func showZoomedThumbnails(_ strip: RecordingTimelineRangeImage) {
        zoomedStrip = strip
        zoomedStripImage = NSImage(cgImage: strip.image,
                                   size: NSSize(width: strip.image.width, height: strip.image.height))
        needsDisplay = true
    }

    func clearZoomedThumbnails() {
        zoomedStrip = nil; zoomedStripImage = nil; needsDisplay = true
    }

    func setEditingEnabled(_ enabled: Bool) {
        editingEnabled = enabled
        startHandle.enabled = enabled; endHandle.enabled = enabled
        if !enabled { drag = nil; dragEdge = nil }
    }

    func setPlaybackPosition(_ milliseconds: UInt64?) {
        playbackPositionMilliseconds = milliseconds
        updatePlayhead(); onPlayheadChange?()
    }

    /// The accepted still's position, drawn as the playhead while not playing.
    func setAcceptedPosition(_ milliseconds: UInt64?) {
        acceptedPositionMilliseconds = milliseconds
        updatePlayhead(); onPlayheadChange?()
    }

    /// Where the playhead is drawn: the playing frame, else the accepted still.
    var playheadMilliseconds: UInt64? { playbackPositionMilliseconds ?? acceptedPositionMilliseconds }

    private func updatePlayhead() {
        let bar = panBarRect
        let panX = playheadMilliseconds.map { position in
            bar.minX + bar.width * CGFloat(min(Double(position), viewport.durationMilliseconds)
                                           / max(1, viewport.durationMilliseconds))
        }
        // The opaque pan thumb is drawn over the overview's playhead, as when
        // the bar painted it: hide the line while the thumb covers it.
        if showsPanBar, bar.width > 0, bar.height > 0, viewport.durationMilliseconds > 0,
           let px = panX, !(panThumbRect.minX...panThumbRect.maxX).contains(px) {
            let clampedX = min(max(bar.minX + 1, px - 0.75), max(bar.minX + 1, bar.maxX - 2.5))
            let panFrame = NSRect(x: clampedX, y: bar.minY + 1, width: 1.5, height: max(1, bar.height - 2))
            if panPlayheadView.frame != panFrame { panPlayheadView.frame = panFrame }
            if panPlayheadView.isHidden { panPlayheadView.isHidden = false }
        } else if !panPlayheadView.isHidden {
            panPlayheadView.isHidden = true
        }
        guard let position = playheadMilliseconds,
              let ratio = viewport.ratio(milliseconds: Double(min(position, durationMilliseconds))),
              ratio >= 0, ratio <= 1 else {
            playheadView.isHidden = true
            return
        }
        let track = trackRect
        let x = track.minX + track.width * CGFloat(ratio)
        let frame = NSRect(x: x - 5, y: track.minY - 3, width: 10, height: track.height + 6)
        if playheadView.frame != frame { playheadView.frame = frame }
        if playheadView.isHidden { playheadView.isHidden = false }
    }

    func showThumbnailLoading() {
        thumbnailImage = nil
        zoomedStrip = nil; zoomedStripImage = nil
        thumbnailStateDescription = "Loading timeline…"
        setAccessibilityValueDescription(thumbnailStateDescription)
        needsDisplay = true
    }

    func showThumbnailCancelling() {
        thumbnailStateDescription = "Cancelling…"
        setAccessibilityValueDescription(thumbnailStateDescription)
        needsDisplay = true
    }

    func showThumbnailFailure(cancelled: Bool) {
        thumbnailImage = nil
        zoomedStrip = nil; zoomedStripImage = nil
        thumbnailStateDescription = cancelled ? "Timeline loading cancelled"
            : "Timeline unavailable"
        setAccessibilityValueDescription(thumbnailStateDescription)
        needsDisplay = true
    }

    func showThumbnails(_ image: CGImage) {
        thumbnailImage = NSImage(cgImage: image,
                                 size: NSSize(width: image.width, height: image.height))
        thumbnailStateDescription = "12 source-relative timeline thumbnails"
        setAccessibilityValueDescription(thumbnailStateDescription)
        needsDisplay = true
    }

    func clearThumbnails() {
        thumbnailImage = nil
        zoomedStrip = nil; zoomedStripImage = nil
        viewport = .full(durationMilliseconds: Double(max(1, durationMilliseconds)))
        cachedRuler = nil
        thumbnailStateDescription = "Timeline not loaded"
        setAccessibilityValueDescription(thumbnailStateDescription)
        updateHandles(); updatePlayhead()
        needsDisplay = true
    }

    @discardableResult func beginDrag(edge: NativeRecordingTimelineEdge, at pointerX: CGFloat) -> Bool {
        guard editingEnabled,
              let value = NativeRecordingTimelineDrag.begin(edge: edge, pointerX: Double(pointerX),
                startMilliseconds: Double(startMilliseconds),
                endMilliseconds: Double(endMilliseconds),
                durationMilliseconds: Double(durationMilliseconds)) else { return false }
        drag = value; dragEdge = edge
        onTrimPreview?(edge == .start ? startMilliseconds : endMilliseconds)
        return true
    }

    func continueDrag(at pointerX: CGFloat) {
        guard editingEnabled, let edge = dragEdge, var value = drag,
              let milliseconds = value.update(pointerX: Double(pointerX),
                  trackLeft: Double(trackRect.minX),
                  trackWidth: Double(trackRect.width),
                  spanMilliseconds: viewport.spanMilliseconds) else { return }
        drag = value
        stage(edge: edge, milliseconds: UInt64(milliseconds.rounded()))
    }

    func endDrag() {
        let wasTrimming = drag != nil
        drag = nil; dragEdge = nil; scrubbing = false; panDragging = false; needsDisplay = true
        if wasTrimming { onScrubEnd?() }
    }

    func nudge(edge: NativeRecordingTimelineEdge, direction: Int, page: Bool) {
        guard editingEnabled, direction == -1 || direction == 1 else { return }
        endDrag()
        let step: UInt64 = page ? 1_000 : durationMilliseconds < 60_000 ? 1 : 10
        let current = edge == .start ? startMilliseconds : endMilliseconds
        let minimum = edge == .start ? 0 : startMilliseconds + 1
        let maximum = edge == .start ? endMilliseconds - 1 : durationMilliseconds
        let next = direction > 0 ? min(maximum, current.addingReportingOverflow(step).overflow
            ? maximum : current + step) : max(minimum, current > step ? current - step : 0)
        if next == current { onTrimPreview?(next) }
        else {
            stage(edge: edge, milliseconds: next)
            ensurePlayheadVisible(next)
        }
    }

    /// Shipping's I/O keys: the edge moves to the playhead, kept one
    /// millisecond inside the other edge.
    func stageAtPlayhead(edge: NativeRecordingTimelineEdge) {
        guard editingEnabled, let playhead = playheadMilliseconds else { return }
        endDrag()
        stage(edge: edge, milliseconds: playhead)
    }

    private func stage(edge: NativeRecordingTimelineEdge, milliseconds: UInt64) {
        let next = edge == .start ? min(milliseconds, endMilliseconds - 1)
                                  : max(startMilliseconds + 1, min(milliseconds, durationMilliseconds))
        guard next != (edge == .start ? startMilliseconds : endMilliseconds) else { return }
        if edge == .start { startMilliseconds = next } else { endMilliseconds = next }
        updateHandles(); needsDisplay = true; onStage?(edge, next)
        onTrimPreview?(next)
    }

    private func updateHandles() {
        let track = trackRect
        let startRatio = viewport.ratio(milliseconds: Double(startMilliseconds)) ?? 0
        let endRatio = viewport.ratio(milliseconds: Double(endMilliseconds)) ?? 1
        let handleY = track.minY - 3
        let handleHeight = track.height + 6
        startHandle.frame = NSRect(x: track.minX + track.width * CGFloat(startRatio) - 10,
                                   y: handleY, width: 20, height: handleHeight)
        endHandle.frame = NSRect(x: track.minX + track.width * CGFloat(endRatio) - 10,
                                 y: handleY, width: 20, height: handleHeight)
        let startVisible = (-0.02...1.02).contains(startRatio)
            || dragEdge == .start || window?.firstResponder === startHandle
        let endVisible = (-0.02...1.02).contains(endRatio)
            || dragEdge == .end || window?.firstResponder === endHandle
        startHandle.isHidden = !startVisible
        endHandle.isHidden = !endVisible
        startHandle.updateAccessibility(); endHandle.updateAccessibility()
        startHandle.needsDisplay = true; endHandle.needsDisplay = true
    }

    override func setFrameSize(_ newSize: NSSize) {
        if newSize != frame.size { endDrag(); cachedRuler = nil }
        super.setFrameSize(newSize); updateHandles(); updatePlayhead()
    }

    override func viewWillMove(toWindow newWindow: NSWindow?) {
        if newWindow == nil { endDrag() }
        super.viewWillMove(toWindow: newWindow)
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = superview.map { convert(point, from: $0) } ?? point
        guard editingEnabled || seekEnabled || showsPanBar, bounds.contains(local) else { return nil }
        if showsPanBar && panBarRect.contains(local) { return self }
        let track = trackRect
        let inTrackBand = local.y >= track.minY - 3 && local.y <= track.maxY + 3
        if inTrackBand {
            let startDistance = startHandle.isHidden ? CGFloat.infinity : abs(local.x - startHandle.frame.midX)
            let endDistance = endHandle.isHidden ? CGFloat.infinity : abs(local.x - endHandle.frame.midX)
            if min(startDistance, endDistance) <= 10 {
                guard editingEnabled else { return nil }
                if startDistance == endDistance, window?.firstResponder === startHandle {
                    return startHandle
                }
                return startDistance < endDistance ? startHandle : endHandle
            }
        }
        let inScrubArea = track.contains(local) || (showsRuler && rulerRect.contains(local))
        return seekEnabled && onSeek != nil && inScrubArea ? self : nil
    }

    override func mouseDown(with event: NSEvent) {
        let local = convert(event.locationInWindow, from: nil)
        if showsPanBar && panBarRect.contains(local) {
            if event.clickCount >= 2 {
                resetViewport()
                return
            }
            panDragging = true
            let thumb = panThumbRect
            if !thumb.contains(local) {
                let bar = panBarRect
                let ratio = Double(min(max(0, (local.x - bar.minX) / max(1, bar.width)), 1))
                let targetStart = ratio * viewport.durationMilliseconds - viewport.spanMilliseconds / 2
                setViewport(viewport.pannedToStart(targetStart))
            }
            panDragStartX = local.x
            panDragStartMilliseconds = viewport.startMilliseconds
            needsDisplay = true
            return
        }
        guard seekEnabled else { return }
        scrubbing = true
        scrub(with: event)
    }

    override func mouseDragged(with event: NSEvent) {
        if panDragging {
            let local = convert(event.locationInWindow, from: nil)
            let bar = panBarRect
            let thumb = panThumbRect
            let travel = max(1, bar.width - thumb.width)
            let maxStart = max(0, viewport.durationMilliseconds - viewport.spanMilliseconds)
            let deltaMs = Double(local.x - panDragStartX) / Double(travel) * maxStart
            setViewport(viewport.pannedToStart(panDragStartMilliseconds + deltaMs))
            return
        }
        if scrubbing { scrub(with: event) }
    }

    override func mouseUp(with event: NSEvent) {
        if panDragging {
            panDragging = false
            needsDisplay = true
            return
        }
        guard scrubbing else { return }
        scrubbing = false
        onScrubEnd?()
    }

    override func magnify(with event: NSEvent) {
        guard durationMilliseconds > 1 else { super.magnify(with: event); return }
        let local = convert(event.locationInWindow, from: nil)
        let track = trackRect
        let ratio = Double(min(max(0, (local.x - track.minX) / max(1, track.width)), 1))
        let factor = max(0.5, min(2.0, 1.0 + Double(event.magnification)))
        zoomBy(factor, anchorRatio: ratio)
    }

    override func scrollWheel(with event: NSEvent) {
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        if durationMilliseconds > 1,
           flags.contains(.option) || flags.contains(.command) || flags.contains(.control),
           abs(event.scrollingDeltaY) > 0.01 {
            let local = convert(event.locationInWindow, from: nil)
            let track = trackRect
            let ratio = Double(min(max(0, (local.x - track.minX) / max(1, track.width)), 1))
            let steps = Double(event.scrollingDeltaY) * (event.hasPreciseScrollingDeltas ? 0.02 : 1.0)
            let factor = pow(NativeRecordingTimelineViewport.wheelZoomFactor, steps)
            zoomBy(factor, anchorRatio: ratio)
            return
        }
        if viewport.isZoomed {
            let horizontal = abs(event.scrollingDeltaX) > abs(event.scrollingDeltaY)
                && abs(event.scrollingDeltaX) > 0.01
            let shiftWheel = flags.contains(.shift) && abs(event.scrollingDeltaY) > 0.01
            if horizontal || shiftWheel {
                let delta = horizontal ? event.scrollingDeltaX : event.scrollingDeltaY
                let scale = event.hasPreciseScrollingDeltas ? 1.0 : 12.0
                let deltaMs = -Double(delta) * scale / Double(max(1, trackRect.width)) * viewport.spanMilliseconds
                setViewport(viewport.panned(by: deltaMs))
                return
            }
        }
        super.scrollWheel(with: event)
    }

    private func scrub(with event: NSEvent) {
        guard seekEnabled, let onSeek else { return }
        let x = convert(event.locationInWindow, from: nil).x
        guard durationMilliseconds > 0,
              let time = viewport.time(atX: Double(x), trackLeft: Double(trackRect.minX),
                                       trackWidth: Double(trackRect.width)) else { return }
        onSeek(min(UInt64(max(0, time).rounded()), durationMilliseconds - 1))
    }

    private func drawFilmstrip(_ image: NSImage, in targetRect: NSRect, clip: NSRect) {
        let frameCount = 12
        let sourceWidth = image.size.width / CGFloat(frameCount)
        let targetWidth = targetRect.width / CGFloat(frameCount)
        guard sourceWidth > 0, targetWidth > 0 else { return }
        // Center-crop each frame vertically to the strip, preserving aspect.
        let sourceHeight = min(image.size.height,
                               sourceWidth * targetRect.height / max(1, targetWidth))
        let sourceY = (image.size.height - sourceHeight) / 2
        for index in 0..<frameCount {
            let dest = NSRect(x: targetRect.minX + CGFloat(index) * targetWidth, y: targetRect.minY,
                              width: targetWidth + 0.5, height: targetRect.height)
            guard dest.maxX >= clip.minX - 1, dest.minX <= clip.maxX + 1 else { continue }
            image.draw(
                in: dest,
                from: NSRect(x: CGFloat(index) * sourceWidth, y: sourceY,
                             width: sourceWidth, height: sourceHeight),
                operation: .copy, fraction: 1, respectFlipped: true,
                hints: [.interpolation: NSImageInterpolation.high])
        }
    }

    private func drawRuler(track: NSRect) {
        let ruler = rulerRect
        guard ruler.width > 0, ruler.height > 0 else { return }
        let widthKey = Int(track.width.rounded())
        let data: RecordingEditorCopy.TimelineRuler
        if let cached = cachedRuler, cached.viewport == viewport, cached.width == widthKey {
            data = cached.ruler
        } else {
            let computed = RecordingEditorCopy.timelineTicks(viewport: viewport,
                                                             trackWidth: Double(track.width))
            cachedRuler = (viewport, widthKey, computed)
            data = computed
        }
        tokens.color("border-subtle").setFill()
        NSRect(x: track.minX, y: ruler.maxY - 1, width: track.width, height: 1).fill()
        let font = NSFont.capturesMonoDigits(ofSize: tokens.number("text-2xs"), weight: .regular)
        let attributes: [NSAttributedString.Key: Any] = [
            .font: font,
            .foregroundColor: tokens.color("text-subtle"),
        ]
        var lastLabelRight: CGFloat = -.infinity
        for tick in data.ticks {
            let x = track.minX + track.width * CGFloat(tick.ratio)
            guard x >= track.minX - 1, x <= track.maxX + 1 else { continue }
            let tickHeight: CGFloat = tick.major ? 5 : 3
            tokens.color(tick.major ? "border" : "border-subtle").setFill()
            NSRect(x: round(x), y: ruler.maxY - 1 - tickHeight, width: 1, height: tickHeight).fill()
            if tick.major, let label = tick.label {
                let text = label as NSString
                let size = text.size(withAttributes: attributes)
                let preferredX = x - size.width / 2
                let clampedX = min(max(track.minX, preferredX), max(track.minX, track.maxX - size.width))
                if clampedX >= lastLabelRight + 4 {
                    text.draw(at: NSPoint(x: clampedX, y: max(0, ruler.maxY - 6 - size.height)),
                              withAttributes: attributes)
                    lastLabelRight = clampedX + size.width
                }
            }
        }
    }

    private func drawPanBar() {
        let bar = panBarRect
        guard bar.width > 0, bar.height > 0, viewport.durationMilliseconds > 0 else { return }
        let radius = bar.height / 2
        let trackPath = NSBezierPath(roundedRect: bar, xRadius: radius, yRadius: radius)
        tokens.color("surface-sunken").setFill(); trackPath.fill()
        NSGraphicsContext.saveGraphicsState()
        trackPath.addClip()
        // Show the trimmed selection span inside the overview bar.
        let trimStartX = bar.minX + bar.width * CGFloat(Double(startMilliseconds) / viewport.durationMilliseconds)
        let trimEndX = bar.minX + bar.width * CGFloat(Double(endMilliseconds) / viewport.durationMilliseconds)
        if trimEndX > trimStartX {
            tokens.color("theme-accent").withAlphaComponent(0.22).setFill()
            NSRect(x: trimStartX, y: bar.minY, width: trimEndX - trimStartX, height: bar.height).fill()
        }
        NSGraphicsContext.restoreGraphicsState()
        tokens.color("border-subtle").setStroke(); trackPath.lineWidth = 1; trackPath.stroke()

        let thumb = panThumbRect
        let thumbRadius = thumb.height / 2
        let thumbPath = NSBezierPath(roundedRect: thumb, xRadius: thumbRadius, yRadius: thumbRadius)
        tokens.color(panDragging ? "n-6" : "surface-raised").setFill(); thumbPath.fill()
        tokens.color(panDragging ? "theme-accent" : "border").setStroke()
        thumbPath.lineWidth = 1; thumbPath.stroke()
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        let track = trackRect
        if showsRuler { drawRuler(track: track) }
        // `.timeline-track`: a sunken, bordered frame around the filmstrip.
        let frame = trackFrameRect
        let background = NSBezierPath(roundedRect: frame, xRadius: tokens.number("r-md"),
                                      yRadius: tokens.number("r-md"))
        tokens.color("surface-sunken").setFill(); background.fill()
        let strip = NSRect(x: track.minX, y: frame.minY + tokens.number("s-2"),
                           width: track.width, height: max(1, frame.height - tokens.number("s-2") * 2))
        let stripPath = NSBezierPath(roundedRect: strip, xRadius: tokens.number("r-xs"),
                                     yRadius: tokens.number("r-xs"))
        if let thumbnailImage {
            NSGraphicsContext.saveGraphicsState()
            stripPath.addClip()
            if viewport.isZoomed {
                let scale = CGFloat(viewport.durationMilliseconds / max(1, viewport.spanMilliseconds))
                let fullWidth = strip.width * scale
                let fullX = strip.minX - fullWidth * CGFloat(viewport.startMilliseconds
                                                             / max(1, viewport.durationMilliseconds))
                let baseTarget = NSRect(x: fullX, y: strip.minY, width: fullWidth, height: strip.height)
                drawFilmstrip(thumbnailImage, in: baseTarget, clip: strip)
                if let zoomedStrip, let zoomedStripImage, zoomedStrip.spanMilliseconds > 0 {
                    let leftRatio = (Double(zoomedStrip.startMilliseconds) - viewport.startMilliseconds)
                        / max(1, viewport.spanMilliseconds)
                    let widthRatio = Double(zoomedStrip.spanMilliseconds) / max(1, viewport.spanMilliseconds)
                    let zoomTarget = NSRect(x: strip.minX + strip.width * CGFloat(leftRatio),
                                            y: strip.minY,
                                            width: strip.width * CGFloat(widthRatio),
                                            height: strip.height)
                    if zoomTarget.intersects(strip) {
                        drawFilmstrip(zoomedStripImage, in: zoomTarget, clip: strip)
                    }
                }
            } else {
                drawFilmstrip(thumbnailImage, in: strip, clip: strip)
            }
            NSGraphicsContext.restoreGraphicsState()
        } else {
            tokens.color("n-5").setFill(); stripPath.fill()
            let paragraph = NSMutableParagraphStyle(); paragraph.alignment = .center
            let font = NSFont.capturesUI(ofSize: tokens.number("text-sm"))
            (thumbnailStateDescription as NSString).draw(
                in: NSRect(x: strip.minX + 4, y: strip.midY - font.pointSize * 0.7,
                           width: max(1, strip.width - 8), height: font.pointSize * 1.5),
                withAttributes: [.font: font, .foregroundColor: tokens.color("text-muted"),
                                 .paragraphStyle: paragraph])
        }
        // `.timeline-excluded`: trimmed-away time dims toward the canvas.
        let startRatio = viewport.ratio(milliseconds: Double(startMilliseconds)) ?? 0
        let endRatio = viewport.ratio(milliseconds: Double(endMilliseconds)) ?? 1
        let startX = min(frame.maxX, max(frame.minX, track.minX + track.width * CGFloat(startRatio)))
        let endX = min(frame.maxX, max(frame.minX, track.minX + track.width * CGFloat(endRatio)))
        NSGraphicsContext.saveGraphicsState()
        background.addClip()
        tokens.color("surface-canvas").withAlphaComponent(0.72).setFill()
        for area in [
            NSRect(x: frame.minX, y: frame.minY, width: max(0, startX - frame.minX), height: frame.height),
            NSRect(x: endX, y: frame.minY, width: max(0, frame.maxX - endX), height: frame.height),
        ] where area.width > 0 {
            area.fill()
        }
        NSGraphicsContext.restoreGraphicsState()
        tokens.color("border").setStroke(); background.lineWidth = 1; background.stroke()
        // Shipping's handle time label, shown while a grip is focused or dragged.
        var active = dragEdge
        if active == nil, let responder = window?.firstResponder {
            if responder === startHandle { active = .start } else if responder === endHandle { active = .end }
        }
        if editingEnabled, let active {
            let handle = active == .start ? startHandle : endHandle
            if !handle.isHidden {
                let value = active == .start ? startMilliseconds : endMilliseconds
                let label: NSString
                if let cached = cachedHandleTime,
                   cached.value == value,
                   cached.duration == durationMilliseconds,
                   cached.zoomed == viewport.isZoomed {
                    label = cached.text
                } else {
                    let formatted = (viewport.isZoomed
                        ? RecordingEditorCopy.preciseTime(value)
                        : RecordingEditorCopy.time(value, duration: durationMilliseconds)) as NSString
                    cachedHandleTime = (value, durationMilliseconds, viewport.isZoomed, formatted)
                    label = formatted
                }
                let attributes: [NSAttributedString.Key: Any] = [
                    .font: NSFont.capturesMonoDigits(ofSize: tokens.number("text-2xs"),
                                                             weight: .semibold),
                    .foregroundColor: tokens.color("theme-accent-ink"),
                ]
                let size = label.size(withAttributes: attributes)
                let padding = tokens.number("s-3")
                let width = size.width + padding * 2
                let x = active == .start ? handle.frame.maxX : handle.frame.minX - width
                let pill = NSRect(x: min(max(0, x), max(0, bounds.width - width)),
                                  y: frame.minY + tokens.number("s-2"), width: width,
                                  height: size.height + 6)
                tokens.color("theme-accent").setFill()
                NSBezierPath(roundedRect: pill, xRadius: tokens.number("r-xs"),
                             yRadius: tokens.number("r-xs")).fill()
                label.draw(at: NSPoint(x: pill.minX + padding, y: pill.minY + 3),
                           withAttributes: attributes)
            }
        }
        if showsPanBar { drawPanBar() }
    }
}

final class RecordingCropHandle: NSView {
    let kind: NativeRecordingCropDragHandle
    weak var overlay: RecordingCropOverlay?
    var enabled = false { didSet { needsDisplay = true; setAccessibilityEnabled(enabled) } }

    init(kind: NativeRecordingCropDragHandle, overlay: RecordingCropOverlay) {
        self.kind = kind; self.overlay = overlay
        super.init(frame: .zero)
        setAccessibilityElement(true); setAccessibilityRole(.slider)
        setAccessibilityLabel("Recording crop \(kind.accessibilityName) handle")
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override var acceptsFirstResponder: Bool { enabled }

    override func mouseDown(with event: NSEvent) {
        guard enabled, let overlay else { return }
        window?.makeFirstResponder(self)
        overlay.beginDrag(kind, at: overlay.convert(event.locationInWindow, from: nil))
    }
    override func mouseDragged(with event: NSEvent) {
        guard let overlay else { return }
        overlay.continueDrag(at: overlay.convert(event.locationInWindow, from: nil))
    }
    override func mouseUp(with event: NSEvent) {
        guard let overlay else { return }
        overlay.continueDrag(at: overlay.convert(event.locationInWindow, from: nil))
        overlay.endDrag()
    }

    override func keyDown(with event: NSEvent) {
        guard let overlay else { return }
        let step = event.modifierFlags.contains(.shift) ? 10.0 : 1.0
        switch event.keyCode {
        case 123: overlay.nudge(kind, deltaX: -step, deltaY: 0)
        case 124: overlay.nudge(kind, deltaX: step, deltaY: 0)
        case 125: overlay.nudge(kind, deltaX: 0, deltaY: step)
        case 126: overlay.nudge(kind, deltaX: 0, deltaY: -step)
        case 53: overlay.endDrag()
        default: super.keyDown(with: event); return
        }
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder(); needsDisplay = true; return accepted
    }
    override func resignFirstResponder() -> Bool {
        overlay?.endDrag()
        let accepted = super.resignFirstResponder(); needsDisplay = true; return accepted
    }

    // Corners announce their horizontal edge; north/south announce Y. Arrow
    // keys retain both axes, and exact entry remains in the numeric fields.
    private var vertical: Bool { kind == .north || kind == .south }
    private func edgeValue(_ crop: NativeRecordingCropRect) -> Double {
        switch kind {
        case .north: Double(crop.y)
        case .south: Double(crop.y + crop.height)
        case .west, .northWest, .southWest: Double(crop.x)
        default: Double(crop.x + crop.width)
        }
    }

    func updateAccessibility() {
        guard let overlay else { return }
        let crop = overlay.crop
        let extent = Double(max(overlay.sourceSize.width, overlay.sourceSize.height))
        func bound(_ direction: Double) -> Double {
            guard let value = NativeRecordingGeometry.afterDrag(crop, source: overlay.sourceSize,
                handle: kind, deltaX: vertical ? 0 : direction * extent,
                deltaY: vertical ? direction * extent : 0,
                lockAspect: overlay.lockAspect) else { return edgeValue(crop) }
            return edgeValue(value)
        }
        setAccessibilityMinValue(NSNumber(value: bound(-1)))
        setAccessibilityMaxValue(NSNumber(value: bound(1)))
        setAccessibilityValue(NSNumber(value: edgeValue(crop)))
        setAccessibilityValueDescription(
            "\(vertical ? "Y" : "X") edge \(Int(edgeValue(crop))) source pixels; X \(crop.x), Y \(crop.y), width \(crop.width), height \(crop.height)")
    }

    override func accessibilityPerformIncrement() -> Bool { adjustAccessibleEdge(1) }
    override func accessibilityPerformDecrement() -> Bool { adjustAccessibleEdge(-1) }

    private func adjustAccessibleEdge(_ delta: Double) -> Bool {
        guard enabled, !isHiddenOrHasHiddenAncestor, !visibleRect.isEmpty,
              let overlay, overlay.editingEnabled,
              // Non-clipping NSViews can report visibility outside their bounds.
              frame.intersects(overlay.bounds.intersection(overlay.visibleRect)),
              let value = NativeRecordingGeometry.afterDrag(overlay.crop, source: overlay.sourceSize,
                handle: kind, deltaX: vertical ? 0 : delta, deltaY: vertical ? delta : 0,
                lockAspect: overlay.lockAspect),
              edgeValue(value) != edgeValue(overlay.crop) else { return false }
        overlay.endDrag()
        overlay.nudge(kind, deltaX: vertical ? 0 : delta, deltaY: vertical ? delta : 0)
        return true
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let overlay else { return }
        let focused = window?.firstResponder === self
        let rect = bounds.insetBy(dx: 5, dy: 5)
        let path = NSBezierPath(ovalIn: rect)
        overlay.tokens.color(enabled ? "theme-accent" : "text-faint").setFill(); path.fill()
        overlay.tokens.color(focused ? "glass-text" : "theme-accent-ink").setStroke()
        path.lineWidth = focused ? 3 : 2; path.stroke()
    }
}

/// The recording preview's scroll view: Cmd/Ctrl+scroll and pinch zoom the
/// media at the pointer (in document points) instead of scrolling.
final class RecordingPreviewScrollView: NSScrollView {
    var onZoom: ((Double, NSPoint) -> Void)?

    override func scrollWheel(with event: NSEvent) {
        guard let onZoom, let document = documentView,
              !event.modifierFlags.intersection([.command, .control]).isEmpty
        else { super.scrollWheel(with: event); return }
        let pixels = event.hasPreciseScrollingDeltas ? -event.scrollingDeltaY : -event.scrollingDeltaY * 10
        guard let factor = NativeEditorViewport.wheelFactor(deltaPixels: pixels) else { return }
        onZoom(factor, document.convert(event.locationInWindow, from: nil))
    }

    override func magnify(with event: NSEvent) {
        let factor = 1 + Double(event.magnification)
        guard let onZoom, let document = documentView, factor.isFinite, factor > 0
        else { super.magnify(with: event); return }
        onZoom(factor, document.convert(event.locationInWindow, from: nil))
    }
}

final class RecordingCropOverlay: NSView {
    fileprivate var tokens: Tokens
    private let imageInset: CGFloat = 12
    var presentedImageRect: NSRect? {
        didSet {
            guard presentedImageRect != oldValue else { return }
            endDrag(); updateHandles(); needsDisplay = true
        }
    }
    var sourceSize = NativeRecordingDimensions(width: 2, height: 2) {
        didSet { endDrag(); updateHandles(); updateAccessibility(); needsDisplay = true }
    }
    var crop = NativeRecordingCropRect(x: 0, y: 0, width: 2, height: 2) {
        didSet { updateHandles(); updateAccessibility(); needsDisplay = true }
    }
    var lockAspect = true { didSet { updateAccessibility() } }
    var onStage: ((NativeRecordingCropRect) -> Void)?
    var onCommitPendingInput: (() -> Void)?
    private(set) var editingEnabled = false
    var interceptsPendingInput = false
    private var initialCrop: NativeRecordingCropRect?
    private var initialPoint: NSPoint?
    private var handles: [NativeRecordingCropDragHandle: RecordingCropHandle] = [:]

    init(tokens: Tokens) {
        self.tokens = tokens
        super.init(frame: .zero)
        setAccessibilityElement(true); setAccessibilityRole(.group)
        setAccessibilityLabel("Recording crop canvas")
        for kind in NativeRecordingCropDragHandle.allCases where kind != .move {
            let handle = RecordingCropHandle(kind: kind, overlay: self)
            handles[kind] = handle; addSubview(handle)
        }
        isHidden = true
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }
    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { editingEnabled }

    var fittedImageRect: NSRect {
        if let presentedImageRect { return presentedImageRect }
        let width = CGFloat(sourceSize.width), height = CGFloat(sourceSize.height)
        let canvas = bounds.insetBy(dx: imageInset, dy: imageInset)
        guard width > 0, height > 0, canvas.width > 0, canvas.height > 0 else { return .zero }
        let scale = min(canvas.width / width, canvas.height / height)
        let size = NSSize(width: width * scale, height: height * scale)
        return NSRect(x: canvas.midX - size.width / 2, y: canvas.midY - size.height / 2,
                      width: size.width, height: size.height)
    }

    var displayedCropRect: NSRect {
        let image = fittedImageRect
        guard image.width > 0, image.height > 0 else { return .zero }
        let scaleX = image.width / CGFloat(sourceSize.width)
        let scaleY = image.height / CGFloat(sourceSize.height)
        return NSRect(x: image.minX + CGFloat(crop.x) * scaleX,
                      y: image.minY + CGFloat(crop.y) * scaleY,
                      width: CGFloat(crop.width) * scaleX,
                      height: CGFloat(crop.height) * scaleY)
    }

    func setEditingEnabled(_ enabled: Bool) {
        editingEnabled = enabled
        handles.values.forEach { $0.enabled = enabled }
        if !enabled { endDrag() }
        window?.invalidateCursorRects(for: self)
        needsDisplay = true
    }

    func beginDrag(_ kind: NativeRecordingCropDragHandle, at point: NSPoint) {
        guard editingEnabled, displayedCropRect.contains(point) || kind != .move else { return }
        activeHandle = kind; initialCrop = crop; initialPoint = point
    }

    func continueDrag(at point: NSPoint) {
        guard editingEnabled, let initialCrop, let initialPoint else { return }
        let image = fittedImageRect
        guard image.width > 0, image.height > 0 else { return }
        let deltaX = Double((point.x - initialPoint.x) * CGFloat(sourceSize.width) / image.width)
        let deltaY = Double((point.y - initialPoint.y) * CGFloat(sourceSize.height) / image.height)
        let kind = activeHandle ?? .move
        guard let value = NativeRecordingGeometry.afterDrag(initialCrop, source: sourceSize,
            handle: kind, deltaX: deltaX, deltaY: deltaY, lockAspect: lockAspect),
            value != crop else { return }
        crop = value; onStage?(value)
    }

    func endDrag() { initialCrop = nil; initialPoint = nil; activeHandle = nil }

    func nudge(_ kind: NativeRecordingCropDragHandle, deltaX: Double, deltaY: Double) {
        guard editingEnabled,
              let value = NativeRecordingGeometry.afterDrag(crop, source: sourceSize,
                handle: kind, deltaX: deltaX, deltaY: deltaY, lockAspect: lockAspect),
              value != crop else { return }
        crop = value; onStage?(value)
    }

    private var activeHandle: NativeRecordingCropDragHandle?
    private func handlePoint(_ kind: NativeRecordingCropDragHandle, rect: NSRect) -> NSPoint {
        switch kind {
        case .north: NSPoint(x: rect.midX, y: rect.minY)
        case .northEast: NSPoint(x: rect.maxX, y: rect.minY)
        case .east: NSPoint(x: rect.maxX, y: rect.midY)
        case .southEast: NSPoint(x: rect.maxX, y: rect.maxY)
        case .south: NSPoint(x: rect.midX, y: rect.maxY)
        case .southWest: NSPoint(x: rect.minX, y: rect.maxY)
        case .west: NSPoint(x: rect.minX, y: rect.midY)
        case .northWest: NSPoint(x: rect.minX, y: rect.minY)
        case .move: NSPoint(x: rect.midX, y: rect.midY)
        }
    }

    private func updateHandles() {
        let rect = displayedCropRect
        for (kind, handle) in handles {
            let point = handlePoint(kind, rect: rect)
            handle.frame = NSRect(x: point.x - 12, y: point.y - 12, width: 24, height: 24)
            handle.needsDisplay = true
        }
    }

    private func updateAccessibility() {
        setAccessibilityValueDescription(
            "X \(crop.x), Y \(crop.y), width \(crop.width), height \(crop.height)")
        handles.values.forEach { $0.updateAccessibility() }
    }

    override func hitTest(_ point: NSPoint) -> NSView? {
        let local = superview.map { convert(point, from: $0) } ?? point
        guard !isHidden, bounds.contains(local), visibleRect.contains(local) else { return nil }
        if interceptsPendingInput {
            return fittedImageRect.contains(local) ? self : nil
        }
        guard editingEnabled else { return nil }
        let ordered = NativeRecordingCropDragHandle.allCases.reversed()
        if let kind = ordered.first(where: { handles[$0]?.frame.contains(local) == true }),
           let handle = handles[kind] { return handle }
        return displayedCropRect.contains(local) ? self : nil
    }

    override func mouseDown(with event: NSEvent) {
        if interceptsPendingInput {
            onCommitPendingInput?()
            return
        }
        guard editingEnabled else { return }
        window?.makeFirstResponder(self)
        beginDrag(.move, at: convert(event.locationInWindow, from: nil))
    }
    override func mouseDragged(with event: NSEvent) {
        continueDrag(at: convert(event.locationInWindow, from: nil))
    }
    override func mouseUp(with event: NSEvent) {
        continueDrag(at: convert(event.locationInWindow, from: nil)); endDrag()
    }
    override func keyDown(with event: NSEvent) {
        let step = event.modifierFlags.contains(.shift) ? 10.0 : 1.0
        switch event.keyCode {
        case 123: nudge(.move, deltaX: -step, deltaY: 0)
        case 124: nudge(.move, deltaX: step, deltaY: 0)
        case 125: nudge(.move, deltaX: 0, deltaY: step)
        case 126: nudge(.move, deltaX: 0, deltaY: -step)
        case 53: endDrag()
        default: super.keyDown(with: event)
        }
    }
    override func resignFirstResponder() -> Bool {
        endDrag(); return super.resignFirstResponder()
    }
    override func setFrameSize(_ newSize: NSSize) {
        if newSize != frame.size { endDrag() }
        super.setFrameSize(newSize); updateHandles()
    }
    override func resetCursorRects() {
        if editingEnabled { addCursorRect(displayedCropRect, cursor: .openHand) }
    }

    override func draw(_ dirtyRect: NSRect) {
        super.draw(dirtyRect)
        guard !isHidden else { return }
        let image = fittedImageRect, selection = displayedCropRect
        guard image.width > 0, image.height > 0, selection.width > 0, selection.height > 0 else { return }
        NSGraphicsContext.saveGraphicsState(); defer { NSGraphicsContext.restoreGraphicsState() }
        NSBezierPath(rect: image.intersection(bounds)).addClip()
        tokens.color("glass-veil-heavy").setFill()
        for area in [
            NSRect(x: image.minX, y: image.minY, width: image.width,
                   height: max(0, selection.minY - image.minY)),
            NSRect(x: image.minX, y: selection.maxY, width: image.width,
                   height: max(0, image.maxY - selection.maxY)),
            NSRect(x: image.minX, y: selection.minY,
                   width: max(0, selection.minX - image.minX), height: selection.height),
            NSRect(x: selection.maxX, y: selection.minY,
                   width: max(0, image.maxX - selection.maxX), height: selection.height),
        ] { NSBezierPath(rect: area).fill() }
        let border = NSBezierPath(rect: selection)
        tokens.color(editingEnabled ? "theme-accent" : "text-faint").setStroke()
        border.lineWidth = 2; border.stroke()
        // `.editor-crop-box > span`: the source-pixel size in an accent pill.
        let sizeText = displayedSizeLabel as NSString
        let attributes: [NSAttributedString.Key: Any] = [
            .font: NSFont.capturesMonoDigits(ofSize: tokens.number("text-2xs"),
                                                     weight: .semibold),
            .foregroundColor: tokens.color("theme-accent-ink"),
        ]
        let textSize = sizeText.size(withAttributes: attributes)
        let padding = tokens.number("s-3")
        let pill = NSRect(x: selection.midX - textSize.width / 2 - padding,
                          y: selection.minY + padding,
                          width: textSize.width + padding * 2, height: textSize.height + 6)
        if selection.contains(pill) {
            tokens.color("theme-accent").setFill()
            NSBezierPath(roundedRect: pill, xRadius: tokens.number("r-xs"),
                         yRadius: tokens.number("r-xs")).fill()
            sizeText.draw(at: NSPoint(x: pill.minX + padding, y: pill.minY + 3),
                          withAttributes: attributes)
        }
    }

    /// The crop box's size badge text, in source pixels.
    var displayedSizeLabel: String { "\(crop.width) × \(crop.height)" }
}

private extension NativeRecordingCropDragHandle {
    var accessibilityName: String {
        switch self {
        case .move: "move"
        case .north: "north"
        case .northEast: "north-east"
        case .east: "east"
        case .southEast: "south-east"
        case .south: "south"
        case .southWest: "south-west"
        case .west: "west"
        case .northWest: "north-west"
        }
    }
}

private enum RecordingPlaybackState {
    case idle
    case playing
    case pausing
}

enum RecordingFileSizeUnit: Int, CaseIterable {
    case kilobytes
    case megabytes
    case gigabytes

    var label: String {
        switch self {
        case .kilobytes: "KB"
        case .megabytes: "MB"
        case .gigabytes: "GB"
        }
    }

    private var digits: Int {
        switch self {
        case .kilobytes: 3
        case .megabytes: 6
        case .gigabytes: 9
        }
    }

    func bytes(_ text: String) -> UInt64? {
        let text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        let parts = text.split(separator: ".", omittingEmptySubsequences: false)
        guard !parts.isEmpty, parts.count <= 2 else { return nil }
        let wholeText = String(parts[0])
        let fractionText = parts.count == 2 ? String(parts[1]) : ""
        guard !(wholeText.isEmpty && fractionText.isEmpty),
              wholeText.utf8.allSatisfy({ $0 >= 48 && $0 <= 57 }),
              fractionText.utf8.allSatisfy({ $0 >= 48 && $0 <= 57 }) else { return nil }
        let whole = wholeText.isEmpty ? 0 : UInt64(wholeText)
        guard let whole else { return nil }
        let factor = Self.powerOfTen(digits)
        let (wholeBytes, overflow) = whole.multipliedReportingOverflow(by: factor)
        guard !overflow else { return nil }
        let kept = String(fractionText.prefix(digits))
        let fraction = kept.isEmpty ? 0 : UInt64(kept)
        guard let fraction else { return nil }
        let fractionBytes = fraction * Self.powerOfTen(digits - kept.count)
        let (bytes, additionOverflow) = wholeBytes.addingReportingOverflow(fractionBytes)
        return additionOverflow ? nil : bytes
    }

    func value(_ bytes: UInt64) -> String {
        let factor = Self.powerOfTen(digits)
        let rawFraction = String(format: "%0*llu", digits, bytes % factor)
        let fraction = rawFraction.replacingOccurrences(of: "0+$", with: "",
                                                         options: .regularExpression)
        return fraction.isEmpty ? String(bytes / factor)
            : "\(bytes / factor).\(fraction)"
    }

    private static func powerOfTen(_ exponent: Int) -> UInt64 {
        (0..<exponent).reduce(1) { value, _ in value * 10 }
    }
}

func formatRecordingFileSizeDelta(estimatedBytes: UInt64?, originalBytes: UInt64) -> String? {
    guard let estimatedBytes, originalBytes > 0 else { return nil }
    let change = (Double(estimatedBytes) / Double(originalBytes) - 1) * 100
    let rounded = change.rounded()
    let percent = change < 0 && abs(change - rounded) == 0.5 ? rounded + 1 : rounded
    guard percent != 0 else { return nil }
    let magnitude = String(format: "%.0f", abs(percent))
    return percent < 0 ? "−\(magnitude)%" : "+\(magnitude)%"
}

/// Routes editor-wide keys before AppKit hands them to the focused view.
private final class RecordingEditorWindow: NSWindow {
    var editorKey: ((NSEvent) -> Bool)?

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        if editorKey?(event) == true { return true }
        return super.performKeyEquivalent(with: event)
    }

    override func sendEvent(_ event: NSEvent) {
        if event.type == .keyDown, editorKey?(event) == true { return }
        super.sendEvent(event)
    }
}

final class RecordingEditorController: NSObject, NSWindowDelegate, NSTextFieldDelegate {
    let window: NSWindow
    let root = Surface()
    private let worker: RecordingEditorWorking
    private let reportError: (String) -> Void
    private let didSaveCopy: () -> Void
    private let didReplaceOriginal: (String) -> Void
    private let confirmDiscard: () -> Bool
    private let requestTermination: () -> Void
    private var tokens: Tokens
    private var generation = 0
    private var artifactID: String?
    private var presentation: RecordingEditorPresentation?
    private var savedEdit: Data?
    private var savedExport: Data?
    private var busy = false {
        didSet { if !busy { requestGraceWork?.cancel(); requestGraceWork = nil; requestGrace = false } }
    }
    /// A preview update or seek that lands within the screenshot editor's
    /// `busyControlsDelay` keeps the controls as they were; greying the whole
    /// editor for one request flashed it on every edit. `guard !busy` still
    /// refuses anything started meanwhile.
    private var requestGrace = false
    private var requestGraceWork: DispatchWorkItem?
    /// One active decode and one latest target, never a pointer-event backlog.
    private var seekingPosition: UInt64?
    private var pendingSeek: UInt64?
    /// A seek made while a long operation owned the worker.
    private var deferredSeek: UInt64?
    private var trimPreviewRequest: [String: Any]?
    private var pendingTrimPreview: [String: Any]?
    private var pickerOpen = false
    private var originalPath: String?
    private var requiresReopen = false
    private var activeCancel: NativeRecordingEditorCancel?
    private var thumbnailCancel: NativeRecordingEditorCancel?
    private var thumbnailRetryAvailable = false
    private var estimate: RecordingEditorEstimate?
    private var comparison: RecordingEditorComparison?
    private var comparisonCancel: NativeRecordingEditorCancel?
    /// Hide was chosen; Show before / after or a new quality mode returns it.
    private(set) var comparisonDismissed = false
    /// The accepted identity last encoded (or failed or cancelled), so the
    /// automatic comparison never loops.
    private var comparisonAttempt: String?
    /// The shipping 350 ms refresh before the identity it waits for.
    private var comparisonWork: DispatchWorkItem?
    private var comparisonWorkKey: String?
    private var comparisonFailure: String?
    /// Shipping's "Save as new file" (`makeCopy`): off saves over a
    /// same-format original, without a confirmation, as shipping does.
    private var saveAsNew = false
    /// Shipping's footer defaults for the original (`recordingUserFacingDefaults`).
    private var sourceDirectory = ""
    private var sourceStem = ""
    /// Live edits: staged values decode their preview once they settle.
    private var applyWork: DispatchWorkItem?
    private var applyWorkKey: String?
    /// A staged identity that failed to apply; it is not retried until edited.
    private var applyFailedKey: String?
    /// A typed value is still being edited; it applies on Return or focus loss.
    private var editingText = false
    /// Shipping's debounced background estimate, once per accepted identity.
    private var estimateWork: DispatchWorkItem?
    private var estimateWorkKey: String?
    private var estimateAttempt: String?
    private var estimateCancel: NativeRecordingEditorCancel?
    /// Operations waiting for a superseded background estimate to stop.
    private var afterEstimate: [() -> Void] = []
    /// What the last successful Save wrote; Save stays disabled until
    /// anything changes (shipping's `alreadySaved`).
    private var savedFingerprint: String?
    private var playbackState = RecordingPlaybackState.idle
    private var previewHovered = false
    private var playbackCancel: NativeRecordingEditorCancel?
    private var playbackPositionMilliseconds: UInt64?
    private var playbackReachedEOF = false
    private var playbackFramePresented = false
    private var playbackLoopEnabled = false
    /// Shipping previews through an unmuted `<video>`: Sound starts on.
    private var playbackSoundEnabled = true
    private var playbackAudioEnabled: Bool?
    private var playbackSpeedPercent = RecordingEditorCopy.playbackSpeeds.defaultPercent
    private var playbackRate: Double { playbackSpeedPercent / 100 }
    /// The rate the running playback session started with.
    private var playbackSessionRate = 1.0
    private var zoomStripWork: DispatchWorkItem?
    private var zoomStripCancel: NativeRecordingEditorCancel?
    private var lastRequestedZoomRange: (UInt64, UInt64)?
    private var gifFramesPerSecond: UInt16 = 15
    private var gifMaximumWidth: UInt32 = 800
    private var maximumSizeEnabled = false
    private var maximumSizeUnit = RecordingFileSizeUnit.megabytes
    /// The palette preset value (`preserve`, `highest` … `tiny`); Maximum keeps
    /// the last preset so GIF palettes follow the user's quality choice.
    private var qualityPreference = "preserve"
    /// Preserve quality mode (MP4 default); otherwise Compress unless Maximum.
    private var preserveQuality = true
    private var playbackLoopControl: RecordingPlaybackLoopControl?
    private var sourceFrameCache: RecordingSourceImage?
    private var sourceFrameCancel: NativeRecordingEditorCancel?
    private var cropAdjustmentActive = false
    private var cropAdjustmentPriorImage: NSImage?
    /// Preview scale of the frame's points; nil is Fit.
    private var previewZoom: CGFloat?
    /// The decoded frame `preview` presents, at full resolution.
    private var previewSource: NSImage?
    private var previewDisplayPixels = CGSize.zero
    private var playbackStopActions: [() -> Void] = []
    private var resumeAfterSeek = false
    private var closeAfterPlayback = false
    private var terminateAfterPlayback = false
    private var switchAfterPlayback: String?

    // Shipping page: a scrolling column of cards above a fixed save footer.
    private let pageScroll = NSScrollView()
    private let page = Surface()
    private let footer = Surface()
    private let footerDivider = Surface()
    private let titleLabel = NSTextField(labelWithString: "Edit recording")
    /// `.recording-editor-warning` for sources that dropped frames.
    private let droppedFramesBand = Surface()
    private let droppedFramesLabel = NSTextField(wrappingLabelWithString: "")
    private let previewPanel = Surface()
    private let previewTitle = NSTextField(labelWithString: "Preview")
    private let previewToolbar = Surface()
    private let previewDivider = Surface()
    private let previewViewport = Surface()
    private let previewSizeTrack = Surface()
    private let previewScroll = RecordingPreviewScrollView()
    private let previewCanvas = Surface()
    private let preview = NSImageView()
    private let previewNote = NSTextField(labelWithString:
        "With a size limit, the saved file may have lower resolution, frame rate or audio quality.")
    let compareView: CompressionCompareView
    private let showComparisonLabel = NSTextField(labelWithString: CompressionCompareCopy.copy.showCaption)
    private var showComparisonButton: CaptureButton!
    private let cropOverlay: RecordingCropOverlay
    private let geometryPanel = Surface()
    private let geometryTitle = NSTextField(labelWithString: "Crop & size")
    private let cropEnabled = NSButton(checkboxWithTitle: "Crop recording", target: nil, action: nil)
    private let cropLock = NSButton(checkboxWithTitle: "Lock aspect ratio", target: nil, action: nil)
    private let cropX = TokenNumberField()
    private let cropY = TokenNumberField()
    private let cropWidth = TokenNumberField()
    private let cropHeight = TokenNumberField()
    private var cropFieldLabels: [NSTextField] = []
    private let outputModeLabel = NSTextField(labelWithString: "Output resolution")
    private let outputMode = ClosurePopUpButton()
    private let outputWidthLabel = NSTextField(labelWithString: "Width")
    private let outputHeightLabel = NSTextField(labelWithString: "Height")
    private let outputWidth = TokenNumberField()
    private let outputHeight = TokenNumberField()
    private let geometryHelp = NSTextField(wrappingLabelWithString:
        "The preview uses even-pixel sizes for the selected format and quality.")
    private var stagedCrop: NativeRecordingCropRect?
    private var cropAspectUnlocked = false
    private var resolutionPreset = NativeRecordingResolutionPreset.original
    private var customOutput = false
    /// Preview caption: the playhead over the duration, in fixed-width digits.
    private let timeLabel = NSTextField(labelWithString: "")
    private let trimPanel = Surface()
    private let trimRangeLabel = NSTextField(labelWithString: "")
    private let thumbnailStatusLabel = NSTextField(labelWithString: "Timeline unavailable.")
    private let trimStartLabel = NSTextField(labelWithString: "Start (ms)")
    private let trimEndLabel = NSTextField(labelWithString: "End (ms)")
    private let trimStart = TokenNumberField()
    private let trimEnd = TokenNumberField()
    private let trimTimeline: RecordingTrimTimeline
    private var resetTrimButton: CaptureButton!
    private var stepBackButton: CaptureButton!
    private var stepForwardButton: CaptureButton!
    private var zoomOutButton: CaptureButton!
    private var zoomResetButton: CaptureButton!
    private var zoomInButton: CaptureButton!
    private let gifPanel = Surface()
    private let gifTitle = NSTextField(labelWithString: "GIF settings")
    private let audioPanel = Surface()
    private let audioTitle = NSTextField(labelWithString: "Audio")
    private let gifAudioNote = NSTextField(wrappingLabelWithString: "GIFs do not include recorded audio.")
    private let systemVolume = NSTextField()
    private let microphoneVolume = NSTextField()
    private let systemVolumeSlider = TokenSlider(value: 100, minValue: 0, maxValue: 200,
                                              target: nil, action: nil)
    private let microphoneVolumeSlider = TokenSlider(value: 100, minValue: 0, maxValue: 200,
                                                  target: nil, action: nil)
    /// Checked includes the track, like shipping's audio rows.
    private let systemAudio = NSButton(checkboxWithTitle: "System audio", target: nil, action: nil)
    private let microphoneAudio = NSButton(checkboxWithTitle: "Microphone", target: nil, action: nil)
    private let monoOutput = NSButton(checkboxWithTitle: "Convert to mono", target: nil, action: nil)
    private let format = ClosurePopUpButton()
    private let qualityPanel = Surface()
    private let qualityTitle = NSTextField(labelWithString: "Save quality")
    private let qualityModeLabel = NSTextField(labelWithString: "Quality mode")
    private let qualityMode = ClosurePopUpButton()
    private let qualityModeHelp = NSTextField(wrappingLabelWithString: "")
    private let qualityLabel = NSTextField(labelWithString: "Quality")
    private let quality = ClosurePopUpButton()
    private let gifFrameRateLabel = NSTextField(labelWithString: "Frame rate")
    private let gifFrameRate = ClosurePopUpButton()
    private let gifMaximumWidthLabel = NSTextField(labelWithString: "Maximum width")
    private let gifMaximumWidthControl = ClosurePopUpButton()
    private let maximumSizeLabel = NSTextField(labelWithString: "Maximum file size")
    private let maximumSizeValue = NSTextField()
    private let maximumSizeUnits = ClosurePopUpButton()
    private let maximumSizeInvalid = NSTextField(labelWithString: "Enter at least 100 KB (decimal units).")
    private let maximumSizeWarning = NSTextField(wrappingLabelWithString:
        "Preserve quality with a hard limit. Save fails if no retry fits; the original stays unchanged.")
    private let estimateTitle = NSTextField(labelWithString: "Est. size")
    private let estimateLabel = NSTextField(labelWithString: "—")
    private let estimateDelta = NSTextField(labelWithString: "")
    private let filenameLabel = NSTextField(labelWithString: "Filename")
    private let savingToLabel = NSTextField(labelWithString: "Saving to")
    /// The folder a new copy is saved in; the filename and format add the rest.
    private let destination = NSTextField(labelWithString: "")
    /// The filename and its inline format select share one field box.
    private let filenameBox = EditorFilenameBox()
    private let filenameField = NSTextField()
    private let status = NSTextField(wrappingLabelWithString: "")
    private let progress = RecordingProgressBar()
    private var saveButton: CaptureButton!
    private let saveAsNewRow = Surface()
    private let saveAsNewSwitch = NSSwitch()
    private let saveAsNewLabel = NSTextField(labelWithString: "Save as new file")
    private var cancelButton: CaptureButton!
    private var changeButton: CaptureButton!
    private var thumbnailRetryButton: CaptureButton!
    private var playbackButton: CaptureButton!
    private var cropAdjustmentButton: CaptureButton!
    private var previewFitButton: CaptureButton!
    private var previewActualButton: CaptureButton!
    private let playbackLoop = RecordingPreviewToggle(title: "Loop preview", leadingIcon: "loop")
    /// Speaker toggle: mutes or unmutes preview playback, never the export.
    private var soundButton: CaptureButton!
    /// Preview-only playback speed slider (5%–200%), never changes export.
    private let playbackSpeed = TokenSlider(value: RecordingEditorCopy.playbackSpeeds.defaultPercent,
        minValue: RecordingEditorCopy.playbackSpeeds.minPercent,
        maxValue: RecordingEditorCopy.playbackSpeeds.maxPercent, target: nil, action: nil)
    private let playbackSpeedLabel = NSTextField(labelWithString: "")
    private var destinationDirectory = ""
    private var compressQuality = "highest"
    private var estimating = false
    private var replacing = false
    private var layoutSignature = ""
    private var lastPreviewImageRect = NSRect.zero
    private var cachedCaptionKey: (UInt64, UInt64, Bool)?
    private var cachedDurationLabel: (UInt64, Bool, String)?
    private var cachedCompareBadgesKey: (UInt64?, UInt64?, Bool)?
    private var previewTrackingArea: NSTrackingArea?
    private var showInFolderButton: CaptureButton!
    /// Copies the saved file itself, beside Show in Folder.
    private var copyFileButton: CaptureButton!
    /// The last new copy this editor saved, for shipping's Show in Folder.
    private var lastSavedPath: String?

    /// A user close of the editor window; quitting does not report closes.
    var didClose: (String) -> Void = { _ in }
    /// Called on the main thread whenever `presentArtifactID` changes.
    var presenceChanged: (String?) -> Void = { _ in }
    private var reportedPresence: String?
    /// Reveals a saved copy in Finder; replaceable for tests.
    var revealFiles: ([URL]) -> Void = { NSWorkspace.shared.activateFileViewerSelecting($0) }

    init(tokens: Tokens, worker: RecordingEditorWorking = RecordingEditorWorker(),
         reportError: @escaping (String) -> Void = { _ in },
         didSaveCopy: @escaping () -> Void = {},
         didReplaceOriginal: @escaping (String) -> Void = { _ in },
         confirmDiscard: (() -> Bool)? = nil,
         requestTermination: @escaping () -> Void = { requestApplicationTermination() }) {
        self.tokens = tokens; self.worker = worker; self.reportError = reportError
        self.didSaveCopy = didSaveCopy; self.didReplaceOriginal = didReplaceOriginal
        self.confirmDiscard = confirmDiscard ?? RecordingEditorController.confirmDiscardAlert
        self.requestTermination = requestTermination
        trimTimeline = RecordingTrimTimeline(tokens: tokens)
        cropOverlay = RecordingCropOverlay(tokens: tokens)
        compareView = CompressionCompareView(tokens: tokens)
        let editorWindow = RecordingEditorWindow(contentRect: NSRect(x: 0, y: 0, width: 960, height: 760),
                          styleMask: [.titled, .closable, .miniaturizable, .resizable],
                          backing: .buffered, defer: false)
        window = editorWindow
        super.init()
        editorWindow.editorKey = { [weak self] in self?.handleEditorKey($0) ?? false }
        window.isReleasedWhenClosed = false
        window.colorSpace = .sRGB
        window.title = EditorWindowTitle.recording
        window.minSize = NSSize(width: 760, height: 540)
        window.appearance = NSAppearance(named: tokens.color("text").brightnessComponent > 0.5
            ? .darkAqua : .aqua)
        window.delegate = self
        root.frame = window.contentView?.bounds ?? NSRect(x: 0, y: 0, width: 960, height: 760)
        root.autoresizingMask = [.width, .height]
        root.wantsLayer = true
        window.contentView = root
        buildUI()
        layout()
    }

    deinit {
        if let tracking = previewTrackingArea {
            previewViewport.removeTrackingArea(tracking)
        }
        NotificationCenter.default.removeObserver(self)
    }

    func present(artifact: CaptureArtifact, historyRoot: String, outputDirectory: String,
                 recordingPreferences: RecordingPreferences? = nil,
                 reveal: ((NSWindow) -> Void)? = nil,
                 completion: ((Bool) -> Void)? = nil) {
        if artifactID == artifact.id, presentation != nil {
            window.makeKeyAndOrderFront(nil)
            NSApp.activate(ignoringOtherApps: true)
            publishPresence()
            completion?(true)
            return
        }
        if playbackState != .idle {
            guard switchAfterPlayback == nil else { completion?(false); return }
            switchAfterPlayback = artifact.id
            pausePlayback { [weak self] in
                guard let self else { completion?(false); return }
                self.switchAfterPlayback = nil
                self.present(artifact: artifact, historyRoot: historyRoot,
                             outputDirectory: outputDirectory,
                             recordingPreferences: recordingPreferences, reveal: reveal, completion: completion)
            }
            return
        }
        if artifactID != nil, operationBlocking || pickerOpen
            || dirty || cropAdjustmentActive {
            showError("Finish, cancel, save, or discard the current recording edits first.")
            window.makeKeyAndOrderFront(nil)
            completion?(false)
            return
        }
        // Another recording supersedes a background estimate.
        estimateCancel?.cancel()
        resetLiveWork()
        generation += 1
        let current = generation
        artifactID = artifact.id; presentation = nil; savedEdit = nil; savedExport = nil
        originalPath = nil; requiresReopen = false
        estimate = nil; activeCancel = nil; thumbnailCancel = nil; busy = true; pickerOpen = false
        comparisonDismissed = false; comparisonAttempt = nil; saveAsNew = false
        invalidateComparison()
        playbackPositionMilliseconds = nil; playbackReachedEOF = false; playbackFramePresented = false
        playbackLoopEnabled = false; playbackLoopControl = nil; playbackLoop.state = .off
        playbackSoundEnabled = true; playbackAudioEnabled = nil
        playbackSpeedPercent = RecordingEditorCopy.playbackSpeeds.defaultPercent
        playbackSpeed.doubleValue = playbackSpeedPercent
        cancelZoomedThumbnails()
        // Custom persisted choices belong to this open, not the next artifact.
        let gifMenus = RecordingEditorCopy.menus(gif: true, baseWidth: 320, baseHeight: 180)
        for (control, key) in [(gifFrameRate, "gif_frame_rates"),
                               (gifMaximumWidthControl, "gif_maximum_widths")] {
            if let choices = gifMenus[key] {
                control.removeAllItems()
                control.addItems(withTitles: choices.map { $0.label })
            }
        }
        gifFramesPerSecond = 15; gifFrameRate.selectItem(withTitle: "15 FPS")
        gifMaximumWidth = 800; gifMaximumWidthControl.selectItem(withTitle: "800 px")
        if gifMaximumWidthControl.item(withTitle: "Original") != nil {
            gifMaximumWidthControl.removeItem(withTitle: "Original")
        }
        maximumSizeEnabled = false; preserveQuality = true; estimating = false; replacing = false
        lastSavedPath = nil; droppedFramesBand.isHidden = true
        maximumSizeUnit = .megabytes; maximumSizeUnits.selectItem(withTitle: "MB")
        maximumSizeValue.stringValue = "10"
        qualityPreference = "preserve"; compressQuality = "highest"
        sourceFrameCache = nil; sourceFrameCancel = nil
        cropAdjustmentActive = false; cropAdjustmentPriorImage = nil
        previewZoom = nil
        cropOverlay.isHidden = true; cropOverlay.setEditingEnabled(false)
        stagedCrop = nil; cropAspectUnlocked = false
        resolutionPreset = .original; customOutput = false
        format.selectItem(at: 0)
        setPreviewImage(nil)
        trimTimeline.clearThumbnails()
        // Shipping's footer starts on the original's folder and filename.
        let defaults = RecordingEditorCopy.saveDefaults(savedPath: artifact.savedPath,
            path: artifact.mediaPath ?? "", createdAt: artifact.createdAt,
            outputDirectory: outputDirectory)
        sourceDirectory = defaults.directory; sourceStem = defaults.stem
        setDestinationDirectory(defaults.directory)
        filenameField.stringValue = defaults.stem
        titleLabel.stringValue = RecordingEditorCopy.title(
            mimeType: artifact.kind == "gif" ? "image/gif" : "video/mp4")
        timeLabel.stringValue = ""
        status.stringValue = ""
        progress.isHidden = true
        updateControls(); layout()
        window.center()
        // An update restart puts the editor back where it sat instead.
        if let reveal { reveal(window) } else { window.makeKeyAndOrderFront(nil); NSApp.activate(ignoringOtherApps: true) }
        publishPresence()
        worker.open(historyRoot: historyRoot, artifactID: artifact.id) { [weak self] result in
            guard let self, self.generation == current, self.artifactID == artifact.id else {
                completion?(false); return
            }
            let accepted: Bool
            switch result {
            case .success(let value):
                accepted = true
                self.busy = false
                self.originalPath = value.originalSavePath
                self.publish(value, initialize: true)
                if let preferences = recordingPreferences {
                    self.gifFramesPerSecond = UInt16(preferences.gifFramesPerSecond)
                    let fpsTitle = "\(self.gifFramesPerSecond) FPS"
                    if self.gifFrameRate.item(withTitle: fpsTitle) == nil {
                        self.gifFrameRate.addItem(withTitle: fpsTitle)
                    }
                    self.gifFrameRate.selectItem(withTitle: fpsTitle)
                    self.gifMaximumWidth = UInt32(preferences.gifMaxWidth)
                    let widthTitle = "\(self.gifMaximumWidth) px"
                    if self.gifMaximumWidthControl.item(withTitle: widthTitle) == nil {
                        self.gifMaximumWidthControl.addItem(withTitle: widthTitle)
                    }
                    self.gifMaximumWidthControl.selectItem(withTitle: widthTitle)
                    let initialFormat = RecordingEditorCopy.initialOutputFormat(
                        mimeType: value.snapshot.source["mime_type"] as? String ?? "video/mp4",
                        preferredFormat: preferences.exportFormat)
                    self.format.selectItem(withTitle: ".\(initialFormat)")
                    self.formatChanged()
                    // Loaded defaults are clean before and after preview acceptance.
                    self.savedEdit = self.canonicalEdit(self.stagedEdit)
                    self.savedExport = self.canonical(self.stagedExport)
                }
                // Without a replaceable original (a reference or a History-only
                // recording), Save as new file is locked on with its `-edited`
                // name, as shipping does for a format change.
                if self.eligibleOriginalPath == nil {
                    self.saveAsNew = true
                    self.filenameField.stringValue = RecordingEditorCopy.editedStem(self.sourceStem)
                }
                self.status.stringValue = self.savingCopy
                    ? "Original remains unchanged. Save creates a new copy." : ""
                self.generateThumbnails(completion: { completion?(true) })
            case .failure(let error):
                accepted = false
                self.busy = false
                self.showError("Couldn’t open recording: \(error.localizedDescription)")
            }
            self.updateControls(); self.layout()
            if !accepted { completion?(false) }
        }
    }

    var dirty: Bool {
        guard presentation != nil else { return false }
        return hasPendingCropInput || canonicalEdit(stagedEdit) != savedEdit
            || canonical(stagedExport) != savedExport
    }

    var activeArtifactID: String? { window.isVisible ? artifactID : nil }
    var presentArtifactID: String? { window.isVisible || window.isMiniaturized ? artifactID : nil }

    private func publishPresence() {
        let current = presentArtifactID
        guard current != reportedPresence else { return }
        reportedPresence = current
        presenceChanged(current)
    }
    /// Closed with no session or open in flight, so the owner may release it.
    var isClosedAndIdle: Bool {
        artifactID == nil && !busy && !window.isVisible && !window.isMiniaturized
    }

    func prepareForTermination() -> Bool {
        trimTimeline.endDrag()
        resumeAfterSeek = false; pendingSeek = nil
        if playbackState != .idle {
            if !terminateAfterPlayback {
                terminateAfterPlayback = true
                pausePlayback { [weak self] in
                    guard let self else { return }
                    self.terminateAfterPlayback = false
                    self.requestTermination()
                }
            }
            showError("Pausing recording playback before quitting…")
            window.makeKeyAndOrderFront(nil); return false
        }
        if estimating, afterEstimate.isEmpty { estimateCancel?.cancel() }
        if operationBlocking || pickerOpen {
            showError("Cancel or wait for the recording operation before quitting.")
            window.makeKeyAndOrderFront(nil); return false
        }
        if dirty {
            showError("Save or discard recording edits before quitting. Recording drafts are not available.")
            window.makeKeyAndOrderFront(nil); return false
        }
        closeSession(); return true
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        trimTimeline.endDrag()
        resumeAfterSeek = false; pendingSeek = nil
        if playbackState != .idle {
            if !closeAfterPlayback {
                closeAfterPlayback = true
                pausePlayback { [weak self] in
                    guard let self else { return }
                    self.closeAfterPlayback = false
                    if self.windowShouldClose(self.window) { self.window.close() }
                }
            }
            return false
        }
        if estimating, afterEstimate.isEmpty {
            // Closing supersedes a background estimate, then closes once it stops.
            supersedeEstimate { [weak self] in
                guard let self else { return }
                if self.windowShouldClose(self.window) { self.window.close() }
            }
            return false
        }
        if busy || pickerOpen {
            showError("Cancel or wait for the recording operation before closing.")
            return false
        }
        if dirty && !confirmDiscard() { return false }
        let closedArtifactID = artifactID
        closeSession()
        if let closedArtifactID { didClose(closedArtifactID) }
        return true
    }

    func windowDidResize(_ notification: Notification) { cropOverlay.endDrag(); layout() }
    func windowDidEndLiveResize(_ notification: Notification) { updatePreviewDisplayImage() }
    func windowDidResignKey(_ notification: Notification) {
        trimTimeline.endDrag(); cropOverlay.endDrag(); pausePlayback()
    }
    func windowDidMiniaturize(_ notification: Notification) { pausePlayback() }
    /// The full-size source frame Adjust crop decoded (33 MB at 4K) is kept
    /// so adjusting again opens at once, but not while nobody can see the
    /// window: miniaturized, hidden or fully covered. The next Adjust crop
    /// decodes it again, showing “Loading frame…” as on first use. The
    /// comparison After image is also dropped from the layer while covered and
    /// restored from `comparison` when the window becomes visible again.
    func windowDidChangeOcclusionState(_ notification: Notification) {
        if !window.occlusionState.contains(.visible) {
            if !cropAdjustmentActive, sourceFrameCancel == nil {
                sourceFrameCache = nil
            }
            compareView.afterImage = nil
            // `comparison` stays: re-encoding it on every uncover would mark
            // the editor busy and refuse Play and Save until it finished.
        } else if compareView.afterImage == nil, comparison?.after != nil {
            publishComparison()
        }
    }
    func controlTextDidChange(_ notification: Notification) {
        if notification.object as? NSTextField === filenameField {
            // Editing the name clears a prior filename error, as shipping does.
            if status.textColor == tokens.color("danger-text") {
                status.stringValue = ""; status.textColor = tokens.color("text-subtle")
            }
            updateControls(); return
        }
        // A typed value applies live once editing ends (Return or focus loss).
        editingText = true
        invalidateComparison()
        if let field = notification.object as? NSTextField,
           field === systemVolume || field === microphoneVolume {
            syncVolumeSlider(field === systemVolume ? systemVolumeSlider : microphoneVolumeSlider,
                             from: field)
            updateControls(); return
        }
        if let field = notification.object as? NSTextField,
           [cropX, cropY, cropWidth, cropHeight].contains(where: { $0 === field }) {
            updateControls(); return
        }
        if notification.object as? NSTextField === maximumSizeValue {
            updateControls(); return
        }
        syncTimelineFromFields(); updateControls()
    }
    func controlTextDidBeginEditing(_ notification: Notification) {
        if notification.object as? NSTextField === filenameField { filenameBox.needsDisplay = true }
    }

    func controlTextDidEndEditing(_ notification: Notification) {
        if notification.object as? NSTextField === filenameField { filenameBox.needsDisplay = true }
        guard let field = notification.object as? NSTextField, field !== filenameField else { return }
        editingText = false
        if [cropX, cropY, cropWidth, cropHeight].contains(where: { $0 === field }) {
            commitCropField(field)
        }
        updateControls()
    }

    /// Views drawn from tokens when built, re-themed by `restyle`.
    private var cards: [Surface] = []
    private var labelInks: [(NSTextField, String)] = []

    /// Shipping `useAppearanceSync`: a theme or accent change re-themes the
    /// open editor in place, keeping the session, trim, crop and edits.
    func restyle(_ tokens: Tokens) {
        let previous = self.tokens
        self.tokens = tokens
        window.appearance = NSAppearance(named: tokens.color("text").brightnessComponent > 0.5
            ? .darkAqua : .aqua)
        root.restyleTokenSubtree(tokens)
        applySurfaceColors()
        for card in cards {
            card.layer?.backgroundColor = tokens.color("surface-raised").cgColor
            card.layer?.borderColor = tokens.color("border-subtle").cgColor
        }
        for (field, ink) in labelInks { field.textColor = tokens.color(ink) }
        filenameField.textColor = tokens.color("text")
        saveAsNewLabel.textColor = tokens.color("text")
        // The status line keeps its meaning (error, progress or detail).
        if let ink = ["danger-text", "text-muted", "text-subtle"].first(where: {
            status.textColor == previous.color($0)
        }) { status.textColor = tokens.color(ink) }
        updateControls()
    }

    private func applySurfaceColors() {
        root.layer?.backgroundColor = tokens.color("surface-canvas").cgColor
        footer.layer?.backgroundColor = tokens.color("surface-raised").cgColor
        footerDivider.layer?.backgroundColor = tokens.color("border-subtle").cgColor
        droppedFramesBand.layer?.backgroundColor = tokens.color("caution-surface").cgColor
        let darkStage = tokens.color("text").brightnessComponent > 0.5
        previewViewport.layer?.backgroundColor = tokens.color(darkStage ? "n-1" : "surface-sunken").cgColor
        previewToolbar.layer?.backgroundColor = tokens.color("surface-raised").cgColor
        previewDivider.layer?.backgroundColor = tokens.color("border-subtle").cgColor
        previewSizeTrack.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
        previewSizeTrack.layer?.borderColor = tokens.color("border-subtle").cgColor
    }

    private func buildUI() {
        root.layer?.backgroundColor = tokens.color("surface-canvas").cgColor
        pageScroll.drawsBackground = false; pageScroll.borderType = .noBorder
        pageScroll.hasVerticalScroller = true; pageScroll.autohidesScrollers = true
        pageScroll.scrollerStyle = .overlay; pageScroll.useTokenScrollers(tokens)
        pageScroll.contentView.drawsBackground = false
        pageScroll.documentView = page
        pageScroll.setAccessibilityLabel("Recording editor page")
        root.addSubview(pageScroll)
        footer.wantsLayer = true
        footer.layer?.backgroundColor = tokens.color("surface-raised").cgColor
        footerDivider.wantsLayer = true
        footerDivider.layer?.backgroundColor = tokens.color("border-subtle").cgColor
        footer.addSubview(footerDivider)
        root.addSubview(footer)

        style(titleLabel, size: "text-xl", color: "text", weight: .semibold, parent: page)
        titleLabel.setAccessibilityLabel("Recording editor title")
        droppedFramesBand.wantsLayer = true
        droppedFramesBand.layer?.backgroundColor = tokens.color("caution-surface").cgColor
        droppedFramesBand.layer?.cornerRadius = tokens.number("r-md")
        droppedFramesBand.isHidden = true
        page.addSubview(droppedFramesBand)
        style(droppedFramesLabel, size: "text-sm", color: "caution-text", parent: droppedFramesBand)
        droppedFramesLabel.setAccessibilityLabel("Dropped frames warning")

        // `.recording-editor-preview`: toolbar, cinema viewport and caption.
        card(previewPanel, parent: page)
        previewPanel.layer?.masksToBounds = true
        // The viewport's rounded top edge tucks under a square toolbar band,
        // leaving only its lower corners rounded.
        previewViewport.wantsLayer = true
        let darkAppearance = tokens.color("text").brightnessComponent > 0.5
        previewViewport.layer?.backgroundColor = tokens.color(darkAppearance ? "n-1" : "surface-sunken").cgColor
        previewViewport.layer?.cornerRadius = tokens.number("r-xl")
        previewPanel.addSubview(previewViewport)
        previewToolbar.wantsLayer = true
        previewToolbar.layer?.backgroundColor = tokens.color("surface-raised").cgColor
        previewPanel.addSubview(previewToolbar)
        previewDivider.wantsLayer = true
        previewDivider.layer?.backgroundColor = tokens.color("border-subtle").cgColor
        previewPanel.addSubview(previewDivider)
        style(previewTitle, size: "text-md", color: "text-muted", weight: .medium, parent: previewPanel)
        previewSizeTrack.wantsLayer = true
        previewSizeTrack.layer?.backgroundColor = tokens.color("surface-sunken").cgColor
        previewSizeTrack.layer?.borderColor = tokens.color("border-subtle").cgColor
        previewSizeTrack.layer?.borderWidth = 1
        previewSizeTrack.layer?.cornerRadius = (tokens.number("h-sm") + 6) / 2
        previewPanel.addSubview(previewSizeTrack)
        previewFitButton = button("Fit", parent: previewSizeTrack) { [weak self] in
            self?.setPreviewZoom(nil)
        }
        previewActualButton = button("100%", parent: previewSizeTrack) { [weak self] in
            self?.setPreviewZoom(1)
        }
        previewFitButton.cornerRadius = tokens.number("h-sm") / 2
        previewActualButton.cornerRadius = tokens.number("h-sm") / 2
        previewFitButton.toolTip = "Fit the decoded frame within the preview. ⌘-scroll or pinch to zoom."
        previewActualButton.toolTip = "Show at actual size. Scroll to see the rest."
        previewScroll.onZoom = { [weak self] factor, point in self?.zoomPreview(by: factor, at: point) }
        previewScroll.drawsBackground = false; previewScroll.borderType = .noBorder
        previewScroll.scrollerStyle = .overlay; previewScroll.autohidesScrollers = true
        previewScroll.useTokenScrollers(tokens)
        previewScroll.contentView.drawsBackground = false
        previewScroll.contentView.postsBoundsChangedNotifications = true
        previewScroll.setAccessibilityLabel("Recording preview viewport")
        previewScroll.documentView = previewCanvas
        previewViewport.addSubview(previewScroll)
        preview.imageScaling = .scaleProportionallyUpOrDown
        preview.setAccessibilityLabel("Decoded recording frame")
        previewCanvas.addSubview(preview)
        // Shipping's automatic comparison covers the media; only its handle,
        // bottom strip and Hide take the pointer.
        compareView.isHidden = true
        compareView.onDismiss = { [weak self] in self?.dismissComparison() }
        previewCanvas.addSubview(compareView)
        cropOverlay.toolTip = "Drag inside to move. Drag a handle to resize. Arrow keys move a focused handle by 1 source pixel; Shift moves 10."
        cropOverlay.onStage = { [weak self] crop in self?.stageGraphicalCrop(crop) }
        cropOverlay.onCommitPendingInput = { [weak self] in
            guard let self else { return }
            self.window.makeFirstResponder(nil)
            _ = self.commitPendingCropInput()
            self.updateControls()
        }
        previewCanvas.addSubview(cropOverlay)
        // `.recording-preview-overlay-play`: an accent circle over the media.
        playbackButton = button("Play", parent: previewViewport) { [weak self] in
            self?.togglePlayback()
        }
        playbackButton.primary = true; playbackButton.circular = true
        playbackButton.iconOnly = true; playbackButton.icon = .shipping("resume")
        playbackButton.iconSide = tokens.number("s-8"); playbackButton.iconStrokeWidth = 2
        playbackButton.setAccessibilityLabel("Play recording preview")
        // Shipping's `<video onClick>` toggles playback; the overlay button
        // fades while playing and returns while the pointer is over the media.
        preview.addGestureRecognizer(NSClickGestureRecognizer(target: self, action: #selector(previewClicked)))
        let tracking = NSTrackingArea(rect: .zero,
            options: [.mouseEnteredAndExited, .activeInKeyWindow, .inVisibleRect], owner: self)
        previewTrackingArea = tracking
        previewViewport.addTrackingArea(tracking)
        playbackLoop.tokens = tokens
        playbackLoop.target = self; playbackLoop.action = #selector(playbackLoopChanged)
        playbackLoop.setAccessibilityLabel("Loop recording preview")
        playbackLoop.toolTip = "Repeat the trimmed clip until paused. This changes only playback, not the saved recording."
        previewPanel.addSubview(playbackLoop)
        soundButton = button("Mute", parent: previewPanel) { [weak self] in self?.togglePlaybackSound() }
        soundButton.quiet = true; soundButton.iconOnly = true
        soundButton.icon = .shipping("volume"); soundButton.iconSide = 18
        soundButton.setAccessibilityLabel("Mute preview"); soundButton.toolTip = "Mute preview"
        playbackSpeed.tokens = tokens
        playbackSpeed.isContinuous = true
        playbackSpeed.target = self; playbackSpeed.action = #selector(playbackSpeedChanged)
        playbackSpeed.setAccessibilityLabel("Playback speed")
        playbackSpeed.toolTip = "Preview playback speed ([ / ]). Audio is muted below 50%. Does not affect the saved file."
        previewPanel.addSubview(playbackSpeed)
        style(playbackSpeedLabel, size: "text-xs", color: "text-subtle", parent: previewPanel)
        playbackSpeedLabel.font = .capturesMonoDigits(ofSize: tokens.number("text-xs"), weight: .regular)
        playbackSpeedLabel.alignment = .right
        playbackSpeedLabel.setAccessibilityElement(false)
        // Fixed-width digits keep the time from shifting while it changes.
        style(timeLabel, size: "text-xs", color: "text-subtle", parent: previewPanel)
        timeLabel.font = .capturesMonoDigits(ofSize: tokens.number("text-xs"), weight: .regular)
        timeLabel.setAccessibilityLabel("Recording playhead time")
        style(previewNote, size: "text-xs", color: "text-faint", parent: previewPanel)
        previewNote.lineBreakMode = .byTruncatingTail
        NotificationCenter.default.addObserver(self, selector: #selector(previewDidScroll(_:)),
            name: NSView.boundsDidChangeNotification, object: previewScroll.contentView)

        // `.recording-timeline`: summary, track and trim/position fields.
        card(trimPanel, parent: page)
        style(trimRangeLabel, size: "text-sm", color: "text", weight: .semibold, parent: trimPanel)
        trimRangeLabel.font = .capturesMonoDigits(ofSize: tokens.number("text-sm"), weight: .semibold)
        trimRangeLabel.setAccessibilityLabel("Recording trim range summary")
        style(thumbnailStatusLabel, size: "text-xs", color: "text-subtle", parent: trimPanel)
        thumbnailStatusLabel.alignment = .right
        trimTimeline.onStage = { [weak self] edge, milliseconds in
            guard let self else { return }
            (edge == .start ? self.trimStart : self.trimEnd).stringValue = String(milliseconds)
            self.invalidateComparison()
            self.updateControls()
        }
        trimTimeline.onTrimPreview = { [weak self] milliseconds in self?.previewTrim(to: milliseconds) }
        trimTimeline.onSeek = { [weak self] milliseconds in self?.seek(to: milliseconds) }
        trimTimeline.onScrubEnd = { [weak self] in
            self?.updateControls()
            self?.updatePreviewDisplayImage()
        }
        trimTimeline.onPlayheadChange = { [weak self] in self?.refreshCaption() }
        trimTimeline.onViewportChange = { [weak self] _ in
            guard let self else { return }
            self.scheduleZoomedThumbnails()
            self.updateControls()
        }
        trimPanel.addSubview(trimTimeline)
        thumbnailRetryButton = button("Retry", parent: trimPanel) { [weak self] in
            self?.generateThumbnails()
        }
        thumbnailRetryButton.setAccessibilityLabel("Retry recording thumbnails")
        configureNumberField(trimStart, label: "Trim start milliseconds")
        configureNumberField(trimEnd, label: "Trim end milliseconds")
        for (text, field) in [(trimStartLabel, trimStart), (trimEndLabel, trimEnd)] {
            style(text, size: "text-xs", color: "text-subtle", parent: trimPanel)
            field.alignment = .right
            trimPanel.addSubview(field)
        }
        resetTrimButton = button("Reset trim", parent: trimPanel) { [weak self] in self?.resetTrim() }
        stepBackButton = button("Previous frame", parent: trimPanel) { [weak self] in
            self?.stepFrame(direction: -1)
        }
        stepBackButton.iconOnly = true; stepBackButton.icon = .shipping("step-back")
        stepBackButton.iconSide = 14; stepBackButton.iconStrokeWidth = 2
        stepBackButton.setAccessibilityLabel("Step back one frame")
        stepBackButton.toolTip = "Previous frame (, or ←)"
        stepForwardButton = button("Next frame", parent: trimPanel) { [weak self] in
            self?.stepFrame(direction: 1)
        }
        stepForwardButton.iconOnly = true; stepForwardButton.icon = .shipping("step-forward")
        stepForwardButton.iconSide = 14; stepForwardButton.iconStrokeWidth = 2
        stepForwardButton.setAccessibilityLabel("Step forward one frame")
        stepForwardButton.toolTip = "Next frame (. or →)"
        zoomOutButton = button("Zoom out", parent: trimPanel) { [weak self] in
            self?.zoomTimeline(factor: 1.0 / NativeRecordingTimelineViewport.buttonZoomFactor)
        }
        zoomOutButton.iconOnly = true; zoomOutButton.icon = .shipping("minus")
        zoomOutButton.iconSide = 14; zoomOutButton.iconStrokeWidth = 2
        zoomOutButton.setAccessibilityLabel("Zoom timeline out")
        zoomOutButton.toolTip = "Zoom out (- or ⌘-)"
        zoomResetButton = button("1×", parent: trimPanel) { [weak self] in
            self?.resetTimelineZoom()
        }
        zoomResetButton.setAccessibilityLabel("Reset timeline zoom")
        zoomResetButton.toolTip = "Reset timeline zoom (0 or ⌘0)"
        zoomInButton = button("Zoom in", parent: trimPanel) { [weak self] in
            self?.zoomTimeline(factor: NativeRecordingTimelineViewport.buttonZoomFactor)
        }
        zoomInButton.iconOnly = true; zoomInButton.icon = .shipping("plus")
        zoomInButton.iconSide = 14; zoomInButton.iconStrokeWidth = 2
        zoomInButton.setAccessibilityLabel("Zoom timeline in")
        zoomInButton.toolTip = "Zoom in (+ or ⌘+)"

        // `.editor-output-card`: GIF settings.
        card(gifPanel, parent: page)
        style(gifTitle, size: "text-lg", color: "text", weight: .semibold, parent: gifPanel)
        style(gifFrameRateLabel, size: "text-xs", color: "text-subtle", parent: gifPanel)
        style(gifMaximumWidthLabel, size: "text-xs", color: "text-subtle", parent: gifPanel)
        // Shipping `RangeSlider` tracks and thumbs.
        for slider in [systemVolumeSlider, microphoneVolumeSlider, playbackSpeed] {
            slider.tokens = tokens
        }
        // Shipping `CustomSelect` triggers; the filename format sits inside its field.
        for popUp in [outputMode, format, qualityMode, quality, gifFrameRate, gifMaximumWidthControl,
                       maximumSizeUnits] {
            popUp.tokens = tokens
        }
        format.selectStyle = .inline
        gifFrameRate.addItems(withTitles: ["8 FPS", "10 FPS", "12 FPS", "15 FPS",
                                              "20 FPS", "24 FPS", "30 FPS"])
        gifFrameRate.selectItem(withTitle: "15 FPS")
        gifFrameRate.target = self; gifFrameRate.action = #selector(gifFrameRateChanged)
        gifFrameRate.setAccessibilityLabel("GIF frame rate")
        gifMaximumWidthControl.addItems(withTitles: ["320 px", "480 px", "640 px", "800 px",
                                                        "1200 px"])
        gifMaximumWidthControl.selectItem(withTitle: "800 px")
        gifMaximumWidthControl.target = self
        gifMaximumWidthControl.action = #selector(gifMaximumWidthChanged)
        gifMaximumWidthControl.setAccessibilityLabel("GIF maximum width")
        gifPanel.addSubview(gifFrameRate); gifPanel.addSubview(gifMaximumWidthControl)

        // Crop & size.
        card(geometryPanel, parent: page)
        style(geometryTitle, size: "text-lg", color: "text", weight: .semibold, parent: geometryPanel)
        cropEnabled.target = self; cropEnabled.action = #selector(cropEnabledChanged)
        cropEnabled.setAccessibilityLabel("Crop recording")
        cropLock.target = self; cropLock.action = #selector(cropLockChanged)
        cropLock.setAccessibilityLabel("Lock recording crop aspect ratio")
        geometryPanel.addSubview(cropEnabled); geometryPanel.addSubview(cropLock)
        cropAdjustmentButton = button("Adjust crop", parent: geometryPanel) { [weak self] in
            self?.toggleCropAdjustment()
        }
        cropAdjustmentButton.setAccessibilityLabel("Adjust recording crop graphically")
        cropAdjustmentButton.toolTip = "Drag the crop on the full source frame. Arrow keys move a focused handle by 1 source pixel; Shift moves 10."
        for (field, accessibilityLabel) in [
            (cropX, "Recording crop X"), (cropY, "Recording crop Y"),
            (cropWidth, "Recording crop width"), (cropHeight, "Recording crop height"),
            (outputWidth, "Recording output width"), (outputHeight, "Recording output height"),
        ] {
            configureNumberField(field, label: accessibilityLabel)
            field.alignment = .right
            if [cropX, cropY, cropWidth, cropHeight].contains(where: { $0 === field }) {
                field.target = self; field.action = #selector(cropFieldCommitted(_:))
            }
            geometryPanel.addSubview(field)
        }
        cropFieldLabels = ["X", "Y", "Width", "Height"].map { title in
            let value = NSTextField(labelWithString: title)
            style(value, size: "text-xs", color: "text-subtle", parent: geometryPanel)
            return value
        }
        for value in [outputModeLabel, outputWidthLabel, outputHeightLabel] {
            style(value, size: "text-xs", color: "text-subtle", parent: geometryPanel)
        }
        outputMode.target = self; outputMode.action = #selector(outputModeChanged)
        outputMode.setAccessibilityLabel("Recording output size")
        geometryPanel.addSubview(outputMode)
        rebuildOutputModeMenu(base: nil)
        style(geometryHelp, size: "text-xs", color: "text-subtle", parent: geometryPanel)

        // Save quality.
        card(qualityPanel, parent: page)
        style(qualityTitle, size: "text-lg", color: "text", weight: .semibold, parent: qualityPanel)
        for value in [qualityModeLabel, qualityLabel, maximumSizeLabel, estimateTitle] {
            style(value, size: "text-xs", color: "text-subtle", parent: qualityPanel)
        }
        qualityMode.target = self; qualityMode.action = #selector(qualityModeChanged)
        qualityMode.setAccessibilityLabel("Save quality")
        quality.target = self; quality.action = #selector(qualityChanged)
        quality.setAccessibilityLabel("Recording export quality")
        let menus = RecordingEditorCopy.menus(gif: false, baseWidth: 2, baseHeight: 2)
        for choice in menus["quality_modes"] ?? [] {
            qualityMode.addItem(withTitle: choice.label)
            qualityMode.lastItem?.representedObject = choice.value
            qualityMode.lastItem?.toolTip = choice.description
        }
        for choice in menus["quality_presets"] ?? [] {
            quality.addItem(withTitle: choice.label)
            quality.lastItem?.representedObject = choice.value
            quality.lastItem?.toolTip = choice.description
        }
        qualityPanel.addSubview(qualityMode); qualityPanel.addSubview(quality)
        style(qualityModeHelp, size: "text-xs", color: "text-subtle", parent: qualityPanel)
        configureNumberField(maximumSizeValue, label: "Maximum recording file size value")
        maximumSizeValue.stringValue = "10"
        maximumSizeValue.placeholderString = "At least 100 KB"
        maximumSizeUnits.addItems(withTitles: RecordingFileSizeUnit.allCases.map { $0.label })
        maximumSizeUnits.selectItem(withTitle: maximumSizeUnit.label)
        maximumSizeUnits.target = self; maximumSizeUnits.action = #selector(maximumSizeUnitChanged)
        maximumSizeUnits.setAccessibilityLabel("Maximum recording file size unit")
        qualityPanel.addSubview(maximumSizeValue); qualityPanel.addSubview(maximumSizeUnits)
        style(maximumSizeInvalid, size: "text-xs", color: "danger-text", parent: qualityPanel)
        style(maximumSizeWarning, size: "text-xs", color: "text-subtle", parent: qualityPanel)
        maximumSizeWarning.setAccessibilityLabel("Maximum recording file size preview warning")
        style(showComparisonLabel, size: "text-xs", color: "text-subtle", parent: qualityPanel)
        showComparisonButton = button(CompressionCompareCopy.copy.show, parent: qualityPanel) { [weak self] in
            self?.showComparison()
        }
        showComparisonButton.isHidden = true; showComparisonLabel.isHidden = true
        style(estimateLabel, size: "text-sm", color: "text", parent: qualityPanel)
        estimateLabel.font = .capturesMonoDigits(ofSize: tokens.number("text-sm"), weight: .regular)
        estimateLabel.setAccessibilityLabel("Recording size estimate")
        estimateLabel.toolTip = "Estimated saved file size for the current edits and settings"
        estimateLabel.setAccessibilityHelp(estimateLabel.toolTip)
        style(estimateDelta, size: "text-xs", color: "positive-text", weight: .semibold, parent: qualityPanel)
        estimateDelta.alignment = .center
        estimateDelta.wantsLayer = true
        estimateDelta.layer?.cornerRadius = tokens.number("r-sm")
        estimateDelta.setAccessibilityLabel("Recording size estimate change")
        estimateDelta.toolTip = "Change versus the original recording file"

        // Audio.
        card(audioPanel, parent: page)
        style(audioTitle, size: "text-lg", color: "text", weight: .semibold, parent: audioPanel)
        style(gifAudioNote, size: "text-sm", color: "caution-text", parent: audioPanel)
        for control in [systemAudio, microphoneAudio, monoOutput] {
            control.target = self; control.action = #selector(stageChanged)
            audioPanel.addSubview(control)
        }
        systemAudio.setAccessibilityLabel("System audio")
        microphoneAudio.setAccessibilityLabel("Microphone")
        monoOutput.setAccessibilityLabel("Mono audio output")
        configureVolumeField(systemVolume, label: "System audio volume percent")
        configureVolumeField(microphoneVolume, label: "Microphone volume percent")
        for (slider, name) in [(systemVolumeSlider, "System audio volume"),
                               (microphoneVolumeSlider, "Microphone volume")] {
            slider.target = self; slider.action = #selector(volumeSliderChanged(_:))
            slider.setAccessibilityLabel(name)
            audioPanel.addSubview(slider)
        }
        audioPanel.addSubview(systemVolume); audioPanel.addSubview(microphoneVolume)

        // `.recording-save-footer`.
        progress.tokens = tokens
        progress.isHidden = true
        footer.addSubview(progress)
        style(filenameLabel, size: "text-xs", color: "text-subtle", parent: footer)
        style(savingToLabel, size: "text-2xs", color: "text-faint", parent: footer)
        style(destination, size: "text-2xs", color: "text-subtle", parent: footer)
        destination.font = .capturesMono(ofSize: tokens.number("text-2xs"), weight: .regular)
        destination.lineBreakMode = .byTruncatingMiddle
        destination.alignment = .right
        destination.setAccessibilityLabel("Recording destination")
        changeButton = button("Change…", parent: footer) { [weak self] in self?.chooseDestination() }
        changeButton.setAccessibilityLabel("Change save location")
        changeButton.toolTip = "Choose the folder for the new copy."
        // `.recording-filename-input`: one box, the stem vertically centred
        // beside its inline format, as in the screenshot editor.
        filenameBox.tokens = tokens
        filenameBox.field = filenameField
        footer.addSubview(filenameBox)
        let filenameCell = TokenNumberFieldCell(textCell: "")
        filenameCell.leadingInset = tokens.number("s-4")
        filenameCell.isEditable = true; filenameCell.isScrollable = true
        filenameCell.lineBreakMode = .byTruncatingTail
        filenameField.cell = filenameCell
        filenameField.isBezeled = false; filenameField.isBordered = false
        filenameField.drawsBackground = false; filenameField.focusRingType = .none
        // Shipping `.recording-destination button`: a borderless 10 px text button.
        changeButton.quiet = true; changeButton.textSize = tokens.number("text-2xs")
        changeButton.cornerRadius = tokens.number("r-sm")
        filenameField.delegate = self
        filenameField.setAccessibilityLabel("Saved filename")
        filenameField.font = .capturesUI(ofSize: tokens.number("text-sm"))
        filenameField.textColor = tokens.color("text")
        filenameBox.addSubview(filenameField)
        // Shipping's MP4 / GIF / WebM select.
        format.addItems(withTitles: [".mp4", ".gif", ".webm"])
        format.item(at: 0)?.toolTip = "MP4"; format.item(at: 1)?.toolTip = "GIF"
        format.item(at: 2)?.toolTip = "WebM"
        format.target = self; format.action = #selector(formatChanged)
        format.setAccessibilityLabel("Recording export format")
        filenameBox.addSubview(format)
        status.textColor = tokens.color("text-subtle"); status.maximumNumberOfLines = 2
        status.font = .capturesUI(ofSize: tokens.number("text-xs"))
        status.alignment = .right
        status.setAccessibilityLabel("Recording editor status")
        footer.addSubview(status)
        cancelButton = button("Cancel", parent: footer) { [weak self] in self?.cancelActiveOperation() }
        // `.recording-make-copy`: checked and locked when the format or source
        // requires a new file.
        saveAsNewSwitch.setAccessibilityLabel("Save as new file")
        saveAsNewSwitch.target = self; saveAsNewSwitch.action = #selector(saveAsNewChanged)
        saveAsNewRow.addSubview(saveAsNewSwitch)
        saveAsNewLabel.font = .capturesUI(ofSize: tokens.number("text-sm"))
        saveAsNewLabel.textColor = tokens.color("text")
        saveAsNewRow.addSubview(saveAsNewLabel)
        footer.addSubview(saveAsNewRow)
        showInFolderButton = button("Show in Folder", parent: footer) { [weak self] in
            self?.revealSavedCopy()
        }
        showInFolderButton.icon = .shipping("folder")
        copyFileButton = button("Copy", parent: footer) { [weak self] in self?.copySavedFile() }
        copyFileButton.icon = .shipping("copy")
        copyFileButton.setAccessibilityLabel("Copy saved file")
        saveButton = button("Save", parent: footer) { [weak self] in self?.saveOrReplace() }
        saveButton.solid = true
        saveButton.icon = .shipping("save")
        installKeyViewLoop()
    }

    /// Shipping DOM order: the preview toolbar (Fit, 100%), the media (Play,
    /// then the crop canvas and its handles, then the comparison split) and
    /// playback options, the timeline, the output, crop and quality cards,
    /// audio, then the save footer. Play starts focused.
    private func installKeyViewLoop() {
        let order: [NSView] = [
            previewSizeTrack, playbackButton, cropOverlay, compareView,
            playbackLoop, soundButton, playbackSpeed, trimPanel, gifPanel,
            cropEnabled, cropAdjustmentButton, cropX, cropY, cropWidth, cropHeight, cropLock,
            outputMode, outputWidth, outputHeight, geometryPanel, qualityPanel,
            systemAudio, systemVolumeSlider, systemVolume,
            microphoneAudio, microphoneVolumeSlider, microphoneVolume, monoOutput, audioPanel,
            footer,
        ]
        KeyViewLoop.install(order, window: window, initial: playbackButton)
    }

    /// A shipping `.editor-card`: raised, hairline border, large radius.
    private func card(_ view: Surface, parent: NSView) {
        cards.append(view)
        view.wantsLayer = true
        view.layer?.backgroundColor = tokens.color("surface-raised").cgColor
        view.layer?.borderColor = tokens.color("border-subtle").cgColor
        view.layer?.borderWidth = 1
        view.layer?.cornerRadius = tokens.number("r-xl")
        parent.addSubview(view)
    }

    private func style(_ field: NSTextField, size: String, color: String,
                       weight: NSFont.Weight = .regular, parent: NSView) {
        field.font = .capturesUI(ofSize: tokens.number(size), weight: weight)
        field.textColor = tokens.color(color)
        labelInks.append((field, color))
        parent.addSubview(field)
    }

    private func rebuildOutputModeMenu(base: NativeRecordingDimensions?) {
        let menus = RecordingEditorCopy.menus(gif: format.indexOfSelectedItem == 1,
                                              baseWidth: base?.width ?? 0,
                                              baseHeight: base?.height ?? 0)
        let choices = menus["resolutions"] ?? []
        let selected = outputMode.indexOfSelectedItem
        if outputMode.numberOfItems != choices.count {
            outputMode.removeAllItems()
            choices.forEach { outputMode.addItem(withTitle: $0.label) }
        }
        for (index, choice) in choices.enumerated() {
            guard let item = outputMode.item(at: index) else { continue }
            item.title = choice.label
            item.representedObject = choice.value
            item.toolTip = choice.description
        }
        if selected >= 0, selected < outputMode.numberOfItems { outputMode.selectItem(at: selected) }
    }

    private func layout() {
        let width = root.bounds.width, height = root.bounds.height
        guard width > 0, height > 0 else { return }
        let footerHeight = layoutFooter(width: width)
        footer.frame = NSRect(x: 0, y: max(0, height - footerHeight), width: width,
                              height: footerHeight)
        pageScroll.frame = NSRect(x: 0, y: 0, width: width, height: max(0, height - footerHeight))
        let pageWidth = pageScroll.contentSize.width
        let contentHeight = layoutPage(width: pageWidth, windowHeight: height)
        page.frame = NSRect(x: 0, y: 0, width: pageWidth,
                            height: max(pageScroll.contentSize.height, contentHeight))
        refreshPreviewLayout(resetScroll: false)
    }

    /// Lays out the scrolling page and returns its content height.
    private func layoutPage(width: CGFloat, windowHeight: CGFloat) -> CGFloat {
        let pad = tokens.number("s-8"), gap = tokens.number("s-5")
        let side = max(pad, (width - 1_220) / 2)
        let inner = max(0, width - side * 2)
        var y = pad
        titleLabel.frame = NSRect(x: side, y: y, width: inner, height: 30)
        y += 30 + gap
        if !droppedFramesBand.isHidden {
            let inset = NSSize(width: tokens.number("s-5"), height: tokens.number("s-4"))
            droppedFramesBand.frame = NSRect(x: side, y: y, width: inner, height: 20 + inset.height * 2)
            droppedFramesLabel.frame = NSRect(x: inset.width, y: inset.height,
                                              width: max(0, inner - inset.width * 2), height: 20)
            y = droppedFramesBand.frame.maxY + gap
        }

        // Preview card.
        let toolbarHeight: CGFloat = 46
        let viewportHeight = min(480, max(180, windowHeight * 0.46))
        let captionTop = toolbarHeight + viewportHeight
        let noteRow: CGFloat = previewNote.isHidden ? 0 : 16
        let captionHeight = tokens.number("s-4") + 18 + noteRow + tokens.number("s-4")
        previewPanel.frame = NSRect(x: side, y: y, width: inner,
                                    height: captionTop + captionHeight)
        layoutPreviewCard(width: inner, toolbarHeight: toolbarHeight, viewportHeight: viewportHeight)
        y = previewPanel.frame.maxY + gap

        // Timeline card.
        layoutTimelineCard(width: inner)
        trimPanel.frame.origin = NSPoint(x: side, y: y)
        y = trimPanel.frame.maxY + gap

        // GIF settings, then Crop & size beside Save quality, then Audio.
        if !gifPanel.isHidden {
            layoutGifCard(width: inner)
            gifPanel.frame.origin = NSPoint(x: side, y: y)
            y = gifPanel.frame.maxY + gap
        }
        let columns = inner >= 700
        let column = columns ? (inner - gap) / 2 : inner
        layoutGeometryCard(width: column)
        layoutQualityCard(width: column)
        geometryPanel.frame.origin = NSPoint(x: side, y: y)
        if columns {
            qualityPanel.frame.origin = NSPoint(x: side + column + gap, y: y)
            y = max(geometryPanel.frame.maxY, qualityPanel.frame.maxY) + gap
        } else {
            qualityPanel.frame.origin = NSPoint(x: side, y: geometryPanel.frame.maxY + gap)
            y = qualityPanel.frame.maxY + gap
        }
        if !audioPanel.isHidden {
            layoutAudioCard(width: inner)
            audioPanel.frame.origin = NSPoint(x: side, y: y)
            y = audioPanel.frame.maxY + gap
        }
        return y - gap + pad
    }

    private func layoutPreviewCard(width: CGFloat, toolbarHeight: CGFloat, viewportHeight: CGFloat) {
        let padding = tokens.number("s-5"), itemGap = tokens.number("s-4")
        let radius = tokens.number("r-xl")
        previewToolbar.frame = NSRect(x: 0, y: 0, width: width, height: toolbarHeight)
        previewDivider.frame = NSRect(x: 0, y: toolbarHeight - 1, width: width, height: 1)
        previewViewport.frame = NSRect(x: 0, y: toolbarHeight - radius, width: width,
                                       height: viewportHeight + radius)
        let controlY = (toolbarHeight - tokens.number("h-sm")) / 2
        // Right to left: Fit | 100%, Loop preview, speaker, playback speed.
        var right = width - padding
        let segmentHeight = tokens.number("h-sm") + 6
        previewSizeTrack.frame = NSRect(x: right - 132, y: (toolbarHeight - segmentHeight) / 2,
                                        width: 132, height: segmentHeight)
        previewFitButton.frame = NSRect(x: 3, y: 3, width: 63, height: segmentHeight - 6)
        previewActualButton.frame = NSRect(x: 66, y: 3, width: 63, height: segmentHeight - 6)
        right = previewSizeTrack.frame.minX - itemGap
        playbackLoop.frame = NSRect(x: right - 112, y: controlY, width: 112, height: tokens.number("h-sm"))
        let speaker = tokens.number("h-sm")
        soundButton.frame = NSRect(x: playbackLoop.frame.minX - tokens.number("s-2") - speaker,
                                   y: controlY, width: speaker, height: speaker)
        let speedRight = (soundButton.isHidden ? playbackLoop.frame.minX : soundButton.frame.minX)
            - tokens.number("s-3")
        // Fixed-width digits fit "200%" without the slider shifting.
        let speedLabelWidth: CGFloat = 38, speedWidth: CGFloat = 96
        playbackSpeedLabel.frame = NSRect(x: speedRight - speedLabelWidth, y: (toolbarHeight - 18) / 2,
                                          width: speedLabelWidth, height: 18)
        playbackSpeed.frame = NSRect(x: playbackSpeedLabel.frame.minX - tokens.number("s-2") - speedWidth,
                                     y: controlY, width: speedWidth, height: tokens.number("h-sm"))
        previewTitle.frame = NSRect(x: padding, y: (toolbarHeight - 18) / 2, width: 56, height: 18)
        // Viewport: the media fits inside a padded, sunken well.
        previewScroll.frame = NSRect(x: padding, y: radius + padding,
                                     width: max(0, width - padding * 2),
                                     height: max(0, viewportHeight - padding * 2))
        // Caption below the viewport.
        var y = toolbarHeight + viewportHeight + tokens.number("s-4")
        timeLabel.frame = NSRect(x: padding, y: y, width: max(0, width - padding * 2), height: 18)
        y += 18
        previewNote.frame = NSRect(x: padding, y: y, width: max(0, width - padding * 2), height: 16)
    }

    /// Positions the overlay play control in the bottom-left corner of the
    /// visible media, so it never covers the middle of the frame.
    private func layoutOverlayPlay(imageRect: NSRect) {
        let size = tokens.number("s-12") - tokens.number("s-4")
        let inset = tokens.number("s-4")
        // Fit mode hands over the whole padded well; the image view letterboxes
        // the frame inside it, so find the media's own aspect-fit rectangle.
        var mediaRect = imageRect
        if let media = previewSource?.size, media.width > 0, media.height > 0 {
            let fit = min(imageRect.width / media.width, imageRect.height / media.height)
            mediaRect = NSRect(x: imageRect.midX - media.width * fit / 2,
                               y: imageRect.midY - media.height * fit / 2,
                               width: media.width * fit, height: media.height * fit)
        }
        let visible = previewScroll.convert(mediaRect.intersection(previewCanvas.visibleRect),
                                            from: previewCanvas)
        let viewportRect = previewViewport.convert(visible, from: previewScroll)
        let bounds = previewViewport.convert(previewScroll.bounds, from: previewScroll)
        var center = NSPoint(x: viewportRect.minX + inset + size / 2,
                             y: viewportRect.maxY - inset - size / 2)
        if comparison != nil {
            // Keep play above the comparison's bottom strip.
            center.y = viewportRect.maxY - tokens.number("s-5") - tokens.number("s-10") - size / 2
        }
        if viewportRect.isEmpty { center = NSPoint(x: bounds.midX, y: bounds.midY) }
        center.x = min(max(center.x, bounds.minX + size / 2), max(bounds.minX + size / 2, bounds.maxX - size / 2))
        center.y = min(max(center.y, bounds.minY + size / 2), max(bounds.minY + size / 2, bounds.maxY - size / 2))
        playbackButton.frame = NSRect(x: center.x - size / 2, y: center.y - size / 2,
                                      width: size, height: size)
    }

    private func layoutTimelineCard(width: CGFloat) {
        let padding = tokens.number("s-6"), itemGap = tokens.number("s-3")
        let fieldHeight = tokens.number("h-sm")
        var y = tokens.number("s-5")
        let contentWidth = max(0, width - padding * 2)
        trimRangeLabel.frame = NSRect(x: padding, y: y, width: contentWidth / 2, height: 18)
        var right = width - padding
        thumbnailRetryButton.frame = NSRect(x: right - 64, y: y - 5, width: 64, height: 26)
        if !thumbnailRetryButton.isHidden { right = thumbnailRetryButton.frame.minX - itemGap }
        thumbnailStatusLabel.frame = NSRect(x: max(padding, right - 200), y: y + 1,
                                            width: min(200, max(0, right - padding)), height: 16)
        y += 18 + tokens.number("s-4")
        trimTimeline.frame = NSRect(x: padding, y: y, width: contentWidth,
                                    height: RecordingTrimTimeline.preferredHeight(zoomed: trimTimeline.viewport.isZoomed))
        y = trimTimeline.frame.maxY + tokens.number("s-4")
        var x = padding
        let rowY = y
        func place(_ view: NSView, width: CGFloat, height: CGFloat, dy: CGFloat) {
            view.frame = NSRect(x: x, y: rowY + dy, width: width, height: height)
            x = view.frame.maxX + itemGap
        }
        // Fit the longest value either field can hold (the duration in ms)
        // inside the 12 pt leading inset, 30 pt stepper column and the cell's
        // 2 pt padding each side, so long clips never clip the End value.
        let longestTrim = String(presentation?.snapshot.durationMilliseconds ?? 0) as NSString
        let trimFont: NSFont = trimEnd.font ?? .capturesMonoDigits(ofSize: 13, weight: .regular)
        let trimDigits = ceil(longestTrim.size(withAttributes: [.font: trimFont]).width)
        let trimFieldWidth = max(72, 12 + TokenNumberField.stepperWidth + 4 + trimDigits + 4)
        place(trimStartLabel, width: 60, height: 16, dy: 6)
        place(trimStart, width: trimFieldWidth, height: fieldHeight, dy: 0)
        x += tokens.number("s-3")
        place(trimEndLabel, width: 54, height: 16, dy: 6)
        place(trimEnd, width: trimFieldWidth, height: fieldHeight, dy: 0)
        place(resetTrimButton, width: 92, height: fieldHeight, dy: 0)

        let iconBtn: CGFloat = fieldHeight
        let zoomResetW: CGFloat = 50
        let groupGap: CGFloat = tokens.number("s-2")
        let innerGap: CGFloat = 4
        let toolsWidth = iconBtn * 4 + zoomResetW + innerGap * 3 + groupGap
        let toolsY: CGFloat
        var toolsX: CGFloat
        if x + groupGap + toolsWidth <= width - padding {
            toolsY = rowY
            toolsX = width - padding - toolsWidth
        } else {
            toolsY = rowY + fieldHeight + tokens.number("s-3")
            toolsX = padding
        }
        for (control, controlWidth, gapAfter) in [
            (stepBackButton, iconBtn, innerGap),
            (stepForwardButton, iconBtn, groupGap),
            (zoomOutButton, iconBtn, innerGap),
            (zoomResetButton, zoomResetW, innerGap),
            (zoomInButton, iconBtn, CGFloat(0)),
        ] {
            control?.frame = NSRect(x: toolsX, y: toolsY, width: controlWidth, height: fieldHeight)
            toolsX += controlWidth + gapAfter
        }
        trimPanel.frame.size = NSSize(width: width, height: toolsY + fieldHeight + tokens.number("s-6"))
    }

    private func layoutGifCard(width: CGFloat) {
        let padding = tokens.number("s-6"), gap = tokens.number("s-4")
        gifTitle.frame = NSRect(x: padding, y: padding, width: max(0, width - padding * 2), height: 20)
        let column = max(0, (width - padding * 2 - gap) / 2)
        let labelY = gifTitle.frame.maxY + tokens.number("s-5")
        gifFrameRateLabel.frame = NSRect(x: padding, y: labelY, width: column, height: 16)
        gifMaximumWidthLabel.frame = NSRect(x: padding + column + gap, y: labelY, width: column, height: 16)
        let controlY = labelY + 16 + tokens.number("s-2")
        gifFrameRate.frame = NSRect(x: padding, y: controlY, width: column, height: tokens.number("h-sm"))
        gifMaximumWidthControl.frame = NSRect(x: padding + column + gap, y: controlY, width: column,
                                              height: tokens.number("h-sm"))
        gifPanel.frame.size = NSSize(width: width, height: gifFrameRate.frame.maxY + padding)
    }

    private func layoutGeometryCard(width: CGFloat) {
        let padding = tokens.number("s-6"), gap = tokens.number("s-4")
        let content = max(0, width - padding * 2)
        let fieldHeight = tokens.number("h-sm")
        geometryTitle.frame = NSRect(x: padding, y: padding, width: content, height: 20)
        var y = geometryTitle.frame.maxY + tokens.number("s-5")
        cropEnabled.frame = NSRect(x: padding, y: y, width: min(content, 160), height: 20)
        y += 20 + tokens.number("s-5")
        let column = max(0, (content - gap * 3) / 4)
        for (index, field) in [cropX, cropY, cropWidth, cropHeight].enumerated() {
            let x = padding + CGFloat(index) * (column + gap)
            cropFieldLabels[index].frame = NSRect(x: x, y: y, width: column, height: 16)
            field.frame = NSRect(x: x, y: y + 16 + tokens.number("s-2"), width: column,
                                 height: fieldHeight)
        }
        y += 16 + tokens.number("s-2") + fieldHeight + tokens.number("s-5")
        cropLock.frame = NSRect(x: padding, y: y + 4, width: 150, height: 20)
        cropAdjustmentButton.frame = NSRect(x: cropLock.frame.maxX + gap, y: y, width: 112,
                                            height: fieldHeight)
        y += fieldHeight + tokens.number("s-5")
        outputModeLabel.frame = NSRect(x: padding, y: y, width: content, height: 16)
        y += 16 + tokens.number("s-2")
        outputMode.frame = NSRect(x: padding, y: y, width: min(content, 430), height: fieldHeight)
        y += fieldHeight + tokens.number("s-5")
        if customOutput {
            let half = max(0, (content - gap) / 2)
            outputWidthLabel.frame = NSRect(x: padding, y: y, width: half, height: 16)
            outputHeightLabel.frame = NSRect(x: padding + half + gap, y: y, width: half, height: 16)
            y += 16 + tokens.number("s-2")
            outputWidth.frame = NSRect(x: padding, y: y, width: half, height: fieldHeight)
            outputHeight.frame = NSRect(x: padding + half + gap, y: y, width: half, height: fieldHeight)
            y += fieldHeight + tokens.number("s-5")
        }
        geometryHelp.frame = NSRect(x: padding, y: y, width: content, height: 30)
        geometryPanel.frame.size = NSSize(width: width, height: geometryHelp.frame.maxY + padding)
    }

    private func layoutQualityCard(width: CGFloat) {
        let padding = tokens.number("s-6"), gap = tokens.number("s-4")
        let content = max(0, width - padding * 2)
        let fieldHeight = tokens.number("h-sm")
        let controlWidth = min(content, 430)
        qualityTitle.frame = NSRect(x: padding, y: padding, width: content, height: 20)
        var y = qualityTitle.frame.maxY + tokens.number("s-5")
        qualityModeLabel.frame = NSRect(x: padding, y: y, width: content, height: 16)
        y += 16 + tokens.number("s-2")
        qualityMode.frame = NSRect(x: padding, y: y, width: controlWidth, height: fieldHeight)
        y += fieldHeight + tokens.number("s-3")
        qualityModeHelp.frame = NSRect(x: padding, y: y, width: content, height: 30)
        y += 30 + tokens.number("s-3")
        if !quality.isHidden {
            qualityLabel.frame = NSRect(x: padding, y: y, width: content, height: 16)
            y += 16 + tokens.number("s-2")
            quality.frame = NSRect(x: padding, y: y, width: controlWidth, height: fieldHeight)
            y += fieldHeight + tokens.number("s-5")
        }
        if !maximumSizeValue.isHidden {
            maximumSizeLabel.frame = NSRect(x: padding, y: y, width: content, height: 16)
            y += 16 + tokens.number("s-2")
            maximumSizeValue.frame = NSRect(x: padding, y: y, width: 96, height: fieldHeight)
            maximumSizeUnits.frame = NSRect(x: maximumSizeValue.frame.maxX + gap, y: y, width: 72,
                                            height: fieldHeight)
            y += fieldHeight + tokens.number("s-3")
            if !maximumSizeInvalid.isHidden {
                maximumSizeInvalid.frame = NSRect(x: padding, y: y, width: content, height: 16)
                y += 16 + tokens.number("s-2")
            }
            maximumSizeWarning.frame = NSRect(x: padding, y: y, width: content, height: 30)
            y += 30 + tokens.number("s-3")
        }
        if !showComparisonButton.isHidden {
            showComparisonLabel.frame = NSRect(x: padding, y: y, width: content, height: 16)
            y += 16 + tokens.number("s-2")
            showComparisonButton.frame = NSRect(x: padding, y: y, width: 160, height: fieldHeight)
            y += fieldHeight + tokens.number("s-3")
        }
        estimateTitle.frame = NSRect(x: padding, y: y, width: content, height: 16)
        y += 16 + tokens.number("s-2")
        let estimateWidth = min(max(56, estimateLabel.intrinsicContentSize.width + 4),
                                max(56, content - 190))
        estimateLabel.frame = NSRect(x: padding, y: y + 6, width: estimateWidth, height: 18)
        let x = estimateLabel.frame.maxX + gap
        if !estimateDelta.isHidden {
            let deltaWidth = estimateDelta.intrinsicContentSize.width + tokens.number("s-3") * 2
            estimateDelta.frame = NSRect(x: x, y: y + 6, width: deltaWidth, height: 18)
        }
        qualityPanel.frame.size = NSSize(width: width, height: y + fieldHeight + padding)
    }

    private func layoutAudioCard(width: CGFloat) {
        let padding = tokens.number("s-6"), gap = tokens.number("s-4")
        let content = max(0, width - padding * 2)
        audioTitle.frame = NSRect(x: padding, y: padding, width: content, height: 20)
        var y = audioTitle.frame.maxY + tokens.number("s-5")
        if !gifAudioNote.isHidden {
            gifAudioNote.frame = NSRect(x: padding, y: y, width: content, height: 18)
            audioPanel.frame.size = NSSize(width: width, height: gifAudioNote.frame.maxY + padding)
            return
        }
        let rowHeight = tokens.number("h-sm")
        for (toggle, slider, field) in [(systemAudio, systemVolumeSlider, systemVolume),
                                        (microphoneAudio, microphoneVolumeSlider, microphoneVolume)]
            where !toggle.isHidden {
            toggle.frame = NSRect(x: padding, y: y + 4, width: 130, height: 20)
            // A bezeled single-line field draws its text at the top, so a
            // row-tall frame leaves the percent high. Keep the field at its
            // natural height, centred on the row like the toggle and slider.
            let natural = field.intrinsicContentSize.height
            let fieldHeight = natural > 0 ? min(rowHeight, ceil(natural)) : rowHeight
            field.frame = NSRect(x: width - padding - 72, y: y + floor((rowHeight - fieldHeight) / 2),
                                 width: 72, height: fieldHeight)
            slider.frame = NSRect(x: toggle.frame.maxX + gap, y: y + 4,
                                  width: max(0, field.frame.minX - gap - toggle.frame.maxX - gap),
                                  height: 20)
            y += tokens.number("h-sm") + tokens.number("s-4")
        }
        monoOutput.frame = NSRect(x: padding, y: y, width: 180, height: 20)
        audioPanel.frame.size = NSSize(width: width, height: monoOutput.frame.maxY + padding)
    }

    /// Lays out the fixed save footer and returns its height.
    private func layoutFooter(width: CGFloat) -> CGFloat {
        let marginX = tokens.number("s-7"), marginY = tokens.number("s-6")
        let gap = tokens.number("s-4"), buttonGap = tokens.number("s-3")
        let available = max(0, width - marginX * 2)
        let fieldHeight = tokens.number("h-md")
        // Right to left, as shipping: Save, then the native actions and Cancel.
        let actions: [(NSView, CGFloat)] = [(saveButton, 104),
                                            (showInFolderButton, 146), (copyFileButton, 96),
                                            (cancelButton, 156),
                                            (saveAsNewRow, 156)]
        let visible = actions.filter { !$0.0.isHidden }
        let actionsWidth = visible.reduce(CGFloat(0)) { $0 + $1.1 }
            + buttonGap * CGFloat(max(0, visible.count - 1))
        // Filename and actions share one row when both fit, else they stack.
        let beside = available - actionsWidth - tokens.number("s-6")
        let wide = beside >= 280
        let filenameWidth = wide ? min(420, beside) : available
        // Filename heading: label, then "Saving to <folder> Change…" on the right.
        var y = marginY
        let changeTop = y - 2
        changeButton.frame = NSRect(x: marginX + filenameWidth - 72, y: changeTop, width: 72, height: 20)
        let buttonFont = NSFont.capturesUI(ofSize: tokens.number("text-2xs"), weight: .medium)
        let buttonLineH = ceil(("Change…" as NSString).size(withAttributes: [.font: buttonFont]).height)
        let baselineY = changeTop + (20 - buttonLineH) / 2 + buttonFont.ascender
        let alignToBaseline: (NSTextField, CGFloat, CGFloat) -> NSRect = { label, x, w in
            let font = label.font ?? buttonFont
            let h = ceil(("Ag" as NSString).size(withAttributes: [.font: font]).height)
            return NSRect(x: x, y: (baselineY - font.ascender).rounded(), width: w, height: h)
        }
        filenameLabel.frame = alignToBaseline(filenameLabel, marginX, 64)
        let folderLeft = filenameLabel.frame.maxX + gap + 56
        let folderRoom = max(0, changeButton.frame.minX - gap - folderLeft)
        // Shipping `.recording-destination output`: the whole path up to 190px,
        // middle-truncated past that. Measured from the string, because a
        // truncating label's intrinsic width follows its last (squeezed) frame.
        let pathWidth = ceil((destination.stringValue as NSString).size(withAttributes: [
            .font: destination.font as Any]).width) + 4
        let folderWidth = min(folderRoom, 190, pathWidth)
        let folderRight = changeButton.frame.minX - gap
        destination.frame = alignToBaseline(destination, folderRight - folderWidth, folderWidth)
        savingToLabel.frame = alignToBaseline(savingToLabel, destination.frame.minX - 52, 48)
        savingToLabel.alignment = .right
        y += 16 + tokens.number("s-2")
        // `.recording-filename-input`: the stem with its format attached.
        let formatWidth: CGFloat = 84
        filenameBox.frame = NSRect(x: marginX, y: y, width: filenameWidth, height: fieldHeight)
        format.frame = NSRect(x: filenameWidth - 1 - formatWidth, y: 1, width: formatWidth,
                              height: fieldHeight - 2)
        filenameField.frame = NSRect(x: 1, y: 1, width: max(0, format.frame.minX - 1),
                                     height: fieldHeight - 2)
        var actionsTop = marginY
        if !wide { actionsTop = filenameBox.frame.maxY + tokens.number("s-5") }
        let actionsLeft = wide ? marginX + filenameWidth + tokens.number("s-6") : marginX
        let actionsRight = width - marginX
        status.frame = NSRect(x: actionsLeft, y: actionsTop, width: max(0, actionsRight - actionsLeft),
                              height: 16)
        let buttonsY = actionsTop + 16 + tokens.number("s-2")
        var right = actionsRight
        for (control, controlWidth) in actions {
            control.frame = NSRect(x: right - controlWidth, y: buttonsY, width: controlWidth,
                                   height: fieldHeight)
            if !control.isHidden { right = control.frame.minX - buttonGap }
        }
        let switchSize = saveAsNewSwitch.intrinsicContentSize
        saveAsNewSwitch.frame = NSRect(x: 0, y: (fieldHeight - switchSize.height) / 2,
                                       width: switchSize.width, height: switchSize.height)
        saveAsNewLabel.frame = NSRect(x: switchSize.width + tokens.number("s-3"), y: (fieldHeight - 18) / 2,
                                      width: max(0, saveAsNewRow.frame.width - switchSize.width
                                          - tokens.number("s-3")), height: 18)
        let height = buttonsY + fieldHeight + marginY
        progress.frame = NSRect(x: 0, y: 0, width: width, height: 3)
        footerDivider.frame = NSRect(x: 0, y: 0, width: width, height: 1)
        return height
    }

    /// Fit's scale: the frame fitted inside the viewport's 12 pt inset.
    private var previewFitScale: CGFloat? {
        let image = previewSource?.size ?? .zero, viewport = previewScroll.contentSize
        guard image.width > 0, image.height > 0, viewport.width > 24, viewport.height > 24 else { return nil }
        return min((viewport.width - 24) / image.width, (viewport.height - 24) / image.height)
    }

    /// Fit, 100% or a wheel/pinch zoom. An anchor (in canvas points) keeps the
    /// media point under it in place; without one the view returns to its origin.
    private func setPreviewZoom(_ zoom: CGFloat?, anchor: NSPoint? = nil) {
        guard previewZoom != zoom else { return }
        let clip = previewScroll.contentView
        var media = lastPreviewImageRect
        if previewZoom == nil, let fit = previewFitScale, let image = previewSource?.size {
            // Fit's image view letterboxes the frame inside its rect.
            let size = NSSize(width: image.width * fit, height: image.height * fit)
            media = NSRect(x: media.midX - size.width / 2, y: media.midY - size.height / 2,
                           width: size.width, height: size.height)
        }
        previewZoom = zoom
        cropOverlay.endDrag()
        refreshPreviewLayout(resetScroll: true)
        if zoom != nil, let anchor, media.width > 0, media.height > 0 {
            let image = lastPreviewImageRect
            let origin = NSPoint(
                x: image.minX + (anchor.x - media.minX) / media.width * image.width
                    - (anchor.x - clip.bounds.minX),
                y: image.minY + (anchor.y - media.minY) / media.height * image.height
                    - (anchor.y - clip.bounds.minY))
            clip.scroll(to: clip.constrainBoundsRect(NSRect(origin: origin, size: clip.bounds.size)).origin)
            previewScroll.reflectScrolledClipView(clip)
        }
        updateControls()
    }

    private func zoomPreview(by factor: Double, at point: NSPoint) {
        guard let fit = previewFitScale else { return }
        let zoom = NativeRecordingPreviewZoom.next(previewZoom.map(Double.init), fit: Double(fit), factor: factor)
        setPreviewZoom(zoom.map { CGFloat($0) }, anchor: point)
    }

    @objc private func previewDidScroll(_ notification: Notification) {
        guard let clipView = notification.object as? NSClipView,
              clipView === previewScroll.contentView else { return }
        cropOverlay.endDrag()
        layoutOverlayPlay(imageRect: lastPreviewImageRect)
        compareView.needsDisplay = true // Its handle stays centred in the visible media.
    }

    private func setPreviewImage(_ image: NSImage?) {
        let previousSize = previewSource?.size
        previewSource = image
        preview.image = image
        previewDisplayPixels = .zero
        if playbackState == .playing, let image, let previousSize, image.size == previousSize,
           !preview.bounds.isEmpty {
            return
        }
        refreshPreviewLayout(resetScroll: false)
    }

    /// In Fit, the image view shows the frame downsampled to the pixels it
    /// covers, so Core Animation keeps a copy that size instead of a full
    /// 2224×1832 frame (13 MB). Actual size and playback show the decoded
    /// frame itself; playback frames are not resampled on the main thread.
    private func updatePreviewDisplayImage() {
        let showSource = { [self] in
            if preview.image !== previewSource { preview.image = previewSource }
            previewDisplayPixels = .zero
        }
        guard let source = previewSource, previewZoom == nil, playbackState != .playing,
              !trimTimeline.scrubbing, !trimTimeline.trimming,
              source.size.width > 0, source.size.height > 0,
              let image = source.cgImage(forProposedRect: nil, context: nil, hints: nil)
        else { return showSource() }
        if window.inLiveResize { return }
        let scale = window.backingScaleFactor
        let fit = min(preview.bounds.width / source.size.width, preview.bounds.height / source.size.height)
        let pixels = CGSize(width: (source.size.width * fit * scale).rounded(),
                            height: (source.size.height * fit * scale).rounded())
        guard pixels.width >= 1, pixels.height >= 1,
              pixels.width < CGFloat(image.width), pixels.height < CGFloat(image.height)
        else { return showSource() }
        guard pixels != previewDisplayPixels else { return }
        let opaque = image.alphaInfo == .noneSkipLast
            || image.alphaInfo == .noneSkipFirst
            || image.alphaInfo == .none
        let bitmapInfo = (opaque ? CGImageAlphaInfo.noneSkipLast : CGImageAlphaInfo.premultipliedLast).rawValue
        guard let context = CGContext(data: nil, width: Int(pixels.width), height: Int(pixels.height),
                                      bitsPerComponent: 8, bytesPerRow: 0,
                                      space: image.colorSpace ?? CGColorSpace(name: CGColorSpace.sRGB)!,
                                      bitmapInfo: bitmapInfo)
        else { return showSource() }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(origin: .zero, size: pixels))
        guard let scaled = context.makeImage() else { return showSource() }
        preview.image = NSImage(cgImage: scaled, size: source.size)
        previewDisplayPixels = pixels
    }

    private func refreshPreviewLayout(resetScroll: Bool) {
        let viewport = previewScroll.contentSize
        guard viewport.width > 0, viewport.height > 0 else { return }
        let sourceSize = previewSource?.size ?? .zero
        let zoom = previewZoom ?? 1
        let imageSize = NSSize(width: sourceSize.width * zoom, height: sourceSize.height * zoom)
        let zoomed = previewZoom != nil && imageSize.width > 0 && imageSize.height > 0
        let margin: CGFloat = zoomed && cropAdjustmentActive ? 12 : 0
        let canvasSize = zoomed
            ? NSSize(width: max(viewport.width, imageSize.width + margin * 2),
                     height: max(viewport.height, imageSize.height + margin * 2))
            : viewport
        previewCanvas.frame = NSRect(origin: .zero, size: canvasSize)
        let imageRect: NSRect
        if zoomed {
            imageRect = NSRect(x: (canvasSize.width - imageSize.width) / 2,
                               y: (canvasSize.height - imageSize.height) / 2,
                               width: imageSize.width, height: imageSize.height)
        } else {
            imageRect = previewCanvas.bounds.insetBy(dx: 12, dy: 12)
        }
        preview.frame = imageRect
        compareView.frame = previewCanvas.bounds
        compareView.mediaRect = imageRect
        cropOverlay.frame = previewCanvas.bounds
        cropOverlay.presentedImageRect = zoomed ? imageRect : nil
        previewScroll.hasHorizontalScroller = zoomed && canvasSize.width > viewport.width
        previewScroll.hasVerticalScroller = zoomed && canvasSize.height > viewport.height
        if resetScroll || !zoomed {
            previewScroll.contentView.scroll(to: .zero)
            previewScroll.reflectScrolledClipView(previewScroll.contentView)
        }
        lastPreviewImageRect = imageRect
        layoutOverlayPlay(imageRect: imageRect)
        updatePreviewDisplayImage()
    }

    private func publish(_ value: RecordingEditorPresentation, initialize: Bool = false,
                         preserveTrim: Bool = false) {
        invalidateComparison()
        let old = presentation?.snapshot
        let positionChanged = old?.artifactID != value.snapshot.artifactID
            || old?.positionMilliseconds != value.snapshot.positionMilliseconds
        if positionChanged { sourceFrameCache = nil }
        // Adjust crop shows the source frame at the accepted position; a live
        // edit that moves that position ends it, as on wgpu.
        if cropAdjustmentActive, positionChanged { finishCropAdjustment(restorePriorImage: false) }
        presentation = value
        playbackPositionMilliseconds = nil; playbackReachedEOF = false; playbackFramePresented = false
        playbackAudioEnabled = nil
        trimTimeline.setPlaybackPosition(nil)
        let acceptedImage = NSImage(cgImage: value.image,
                                    size: NSSize(width: CGFloat(value.image.width),
                                                 height: CGFloat(value.image.height)))
        // A live crop edit keeps Adjust crop on its source frame; Done shows
        // the newly accepted preview.
        if cropAdjustmentActive {
            cropAdjustmentPriorImage = acceptedImage
        } else {
            setPreviewImage(acceptedImage)
        }
        if let mimeType = value.snapshot.source["mime_type"] as? String {
            titleLabel.stringValue = RecordingEditorCopy.title(mimeType: mimeType)
        }
        let droppedWarning = RecordingEditorCopy.droppedFramesWarning(value.snapshot.droppedFrames)
        droppedFramesLabel.stringValue = droppedWarning ?? ""
        droppedFramesBand.isHidden = droppedWarning == nil
        if !preserveTrim {
            trimTimeline.setAcceptedPosition(value.snapshot.positionMilliseconds)
        }
        let start = (value.snapshot.edit["trim_start_ms"] as? NSNumber)?.uint64Value ?? 0
        let end = (value.snapshot.edit["trim_end_ms"] as? NSNumber)?.uint64Value
            ?? value.snapshot.durationMilliseconds
        if !preserveTrim {
            trimStart.stringValue = String(start)
            trimEnd.stringValue = String(end)
            trimTimeline.setValues(start: start, end: end,
                                   duration: value.snapshot.durationMilliseconds)
        }
        let audio = value.snapshot.edit["audio"] as? [String: Any] ?? [:]
        systemVolume.stringValue = volumePercent(audio["system_volume"])
        microphoneVolume.stringValue = volumePercent(audio["microphone_volume"])
        syncVolumeSlider(systemVolumeSlider, from: systemVolume)
        syncVolumeSlider(microphoneVolumeSlider, from: microphoneVolume)
        systemAudio.state = (audio["mute_system_audio"] as? Bool ?? false) ? .off : .on
        microphoneAudio.state = (audio["mute_microphone"] as? Bool ?? false) ? .off : .on
        monoOutput.state = (audio["mono_output"] as? Bool ?? false) ? .on : .off
        let acceptedExport = value.snapshot.saveExport
        if let source = sourceDimensions(value.snapshot) {
            stagedCrop = NativeRecordingCropRect(value: value.snapshot.edit["crop"],
                                                  sourceWidth: source.width,
                                                  sourceHeight: source.height)
            cropEnabled.state = stagedCrop == nil ? .off : .on
            cropLock.state = cropAspectUnlocked ? .off : .on
            if initialize {
                if let output = editOutputDimensions(value.snapshot.edit) {
                    customOutput = true
                    outputMode.selectItem(at: NativeRecordingResolutionPreset.allCases.count)
                    outputWidth.stringValue = String(output.width)
                    outputHeight.stringValue = String(output.height)
                } else {
                    customOutput = false; resolutionPreset = .original
                    outputMode.selectItem(at: Int(resolutionPreset.rawValue))
                }
            } else if customOutput, acceptedExport["format"] as? String != "gif",
                      let output = editOutputDimensions(value.snapshot.edit) {
                outputWidth.stringValue = String(output.width)
                outputHeight.stringValue = String(output.height)
            }
            refreshGeometryFields(source: source, preserveCustom: customOutput)
        }
        // WebM keeps its selection over the accepted MP4 preview settings.
        if !(webmSelected && acceptedExport["format"] as? String == "mp4") {
            format.selectItem(at: acceptedExport["format"] as? String == "gif" ? 1 : 0)
        }
        let acceptedMaximum = (acceptedExport["max_size_bytes"] as? NSNumber)?.uint64Value
        maximumSizeEnabled = acceptedMaximum != nil
        if let acceptedMaximum {
            if maximumSizeUnit.bytes(maximumSizeValue.stringValue) != acceptedMaximum {
                maximumSizeValue.stringValue = maximumSizeUnit.value(acceptedMaximum)
            }
            if initialize { qualityPreference = "preserve"; preserveQuality = false }
        } else {
            let acceptedQuality = acceptedExport["quality"] as? String ?? "preserve"
            preserveQuality = acceptedQuality == "preserve"
            if !preserveQuality {
                compressQuality = acceptedQuality
                selectQualityPreset(acceptedQuality)
            }
            qualityPreference = acceptedQuality
            if initialize {
                maximumSizeUnit = .megabytes
                maximumSizeUnits.selectItem(withTitle: maximumSizeUnit.label)
                maximumSizeValue.stringValue = "10"
            }
        }
        if format.indexOfSelectedItem == 1 {
            let accepted = (acceptedExport["frames_per_second"] as? NSNumber)?.uint16Value
            // Persisted preferences allow every cadence from 8 through 30,
            // not just the preset menu entries. Keep accepted custom values
            // across preview/seek results, as when the defaults first load.
            gifFramesPerSecond = accepted.flatMap { (8...30).contains($0) ? $0 : nil } ?? 15
            let fpsTitle = "\(gifFramesPerSecond) FPS"
            if gifFrameRate.item(withTitle: fpsTitle) == nil {
                gifFrameRate.addItem(withTitle: fpsTitle)
            }
            gifFrameRate.selectItem(withTitle: fpsTitle)
            if initialize && editOutputDimensions(value.snapshot.edit) == nil {
                if gifMaximumWidthControl.item(withTitle: "Original") == nil {
                    gifMaximumWidthControl.insertItem(withTitle: "Original", at: 0)
                }
                gifMaximumWidthControl.selectItem(withTitle: "Original")
            }
        }
        // Shipping keeps the previous estimate until a newer one arrives.
        if initialize {
            savedEdit = canonicalEdit(value.snapshot.edit); savedExport = canonical(acceptedExport)
        }
        updateControls()
    }

    private var stagedEdit: [String: Any]? {
        guard let accepted = presentation?.snapshot.edit,
              let start = UInt64(trimStart.stringValue), let end = UInt64(trimEnd.stringValue),
              let duration = presentation?.snapshot.durationMilliseconds,
              let source = presentation?.snapshot,
              let sourceSize = sourceDimensions(source),
              let baseOutputSize = stagedOutputDimensions(source: sourceSize),
              start < end, end <= duration else { return nil }
        let gif = format.indexOfSelectedItem == 1
        let normalizedGifBase: NativeRecordingDimensions
        if gif {
            normalizedGifBase = NativeRecordingGeometry.constrain(
                baseOutputSize, preset: .original) ?? baseOutputSize
        } else {
            normalizedGifBase = baseOutputSize
        }
        let originalGifWidth = gifMaximumWidthControl.titleOfSelectedItem == "Original"
        let outputSize = gif
            ? (originalGifWidth ? normalizedGifBase
                : dimensionsAtMaximumWidth(normalizedGifBase, maximumWidth: gifMaximumWidth))
            : baseOutputSize
        var edit = accepted
        edit["trim_start_ms"] = start
        edit["trim_end_ms"] = end == duration ? NSNull() : end
        edit["crop"] = stagedCrop == nil ? NSNull() : stagedCrop!.dictionary
        if (gif && !originalGifWidth)
            || customOutput || resolutionPreset != .original {
            edit["output_width"] = outputSize.width
            edit["output_height"] = outputSize.height
        } else {
            edit["output_width"] = NSNull()
            edit["output_height"] = NSNull()
        }
        var audio = accepted["audio"] as? [String: Any] ?? [:]
        if presentation?.snapshot.hasSystemAudio == true {
            guard let volume = volume(systemVolume) else { return nil }
            audio["system_volume"] = volume
            audio["mute_system_audio"] = systemAudio.state != .on
        }
        if presentation?.snapshot.hasMicrophoneAudio == true {
            guard let volume = volume(microphoneVolume) else { return nil }
            audio["microphone_volume"] = volume
            audio["mute_microphone"] = microphoneAudio.state != .on
        }
        audio["mono_output"] = monoOutput.state == .on
        audio["source_has_system_audio"] = presentation?.snapshot.hasSystemAudio == true
        audio["source_has_microphone_audio"] = presentation?.snapshot.hasMicrophoneAudio == true
        edit["audio"] = audio
        return edit
    }

    private var stagedExport: [String: Any]? {
        guard presentation != nil else { return nil }
        var value = presentation!.snapshot.saveExport
        let gif = format.indexOfSelectedItem == 1
        value["format"] = gif ? "gif" : "mp4"
        value["quality"] = maximumSizeEnabled || preserveQuality ? "preserve" : selectedQualityPreset
        value["max_size_bytes"] = maximumSizeEnabled
            ? NSNumber(value: maximumSizeBytes ?? 0) : NSNull()
        let accepted = presentation?.snapshot.saveExport
        let acceptedGif = accepted?["format"] as? String == "gif"
        value["frames_per_second"] = gif && (!acceptedGif
            || accepted?["frames_per_second"] is NSNumber
            || gifFramesPerSecond != 15) ? NSNumber(value: gifFramesPerSecond) : NSNull()
        value["gif_max_colors"] = gif && (!acceptedGif
            || accepted?["gif_max_colors"] is NSNumber
            || gifMaxColors != 256) ? NSNumber(value: gifMaxColors) : NSNull()
        return value
    }

    private var gifMaxColors: Int {
        switch qualityPreference {
        case "tiny": 64
        case "small": 96
        case "standard": 128
        default: 256
        }
    }

    private var stagedDiffers: Bool {
        guard let snapshot = presentation?.snapshot else { return false }
        return hasPendingCropInput
            || canonicalEdit(stagedEdit) != canonicalEdit(snapshot.edit)
            || canonical(stagedExport) != canonical(snapshot.saveExport)
    }

    /// Staged values as one comparable identity.
    private var stagedKey: String? {
        guard let edit = canonicalEdit(stagedEdit), let export = canonical(stagedExport) else {
            return nil
        }
        return edit.base64EncodedString() + "|" + export.base64EncodedString()
    }

    /// The accepted edit and export, which a background estimate describes.
    private var acceptedKey: String? {
        guard let snapshot = presentation?.snapshot,
              let edit = canonicalEdit(snapshot.edit),
              let export = canonical(snapshot.saveExport) else { return nil }
        return edit.base64EncodedString() + "|" + export.base64EncodedString()
    }

    /// Staged edits could decode now (shipping has no Apply edits button).
    var canApplyEdits: Bool {
        presentation != nil && !operationBlocking && !pickerOpen && !requiresReopen
            && playbackState == .idle && pendingCropInputValid && stagedEdit != nil
            && stagedExport != nil && (!maximumSizeEnabled || maximumSizeBytes != nil)
            && stagedDiffers
    }

    /// Decode the staged edits now, superseding a background estimate. The
    /// live timer calls this once edits settle; tests call it directly.
    func applyPendingEdits() {
        guard canApplyEdits else { return }
        applyWork?.cancel(); applyWork = nil; applyWorkKey = nil
        if estimating {
            supersedeEstimate { [weak self] in self?.applyPendingEdits() }
            return
        }
        applyEdits()
    }

    private func applyEdits() {
        invalidateComparison()
        guard commitPendingCropInput() else {
            showError("Enter valid trim, crop, audio, and output values."); return
        }
        // An explicit flush while typing commits the field editor first; the
        // live timer only runs once editing has ended, so it keeps focus.
        if editingText { window.makeFirstResponder(nil); editingText = false }
        guard !busy, let edit = stagedEdit, let export = stagedExport else {
            showError("Enter valid trim, crop, audio, and output values."); return
        }
        let key = stagedKey
        // Adjust crop stays open over its source frame while edits apply.
        if !cropAdjustmentActive { restoreAcceptedPresentation() }
        request(["operation": "update_preview", "edit": edit, "export": export],
                settled: { [weak self] succeeded in
                    // A failure, or a result the session normalises
                    // differently, is not retried until the user edits again.
                    guard let self, !succeeded || (self.stagedDiffers && self.stagedKey == key)
                    else { return }
                    self.applyFailedKey = key
                })
    }

    /// Shipping applies every edit at once. Natively the edited preview
    /// decodes once staged values settle: not mid-drag, mid-typing, or while
    /// the worker or playback owns media. Their completion schedules again.
    private func scheduleLiveApply() {
        guard presentation != nil, stagedDiffers, !editingText, !requiresReopen,
              let key = stagedKey, key != applyFailedKey,
              !maximumSizeEnabled || maximumSizeBytes != nil else {
            applyWork?.cancel(); applyWork = nil; applyWorkKey = nil
            return
        }
        // Newer edits supersede a background estimate right away.
        if estimating { estimateCancel?.cancel() }
        guard applyWorkKey != key || applyWork == nil else { return }
        applyWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.applyWork = nil; self.applyWorkKey = nil
            if NSEvent.pressedMouseButtons != 0 {
                self.scheduleLiveApply(); return
            }
            if self.busy || self.pickerOpen || self.playbackState != .idle { return }
            self.applyPendingEdits()
        }
        applyWork = work; applyWorkKey = key
        DispatchQueue.main.asyncAfter(
            deadline: .now() + .milliseconds(RecordingEditorCopy.liveTiming.applyDelayMilliseconds),
            execute: work)
    }

    /// A worker operation owns the session. A background estimate does not,
    /// unless an operation is already waiting for it to stop.
    private var operationBlocking: Bool {
        busy && (!estimating || !afterEstimate.isEmpty)
    }

    /// A long operation that leaves staged edits alone: thumbnails, the
    /// comparison, the crop source frame, or Save as a new copy (which saves
    /// the accepted edit). Editing stays live, as in shipping, and staged
    /// edits apply once the worker is free (`scheduleLiveApply`). A
    /// replacement rebases the session and would discard them, so it holds
    /// edits like a preview update past its grace.
    private var stagingOpenDuringOperation: Bool { activeCancel != nil && !replacing }

    /// Save or Replace is running: shipping greys only the export row.
    private var exporting: Bool {
        activeCancel != nil && activeCancel !== thumbnailCancel
            && activeCancel !== sourceFrameCancel && activeCancel !== comparisonCancel
    }

    /// Loop and the preview speaker only change local playback settings.
    private var localPreviewToggles: Bool {
        (!operationBlocking || requestGrace || stagingOpenDuringOperation) && !requiresReopen
            && playbackState != .pausing
    }

    private func resetLiveWork() {
        applyWork?.cancel(); applyWork = nil; applyWorkKey = nil; applyFailedKey = nil
        estimateWork?.cancel(); estimateWork = nil; estimateWorkKey = nil
        estimateAttempt = nil; estimateCancel = nil; afterEstimate.removeAll()
        cancelZoomedThumbnails()
        seekingPosition = nil; pendingSeek = nil; deferredSeek = nil
        trimPreviewRequest = nil; pendingTrimPreview = nil
        resumeAfterSeek = false
        editingText = false; savedFingerprint = nil
    }

    /// Apply the staged range and its edge frame atomically, after stopping
    /// the old playback decoder. Retain only the latest held trim intent.
    private func previewTrim(to position: UInt64) {
        guard !pickerOpen, !requiresReopen,
              !busy || estimating || trimPreviewRequest != nil || pendingTrimPreview != nil,
              let duration = presentation?.snapshot.durationMilliseconds, duration > 0,
              let edit = stagedEdit, let export = stagedExport,
              !maximumSizeEnabled || maximumSizeBytes != nil else { return }
        let playing = playbackState == .playing || resumeAfterSeek
        let atEnd = position == trimTimeline.endMilliseconds
        let resume = playing && (!atEnd || playbackLoopEnabled)
        // The export end is exclusive. Accept the last position inside the
        // staged trim so comparison uses that same preview, not a hidden seek.
        // General source scrubbing uses its separate seek path.
        let position = min(playing && atEnd && playbackLoopEnabled
            ? trimTimeline.startMilliseconds : min(position, trimTimeline.endMilliseconds - 1),
            duration - 1)
        let object: [String: Any] = ["operation": "update_preview_at", "edit": edit,
                                     "export": export, "position_ms": position]
        applyWork?.cancel(); applyWork = nil; applyWorkKey = nil; applyFailedKey = nil
        invalidateComparison()
        trimTimeline.setAcceptedPosition(position)
        if playbackState != .idle {
            pendingTrimPreview = object
            if playbackState == .playing {
                pausePlayback(resumingAfterSeek: resume) { [weak self] in
                    guard let self, let latest = self.pendingTrimPreview else { return }
                    self.pendingTrimPreview = nil
                    self.performTrimPreview(latest)
                }
            } else { resumeAfterSeek = resume; updateControls() }
            return
        }
        if playing { resumeAfterSeek = resume }
        if trimPreviewRequest != nil || pendingTrimPreview != nil {
            pendingTrimPreview = canonical(object) == canonical(trimPreviewRequest) ? nil : object
            return
        }
        if estimating {
            pendingTrimPreview = object
            supersedeEstimate { [weak self] in
                guard let self, let next = self.pendingTrimPreview else { return }
                self.pendingTrimPreview = nil
                self.performTrimPreview(next)
            }
            return
        }
        performTrimPreview(object)
    }

    private func performTrimPreview(_ object: [String: Any]) {
        trimPreviewRequest = object
        request(object, preserveTrim: true,
                settled: { [weak self] success in
            guard let self else { return }
            self.trimPreviewRequest = nil
            let next = self.pendingTrimPreview
            self.pendingTrimPreview = nil
            if success, let next {
                self.performTrimPreview(next)
            } else if !success {
                self.resumeAfterSeek = false
                self.trimTimeline.endDrag()
                self.applyFailedKey = self.stagedKey
                self.restoreAcceptedPresentation()
                self.trimTimeline.setAcceptedPosition(self.presentation?.snapshot.positionMilliseconds)
            } else if self.resumeAfterSeek {
                self.resumeAfterSeek = false
                self.startPlayback(preservingTrim: true)
            }
        })
    }

    /// Decodes the accepted preview at `position`, from a timeline click or
    /// drag (shipping scrubs its video from the track).
    private func seek(to position: UInt64, resumePlaying: Bool = true) {
        invalidateComparison()
        zoomStripCancel?.cancel()
        if playbackState != .idle {
            guard !stagedDiffers, playbackState == .playing || resumeAfterSeek || pendingSeek != nil else { return }
            pendingSeek = position
            trimTimeline.setAcceptedPosition(position)
            if playbackState == .playing {
                pausePlayback(resumingAfterSeek: resumePlaying, preservingPendingSeek: true) { [weak self] in
                    guard let self, let latest = self.pendingSeek else { return }
                    self.pendingSeek = nil
                    self.seek(to: latest, resumePlaying: self.resumeAfterSeek)
                }
            } else if !resumePlaying {
                resumeAfterSeek = false
            }
            return
        }
        if let seekingPosition {
            pendingSeek = position == seekingPosition ? nil : position
            trimTimeline.setAcceptedPosition(position)
            return
        }
        if estimating, !stagedDiffers {
            let alreadyWaiting = pendingSeek != nil
            pendingSeek = position
            trimTimeline.setAcceptedPosition(position)
            if !alreadyWaiting {
                supersedeEstimate { [weak self] in
                    guard let self, let latest = self.pendingSeek else { return }
                    self.pendingSeek = nil
                    self.seek(to: latest)
                }
            }
            return
        }
        if busy, !stagedDiffers {
            // Another operation owns the worker (an edit's preview,
            // thumbnails, the comparison or an export): the latest position
            // decodes once it is free (`updateControls`).
            deferredSeek = position
            trimTimeline.setAcceptedPosition(position)
            return
        }
        guard !busy, !stagedDiffers else {
            trimTimeline.setAcceptedPosition(presentation?.snapshot.positionMilliseconds)
            if stagedDiffers { showError("Wait for the edited preview before seeking.") }
            return
        }
        let finishCropOnSuccess = cropAdjustmentActive
        if !finishCropOnSuccess { restoreAcceptedPresentation() }
        guard position != presentation?.snapshot.positionMilliseconds || finishCropOnSuccess else {
            updateControls()
            if resumeAfterSeek { resumeAfterSeek = false; startPlayback() }
            return
        }
        seekingPosition = position
        trimTimeline.setAcceptedPosition(position)
        request(["operation": "seek", "position_ms": position],
                finishCropOnSuccess: finishCropOnSuccess, settled: { [weak self] success in
                    guard let self else { return }
                    self.seekingPosition = nil
                    let next = self.pendingSeek
                    self.pendingSeek = nil
                    if success, let next {
                        self.seek(to: next)
                    } else if !success {
                        self.resumeAfterSeek = false
                        self.trimTimeline.endDrag()
                        self.trimTimeline.setAcceptedPosition(self.presentation?.snapshot.positionMilliseconds)
                    } else if self.resumeAfterSeek {
                        self.resumeAfterSeek = false
                        self.startPlayback()
                    }
                })
    }

    private func request(_ object: [String: Any],
                         finishCropOnSuccess: Bool = false, preserveTrim: Bool = false,
                         settled: ((Bool) -> Void)? = nil) {
        guard !busy else { return }
        let current = generation; busy = true
        requestGrace = true
        let grace = DispatchWorkItem { [weak self] in
            guard let self, self.busy, self.generation == current else { return }
            self.requestGrace = false; self.requestGraceWork = nil; self.updateControls()
        }
        requestGraceWork = grace
        DispatchQueue.main.asyncAfter(deadline: .now() + ScreenshotEditorController.busyControlsDelay,
                                      execute: grace)
        updateControls()
        worker.request(object) { [weak self] result in
            guard let self, self.generation == current else { return }
            self.busy = false
            switch result {
            case .success(let value):
                if finishCropOnSuccess { self.finishCropAdjustment(restorePriorImage: false) }
                self.applyFailedKey = nil
                self.publish(value, preserveTrim: preserveTrim
                    && (self.trimTimeline.trimming || self.pendingTrimPreview != nil))
                self.clearError()
                settled?(true)
            case .failure(let error):
                settled?(false)
                if !preserveTrim {
                    self.trimTimeline.setAcceptedPosition(self.presentation?.snapshot.positionMilliseconds)
                }
                self.showError("Recording preview failed: \(error.localizedDescription)")
            }
            self.updateControls()
        }
    }

    /// Shipping `recordingEditorKeyCommand`: ⌘S saves anywhere; Space, I/O,
    /// Home/End, ←/→ (Shift: 1 s), ,/. (frame step), +/-/0 (timeline zoom),
    /// and [/] (preview speed) apply unless a field, menu, slider, handle or
    /// other button keeps its own keys. Play and Save go through their buttons,
    /// so a key never does what its button refuses.
    func handleEditorKey(_ event: NSEvent) -> Bool {
        guard event.type == .keyDown, presentation != nil, window.attachedSheet == nil else { return false }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        let key = event.charactersIgnoringModifiers?.lowercased() ?? ""
        let responder = window.firstResponder
        if flags.contains(.command) || flags.contains(.control) {
            if key == "s", !flags.contains(.option), !flags.contains(.shift) {
                if !event.isARepeat, saveButton?.isEnabled == true { saveButton?.performClick(nil) }
                return true
            }
            guard !flags.contains(.option), !(responder is NSText) else { return false }
            if key == "+" || key == "=" {
                zoomTimeline(factor: NativeRecordingTimelineViewport.buttonZoomFactor)
                return true
            }
            if key == "-" || key == "_" {
                zoomTimeline(factor: 1.0 / NativeRecordingTimelineViewport.buttonZoomFactor)
                return true
            }
            if key == "0", !flags.contains(.shift) {
                resetTimelineZoom()
                return true
            }
            return false
        }
        let ownsKeys = responder is NSText
            || (responder is NSControl && responder !== playbackButton)
            || responder is RecordingTrimHandle || responder is RecordingCropHandle
            || responder is RecordingCropOverlay || responder is CompressionCompareView
        guard !ownsKeys, !flags.contains(.option) else { return false }
        let playhead = trimTimeline.playheadMilliseconds ?? 0
        let duration = trimTimeline.durationMilliseconds
        switch event.keyCode {
        case 49:
            if !event.isARepeat, let button = playbackButton, button.isEnabled, !button.isHidden {
                button.performClick(nil)
            }
        case 115, 119:
            guard trimTimeline.seekEnabled, duration > 0 else { return true }
            let endIncluded = trimTimeline.endMilliseconds > 0 ? trimTimeline.endMilliseconds - 1 : 0
            let edge = event.keyCode == 115 ? trimTimeline.startMilliseconds : max(trimTimeline.startMilliseconds, endIncluded)
            let target = min(edge, duration - 1)
            trimTimeline.ensurePlayheadVisible(target)
            seek(to: target)
        case 123, 124:
            guard trimTimeline.seekEnabled, duration > 0 else { return true }
            let step: UInt64 = flags.contains(.shift) ? 1_000
                : NativeRecordingTimeline.frameStepMilliseconds(
                    sourceFramesPerSecond: presentation?.snapshot.sourceFramesPerSecond)
            let next = event.keyCode == 123 ? (playhead > step ? playhead - step : 0)
                : min(duration - 1, playhead + step)
            trimTimeline.ensurePlayheadVisible(next)
            seek(to: next, resumePlaying: false)
        default:
            switch key {
            case "i", "o":
                trimTimeline.stageAtPlayhead(edge: key == "i" ? .start : .end)
            case ",":
                stepFrame(direction: -1)
            case ".":
                stepFrame(direction: 1)
            case "+", "=":
                zoomTimeline(factor: NativeRecordingTimelineViewport.buttonZoomFactor)
            case "-", "_":
                zoomTimeline(factor: 1.0 / NativeRecordingTimelineViewport.buttonZoomFactor)
            case "0":
                resetTimelineZoom()
            case "[":
                stepPlaybackSpeed(delta: -1)
            case "]":
                stepPlaybackSpeed(delta: 1)
            default:
                return false
            }
        }
        return true
    }

    @objc private func previewClicked() {
        guard !cropAdjustmentActive, compareView.isHidden, let button = playbackButton,
              button.isEnabled, !button.isHidden else { return }
        button.performClick(nil)
    }

    @objc func mouseEntered(with event: NSEvent) { previewHovered = true; updatePlaybackButtonFade() }
    @objc func mouseExited(with event: NSEvent) { previewHovered = false; updatePlaybackButtonFade() }

    /// `.recording-preview-overlay-play.playing { opacity: 0 }`, shown again on
    /// media hover, over `var(--dur-2) var(--ease-standard)`. A seek that will
    /// resume playback (each step of a scrub or trim drag while playing)
    /// still shows Pause, so it stays faded rather than flashing in and out.
    private func updatePlaybackButtonFade() {
        guard let button = playbackButton else { return }
        let playing = playbackState == .playing || resumeAfterSeek
        let target: CGFloat = playing && !previewHovered ? 0 : 1
        guard button.alphaValue != target else { return }
        let points = tokens.easing("ease-standard").map { Float($0) }
        NSAnimationContext.runAnimationGroup { context in
            context.duration = NativeMotion.reduceMotion ? 0 : Double(tokens.number("dur-2")) / 1000
            context.timingFunction = CAMediaTimingFunction(controlPoints: points[0], points[1], points[2], points[3])
            button.animator().alphaValue = target
        }
    }

    private func togglePlayback() {
        if resumeAfterSeek { pausePlayback(); updateControls(); return }
        switch playbackState {
        case .idle:
            if estimating {
                supersedeEstimate { [weak self] in self?.startPlayback() }
                return
            }
            startPlayback()
        case .playing: pausePlayback()
        case .pausing: break
        }
    }

    @objc private func playbackLoopChanged() {
        guard presentation != nil, localPreviewToggles, !pickerOpen else {
            playbackLoop.state = playbackLoopEnabled ? .on : .off
            return
        }
        playbackLoopEnabled = playbackLoop.state == .on
        playbackLoopControl?.isEnabled = playbackLoopEnabled
        updateControls()
    }

    /// The speaker mutes or unmutes preview playback, never the export. The
    /// audio stream opens with playback, so a change while playing resumes
    /// from the same frame with the new setting.
    private func togglePlaybackSound() {
        guard presentation != nil, localPreviewToggles, !pickerOpen else { return }
        playbackSoundEnabled.toggle()
        playbackAudioEnabled = nil
        if playbackState == .playing {
            pausePlayback { [weak self] in self?.startPlayback(preservingTrim: true) }
        }
        updateControls()
    }

    /// Preview-only playback rate (5%–200%), never alters the exported file.
    /// A pointer drag updates the rate live and restarts playback once, on release.
    @objc private func playbackSpeedChanged() {
        guard presentation != nil, localPreviewToggles, !pickerOpen else {
            playbackSpeed.doubleValue = playbackSpeedPercent
            return
        }
        let releasing = !playbackSpeed.isPointerTracking || NSApp.currentEvent?.type == .leftMouseUp
        setPlaybackSpeed(playbackSpeed.doubleValue, restart: releasing)
    }

    private func stepPlaybackSpeed(delta: Int) {
        guard presentation != nil, localPreviewToggles, !pickerOpen else { return }
        let speeds = RecordingEditorCopy.playbackSpeeds
        setPlaybackSpeed(playbackSpeedPercent + Double(delta) * speeds.stepPercent, restart: true)
    }

    private func setPlaybackSpeed(_ percent: Double, restart: Bool) {
        let next = RecordingEditorCopy.playbackSpeeds.snapped(percent)
        playbackSpeed.doubleValue = next
        let changed = next != playbackSpeedPercent
        playbackSpeedPercent = next
        if changed { updateControls() }
        // The running session keeps the rate it started with until restarted.
        if restart, playbackState == .playing, playbackSessionRate != playbackRate {
            pausePlayback { [weak self] in self?.startPlayback(preservingTrim: true) }
        }
    }

    private func stepFrame(direction: Int) {
        guard trimTimeline.seekEnabled, let snapshot = presentation?.snapshot,
              snapshot.durationMilliseconds > 0 else { return }
        let playhead = trimTimeline.playheadMilliseconds ?? snapshot.positionMilliseconds
        let step = NativeRecordingTimeline.frameStepMilliseconds(
            sourceFramesPerSecond: snapshot.sourceFramesPerSecond)
        let next: UInt64
        if direction < 0 {
            next = playhead > step ? playhead - step : 0
        } else {
            next = min(snapshot.durationMilliseconds - 1,
                       playhead.addingReportingOverflow(step).overflow
                           ? snapshot.durationMilliseconds - 1 : playhead + step)
        }
        trimTimeline.ensurePlayheadVisible(next)
        seek(to: next, resumePlaying: false)
    }

    private func zoomTimeline(factor: Double) {
        guard presentation != nil, !pickerOpen, !requiresReopen else { return }
        trimTimeline.zoomBy(factor)
    }

    private func resetTimelineZoom() {
        guard presentation != nil, !pickerOpen, !requiresReopen else { return }
        trimTimeline.resetViewport()
    }

    private func cancelZoomedThumbnails() {
        zoomStripWork?.cancel(); zoomStripWork = nil
        zoomStripCancel?.cancel(); zoomStripCancel = nil
        lastRequestedZoomRange = nil
    }

    private func scheduleZoomedThumbnails() {
        zoomStripWork?.cancel(); zoomStripWork = nil
        guard trimTimeline.viewport.isZoomed else {
            zoomStripCancel?.cancel(); zoomStripCancel = nil
            lastRequestedZoomRange = nil
            return
        }
        let current = generation
        let work = DispatchWorkItem { [weak self] in
            guard let self, self.generation == current else { return }
            self.zoomStripWork = nil
            guard self.presentation != nil, self.trimTimeline.viewport.isZoomed,
                  !self.busy, self.playbackState == .idle, !self.estimating, !self.pickerOpen else { return }
            let viewport = self.trimTimeline.viewport
            let start = UInt64(max(0, viewport.startMilliseconds.rounded()))
            let span = max(1, UInt64(viewport.spanMilliseconds.rounded()))
            if let last = self.lastRequestedZoomRange, last == (start, span) { return }
            guard let cancel = NativeRecordingEditorCancel() else { return }
            self.zoomStripCancel?.cancel()
            self.zoomStripCancel = cancel
            self.lastRequestedZoomRange = (start, span)
            self.worker.thumbnailsRange(startMilliseconds: start, spanMilliseconds: span,
                                        cancel: cancel) { [weak self] result in
                guard let self, self.generation == current,
                      self.zoomStripCancel === cancel else { return }
                self.zoomStripCancel = nil
                guard !cancel.isCancelled, self.trimTimeline.viewport.isZoomed else { return }
                if case .success(let strip) = result {
                    self.trimTimeline.showZoomedThumbnails(strip)
                }
            }
        }
        zoomStripWork = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.15, execute: work)
    }

    private func startPlayback(preservingTrim: Bool = false) {
        invalidateComparison()
        zoomStripWork?.cancel(); zoomStripWork = nil
        zoomStripCancel?.cancel(); zoomStripCancel = nil
        guard !busy, !pickerOpen, playbackState == .idle,
              pendingCropInputValid, stagedEdit != nil, stagedExport != nil,
              !stagedDiffers, let snapshot = presentation?.snapshot,
              let cancel = NativeRecordingEditorCancel() else { return }
        if !preservingTrim { window.makeFirstResponder(nil) }
        guard !stagedDiffers else { return }
        let trimStart = (snapshot.edit["trim_start_ms"] as? NSNumber)?.uint64Value ?? 0
        let position = playbackReachedEOF ? trimStart
            : playbackPositionMilliseconds ?? snapshot.positionMilliseconds
        let loop = RecordingPlaybackLoopControl(enabled: playbackLoopEnabled)
        let soundEnabled = playbackSoundEnabled
        let rate = playbackRate
        playbackSessionRate = rate
        let current = generation
        playbackState = .playing; playbackCancel = cancel; playbackLoopControl = loop
        playbackReachedEOF = false; playbackAudioEnabled = nil
        updateControls()
        worker.playback(positionMilliseconds: position, loopStartMilliseconds: trimStart,
            soundEnabled: soundEnabled, playbackRate: rate, loop: loop, cancel: cancel,
            started: { [weak self] metadata in
                guard let self, self.generation == current,
                      self.playbackCancel === cancel,
                      self.playbackState == .playing,
                      !cancel.isCancelled else { return }
                self.playbackAudioEnabled = metadata.audioEnabled
                self.updateControls()
            }, frame: { [weak self] value in
                guard let self, self.generation == current,
                      self.playbackCancel === cancel,
                      self.playbackState == .playing, !cancel.isCancelled else { return }
                self.playbackPositionMilliseconds = value.positionMilliseconds
                self.playbackFramePresented = true
                self.setPreviewImage(NSImage(cgImage: value.image,
                    size: NSSize(width: CGFloat(value.image.width), height: CGFloat(value.image.height))))
                self.updatePlaybackPosition(value.positionMilliseconds)
            }, completion: { [weak self] result in
                guard let self, self.generation == current,
                      self.playbackCancel === cancel else { return }
                self.playbackCancel = nil; self.playbackLoopControl = nil
                self.playbackState = .idle
                self.updatePreviewDisplayImage()
                switch result {
                case .success(.eof), .success(.empty):
                    self.playbackReachedEOF = true
                case .success(.cancelled):
                    self.playbackReachedEOF = false
                case .failure(let error):
                    if self.pendingTrimPreview != nil {
                        self.applyFailedKey = self.stagedKey
                        self.pendingTrimPreview = nil
                    }
                    self.resumeAfterSeek = false; self.pendingSeek = nil
                    self.trimTimeline.endDrag()
                    self.restoreAcceptedPresentation()
                    self.playbackAudioEnabled = nil
                    let mode = soundEnabled ? "Sound playback" : "Silent playback"
                    self.showError("\(mode) failed: \(error.localizedDescription). The accepted preview was restored.")
                }
                self.updateControls()
                if self.trimTimeline.viewport.isZoomed { self.scheduleZoomedThumbnails() }
                let actions = self.playbackStopActions
                self.playbackStopActions.removeAll()
                actions.forEach { $0() }
            })
    }

    private func pausePlayback(resumingAfterSeek: Bool = false,
                               preservingPendingSeek: Bool = false,
                               after action: (() -> Void)? = nil) {
        resumeAfterSeek = resumingAfterSeek
        if !resumingAfterSeek, !preservingPendingSeek, playbackState != .idle { pendingSeek = nil }
        if let action { playbackStopActions.append(action) }
        guard playbackState != .idle else {
            let actions = playbackStopActions; playbackStopActions.removeAll()
            actions.forEach { $0() }
            return
        }
        guard playbackState == .playing else { return }
        playbackState = .pausing
        playbackCancel?.cancel()
        updateControls()
    }

    private func updatePlaybackPosition(_ milliseconds: UInt64) {
        guard presentation != nil else { return }
        trimTimeline.setPlaybackPosition(milliseconds)
        trimTimeline.followPlayhead(milliseconds)
    }

    private func restoreAcceptedPresentation() {
        guard let presentation else { return }
        let restoreFrame = playbackFramePresented
        playbackPositionMilliseconds = nil; playbackReachedEOF = false; playbackFramePresented = false
        trimTimeline.setPlaybackPosition(nil)
        // The playhead returns to the accepted frame shown again below.
        trimTimeline.setAcceptedPosition(presentation.snapshot.positionMilliseconds)
        if restoreFrame {
            setPreviewImage(NSImage(cgImage: presentation.image,
                                    size: NSSize(width: CGFloat(presentation.image.width),
                                                 height: CGFloat(presentation.image.height))))
        }
        refreshCaption()
    }

    /// Shipping estimates the accepted settings on its own: not Maximum
    /// (which shows its cap), WebM or staged edits.
    var canEstimate: Bool {
        presentation != nil && !busy && !pickerOpen && !requiresReopen
            && playbackState == .idle && !trimTimeline.trimming
            && !stagedDiffers && !maximumSizeEnabled && !webmSelected
            && (presentation?.snapshot.saveExport["max_size_bytes"] as? NSNumber) == nil
    }

    /// Estimate the accepted settings now; the debounce calls this, and so do tests.
    func estimateSizeNow() {
        guard canEstimate else { return }
        estimateWork?.cancel(); estimateWork = nil; estimateWorkKey = nil
        estimateAttempt = acceptedKey
        estimateSize()
    }

    /// Shipping's background estimate, 600 ms after the accepted settings
    /// settle, once per identity.
    private func scheduleEstimate() {
        guard presentation != nil, !estimating, !requiresReopen, !stagedDiffers,
              !trimTimeline.trimming, !maximumSizeEnabled, !webmSelected,
              (presentation?.snapshot.saveExport["max_size_bytes"] as? NSNumber) == nil,
              let key = acceptedKey, key != estimateAttempt else {
            if !estimating { estimateWork?.cancel(); estimateWork = nil; estimateWorkKey = nil }
            return
        }
        guard estimateWorkKey != key || estimateWork == nil else { return }
        estimateWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.estimateWork = nil; self.estimateWorkKey = nil
            // The worker's completion updates controls and schedules again.
            guard self.canEstimate, self.acceptedKey == key else { return }
            self.estimateSizeNow()
        }
        estimateWork = work; estimateWorkKey = key
        DispatchQueue.main.asyncAfter(
            deadline: .now() + .milliseconds(RecordingEditorCopy.liveTiming.estimateDebounceMilliseconds),
            execute: work)
    }

    /// Stop a background estimate that an operation supersedes, then run it.
    private func supersedeEstimate(then action: @escaping () -> Void) {
        afterEstimate.append(action)
        estimateCancel?.cancel()
        updateControls()
    }

    private func estimateSize() {
        guard canEstimate, let cancel = NativeRecordingEditorCancel() else { return }
        let current = generation; busy = true; estimateCancel = cancel
        estimating = true
        updateControls()
        worker.estimate(cancel: cancel) { [weak self] result in
            guard let self, self.generation == current, self.estimateCancel === cancel else { return }
            self.busy = false; self.estimateCancel = nil; self.estimating = false
            if cancel.isCancelled {
                // Newer settings estimate again once they settle; the previous
                // value stays visible meanwhile, as in shipping.
                self.estimateAttempt = nil
            } else if case .success(let value) = result {
                self.estimate = value
            } else {
                // Shipping shows "—" for a failed estimate, not an error.
                self.estimate = nil
            }
            let actions = self.afterEstimate
            self.afterEstimate.removeAll()
            self.updateControls()
            actions.forEach { $0() }
        }
    }

    private func invalidateComparison() {
        comparisonCancel?.cancel()
        comparisonWork?.cancel(); comparisonWork = nil; comparisonWorkKey = nil
        let wasShowing = comparison != nil
        // A shown sample dropped by staging or playback may encode again for
        // the same accepted identity; a failure or cancellation does not loop.
        if wasShowing { comparisonAttempt = nil }
        comparison = nil
        comparisonFailure = nil
        publishComparison()
        // Only a shown comparison changes the caption; skipping relayout
        // otherwise keeps in-progress trim and crop drags intact.
        if wasShowing { layoutComparisonViewport() }
    }

    private func layoutComparisonViewport() {
        guard root.bounds.width > 0 else { return }
        layout()
    }

    /// The accepted identity a sample encodes: revision, position and export.
    private var comparisonKey: String? {
        guard let snapshot = presentation?.snapshot else { return nil }
        let export = canonical(snapshot.export).map { String(decoding: $0, as: UTF8.self) } ?? ""
        return "\(snapshot.revision)/\(snapshot.positionMilliseconds)/\(export)"
    }

    /// Shipping's automatic comparison: Compress or Maximum accepted, the
    /// preview paused on the accepted still, and not hidden.
    var comparisonApplies: Bool {
        guard let snapshot = presentation?.snapshot, !comparisonDismissed, !requiresReopen,
              playbackState == .idle, playbackPositionMilliseconds == nil,
              !cropAdjustmentActive, !trimTimeline.scrubbing, !trimTimeline.trimming,
              !stagedDiffers, !webmSelected else { return false }
        let compresses = (snapshot.saveExport["quality"] as? String ?? "preserve") != "preserve"
            || snapshot.saveExport["max_size_bytes"] is NSNumber
        return compresses
    }

    /// Encode a sample once the accepted still settles (shipping's 350 ms
    /// refresh), then keep it until the accepted identity changes.
    private func scheduleComparisonIfNeeded() {
        guard comparisonApplies, comparison == nil, comparisonCancel == nil,
              let key = comparisonKey, comparisonAttempt != key else {
            if !comparisonApplies { comparisonWork?.cancel(); comparisonWork = nil; comparisonWorkKey = nil }
            return
        }
        guard comparisonWorkKey != key else { return }
        comparisonWork?.cancel()
        let work = DispatchWorkItem { [weak self] in
            guard let self else { return }
            self.comparisonWork = nil; self.comparisonWorkKey = nil
            guard self.comparisonApplies, self.comparisonKey == key else { self.publishComparison(); return }
            self.encodeComparison()
        }
        comparisonWork = work; comparisonWorkKey = key
        DispatchQueue.main.asyncAfter(deadline: .now() + CompressionCompareCopy.copy.refreshDelay, execute: work)
    }

    private func dismissComparison() {
        comparisonDismissed = true
        invalidateComparison()
        updateControls(); layout()
    }

    private func showComparison() {
        comparisonDismissed = false
        comparisonAttempt = nil
        updateControls(); layout()
    }

    /// Before is the original file, After the accepted estimate or the
    /// Maximum cap (shipping's recording badges).
    private func publishComparison() {
        let applies = comparisonApplies
        compareView.isHidden = !applies || preview.image == nil
        let processing = comparisonCancel != nil || comparisonWork != nil
        compareView.afterImage = comparison?.after
        compareView.processing = processing
        compareView.failureMessage = comparisonFailure
        guard applies, let snapshot = presentation?.snapshot else { return }
        let source = (snapshot.source["size_bytes"] as? NSNumber)?.uint64Value
        let before = source.flatMap { $0 > 0 ? $0 : nil }
        let after = (snapshot.saveExport["max_size_bytes"] as? NSNumber)?.uint64Value ?? estimate?.sizeBytes
        if cachedCompareBadgesKey.map({ $0.0 == before && $0.1 == after && $0.2 == processing }) != true {
            cachedCompareBadgesKey = (before, after, processing)
            compareView.badges = CompressionCompareCopy.badges(
                before: before, after: after, processing: processing)
        }
    }

    private func encodeComparison() {
        guard !busy, !pickerOpen, playbackState == .idle, !cropAdjustmentActive,
              !stagedDiffers, pendingCropInputValid, stagedEdit != nil, stagedExport != nil,
              let snapshot = presentation?.snapshot,
              let cancel = NativeRecordingEditorCancel() else { return }
        let current = generation
        let expectedRevision = snapshot.revision
        let expectedPosition = snapshot.positionMilliseconds
        let expectedExport = canonical(snapshot.export)
        invalidateComparison()
        restoreAcceptedPresentation()
        comparisonAttempt = comparisonKey
        busy = true; activeCancel = cancel; comparisonCancel = cancel
        updateControls()
        worker.comparison(cancel: cancel) { [weak self] result in
            guard let self, self.generation == current,
                  self.comparisonCancel === cancel else { return }
            self.busy = false; self.activeCancel = nil; self.comparisonCancel = nil
            // Failures stay in the comparison frame, never the save status.
            guard !cancel.isCancelled else {
                // An edit made meanwhile cancels it to encode the new settings.
                self.comparisonFailure = self.stagedDiffers ? nil : "Comparison cancelled."
                self.updateControls(); return
            }
            guard let accepted = self.presentation?.snapshot,
                  accepted.revision == expectedRevision,
                  accepted.positionMilliseconds == expectedPosition,
                  self.canonical(accepted.export) == expectedExport,
                  !self.stagedDiffers, !self.cropAdjustmentActive,
                  self.playbackState == .idle else {
                // A newer accepted identity encodes on its own.
                self.comparisonAttempt = nil
                self.updateControls(); return
            }
            switch result {
            case .success(let value):
                guard value.revision == expectedRevision,
                      value.positionMilliseconds == expectedPosition,
                      self.canonical(value.export) == expectedExport else {
                    self.comparisonFailure = "Encoded comparison no longer matches the accepted frame."
                    break
                }
                self.comparison = value
                self.comparisonFailure = nil
                self.layoutComparisonViewport()
            case .failure(let error):
                self.comparisonFailure = error.localizedDescription
            }
            self.updateControls()
        }
    }

    private func generateThumbnails(completion: (() -> Void)? = nil) {
        if estimating {
            supersedeEstimate { [weak self] in self?.generateThumbnails(completion: completion) }
            return
        }
        guard !busy, !pickerOpen, presentation != nil,
              let cancel = NativeRecordingEditorCancel() else { completion?(); return }
        let current = generation
        busy = true; activeCancel = cancel; thumbnailCancel = cancel
        thumbnailRetryAvailable = false
        trimTimeline.showThumbnailLoading()
        status.textColor = tokens.color("text-muted")
        status.stringValue = "Loading timeline…"
        updateControls(); layout()
        worker.thumbnails(cancel: cancel) { [weak self] result in
            guard let self, self.generation == current,
                  self.thumbnailCancel === cancel else { completion?(); return }
            self.busy = false; self.activeCancel = nil; self.thumbnailCancel = nil
            switch result {
            case .success(let image):
                self.trimTimeline.showThumbnails(image)
                self.thumbnailRetryAvailable = false
                self.status.textColor = self.tokens.color("text-muted")
                self.status.stringValue = ""
            case .failure(let error):
                let cancelled = cancel.isCancelled
                self.trimTimeline.showThumbnailFailure(cancelled: cancelled)
                self.thumbnailRetryAvailable = true
                if cancelled {
                    self.status.textColor = self.tokens.color("text-muted")
                    self.status.stringValue = "Timeline loading cancelled."
                } else {
                    self.showError("Couldn’t load the timeline: \(error.localizedDescription).")
                }
            }
            self.updateControls(); self.layout()
            completion?()
        }
    }

    private func cancelActiveOperation() {
        guard let activeCancel else { return }
        activeCancel.cancel()
        if thumbnailCancel === activeCancel {
            trimTimeline.showThumbnailCancelling()
            status.textColor = tokens.color("text-muted")
            status.stringValue = "Cancelling…"
        } else if sourceFrameCancel === activeCancel {
            status.textColor = tokens.color("text-muted")
            status.stringValue = "Cancelling…"
        }
    }

    private func saveNewCopy() {
        guard !busy, !stagedDiffers, let export = presentation?.snapshot.saveExport else { return }
        if let error = RecordingEditorCopy.filenameError(filenameField.stringValue) {
            showError(error); return
        }
        if webmSelected {
            // Shipping's bundled FFmpeg has no libvpx; its WebM export fails here.
            showError(RecordingEditorCopy.liveTiming.webmExportError); return
        }
        let fingerprint = saveFingerprint
        guard !destinationDirectory.isEmpty,
              let cancel = NativeRecordingEditorCancel() else { return }
        let gif = export["format"] as? String == "gif"
        let current = generation; busy = true; activeCancel = cancel; lastSavedPath = nil
        progress.doubleValue = 0; progress.isHidden = false
        status.textColor = tokens.color("text-subtle")
        status.stringValue = RecordingEditorCopy.stage("preparing") ?? "Preparing…"; updateControls()
        worker.save(destination: destinationPath, export: export, cancel: cancel,
            progress: { [weak self] value in
                guard let self, self.generation == current else { return }
                self.progress.doubleValue = Double(value.completedPerMille)
                self.status.stringValue = value.message
            }, completion: { [weak self] result in
                guard let self, self.generation == current else { return }
                self.busy = false; self.activeCancel = nil; self.progress.isHidden = true
                switch result {
                case .success(let saved):
                    if let snapshot = self.presentation?.snapshot {
                        self.savedEdit = self.canonicalEdit(snapshot.edit)
                        self.savedExport = self.canonical(snapshot.saveExport)
                    }
                    self.savedFingerprint = fingerprint
                    switch saved {
                    case .saved(let path):
                        let size = (try? FileManager.default.attributesOfItem(atPath: path))?[.size]
                            as? NSNumber
                        self.status.textColor = self.tokens.color("positive-text")
                        self.status.stringValue = size.flatMap {
                            RecordingEditorCopy.saved(gif: gif, sizeBytes: $0.uint64Value)
                        } ?? "Saved new copy: \(path)"
                        self.status.toolTip = path
                        self.lastSavedPath = path
                        self.didSaveCopy()
                    case .savedWithoutHistory(let path, let warning):
                        self.lastSavedPath = path
                        self.showError("Saved new copy: \(path). History could not be updated: \(warning)")
                    }
                case .failure(let error): self.showError("Save failed: \(error.localizedDescription)")
                }
                self.updateControls()
            })
    }

    /// Shipping's Save with "Save as new file" off: same History identity,
    /// at the chosen filename/folder, without a confirmation.
    private func replaceOriginal() {
        guard !busy, !pickerOpen, !requiresReopen,
              playbackState == .idle, !stagedDiffers, !cropAdjustmentActive,
              let snapshot = presentation?.snapshot, eligibleOriginalPath != nil,
              let cancel = NativeRecordingEditorCancel() else { return }
        if let error = RecordingEditorCopy.filenameError(filenameField.stringValue) {
            showError(error); return
        }
        let path = destinationPath
        let current = generation, revision = snapshot.revision
        busy = true; activeCancel = cancel; replacing = true
        progress.doubleValue = 0; progress.isHidden = false
        status.textColor = tokens.color("text-muted")
        status.stringValue = "Preparing replacement…"
        updateControls()
        worker.replaceOriginal(destination: path, cancel: cancel, progress: { [weak self] value in
            guard let self, self.generation == current,
                  self.activeCancel === cancel else { return }
            self.progress.doubleValue = Double(value.completedPerMille)
            self.status.stringValue = value.message
        }, completion: { [weak self] result in
            guard let self, self.generation == current,
                  self.activeCancel === cancel else { return }
            self.busy = false; self.activeCancel = nil; self.progress.isHidden = true
            self.replacing = false
            switch result {
            case .success(let replaced):
                guard replaced.path == path,
                      replaced.presentation.snapshot.artifactID == snapshot.artifactID,
                      replaced.presentation.snapshot.revision > revision else {
                    self.markRequiresReopen("Replacement result did not match the original. Close and reopen this editor.")
                    return
                }
                self.invalidateComparison()
                self.sourceFrameCache = nil; self.sourceFrameCancel = nil
                self.cropAdjustmentPriorImage = nil; self.cropAdjustmentActive = false
                self.cropOverlay.isHidden = true; self.cropOverlay.setEditingEnabled(false)
                self.trimTimeline.clearThumbnails(); self.thumbnailRetryAvailable = false
                self.estimate = nil; self.estimateAttempt = nil; self.applyFailedKey = nil
                self.qualityPreference = "preserve"; self.preserveQuality = true
                self.compressQuality = "highest"
                self.gifFramesPerSecond = 15; self.gifMaximumWidth = 800
                self.maximumSizeEnabled = false
                self.resolutionPreset = .original; self.customOutput = false
                self.stagedCrop = nil; self.cropAspectUnlocked = false
                self.savedEdit = nil; self.savedExport = nil
                self.originalPath = replaced.path
                self.sourceDirectory = self.destinationDirectory
                self.sourceStem = self.filenameField.stringValue
                self.publish(replaced.presentation, initialize: true)
                // Shipping's save toast and Show in Folder follow the save,
                // and Save stays disabled until anything changes.
                let gif = replaced.presentation.snapshot.saveExport["format"] as? String == "gif"
                let size = (replaced.presentation.snapshot.source["size_bytes"] as? NSNumber)?
                    .uint64Value ?? 0
                let saved = RecordingEditorCopy.saved(gif: gif, sizeBytes: size)
                    ?? "Replaced original: \(path)"
                self.status.textColor = self.tokens.color("positive-text")
                self.status.stringValue = saved
                self.status.toolTip = path
                self.lastSavedPath = path
                self.savedFingerprint = self.saveFingerprint
                self.didReplaceOriginal(snapshot.artifactID)
                // Refreshed thumbnails keep shipping's save toast visible.
                self.generateThumbnails(completion: { [weak self] in
                    guard let self, self.generation == current,
                          self.status.stringValue.isEmpty else { return }
                    self.status.textColor = self.tokens.color("positive-text")
                    self.status.stringValue = saved
                })
            case .failure(let error):
                if (error as? RecordingReplaceError)?.requiresReopen == true {
                    self.markRequiresReopen("Replacement state is uncertain: \(error.localizedDescription). Close and reopen this editor.")
                    return
                }
                self.showError("Couldn’t replace original: \(error.localizedDescription)")
            }
            self.updateControls()
        })
    }

    /// Save writes a new copy: chosen, or required by the format or source.
    var savingCopy: Bool { saveAsNew || eligibleOriginalPath == nil || requiresReopen }

    /// Shipping offers WebM, which its bundled FFmpeg cannot encode: the
    /// accepted preview keeps MP4 settings and Save reports shipping's error.
    private var webmSelected: Bool { format.indexOfSelectedItem == 2 }

    /// What Save would write now, compared with the last successful save.
    private var saveFingerprint: String? {
        guard let key = acceptedKey else { return nil }
        return [key, savingCopy ? "copy" : "replace", destinationPath].joined(separator: "|")
    }

    /// Shipping disables Save after a successful save until anything changes.
    private var alreadySaved: Bool {
        savedFingerprint != nil && savedFingerprint == saveFingerprint
    }

    /// Compress or Maximum is accepted, so a hidden comparison can come back.
    private var acceptedCompresses: Bool {
        guard let export = presentation?.snapshot.saveExport else { return false }
        return (export["quality"] as? String ?? "preserve") != "preserve" || export["max_size_bytes"] is NSNumber
    }

    private var footerActions: [CaptureButton] {
        [cancelButton, saveButton, showInFolderButton, copyFileButton].compactMap { $0 }
    }

    /// Save, Cancel and Show in Folder trade places while a save runs. AppKit
    /// moves focus off a disabled Save to the next key view, which wraps to
    /// Fit; keep it on the footer action that is available instead.
    private func keepFooterFocus() {
        func usable(_ button: CaptureButton) -> Bool {
            button.isEnabled && !button.isHiddenOrHasHiddenAncestor
        }
        let actions = footerActions
        guard !actions.contains(where: { window.firstResponder === $0 && usable($0) }),
              let target = actions.first(where: usable) else { return }
        window.makeFirstResponder(target)
    }

    private func saveOrReplace() {
        if estimating {
            // Save supersedes a background estimate and runs once it stops.
            supersedeEstimate { [weak self] in self?.saveOrReplace() }
            return
        }
        if savingCopy { saveNewCopy() } else { replaceOriginal() }
    }

    /// Shipping `updateMakeCopy`: the `-edited` name follows the switch while
    /// the filename and folder are still the original's.
    @objc private func saveAsNewChanged() {
        let copy = saveAsNewSwitch.state == .on
        let edited = RecordingEditorCopy.editedStem(sourceStem)
        if copy, filenameField.stringValue == sourceStem, destinationDirectory == sourceDirectory {
            filenameField.stringValue = edited
        } else if !copy, filenameField.stringValue == edited {
            filenameField.stringValue = sourceStem
        }
        saveAsNew = copy
        // Shipping clears the saved state, toast and error with the switch.
        lastSavedPath = nil; savedFingerprint = nil
        status.stringValue = ""; status.textColor = tokens.color("text-subtle")
        updateControls()
    }

    private var eligibleOriginalPath: String? {
        guard !webmSelected, presentation != nil, let path = originalPath, !path.isEmpty else { return nil }
        // Copy/replace follows the selected format even while its initial
        // preferences are being applied. Save still waits for acceptance.
        let selectedFormat = format.indexOfSelectedItem == 1 ? "gif" : "mp4"
        guard URL(fileURLWithPath: path).pathExtension.lowercased() == selectedFormat else { return nil }
        return path
    }

    private func markRequiresReopen(_ message: String) {
        requiresReopen = true
        invalidateComparison(); sourceFrameCache = nil; sourceFrameCancel = nil
        cropAdjustmentPriorImage = nil; trimTimeline.clearThumbnails()
        presentation = nil; setPreviewImage(nil)
        showError(message); updateControls()
    }

    private func chooseDestination() {
        guard !operationBlocking else { return }
        pickerOpen = true; updateControls()
        // Shipping's "Change…" picks the folder; the filename field names the file.
        let panel = NSOpenPanel(); panel.title = "Choose save location"
        panel.canChooseDirectories = true; panel.canChooseFiles = false
        panel.canCreateDirectories = true; panel.allowsMultipleSelection = false
        panel.prompt = "Choose"
        panel.directoryURL = URL(fileURLWithPath: destinationDirectory, isDirectory: true)
        panel.beginSheetModal(for: window) { [weak self] response in
            guard let self else { return }
            self.pickerOpen = false
            if response == .OK, let url = panel.url { self.setDestinationDirectory(url.path) }
            self.updateControls(); self.layout()
        }
    }

    private func revealSavedCopy() {
        guard let lastSavedPath else { return }
        revealFiles([URL(fileURLWithPath: lastSavedPath)])
    }

    /// The saved file itself on the pasteboard, as Finder's Copy puts it.
    private func copySavedFile() {
        guard let lastSavedPath else { return }
        let pasteboard = NSPasteboard.general; pasteboard.clearContents()
        if pasteboard.writeObjects([URL(fileURLWithPath: lastSavedPath) as NSURL]) {
            status.textColor = tokens.color("positive-text")
            status.stringValue = "Copied the file"
        } else {
            showError("Couldn’t copy the saved file.")
        }
    }

    private func setDestinationDirectory(_ path: String) {
        destinationDirectory = path
        destination.stringValue = path
        destination.toolTip = path
    }

    /// `<folder>/<filename>.<mp4|gif|webm>`, as the save footer shows it.
    private var destinationPath: String {
        let ext = webmSelected ? "webm" : format.indexOfSelectedItem == 1 ? "gif" : "mp4"
        return URL(fileURLWithPath: destinationDirectory, isDirectory: true)
            .appendingPathComponent("\(filenameField.stringValue).\(ext)").path
    }

    @objc private func cropEnabledChanged() {
        guard let snapshot = presentation?.snapshot,
              let source = sourceDimensions(snapshot) else { return }
        if cropEnabled.state == .on {
            stagedCrop = stagedCrop ?? NativeRecordingCropRect(x: 0, y: 0,
                width: source.width, height: source.height)
        } else {
            stagedCrop = nil
            if cropAdjustmentActive { finishCropAdjustment(restorePriorImage: true) }
        }
        refreshGeometryFields(source: source, preserveCustom: customOutput)
        updateControls()
    }

    @objc private func cropLockChanged() {
        cropAspectUnlocked = cropLock.state != .on
        cropOverlay.lockAspect = !cropAspectUnlocked
        updateControls()
    }

    @objc private func cropFieldCommitted(_ sender: NSTextField) {
        commitCropField(sender)
    }

    private func commitCropField(_ field: NSTextField) {
        guard [cropX, cropY, cropWidth, cropHeight].contains(where: { $0 === field }) else { return }
        _ = commitPendingCropInput()
        updateControls()
    }

    private var pendingCropFields: [NSTextField] {
        guard let crop = stagedCrop else { return [] }
        return [(cropX, crop.x), (cropY, crop.y), (cropWidth, crop.width),
                (cropHeight, crop.height)].compactMap { field, value in
            field.stringValue == String(value) ? nil : field
        }
    }

    private var hasPendingCropInput: Bool { !pendingCropFields.isEmpty }

    private var pendingCropInputValid: Bool {
        !hasPendingCropInput || pendingCropCandidate() != nil
    }

    private func pendingCropCandidate() -> NativeRecordingCropRect? {
        guard var crop = stagedCrop, let snapshot = presentation?.snapshot,
              let source = sourceDimensions(snapshot) else { return nil }
        for field in pendingCropFields {
            guard let value = parseUInt32(field.stringValue) else { return nil }
            if field === cropX {
                guard UInt64(value) + UInt64(crop.width) <= UInt64(source.width) else { return nil }
                crop.x = value
            } else if field === cropY {
                guard UInt64(value) + UInt64(crop.height) <= UInt64(source.height) else { return nil }
                crop.y = value
            } else if field === cropWidth {
                if cropAspectUnlocked {
                    crop.width = min(max(2, value), source.width - crop.x)
                } else if let resized = NativeRecordingGeometry.resizeLocked(
                    crop, source: source, axis: .width, value: value) {
                    crop = resized
                } else { return nil }
            } else if field === cropHeight {
                if cropAspectUnlocked {
                    crop.height = min(max(2, value), source.height - crop.y)
                } else if let resized = NativeRecordingGeometry.resizeLocked(
                    crop, source: source, axis: .height, value: value) {
                    crop = resized
                } else { return nil }
            }
        }
        return crop
    }

    @discardableResult private func commitPendingCropInput() -> Bool {
        guard hasPendingCropInput else { return true }
        guard let crop = pendingCropCandidate(), let snapshot = presentation?.snapshot,
              let source = sourceDimensions(snapshot) else {
            return false
        }
        stagedCrop = crop
        refreshGeometryFields(source: source, preserveCustom: customOutput)
        return true
    }

    private func toggleCropAdjustment() {
        invalidateComparison()
        if cropAdjustmentActive {
            finishCropAdjustment(restorePriorImage: true); updateControls(); return
        }
        if estimating {
            supersedeEstimate { [weak self] in self?.toggleCropAdjustment() }
            return
        }
        guard !busy, !pickerOpen, playbackState == .idle, cropEnabled.state == .on,
              stagedCrop != nil, !hasPendingCropInput,
              let snapshot = presentation?.snapshot,
              let source = sourceDimensions(snapshot) else { return }
        window.makeFirstResponder(nil)
        guard !hasPendingCropInput else { return }
        cropAdjustmentPriorImage = previewSource
        if let cached = sourceFrameCache,
           cached.positionMilliseconds == snapshot.positionMilliseconds,
           cached.image.width == Int(source.width), cached.image.height == Int(source.height) {
            beginCropAdjustment(with: cached, source: source)
            updateControls(); return
        }
        guard let cancel = NativeRecordingEditorCancel() else { return }
        let current = generation
        busy = true; activeCancel = cancel; sourceFrameCancel = cancel
        status.textColor = tokens.color("text-muted")
        status.stringValue = "Loading frame…"
        updateControls()
        worker.sourceFrame(cancel: cancel) { [weak self] result in
            guard let self, self.generation == current,
                  self.sourceFrameCancel === cancel else { return }
            self.busy = false; self.activeCancel = nil; self.sourceFrameCancel = nil
            guard !cancel.isCancelled else {
                self.cropAdjustmentPriorImage = nil
                self.status.textColor = self.tokens.color("text-muted")
                self.status.stringValue = "Crop cancelled."
                self.updateControls()
                return
            }
            switch result {
            case .success(let value):
                guard let snapshot = self.presentation?.snapshot,
                      value.positionMilliseconds == snapshot.positionMilliseconds,
                      value.image.width == snapshot.width,
                      value.image.height == snapshot.height,
                      let source = self.sourceDimensions(snapshot) else {
                    self.cropAdjustmentPriorImage = nil
                    self.showError("The frame changed while loading. Try cropping again.")
                    self.updateControls(); return
                }
                self.sourceFrameCache = value
                self.beginCropAdjustment(with: value, source: source)
            case .failure(let error):
                self.cropAdjustmentPriorImage = nil
                self.showError("Couldn’t load the frame for cropping: \(error.localizedDescription).")
            }
            self.updateControls()
        }
    }

    private func beginCropAdjustment(with sourceImage: RecordingSourceImage,
                                     source: NativeRecordingDimensions) {
        guard let crop = stagedCrop else { return }
        cropAdjustmentActive = true
        setPreviewImage(NSImage(cgImage: sourceImage.image,
            size: NSSize(width: CGFloat(sourceImage.image.width),
                         height: CGFloat(sourceImage.image.height))))
        cropOverlay.sourceSize = source; cropOverlay.crop = crop
        cropOverlay.lockAspect = !cropAspectUnlocked
        cropOverlay.isHidden = false
        status.textColor = tokens.color("text-muted")
        status.stringValue = "Drag to crop the source, then choose Done cropping."
    }

    private func finishCropAdjustment(restorePriorImage: Bool) {
        cropOverlay.endDrag(); cropOverlay.setEditingEnabled(false); cropOverlay.isHidden = true
        cropAdjustmentActive = false
        if restorePriorImage {
            setPreviewImage(cropAdjustmentPriorImage ?? presentation.map {
                NSImage(cgImage: $0.image,
                        size: NSSize(width: CGFloat($0.image.width),
                                     height: CGFloat($0.image.height)))
            })
        }
        cropAdjustmentPriorImage = nil
        refreshCaption()
    }

    private func stageGraphicalCrop(_ crop: NativeRecordingCropRect) {
        invalidateComparison()
        guard cropAdjustmentActive, !hasPendingCropInput,
              let snapshot = presentation?.snapshot,
              let source = sourceDimensions(snapshot) else { return }
        stagedCrop = crop
        refreshGeometryFields(source: source, preserveCustom: customOutput)
        updateControls()
    }

    @objc private func outputModeChanged() {
        guard let snapshot = presentation?.snapshot,
              let source = sourceDimensions(snapshot) else { return }
        let index = outputMode.indexOfSelectedItem
        if index == NativeRecordingResolutionPreset.allCases.count {
            if !customOutput {
                let current = resolvedPresetDimensions(source: source)
                outputWidth.stringValue = String(current.width)
                outputHeight.stringValue = String(current.height)
            }
            customOutput = true
        } else if index >= 0, let preset = NativeRecordingResolutionPreset(rawValue: UInt8(index)) {
            customOutput = false; resolutionPreset = preset
            refreshGeometryFields(source: source, preserveCustom: false,
                                  preservePendingCrop: true)
        }
        updateControls()
    }

    @objc private func formatChanged() {
        // Shipping `updateOutputFormat`: another format always saves a new
        // `-edited` file beside the original.
        let sourceGIF = presentation?.snapshot.source["mime_type"] as? String == "image/gif"
        if webmSelected || (format.indexOfSelectedItem == 1) != sourceGIF, !saveAsNew {
            saveAsNew = true
            filenameField.stringValue = RecordingEditorCopy.editedStem(sourceStem)
            setDestinationDirectory(sourceDirectory)
        }
        // Shipping offers Preserve quality only for MP4 and moves a GIF to
        // Compress at the remembered preset; Maximum keeps its limit.
        if format.indexOfSelectedItem == 1, !maximumSizeEnabled, preserveQuality {
            preserveQuality = false
            selectQualityPreset(compressQuality)
            qualityPreference = compressQuality
        }
        updateControls(); layout()
    }
    @objc private func gifFrameRateChanged() {
        let title = gifFrameRate.titleOfSelectedItem ?? "15 FPS"
        gifFramesPerSecond = UInt16(title.split(separator: " ").first.map(String.init) ?? "15") ?? 15
        updateControls()
    }
    @objc private func gifMaximumWidthChanged() {
        let title = gifMaximumWidthControl.titleOfSelectedItem ?? "800 px"
        gifMaximumWidth = UInt32(title.split(separator: " ").first.map(String.init) ?? "800") ?? 800
        updateControls()
    }
    @objc private func qualityModeChanged() {
        switch qualityMode.selectedItem?.representedObject as? String {
        case "preserve":
            maximumSizeEnabled = false; preserveQuality = true; qualityPreference = "preserve"
            compareView.split = 0.5 // Shipping recentres the split for Preserve.
        case "compress":
            maximumSizeEnabled = false; preserveQuality = false
            selectQualityPreset(compressQuality); qualityPreference = compressQuality
        case "maximum":
            // Maximum saves at Preserve quality and keeps the palette preset.
            maximumSizeEnabled = true
        default: break
        }
        // Shipping: a new quality mode shows a hidden comparison again.
        comparisonDismissed = false; comparisonAttempt = nil
        invalidateComparison()
        updateControls(); layout()
    }
    @objc private func maximumSizeUnitChanged() {
        guard let title = maximumSizeUnits.titleOfSelectedItem,
              let unit = RecordingFileSizeUnit.allCases.first(where: { $0.label == title }) else {
            maximumSizeUnits.selectItem(withTitle: maximumSizeUnit.label); return
        }
        if let bytes = maximumSizeUnit.bytes(maximumSizeValue.stringValue) {
            maximumSizeValue.stringValue = unit.value(bytes)
        }
        maximumSizeUnit = unit
        updateControls(); layout()
    }
    @objc private func qualityChanged() {
        compressQuality = selectedQualityPreset
        qualityPreference = compressQuality
        updateControls()
    }
    @objc private func stageChanged() { invalidateComparison(); updateControls() }

    @objc private func volumeSliderChanged(_ sender: NSSlider) {
        let field = sender === systemVolumeSlider ? systemVolume : microphoneVolume
        field.stringValue = "\(Int(sender.doubleValue.rounded()))%"
        stageChanged()
    }

    private func syncVolumeSlider(_ slider: NSSlider, from field: NSTextField) {
        if let gain = volume(field) { slider.doubleValue = Double(gain) * 100 }
    }

    private func resetTrim() {
        guard let duration = presentation?.snapshot.durationMilliseconds, duration > 0 else { return }
        trimStart.stringValue = "0"; trimEnd.stringValue = String(duration)
        invalidateComparison()
        syncTimelineFromFields(); updateControls()
    }

    /// The selected Compress preset's shared value (`highest` … `tiny`).
    private var selectedQualityPreset: String {
        quality.selectedItem?.representedObject as? String ?? compressQuality
    }

    private func selectQualityPreset(_ value: String) {
        if let index = quality.itemArray.firstIndex(where: { $0.representedObject as? String == value }) {
            quality.selectItem(at: index)
        }
    }

    private var selectedQualityModeValue: String {
        maximumSizeEnabled ? "maximum" : preserveQuality ? "preserve" : "compress"
    }

    private var maximumSizeBytes: UInt64? {
        maximumSizeUnit.bytes(maximumSizeValue.stringValue).flatMap { $0 >= 100_000 ? $0 : nil }
    }

    private func sourceDimensions(_ snapshot: NativeRecordingEditorSnapshot)
        -> NativeRecordingDimensions? {
        guard snapshot.width > 0, snapshot.height > 0,
              snapshot.width <= Int(UInt32.max), snapshot.height <= Int(UInt32.max) else { return nil }
        return NativeRecordingDimensions(width: UInt32(snapshot.width),
                                         height: UInt32(snapshot.height))
    }

    private func editOutputDimensions(_ edit: [String: Any]) -> NativeRecordingDimensions? {
        guard let width = parseUInt32(edit["output_width"]),
              let height = parseUInt32(edit["output_height"]),
              width >= 2, height >= 2 else { return nil }
        return NativeRecordingDimensions(width: width, height: height)
    }

    private func parseUInt32(_ value: Any?) -> UInt32? {
        if let text = value as? String {
            guard let raw = UInt64(text.trimmingCharacters(in: .whitespacesAndNewlines)),
                  raw <= UInt64(UInt32.max) else { return nil }
            return UInt32(raw)
        }
        guard let number = value as? NSNumber else { return nil }
        let raw = number.uint64Value
        return raw <= UInt64(UInt32.max) ? UInt32(raw) : nil
    }

    private func cropInputDimensions(source: NativeRecordingDimensions) -> NativeRecordingDimensions {
        stagedCrop.map { NativeRecordingDimensions(width: $0.width, height: $0.height) } ?? source
    }

    private func resolvedPresetDimensions(source: NativeRecordingDimensions)
        -> NativeRecordingDimensions {
        let input = cropInputDimensions(source: source)
        if resolutionPreset == .original { return input }
        return NativeRecordingGeometry.constrain(input, preset: resolutionPreset) ?? input
    }

    private func stagedOutputDimensions(source: NativeRecordingDimensions)
        -> NativeRecordingDimensions? {
        if customOutput {
            guard let width = parseUInt32(outputWidth.stringValue),
                  let height = parseUInt32(outputHeight.stringValue),
                  width >= 2, height >= 2 else { return nil }
            return NativeRecordingDimensions(width: width, height: height)
        }
        return resolvedPresetDimensions(source: source)
    }

    private func dimensionsAtMaximumWidth(_ input: NativeRecordingDimensions,
                                          maximumWidth: UInt32) -> NativeRecordingDimensions {
        guard input.width > maximumWidth else { return input }
        let scale = Double(maximumWidth) / Double(input.width)
        let scaledHeight = max(2, Int((Double(input.height) * scale).rounded()))
        let evenHeight = scaledHeight.isMultiple(of: 2) ? scaledHeight : scaledHeight - 1
        return NativeRecordingDimensions(width: maximumWidth,
                                         height: UInt32(max(2, evenHeight)))
    }

    private func refreshGeometryFields(source: NativeRecordingDimensions,
                                       preserveCustom: Bool,
                                       preservePendingCrop: Bool = false) {
        let pendingCrop = preservePendingCrop
            ? pendingCropFields.map { ($0, $0.stringValue) } : []
        let crop = stagedCrop ?? NativeRecordingCropRect(x: 0, y: 0,
            width: source.width, height: source.height)
        cropX.stringValue = String(crop.x); cropY.stringValue = String(crop.y)
        cropWidth.stringValue = String(crop.width); cropHeight.stringValue = String(crop.height)
        pendingCrop.forEach { $0.0.stringValue = $0.1 }
        cropEnabled.state = stagedCrop == nil ? .off : .on
        cropLock.state = cropAspectUnlocked ? .off : .on
        cropOverlay.lockAspect = !cropAspectUnlocked
        if let stagedCrop { cropOverlay.crop = stagedCrop }
        if !customOutput || !preserveCustom {
            let output = resolvedPresetDimensions(source: source)
            outputWidth.stringValue = String(output.width)
            outputHeight.stringValue = String(output.height)
        }
        // "Original — W × H" names the crop/output base, as shipping does.
        rebuildOutputModeMenu(base: NativeRecordingGeometry.constrain(
            cropInputDimensions(source: source), preset: .original) ?? cropInputDimensions(source: source))
        outputMode.selectItem(at: customOutput ? NativeRecordingResolutionPreset.allCases.count
            : Int(resolutionPreset.rawValue))
    }

    private func syncTimelineFromFields() {
        guard let duration = presentation?.snapshot.durationMilliseconds,
              let start = UInt64(trimStart.stringValue), let end = UInt64(trimEnd.stringValue),
              start < end, end <= duration else { return }
        trimTimeline.setValues(start: start, end: end, duration: duration)
    }

    private func updateControls() {
        let footerFocused = footerActions.contains { window.firstResponder === $0 }
        defer { if footerFocused { keepFooterFocus() } }
        if stagedDiffers || cropAdjustmentActive || playbackState != .idle {
            invalidateComparison()
        }
        // A background estimate never holds edits: they supersede it.
        let blocked = operationBlocking && !requestGrace
        let session = presentation != nil && !pickerOpen && !requiresReopen && playbackState == .idle
        // `available`: actions that need the worker (Play, Save, seeking).
        // `editable`: staging edits, which apply once the worker is free.
        // `exportEditable`: shipping's export row, which only an export greys.
        let available = session && !blocked
        let editable = session && (!blocked || stagingOpenDuringOperation)
        let exportEditable = editable && !exporting
        let validMaximum = !maximumSizeEnabled || maximumSizeBytes != nil
        let valid = pendingCropInputValid && stagedEdit != nil && stagedExport != nil
            && validMaximum
        let gif = format.indexOfSelectedItem == 1
        [trimStart, trimEnd].forEach { $0.isEnabled = editable }
        [format, filenameField].forEach { $0.isEnabled = exportEditable }
        resetTrimButton?.isEnabled = editable
        // Save quality: mode, Compress preset or Maximum limit, then Est. size.
        let mode = selectedQualityModeValue
        if let index = qualityMode.itemArray.firstIndex(where: {
            $0.representedObject as? String == mode }) {
            qualityMode.selectItem(at: index)
        }
        // Shipping offers Preserve quality only for MP4; an accepted Preserve
        // GIF keeps showing its mode until changed.
        if let preserveItem = qualityMode.itemArray.first(where: {
            $0.representedObject as? String == "preserve" }) {
            preserveItem.isHidden = (gif || webmSelected) && mode != "preserve"
        }
        qualityMode.isEnabled = editable
        qualityModeHelp.stringValue = qualityMode.selectedItem?.toolTip ?? ""
        quality.isHidden = mode != "compress"; qualityLabel.isHidden = quality.isHidden
        quality.isEnabled = editable && mode == "compress"
        for view in [maximumSizeLabel, maximumSizeWarning] as [NSView] {
            view.isHidden = !maximumSizeEnabled
        }
        maximumSizeValue.isHidden = !maximumSizeEnabled
        maximumSizeUnits.isHidden = !maximumSizeEnabled
        maximumSizeInvalid.isHidden = !maximumSizeEnabled || validMaximum
        maximumSizeValue.isEnabled = editable && maximumSizeEnabled
        maximumSizeUnits.isEnabled = editable && maximumSizeEnabled
        gifPanel.isHidden = !gif
        gifFrameRate.isEnabled = editable && gif
        gifMaximumWidthControl.isEnabled = editable && gif
        cropEnabled.isEnabled = editable
        cropLock.isEnabled = editable && stagedCrop != nil
        [cropX, cropY, cropWidth, cropHeight].forEach {
            $0.isEnabled = editable && stagedCrop != nil
        }
        outputMode.isEnabled = editable
        for view in [outputWidth, outputHeight, outputWidthLabel, outputHeightLabel] {
            view.isHidden = !customOutput
        }
        outputWidth.isEnabled = editable && customOutput
        outputHeight.isEnabled = editable && customOutput
        let hasSystem = presentation?.snapshot.hasSystemAudio == true
        let hasMicrophone = presentation?.snapshot.hasMicrophoneAudio == true
        let hasAudio = hasSystem || hasMicrophone
        // Shipping shows the Audio card for MP4 and the GIF note, not WebM.
        audioPanel.isHidden = !hasAudio || webmSelected
        gifAudioNote.isHidden = !gif
        audioPanel.layer?.backgroundColor = tokens.color(gif ? "caution-surface" : "surface-raised").cgColor
        audioPanel.layer?.borderColor = tokens.color(gif ? "caution-surface" : "border-subtle").cgColor
        for view in [systemAudio, systemVolume, systemVolumeSlider] as [NSView] {
            view.isHidden = !hasSystem || gif
        }
        for view in [microphoneAudio, microphoneVolume, microphoneVolumeSlider] as [NSView] {
            view.isHidden = !hasMicrophone || gif
        }
        monoOutput.isHidden = !hasAudio || gif
        // The speaker shows only when the preview can play recorded audio.
        let audible = hasAudio && !gif
        soundButton.isHidden = !audible
        soundButton.icon = .shipping(playbackSoundEnabled ? "volume" : "volume-muted")
        soundButton.title = playbackSoundEnabled ? "Mute" : "Unmute"
        soundButton.setAccessibilityLabel(playbackSoundEnabled ? "Mute preview" : "Unmute preview")
        soundButton.toolTip = playbackRate < 0.5
            ? "\(playbackSoundEnabled ? "Mute preview" : "Unmute preview") · \(RecordingEditorCopy.playbackSpeeds.mutedNote)"
            : (playbackSoundEnabled ? "Mute preview" : "Unmute preview")
        soundButton.isEnabled = audible && presentation != nil && localPreviewToggles && !pickerOpen
        playbackSpeed.isHidden = presentation == nil
        playbackSpeedLabel.isHidden = playbackSpeed.isHidden
        playbackSpeed.isEnabled = presentation != nil && localPreviewToggles && !pickerOpen
        if !playbackSpeed.isPointerTracking { playbackSpeed.doubleValue = playbackSpeedPercent }
        playbackSpeedLabel.stringValue = RecordingEditorCopy.playbackSpeeds.label(playbackSpeedPercent)
        playbackSpeedLabel.textColor = tokens.color(playbackSpeed.isEnabled ? "text-subtle" : "text-faint")
        playbackSpeed.setAccessibilityValueDescription(playbackSpeedLabel.stringValue)
        systemVolume.isEnabled = editable && !gif && systemAudio.state == .on
        microphoneVolume.isEnabled = editable && !gif && microphoneAudio.state == .on
        systemVolumeSlider.isEnabled = systemVolume.isEnabled
        microphoneVolumeSlider.isEnabled = microphoneVolume.isEnabled
        systemAudio.isEnabled = editable && !gif
        microphoneAudio.isEnabled = editable && !gif
        monoOutput.isEnabled = editable && !gif
        let trimPending = trimPreviewRequest != nil || pendingTrimPreview != nil
        trimTimeline.setEditingEnabled((editable || trimPending || playbackState == .playing)
            && valid && !pickerOpen && !requiresReopen)
        let seekPending = seekingPosition != nil || pendingSeek != nil
        let playbackSeek = playbackState == .playing || resumeAfterSeek
        trimTimeline.seekEnabled = (available || stagingOpenDuringOperation || seekPending || playbackSeek) && valid && !stagedDiffers && !trimPending
            && !cropAdjustmentActive && !pickerOpen && !requiresReopen
            && (playbackState == .idle || playbackSeek)
        let currentPlayhead = trimTimeline.playheadMilliseconds ?? presentation?.snapshot.positionMilliseconds ?? 0
        let canStep = trimTimeline.seekEnabled && presentation != nil && trimTimeline.durationMilliseconds > 1
        stepBackButton?.isEnabled = canStep && currentPlayhead > 0
        stepForwardButton?.isEnabled = canStep && currentPlayhead + 1 < trimTimeline.durationMilliseconds
        let hasTimeline = presentation != nil && trimTimeline.durationMilliseconds > 1
            && !pickerOpen && !requiresReopen
        zoomInButton?.isEnabled = hasTimeline && trimTimeline.viewport.canZoomIn
        zoomOutButton?.isEnabled = hasTimeline && trimTimeline.viewport.isZoomed
        zoomResetButton?.isEnabled = hasTimeline && trimTimeline.viewport.isZoomed
        let zoomLabel = trimTimeline.viewport.formattedZoom
        if zoomResetButton?.title != zoomLabel { zoomResetButton?.title = zoomLabel }
        let trimPosition = ((pendingTrimPreview ?? trimPreviewRequest)?["position_ms"] as? NSNumber)?.uint64Value
        if let requested = trimPosition ?? pendingSeek ?? seekingPosition ?? deferredSeek {
            trimTimeline.setAcceptedPosition(requested)
        }
        if !busy, let target = deferredSeek, playbackState == .idle {
            deferredSeek = nil
            DispatchQueue.main.async { [weak self] in
                guard let self, !self.busy, self.playbackState == .idle else { return }
                guard !self.stagedDiffers else {
                    // An edit made meanwhile applies first; its preview wins.
                    self.trimTimeline.setAcceptedPosition(self.presentation?.snapshot.positionMilliseconds)
                    return
                }
                self.seek(to: target)
            }
        }
        thumbnailRetryButton?.isHidden = !thumbnailRetryAvailable
        thumbnailRetryButton?.isEnabled = available && thumbnailRetryAvailable
        thumbnailStatusLabel.isHidden = !thumbnailRetryAvailable
        thumbnailStatusLabel.stringValue = "\(trimTimeline.thumbnailStateDescription)."
        cropAdjustmentButton?.title = cropAdjustmentActive ? "Done cropping" : "Adjust crop"
        cropAdjustmentButton?.setAccessibilityLabel(cropAdjustmentActive
            ? "Done adjusting recording crop" : "Adjust recording crop graphically")
        cropAdjustmentButton?.isEnabled = available && (cropAdjustmentActive
            || (stagedCrop != nil && !hasPendingCropInput))
        previewFitButton?.selected = previewZoom == nil
        previewActualButton?.selected = previewZoom == 1
        previewFitButton?.needsDisplay = true
        previewActualButton?.needsDisplay = true
        previewFitButton?.isEnabled = preview.image != nil
        previewActualButton?.isEnabled = preview.image != nil
        cropOverlay.interceptsPendingInput = cropAdjustmentActive && editable
            && hasPendingCropInput
        cropOverlay.setEditingEnabled(cropAdjustmentActive && editable && !hasPendingCropInput)
        playbackLoop.isEnabled = presentation != nil && localPreviewToggles && !pickerOpen
        switch (playbackState, resumeAfterSeek) {
        case (.idle, false):
            playbackButton?.title = "Play"
            playbackButton?.icon = .shipping("resume")
            playbackButton?.setAccessibilityLabel("Play recording preview")
            // Each scrub or trim-handle step decodes a frame, which makes the
            // worker busy (past its grace) or the staged trim differ for a
            // moment. Keep Play as it was for the whole timeline drag; the
            // drag's end (`onScrubEnd`) refreshes it once. `startPlayback`
            // still refuses while the worker is busy.
            if !trimTimeline.scrubbing && !trimTimeline.trimming {
                playbackButton?.toolTip = stagedDiffers ? "Updating the edited preview…" : "Play (Space)"
                playbackButton?.isEnabled = available && valid && !stagedDiffers
                    && !cropAdjustmentActive
            }
        case (.playing, _), (_, true):
            playbackButton?.title = "Pause"
            playbackButton?.icon = .shipping("pause")
            playbackButton?.setAccessibilityLabel("Pause recording preview")
            playbackButton?.toolTip = "Pause (Space)"
            playbackButton?.isEnabled = true
        case (.pausing, false):
            playbackButton?.title = "Pausing…"
            playbackButton?.icon = .shipping("pause")
            playbackButton?.setAccessibilityLabel("Pausing recording preview")
            playbackButton?.isEnabled = false
        }
        playbackButton?.isHidden = cropAdjustmentActive || preview.image == nil
        updatePlaybackButtonFade()
        changeButton?.isEnabled = exportEditable
        let copy = savingCopy
        // Like Play above: keep Save as it was for the whole timeline drag
        // rather than flashing at each step; `onScrubEnd` refreshes it, and
        // `saveNewCopy`/`replaceOriginal` still refuse while the worker is
        // busy or the staged trim differs.
        if !trimTimeline.scrubbing && !trimTimeline.trimming {
            saveButton?.isEnabled = available && valid && !stagedDiffers && !alreadySaved
                && (copy ? !filenameField.stringValue.isEmpty : !cropAdjustmentActive)
        }
        // The accessible name says what Save does now.
        saveButton?.setAccessibilityLabel(copy ? "Save new copy" : "Replace original")
        saveButton?.toolTip = copy
            ? "Save as a new file and leave the original untouched. (⌘S)"
            : "Save the edits to \(destinationPath) under the original History item. (⌘S)"
        saveAsNewSwitch.state = copy ? .on : .off
        saveAsNewSwitch.isEnabled = exportEditable && eligibleOriginalPath != nil
        saveAsNewRow.toolTip = eligibleOriginalPath == nil
            ? (originalPath == nil ? "No saved original file is available."
                : "Changing formats always creates a new file")
            : "Save as a new file and leave the original untouched"
        showComparisonButton?.isHidden = !(comparisonDismissed && acceptedCompresses) || webmSelected
        showComparisonLabel.isHidden = showComparisonButton?.isHidden ?? true
        showComparisonButton?.isEnabled = available
        cancelButton?.isHidden = activeCancel == nil
        cancelButton?.isEnabled = activeCancel != nil && activeCancel?.isCancelled != true
        showInFolderButton?.isHidden = lastSavedPath == nil || activeCancel != nil
        showInFolderButton?.toolTip = lastSavedPath
        copyFileButton?.isHidden = showInFolderButton?.isHidden ?? true
        copyFileButton?.toolTip = "Copy file to clipboard"
        // Shipping's footer Cancel, named for the operation it stops.
        let cancelTitle: String
        if activeCancel == nil {
            cancelTitle = "Cancel"
        } else if thumbnailCancel === activeCancel {
            cancelTitle = "Cancel thumbnails"
        } else if sourceFrameCancel === activeCancel {
            cancelTitle = "Cancel source preview"
        } else if comparisonCancel === activeCancel {
            cancelTitle = "Cancel comparison"
        } else if replacing {
            cancelTitle = "Cancel replacement"
        } else {
            cancelTitle = "Cancel export"
        }
        if cancelButton?.title != cancelTitle {
            cancelButton?.title = cancelTitle
            cancelButton?.setAccessibilityLabel(cancelTitle)
        }
        // Timeline summary follows the staged trim, like shipping.
        if let duration = presentation?.snapshot.durationMilliseconds {
            let start = UInt64(trimStart.stringValue) ?? trimTimeline.startMilliseconds
            let end = UInt64(trimEnd.stringValue) ?? trimTimeline.endMilliseconds
            let summaryDuration = trimTimeline.viewport.isZoomed
                ? max(1, UInt64(trimTimeline.viewport.spanMilliseconds.rounded()))
                : duration
            trimRangeLabel.stringValue = RecordingEditorCopy.trimSummary(
                start: min(start, end), end: max(start, end), duration: summaryDuration)
        } else {
            trimRangeLabel.stringValue = ""
        }
        // Est. size uses the shared shipping presentation: the typed cap,
        // "—" for WebM or a failure, and the previous value while pending.
        var input: [String: Any] = [
            "estimating": estimating,
            "webm": webmSelected,
            "maximum": maximumSizeEnabled,
            "estimate_exact": estimate?.exact ?? false,
            "original_bytes": (presentation?.snapshot.source["size_bytes"] as? NSNumber)?.uint64Value ?? 0,
        ]
        if maximumSizeEnabled, let cap = maximumSizeBytes { input["maximum_bytes"] = cap }
        if let estimate { input["estimate_bytes"] = estimate.sizeBytes }
        let shown = RecordingEditorCopy.estimate(input)
        estimateLabel.stringValue = shown.label
        estimateLabel.textColor = tokens.color(shown.muted ? "text-subtle" : "text")
        estimateDelta.isHidden = shown.deltaLabel == nil
        estimateDelta.stringValue = shown.deltaLabel ?? ""
        estimateDelta.textColor = tokens.color(shown.deltaSmaller ? "positive-text" : "danger-text")
        estimateDelta.layer?.backgroundColor = tokens.color(
            shown.deltaSmaller ? "positive-surface" : "danger-surface").cgColor
        previewNote.isHidden = cropAdjustmentActive || comparison != nil
            || !(presentation?.snapshot.export["max_size_bytes"] is NSNumber)
        scheduleComparisonIfNeeded()
        scheduleLiveApply()
        scheduleEstimate()
        publishComparison()
        refreshCaption()
        relayoutIfNeeded()
    }

    /// Relayout when card visibility or size changes; otherwise only the
    /// estimate row moves, so in-progress drags keep their geometry.
    private func relayoutIfNeeded() {
        let flags: [Bool] = [
            gifPanel.isHidden, audioPanel.isHidden, gifAudioNote.isHidden, customOutput,
            quality.isHidden, maximumSizeValue.isHidden, maximumSizeInvalid.isHidden,
            comparison != nil, previewNote.isHidden, thumbnailRetryButton?.isHidden ?? true,
            cancelButton?.isHidden ?? true, showComparisonButton?.isHidden ?? true,
            showInFolderButton?.isHidden ?? true, droppedFramesBand.isHidden,
            systemAudio.isHidden, microphoneAudio.isHidden,
            soundButton.isHidden, playbackSpeed.isHidden, trimTimeline.viewport.isZoomed,
        ]
        let signature = flags.map { $0 ? "1" : "0" }.joined()
        if signature != layoutSignature {
            layoutSignature = signature
            layout()
        } else if qualityPanel.frame.width > 0 {
            let origin = qualityPanel.frame.origin
            layoutQualityCard(width: qualityPanel.frame.width)
            qualityPanel.frame.origin = origin
        }
    }

    /// The playhead over the duration. It follows the drawn playhead, so a
    /// scrub shows its target before the frame decodes.
    private func refreshCaption() {
        guard let snapshot = presentation?.snapshot else {
            cachedCaptionKey = nil
            cachedDurationLabel = nil
            timeLabel.stringValue = ""
            return
        }
        let position: UInt64
        if cropAdjustmentActive {
            position = sourceFrameCache?.positionMilliseconds ?? snapshot.positionMilliseconds
        } else if let comparison {
            position = comparison.positionMilliseconds
        } else {
            position = trimTimeline.playheadMilliseconds ?? snapshot.positionMilliseconds
        }
        let duration = snapshot.durationMilliseconds
        let zoomed = trimTimeline.viewport.isZoomed
        // `format_editor_time` renders whole seconds once duration reaches 60 s,
        // and milliseconds below 60 s; zoomed timeline always shows milliseconds.
        let positionKey = (!zoomed && duration >= 60_000) ? position / 1_000 : position
        if let cached = cachedCaptionKey, cached.0 == positionKey, cached.1 == duration,
           cached.2 == zoomed { return }
        cachedCaptionKey = (positionKey, duration, zoomed)
        let durationText: String
        if let cached = cachedDurationLabel, cached.0 == duration, cached.1 == zoomed {
            durationText = cached.2
        } else {
            let formatted = zoomed ? RecordingEditorCopy.preciseTime(duration) : time(duration)
            cachedDurationLabel = (duration, zoomed, formatted)
            durationText = formatted
        }
        let positionText = zoomed ? RecordingEditorCopy.preciseTime(position) : time(position)
        timeLabel.stringValue = "\(positionText) / \(durationText)"
    }

    private func closeSession() {
        comparisonDismissed = false; comparisonAttempt = nil; saveAsNew = false
        cachedCaptionKey = nil; cachedDurationLabel = nil; cachedCompareBadgesKey = nil
        invalidateComparison()
        generation += 1; artifactID = nil; presentation = nil; activeCancel = nil
        originalPath = nil; requiresReopen = false
        // Quitting may close over a cancelled background estimate.
        estimateCancel?.cancel(); resetLiveWork(); busy = false
        thumbnailCancel = nil; thumbnailRetryAvailable = false
        playbackCancel = nil; playbackState = .idle
        playbackPositionMilliseconds = nil; playbackReachedEOF = false; playbackFramePresented = false
        playbackLoopEnabled = false; playbackLoopControl = nil; playbackLoop.state = .off
        playbackSoundEnabled = true; playbackAudioEnabled = nil
        playbackSpeedPercent = RecordingEditorCopy.playbackSpeeds.defaultPercent
        playbackSpeed.doubleValue = playbackSpeedPercent
        cancelZoomedThumbnails()
        gifFramesPerSecond = 15; gifFrameRate.selectItem(withTitle: "15 FPS")
        gifMaximumWidth = 800; gifMaximumWidthControl.selectItem(withTitle: "800 px")
        if gifMaximumWidthControl.item(withTitle: "Original") != nil {
            gifMaximumWidthControl.removeItem(withTitle: "Original")
        }
        maximumSizeEnabled = false; preserveQuality = true; estimating = false; replacing = false
        lastSavedPath = nil; droppedFramesBand.isHidden = true
        maximumSizeUnit = .megabytes; maximumSizeUnits.selectItem(withTitle: "MB")
        maximumSizeValue.stringValue = "10"
        qualityPreference = "preserve"; compressQuality = "highest"
        sourceFrameCache = nil; sourceFrameCancel = nil
        cropAdjustmentActive = false; cropAdjustmentPriorImage = nil
        previewZoom = nil
        cropOverlay.setEditingEnabled(false); cropOverlay.isHidden = true
        playbackStopActions.removeAll(); closeAfterPlayback = false
        terminateAfterPlayback = false; switchAfterPlayback = nil
        trimTimeline.setPlaybackPosition(nil); trimTimeline.setAcceptedPosition(nil)
        trimTimeline.clearThumbnails()
        // The last frame may wrap a Rust frame buffer; don't keep it while closed.
        setPreviewImage(nil)
        worker.close()
        publishPresence()
    }

    private func clearError() {
        guard status.textColor == tokens.color("danger-text") else { return }
        status.stringValue = ""; status.textColor = tokens.color("text-subtle")
    }

    private func showError(_ message: String) {
        status.textColor = tokens.color("danger-text"); status.stringValue = message
        reportError(message)
    }

    private func canonical(_ value: [String: Any]?) -> Data? {
        value.flatMap { try? SafeJSON.data(withJSONObject: $0, options: [.sortedKeys]) }
    }

    private func canonicalEdit(_ value: [String: Any]?) -> Data? {
        guard var value else { return nil }
        if var audio = value["audio"] as? [String: Any] {
            for key in ["system_volume", "microphone_volume"] {
                if let number = audio[key] as? NSNumber { audio[key] = number.floatValue }
            }
            value["audio"] = audio
        }
        return canonical(value)
    }

    /// Shipping `formatEditorTime`: milliseconds under a minute, else `m:ss`.
    private func time(_ milliseconds: UInt64) -> String {
        RecordingEditorCopy.time(milliseconds,
                                 duration: presentation?.snapshot.durationMilliseconds ?? 0)
    }

    private func configureNumberField(_ field: NSTextField, label: String) {
        field.delegate = self; field.setAccessibilityLabel(label)
        field.font = .capturesMonoDigits(ofSize: 13, weight: .regular)
        if let number = field as? TokenNumberField {
            // Shipping `NumberInput`: token field and Increase/Decrease steppers.
            number.tokens = tokens
            let (minimum, maximum) = numberBounds(number)
            number.minimum = minimum; number.maximum = maximum
            number.stepped = { [weak self] field in self?.numberFieldStepped(field) }
        }
    }

    /// Shipping `NumberInput` min/max for each stepped field.
    private func numberBounds(_ field: TokenNumberField) -> (() -> Double?, () -> Double?) {
        let source: () -> NativeRecordingDimensions? = { [weak self] in
            guard let self, let snapshot = self.presentation?.snapshot else { return nil }
            return self.sourceDimensions(snapshot)
        }
        switch field {
        case cropX:
            return ({ 0 }, { [weak self] in
                guard let source = source(), let crop = self?.stagedCrop else { return nil }
                return Double(source.width) - Double(crop.width)
            })
        case cropY:
            return ({ 0 }, { [weak self] in
                guard let source = source(), let crop = self?.stagedCrop else { return nil }
                return Double(source.height) - Double(crop.height)
            })
        case cropWidth: return ({ 2 }, { source().map { Double($0.width) } })
        case cropHeight: return ({ 2 }, { source().map { Double($0.height) } })
        case outputWidth, outputHeight: return ({ 2 }, { nil })
        default:
            return ({ 0 }, { [weak self] in self.map { Double($0.trimTimeline.durationMilliseconds) } })
        }
    }

    /// A stepper or arrow key changed a number field: handle it like typing,
    /// and commit crop fields as Enter would.
    private func numberFieldStepped(_ field: TokenNumberField) {
        controlTextDidChange(Notification(name: NSControl.textDidChangeNotification, object: field))
        commitCropField(field)
    }

    /// Shipping `NumberInput` steps on ArrowUp/ArrowDown while editing.
    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        guard let field = control as? TokenNumberField else { return false }
        if commandSelector == #selector(NSResponder.moveUp(_:)) { field.step(up: true); return true }
        if commandSelector == #selector(NSResponder.moveDown(_:)) { field.step(up: false); return true }
        return false
    }

    private func configureVolumeField(_ field: NSTextField, label: String) {
        configureNumberField(field, label: label)
        field.alignment = .right
        field.placeholderString = "%"
    }

    private func volume(_ field: NSTextField) -> Float? {
        let text = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
            .trimmingCharacters(in: CharacterSet(charactersIn: "%"))
            .trimmingCharacters(in: .whitespacesAndNewlines)
        guard let percent = Double(text), percent.isFinite,
              (0...200).contains(percent) else { return nil }
        return Float(percent / 100)
    }

    private func volumePercent(_ value: Any?) -> String {
        let gain = (value as? NSNumber)?.floatValue ?? 1
        let percent = Double(gain) * 100
        for digits in 1...9 {
            let text = String(format: "%.*g", locale: Locale(identifier: "en_US_POSIX"),
                              digits, percent)
            if let parsed = Double(text), Float(parsed / 100) == gain,
               let decimal = Decimal(string: text, locale: Locale(identifier: "en_US_POSIX")) {
                return "\(NSDecimalNumber(decimal: decimal).stringValue)%"
            }
        }
        return "\(percent)%"
    }

    @discardableResult private func button(_ title: String, parent: NSView,
                                            action: @escaping () -> Void) -> CaptureButton {
        let value = CaptureButton(title, frame: .zero, tokens: tokens, action: action)
        parent.addSubview(value); return value
    }

    private static func confirmDiscardAlert() -> Bool {
        let alert = NSAlert()
        alert.messageText = "Discard unsaved recording edits?"
        alert.informativeText = "Recording drafts are not available. The original recording is unchanged."
        alert.addButton(withTitle: "Keep editing")
        alert.addButton(withTitle: "Discard edits")
        return alert.runModal() == .alertSecondButtonReturn
    }
}

/// Shipping `.recording-preview-loop`: a quiet pill toggle in the preview
/// toolbar. Transparent with subtle ink, `--surface-hover` on hover, and
/// `--surface-active` with a `--border` ring while on. It keeps NSButton's
/// on/off state, keyboard activation and accessibility.
final class RecordingPreviewToggle: NSButton {
    var tokens: Tokens? { didSet { needsDisplay = true } }
    /// A shared vector glyph, independent of platform font coverage.
    let leadingIcon: String?
    private var hoverTracking: NSTrackingArea?
    private var hovered = false

    init(title: String, leadingIcon: String?) {
        self.leadingIcon = leadingIcon
        super.init(frame: .zero)
        self.title = title
        setButtonType(.pushOnPushOff)
        isBordered = false
        focusRingType = .none
    }
    required init?(coder: NSCoder) { fatalError("init(coder:) has not been implemented") }

    override var state: NSControl.StateValue { didSet { needsDisplay = true } }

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
    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder(); needsDisplay = true; return accepted
    }
    override func resignFirstResponder() -> Bool {
        let accepted = super.resignFirstResponder(); needsDisplay = true; return accepted
    }

    override func draw(_ dirtyRect: NSRect) {
        guard let tokens else { return }
        let on = state == .on
        let lit = isEnabled && (hovered || cell?.isHighlighted == true)
        let radius = tokens.number("r-md")
        let pill = NSBezierPath(roundedRect: bounds.insetBy(dx: 0.5, dy: 0.5), xRadius: radius, yRadius: radius)
        if on {
            tokens.color("surface-active").setFill(); pill.fill()
            drawTactileSurface(in: pill, radius: radius, tokens: tokens,
                               primary: false, hovered: hovered, pressed: cell?.isHighlighted == true,
                               isFlipped: isFlipped)
            tokens.color(lit ? "border-strong" : "border").setStroke(); pill.lineWidth = 1; pill.stroke()
        } else if lit {
            tokens.color("surface-hover").setFill(); pill.fill()
            tokens.color("border-subtle").setStroke(); pill.lineWidth = 1; pill.stroke()
        }
        let ink = tokens.color(!isEnabled ? "text-faint" : on || lit ? "text" : "text-subtle")
        let label: [NSAttributedString.Key: Any] = [
            .font: NSFont.capturesUI(ofSize: tokens.number("text-sm"), weight: .medium), .foregroundColor: ink]
        let titleSize = (title as NSString).size(withAttributes: label)
        let iconSize: CGFloat = leadingIcon == nil ? 0 : 12
        let gap = leadingIcon == nil ? 0 : tokens.number("s-3")
        var x = max(tokens.number("s-4"), (bounds.width - iconSize - gap - titleSize.width) / 2)
        if let leadingIcon {
            ink.setStroke()
            ShippingIcons.stroke(leadingIcon,
                in: NSRect(x: x, y: (bounds.height - iconSize) / 2, width: iconSize, height: iconSize),
                width: 2.8, flipped: isFlipped)
            x += iconSize + gap
        }
        (title as NSString).draw(at: NSPoint(x: x, y: (bounds.height - titleSize.height) / 2),
                                 withAttributes: label)
        if window?.firstResponder === self && isEnabled { drawFocusRing(tokens, in: bounds, radius: radius) }
    }
}

// Trim and crop handles take focus only while editing is enabled; they stay in
// the key-view loop so enabling them needs no rebuild.
extension RecordingTrimHandle: KeyViewParticipant {}
extension RecordingCropHandle: KeyViewParticipant {}
extension RecordingCropOverlay: KeyViewParticipant {}

extension RecordingProgressBar: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension RecordingPreviewToggle: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }

extension RecordingTrimTimeline: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens } }
extension RecordingCropOverlay: TokenRestyling { func restyle(tokens: Tokens) { self.tokens = tokens; needsDisplay = true } }
