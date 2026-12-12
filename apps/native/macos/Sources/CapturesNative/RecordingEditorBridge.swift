import AppKit
import CCapturesSettings

struct NativeRecordingEditorSnapshot {
    let artifactID: String
    let source: [String: Any]
    let edit: [String: Any]
    let export: [String: Any]
    let saveExport: [String: Any]
    let positionMilliseconds: UInt64
    let revision: UInt64
    let hasSystemAudio: Bool
    let hasMicrophoneAudio: Bool
    /// Frames the source capture dropped, for shipping's header warning.
    let droppedFrames: UInt64
    let sourceFramesPerSecond: UInt16?

    var durationMilliseconds: UInt64 {
        (source["duration_ms"] as? NSNumber)?.uint64Value ?? 0
    }
    var width: Int { (source["width"] as? NSNumber)?.intValue ?? 0 }
    var height: Int { (source["height"] as? NSNumber)?.intValue ?? 0 }

    init?(_ value: [String: Any]) {
        guard let artifactID = value["artifact_id"] as? String,
              let source = value["source"] as? [String: Any],
              let edit = value["edit"] as? [String: Any],
              let export = value["preview_export"] as? [String: Any],
              let position = value["position_ms"] as? NSNumber,
              let revision = value["revision"] as? NSNumber,
              let hasSystemAudio = value["has_system_audio"] as? Bool,
              let hasMicrophoneAudio = value["has_microphone_audio"] as? Bool else { return nil }
        self.artifactID = artifactID; self.source = source; self.edit = edit
        self.export = export
        saveExport = value["save_export"] as? [String: Any] ?? export
        positionMilliseconds = position.uint64Value
        self.revision = revision.uint64Value
        self.hasSystemAudio = hasSystemAudio
        self.hasMicrophoneAudio = hasMicrophoneAudio
        droppedFrames = (value["dropped_frames"] as? NSNumber)?.uint64Value ?? 0
        let rawFPS = (value["source_frames_per_second"] as? NSNumber)?.uint16Value
            ?? (source["frames_per_second"] as? NSNumber)?.uint16Value
        sourceFramesPerSecond = rawFPS.flatMap { $0 > 0 ? $0 : nil }
    }
}

struct RecordingEditorPresentation {
    let snapshot: NativeRecordingEditorSnapshot
    let image: CGImage
    let originalSavePath: String?

    init(snapshot: NativeRecordingEditorSnapshot, image: CGImage,
         originalSavePath: String? = nil) {
        self.snapshot = snapshot
        self.image = image
        self.originalSavePath = originalSavePath
    }
}

struct RecordingEditorProgress: Equatable {
    let completedPerMille: Int
    let message: String

    init?(_ value: [String: Any]) {
        guard let completed = value["completed_per_mille"] as? NSNumber,
              let stage = value["stage"] as? String else { return nil }
        completedPerMille = completed.intValue
        // Shipping falls back to its stage label when progress has no message.
        message = value["message"] as? String ?? RecordingEditorCopy.stage(stage) ?? stage.capitalized
    }
}

struct RecordingEditorEstimate: Equatable {
    let sizeBytes: UInt64
    let exact: Bool
}

struct RecordingEditorComparison {
    let revision: UInt64
    let positionMilliseconds: UInt64
    let export: [String: Any]
    /// Only After is shown: the editor's own frame is the Before side, so the
    /// session's decoded Before frame is not kept (13-33 MB per comparison).
    let after: CGImage
}

struct RecordingPlaybackMetadata: Equatable {
    let startPositionMilliseconds: UInt64
    let width: UInt32
    let height: UInt32
    let framesPerSecond: UInt16
    let audioEnabled: Bool
}

struct RecordingPlaybackImage {
    let positionMilliseconds: UInt64
    let image: CGImage
}

struct RecordingSourceImage {
    let positionMilliseconds: UInt64
    let image: CGImage
}

struct RecordingTimelineRangeImage {
    let startMilliseconds: UInt64
    let spanMilliseconds: UInt64
    let image: CGImage
}

enum RecordingPlaybackCompletion: Equatable {
    case eof
    case empty
    case cancelled
}

/// The shared, thread-safe Loop preview flag. A playback stream reads it only
/// when a lap ends, so turning Loop off finishes the current lap.
final class RecordingPlaybackLoopControl: @unchecked Sendable {
    let handle: OpaquePointer

    init(enabled: Bool) {
        handle = captures_recording_editor_playback_loop_create_v1(enabled)
    }

    deinit { captures_recording_editor_playback_loop_free_v1(handle) }

    var isEnabled: Bool {
        get { captures_recording_editor_playback_loop_enabled_v1(handle) }
        set { captures_recording_editor_playback_loop_set_v1(handle, newValue) }
    }
}

enum RecordingEditorSaveResult: Equatable {
    case saved(path: String)
    case savedWithoutHistory(path: String, warning: String)
}

struct RecordingReplaceResult {
    let path: String
    let presentation: RecordingEditorPresentation
}

struct RecordingReplaceError: LocalizedError {
    let message: String
    let requiresReopen: Bool
    var errorDescription: String? { message }
}

enum NativeRecordingTimelineEdge: UInt8 {
    case start = 0
    case end = 1
}

struct NativeRecordingCropRect: Equatable {
    var x: UInt32
    var y: UInt32
    var width: UInt32
    var height: UInt32

    init?(value: Any?, sourceWidth: UInt32, sourceHeight: UInt32) {
        guard let value = value as? [String: Any],
              let x = Self.uint32(value["x"]), let y = Self.uint32(value["y"]),
              let width = Self.uint32(value["width"]),
              let height = Self.uint32(value["height"]),
              width >= 2, height >= 2,
              UInt64(x) + UInt64(width) <= UInt64(sourceWidth),
              UInt64(y) + UInt64(height) <= UInt64(sourceHeight) else { return nil }
        self.init(x: x, y: y, width: width, height: height)
    }

    init(x: UInt32, y: UInt32, width: UInt32, height: UInt32) {
        self.x = x; self.y = y; self.width = width; self.height = height
    }

    var dictionary: [String: Any] {
        ["x": x, "y": y, "width": width, "height": height]
    }

    private static func uint32(_ value: Any?) -> UInt32? {
        guard let number = value as? NSNumber else { return nil }
        let raw = number.uint64Value
        return raw <= UInt64(UInt32.max) ? UInt32(raw) : nil
    }
}

struct NativeRecordingDimensions: Equatable {
    let width: UInt32
    let height: UInt32
}

enum NativeRecordingCropAxis: UInt8 {
    case width = 0
    case height = 1
}

enum NativeRecordingCropDragHandle: UInt8, CaseIterable {
    case move = 0
    case north = 1
    case northEast = 2
    case east = 3
    case southEast = 4
    case south = 5
    case southWest = 6
    case west = 7
    case northWest = 8
}

enum NativeRecordingResolutionPreset: UInt8, CaseIterable {
    case original = 0
    case p1080 = 1
    case p720 = 2

    var title: String {
        switch self {
        case .original: "Original"
        case .p1080: "1080p maximum"
        case .p720: "720p maximum"
        }
    }
}

