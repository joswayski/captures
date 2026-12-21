import AppKit
import AVFoundation
import CoreGraphics
import CoreMedia
import CoreVideo
import Foundation
import VideoToolbox

private struct CapturesClickRipple {
    let point: CGPoint
    let startedAt: TimeInterval
}

private final class CapturesMediaWriter {
    private let writer: AVAssetWriter
    private let videoInput: AVAssetWriterInput
    private let videoAdaptor: AVAssetWriterInputPixelBufferAdaptor
    private let audioInput: AVAssetWriterInput?
    private let outputWidth: Int
    private let outputHeight: Int
    private let sourceFrame: CGRect
    private let highlightClicks: Bool
    private let videoFrameIntervalSeconds: TimeInterval
    private let lock = NSLock()
    private let clickLock = NSLock()
    private var started = false
    private var finished = false
    private var firstTimestamp = CMTime.invalid
    private var lastTimestamp = CMTime.invalid
    private var firstFrameUptime: TimeInterval?
    private var latestVideoBuffer: CVPixelBuffer?
    /// Whether `latestVideoBuffer` is ScreenCaptureKit's own surface rather
    /// than a copy in the writer's pool.
    private var latestVideoBufferIsCaptureSurface = false
    private var latestVideoTimestamp = CMTime.invalid
    private var latestVideoGeneration: UInt64 = 0
    private var appendedVideoGeneration: UInt64 = 0
    private var videoFramesWritten: UInt64 = 0
    private var videoDrainTimer: DispatchSourceTimer?
    private var videoDrainFast = false
    private let videoDrainInterval: DispatchTimeInterval
    private static let videoHeartbeatInterval: DispatchTimeInterval = .milliseconds(250)
    private var clickMonitor: Any?
    private var clickMonitorCancelled = false
    private var clickRipples: [CapturesClickRipple] = []
    private var activity: NSObjectProtocol?
    private var droppedFramesCount: UInt64 = 0
    private(set) var failure: String?

    private static let clickRippleDuration: TimeInterval = 0.62
    /// ScreenCaptureKit delivers 4:2:0 video-range YCbCr, which the H.264
    /// encoder takes as is. BGRA made every frame a 4-byte-per-pixel copy
    /// plus a conversion inside VideoToolbox.
    static let videoPixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange

    init?(
        path: String,
        width: Int,
        height: Int,
        framesPerSecond: Int,
        hevc: Bool,
        capturesAudio: Bool,
        mono: Bool,
        highlightClicks: Bool,
        sourceX: Double,
        sourceY: Double,
        sourceWidth: Double,
        sourceHeight: Double
    ) {
        outputWidth = width
        outputHeight = height
        sourceFrame = CGRect(
            x: sourceX,
            y: sourceY,
            width: sourceWidth,
            height: sourceHeight
        )
        self.highlightClicks = highlightClicks
        videoFrameIntervalSeconds = 1.0 / Double(max(1, framesPerSecond))
        do {
            writer = try AVAssetWriter(outputURL: URL(fileURLWithPath: path), fileType: .mp4)
        } catch {
            return nil
        }
        // Fragmented MP4 writes playable indexing data throughout the segment.
        // If Captures is interrupted, recovery can salvage the latest fragment
        // instead of requiring AVAssetWriter to close the whole file cleanly.
        writer.movieFragmentInterval = CMTime(seconds: 1, preferredTimescale: 600)

        let pixelsPerSecond = Double(max(2, width)) * Double(max(2, height)) * Double(max(1, framesPerSecond))
        // Screen recordings contain sharp text and UI edges that degrade much
        // sooner than camera footage. Keep the H.264 master comfortably above
        // a delivery encode so Preserve quality has a strong source to copy.
        // The cap gives 4K at 60 FPS this full density and 4K at 120 FPS the
        // Windows/Linux recorder's 12%; faster frames also change less.
        let averageBitRate = Int(min(120_000_000, max(4_000_000, pixelsPerSecond * 0.20)))
        var compression: [String: Any] = [
            AVVideoAverageBitRateKey: averageBitRate,
            AVVideoExpectedSourceFrameRateKey: framesPerSecond,
            AVVideoMaxKeyFrameIntervalKey: max(1, framesPerSecond * 2),
            AVVideoProfileLevelKey: AVVideoProfileLevelH264HighAutoLevel,
            AVVideoAllowFrameReorderingKey: false,
        ]
        if hevc {
            // Past H.264's speed at this size and rate (Apple's hardware H.264
            // held about 79 FPS at 3456 × 2234 on an M5 Pro). HEVC with
            // speed prioritised sustains about 125 there; without the hint
            // VideoToolbox often runs it at a low-power clock near 75.
            compression[AVVideoProfileLevelKey] = kVTProfileLevel_HEVC_Main_AutoLevel as String
            compression[kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality as String] = true
        }
        let videoSettings: [String: Any] = [
            AVVideoCodecKey: hevc ? AVVideoCodecType.hevc : AVVideoCodecType.h264,
            AVVideoWidthKey: width,
            AVVideoHeightKey: height,
            AVVideoCompressionPropertiesKey: compression,
        ]
        videoInput = AVAssetWriterInput(mediaType: .video, outputSettings: videoSettings)
        videoInput.expectsMediaDataInRealTime = true
        // One frame interval, so a backpressured 240 FPS take still drains each frame.
        videoDrainInterval = .milliseconds(max(4, 1_000 / max(1, framesPerSecond)))
        let pixelBufferAttributes: [String: Any] = [
            kCVPixelBufferPixelFormatTypeKey as String: Self.videoPixelFormat,
            kCVPixelBufferWidthKey as String: width,
            kCVPixelBufferHeightKey as String: height,
            kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String: Any],
        ]
        videoAdaptor = AVAssetWriterInputPixelBufferAdaptor(
            assetWriterInput: videoInput,
            sourcePixelBufferAttributes: pixelBufferAttributes
        )
        guard writer.canAdd(videoInput) else { return nil }
        writer.add(videoInput)

