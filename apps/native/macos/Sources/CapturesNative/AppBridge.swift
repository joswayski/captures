import Foundation
import CoreGraphics
import CCapturesSettings

enum AppBridgeError: LocalizedError, Equatable {
    case invalidResponse
    case backend(String)

    var errorDescription: String? {
        switch self {
        case .invalidResponse: return "Something went wrong. Try again."
        case .backend(let message): return message
        }
    }
}

protocol AppTransport {
    func request(_ object: [String: Any]) throws -> [String: Any]
}

struct CapturePreferences {
    let autoCopy: Bool
    let directory: String
    let format: String
    private(set) var countdown: Int
    private(set) var freezeScreen: Bool
    let autoStart: Bool
    let showMiniPreviews: Bool
    let miniPreviewPlacement: String
    var miniPreviewDragStyle = "dock"
    let includeMiniPreviewsInCaptures: Bool
    let includeRecordingControlsInCaptures: Bool
    /// Saved New Capture shortcut (blank means the default), for notices.
    let newCaptureShortcut: String
    let recording: RecordingPreferences

    init(_ settings: [String: Any]) throws {
        guard let autoCopy = settings["auto_copy_to_clipboard"] as? Bool,
              let directory = settings["output_directory"] as? String,
              let format = settings["screenshot_format"] as? String,
              ["png", "jpeg", "webp"].contains(format),
              let freezeScreen = settings["freeze_screen"] as? Bool,
              let autoStart = settings["auto_start_on_selection"] as? Bool,
              let showMiniPreviews = settings["show_mini_previews"] as? Bool,
              let miniPreviewPlacement = settings["mini_preview_placement"] as? String,
              ["bottom_left", "bottom_right", "top_left", "top_right"].contains(miniPreviewPlacement),
              let includeMiniPreviewsInCaptures = settings["include_mini_previews_in_captures"] as? Bool,
              let countdown = settings["screenshot_countdown_seconds"] as? Int,
              (0...10).contains(countdown)
        else { throw SettingsStoreError.invalidResponse }
        self.autoCopy = autoCopy; self.directory = directory; self.format = format
        self.countdown = countdown
        self.freezeScreen = freezeScreen; self.autoStart = autoStart
        self.showMiniPreviews = showMiniPreviews; self.miniPreviewPlacement = miniPreviewPlacement
        self.includeMiniPreviewsInCaptures = includeMiniPreviewsInCaptures
        miniPreviewDragStyle = settings["mini_preview_drag_style"] as? String ?? "dock"
        includeRecordingControlsInCaptures = settings["include_recording_controls_in_captures"] as? Bool ?? false
        newCaptureShortcut = settings["new_capture_shortcut"] as? String ?? ""
        recording = try RecordingPreferences(settings["recording"] as? [String: Any] ?? [:])
    }

    /// One switch shows the cursor in screenshots and recordings.
    var includeCursor: Bool { recording.showCursor }

    /// Shipping `includes_capture_ui`: a capture UI recaptured into a new
    /// selector freezes the screen and never counts down.
    func recapturing() -> CapturePreferences {
        var copy = self
        copy.countdown = 0
        copy.freezeScreen = true
        return copy
    }

    var miniPreviewSettings: MiniPreviewSettings {
        MiniPreviewSettings(enabled: showMiniPreviews, placement: miniPreviewPlacement,
                            includeInCaptures: includeMiniPreviewsInCaptures, dragStyle: miniPreviewDragStyle)
    }

    static func load(path: String?, transport: SettingsTransport = SettingsBridge()) throws -> Self {
        let resolvedPath: String
        if let path { resolvedPath = path }
        else {
            guard let value = try transport.request(["operation": "default_path"])["path"] as? String
            else { throw SettingsStoreError.invalidResponse }
            resolvedPath = value
        }
        guard let settings = try transport.request(["operation": "load", "path": resolvedPath])["settings"] as? [String: Any]
        else { throw SettingsStoreError.invalidResponse }
        return try Self(settings)
    }
}