enum NativeRecordingGeometry {
    static func afterDrag(_ crop: NativeRecordingCropRect,
                          source: NativeRecordingDimensions,
                          handle: NativeRecordingCropDragHandle,
                          deltaX: Double,
                          deltaY: Double,
                          lockAspect: Bool) -> NativeRecordingCropRect? {
        var input = CapturesRecordingCropRect()
        input.x = crop.x; input.y = crop.y
        input.width = crop.width; input.height = crop.height
        var dimensions = CapturesRecordingDimensions()
        dimensions.width = source.width; dimensions.height = source.height
        var output = CapturesRecordingCropRect()
        guard captures_recording_crop_after_drag_v1(input, dimensions, handle.rawValue,
            deltaX, deltaY, lockAspect, &output) else { return nil }
        return NativeRecordingCropRect(x: output.x, y: output.y,
                                       width: output.width, height: output.height)
    }

    static func resizeLocked(_ crop: NativeRecordingCropRect,
                             source: NativeRecordingDimensions,
                             axis: NativeRecordingCropAxis,
                             value: UInt32) -> NativeRecordingCropRect? {
        var input = CapturesRecordingCropRect()
        input.x = crop.x; input.y = crop.y
        input.width = crop.width; input.height = crop.height
        var dimensions = CapturesRecordingDimensions()
        dimensions.width = source.width; dimensions.height = source.height
        var output = CapturesRecordingCropRect()
        guard captures_recording_crop_resize_locked_v1(input, dimensions, axis.rawValue,
                                                        value, &output) else { return nil }
        return NativeRecordingCropRect(x: output.x, y: output.y,
                                       width: output.width, height: output.height)
    }

    static func constrain(_ input: NativeRecordingDimensions,
                          preset: NativeRecordingResolutionPreset) -> NativeRecordingDimensions? {
        var dimensions = CapturesRecordingDimensions()
        dimensions.width = input.width; dimensions.height = input.height
        var output = CapturesRecordingDimensions()
        guard captures_recording_max_resolution_constrain_v1(preset.rawValue, dimensions,
                                                              &output) else { return nil }
        return NativeRecordingDimensions(width: output.width, height: output.height)
    }
}

struct NativeRecordingTimelineDrag {
    private var value: CapturesRecordingTimelineTrimDrag

    static func begin(edge: NativeRecordingTimelineEdge, pointerX: Double,
                      startMilliseconds: Double, endMilliseconds: Double,
                      durationMilliseconds: Double) -> NativeRecordingTimelineDrag? {
        var value = CapturesRecordingTimelineTrimDrag()
        guard captures_recording_timeline_trim_begin_v1(edge.rawValue, pointerX,
            startMilliseconds, endMilliseconds, durationMilliseconds, &value) else { return nil }
        return NativeRecordingTimelineDrag(value: value)
    }

    mutating func update(pointerX: Double, trackLeft: Double,
                         trackWidth: Double) -> Double? {
        var output = CapturesRecordingTimelineTrimUpdate()
        guard captures_recording_timeline_trim_update_v1(value, pointerX, trackLeft,
                                                          trackWidth, &output) else { return nil }
        value = output.drag
        return output.time_ms
    }

    mutating func update(pointerX: Double, trackLeft: Double,
                         trackWidth: Double, spanMilliseconds: Double) -> Double? {
        var output = CapturesRecordingTimelineTrimUpdate()
        guard captures_recording_timeline_trim_update_in_span_v1(value, pointerX, trackLeft,
                                                                  trackWidth, spanMilliseconds,
                                                                  &output) else { return nil }
        value = output.drag
        return output.time_ms
    }
}

/// The shared recording preview zoom step (`captures_recording_preview_zoom_v1`).
enum NativeRecordingPreviewZoom {
    /// The zoom after a Cmd/Ctrl+wheel or pinch `factor`; nil is Fit, whose scale is `fit`.
    static func next(_ zoom: Double?, fit: Double, factor: Double) -> Double? {
        let value = captures_recording_preview_zoom_v1(zoom ?? 0, fit, factor)
        return value.isFinite && value > 0 ? value : nil
    }
}

struct NativeRecordingTimelineViewport: Equatable {
    static let minimumVisibleSpanMilliseconds: Double = 200
    static let buttonZoomFactor: Double = 2.0
    static let wheelZoomFactor: Double = 1.25

    var startMilliseconds: Double
    var spanMilliseconds: Double
    var durationMilliseconds: Double

    static func full(durationMilliseconds: Double) -> NativeRecordingTimelineViewport {
        let duration = max(1, durationMilliseconds.isFinite ? durationMilliseconds : 1)
        return NativeRecordingTimelineViewport(startMilliseconds: 0, spanMilliseconds: duration,
                                               durationMilliseconds: duration)
    }

    private var raw: CapturesRecordingTimelineViewport {
        CapturesRecordingTimelineViewport(start_ms: startMilliseconds, span_ms: spanMilliseconds,
                                          duration_ms: durationMilliseconds)
    }

    private init(raw: CapturesRecordingTimelineViewport) {
        startMilliseconds = raw.start_ms
        spanMilliseconds = raw.span_ms
        durationMilliseconds = raw.duration_ms
    }

    init(startMilliseconds: Double, spanMilliseconds: Double, durationMilliseconds: Double) {
        let duration = max(1, durationMilliseconds.isFinite ? durationMilliseconds : 1)
        let minSpan = min(duration, Self.minimumVisibleSpanMilliseconds)
        let span = min(duration, max(minSpan, spanMilliseconds.isFinite ? spanMilliseconds : duration))
        let maxStart = max(0, duration - span)
        let start = min(maxStart, max(0, startMilliseconds.isFinite ? startMilliseconds : 0))
        self.startMilliseconds = start
        self.spanMilliseconds = span
        self.durationMilliseconds = duration
    }

    var isZoomed: Bool { spanMilliseconds < durationMilliseconds - 0.5 }
    var canZoomIn: Bool { spanMilliseconds > min(durationMilliseconds, Self.minimumVisibleSpanMilliseconds) + 0.5 }
    var zoomFactor: Double { durationMilliseconds / max(1, spanMilliseconds) }
    var formattedZoom: String {
        guard isZoomed else { return "1×" }
        let z = zoomFactor
        let rounded = z.rounded()
        if z >= 10 || abs(z - rounded) < 0.05 {
            return "\(UInt64(max(1, rounded)))×"
        }
        return String(format: "%.1f×", z)
    }

    func zoomAt(factor: Double, anchorRatio: Double) -> NativeRecordingTimelineViewport {
        var output = CapturesRecordingTimelineViewport()
        guard captures_recording_timeline_viewport_zoom_at_v1(raw, factor, anchorRatio, &output) else {
            return self
        }
        return NativeRecordingTimelineViewport(raw: output)
    }

    func zoomAround(timeMilliseconds: Double, factor: Double) -> NativeRecordingTimelineViewport {
        var output = CapturesRecordingTimelineViewport()
        guard captures_recording_timeline_viewport_zoom_around_time_v1(raw, factor, timeMilliseconds, &output) else {
            return self
        }
        return NativeRecordingTimelineViewport(raw: output)
    }