        if capturesAudio {
            let audioSettings: [String: Any] = [
                AVFormatIDKey: kAudioFormatMPEG4AAC,
                AVSampleRateKey: 48_000,
                AVNumberOfChannelsKey: mono ? 1 : 2,
                AVEncoderBitRateKey: mono ? 96_000 : 128_000,
            ]
            let input = AVAssetWriterInput(mediaType: .audio, outputSettings: audioSettings)
            input.expectsMediaDataInRealTime = true
            guard writer.canAdd(input) else { return nil }
            writer.add(input)
            audioInput = input
        } else {
            audioInput = nil
        }
        activity = ProcessInfo.processInfo.beginActivity(
            options: [.userInitiated, .idleSystemSleepDisabled],
            reason: "Captures is recording the screen"
        )
        installClickMonitorIfNeeded()
    }

    deinit {
        videoDrainTimer?.cancel()
        removeClickMonitor()
        endActivityIfNeeded()
    }

    private func endActivityIfNeeded() {
        if let token = activity {
            activity = nil
            ProcessInfo.processInfo.endActivity(token)
        }
    }

    private func installClickMonitorIfNeeded() {
        guard highlightClicks else { return }
        let install = { [weak self] in
            guard let self else { return }
            self.clickLock.lock()
            let cancelled = self.clickMonitorCancelled
            self.clickLock.unlock()
            guard !cancelled else { return }
            let monitor = NSEvent.addGlobalMonitorForEvents(
                matching: [.leftMouseDown, .rightMouseDown, .otherMouseDown]
            ) { [weak self] event in
                guard
                    let self,
                    let point = event.cgEvent?.location,
                    self.sourceFrame.contains(point)
                else { return }
                self.clickLock.lock()
                self.clickRipples.removeAll {
                    event.timestamp - $0.startedAt >= Self.clickRippleDuration
                }
                self.clickRipples.append(CapturesClickRipple(
                    point: point,
                    startedAt: event.timestamp
                ))
                self.clickLock.unlock()
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    self?.enableFastVideoDrain()
                }
            }
            self.clickLock.lock()
            if self.clickMonitorCancelled {
                self.clickLock.unlock()
                if let monitor { NSEvent.removeMonitor(monitor) }
            } else {
                self.clickMonitor = monitor
                self.clickLock.unlock()
            }
        }
        if Thread.isMainThread {
            install()
        } else {
            DispatchQueue.main.async(execute: install)
        }
    }

    private func removeClickMonitor() {
        clickLock.lock()
        clickMonitorCancelled = true
        let monitor = clickMonitor
        clickMonitor = nil
        clickLock.unlock()
        guard let monitor else { return }
        if Thread.isMainThread {
            NSEvent.removeMonitor(monitor)
        } else {
            DispatchQueue.main.async {
                NSEvent.removeMonitor(monitor)
            }
        }
    }

    private func activeClickRipples(at uptime: TimeInterval) -> [CapturesClickRipple] {
        guard highlightClicks else { return [] }
        clickLock.lock()
        clickRipples.removeAll {
            uptime - $0.startedAt >= Self.clickRippleDuration
                || uptime + 0.05 < $0.startedAt
        }
        let active = clickRipples
        clickLock.unlock()
        return active
    }

    private func startVideoDrainIfNeeded() {
        guard videoDrainTimer == nil else { return }
        // AVAssetWriter can briefly apply backpressure while ScreenCaptureKit
        // continues delivering frames. Run a 250 ms heartbeat in steady state
        // and switch to the per-frame drain interval only while a newer frame
        // is waiting on encoder backpressure or click ripples are animating.
        let timer = DispatchSource.makeTimerSource(
            queue: DispatchQueue.global(qos: .userInitiated)
        )
        videoDrainFast = false
        timer.schedule(
            deadline: .now() + Self.videoHeartbeatInterval,
            repeating: Self.videoHeartbeatInterval,
            leeway: .milliseconds(10)
        )
        timer.setEventHandler { [weak self] in
            self?.drainVideoFrame()
        }
        videoDrainTimer = timer
        timer.resume()
    }

    private func setVideoDrainFast(_ fast: Bool) {
        guard videoDrainFast != fast, let timer = videoDrainTimer else { return }
        videoDrainFast = fast
        let interval = fast ? videoDrainInterval : Self.videoHeartbeatInterval
        timer.schedule(
            deadline: .now() + interval,
            repeating: interval,
            leeway: fast ? .milliseconds(2) : .milliseconds(10)
        )
    }

    private func enableFastVideoDrain() {
        lock.lock()
        defer { lock.unlock() }
        guard !finished, failure == nil else { return }
        setVideoDrainFast(true)
    }

    private func currentPresentationTimestamp() -> CMTime? {
        guard let firstFrameUptime, firstTimestamp.isValid else { return nil }
        return CMTimeAdd(
            firstTimestamp,
            CMTime(
                seconds: max(0, ProcessInfo.processInfo.systemUptime - firstFrameUptime),
                preferredTimescale: 600_000
            )
        )
    }

    private func drainVideoFrame() {
        lock.lock()
        defer { lock.unlock() }
        guard
            !finished,
            failure == nil,
            let timestamp = currentPresentationTimestamp()
        else { return }

        let appended: Bool
        if latestVideoGeneration > appendedVideoGeneration {
            appended = appendLatestVideoFrame(
                preferredTimestamp: latestVideoTimestamp,
                generation: latestVideoGeneration,
                waitUntilReady: false
            )
        } else if shouldAppendHeartbeat(at: timestamp) {
            // The screen has been still for a while. Repeat a copy instead of
            // holding a ScreenCaptureKit surface for as long as it stays still.
            if latestVideoBufferIsCaptureSurface, let surface = latestVideoBuffer {
                guard let copied = unlockedCopyVideoBuffer(surface) else { return }
                if latestVideoBufferIsCaptureSurface, let current = latestVideoBuffer, current === surface {
                    latestVideoBuffer = copied
                    latestVideoBufferIsCaptureSurface = false
                }
            }
            appended = appendLatestVideoFrame(
                preferredTimestamp: timestamp,
                generation: nil,
                waitUntilReady: false
            )
        } else {
            let needsFast = !activeClickRipples(at: ProcessInfo.processInfo.systemUptime).isEmpty
            setVideoDrainFast(needsFast)
            return
        }
        if !appended {
            failure = writer.error?.localizedDescription
                ?? "AVAssetWriter could not append a recording frame"
            return
        }
        let needsFast = latestVideoGeneration > appendedVideoGeneration
            || !activeClickRipples(at: ProcessInfo.processInfo.systemUptime).isEmpty
        setVideoDrainFast(needsFast)
    }

    private func shouldAppendHeartbeat(at timestamp: CMTime) -> Bool {
        guard lastTimestamp.isValid else { return false }
        let elapsed = CMTimeGetSeconds(CMTimeSubtract(timestamp, lastTimestamp))
        guard elapsed.isFinite else { return false }
        let hasActiveRipple = !activeClickRipples(
            at: ProcessInfo.processInfo.systemUptime
        ).isEmpty
        return elapsed >= (hasActiveRipple ? videoFrameIntervalSeconds : 0.25)
    }

    private struct CopyError: Error {
        let message: String
    }

    /// Runs the 12+ MB 4K NV12 pixel copy and click-ripple rendering outside
    /// `self.lock` so the dedicated audio queue never stalls behind video work.
    /// Always re-acquires `self.lock` before returning. `finish()` appends the
    /// last frames with `finished` already set and keeps the lock throughout,
    /// so those copies run locked and still reach the file.
    private func unlockedCopyVideoBuffer(
        _ source: CVPixelBuffer,
        ripples: [CapturesClickRipple] = [],
        uptime: TimeInterval = 0
    ) -> CVPixelBuffer? {
        let pool = videoAdaptor.pixelBufferPool
        let finishing = finished
        if !finishing { lock.unlock() }
        let result = copyVideoBufferUnlocked(source, pool: pool, ripples: ripples, uptime: uptime)
        if !finishing { lock.lock() }
        guard finishing || !finished, failure == nil else { return nil }
        switch result {
        case .success(let buffer):
            return buffer
        case .failure(let error):
            failure = error.message
            return nil
        }
    }

    private func copyVideoBufferUnlocked(
        _ source: CVPixelBuffer,
        pool: CVPixelBufferPool?,
        ripples: [CapturesClickRipple],
        uptime: TimeInterval
    ) -> Result<CVPixelBuffer, CopyError> {
        guard
            isExpectedVideoBuffer(source)
        else {
            return .failure(CopyError(message: "ScreenCaptureKit delivered an unexpected video frame format"))
        }

        var destination: CVPixelBuffer?
        if let pool {
            guard
                CVPixelBufferPoolCreatePixelBuffer(nil, pool, &destination) == kCVReturnSuccess
            else {
                return .failure(CopyError(message: "Apple's H.264 writer could not allocate a video frame"))
            }
        } else {
            let attributes: [String: Any] = [
                kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String: Any],
            ]
            guard
                CVPixelBufferCreate(
                    nil,
                    outputWidth,
                    outputHeight,
                    Self.videoPixelFormat,
                    attributes as CFDictionary,
                    &destination
                ) == kCVReturnSuccess
            else {
                return .failure(CopyError(message: "Apple's H.264 writer could not allocate a video frame"))
            }
        }
        guard let destination else {
            return .failure(CopyError(message: "Apple's H.264 writer could not allocate a video frame"))
        }

        guard CVPixelBufferLockBaseAddress(source, .readOnly) == kCVReturnSuccess else {
            return .failure(CopyError(message: "ScreenCaptureKit's video frame could not be read"))
        }
        defer { CVPixelBufferUnlockBaseAddress(source, .readOnly) }
        guard CVPixelBufferLockBaseAddress(destination, []) == kCVReturnSuccess else {
            return .failure(CopyError(message: "Apple's H.264 video frame could not be written"))
        }
        defer { CVPixelBufferUnlockBaseAddress(destination, []) }
        guard CVPixelBufferGetPlaneCount(destination) == 2 else {
            return .failure(CopyError(message: "Apple's H.264 writer allocated an unexpected video frame"))
        }

        // Luma plane, then the interleaved half-size chroma plane.
        var planes: [(base: UnsafeMutableRawPointer, bytesPerRow: Int)] = []
        planes.reserveCapacity(2)
        for plane in 0..<2 {
            guard
                let sourceBase = CVPixelBufferGetBaseAddressOfPlane(source, plane),
                let destinationBase = CVPixelBufferGetBaseAddressOfPlane(destination, plane)
            else {
                return .failure(CopyError(message: "A recording video frame did not expose pixel data"))
            }
            let sourceBytesPerRow = CVPixelBufferGetBytesPerRowOfPlane(source, plane)
            let destinationBytesPerRow = CVPixelBufferGetBytesPerRowOfPlane(destination, plane)
            let bytesPerRow = min(
                CVPixelBufferGetWidthOfPlane(destination, plane) * (plane == 0 ? 1 : 2),
                sourceBytesPerRow,
                destinationBytesPerRow
            )
            let planeHeight = CVPixelBufferGetHeightOfPlane(destination, plane)
            if sourceBytesPerRow == destinationBytesPerRow {
                memcpy(destinationBase, sourceBase, planeHeight * destinationBytesPerRow)
            } else {
                for row in 0..<planeHeight {
                    memcpy(
                        destinationBase.advanced(by: row * destinationBytesPerRow),
                        sourceBase.advanced(by: row * sourceBytesPerRow),
                        bytesPerRow
                    )
                }
            }
            planes.append((destinationBase, destinationBytesPerRow))
        }
        CVBufferPropagateAttachments(source, destination)
        if !ripples.isEmpty {
            drawClickRipples(ripples, luma: planes[0], chroma: planes[1], uptime: uptime)
        }
        return .success(destination)
    }

    private func isExpectedVideoBuffer(_ buffer: CVPixelBuffer) -> Bool {
        CVPixelBufferGetPixelFormatType(buffer) == Self.videoPixelFormat
            && CVPixelBufferGetWidth(buffer) == outputWidth
            && CVPixelBufferGetHeight(buffer) == outputHeight
    }

    private func drawClickRipples(
        _ ripples: [CapturesClickRipple],
        luma: (base: UnsafeMutableRawPointer, bytesPerRow: Int),
        chroma: (base: UnsafeMutableRawPointer, bytesPerRow: Int),
        uptime: TimeInterval
    ) {
        guard sourceFrame.width > 0, sourceFrame.height > 0 else { return }
        let scaleX = Double(outputWidth) / sourceFrame.width
        let scaleY = Double(outputHeight) / sourceFrame.height
        let visualScale = max(0.5, sqrt(scaleX * scaleY))
        // Lavender #A997FF in BT.709 video-range YCbCr, the matrix the
        // capture stream is configured with.
        let rippleY = 155.4, rippleCb = 171.9, rippleCr = 131.7

        for ripple in ripples {
            let elapsed = uptime - ripple.startedAt
            guard elapsed >= 0, elapsed < Self.clickRippleDuration else { continue }
            let progress = min(1, max(0, elapsed / Self.clickRippleDuration))
            let eased = 1 - pow(1 - progress, 3)
            let centerX = (ripple.point.x - sourceFrame.minX) * scaleX
            let centerY = (ripple.point.y - sourceFrame.minY) * scaleY
            guard
                centerX >= 0,
                centerY >= 0,
                centerX < Double(outputWidth),
                centerY < Double(outputHeight)
            else { continue }

            let radius = (8 + 31 * eased) * visualScale
            let thickness = (3.8 - 1.3 * progress) * visualScale
            let haloWidth = 5.5 * visualScale
            let extent = radius + thickness + haloWidth
            let minimumX = max(0, Int(floor(centerX - extent)))
            let maximumX = min(outputWidth - 1, Int(ceil(centerX + extent)))
            let minimumY = max(0, Int(floor(centerY - extent)))
            let maximumY = min(outputHeight - 1, Int(ceil(centerY + extent)))
            let fade = pow(1 - progress, 0.62)
            let centerFade = max(0, 1 - progress / 0.24)
            let antialiasWidth = max(1, 0.8 * visualScale)
            let centerRadius = 9 * visualScale
            let halfThickness = thickness * 0.5
            let ringEdge = halfThickness + antialiasWidth
            let invAntialiasWidth = 1.0 / antialiasWidth
            let invHaloSpan = 1.0 / (halfThickness + haloWidth)
            let invCenterRadius = 1.0 / max(1, centerRadius)
            let ringWeight = 0.92 * fade
            let haloWeight = 0.24 * fade
            let centerWeight = centerFade * 0.28
            let ringSupport = halfThickness + max(antialiasWidth, haloWidth)
            let outerRadius = max(radius + ringSupport, centerFade > 0 ? centerRadius : 0)
            let outerRadiusSq = outerRadius * outerRadius
            let innerZeroRadius = max(0, radius - ringSupport)
            let innerZeroRadiusSq = innerZeroRadius * innerZeroRadius

            func alpha(_ x: Int, _ y: Int) -> Double {
                let dx = (Double(x) + 0.5) - centerX
                let dy = (Double(y) + 0.5) - centerY
                let distSq = dx * dx + dy * dy
                if distSq >= outerRadiusSq { return 0 }
                if centerFade == 0 && distSq <= innerZeroRadiusSq { return 0 }
                let distance = distSq.squareRoot()
                let distanceFromRing = abs(distance - radius)
                let ringCoverage = min(1, max(0, (ringEdge - distanceFromRing) * invAntialiasWidth))
                let haloCoverage = max(0, 1 - distanceFromRing * invHaloSpan)
                let centerCoverage = centerFade > 0 ? max(0, 1 - distance * invCenterRadius) : 0
                return min(
                    0.96,
                    ringCoverage * ringWeight
                        + haloCoverage * haloWeight
                        + centerCoverage * centerWeight
                )
            }
            func blend(_ value: UInt8, _ target: Double, _ alpha: Double) -> UInt8 {
                UInt8(min(255, (Double(value) * (1 - alpha) + target * alpha).rounded()))
            }

            // Process 2×2 luma blocks together with their shared chroma sample so
            // `alpha(x, y)` is evaluated once per pixel instead of twice.
            // Skip blocks outside the row's outer ring span and (once the
            // center flash has faded) inside the empty interior hole.
            let minChromaX = minimumX / 2
            let maxChromaX = maximumX / 2
            for chromaY in (minimumY / 2)...(maximumY / 2) {
                let y0 = chromaY * 2
                let y1 = y0 + 1
                let dy0 = (Double(y0) + 0.5) - centerY
                let dy1 = (Double(y1) + 0.5) - centerY
                let minDySq = min(dy0 * dy0, dy1 * dy1)
                if minDySq >= outerRadiusSq { continue }
                let outerHalfX = (outerRadiusSq - minDySq).squareRoot()
                let rowMinCX = max(minChromaX, Int(floor(centerX - outerHalfX - 1.5)) / 2)
                let rowMaxCX = min(maxChromaX, Int(ceil(centerX + outerHalfX + 0.5)) / 2)
                if rowMinCX > rowMaxCX { continue }

                let row0 = luma.base.advanced(by: y0 * luma.bytesPerRow)
                    .assumingMemoryBound(to: UInt8.self)
                let row1 = y1 < outputHeight
                    ? luma.base.advanced(by: y1 * luma.bytesPerRow)
                        .assumingMemoryBound(to: UInt8.self)
                    : nil
                let chromaRow = chroma.base.advanced(by: chromaY * chroma.bytesPerRow)
                    .assumingMemoryBound(to: UInt8.self)

                let maxDySq = max(dy0 * dy0, dy1 * dy1)
                let holeMinCX: Int
                let holeMaxCX: Int
                if centerFade == 0 && maxDySq < innerZeroRadiusSq {
                    let innerHalfX = (innerZeroRadiusSq - maxDySq).squareRoot()
                    holeMinCX = Int(ceil((centerX - innerHalfX - 0.5) * 0.5))
                    holeMaxCX = Int(floor((centerX + innerHalfX - 1.5) * 0.5))
                } else {
                    holeMinCX = 1
                    holeMaxCX = 0
                }

                func paintBlock(_ chromaX: Int) {
                    let x0 = chromaX * 2
                    let x1 = x0 + 1
                    let a00 = alpha(x0, y0)
                    let a10 = alpha(x1, y0)
                    let a01 = alpha(x0, y1)
                    let a11 = alpha(x1, y1)
                    if a00 > 0.002 && x0 >= minimumX && x0 <= maximumX && y0 >= minimumY && y0 <= maximumY {
                        row0[x0] = blend(row0[x0], rippleY, a00)
                    }
                    if a10 > 0.002 && x1 >= minimumX && x1 <= maximumX && y0 >= minimumY && y0 <= maximumY {
                        row0[x1] = blend(row0[x1], rippleY, a10)
                    }
                    if let row1 {
                        if a01 > 0.002 && x0 >= minimumX && x0 <= maximumX && y1 >= minimumY && y1 <= maximumY {
                            row1[x0] = blend(row1[x0], rippleY, a01)
                        }
                        if a11 > 0.002 && x1 >= minimumX && x1 <= maximumX && y1 >= minimumY && y1 <= maximumY {
                            row1[x1] = blend(row1[x1], rippleY, a11)
                        }
                    }
                    let chromaAlpha = (a00 + a10 + a01 + a11) * 0.25
                    if chromaAlpha > 0.002 {
                        chromaRow[chromaX * 2] = blend(chromaRow[chromaX * 2], rippleCb, chromaAlpha)
                        chromaRow[chromaX * 2 + 1] = blend(chromaRow[chromaX * 2 + 1], rippleCr, chromaAlpha)
                    }
                }

                if holeMinCX <= holeMaxCX {
                    let leftEnd = min(rowMaxCX, holeMinCX - 1)
                    if rowMinCX <= leftEnd {
                        for chromaX in rowMinCX...leftEnd {
                            paintBlock(chromaX)
                        }
                    }
                    let rightStart = max(rowMinCX, holeMaxCX + 1)
                    if rightStart <= rowMaxCX {
                        for chromaX in rightStart...rowMaxCX {
                            paintBlock(chromaX)
                        }
                    }
                } else {
                    for chromaX in rowMinCX...rowMaxCX {
                        paintBlock(chromaX)
                    }
                }
            }
        }
    }

    func append(_ sample: CMSampleBuffer, kind: Int32) -> Bool {
        lock.lock()
        defer { lock.unlock() }
        guard !finished, failure == nil else { return false }
        let timestamp = CMSampleBufferGetPresentationTimeStamp(sample)
        if !started {
            guard kind == 0 else { return true }
            guard writer.startWriting() else {
                failure = writer.error?.localizedDescription ?? "AVAssetWriter could not start"
                return false
            }
            writer.startSession(atSourceTime: timestamp)
            firstTimestamp = timestamp
            firstFrameUptime = ProcessInfo.processInfo.systemUptime
            started = true
        }

        if kind == 0 || kind == 2 {
            guard
                let imageBuffer = CMSampleBufferGetImageBuffer(sample)
            else {
                failure = "ScreenCaptureKit delivered a video frame without pixels"
                return false
            }

            let isIdleFrame = kind == 2
            if isIdleFrame && latestVideoGeneration > appendedVideoGeneration {
                // Never let a cursor-only/idle surface replace pending screen
                // content while the high-resolution encoder is catching up.
                return true
            }
            if !isIdleFrame {
                if latestVideoGeneration > appendedVideoGeneration {
                    droppedFramesCount += 1
                }
                latestVideoGeneration &+= 1
            }
            guard isExpectedVideoBuffer(imageBuffer) else {
                failure = "ScreenCaptureKit delivered an unexpected video frame format"
                return false
            }
            // ScreenCaptureKit owns a small pool of surfaces, so the writer
            // encodes them in place but holds only the newest one: a newer
            // frame releases it, and a still screen swaps it for a copy at
            // the first heartbeat. Holding surfaces for heartbeats once let
            // the encoder and writer exhaust the pool and freeze recordings.
            // The BGRA frames recordings used to encode left the H.264 colour
            // description unspecified. Keep it that way: the YCbCr surface's
            // BT.709 tags would otherwise be written into the stream.
            CVBufferRemoveAttachment(imageBuffer, kCVImageBufferColorPrimariesKey)
            CVBufferRemoveAttachment(imageBuffer, kCVImageBufferTransferFunctionKey)
            CVBufferRemoveAttachment(imageBuffer, kCVImageBufferYCbCrMatrixKey)
            latestVideoBuffer = imageBuffer
            latestVideoBufferIsCaptureSurface = true
            latestVideoTimestamp = timestamp
            startVideoDrainIfNeeded()

            guard appendLatestVideoFrame(
                preferredTimestamp: timestamp,
                generation: isIdleFrame ? nil : latestVideoGeneration,
                waitUntilReady: videoFramesWritten == 0
            ) else {
                failure = failure
                    ?? writer.error?.localizedDescription
                    ?? "AVAssetWriter rejected a video frame"
                return false
            }
            if latestVideoGeneration > appendedVideoGeneration {
                setVideoDrainFast(true)
            }
            return true
        }

        guard let audioInput else { return true }
        guard audioInput.isReadyForMoreMediaData else { return true }
        if !audioInput.append(sample) {
            failure = writer.error?.localizedDescription ?? "AVAssetWriter rejected an audio sample"
            return false
        }
        return true
    }

    private func appendLatestVideoFrame(
        preferredTimestamp: CMTime,
        generation: UInt64?,
        waitUntilReady: Bool
    ) -> Bool {
        guard
            let imageBuffer = latestVideoBuffer,
            preferredTimestamp.isValid
        else { return true }
        if waitUntilReady {
            for _ in 0..<100 where !videoInput.isReadyForMoreMediaData {
                Thread.sleep(forTimeInterval: 0.002)
            }
        }
        guard videoInput.isReadyForMoreMediaData else {
            if latestVideoGeneration > appendedVideoGeneration {
                setVideoDrainFast(true)
            }
            return !waitUntilReady
        }

        let presentationTimestamp: CMTime
        if lastTimestamp.isValid && CMTimeCompare(preferredTimestamp, lastTimestamp) <= 0 {
            let minimumTimestamp = CMTimeAdd(
                lastTimestamp,
                CMTime(value: 1, timescale: 600_000)
            )
            if let currentTimestamp = currentPresentationTimestamp(),
               CMTimeCompare(currentTimestamp, minimumTimestamp) > 0 {
                presentationTimestamp = currentTimestamp
            } else {
                presentationTimestamp = minimumTimestamp
            }
        } else {
            presentationTimestamp = preferredTimestamp
        }

        let uptime = ProcessInfo.processInfo.systemUptime
        let ripples = activeClickRipples(at: uptime)
        let outputBuffer: CVPixelBuffer
        var finalTimestamp = presentationTimestamp
        if ripples.isEmpty {
            outputBuffer = imageBuffer
        } else {
            guard let rendered = unlockedCopyVideoBuffer(
                imageBuffer,
                ripples: ripples,
                uptime: uptime
            ) else { return finished && failure == nil }
            // The lock was released for the copy: another thread may have
            // appended this generation, or a newer frame replaced this one.
            // Appending it now would repeat or rewind the picture.
            if let generation, appendedVideoGeneration >= generation { return true }
            guard latestVideoBuffer === imageBuffer else { return true }
            guard videoInput.isReadyForMoreMediaData else {
                if latestVideoGeneration > appendedVideoGeneration {
                    setVideoDrainFast(true)
                }
                return !waitUntilReady
            }
            if lastTimestamp.isValid && CMTimeCompare(finalTimestamp, lastTimestamp) <= 0 {
                finalTimestamp = CMTimeAdd(
                    lastTimestamp,
                    CMTime(value: 1, timescale: 600_000)
                )
            }
            outputBuffer = rendered
        }

        guard videoAdaptor.append(outputBuffer, withPresentationTime: finalTimestamp) else {
            return false
        }

        lastTimestamp = finalTimestamp
        if let generation {
            appendedVideoGeneration = max(appendedVideoGeneration, generation)
        }
        videoFramesWritten += 1
        return true
    }

    func finish() -> Bool {
        removeClickMonitor()
        lock.lock()
        guard !finished else {
            let successful = failure == nil
            lock.unlock()
            return successful
        }
        finished = true
        videoDrainTimer?.cancel()
        videoDrainTimer = nil
        guard started, failure == nil else {
            if failure == nil { failure = "the recording did not contain a complete video frame" }
            writer.cancelWriting()
            endActivityIfNeeded()
            lock.unlock()
            return false
        }
        if latestVideoGeneration > appendedVideoGeneration {
            guard appendLatestVideoFrame(
                preferredTimestamp: latestVideoTimestamp,
                generation: latestVideoGeneration,
                waitUntilReady: true
            ) else {
                failure = writer.error?.localizedDescription
                    ?? "AVAssetWriter could not append the recording's latest frame"
                writer.cancelWriting()
                endActivityIfNeeded()
                lock.unlock()
                return false
            }
        }
        if let endTimestamp = currentPresentationTimestamp() {
            guard appendLatestVideoFrame(
                preferredTimestamp: endTimestamp,
                generation: nil,
                waitUntilReady: true
            ) else {
                failure = writer.error?.localizedDescription
                    ?? "AVAssetWriter could not append the recording's final frame"
                writer.cancelWriting()
                endActivityIfNeeded()
                lock.unlock()
                return false
            }
        }
        videoInput.markAsFinished()
        audioInput?.markAsFinished()
        latestVideoBuffer = nil
        latestVideoBufferIsCaptureSurface = false
        lock.unlock()

        let completion = DispatchSemaphore(value: 0)
        writer.finishWriting { completion.signal() }
        completion.wait()

        lock.lock()
        defer {
            endActivityIfNeeded()
            lock.unlock()
        }
        if writer.status != .completed {
            failure = writer.error?.localizedDescription ?? "AVAssetWriter did not finish the recording"
            return false
        }
        return true
    }

    func cancel() {
        removeClickMonitor()
        lock.lock()
        defer { lock.unlock() }
        if finished { return }
        finished = true
        videoDrainTimer?.cancel()
        videoDrainTimer = nil
        latestVideoBuffer = nil
        latestVideoBufferIsCaptureSurface = false
        writer.cancelWriting()
        endActivityIfNeeded()
    }

    var durationMilliseconds: UInt64 {
        lock.lock()
        defer { lock.unlock() }
        guard firstTimestamp.isValid, lastTimestamp.isValid else { return 0 }
        let duration = CMTimeSubtract(lastTimestamp, firstTimestamp)
        let seconds = CMTimeGetSeconds(duration)
        guard seconds.isFinite, seconds > 0 else { return 0 }
        return UInt64((seconds * 1_000).rounded())
    }

    var droppedFrames: UInt64 {
        lock.lock()
        defer { lock.unlock() }
        return droppedFramesCount
    }

    var hasVideoFrame: Bool {
        lock.lock()
        defer { lock.unlock() }
        return videoFramesWritten > 0
    }

    func copyFailure(into buffer: UnsafeMutablePointer<CChar>?, capacity: Int) -> Int {
        lock.lock()
        let bytes = Array((failure ?? writer.error?.localizedDescription ?? "").utf8CString)
        lock.unlock()
        guard let buffer, capacity > 0 else { return max(0, bytes.count - 1) }
        let count = min(capacity - 1, max(0, bytes.count - 1))
        for index in 0..<count { buffer[index] = bytes[index] }
        buffer[count] = 0
        return count
    }
}