struct RecordingPreferences: Equatable {
    let framesPerSecond: Int
    let exportFormat: String
    let gifFramesPerSecond: Int
    let maxResolution: String
    let countdown: Int
    let showCursor: Bool
    let highlightClicks: Bool
    let captureSystemAudio: Bool
    let microphoneDeviceID: String?
    let monoAudio: Bool
    let showKeystrokes: Bool
    let gifMaxWidth: Int
    let gifMaxColors: Int
    /// Shipping opens the recording editor after a take; its close shows the saved notice.
    let openEditorAfterRecording: Bool

    init(_ value: [String: Any]) throws {
        let framesPerSecond = value["video_fps"] as? Int ?? 60
        let exportFormat = value["video_format"] as? String ?? "mp4"
        let gifFramesPerSecond = value["gif_fps"] as? Int ?? 15
        let maxResolution = value["video_max_resolution"] as? String ?? "original"
        let countdown = value["countdown_seconds"] as? Int ?? 3
        let showCursor = value["show_cursor"] as? Bool ?? true
        let highlightClicks = value["highlight_clicks"] as? Bool ?? false
        let captureSystemAudio = value["capture_system_audio"] as? Bool ?? false
        let monoAudio = value["mono_audio"] as? Bool ?? false
        let showKeystrokes = value["show_keystrokes"] as? Bool ?? false
        let gifMaxWidth = value["gif_max_width"] as? Int ?? 800
        let gifMaxColors = value["gif_max_colors"] as? Int ?? 256
        guard [15, 30, 60].contains(framesPerSecond),
              ["mp4", "gif", "webm"].contains(exportFormat), (8...30).contains(gifFramesPerSecond),
              ["original", "p1080", "p720"].contains(maxResolution),
              (0...10).contains(countdown), gifMaxWidth >= 320,
              (64...256).contains(gifMaxColors)
        else { throw SettingsStoreError.invalidResponse }
        self.framesPerSecond = framesPerSecond; self.maxResolution = maxResolution
        self.exportFormat = exportFormat; self.gifFramesPerSecond = gifFramesPerSecond
        self.countdown = countdown; self.showCursor = showCursor
        self.highlightClicks = highlightClicks; self.captureSystemAudio = captureSystemAudio
        microphoneDeviceID = value["microphone_device_id"] as? String
        self.monoAudio = monoAudio; self.showKeystrokes = showKeystrokes
        self.gifMaxWidth = gifMaxWidth
        self.gifMaxColors = gifMaxColors
        openEditorAfterRecording = value["open_editor_after_recording"] as? Bool ?? true
    }

    func options(target: [String: Any], capabilities: NativeRecordingCapabilities) -> [String: Any] {
        [
            "kind": "video", "target": target, "frames_per_second": framesPerSecond,
            "max_resolution": maxResolution, "countdown_seconds": countdown,
            "show_cursor": capabilities.cursorControl && showCursor,
            "highlight_clicks": capabilities.clickHighlights && highlightClicks,
            "show_keystrokes": showKeystrokes,
            "audio": [
                "capture_system_audio": capabilities.systemAudio && captureSystemAudio,
                "microphone_device_id": capabilities.microphone ? microphoneDeviceID as Any : NSNull(),
                "mono_output": monoAudio, "system_volume_percent": 100,
                "microphone_volume_percent": 100, "microphone_muted": false,
            ],
            "gif": ["max_width": gifMaxWidth, "max_colors": gifMaxColors, "optimize": true],
        ]
    }
}

func nativeRecordingTarget(_ target: WindowSelectionChoice, displayID: String) throws -> [String: Any] {
    switch target {
    case .display:
        return ["type": "display", "display_id": displayID]
    case .window(_, let id):
        return ["type": "window", "window_id": id]
    case .region(let rect):
        guard rect.width >= 1, rect.height >= 1 else {
            throw AppBridgeError.backend("Select a valid recording region.")
        }
        return ["type": "region", "display_id": displayID, "rect": [
            "x": Int(rect.x.rounded()), "y": Int(rect.y.rounded()),
            "width": Int(rect.width.rounded()), "height": Int(rect.height.rounded()),
        ]]
    }
}