    func panned(by deltaMilliseconds: Double) -> NativeRecordingTimelineViewport {
        var output = CapturesRecordingTimelineViewport()
        guard captures_recording_timeline_viewport_pan_v1(raw, deltaMilliseconds, &output) else {
            return self
        }
        return NativeRecordingTimelineViewport(raw: output)
    }

    func pannedToStart(_ start: Double) -> NativeRecordingTimelineViewport {
        NativeRecordingTimelineViewport(startMilliseconds: start, spanMilliseconds: spanMilliseconds,
                                        durationMilliseconds: durationMilliseconds)
    }

    func ensuringVisible(_ timeMilliseconds: Double) -> NativeRecordingTimelineViewport {
        var output = CapturesRecordingTimelineViewport()
        guard captures_recording_timeline_viewport_ensure_visible_v1(raw, timeMilliseconds, &output) else {
            return self
        }
        return NativeRecordingTimelineViewport(raw: output)
    }

    func followingPlayhead(_ timeMilliseconds: Double) -> NativeRecordingTimelineViewport {
        var output = CapturesRecordingTimelineViewport()
        guard captures_recording_timeline_viewport_follow_playhead_v1(raw, timeMilliseconds, &output) else {
            return self
        }
        return NativeRecordingTimelineViewport(raw: output)
    }

    func ratio(milliseconds: Double) -> Double? {
        var output = 0.0
        guard captures_recording_timeline_viewport_ratio_v1(raw, milliseconds, &output) else {
            return nil
        }
        return output
    }

    func time(atX x: Double, trackLeft: Double, trackWidth: Double) -> Double? {
        var output = 0.0
        guard captures_recording_timeline_viewport_time_at_x_v1(raw, x, trackLeft, trackWidth, &output) else {
            return nil
        }
        return output
    }
}

enum NativeRecordingTimeline {
    static func ratio(milliseconds: Double, durationMilliseconds: Double) -> Double? {
        var output = 0.0
        guard captures_recording_timeline_ratio_v1(milliseconds, durationMilliseconds,
                                                    &output) else { return nil }
        return output
    }

    static func time(atX x: Double, trackLeft: Double, trackWidth: Double,
                     durationMilliseconds: Double) -> Double? {
        var output = 0.0
        guard captures_recording_timeline_time_at_x_v1(x, trackLeft, trackWidth,
                                                       durationMilliseconds, &output) else { return nil }
        return output
    }

    static func frameStepMilliseconds(sourceFramesPerSecond: UInt16?) -> UInt64 {
        captures_recording_timeline_frame_step_ms_v1(sourceFramesPerSecond ?? 0)
    }
}

final class NativeRecordingEditorFrame {
    private let handle: OpaquePointer
    init(handle: OpaquePointer) { self.handle = handle }
    deinit { captures_recording_editor_frame_free_v1(handle) }

    func image(opaque: Bool = false) throws -> CGImage {
        var pixels = CapturesRegionPixels()
        guard captures_recording_editor_frame_pixels_v1(handle, &pixels),
              let data = pixels.data, pixels.width > 0, pixels.height > 0 else {
            throw AppBridgeError.invalidResponse
        }
        let retained = Unmanaged.passRetained(self)
        guard let provider = CGDataProvider(dataInfo: retained.toOpaque(), data: data,
            size: pixels.length, releaseData: { info, _, _ in
                if let info { Unmanaged<NativeRecordingEditorFrame>.fromOpaque(info).release() }
            }) else {
            retained.release(); throw AppBridgeError.invalidResponse
        }
        let alphaInfo: CGImageAlphaInfo = opaque ? .noneSkipLast : .last
        guard let image = CGImage(width: Int(pixels.width), height: Int(pixels.height),
            bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: pixels.bytes_per_row,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: alphaInfo.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        else { throw AppBridgeError.invalidResponse }
        return image
    }
}

final class NativeRecordingEditorPlayback {
    private let handle: OpaquePointer
    private let isOpaque: Bool
    let metadata: RecordingPlaybackMetadata

    init?(handle: OpaquePointer, metadata: [String: Any], audioEnabled: Bool, isOpaque: Bool = false) {
        guard let start = (metadata["start_position_ms"] as? NSNumber)?.uint64Value,
              let width = (metadata["width"] as? NSNumber)?.uint32Value,
              let height = (metadata["height"] as? NSNumber)?.uint32Value,
              let framesPerSecond = (metadata["frames_per_second"] as? NSNumber)?.uint16Value,
              width > 0, height > 0, framesPerSecond > 0, framesPerSecond <= 120 else { return nil }
        self.handle = handle
        self.isOpaque = isOpaque
        self.metadata = RecordingPlaybackMetadata(startPositionMilliseconds: start,
                                                  width: width, height: height,
                                                  framesPerSecond: framesPerSecond,
                                                  audioEnabled: audioEnabled)
    }

    deinit { captures_recording_editor_playback_free_v1(handle) }