@_cdecl("captures_media_writer_create")
public func capturesMediaWriterCreate(
    _ path: UnsafePointer<CChar>,
    _ width: UInt32,
    _ height: UInt32,
    _ framesPerSecond: UInt32,
    _ hevc: Bool,
    _ capturesAudio: Bool,
    _ mono: Bool,
    _ highlightClicks: Bool,
    _ sourceX: Double,
    _ sourceY: Double,
    _ sourceWidth: Double,
    _ sourceHeight: Double
) -> UnsafeMutableRawPointer? {
    guard let writer = CapturesMediaWriter(
        path: String(cString: path),
        width: Int(width),
        height: Int(height),
        framesPerSecond: Int(framesPerSecond),
        hevc: hevc,
        capturesAudio: capturesAudio,
        mono: mono,
        highlightClicks: highlightClicks,
        sourceX: sourceX,
        sourceY: sourceY,
        sourceWidth: sourceWidth,
        sourceHeight: sourceHeight
    ) else { return nil }
    return Unmanaged.passRetained(writer).toOpaque()
}

@_cdecl("captures_media_writer_append")
public func capturesMediaWriterAppend(
    _ handle: UnsafeMutableRawPointer,
    _ sample: UnsafeMutableRawPointer,
    _ kind: Int32
) -> Bool {
    let writer = Unmanaged<CapturesMediaWriter>.fromOpaque(handle).takeUnretainedValue()
    let sampleBuffer = Unmanaged<CMSampleBuffer>.fromOpaque(sample).takeUnretainedValue()
    return writer.append(sampleBuffer, kind: kind)
}