func nativeRecordingOptions(preferences: RecordingPreferences, target: [String: Any],
                            capabilities: NativeRecordingCapabilities,
                            controls: RecordingControlState) -> [String: Any] {
    var options = preferences.options(target: target, capabilities: capabilities)
    options["frames_per_second"] = controls.framesPerSecond
    options["max_resolution"] = controls.maxResolution
    options["show_cursor"] = capabilities.cursorControl && controls.showCursor
    options["highlight_clicks"] = capabilities.clickHighlights && controls.highlightClicks
    if var audio = options["audio"] as? [String: Any] {
        audio["capture_system_audio"] = capabilities.systemAudio && controls.systemAudio
        if capabilities.microphone, let microphoneDeviceID = controls.microphoneDeviceID {
            audio["microphone_device_id"] = microphoneDeviceID
        } else {
            audio["microphone_device_id"] = NSNull()
        }
        options["audio"] = audio
    }
    return options
}

final class AppBridge: AppTransport {
    static func flow(_ object: [String: Any]) throws -> [String: Any] {
        precondition(Thread.isMainThread)
        let data = try SafeJSON.data(withJSONObject: object)
        let pointer = String(decoding: data, as: UTF8.self).withCString { captures_flow_request_v1($0) }
        guard let pointer else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(pointer) }
        return try decode(Data(bytes: pointer, count: strlen(pointer)))
    }

    func request(_ object: [String: Any]) throws -> [String: Any] {
        let data = try SafeJSON.data(withJSONObject: object)
        let pointer: UnsafeMutablePointer<CChar>? = String(decoding: data, as: UTF8.self).withCString {
            captures_app_request_v1($0)
        }
        guard let pointer else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(pointer) }
        return try Self.decode(Data(bytes: pointer, count: strlen(pointer)))
    }

    static func decode(_ data: Data) throws -> [String: Any] {
        guard let envelope = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
              let ok = envelope["ok"] as? Bool else { throw AppBridgeError.invalidResponse }
        guard ok else { throw AppBridgeError.backend(envelope["error"] as? String ?? "Capture operation failed.") }
        guard let result = envelope["result"] as? [String: Any] else { throw AppBridgeError.invalidResponse }
        return result
    }
}

/// Immutable Rust ownership. Image providers retain this object, but this object
/// never caches an image/provider (which would create a retain cycle).
final class NativeRegionSession {
    private let handle: OpaquePointer
    let logicalSize: CGSize

    private init(handle: OpaquePointer, logicalSize: CGSize) {
        self.handle = handle; self.logicalSize = logicalSize
    }
    deinit { captures_region_free_v1(handle) }

    static func prepare(display: String, generation: UInt64, preferences: CapturePreferences) throws -> NativeRegionSession {
        var response: UnsafeMutablePointer<CChar>?
        let handle = display.withCString { captures_region_prepare_v1($0, generation,
            preferences.freezeScreen, preferences.includeCursor, &response) }
        defer { captures_settings_free_v1(response) }
        do {
            guard let response else { throw AppBridgeError.invalidResponse }
            let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
            guard let handle, let descriptor = result["display"] as? [String: Any],
                  let width = descriptor["width"] as? NSNumber, let height = descriptor["height"] as? NSNumber
            else { throw AppBridgeError.invalidResponse }
            return NativeRegionSession(handle: handle, logicalSize: CGSize(width: width.doubleValue, height: height.doubleValue))
        } catch { captures_region_free_v1(handle); throw error }
    }

    /// Display composites are opaque, so the image skips the alpha byte. An
    /// opaque sRGB image in the selectors' sRGB windows lets Core Animation show
    /// the session's pixels directly; with straight alpha it kept a premultiplied
    /// copy and a converted surface, 60 MB on a Retina display.
    func image() throws -> CGImage? {
        var pixels = CapturesRegionPixels()
        guard captures_region_pixels_v1(handle, &pixels) else { return nil }
        guard let data = pixels.data else { throw AppBridgeError.invalidResponse }
        let retained = Unmanaged.passRetained(self)
        guard let provider = CGDataProvider(dataInfo: retained.toOpaque(), data: data, size: pixels.length,
            releaseData: { info, _, _ in
                if let info { Unmanaged<NativeRegionSession>.fromOpaque(info).release() }
            }) else { retained.release(); throw AppBridgeError.invalidResponse }
        guard let image = CGImage(width: Int(pixels.width), height: Int(pixels.height),
            bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: pixels.bytes_per_row,
            space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        else { throw AppBridgeError.invalidResponse }
        return image
    }

    func capture(root: String, rect: CapturesSelectionRect, afterCountdown: Bool) throws -> CaptureArtifact {
        let response = root.withCString { captures_region_capture_v1(handle, $0, rect, afterCountdown) }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let value = result["artifact"] as? [String: Any], let artifact = CaptureArtifact(value)
        else { throw AppBridgeError.invalidResponse }
        return artifact
    }
}

/// Immutable Rust window ownership. As with region sessions, any frozen-image
/// provider retains the session and the session never retains its provider.
final class NativeWindowSession {
    private let handle: OpaquePointer
    let display: WindowSelectionDisplay
    let windows: [WindowSelectionTarget]