    func nextFrame() throws -> RecordingPlaybackImage? {
        var response: UnsafeMutablePointer<CChar>?
        let handle = captures_recording_editor_playback_next_v1(self.handle, &response)
        defer { captures_settings_free_v1(response) }
        guard let response else {
            captures_recording_editor_frame_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let value: [String: Any]
        do { value = try AppBridge.decode(Data(bytes: response, count: strlen(response))) }
        catch {
            captures_recording_editor_frame_free_v1(handle)
            throw error
        }
        guard let eof = value["eof"] as? Bool else {
            captures_recording_editor_frame_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        if eof {
            captures_recording_editor_frame_free_v1(handle)
            guard handle == nil else { throw AppBridgeError.invalidResponse }
            return nil
        }
        guard let handle,
              let position = (value["position_ms"] as? NSNumber)?.uint64Value else {
            captures_recording_editor_frame_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let frame = NativeRecordingEditorFrame(handle: handle)
        let image = try frame.image(opaque: isOpaque)
        guard image.width == Int(metadata.width), image.height == Int(metadata.height) else {
            throw AppBridgeError.invalidResponse
        }
        return RecordingPlaybackImage(positionMilliseconds: position, image: image)
    }
}

final class NativeRecordingEditorThumbnails {
    private let handle: OpaquePointer
    private let isOpaque: Bool
    let frameCount: UInt32
    let frameWidth: UInt32
    let frameHeight: UInt32
    let spriteWidth: UInt32
    let spriteHeight: UInt32
    let startMilliseconds: UInt64
    let spanMilliseconds: UInt64

    init?(handle: OpaquePointer, metadata: [String: Any], isOpaque: Bool = false) {
        guard let frameCount = (metadata["frame_count"] as? NSNumber)?.uint32Value,
              let frameWidth = (metadata["frame_width"] as? NSNumber)?.uint32Value,
              let frameHeight = (metadata["frame_height"] as? NSNumber)?.uint32Value,
              let spriteWidth = (metadata["sprite_width"] as? NSNumber)?.uint32Value,
              let spriteHeight = (metadata["sprite_height"] as? NSNumber)?.uint32Value,
              frameCount > 0, frameWidth > 0, frameHeight > 0,
              spriteWidth == frameCount * frameWidth, spriteHeight == frameHeight else { return nil }
        self.handle = handle; self.isOpaque = isOpaque; self.frameCount = frameCount
        self.frameWidth = frameWidth; self.frameHeight = frameHeight
        self.spriteWidth = spriteWidth; self.spriteHeight = spriteHeight
        startMilliseconds = (metadata["start_ms"] as? NSNumber)?.uint64Value ?? 0
        spanMilliseconds = (metadata["span_ms"] as? NSNumber)?.uint64Value ?? 0
    }

    deinit { captures_recording_editor_thumbnails_free_v1(handle) }

    func image(opaque: Bool? = nil) throws -> CGImage {
        var pixels = CapturesRegionPixels()
        guard captures_recording_editor_thumbnails_pixels_v1(handle, &pixels),
              let data = pixels.data,
              pixels.width == spriteWidth, pixels.height == spriteHeight,
              pixels.bytes_per_row == Int(spriteWidth) * 4,
              pixels.length == pixels.bytes_per_row * Int(spriteHeight) else {
            throw AppBridgeError.invalidResponse
        }
        let retained = Unmanaged.passRetained(self)
        guard let provider = CGDataProvider(dataInfo: retained.toOpaque(), data: data,
            size: pixels.length, releaseData: { info, _, _ in
                if let info { Unmanaged<NativeRecordingEditorThumbnails>.fromOpaque(info).release() }
            }) else {
            retained.release(); throw AppBridgeError.invalidResponse
        }
        let alphaInfo: CGImageAlphaInfo = (opaque ?? isOpaque) ? .noneSkipLast : .last
        guard let image = CGImage(width: Int(spriteWidth), height: Int(spriteHeight),
            bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: pixels.bytes_per_row,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: alphaInfo.rawValue),
            provider: provider, decode: nil, shouldInterpolate: true, intent: .defaultIntent)
        else { throw AppBridgeError.invalidResponse }
        return image
    }
}

final class NativeRecordingEditorCancel {
    let handle: OpaquePointer
    private let lock = NSLock()
    private var cancelled = false
    var isCancelled: Bool {
        lock.lock(); defer { lock.unlock() }
        return cancelled
    }
    init?() {
        guard let handle = captures_recording_editor_cancel_create_v1() else { return nil }
        self.handle = handle
    }
    func cancel() {
        lock.lock(); cancelled = true; lock.unlock()
        captures_recording_editor_cancel_v1(handle)
    }
    deinit { captures_recording_editor_cancel_free_v1(handle) }
}

private final class RecordingEditorProgressSink {
    let progress: (RecordingEditorProgress) -> Void
    init(_ progress: @escaping (RecordingEditorProgress) -> Void) { self.progress = progress }
}

private func recordingEditorProgressCallback(_ context: UnsafeMutableRawPointer?,
                                             _ json: UnsafePointer<CChar>?) {
    guard let context, let json,
          let value = try? JSONSerialization.jsonObject(with: Data(bytes: json, count: strlen(json)))
            as? [String: Any],
          let progress = RecordingEditorProgress(value) else { return }
    let sink = Unmanaged<RecordingEditorProgressSink>.fromOpaque(context).takeUnretainedValue()
    DispatchQueue.main.async { sink.progress(progress) }
}

final class NativeRecordingEditorSession {
    private let handle: OpaquePointer
    private let isOpaque: Bool
    private init(handle: OpaquePointer, isOpaque: Bool) {
        self.handle = handle
        self.isOpaque = isOpaque
    }
    deinit { captures_recording_editor_free_v1(handle) }

    static func open(historyRoot: String, artifactID: String,
                     tools: NativeMediaTools) throws -> (NativeRecordingEditorSession, RecordingEditorPresentation) {
        let request: [String: Any] = ["history_root": historyRoot, "artifact_id": artifactID,
                                      "ffmpeg": tools.ffmpeg, "ffprobe": tools.ffprobe]
        let data = try JSONSerialization.data(withJSONObject: request, options: [.sortedKeys])
        var response: UnsafeMutablePointer<CChar>?
        let handle = String(decoding: data, as: UTF8.self).withCString {
            captures_recording_editor_open_v1($0, &response)
        }
        defer { captures_settings_free_v1(response) }
        guard let response else {
            captures_recording_editor_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let value: [String: Any]
        do { value = try AppBridge.decode(Data(bytes: response, count: strlen(response))) }
        catch { captures_recording_editor_free_v1(handle); throw error }
        guard let handle, let snapshot = NativeRecordingEditorSnapshot(value) else {
            captures_recording_editor_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let isOpaque = (snapshot.source["mime_type"] as? String) != "image/gif"
        let session = NativeRecordingEditorSession(handle: handle, isOpaque: isOpaque)
        let richSnapshot = session.snapshotV2() ?? snapshot
        let frame = try session.presentation(richSnapshot)
        return (session, RecordingEditorPresentation(snapshot: frame.snapshot,
            image: frame.image, originalSavePath: try session.originalSavePath()))
    }

    private func snapshotV2() -> NativeRecordingEditorSnapshot? {
        guard let response = "{\"operation\":\"snapshot\"}".withCString({
            captures_recording_editor_request_v2(handle, $0)
        }) else { return nil }
        defer { captures_settings_free_v1(response) }
        guard let value = try? AppBridge.decode(Data(bytes: response, count: strlen(response))) else {
            return nil
        }
        return NativeRecordingEditorSnapshot(value)
    }

    private func originalSavePath() throws -> String? {
        guard let response = captures_recording_editor_original_save_path_v1(handle) else {
            throw AppBridgeError.invalidResponse
        }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let path = result["path"], path is NSNull || path is String else {
            throw AppBridgeError.invalidResponse
        }
        return path as? String
    }

    func request(_ object: [String: Any]) throws -> RecordingEditorPresentation {
        let data = try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys])
        let response = String(decoding: data, as: UTF8.self).withCString {
            captures_recording_editor_request_v2(handle, $0)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let value = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let snapshot = NativeRecordingEditorSnapshot(value) else {
            throw AppBridgeError.invalidResponse
        }
        return try presentation(snapshot)
    }

    func estimate(cancel: NativeRecordingEditorCancel) throws -> RecordingEditorEstimate {
        guard let response = captures_recording_editor_estimate_v2(handle, cancel.handle) else {
            throw AppBridgeError.invalidResponse
        }
        defer { captures_settings_free_v1(response) }
        let value = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let bytes = value["size_bytes"] as? NSNumber,
              let exact = value["exact"] as? Bool else { throw AppBridgeError.invalidResponse }
        return RecordingEditorEstimate(sizeBytes: bytes.uint64Value, exact: exact)
    }

    func comparison(cancel: NativeRecordingEditorCancel) throws -> RecordingEditorComparison {
        var response: UnsafeMutablePointer<CChar>?
        let owner = captures_recording_editor_comparison_v1(handle, cancel.handle, &response)
        defer {
            captures_settings_free_v1(response)
            captures_recording_editor_comparison_free_v1(owner)
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        let value = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let owner, value["basis"] as? String == "accepted_preview_first_attempt",
              let revision = (value["revision"] as? NSNumber)?.uint64Value,
              let position = (value["position_ms"] as? NSNumber)?.uint64Value,
              let export = value["export"] as? [String: Any],
              let width = (value["width"] as? NSNumber)?.intValue,
              let height = (value["height"] as? NSNumber)?.intValue else {
            throw AppBridgeError.invalidResponse
        }
        guard let afterOwner = captures_recording_editor_comparison_after_frame_v1(owner) else {
            throw AppBridgeError.invalidResponse
        }
        let after = NativeRecordingEditorFrame(handle: afterOwner)
        let afterOpaque = (export["format"] as? String) != "gif"
        let afterImage = try after.image(opaque: afterOpaque)
        guard afterImage.width == width, afterImage.height == height else {
            throw AppBridgeError.invalidResponse
        }
        return RecordingEditorComparison(revision: revision, positionMilliseconds: position,
                                         export: export, after: afterImage)
    }

    func playback(positionMilliseconds: UInt64, soundEnabled: Bool,
                  cancel: NativeRecordingEditorCancel) throws -> NativeRecordingEditorPlayback {
        var response: UnsafeMutablePointer<CChar>?
        let handle = soundEnabled
            ? captures_recording_editor_playback_open_v2(
                self.handle, positionMilliseconds, cancel.handle, &response)
            : captures_recording_editor_playback_open_v1(
                self.handle, positionMilliseconds, cancel.handle, &response)
        return try playbackStream(handle: handle, response: response, soundEnabled: soundEnabled)
    }

    /// One gapless Loop preview stream: while `loop` is enabled when a lap
    /// ends, the same stream continues at the accepted trim start without
    /// reopening its decoders or audio device.
    func playback(positionMilliseconds: UInt64, soundEnabled: Bool,
                  loop: RecordingPlaybackLoopControl,
                  playbackRate: Double = 1.0,
                  cancel: NativeRecordingEditorCancel) throws -> NativeRecordingEditorPlayback {
        var response: UnsafeMutablePointer<CChar>?
        let handle = captures_recording_editor_playback_open_v4(
            self.handle, positionMilliseconds, soundEnabled, loop.handle, playbackRate,
            cancel.handle, &response)
        return try playbackStream(handle: handle, response: response, soundEnabled: soundEnabled)
    }

    private func playbackStream(handle: OpaquePointer?, response: UnsafeMutablePointer<CChar>?,
                                soundEnabled: Bool) throws -> NativeRecordingEditorPlayback {
        defer { captures_settings_free_v1(response) }
        guard let response else {
            captures_recording_editor_playback_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let metadata: [String: Any]
        do { metadata = try AppBridge.decode(Data(bytes: response, count: strlen(response))) }
        catch {
            captures_recording_editor_playback_free_v1(handle)
            throw error
        }
        let audioEnabled: Bool
        if soundEnabled {
            guard let value = metadata["audio_enabled"] as? Bool else {
                captures_recording_editor_playback_free_v1(handle)
                throw AppBridgeError.invalidResponse
            }
            audioEnabled = value
        } else {
            audioEnabled = false
        }
        guard let handle,
              let playback = NativeRecordingEditorPlayback(handle: handle, metadata: metadata,
                                                            audioEnabled: audioEnabled,
                                                            isOpaque: isOpaque) else {
            captures_recording_editor_playback_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        return playback
    }

    func sourceFrame(cancel: NativeRecordingEditorCancel) throws -> RecordingSourceImage {
        var response: UnsafeMutablePointer<CChar>?
        let handle = captures_recording_editor_source_frame_v1(self.handle, cancel.handle,
                                                                &response)
        defer { captures_settings_free_v1(response) }
        guard let response else {
            captures_recording_editor_frame_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let value: [String: Any]
        do { value = try AppBridge.decode(Data(bytes: response, count: strlen(response))) }
        catch {
            captures_recording_editor_frame_free_v1(handle)
            throw error
        }
        guard let handle,
              let position = (value["position_ms"] as? NSNumber)?.uint64Value,
              let width = (value["width"] as? NSNumber)?.intValue,
              let height = (value["height"] as? NSNumber)?.intValue,
              width > 0, height > 0 else {
            captures_recording_editor_frame_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let frame = NativeRecordingEditorFrame(handle: handle)
        let image = try frame.image(opaque: isOpaque)
        guard image.width == width, image.height == height else {
            throw AppBridgeError.invalidResponse
        }
        return RecordingSourceImage(positionMilliseconds: position, image: image)
    }

    func thumbnails(cancel: NativeRecordingEditorCancel) throws -> NativeRecordingEditorThumbnails {
        var response: UnsafeMutablePointer<CChar>?
        let handle = captures_recording_editor_thumbnails_v1(self.handle, cancel.handle, &response)
        return try thumbnailsResult(handle: handle, response: response)
    }

    func thumbnailsRange(startMilliseconds: UInt64, spanMilliseconds: UInt64,
                         cancel: NativeRecordingEditorCancel) throws -> NativeRecordingEditorThumbnails {
        var response: UnsafeMutablePointer<CChar>?
        let handle = captures_recording_editor_thumbnails_range_v1(
            self.handle, startMilliseconds, spanMilliseconds, cancel.handle, &response)
        return try thumbnailsResult(handle: handle, response: response)
    }

    private func thumbnailsResult(handle: OpaquePointer?,
                                  response: UnsafeMutablePointer<CChar>?) throws -> NativeRecordingEditorThumbnails {
        defer { captures_settings_free_v1(response) }
        guard let response else {
            captures_recording_editor_thumbnails_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        let metadata: [String: Any]
        do { metadata = try AppBridge.decode(Data(bytes: response, count: strlen(response))) }
        catch {
            captures_recording_editor_thumbnails_free_v1(handle)
            throw error
        }
        guard let handle,
              let thumbnails = NativeRecordingEditorThumbnails(handle: handle, metadata: metadata,
                                                                isOpaque: isOpaque) else {
            captures_recording_editor_thumbnails_free_v1(handle)
            throw AppBridgeError.invalidResponse
        }
        return thumbnails
    }

    func save(destination: String, export: [String: Any], cancel: NativeRecordingEditorCancel,
              progress: @escaping (RecordingEditorProgress) -> Void) throws -> RecordingEditorSaveResult {
        let data = try JSONSerialization.data(withJSONObject: ["destination": destination,
                                                                 "export": export], options: [.sortedKeys])
        let sink = RecordingEditorProgressSink(progress)
        let response = withExtendedLifetime(sink) {
            String(decoding: data, as: UTF8.self).withCString {
                captures_recording_editor_save_new_v1(handle, $0, cancel.handle,
                    recordingEditorProgressCallback,
                    Unmanaged.passUnretained(sink).toOpaque())
            }
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let value = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let status = value["status"] as? String,
              let path = value["path"] as? String, !path.isEmpty else {
            throw AppBridgeError.invalidResponse
        }
        if status == "saved" { return .saved(path: path) }
        guard status == "saved_without_history", let warning = value["warning"] as? String else {
            throw AppBridgeError.invalidResponse
        }
        return .savedWithoutHistory(path: path, warning: warning)
    }

    func replaceOriginal(destination: String? = nil, cancel: NativeRecordingEditorCancel,
                         progress: @escaping (RecordingEditorProgress) -> Void) throws
        -> RecordingReplaceResult {
        let sink = RecordingEditorProgressSink(progress)
        let response: UnsafeMutablePointer<CChar>? = withExtendedLifetime(sink) {
            if let destination {
                return destination.withCString {
                    captures_recording_editor_replace_original_v2(
                        handle, $0, cancel.handle, recordingEditorProgressCallback,
                        Unmanaged.passUnretained(sink).toOpaque())
                }
            } else {
                return captures_recording_editor_replace_original_v1(
                    handle, cancel.handle, recordingEditorProgressCallback,
                    Unmanaged.passUnretained(sink).toOpaque())
            }
        }
        guard let response else {
            throw RecordingReplaceError(message: "No replacement result was returned.",
                                        requiresReopen: true)
        }
        defer { captures_settings_free_v1(response) }
        guard let envelope = try? JSONSerialization.jsonObject(
            with: Data(bytes: response, count: strlen(response))) as? [String: Any],
              let ok = envelope["ok"] as? Bool else {
            throw RecordingReplaceError(message: "Replacement result was invalid.",
                                        requiresReopen: true)
        }
        guard ok else {
            throw RecordingReplaceError(message: envelope["error"] as? String ?? "Replacement failed.",
                                        requiresReopen: envelope["requires_reopen"] as? Bool ?? true)
        }
        guard let result = envelope["result"] as? [String: Any],
              let replacement = result["replacement"] as? [String: Any],
              replacement["status"] as? String == "replaced",
              let path = replacement["path"] as? String, !path.isEmpty,
              let value = result["snapshot"] as? [String: Any],
              let snapshot = NativeRecordingEditorSnapshot(value),
              let frame = try? presentation(snapshot) else {
            throw RecordingReplaceError(message: "Replacement completed but its new frame could not be loaded.",
                                        requiresReopen: true)
        }
        return RecordingReplaceResult(path: path, presentation: frame)
    }

    private func presentation(_ snapshot: NativeRecordingEditorSnapshot) throws
        -> RecordingEditorPresentation {
        guard let handle = captures_recording_editor_frame_v1(handle) else {
            throw AppBridgeError.invalidResponse
        }
        let frame = NativeRecordingEditorFrame(handle: handle)
        return RecordingEditorPresentation(snapshot: snapshot, image: try frame.image(opaque: isOpaque))
    }
}

protocol RecordingEditorWorking: AnyObject {
    func open(historyRoot: String, artifactID: String,
              completion: @escaping (Result<RecordingEditorPresentation, Error>) -> Void)
    func request(_ object: [String: Any],
                 completion: @escaping (Result<RecordingEditorPresentation, Error>) -> Void)
    func estimate(cancel: NativeRecordingEditorCancel,
                  completion: @escaping (Result<RecordingEditorEstimate, Error>) -> Void)
    func comparison(cancel: NativeRecordingEditorCancel,
                    completion: @escaping (Result<RecordingEditorComparison, Error>) -> Void)
    func playback(positionMilliseconds: UInt64, loopStartMilliseconds: UInt64,
                  soundEnabled: Bool, playbackRate: Double,
                  loop: RecordingPlaybackLoopControl, cancel: NativeRecordingEditorCancel,
                  started: @escaping (RecordingPlaybackMetadata) -> Void,
                  frame: @escaping (RecordingPlaybackImage) -> Void,
                  completion: @escaping (Result<RecordingPlaybackCompletion, Error>) -> Void)
    func sourceFrame(cancel: NativeRecordingEditorCancel,
                     completion: @escaping (Result<RecordingSourceImage, Error>) -> Void)
    func thumbnails(cancel: NativeRecordingEditorCancel,
                    completion: @escaping (Result<CGImage, Error>) -> Void)
    func thumbnailsRange(startMilliseconds: UInt64, spanMilliseconds: UInt64,
                         cancel: NativeRecordingEditorCancel,
                         completion: @escaping (Result<RecordingTimelineRangeImage, Error>) -> Void)
    func save(destination: String, export: [String: Any], cancel: NativeRecordingEditorCancel,
              progress: @escaping (RecordingEditorProgress) -> Void,
              completion: @escaping (Result<RecordingEditorSaveResult, Error>) -> Void)
    func replaceOriginal(destination: String, cancel: NativeRecordingEditorCancel,
                         progress: @escaping (RecordingEditorProgress) -> Void,
                         completion: @escaping (Result<RecordingReplaceResult, Error>) -> Void)
    func close()
}

extension RecordingEditorWorking {
    func playback(positionMilliseconds: UInt64, loopStartMilliseconds: UInt64,
                  soundEnabled: Bool,
                  loop: RecordingPlaybackLoopControl, cancel: NativeRecordingEditorCancel,
                  started: @escaping (RecordingPlaybackMetadata) -> Void,
                  frame: @escaping (RecordingPlaybackImage) -> Void,
                  completion: @escaping (Result<RecordingPlaybackCompletion, Error>) -> Void) {
        playback(positionMilliseconds: positionMilliseconds,
                 loopStartMilliseconds: loopStartMilliseconds,
                 soundEnabled: soundEnabled, playbackRate: 1.0, loop: loop, cancel: cancel,
                 started: started, frame: frame, completion: completion)
    }
}

final class RecordingEditorWorker: RecordingEditorWorking {
    private static let inFlight = DispatchGroup()
    private let queue = DispatchQueue(label: "es.captures.native.recording-editor",
                                      qos: .userInitiated)
    private final class Storage { var session: NativeRecordingEditorSession? }
    private let storage = Storage()

    deinit {
        let storage = storage
        let queue = queue
        queue.async { storage.session = nil }
    }

    private func enqueue(_ work: @escaping () -> Void) {
        Self.inFlight.enter()
        queue.async {
            defer { Self.inFlight.leave() }
            work()
        }
    }

    func open(historyRoot: String, artifactID: String,
              completion: @escaping (Result<RecordingEditorPresentation, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result { () throws -> RecordingEditorPresentation in
                storage.session = nil
                let opened = try NativeRecordingEditorSession.open(historyRoot: historyRoot,
                    artifactID: artifactID, tools: NativeMediaTools.locate())
                storage.session = opened.0; return opened.1
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func request(_ object: [String: Any],
                 completion: @escaping (Result<RecordingEditorPresentation, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result {
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                return try session.request(object)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func estimate(cancel: NativeRecordingEditorCancel,
                  completion: @escaping (Result<RecordingEditorEstimate, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result {
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                return try session.estimate(cancel: cancel)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func comparison(cancel: NativeRecordingEditorCancel,
                    completion: @escaping (Result<RecordingEditorComparison, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result {
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                return try session.comparison(cancel: cancel)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func playback(positionMilliseconds: UInt64, loopStartMilliseconds: UInt64,
                  soundEnabled: Bool, playbackRate: Double,
                  loop: RecordingPlaybackLoopControl, cancel: NativeRecordingEditorCancel,
                  started: @escaping (RecordingPlaybackMetadata) -> Void,
                  frame: @escaping (RecordingPlaybackImage) -> Void,
                  completion: @escaping (Result<RecordingPlaybackCompletion, Error>) -> Void) {
        let delivery = RecordingPlaybackDelivery(shouldDiscardFrames: { cancel.isCancelled },
            frame: frame) { result in
                completion(cancel.isCancelled ? .success(.cancelled) : result)
            }
        let storage = storage
        enqueue {
            let result: Result<RecordingPlaybackCompletion, Error>
            do {
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                // One shared stream plays every Loop lap: Rust pre-rolls the
                // next lap at the accepted trim start (loopStartMilliseconds)
                // and keeps one audio device and clock, so the wrap is
                // gapless. It ends after the lap in which Loop is turned off
                // and never restarts a lap without frames.
                let playback = try session.playback(positionMilliseconds: positionMilliseconds,
                                                    soundEnabled: soundEnabled, loop: loop,
                                                    playbackRate: playbackRate,
                                                    cancel: cancel)
                let metadata = playback.metadata
                DispatchQueue.main.async { started(metadata) }
                var frameCount = 0
                while let value = try playback.nextFrame() {
                    frameCount += 1; delivery.offer(value)
                }
                if cancel.isCancelled {
                    result = .success(.cancelled)
                } else if frameCount == 0 {
                    result = .success(.empty)
                } else {
                    result = .success(.eof)
                }
            } catch {
                result = .failure(error)
            }
            delivery.finish(result)
        }
    }

    func sourceFrame(cancel: NativeRecordingEditorCancel,
                     completion: @escaping (Result<RecordingSourceImage, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result {
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                return try session.sourceFrame(cancel: cancel)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func thumbnails(cancel: NativeRecordingEditorCancel,
                    completion: @escaping (Result<CGImage, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result {
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                return try session.thumbnails(cancel: cancel).image()
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func thumbnailsRange(startMilliseconds: UInt64, spanMilliseconds: UInt64,
                         cancel: NativeRecordingEditorCancel,
                         completion: @escaping (Result<RecordingTimelineRangeImage, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result { () throws -> RecordingTimelineRangeImage in
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                let thumbnails = try session.thumbnailsRange(startMilliseconds: startMilliseconds,
                                                             spanMilliseconds: spanMilliseconds,
                                                             cancel: cancel)
                return RecordingTimelineRangeImage(startMilliseconds: thumbnails.startMilliseconds,
                                                   spanMilliseconds: thumbnails.spanMilliseconds,
                                                   image: try thumbnails.image())
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func save(destination: String, export: [String: Any], cancel: NativeRecordingEditorCancel,
              progress: @escaping (RecordingEditorProgress) -> Void,
              completion: @escaping (Result<RecordingEditorSaveResult, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result {
                guard let session = storage.session else {
                    throw AppBridgeError.backend("The recording editor is closed.")
                }
                return try session.save(destination: destination, export: export,
                                        cancel: cancel, progress: progress)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func replaceOriginal(destination: String, cancel: NativeRecordingEditorCancel,
                         progress: @escaping (RecordingEditorProgress) -> Void,
                         completion: @escaping (Result<RecordingReplaceResult, Error>) -> Void) {
        let storage = storage
        enqueue {
            let result = Result {
                guard let session = storage.session else {
                    throw RecordingReplaceError(message: "The recording editor is closed.",
                                                requiresReopen: true)
                }
                return try session.replaceOriginal(destination: destination, cancel: cancel, progress: progress)
            }
            DispatchQueue.main.async { completion(result) }
        }
    }

    func close() {
        let storage = storage
        enqueue { storage.session = nil }
    }
    static func flush() { inFlight.wait() }
}

final class RecordingPlaybackDelivery: @unchecked Sendable {
    private let lock = NSLock()
    private let shouldDiscardFrames: () -> Bool
    private let frame: (RecordingPlaybackImage) -> Void
    private let completion: (Result<RecordingPlaybackCompletion, Error>) -> Void
    private var latest: RecordingPlaybackImage?
    private var terminal: Result<RecordingPlaybackCompletion, Error>?
    private var scheduled = false

    init(shouldDiscardFrames: @escaping () -> Bool,
         frame: @escaping (RecordingPlaybackImage) -> Void,
         completion: @escaping (Result<RecordingPlaybackCompletion, Error>) -> Void) {
        self.shouldDiscardFrames = shouldDiscardFrames
        self.frame = frame; self.completion = completion
    }

    func offer(_ value: RecordingPlaybackImage) {
        lock.lock()
        guard terminal == nil else { lock.unlock(); return }
        latest = value
        scheduleLocked()
        lock.unlock()
    }

    func finish(_ result: Result<RecordingPlaybackCompletion, Error>) {
        lock.lock()
        guard terminal == nil else { lock.unlock(); return }
        if shouldDiscardFrames() { latest = nil }
        terminal = result
        scheduleLocked()
        lock.unlock()
    }

    private func scheduleLocked() {
        guard !scheduled else { return }
        scheduled = true
        DispatchQueue.main.async { [self] in drain() }
    }

    private func drain() {
        lock.lock()
        if shouldDiscardFrames() { latest = nil }
        let next = latest
        latest = nil
        let result = next == nil ? terminal : nil
        if result != nil { terminal = nil }
        let again = latest != nil || terminal != nil
        if !again { scheduled = false }
        lock.unlock()

        if let next { frame(next) }
        if let result { completion(result) }
        if again { DispatchQueue.main.async { [self] in drain() } }
    }
}

/// Shipping recording-editor copy shared with the wgpu host
/// (`captures_recording_editor_ui_v1`). Pure and UI-thread safe.
enum RecordingEditorCopy {
    struct Choice: Equatable {
        let value: String
        let label: String
        let description: String
    }

    struct Estimate: Equatable {
        let label: String
        let muted: Bool
        let deltaLabel: String?
        let deltaSmaller: Bool
    }

    struct PlaybackSpeeds: Equatable {
        let speeds: [Double]
        let defaultIndex: Int
        let mutedNote: String
        let choices: [Choice]
    }

    struct TimelineTick: Equatable {
        let timeMilliseconds: Double
        let ratio: Double
        let major: Bool
        let label: String?
    }

    struct TimelineRuler: Equatable {
        let ticks: [TimelineTick]
        let zoomLabel: String
    }

    static let playbackSpeeds: PlaybackSpeeds = {
        let fallbackSpeeds = [0.05, 0.1, 0.15, 0.2, 0.25, 0.35, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0]
        let fallbackChoices = fallbackSpeeds.map { rate -> Choice in
            let label = rate == 1.0 ? "1×" : "\(rate)×"
            let description = rate < 0.5 ? "Muted" : (rate == 1.0 ? "Normal" : "")
            return Choice(value: "\(rate)", label: label, description: description)
        }
        guard let value = request(["operation": "playback_speeds"]) else {
            return PlaybackSpeeds(speeds: fallbackSpeeds, defaultIndex: 8,
                                  mutedNote: "Audio muted below 0.5×", choices: fallbackChoices)
        }
        let speeds = (value["speeds"] as? [NSNumber])?.map { $0.doubleValue } ?? fallbackSpeeds
        let defaultIndex = (value["default_index"] as? NSNumber)?.intValue ?? 8
        let mutedNote = value["muted_note"] as? String ?? "Audio muted below 0.5×"
        let choices = (value["choices"] as? [[String: Any]])?.map {
            Choice(value: $0["value"] as? String ?? "",
                   label: $0["label"] as? String ?? "",
                   description: $0["description"] as? String ?? "")
        } ?? fallbackChoices
        return PlaybackSpeeds(speeds: speeds.isEmpty ? fallbackSpeeds : speeds,
                              defaultIndex: max(0, min(defaultIndex, max(0, speeds.count - 1))),
                              mutedNote: mutedNote,
                              choices: choices.isEmpty ? fallbackChoices : choices)
    }()

    static func preciseTime(_ milliseconds: UInt64) -> String {
        // Matches `captures_app::recording_timeline::format_precise_time` exactly.
        let totalSeconds = milliseconds / 1_000
        let ms = milliseconds % 1_000
        let hours = totalSeconds / 3_600
        let minutes = (totalSeconds % 3_600) / 60
        let seconds = totalSeconds % 60
        if hours > 0 {
            return String(format: "%llu:%02llu:%02llu.%03llu", hours, minutes, seconds, ms)
        }
        return String(format: "%llu:%02llu.%03llu", minutes, seconds, ms)
    }

    static func timelineTicks(viewport: NativeRecordingTimelineViewport,
                              trackWidth: Double) -> TimelineRuler {
        guard let value = request([
            "operation": "timeline_ticks",
            "start_ms": viewport.startMilliseconds,
            "span_ms": viewport.spanMilliseconds,
            "duration_ms": viewport.durationMilliseconds,
            "track_width": trackWidth,
        ]) else {
            return TimelineRuler(ticks: [], zoomLabel: "1×")
        }
        let ticks = (value["ticks"] as? [[String: Any]])?.compactMap { entry -> TimelineTick? in
            guard let time = (entry["time_ms"] as? NSNumber)?.doubleValue,
                  let ratio = (entry["ratio"] as? NSNumber)?.doubleValue,
                  let major = entry["major"] as? Bool else { return nil }
            return TimelineTick(timeMilliseconds: time, ratio: ratio, major: major,
                                label: entry["label"] as? String)
        } ?? []
        let zoomLabel = value["zoom_label"] as? String ?? "1×"
        return TimelineRuler(ticks: ticks, zoomLabel: zoomLabel)
    }

    static func request(_ object: [String: Any]) -> [String: Any]? {
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return nil }
        let pointer: UnsafeMutablePointer<CChar>? = String(decoding: data, as: UTF8.self).withCString {
            captures_recording_editor_ui_v1($0)
        }
        guard let pointer else { return nil }
        defer { captures_settings_free_v1(pointer) }
        return try? AppBridge.decode(Data(bytes: pointer, count: strlen(pointer)))
    }

    static func title(mimeType: String) -> String {
        request(["operation": "title", "mime_type": mimeType])?["title"] as? String
            ?? "Edit recording"
    }

    static func initialOutputFormat(mimeType: String, preferredFormat: String) -> String {
        request(["operation": "initial_output_format", "mime_type": mimeType,
                 "preferred_format": preferredFormat])?["format"] as? String ?? "mp4"
    }

    static func time(_ milliseconds: UInt64, duration: UInt64) -> String {
        // Matches `captures_app::recording_editor_ui::format_editor_time` exactly,
        // avoiding ~60-180 JSON FFI round-trips/sec during playback and scrubbing.
        let minutes = milliseconds / 60_000
        let seconds = (milliseconds % 60_000) / 1_000
        if duration < 60_000 {
            let ms = milliseconds % 1_000
            return String(format: "%llu:%02llu.%03llu", minutes, seconds, ms)
        }
        return String(format: "%llu:%02llu", minutes, seconds)
    }

    static func trimSummary(start: UInt64, end: UInt64, duration: UInt64) -> String {
        let value = request(["operation": "trim_summary", "start_ms": start, "end_ms": end,
                             "duration_ms": duration])
        return value?["range"] as? String ?? ""
    }

    static func fileSize(_ bytes: UInt64) -> String {
        request(["operation": "file_size", "bytes": bytes])?["label"] as? String ?? "\(bytes) B"
    }

    static func stage(_ stage: String) -> String? {
        request(["operation": "stage", "stage": stage])?["label"] as? String
    }

    static func saved(gif: Bool, sizeBytes: UInt64) -> String? {
        request(["operation": "saved", "gif": gif, "size_bytes": sizeBytes])?["message"] as? String
    }

    static func droppedFramesWarning(_ count: UInt64) -> String? {
        request(["operation": "dropped_frames", "count": count])?["warning"] as? String
    }

    static func filenameError(_ stem: String) -> String? {
        request(["operation": "filename_error", "stem": stem])?["error"] as? String
    }

    /// Shipping's footer defaults for an opened recording
    /// (`recordingUserFacingDefaults`): the original's folder and filename.
    static func saveDefaults(savedPath: String?, path: String, createdAt: String,
                             outputDirectory: String) -> (directory: String, stem: String) {
        var object: [String: Any] = ["operation": "save_defaults", "path": path,
                                     "created_at": createdAt, "output_directory": outputDirectory]
        if let savedPath { object["saved_path"] = savedPath }
        let value = request(object)
        return (value?["directory"] as? String ?? outputDirectory,
                value?["stem"] as? String ?? "Captures_recording")
    }

    /// `recordingEditedFileStem`: the `-edited` name for a new file.
    static func editedStem(_ stem: String) -> String {
        request(["operation": "edited_stem", "stem": stem])?["stem"] as? String ?? "\(stem)-edited"
    }

    /// Shared live-edit timing and shipping's WebM save error.
    static let liveTiming: (estimateDebounceMilliseconds: Int, applyDelayMilliseconds: Int,
                            webmExportError: String) = {
        let value = RecordingEditorCopy.request(["operation": "live_timing"])
        return ((value?["estimate_debounce_ms"] as? NSNumber)?.intValue ?? 600,
                (value?["apply_delay_ms"] as? NSNumber)?.intValue ?? 250,
                value?["webm_export_error"] as? String
                    ?? "media processing failed: WebM export is not available in the bundled media tools")
    }()

    /// `input` uses the shared EstimateInput keys: estimating, webm, maximum,
    /// maximum_bytes, estimate_bytes, estimate_exact, original_bytes.
    static func estimate(_ input: [String: Any]) -> Estimate {
        var object = input
        object["operation"] = "estimate"
        guard let value = request(object) else {
            return Estimate(label: "—", muted: true, deltaLabel: nil, deltaSmaller: false)
        }
        let delta = value["delta"] as? [String: Any]
        return Estimate(label: value["label"] as? String ?? "—",
                        muted: value["muted"] as? Bool ?? true,
                        deltaLabel: delta?["label"] as? String,
                        deltaSmaller: delta?["smaller"] as? Bool ?? false)
    }

    /// Menus keyed `quality_modes`, `quality_presets`, `resolutions`,
    /// `gif_frame_rates` and `gif_maximum_widths`.
    static func menus(gif: Bool, baseWidth: UInt32, baseHeight: UInt32) -> [String: [Choice]] {
        guard let value = request(["operation": "menus", "gif": gif, "base_width": baseWidth,
                                   "base_height": baseHeight]) else { return [:] }
        var menus: [String: [Choice]] = [:]
        for (key, entries) in value {
            guard let entries = entries as? [[String: Any]] else { continue }
            menus[key] = entries.map {
                Choice(value: $0["value"] as? String ?? "", label: $0["label"] as? String ?? "",
                       description: $0["description"] as? String ?? "")
            }
        }
        return menus
    }
}