@_cdecl("captures_media_writer_finish")
public func capturesMediaWriterFinish(_ handle: UnsafeMutableRawPointer) -> Bool {
    Unmanaged<CapturesMediaWriter>.fromOpaque(handle).takeUnretainedValue().finish()
}

@_cdecl("captures_media_writer_cancel")
public func capturesMediaWriterCancel(_ handle: UnsafeMutableRawPointer) {
    Unmanaged<CapturesMediaWriter>.fromOpaque(handle).takeUnretainedValue().cancel()
}

@_cdecl("captures_media_writer_has_video_frame")
public func capturesMediaWriterHasVideoFrame(_ handle: UnsafeMutableRawPointer) -> Bool {
    Unmanaged<CapturesMediaWriter>.fromOpaque(handle).takeUnretainedValue().hasVideoFrame
}

@_cdecl("captures_media_writer_duration_ms")
public func capturesMediaWriterDuration(_ handle: UnsafeMutableRawPointer) -> UInt64 {
    Unmanaged<CapturesMediaWriter>.fromOpaque(handle).takeUnretainedValue().durationMilliseconds
}

@_cdecl("captures_media_writer_dropped_frames")
public func capturesMediaWriterDroppedFrames(_ handle: UnsafeMutableRawPointer) -> UInt64 {
    Unmanaged<CapturesMediaWriter>.fromOpaque(handle).takeUnretainedValue().droppedFrames
}