    private init(handle: OpaquePointer, display: WindowSelectionDisplay,
                 windows: [WindowSelectionTarget]) {
        self.handle = handle; self.display = display; self.windows = windows
    }
    deinit { captures_window_free_v1(handle) }

    static func prepare(display id: String, generation: UInt64,
                        preferences: CapturePreferences) throws -> NativeWindowSession {
        let majorVersion = Int64(ProcessInfo.processInfo.operatingSystemVersion.majorVersion)
        let fallbackRadius = captures_macos_window_corner_radius_v1(majorVersion)
        var response: UnsafeMutablePointer<CChar>?
        let handle = id.withCString { captures_window_prepare_v1($0, generation,
            preferences.freezeScreen, preferences.includeCursor, fallbackRadius, &response) }
        defer { captures_settings_free_v1(response) }
        do {
            guard let response else { throw AppBridgeError.invalidResponse }
            let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
            guard let handle,
                  let displayValue = result["display"] as? [String: Any],
                  let display = WindowSelectionDisplay(displayValue),
                  let windowValues = result["windows"] as? [[String: Any]],
                  let shellChrome = result["shell_chrome"] as? [[String: Any]]
            else { throw AppBridgeError.invalidResponse }
            let windows = windowValues.compactMap {
                WindowSelectionTarget($0, display: display,
                    fallbackCornerRadius: CGFloat(fallbackRadius))
            }
            guard windows.count == windowValues.count,
                  shellChrome.allSatisfy({ WindowSelectionTarget($0, display: display,
                      fallbackCornerRadius: CGFloat(fallbackRadius)) != nil })
            else { throw AppBridgeError.invalidResponse }
            return NativeWindowSession(handle: handle, display: display, windows: windows)
        } catch { captures_window_free_v1(handle); throw error }
    }

    /// Opaque like `NativeRegionSession.image()`, for the same reason.
    func image() throws -> CGImage? {
        var pixels = CapturesWindowPixels()
        guard captures_window_pixels_v1(handle, &pixels) else { return nil }
        guard let data = pixels.data else { throw AppBridgeError.invalidResponse }
        let retained = Unmanaged.passRetained(self)
        guard let provider = CGDataProvider(dataInfo: retained.toOpaque(), data: data, size: pixels.length,
            releaseData: { info, _, _ in
                if let info { Unmanaged<NativeWindowSession>.fromOpaque(info).release() }
            }) else { retained.release(); throw AppBridgeError.invalidResponse }
        guard let image = CGImage(width: Int(pixels.width), height: Int(pixels.height),
            bitsPerComponent: 8, bitsPerPixel: 32, bytesPerRow: pixels.bytes_per_row,
            space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.noneSkipLast.rawValue),
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        else { throw AppBridgeError.invalidResponse }
        return image
    }

    func hitTest(_ point: CapturesSelectionPoint) -> Int64? {
        var index = Int64.min
        return captures_window_hit_test_v1(handle, point, &index) ? index : nil
    }

    func capture(root: String, target: WindowSelectionChoice,
                 afterCountdown: Bool) throws -> CaptureArtifact {
        let targetValue: [String: Any]
        switch target {
        case .display: targetValue = ["kind": "display"]
        case .region(let rect): targetValue = ["kind": "region", "rect": [
            "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height,
        ]]
        case .window(_, let id): targetValue = ["kind": "window", "id": id]
        }
        let data = try SafeJSON.data(withJSONObject: targetValue, options: [.sortedKeys])
        let targetJSON = String(decoding: data, as: UTF8.self)
        let response = root.withCString { rootPointer in
            targetJSON.withCString { targetPointer in
                captures_window_capture_v1(handle, rootPointer, targetPointer, afterCountdown)
            }
        }
        guard let response else { throw AppBridgeError.invalidResponse }
        defer { captures_settings_free_v1(response) }
        let result = try AppBridge.decode(Data(bytes: response, count: strlen(response)))
        guard let value = result["artifact"] as? [String: Any], let artifact = CaptureArtifact(value)
        else { throw AppBridgeError.invalidResponse }
        return artifact
    }
}

struct DisplayItem {
    let id: String
    let title: String
    /// OS display name and descriptor size, for the Full screen identity pill.
    let name: String
    let width: Int
    let height: Int
    let descriptor: [String: Any]
    init?(_ value: [String: Any]) {
        guard let id = value["id"] as? String, let name = value["name"] as? String,
              let width = value["width"] as? NSNumber, let height = value["height"] as? NSNumber,
              value["x"] is NSNumber, value["y"] is NSNumber,
              value["scale_factor"] is NSNumber, value["is_primary"] is Bool else { return nil }
        self.id = id
        self.name = name; self.width = width.intValue; self.height = height.intValue
        descriptor = value
        let primary = value["is_primary"] as? Bool == true ? " · Main" : ""
        title = "\(name) · \(width.intValue) × \(height.intValue)\(primary)"
    }
}

struct CaptureArtifact {
    let id: String
    let imagePath: String
    let previewPath: String
    let mediaPath: String?
    let kind: String
    let width: Int
    let height: Int
    let createdAt: String
    let mode: String
    /// Private History file size, shown on mini-preview cards.
    let sizeBytes: UInt64
    var savedPath: String?

    init?(_ value: [String: Any]) {
        guard let entry = value["entry"] as? [String: Any], let id = entry["id"] as? String,
              let preview = value["preview_path"] as? String,
              let width = entry["width"] as? NSNumber, let height = entry["height"] as? NSNumber,
              let created = entry["created_at"] as? String else { return nil }
        kind = entry["kind"] as? String ?? "screenshot"
        mediaPath = value["media_path"] as? String
        guard let image = value["image_path"] as? String ?? (mediaPath == nil ? nil : preview)
        else { return nil }
        self.id = id; imagePath = image; previewPath = preview
        self.width = width.intValue; self.height = height.intValue; createdAt = created
        let entryMode = entry["mode"] as? String
        mode = entryMode.flatMap { ["region", "window", "display"].contains($0) ? $0 : nil }
            ?? "region"
        savedPath = entry["saved_path"] as? String
        sizeBytes = (entry["size_bytes"] as? NSNumber)?.uint64Value ?? 0
    }

    /// A fresh History restore may retain an export only while its file exists.
    /// Resolve the active artifact without rewriting the persisted History entry.
    var availableSavedPath: String? {
        guard let savedPath else { return nil }
        var directory: ObjCBool = false
        return FileManager.default.fileExists(atPath: savedPath, isDirectory: &directory)
            && !directory.boolValue ? savedPath : nil
    }

    var isRecording: Bool { kind != "screenshot" }

    /// The flattened PNG of an active editor draft when present, otherwise the
    /// retained History capture image. Matches `captures_app::screenshot_media_path`.
    func effectiveImagePath(historyRoot: String?) -> String {
        guard !isRecording, let historyRoot, !historyRoot.isEmpty,
              !id.isEmpty, id.count <= 80,
              id.unicodeScalars.allSatisfy({
                  ($0 >= "a" && $0 <= "z") || ($0 >= "A" && $0 <= "Z")
                      || ($0 >= "0" && $0 <= "9") || $0 == "-" || $0 == "_"
              })
        else { return imagePath }
        let draftDir = URL(fileURLWithPath: historyRoot)
            .deletingLastPathComponent()
            .appendingPathComponent("editor-drafts", isDirectory: true)
            .appendingPathComponent(id, isDirectory: true)
        let manifest = draftDir.appendingPathComponent("manifest.json").path
        let render = draftDir.appendingPathComponent("render.png").path
        var isDir: ObjCBool = false
        let hasManifest = FileManager.default.fileExists(atPath: manifest, isDirectory: &isDir)
            && !isDir.boolValue
        isDir = false
        let hasRender = FileManager.default.fileExists(atPath: render, isDirectory: &isDir)
            && !isDir.boolValue
        return hasManifest && hasRender ? render : imagePath
    }
}