@_cdecl("captures_media_writer_error")
public func capturesMediaWriterError(
    _ handle: UnsafeMutableRawPointer,
    _ buffer: UnsafeMutablePointer<CChar>?,
    _ capacity: Int
) -> Int {
    Unmanaged<CapturesMediaWriter>.fromOpaque(handle).takeUnretainedValue()
        .copyFailure(into: buffer, capacity: capacity)
}

@_cdecl("captures_media_writer_release")
public func capturesMediaWriterRelease(_ handle: UnsafeMutableRawPointer) {
    Unmanaged<CapturesMediaWriter>.fromOpaque(handle).release()
}

/// Frames a second this Mac's hardware HEVC encoder sustains at this size,
/// configured like a high-rate recording (speed prioritised, no reordering),
/// or 0 without a hardware HEVC encoder. Encodes a warm-up, then times two
/// bursts and keeps the faster, since VideoToolbox can start at a low clock.
@_cdecl("captures_hevc_encode_rate")
public func capturesHevcEncodeRate(_ width: UInt32, _ height: UInt32) -> Double {
    let specification = [
        kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder as String: true,
    ] as CFDictionary
    let attributes = [
        kCVPixelBufferPixelFormatTypeKey as String: CapturesMediaWriter.videoPixelFormat,
        kCVPixelBufferWidthKey as String: Int(width),
        kCVPixelBufferHeightKey as String: Int(height),
        kCVPixelBufferIOSurfacePropertiesKey as String: [:] as [String: Any],
    ] as CFDictionary
    var created: VTCompressionSession?
    guard VTCompressionSessionCreate(
        allocator: nil,
        width: Int32(width),
        height: Int32(height),
        codecType: kCMVideoCodecType_HEVC,
        encoderSpecification: specification,
        imageBufferAttributes: attributes,
        compressedDataAllocator: nil,
        outputCallback: nil,
        refcon: nil,
        compressionSessionOut: &created
    ) == noErr, let session = created else { return 0 }
    defer { VTCompressionSessionInvalidate(session) }
    VTSessionSetProperty(session, key: kVTCompressionPropertyKey_RealTime, value: kCFBooleanTrue)
    VTSessionSetProperty(session,
        key: kVTCompressionPropertyKey_PrioritizeEncodingSpeedOverQuality, value: kCFBooleanTrue)
    VTSessionSetProperty(session,
        key: kVTCompressionPropertyKey_AllowFrameReordering, value: kCFBooleanFalse)
    VTSessionSetProperty(session,
        key: kVTCompressionPropertyKey_AverageBitRate, value: NSNumber(value: 120_000_000))
    VTCompressionSessionPrepareToEncodeFrames(session)
    guard let pool = VTCompressionSessionGetPixelBufferPool(session) else { return 0 }

    // A few distinct frames, so the encoder cannot skip identical input.
    var frames: [CVPixelBuffer] = []
    for index in 0..<4 {
        var buffer: CVPixelBuffer?
        guard CVPixelBufferPoolCreatePixelBuffer(nil, pool, &buffer) == kCVReturnSuccess,
              let buffer else { return 0 }
        CVPixelBufferLockBaseAddress(buffer, [])
        for plane in 0..<CVPixelBufferGetPlaneCount(buffer) {
            guard let base = CVPixelBufferGetBaseAddressOfPlane(buffer, plane) else { continue }
            let rowBytes = CVPixelBufferGetBytesPerRowOfPlane(buffer, plane)
            for row in 0..<CVPixelBufferGetHeightOfPlane(buffer, plane) {
                let value = plane == 0 ? Int32((row * 3 + index * 61) & 0xff) : 128
                memset(base + row * rowBytes, value, rowBytes)
            }
        }
        CVPixelBufferUnlockBaseAddress(buffer, [])
        frames.append(buffer)
    }

    let failLock = NSLock()
    var failed = false
    var frameNumber: Int64 = 0
    func encode(_ count: Int) -> Bool {
        for _ in 0..<count {
            let status = VTCompressionSessionEncodeFrame(
                session,
                imageBuffer: frames[Int(frameNumber % 4)],
                presentationTimeStamp: CMTime(value: frameNumber, timescale: 120),
                duration: CMTime(value: 1, timescale: 120),
                frameProperties: nil,
                infoFlagsOut: nil
            ) { status, _, _ in
                if status != noErr {
                    failLock.lock()
                    failed = true
                    failLock.unlock()
                }
            }
            frameNumber += 1
            if status != noErr { return false }
        }
        let completed =
            VTCompressionSessionCompleteFrames(session, untilPresentationTimeStamp: .invalid)
                == noErr
        failLock.lock()
        let didFail = failed
        failLock.unlock()
        return completed && !didFail
    }
    guard encode(12) else { return 0 }
    var best = 0.0
    for _ in 0..<2 {
        let count = 45
        let started = ProcessInfo.processInfo.systemUptime
        guard encode(count) else { return 0 }
        let elapsed = ProcessInfo.processInfo.systemUptime - started
        if elapsed > 0 { best = max(best, Double(count) / elapsed) }
    }
    return best
}
